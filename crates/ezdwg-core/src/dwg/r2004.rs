use std::borrow::Cow;
use std::collections::HashMap;

use crate::bit::{BitReader, Endian};
use crate::container::{SectionDirectory, SectionLocatorRecord, SectionSlice};
use crate::core::config::ParseConfig;
use crate::core::error::{DwgError, ErrorKind};
use crate::core::result::Result;
use crate::dwg::version::{detect_version, DwgVersion};
use crate::entities;
use crate::io::ByteReader;
use crate::objects::object_locator::{read_modular_char, read_unsigned_modular_char};
use crate::objects::object_record::{parse_object_record_owned, parse_object_record_owned_r2010};
use crate::objects::{Handle, ObjectClass, ObjectIndex, ObjectRecord, ObjectRef};

const HEADER_OFFSET: usize = 0x80;
const HEADER_SIZE: usize = 0x6c;
const SECTION_PAGE_MAP_MAGIC: u32 = 0x41630E3B;
const SECTION_MAP_MAGIC: u32 = 0x4163003B;
// An eight-byte size, six four-byte fields, and a 64-byte name.
const SECTION_ENTRY_SIZE: usize = 96;
const SECTION_PAGE_INFO_SIZE: usize = 16;
const DATA_SECTION_MAGIC: u32 = 0x4163043B;
const SENTINEL_CLASSES_BEFORE: [u8; 16] = [
    0x8D, 0xA1, 0xC4, 0xB8, 0xC4, 0xA9, 0xF8, 0xC5, 0xC0, 0xDC, 0xF4, 0x5F, 0xE7, 0xCF, 0xB6, 0x8A,
];
const SENTINEL_CLASSES_AFTER: [u8; 16] = [
    0x72, 0x5E, 0x3B, 0x47, 0x3B, 0x56, 0x07, 0x3A, 0x3F, 0x23, 0x0B, 0xA0, 0x18, 0x30, 0x49, 0x75,
];

#[derive(Debug, Clone)]
struct HeaderData {
    section_page_map_address: u64,
    section_map_id: u32,
}

#[derive(Debug, Clone)]
struct SystemSectionHeader {
    signature: u32,
    decompressed_size: u32,
    compressed_size: u32,
    compressed_type: u32,
}

#[derive(Debug, Clone)]
struct PageMapEntry {
    id: i32,
    address: u64,
}

#[derive(Debug, Clone)]
struct SectionEntry {
    size: u64,
    max_decompressed_size: u32,
    compressed: u32,
    encrypted: u32,
    name: String,
    pages: Vec<SectionPageInfo>,
}

#[derive(Debug, Clone)]
struct SectionPageInfo {
    page_id: u32,
    /// Where the data of the page starts in the data of the section.
    start_offset: u64,
}

#[derive(Debug, Clone)]
struct DataSectionHeader {
    signature: u32,
    compressed_size: u32,
}

#[derive(Debug, Clone)]
struct ClassEntry {
    class_number: u16,
    item_class_id: u16,
    dxf_name: String,
}

#[derive(Debug, Clone)]
struct R21ClassesHeaderCandidate<'a> {
    reader: BitReader<'a>,
    absolute_end_bit: u32,
    max_class_number: u16,
    score: i32,
}

pub fn parse_section_directory(bytes: &[u8], config: &ParseConfig) -> Result<SectionDirectory> {
    let header = read_header_data(bytes)?;
    let page_map = read_page_map(bytes, &header, config)?;
    let section_map = read_section_map(bytes, &header, &page_map, config)?;

    let mut page_lookup = HashMap::with_capacity(page_map.len());
    for entry in page_map {
        if entry.id > 0 {
            page_lookup.insert(entry.id as u32, entry);
        }
    }

    let mut records = Vec::with_capacity(section_map.len());
    for section in section_map {
        let record_no = record_no_for_name(&section.name);
        let size = section
            .size
            .min(u32::MAX as u64)
            .try_into()
            .unwrap_or(u32::MAX);
        let offset = section
            .pages
            .first()
            .and_then(|page| page_lookup.get(&page.page_id))
            .map(|entry| entry.address as u32)
            .unwrap_or(0);

        records.push(SectionLocatorRecord {
            record_no,
            offset,
            size,
            name: Some(section.name),
        });
    }

    Ok(SectionDirectory {
        record_count: records.len() as u32,
        records,
        crc: 0,
        sentinel_ok: true,
    })
}

pub fn load_section_by_index<'a>(
    bytes: &'a [u8],
    directory: &SectionDirectory,
    index: usize,
    config: &ParseConfig,
) -> Result<SectionSlice<'a>> {
    let header = read_header_data(bytes)?;
    let page_map = read_page_map(bytes, &header, config)?;
    let section_map = read_section_map(bytes, &header, &page_map, config)?;
    let section = section_map
        .get(index)
        .cloned()
        .ok_or_else(|| DwgError::new(ErrorKind::Format, "section index out of range"))?;

    let mut page_lookup = HashMap::with_capacity(page_map.len());
    for entry in page_map {
        if entry.id > 0 {
            page_lookup.insert(entry.id as u32, entry);
        }
    }

    let data = load_section_data(bytes, &section, &page_lookup, config)?;

    let record = directory
        .records
        .get(index)
        .cloned()
        .unwrap_or(SectionLocatorRecord {
            record_no: record_no_for_name(&section.name),
            offset: section
                .pages
                .first()
                .and_then(|page| page_lookup.get(&page.page_id))
                .map(|entry| entry.address as u32)
                .unwrap_or(0),
            size: section
                .size
                .min(u32::MAX as u64)
                .try_into()
                .unwrap_or(u32::MAX),
            name: Some(section.name),
        });

    Ok(SectionSlice {
        record,
        data: Cow::Owned(data),
    })
}

pub fn build_object_index(bytes: &[u8], config: &ParseConfig) -> Result<ObjectIndex> {
    let handles_data = load_named_section_data(bytes, config, "AcDb:Handles")?;
    let objects_data = load_objects_section_data(bytes, config)?;
    let index = parse_object_map_handles(&handles_data, config)?;
    let version = detect_version(bytes)?;

    if config.strict {
        let mut valid_objects = Vec::with_capacity(index.objects.len());
        for object in index.objects {
            if parse_object_record_owned(&objects_data, object.offset).is_ok() {
                valid_objects.push(object);
            }
        }
        let rebound = rebind_object_refs_to_body_handles(&objects_data, valid_objects, &version);
        return Ok(ObjectIndex::from_objects(rebound));
    }

    // Permissive path: filter by in-range offset, rebind map handles to body
    // handles (hybrid identity), then R2010+ duplicate-handle selection.
    let max_offset = objects_data.len();
    let objects: Vec<ObjectRef> = index
        .objects
        .into_iter()
        .filter(|object| (object.offset as usize) < max_offset)
        .collect();
    let objects = rebind_object_refs_to_body_handles(&objects_data, objects, &version);
    let objects = match version {
        DwgVersion::R2010 | DwgVersion::R2013 | DwgVersion::R2018 => {
            select_best_r21_duplicate_handle_candidates(&objects_data, objects, version)
        }
        _ => objects,
    };
    Ok(ObjectIndex::from_objects(objects))
}

/// Read the absolute object handle from the body at `offset`.
///
/// Deterministic only: object-record framing, type code, then the leading
/// handle field (`H`) that both common object data and common entity data
/// place immediately after the type prefix on R2004+. No candidate scoring,
/// no recovery scan. Returns `None` when framing/type/handle cannot be read
/// or the handle is not an absolute (code 0) non-zero value — caller keeps
/// the map handle in that case.
pub(crate) fn peek_body_handle(
    objects_data: &[u8],
    offset: u32,
    version: &DwgVersion,
) -> Option<u64> {
    let record = parse_object_record_owned(objects_data, offset).ok()?;
    let mut reader = record.bit_reader();
    match version {
        DwgVersion::R2010 | DwgVersion::R2013 | DwgVersion::R2018 => {
            let _handle_stream_size = reader.read_umc().ok()?;
            let type_code = reader.read_ot_r2010().ok()?;
            if type_code == 0 {
                return None;
            }
            let href = reader.read_h().ok()?;
            if href.code != 0 || href.value == 0 {
                return None;
            }
            Some(href.value)
        }
        DwgVersion::R2004 | DwgVersion::R2007 => {
            // R2000–R2007: BS type, RL bitsize, then object H.
            let type_code = reader.read_bs().ok()?;
            if type_code == 0 {
                return None;
            }
            let _bitsize = reader.read_rl(Endian::Little).ok()?;
            let href = reader.read_h().ok()?;
            if href.code != 0 || href.value == 0 {
                return None;
            }
            Some(href.value)
        }
        _ => None,
    }
}

/// Replace each map-provisional handle with the body handle when the body
/// yields a deterministic absolute H. Offsets are unchanged. This is the
/// hybrid index: Handles section locates bytes; body H is the identity key.
pub(crate) fn rebind_object_refs_to_body_handles(
    objects_data: &[u8],
    objects: Vec<ObjectRef>,
    version: &DwgVersion,
) -> Vec<ObjectRef> {
    objects
        .into_iter()
        .map(
            |obj| match peek_body_handle(objects_data, obj.offset, version) {
                Some(body) => ObjectRef {
                    handle: Handle(body),
                    offset: obj.offset,
                },
                None => obj,
            },
        )
        .collect()
}

fn select_best_r21_duplicate_handle_candidates(
    objects_data: &[u8],
    objects: Vec<ObjectRef>,
    version: DwgVersion,
) -> Vec<ObjectRef> {
    let mut grouped: HashMap<u64, Vec<ObjectRef>> = HashMap::new();
    for object in objects.iter().copied() {
        grouped.entry(object.handle.0).or_default().push(object);
    }

    let mut candidate_infos: HashMap<(u64, u32), R21DuplicateCandidateInfo> = HashMap::new();
    for candidates in grouped.values() {
        if candidates.len() < 2 {
            continue;
        }
        for candidate in candidates.iter().copied() {
            candidate_infos.insert(
                (candidate.handle.0, candidate.offset),
                inspect_r21_duplicate_handle_candidate(objects_data, candidate, &version),
            );
        }
    }

    // Deterministic pick: total order on (parsed_ok, handle_match, type_ok,
    // data_size_ok, lowest offset). No neighbor scoring, no max-offset bias.
    let mut selected_offsets: HashMap<u64, u32> = HashMap::with_capacity(grouped.len());
    for (handle, candidates) in grouped.iter() {
        if candidates.len() == 1 {
            selected_offsets.insert(*handle, candidates[0].offset);
            continue;
        }

        let mut ranked: Vec<(R21DuplicateRank, u32)> = candidates
            .iter()
            .copied()
            .map(|candidate| {
                let info = candidate_infos
                    .get(&(candidate.handle.0, candidate.offset))
                    .copied()
                    .unwrap_or_default();
                (r21_duplicate_rank(candidate, &info), candidate.offset)
            })
            .collect();
        // Best rank first; within equal rank, lowest offset wins (stable).
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let best_offset = ranked[0].1;

        // Multiples: pick is fully determined by R21DuplicateRank + lowest offset.
        let _ = ranked.len();
        selected_offsets.insert(*handle, best_offset);
    }

    let mut out = Vec::with_capacity(selected_offsets.len());
    for object in objects {
        if selected_offsets
            .get(&object.handle.0)
            .is_some_and(|offset| *offset == object.offset)
        {
            out.push(object);
            selected_offsets.remove(&object.handle.0);
        }
    }
    out
}

/// Lexicographic rank for duplicate object-map rows. Higher is better.
/// Tie-break is applied separately as lowest file offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct R21DuplicateRank {
    parsed_ok: bool,
    /// Decoded entity handle matches map handle (strong signal for entities).
    handle_matches: bool,
    /// Header type code is non-zero.
    type_ok: bool,
    /// Declared data_size is non-zero (consistent header).
    data_size_ok: bool,
}

fn r21_duplicate_rank(object: ObjectRef, info: &R21DuplicateCandidateInfo) -> R21DuplicateRank {
    let handle_matches = info
        .decoded_common_entity_handle
        .is_some_and(|h| h == object.handle.0);
    R21DuplicateRank {
        parsed_ok: info.parsed_ok,
        handle_matches,
        type_ok: info.parsed_ok && info.type_code != 0,
        data_size_ok: info.parsed_ok && info.data_size > 0,
    }
}

#[derive(Debug, Clone, Copy)]
struct R21DuplicateCandidateInfo {
    parsed_ok: bool,
    type_code: u16,
    data_size: u32,
    decoded_common_entity_handle: Option<u64>,
}

impl Default for R21DuplicateCandidateInfo {
    fn default() -> Self {
        Self {
            parsed_ok: false,
            type_code: 0,
            data_size: 0,
            decoded_common_entity_handle: None,
        }
    }
}

fn inspect_r21_duplicate_handle_candidate(
    objects_data: &[u8],
    object: ObjectRef,
    version: &DwgVersion,
) -> R21DuplicateCandidateInfo {
    let record = match parse_object_record_owned(objects_data, object.offset) {
        Ok(record) => record,
        Err(_) => return R21DuplicateCandidateInfo::default(),
    };
    let header = match crate::objects::object_header_r2010::parse_from_record(&record) {
        Ok(header) => header,
        Err(_) => return R21DuplicateCandidateInfo::default(),
    };

    R21DuplicateCandidateInfo {
        parsed_ok: true,
        type_code: header.type_code,
        data_size: header.data_size,
        decoded_common_entity_handle: decode_r21_candidate_common_entity_handle(
            &record, &header, version,
        ),
    }
}

fn decode_r21_candidate_common_entity_handle(
    record: &ObjectRecord<'_>,
    header: &crate::objects::object_header_r2010::ObjectHeaderR2010,
    version: &DwgVersion,
) -> Option<u64> {
    let mut end_bits = resolve_r21_object_data_end_bit_candidates(
        header.data_size,
        header.handle_stream_size_bits,
    );
    if let Some(primary) =
        resolve_r21_object_data_end_bit(header.data_size, header.handle_stream_size_bits)
    {
        end_bits.retain(|candidate| *candidate != primary);
        end_bits.insert(0, primary);
    }

    for end_bit in end_bits {
        let mut reader = record.bit_reader();
        if skip_r21_object_type_prefix(&mut reader).is_err() {
            return None;
        }
        let decoded = if header.type_code == 0x1F2 {
            match version {
                DwgVersion::R2010 => {
                    entities::common::parse_common_entity_header_with_proxy_graphics_r2010(
                        &mut reader,
                        end_bit,
                    )
                    .ok()
                    .map(|(header, _graphics)| header.handle)
                }
                DwgVersion::R2013 | DwgVersion::R2018 => {
                    entities::common::parse_common_entity_header_with_proxy_graphics_r2013(
                        &mut reader,
                        end_bit,
                    )
                    .ok()
                    .map(|(header, _graphics)| header.handle)
                }
                _ => None,
            }
        } else {
            match version {
                DwgVersion::R2010 => {
                    entities::common::parse_common_entity_header_r2010(&mut reader, end_bit)
                        .ok()
                        .map(|header| header.handle)
                }
                DwgVersion::R2013 | DwgVersion::R2018 => {
                    entities::common::parse_common_entity_header_r2013(&mut reader, end_bit)
                        .ok()
                        .map(|header| header.handle)
                }
                _ => None,
            }
        };
        if let Some(decoded) = decoded {
            return Some(decoded);
        }

        if header.type_code != 0x1F2 {
            continue;
        }

        let mut fallback_reader = record.bit_reader();
        if skip_r21_object_type_prefix(&mut fallback_reader).is_err() {
            return None;
        }
        let fallback = match version {
            DwgVersion::R2010 => {
                entities::common::parse_common_entity_header_r2010(&mut fallback_reader, end_bit)
                    .ok()
                    .map(|header| header.handle)
            }
            DwgVersion::R2013 | DwgVersion::R2018 => {
                entities::common::parse_common_entity_header_r2013(&mut fallback_reader, end_bit)
                    .ok()
                    .map(|header| header.handle)
            }
            _ => None,
        };
        if let Some(decoded) = fallback {
            return Some(decoded);
        }
    }

    None
}

fn resolve_r21_object_data_end_bit(data_size: u32, handle_stream_size_bits: u32) -> Option<u32> {
    data_size
        .checked_mul(8)?
        .checked_sub(handle_stream_size_bits)
}

fn resolve_r21_object_data_end_bit_candidates(
    data_size: u32,
    handle_stream_size_bits: u32,
) -> Vec<u32> {
    let total_bits = data_size.saturating_mul(8);
    let bases = [
        total_bits.saturating_sub(handle_stream_size_bits),
        total_bits.saturating_sub(handle_stream_size_bits.saturating_sub(8)),
    ];
    let deltas = [-16i32, -8, 0, 8, 16];

    let mut out = Vec::new();
    for base in bases {
        for delta in deltas {
            let candidate_i64 = i64::from(base) + i64::from(delta);
            if candidate_i64 < 0 {
                continue;
            }
            let Ok(candidate) = u32::try_from(candidate_i64) else {
                continue;
            };
            if candidate > total_bits {
                continue;
            }
            out.push(candidate);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn skip_r21_object_type_prefix(reader: &mut BitReader<'_>) -> Result<()> {
    let _handle_stream_size_bits = reader.read_umc()?;
    let type_code = reader.read_ot_r2010()?;
    if type_code == 0 {
        return Err(DwgError::new(ErrorKind::Format, "object type code is zero"));
    }
    Ok(())
}

pub fn load_objects_section_data(bytes: &[u8], config: &ParseConfig) -> Result<Vec<u8>> {
    load_named_section_data(bytes, config, "AcDb:AcDbObjects")
}

pub fn parse_object_record_from_section_data(
    data: &[u8],
    offset: u32,
) -> Result<ObjectRecord<'static>> {
    parse_object_record_owned(data, offset)
}

/// R2010+ objects: the MS size excludes the MC handle-stream-size field, so the
/// record body must be extended by that field's width (see
/// `objects::object_record::parse_object_record_r2010`).
pub fn parse_object_record_from_section_data_r2010(
    data: &[u8],
    offset: u32,
) -> Result<ObjectRecord<'static>> {
    parse_object_record_owned_r2010(data, offset)
}

pub fn parse_object_record<'a>(
    bytes: &'a [u8],
    offset: u32,
    config: &ParseConfig,
) -> Result<ObjectRecord<'a>> {
    let data = load_objects_section_data(bytes, config)?;
    parse_object_record_from_section_data(&data, offset)
}

pub fn load_dynamic_type_map(bytes: &[u8], config: &ParseConfig) -> Result<HashMap<u16, String>> {
    let data = load_named_section_data(bytes, config, "AcDb:Classes")?;
    let classes = parse_classes_section(&data)?;
    Ok(dynamic_type_map_from_classes(&classes))
}

pub fn load_dynamic_type_class_map(
    bytes: &[u8],
    config: &ParseConfig,
) -> Result<HashMap<u16, ObjectClass>> {
    let data = load_named_section_data(bytes, config, "AcDb:Classes")?;
    let classes = parse_classes_section(&data)?;
    Ok(dynamic_type_class_map_from_classes(&classes))
}

pub fn load_dynamic_type_map_r21(
    bytes: &[u8],
    config: &ParseConfig,
) -> Result<HashMap<u16, String>> {
    let data = load_named_section_data(bytes, config, "AcDb:Classes")?;
    if let Ok(classes) = parse_classes_section_r21(&data) {
        let map = dynamic_type_map_from_classes(&classes);
        if !map.is_empty() {
            return Ok(map);
        }
    }
    match parse_classes_section(&data) {
        Ok(classes) => Ok(dynamic_type_map_from_classes(&classes)),
        Err(_) => Ok(HashMap::new()),
    }
}

pub fn load_dynamic_type_class_map_r21(
    bytes: &[u8],
    config: &ParseConfig,
) -> Result<HashMap<u16, ObjectClass>> {
    let data = load_named_section_data(bytes, config, "AcDb:Classes")?;
    if let Ok(classes) = parse_classes_section_r21(&data) {
        let map = dynamic_type_class_map_from_classes(&classes);
        if !map.is_empty() {
            return Ok(map);
        }
    }
    match parse_classes_section(&data) {
        Ok(classes) => Ok(dynamic_type_class_map_from_classes(&classes)),
        Err(_) => Ok(HashMap::new()),
    }
}

fn dynamic_type_map_from_classes(classes: &[ClassEntry]) -> HashMap<u16, String> {
    let mut map = HashMap::with_capacity(classes.len());
    let has_explicit_codes = classes.iter().any(|entry| entry.class_number >= 500);
    for (idx, class) in classes.iter().enumerate() {
        let code = if has_explicit_codes {
            class.class_number as usize
        } else {
            500usize + idx
        };
        if code > u16::MAX as usize {
            break;
        }
        if !class.dxf_name.is_empty() {
            map.insert(code as u16, class.dxf_name.to_ascii_uppercase());
        }
    }
    map
}

fn dynamic_type_class_map_from_classes(classes: &[ClassEntry]) -> HashMap<u16, ObjectClass> {
    let mut map = HashMap::with_capacity(classes.len());
    let has_explicit_codes = classes.iter().any(|entry| entry.class_number >= 500);
    for (idx, class) in classes.iter().enumerate() {
        let code = if has_explicit_codes {
            class.class_number as usize
        } else {
            500usize + idx
        };
        if code > u16::MAX as usize {
            break;
        }
        let class_kind = match class.item_class_id {
            0x1F2 => ObjectClass::Entity,
            0x1F3 => ObjectClass::Object,
            _ => continue,
        };
        map.insert(code as u16, class_kind);
    }
    map
}

fn load_named_section_data(bytes: &[u8], config: &ParseConfig, name: &str) -> Result<Vec<u8>> {
    let header = read_header_data(bytes)?;
    let page_map = read_page_map(bytes, &header, config)?;
    let section_map = read_section_map(bytes, &header, &page_map, config)?;

    let mut page_lookup = HashMap::with_capacity(page_map.len());
    for entry in page_map {
        if entry.id > 0 {
            page_lookup.insert(entry.id as u32, entry);
        }
    }

    let section = section_map
        .iter()
        .find(|section| section.name == name)
        .ok_or_else(|| DwgError::new(ErrorKind::Format, format!("section not found: {name}")))?;

    load_section_data(bytes, section, &page_lookup, config)
}

fn read_header_data(bytes: &[u8]) -> Result<HeaderData> {
    if bytes.len() < HEADER_OFFSET + HEADER_SIZE {
        return Err(DwgError::new(
            ErrorKind::Format,
            "file too small for R2004 header data",
        ));
    }
    let encrypted = &bytes[HEADER_OFFSET..HEADER_OFFSET + HEADER_SIZE];
    let magic = magic_sequence();
    let mut decrypted = vec![0u8; HEADER_SIZE];
    for (idx, out) in decrypted.iter_mut().enumerate() {
        *out = encrypted[idx] ^ magic[idx];
    }

    let mut reader = ByteReader::new(&decrypted);
    reader.seek(0x50)?;
    let _section_page_map_id = reader.read_u32_le()?;
    let section_page_map_address = reader.read_u64_le()?;
    let section_map_id = reader.read_u32_le()?;
    let _section_page_array_size = reader.read_u32_le()?;
    let _gap_array_size = reader.read_u32_le()?;

    Ok(HeaderData {
        section_page_map_address,
        section_map_id,
    })
}

fn read_system_section(
    bytes: &[u8],
    address: u64,
    expected_signature: u32,
    config: &ParseConfig,
) -> Result<Vec<u8>> {
    let offset = address as usize;
    if offset + 0x14 > bytes.len() {
        return Err(DwgError::new(
            ErrorKind::Format,
            "system section header out of range",
        ));
    }
    let mut reader = ByteReader::new(&bytes[offset..]);
    let header = SystemSectionHeader {
        signature: reader.read_u32_le()?,
        decompressed_size: reader.read_u32_le()?,
        compressed_size: reader.read_u32_le()?,
        compressed_type: reader.read_u32_le()?,
    };
    let _checksum = reader.read_u32_le()?;
    if header.signature != expected_signature {
        return Err(DwgError::new(
            ErrorKind::Format,
            "unexpected system section signature",
        ));
    }
    let data_offset = offset + 0x14;
    let data_end = data_offset
        .checked_add(header.compressed_size as usize)
        .ok_or_else(|| DwgError::new(ErrorKind::Format, "system section size overflow"))?;
    if data_end > bytes.len() {
        return Err(DwgError::new(
            ErrorKind::Format,
            "system section data out of range",
        ));
    }
    let data = &bytes[data_offset..data_end];
    if header.compressed_size == 0 {
        return Ok(Vec::new());
    }
    if u64::from(header.decompressed_size) > config.max_section_bytes {
        return Err(DwgError::new(
            ErrorKind::Format,
            format!(
                "system section size {} exceeds limit {}",
                header.decompressed_size, config.max_section_bytes
            ),
        ));
    }
    match header.compressed_type {
        0x02 => decompress_r18(data, header.decompressed_size as usize),
        _ => Err(DwgError::not_implemented(
            "unsupported R2004 system section compression type",
        )),
    }
}

fn read_page_map(
    bytes: &[u8],
    header: &HeaderData,
    config: &ParseConfig,
) -> Result<Vec<PageMapEntry>> {
    let page_map_addr = header
        .section_page_map_address
        .checked_add(0x100)
        .ok_or_else(|| DwgError::new(ErrorKind::Format, "section page map address overflow"))?;
    let data = read_system_section(bytes, page_map_addr, SECTION_PAGE_MAP_MAGIC, config)?;
    let mut reader = ByteReader::new(&data);
    let mut page_address: u64 = 0x100;
    let mut entries = Vec::new();

    while reader.remaining() >= 8 {
        let id = reader.read_i32_le()?;
        let size = reader.read_u32_le()?;
        let entry = PageMapEntry {
            id,
            address: page_address,
        };
        page_address = page_address
            .checked_add(size as u64)
            .ok_or_else(|| DwgError::new(ErrorKind::Format, "page map address overflow"))?;
        if id < 0 {
            if reader.remaining() < 16 {
                return Err(DwgError::new(
                    ErrorKind::Format,
                    "page map gap entry truncated",
                ));
            }
            reader.skip(16)?;
        }
        entries.push(entry);
    }

    Ok(entries)
}

fn read_section_map(
    bytes: &[u8],
    header: &HeaderData,
    page_map: &[PageMapEntry],
    config: &ParseConfig,
) -> Result<Vec<SectionEntry>> {
    let section_map_page = page_map
        .iter()
        .find(|entry| entry.id == header.section_map_id as i32)
        .ok_or_else(|| {
            DwgError::new(ErrorKind::Format, "section map page not found in page map")
        })?;
    let data = read_system_section(bytes, section_map_page.address, SECTION_MAP_MAGIC, config)?;
    parse_section_map_data(&data)
}

fn parse_section_map_data(data: &[u8]) -> Result<Vec<SectionEntry>> {
    let mut reader = ByteReader::new(data);
    if reader.remaining() < 20 {
        return Err(DwgError::new(
            ErrorKind::Format,
            "section map header truncated",
        ));
    }
    let section_entry_count = reader.read_u32_le()? as usize;
    let _x02 = reader.read_u32_le()?;
    let _x00007400 = reader.read_u32_le()?;
    let _x00 = reader.read_u32_le()?;
    let _unknown = reader.read_u32_le()?;

    if section_entry_count > reader.remaining() / SECTION_ENTRY_SIZE {
        return Err(DwgError::new(
            ErrorKind::Format,
            "section count exceeds remaining section map data",
        ));
    }
    let mut sections = Vec::with_capacity(section_entry_count);
    for _ in 0..section_entry_count {
        if reader.remaining() < SECTION_ENTRY_SIZE {
            return Err(DwgError::new(ErrorKind::Format, "section entry truncated"));
        }
        let size = reader.read_u64_le()?;
        let page_count = reader.read_u32_le()? as usize;
        let max_decompressed_size = reader.read_u32_le()?;
        let _unknown = reader.read_u32_le()?;
        let compressed = reader.read_u32_le()?;
        let _section_id = reader.read_u32_le()?;
        let encrypted = reader.read_u32_le()?;
        let name_bytes = reader.read_bytes(64)?;
        let name = read_cstring(name_bytes);

        if page_count > reader.remaining() / SECTION_PAGE_INFO_SIZE {
            return Err(DwgError::new(
                ErrorKind::Format,
                "page count exceeds remaining section map data",
            ));
        }
        let mut pages = Vec::with_capacity(page_count);
        for _ in 0..page_count {
            let page_id = reader.read_u32_le()?;
            let _data_size = reader.read_u32_le()?;
            let start_offset = reader.read_u64_le()?;
            pages.push(SectionPageInfo {
                page_id,
                start_offset,
            });
        }

        sections.push(SectionEntry {
            size,
            max_decompressed_size,
            compressed,
            encrypted,
            name,
            pages,
        });
    }

    Ok(sections)
}

fn load_section_data(
    bytes: &[u8],
    section: &SectionEntry,
    page_map: &HashMap<u32, PageMapEntry>,
    config: &ParseConfig,
) -> Result<Vec<u8>> {
    if section.encrypted == 1 {
        return Err(DwgError::not_implemented(
            "encrypted R2004 sections are not supported",
        ));
    }
    let page_size = section.max_decompressed_size as usize;
    let page_starts = section_page_starts(section, page_size, config.max_section_bytes)?;
    let total_size = page_starts
        .last()
        .map_or(Some(0), |start| start.checked_add(page_size))
        .ok_or_else(|| DwgError::new(ErrorKind::Format, "section size overflow"))?;
    if total_size as u64 > config.max_section_bytes {
        return Err(DwgError::new(
            ErrorKind::Format,
            format!(
                "section size {} exceeds limit {}",
                total_size, config.max_section_bytes
            ),
        ));
    }
    if total_size == 0 {
        return Ok(Vec::new());
    }
    let mut output = vec![0u8; total_size];

    for (page_idx, page) in section.pages.iter().enumerate() {
        let entry = page_map.get(&page.page_id).ok_or_else(|| {
            DwgError::new(ErrorKind::Format, "section page not found in page map")
        })?;
        let page_offset = entry.address as usize;
        if page_offset + 32 > bytes.len() {
            return Err(DwgError::new(
                ErrorKind::Format,
                "data section header out of range",
            ));
        }
        let header_bytes =
            decrypt_data_section_header(&bytes[page_offset..page_offset + 32], entry.address)?;
        let header = parse_data_section_header(&header_bytes)?;
        if header.signature != DATA_SECTION_MAGIC {
            return Err(DwgError::new(
                ErrorKind::Format,
                "invalid data section signature",
            ));
        }
        let data_offset = page_offset + 32;
        let data_end = data_offset
            .checked_add(header.compressed_size as usize)
            .ok_or_else(|| DwgError::new(ErrorKind::Format, "data section size overflow"))?;
        if data_end > bytes.len() {
            return Err(DwgError::new(
                ErrorKind::Format,
                "data section data out of range",
            ));
        }
        let data = &bytes[data_offset..data_end];
        let decompressed = if section.compressed == 2 {
            decompress_r18(data, section.max_decompressed_size as usize)?
        } else {
            data.to_vec()
        };

        let start = page_starts[page_idx];
        if start >= output.len() {
            continue;
        }
        let end = (start + decompressed.len()).min(output.len());
        output[start..end].copy_from_slice(&decompressed[..end - start]);
    }

    Ok(output)
}

/// Where each page of a section starts in the data of the section.
///
/// The section map states the start of every page. Pages usually follow each
/// other, one page size apart, but a section with unused ranges (the data
/// store `AcDb:AcDsPrototype_1b`) has no pages for those ranges: the data
/// between two pages is then zero. Starts that do not increase from page to
/// page, or that put the end of the section beyond `max_section_bytes`, are
/// not trusted, and the pages are taken to follow each other.
fn section_page_starts(
    section: &SectionEntry,
    page_size: usize,
    max_section_bytes: u64,
) -> Result<Vec<usize>> {
    let stated: Option<Vec<usize>> = section
        .pages
        .iter()
        .map(|page| usize::try_from(page.start_offset).ok())
        .collect();
    if let Some(stated) = stated {
        let increasing = stated.windows(2).all(|pair| pair[0] < pair[1]);
        let end = stated
            .last()
            .map_or(Some(0), |start| start.checked_add(page_size));
        let within_limit = end.is_some_and(|end| end as u64 <= max_section_bytes);
        if increasing && within_limit {
            return Ok(stated);
        }
    }
    (0..section.pages.len())
        .map(|index| {
            index
                .checked_mul(page_size)
                .ok_or_else(|| DwgError::new(ErrorKind::Format, "section page offset overflow"))
        })
        .collect()
}

fn decrypt_data_section_header(bytes: &[u8], offset: u64) -> Result<[u8; 32]> {
    if bytes.len() < 32 {
        return Err(DwgError::new(
            ErrorKind::Format,
            "data section header truncated",
        ));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes[..32]);
    let mask = 0x4164_536B_u32 ^ (offset as u32);
    for chunk in out.chunks_exact_mut(4) {
        let value = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) ^ mask;
        chunk.copy_from_slice(&value.to_le_bytes());
    }
    Ok(out)
}

fn parse_data_section_header(bytes: &[u8; 32]) -> Result<DataSectionHeader> {
    let mut reader = ByteReader::new(bytes);
    let signature = reader.read_u32_le()?;
    let _data_type = reader.read_u32_le()?;
    let compressed_size = reader.read_u32_le()?;
    let _decompressed_size = reader.read_u32_le()?;
    let _start_offset = reader.read_u32_le()?;
    let _page_header_checksum = reader.read_u32_le()?;
    let _data_checksum = reader.read_u32_le()?;
    let _unknown = reader.read_u32_le()?;
    Ok(DataSectionHeader {
        signature,
        compressed_size,
    })
}

fn record_no_for_name(name: &str) -> u8 {
    match name {
        "AcDb:Header" => 0,
        "AcDb:Classes" => 1,
        "AcDb:Handles" => 2,
        "AcDb:Template" => 4,
        _ => 255,
    }
}

fn read_cstring(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).to_string()
}

fn magic_sequence() -> [u8; HEADER_SIZE] {
    let mut seq = [0u8; HEADER_SIZE];
    let mut randseed: u32 = 1;
    for byte in seq.iter_mut() {
        randseed = randseed.wrapping_mul(0x343fd);
        randseed = randseed.wrapping_add(0x269ec3);
        *byte = (randseed >> 16) as u8;
    }
    seq
}

fn parse_classes_section(data: &[u8]) -> Result<Vec<ClassEntry>> {
    let mut reader = BitReader::new(data);

    let sentinel_before = reader.read_rcs(SENTINEL_CLASSES_BEFORE.len())?;
    if sentinel_before.as_slice() != SENTINEL_CLASSES_BEFORE {
        return Err(DwgError::new(
            ErrorKind::Format,
            "AcDb:Classes sentinel(before) mismatch",
        ));
    }

    let size = reader.read_rl(Endian::Little)? as usize;
    let max_class_number = reader.read_bs()?;
    let _zero0 = reader.read_rc()?;
    let _zero1 = reader.read_rc()?;
    let _bit_flag = reader.read_b()?;

    let mut classes = Vec::new();
    while reader.get_pos().0 <= size {
        let class_number = reader.read_bs()?;
        let _proxy_flags = reader.read_bs()?;
        let _app_name = reader.read_tv()?;
        let _cpp_name = reader.read_tv()?;
        let dxf_name = reader.read_tv()?;
        let _was_a_zombie = reader.read_b()?;
        let item_class_id = reader.read_bs()?;
        let _number_of_objects = reader.read_bl()?;
        // Bit longs, as in the later versions (`parse_classes_section_r21`).
        // Read as bit shorts, a value above 255 took 16 bits of its 32 and
        // every class after it was lost.
        let _dwg_version = reader.read_bl()?;
        let _maintenance_version = reader.read_bl()?;
        let _unknown0 = reader.read_bl()?;
        let _unknown1 = reader.read_bl()?;

        classes.push(ClassEntry {
            class_number,
            item_class_id,
            dxf_name,
        });

        if class_number == max_class_number {
            break;
        }
    }

    let _crc = reader.read_crc()?;
    let sentinel_after = reader.read_rcs(SENTINEL_CLASSES_AFTER.len())?;
    if sentinel_after.as_slice() != SENTINEL_CLASSES_AFTER && classes.is_empty() {
        return Err(DwgError::new(
            ErrorKind::Format,
            "AcDb:Classes sentinel(after) mismatch",
        ));
    }

    Ok(classes)
}

#[cfg(test)]
mod classes_section_tests {
    use super::{parse_classes_section, SENTINEL_CLASSES_AFTER, SENTINEL_CLASSES_BEFORE};
    use crate::bit::{BitWriter, Endian};

    /// How a test writes the DWG version and the maintenance version of a
    /// class.
    #[derive(Clone, Copy)]
    enum Versions {
        /// The DWG version 33 and this maintenance version, as bit longs.
        Maintenance(u32),
        /// Both fields as the two-bit code `11` alone: 0 as a bit long, 256
        /// as a bit short. `write_bl` never writes this code.
        Code11,
    }
    use Versions::{Code11, Maintenance};

    /// An R2004 classes section with the classes `(number, DXF name, version
    /// fields)`; `size` is the byte count the section states.
    fn classes_section(classes: &[(u16, &str, Versions)], size: u32) -> Vec<u8> {
        let mut writer = BitWriter::new();
        writer
            .write_rcs(&SENTINEL_CLASSES_BEFORE)
            .expect("sentinel");
        writer.write_rl(Endian::Little, size).expect("size");
        let max_class_number = classes.last().map_or(0, |class| class.0);
        writer.write_bs(max_class_number).expect("max class number");
        writer.write_rc(0).expect("zero");
        writer.write_rc(0).expect("zero");
        writer.write_b(1).expect("bit flag");
        for (number, dxf_name, versions) in classes {
            writer.write_bs(*number).expect("class number");
            writer.write_bs(0).expect("proxy flags");
            writer.write_tv("App").expect("application name");
            writer.write_tv("AcDbName").expect("class name");
            writer.write_tv(dxf_name).expect("DXF name");
            writer.write_b(0).expect("was a zombie");
            writer.write_bs(0x1F3).expect("item class id");
            writer.write_bl(1).expect("number of objects");
            match versions {
                Maintenance(value) => {
                    writer.write_bl(33).expect("DWG version");
                    writer.write_bl(*value).expect("maintenance version");
                }
                Code11 => {
                    writer.write_bb(0b11).expect("DWG version");
                    writer.write_bb(0b11).expect("maintenance version");
                }
            }
            writer.write_bl(0).expect("unknown");
            writer.write_bl(0).expect("unknown");
        }
        writer.write_crc_zero().expect("crc");
        writer.write_rcs(&SENTINEL_CLASSES_AFTER).expect("sentinel");
        writer.into_bytes()
    }

    /// The section with the size it states set to its true byte count.
    fn sized_section(classes: &[(u16, &str, Versions)]) -> Vec<u8> {
        // Build it once to learn the size.
        let size = classes_section(classes, 0).len() as u32;
        classes_section(classes, size)
    }

    fn parsed(classes: &[(u16, &str, Versions)]) -> Vec<(u16, String)> {
        parse_classes_section(&sized_section(classes))
            .expect("parse")
            .into_iter()
            .map(|class| (class.class_number, class.dxf_name))
            .collect()
    }

    fn first_second_third() -> Vec<(u16, String)> {
        vec![
            (500, "FIRST".to_string()),
            (501, "SECOND".to_string()),
            (502, "THIRD".to_string()),
        ]
    }

    #[test]
    fn class_with_a_version_above_255_does_not_lose_the_classes_after_it() {
        let classes = [
            (500, "FIRST", Maintenance(0)),
            (501, "SECOND", Maintenance(329)),
            (502, "THIRD", Maintenance(70_000)),
        ];
        assert_eq!(parsed(&classes), first_second_third());
    }

    #[test]
    fn classes_with_small_versions_are_read_as_before() {
        let classes = [
            (500, "FIRST", Maintenance(0)),
            (501, "SECOND", Maintenance(20)),
            (502, "THIRD", Maintenance(255)),
        ];
        assert_eq!(parsed(&classes), first_second_third());
    }

    #[test]
    fn version_fields_with_the_code_11_keep_the_classes_after_them() {
        // A bit short takes the code `11` in two bits as a bit long does, so
        // this test holds with the old read as well: it pins the code, not
        // the fix.
        let classes = [
            (500, "FIRST", Code11),
            (501, "SECOND", Maintenance(20)),
            (502, "THIRD", Code11),
        ];
        assert_eq!(parsed(&classes), first_second_third());
    }

    #[test]
    fn section_cut_short_is_an_error_at_every_length() {
        // The maintenance version of the first class takes 34 bits, so some
        // of the cuts fall inside a bit long.
        let section =
            sized_section(&[(500, "FIRST", Maintenance(70_000)), (501, "SECOND", Code11)]);
        assert_eq!(parse_classes_section(&section).expect("whole").len(), 2);
        for len in 0..section.len() {
            assert!(
                parse_classes_section(&section[..len]).is_err(),
                "cut at {len} of {}",
                section.len()
            );
        }
    }
}

fn parse_classes_section_r21(data: &[u8]) -> Result<Vec<ClassEntry>> {
    let mut reader = BitReader::new(data);

    let sentinel_before = reader.read_rcs(SENTINEL_CLASSES_BEFORE.len())?;
    if sentinel_before.as_slice() != SENTINEL_CLASSES_BEFORE {
        return Err(DwgError::new(
            ErrorKind::Format,
            "AcDb:Classes sentinel(before) mismatch",
        ));
    }

    let size = reader.read_rl(Endian::Little)? as usize;
    let total_bits = u32::try_from(data.len().saturating_mul(8)).unwrap_or(u32::MAX);
    let header = parse_r21_classes_header_candidates(&reader, size, total_bits)?;
    reader = header.reader;
    let absolute_end_bit = header.absolute_end_bit;
    let max_class_number = header.max_class_number;

    let mut classes = Vec::new();
    while reader.get_pos().0 <= size {
        let class_number = reader.read_bs()?;
        let _proxy_flags = reader.read_bs()?;
        let dxf_name = String::new();
        let _was_a_zombie = reader.read_b()?;
        let item_class_id = reader.read_bs()?;
        let _number_of_objects = reader.read_bl()?;
        let _dwg_version = reader.read_bl()?;
        let _maintenance_version = reader.read_bl()?;
        let _unknown0 = reader.read_bl()?;
        let _unknown1 = reader.read_bl()?;

        classes.push(ClassEntry {
            class_number,
            item_class_id,
            dxf_name,
        });

        if class_number == max_class_number {
            break;
        }
    }

    if let Some((candidate_classes, validated_end_bit)) =
        parse_r21_class_names_best_candidate(&reader, &classes, absolute_end_bit)
    {
        classes = candidate_classes;
        if let Some(end_bit) = validated_end_bit {
            reader.set_bit_pos(end_bit);
            let _crc = reader.read_crc()?;
            let sentinel_after = reader.read_rcs(SENTINEL_CLASSES_AFTER.len())?;
            if sentinel_after.as_slice() != SENTINEL_CLASSES_AFTER && classes.is_empty() {
                return Err(DwgError::new(
                    ErrorKind::Format,
                    "AcDb:Classes sentinel(after) mismatch",
                ));
            }
            return Ok(classes);
        }
        if classes.iter().any(|class| !class.dxf_name.is_empty()) {
            return Ok(classes);
        }
    }

    let _crc = reader.read_crc()?;
    let sentinel_after = reader.read_rcs(SENTINEL_CLASSES_AFTER.len())?;
    if sentinel_after.as_slice() != SENTINEL_CLASSES_AFTER {
        return Err(DwgError::new(
            ErrorKind::Format,
            "AcDb:Classes sentinel(after) mismatch",
        ));
    }

    Ok(classes)
}

fn parse_r21_class_names_best_candidate(
    numeric_end_reader: &BitReader<'_>,
    template_classes: &[ClassEntry],
    absolute_end_bit: u32,
) -> Option<(Vec<ClassEntry>, Option<u32>)> {
    let mut start_candidates = Vec::new();
    let direct_start = numeric_end_reader.tell_bits() as u32;
    push_r21_class_name_start_candidates(&mut start_candidates, direct_start);
    if let Some((stream_start_bit, _stream_end_bit)) =
        resolve_r21_string_stream_range(numeric_end_reader, absolute_end_bit)
    {
        push_r21_class_name_start_candidates(&mut start_candidates, stream_start_bit);
    }

    let mut best: Option<(i32, Vec<ClassEntry>, Option<u32>)> = None;
    for start_bit in start_candidates {
        let mut candidate_reader = numeric_end_reader.clone();
        candidate_reader.set_bit_pos(start_bit);
        let mut candidate_classes = template_classes.to_vec();
        if fill_r21_class_names_from_reader(&mut candidate_reader, &mut candidate_classes).is_err()
        {
            continue;
        }
        let mut score = score_r21_class_names(&candidate_classes);
        let mut validated_end_bit = None;
        let mut end_candidates = vec![candidate_reader.tell_bits() as u32];
        if absolute_end_bit > 0 && !end_candidates.contains(&absolute_end_bit) {
            end_candidates.push(absolute_end_bit);
        }
        for end_bit in end_candidates {
            let mut end_reader = numeric_end_reader.clone();
            end_reader.set_bit_pos(end_bit);
            let Ok(_crc) = end_reader.read_crc() else {
                continue;
            };
            let Ok(sentinel_after) = end_reader.read_rcs(SENTINEL_CLASSES_AFTER.len()) else {
                continue;
            };
            if sentinel_after.as_slice() == SENTINEL_CLASSES_AFTER {
                score += 64;
                validated_end_bit = Some(end_bit);
                break;
            }
        }
        match &best {
            Some((best_score, ..)) if score <= *best_score => {}
            _ => best = Some((score, candidate_classes, validated_end_bit)),
        }
    }

    best.map(|(_score, classes, validated_end_bit)| (classes, validated_end_bit))
}

fn parse_r21_classes_header_candidates<'a>(
    reader: &BitReader<'a>,
    size: usize,
    total_bits: u32,
) -> Result<R21ClassesHeaderCandidate<'a>> {
    let mut best: Option<R21ClassesHeaderCandidate<'a>> = None;
    let mut first_err: Option<DwgError> = None;

    for has_high32_size in [false, true] {
        let mut candidate_reader = reader.clone();
        let high32 = if has_high32_size {
            match candidate_reader.read_rl(Endian::Little) {
                Ok(value) => value,
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                    continue;
                }
            }
        } else {
            0
        };
        let low32 = match candidate_reader.read_rl(Endian::Little) {
            Ok(value) => value,
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
                continue;
            }
        };
        let max_class_number = match candidate_reader.read_bs() {
            Ok(value) => value,
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
                continue;
            }
        };
        let zero0 = match candidate_reader.read_rc() {
            Ok(value) => value,
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
                continue;
            }
        };
        let zero1 = match candidate_reader.read_rc() {
            Ok(value) => value,
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
                continue;
            }
        };
        let bit_flag = match candidate_reader.read_b() {
            Ok(value) => value,
            Err(err) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
                continue;
            }
        };

        let absolute_end_bit_u64 = 20u64
            .saturating_mul(8)
            .saturating_add(u64::from(low32))
            .saturating_add(u64::from(high32) << 32);
        let absolute_end_bit = u32::try_from(absolute_end_bit_u64).ok();

        let mut score = 0i32;
        if zero0 == 0 {
            score += 8;
        } else {
            score -= 16;
        }
        if zero1 == 0 {
            score += 8;
        } else {
            score -= 16;
        }
        if bit_flag == 1 {
            score += 8;
        } else {
            score -= 8;
        }
        if (500..=4096).contains(&max_class_number) {
            score += 24;
        } else if max_class_number > 0 {
            score -= 8;
        } else {
            score -= 24;
        }
        if has_high32_size {
            score += 4;
        }
        if let Some(end_bit) = absolute_end_bit {
            if end_bit > candidate_reader.tell_bits() as u32 && end_bit <= total_bits {
                score += 8;
            } else {
                score -= 8;
            }
        } else {
            score -= 12;
        }

        let mut probe_reader = candidate_reader.clone();
        let mut last_class_number: Option<u16> = None;
        for _ in 0..8usize {
            if probe_reader.get_pos().0 > size {
                break;
            }
            let Ok(class_number) = probe_reader.read_bs() else {
                break;
            };
            let Ok(_proxy_flags) = probe_reader.read_bs() else {
                break;
            };
            let Ok(_was_a_zombie) = probe_reader.read_b() else {
                break;
            };
            let Ok(item_class_id) = probe_reader.read_bs() else {
                break;
            };
            let Ok(_number_of_objects) = probe_reader.read_bl() else {
                break;
            };
            let Ok(_dwg_version) = probe_reader.read_bl() else {
                break;
            };
            let Ok(_maintenance_version) = probe_reader.read_bl() else {
                break;
            };
            let Ok(_unknown0) = probe_reader.read_bl() else {
                break;
            };
            let Ok(_unknown1) = probe_reader.read_bl() else {
                break;
            };

            if (500..=4096).contains(&class_number) {
                score += 6;
            } else {
                score -= 6;
            }
            if item_class_id == 0x1F2 || item_class_id == 0x1F3 {
                score += 4;
            } else {
                score -= 4;
            }
            if let Some(last) = last_class_number {
                if class_number == last.saturating_add(1) {
                    score += 4;
                }
            }
            last_class_number = Some(class_number);
        }

        let Some(absolute_end_bit) = absolute_end_bit else {
            continue;
        };
        let candidate = R21ClassesHeaderCandidate {
            reader: candidate_reader,
            absolute_end_bit,
            max_class_number,
            score,
        };
        match &best {
            Some(best_candidate) if candidate.score <= best_candidate.score => {}
            _ => best = Some(candidate),
        }
    }

    best.ok_or_else(|| {
        first_err.unwrap_or_else(|| {
            DwgError::new(
                ErrorKind::Format,
                "failed to parse R21 classes section header",
            )
        })
    })
}

fn push_r21_class_name_start_candidates(out: &mut Vec<u32>, start_bit: u32) {
    for delta in [-16i32, -8, -4, 0, 4, 8, 16] {
        let candidate = i64::from(start_bit) + i64::from(delta);
        if candidate < 0 {
            continue;
        }
        let Ok(candidate) = u32::try_from(candidate) else {
            continue;
        };
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    }
}

fn fill_r21_class_names_from_reader(
    reader: &mut BitReader<'_>,
    classes: &mut [ClassEntry],
) -> Result<()> {
    for class in classes {
        let _app_name = read_tu(reader)?;
        let _cpp_name = read_tu(reader)?;
        class.dxf_name = read_tu(reader)?;
    }
    Ok(())
}

fn score_r21_class_names(classes: &[ClassEntry]) -> i32 {
    classes
        .iter()
        .map(|class| score_r21_class_name(&class.dxf_name))
        .sum()
}

fn score_r21_class_name(name: &str) -> i32 {
    if name.is_empty() {
        return -16;
    }
    let mut score = 0i32;
    for ch in name.chars() {
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            score += 4;
        } else if matches!(ch, '_' | '$' | '*') {
            score += 2;
        } else if ch.is_ascii_lowercase() {
            score += 1;
        } else if ch.is_ascii_whitespace() {
            score -= 1;
        } else if ch.is_ascii_control() || ch == '\u{FFFD}' {
            score -= 12;
        } else {
            score -= 4;
        }
    }
    score
}

fn resolve_r21_string_stream_range(
    base_reader: &BitReader<'_>,
    absolute_end_bit: u32,
) -> Option<(u32, u32)> {
    const STRING_STREAM_METADATA_BITS: u32 = 16 * 8;

    if absolute_end_bit <= 1 {
        return None;
    }

    let mut present_reader = base_reader.clone();
    present_reader.set_bit_pos(absolute_end_bit.saturating_sub(1));
    if present_reader.read_b().ok()? == 0 {
        return None;
    }

    let mut size_field_start = absolute_end_bit.checked_sub(STRING_STREAM_METADATA_BITS)?;
    let mut size_reader = base_reader.clone();
    size_reader.set_bit_pos(size_field_start);
    let low_size = u32::from(size_reader.read_rs(Endian::Little).ok()? as u16);

    let mut stream_size_bits = low_size;
    if (stream_size_bits & 0x8000) != 0 {
        size_field_start = size_field_start.checked_sub(STRING_STREAM_METADATA_BITS)?;
        let mut hi_reader = base_reader.clone();
        hi_reader.set_bit_pos(size_field_start);
        let high_size = u32::from(hi_reader.read_rs(Endian::Little).ok()? as u16);
        stream_size_bits = (stream_size_bits & 0x7FFF) | (high_size << 15);
    }

    let stream_start_bit = size_field_start.checked_sub(stream_size_bits)?;
    if stream_start_bit >= size_field_start {
        return None;
    }
    if u64::from(size_field_start) > base_reader.total_bits() {
        return None;
    }
    Some((stream_start_bit, size_field_start))
}

fn read_tu(reader: &mut BitReader<'_>) -> Result<String> {
    let length = reader.read_bs()? as usize;
    let mut units = Vec::with_capacity(length);
    for _ in 0..length {
        units.push(reader.read_rs(Endian::Little)?);
    }
    Ok(String::from_utf16_lossy(&units))
}

fn parse_object_map_handles(bytes: &[u8], config: &ParseConfig) -> Result<ObjectIndex> {
    let mut reader = ByteReader::new(bytes);
    let mut objects = Vec::new();

    // Set at each Handles-page boundary before first use (absolute first
    // handleoff/offset). Uninitialised until then avoids unused_assignments.
    let mut last_handle: u64;
    let mut last_offset: i64;
    loop {
        if reader.remaining() < 2 {
            break;
        }

        let section_size = read_u16_be(&mut reader)? as usize;
        if section_size == 2 {
            break;
        }
        if section_size < 2 {
            return Err(DwgError::new(
                ErrorKind::Format,
                format!("invalid AcDb:Handles block size {section_size}"),
            ));
        }
        if reader.remaining() < section_size - 2 {
            return Err(DwgError::new(
                ErrorKind::Format,
                "AcDb:Handles block exceeds remaining bytes",
            )
            .with_offset(reader.tell()));
        }

        let start = reader.tell();
        // Each Handles page encodes the first handleoff as an *absolute*
        // handle and the first offset as absolute. Reset both accumulators
        // at the page boundary (AC1032 multi-page AC1032 maps: continuing the handle across
        // pages doubled page-start absolute handleoffs from object 548 on).
        last_handle = 0;
        last_offset = 0;

        while (reader.tell() - start) < (section_size as u64 - 2) {
            let prev_handle = last_handle;
            let prev_offset = last_offset;
            let delta_handle = read_unsigned_modular_char(&mut reader)?;
            last_handle = last_handle.checked_add(delta_handle).ok_or_else(|| {
                DwgError::new(ErrorKind::Format, "AcDb:Handles handle overflow")
                    .with_offset(reader.tell())
            })?;
            last_offset += read_modular_char(&mut reader)?;

            if last_offset < 0 {
                if config.strict {
                    return Err(DwgError::new(
                        ErrorKind::Format,
                        "AcDb:Handles contains negative handle or offset",
                    )
                    .with_offset(reader.tell()));
                }
                // Keep decoding in permissive mode; corrupted deltas are observed in
                // the wild and pydwg continues scanning the stream.
                last_handle = prev_handle;
                last_offset = prev_offset;
                continue;
            }
            if last_offset > u32::MAX as i64 {
                if config.strict {
                    return Err(DwgError::new(
                        ErrorKind::Format,
                        "AcDb:Handles offset exceeds u32 range",
                    )
                    .with_offset(reader.tell()));
                }
                // A >4GB single jump is implausible for a real file rather
                // than an ordinary signed-delta artifact, so this one is
                // still skipped rather than pushed with a wrapped value.
                last_offset = prev_offset;
                continue;
            }

            objects.push(ObjectRef {
                handle: Handle(last_handle),
                offset: last_offset as u32,
            });

            if objects.len() as u32 > config.max_objects {
                return Err(DwgError::new(
                    ErrorKind::Format,
                    format!("object count exceeds limit {}", config.max_objects),
                ));
            }
        }

        if reader.remaining() < 2 {
            break;
        }
        let _crc = read_u16_be(&mut reader)?;
    }

    Ok(ObjectIndex::from_objects(objects))
}

fn read_u16_be(reader: &mut ByteReader<'_>) -> Result<u16> {
    let hi = reader.read_u8()? as u16;
    let lo = reader.read_u8()? as u16;
    Ok((hi << 8) | lo)
}

fn decompress_r18(src: &[u8], dst_size: usize) -> Result<Vec<u8>> {
    let mut dst = vec![0u8; dst_size];
    let mut dst_idx: usize = 0;
    let mut cursor = Cursor::new(src);

    let (literal_len, mut opcode1) = read_literal_length(&mut cursor)?;
    dst_idx = copy_literal(&mut dst, dst_idx, src, &mut cursor, literal_len)?;

    while cursor.pos < src.len() {
        if opcode1 == 0x00 {
            opcode1 = cursor.read_u8()?;
        }

        let (compressed_bytes, compressed_offset, next_literal_len, next_opcode1) = match opcode1 {
            0x10 => {
                let comp_bytes = read_long_compression_offset(&mut cursor)? + 9;
                let (offset, literal_count) = read_two_byte_offset(&mut cursor)?;
                let offset = offset + 0x3FFF;
                let (literal_len, next_opcode1) = if literal_count == 0 {
                    read_literal_length(&mut cursor)?
                } else {
                    (literal_count, 0x00)
                };
                (comp_bytes, offset, literal_len, next_opcode1)
            }
            0x11 => break,
            0x12..=0x1F => {
                let comp_bytes = (opcode1 & 0x0F) as usize + 2;
                let (offset, literal_count) = read_two_byte_offset(&mut cursor)?;
                let offset = offset + 0x3FFF;
                let (literal_len, next_opcode1) = if literal_count == 0 {
                    read_literal_length(&mut cursor)?
                } else {
                    (literal_count, 0x00)
                };
                (comp_bytes, offset, literal_len, next_opcode1)
            }
            0x20 => {
                let comp_bytes = read_long_compression_offset(&mut cursor)? + 0x21;
                let (offset, literal_count) = read_two_byte_offset(&mut cursor)?;
                let (literal_len, next_opcode1) = if literal_count == 0 {
                    read_literal_length(&mut cursor)?
                } else {
                    (literal_count, 0x00)
                };
                (comp_bytes, offset, literal_len, next_opcode1)
            }
            0x21..=0x3F => {
                let comp_bytes = (opcode1 - 0x1E) as usize;
                let (offset, literal_count) = read_two_byte_offset(&mut cursor)?;
                let (literal_len, next_opcode1) = if literal_count == 0 {
                    read_literal_length(&mut cursor)?
                } else {
                    (literal_count, 0x00)
                };
                (comp_bytes, offset, literal_len, next_opcode1)
            }
            0x40..=0xFF => {
                let comp_bytes = ((opcode1 & 0xF0) >> 4) as usize - 1;
                let opcode2 = cursor.read_u8()? as usize;
                let offset = (opcode2 << 2) | ((opcode1 as usize & 0x0C) >> 2);
                if opcode1 & 0x03 != 0 {
                    let literal_len = (opcode1 & 0x03) as usize;
                    (comp_bytes, offset, literal_len, 0x00)
                } else {
                    let (literal_len, next_opcode1) = read_literal_length(&mut cursor)?;
                    (comp_bytes, offset, literal_len, next_opcode1)
                }
            }
            _ => {
                return Err(DwgError::new(
                    ErrorKind::Format,
                    "invalid R2004 compression opcode",
                ))
            }
        };

        dst_idx = copy_decompressed(&mut dst, dst_idx, compressed_offset + 1, compressed_bytes)?;
        dst_idx = copy_literal(&mut dst, dst_idx, src, &mut cursor, next_literal_len)?;
        opcode1 = next_opcode1;
    }

    if dst.len() > dst_size {
        dst.truncate(dst_size);
    } else if dst.len() < dst_size {
        dst.resize(dst_size, 0);
    }

    Ok(dst)
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_u8(&mut self) -> Result<u8> {
        if self.pos >= self.data.len() {
            return Err(DwgError::new(
                ErrorKind::Decode,
                "unexpected end of compressed stream",
            ));
        }
        let value = self.data[self.pos];
        self.pos += 1;
        Ok(value)
    }
}

fn read_literal_length(cursor: &mut Cursor<'_>) -> Result<(usize, u8)> {
    let mut opcode1 = 0u8;
    let mut length = 0usize;
    let byte = cursor.read_u8()?;
    if (0x01..=0x0F).contains(&byte) {
        length = byte as usize + 3;
    } else if byte & 0xF0 != 0 {
        opcode1 = byte;
    } else if byte == 0x00 {
        length = 0x0F;
        let mut b = cursor.read_u8()?;
        while b == 0x00 {
            length += 0xFF;
            b = cursor.read_u8()?;
        }
        length += b as usize + 3;
    }
    Ok((length, opcode1))
}

fn read_long_compression_offset(cursor: &mut Cursor<'_>) -> Result<usize> {
    let mut value = 0usize;
    let mut byte = cursor.read_u8()?;
    if byte == 0x00 {
        value = 0xFF;
        byte = cursor.read_u8()?;
        while byte == 0x00 {
            value += 0xFF;
            byte = cursor.read_u8()?;
        }
    }
    Ok(value + byte as usize)
}

fn read_two_byte_offset(cursor: &mut Cursor<'_>) -> Result<(usize, usize)> {
    let byte1 = cursor.read_u8()?;
    let byte2 = cursor.read_u8()?;
    let value = (byte1 as usize >> 2) | ((byte2 as usize) << 6);
    let literal_count = (byte1 & 0x03) as usize;
    Ok((value, literal_count))
}

fn copy_literal(
    dst: &mut Vec<u8>,
    dst_idx: usize,
    src: &[u8],
    cursor: &mut Cursor<'_>,
    length: usize,
) -> Result<usize> {
    if length == 0 {
        return Ok(dst_idx);
    }
    let end = cursor.pos + length;
    if end > src.len() {
        return Err(DwgError::new(
            ErrorKind::Decode,
            "literal run exceeds compressed data",
        ));
    }
    ensure_len(dst, dst_idx + length);
    dst[dst_idx..dst_idx + length].copy_from_slice(&src[cursor.pos..end]);
    cursor.pos = end;
    Ok(dst_idx + length)
}

fn copy_decompressed(
    dst: &mut Vec<u8>,
    dst_idx: usize,
    offset: usize,
    length: usize,
) -> Result<usize> {
    if length == 0 {
        return Ok(dst_idx);
    }

    // Keep behavior permissive for corrupted blocks, matching pydwg's approach.
    if offset > dst_idx {
        ensure_len(dst, dst_idx + length);
        return Ok(dst_idx + length);
    }

    ensure_len(dst, dst_idx + length);
    let mut out = dst_idx;
    for _ in 0..length {
        let src_idx = out - offset;
        let byte = dst[src_idx];
        dst[out] = byte;
        out += 1;
    }
    Ok(out)
}

fn ensure_len(dst: &mut Vec<u8>, len: usize) {
    if dst.len() < len {
        dst.resize(len, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture_path(path: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
    }

    #[test]
    fn section_count_must_fit_after_map_header() {
        let mut data = [0u8; 20 + 96];
        data[..4].copy_from_slice(&1u32.to_le_bytes());
        let sections = parse_section_map_data(&data).unwrap();
        assert_eq!(sections.len(), 1);
        assert!(sections[0].pages.is_empty());

        let err = parse_section_map_data(&data[..data.len() - 1]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Format);
        assert_eq!(
            err.message,
            "section count exceeds remaining section map data"
        );
    }

    #[test]
    fn page_count_must_fit_after_section_entry() {
        let mut data = [0u8; 20 + 96 + 16];
        data[..4].copy_from_slice(&1u32.to_le_bytes());
        data[28..32].copy_from_slice(&1u32.to_le_bytes());
        data[116..120].copy_from_slice(&7u32.to_le_bytes());
        let sections = parse_section_map_data(&data).unwrap();
        assert_eq!(sections[0].pages.len(), 1);
        assert_eq!(sections[0].pages[0].page_id, 7);

        let err = parse_section_map_data(&data[..data.len() - 1]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Format);
        assert_eq!(err.message, "page count exceeds remaining section map data");
    }

    fn section_with_pages(starts: &[u64], page_size: u32) -> SectionEntry {
        SectionEntry {
            size: 0,
            max_decompressed_size: page_size,
            compressed: 1,
            encrypted: 0,
            name: "AcDb:AcDsPrototype_1b".to_string(),
            pages: starts
                .iter()
                .enumerate()
                .map(|(index, &start_offset)| SectionPageInfo {
                    page_id: index as u32 + 1,
                    start_offset,
                })
                .collect(),
        }
    }

    #[test]
    fn pages_start_where_the_section_map_states() {
        let limit = ParseConfig::default().max_section_bytes;
        let starts = |stated: &[u64]| {
            section_page_starts(&section_with_pages(stated, 0x7400), 0x7400, limit).unwrap()
        };
        assert_eq!(starts(&[0, 0x7400, 0xE800]), vec![0, 0x7400, 0xE800]);
        // A section with unused ranges has no pages for them.
        assert_eq!(starts(&[0, 0x7400, 0x1_D000]), vec![0, 0x7400, 0x1_D000]);
        assert_eq!(starts(&[0xE800]), vec![0xE800]);
        assert!(starts(&[]).is_empty());
        // Starts that do not increase are not trusted: the pages follow each
        // other.
        assert_eq!(starts(&[0, 0, 0]), vec![0, 0x7400, 0xE800]);
        assert_eq!(starts(&[0x7400, 0]), vec![0, 0x7400]);
        // Neither are starts beyond the section size limit.
        assert_eq!(starts(&[0, limit]), vec![0, 0x7400]);
        assert_eq!(starts(&[0, u64::MAX]), vec![0, 0x7400]);
    }

    #[test]
    fn section_data_keeps_the_ranges_without_pages() {
        // Two pages of 64 bytes; the second one starts at the fourth page
        // size, so the section has two page sizes without a page in between.
        const PAGE_SIZE: u32 = 64;
        let section = section_with_pages(&[0, 3 * u64::from(PAGE_SIZE)], PAGE_SIZE);
        let mut bytes = vec![0u8; 0x100];
        let mut page_map = HashMap::new();
        for (index, fill) in [0xA1_u8, 0xB2].into_iter().enumerate() {
            let address = bytes.len() as u64;
            let mut header = [0u8; 32];
            header[..4].copy_from_slice(&DATA_SECTION_MAGIC.to_le_bytes());
            header[8..12].copy_from_slice(&PAGE_SIZE.to_le_bytes());
            header[12..16].copy_from_slice(&PAGE_SIZE.to_le_bytes());
            // The header is stored masked; masking is its own inverse.
            let stored = decrypt_data_section_header(&header, address).unwrap();
            bytes.extend_from_slice(&stored);
            bytes.resize(bytes.len() + PAGE_SIZE as usize, fill);
            let id = index as i32 + 1;
            page_map.insert(id as u32, PageMapEntry { id, address });
        }

        let data = load_section_data(&bytes, &section, &page_map, &ParseConfig::default()).unwrap();

        let page = PAGE_SIZE as usize;
        assert_eq!(data.len(), 4 * page);
        assert!(data[..page].iter().all(|&byte| byte == 0xA1));
        assert!(data[page..3 * page].iter().all(|&byte| byte == 0));
        assert!(data[3 * page..].iter().all(|&byte| byte == 0xB2));
    }

    #[test]
    fn data_store_of_the_samples_holds_the_acis_data_by_handle() {
        for sample in [
            "test_dwg/acadsharp/sample_AC1027.dwg",
            "test_dwg/acadsharp/sample_AC1032.dwg",
        ] {
            let bytes = std::fs::read(fixture_path(sample)).expect("sample file");
            let config = ParseConfig::default();
            let directory = parse_section_directory(&bytes, &config).expect("directory");
            let index = directory
                .records
                .iter()
                .position(|record| {
                    record.name.as_deref() == Some(crate::dwg::acds::DATA_STORE_SECTION)
                })
                .expect("data store section");
            let section =
                load_section_by_index(&bytes, &directory, index, &config).expect("section");
            let acis = crate::dwg::acds::acis_data_by_handle(section.data.as_ref());
            let mut found: Vec<(u64, usize)> = acis
                .iter()
                .map(|(handle, data)| (*handle, data.len()))
                .collect();
            found.sort_unstable();
            assert_eq!(found, vec![(0xD65, 7779), (0xD69, 2876), (0xD6A, 7489)]);
        }
    }

    #[test]
    fn both_system_maps_respect_the_section_size_limit() {
        let bytes = std::fs::read(fixture_path("test_dwg/line_2004.dwg")).expect("sample file");
        let config = ParseConfig {
            max_section_bytes: 1,
            ..ParseConfig::default()
        };
        let err = parse_section_directory(&bytes, &config).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Format);
        assert!(err.message.starts_with("system section size"));

        let header = read_header_data(&bytes).unwrap();
        let pages = read_page_map(&bytes, &header, &ParseConfig::default()).unwrap();
        let err = read_section_map(&bytes, &header, &pages, &config).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Format);
        assert!(err.message.starts_with("system section size"));
    }

    #[test]
    fn parses_section_directory_from_sample() {
        let bytes = std::fs::read(fixture_path("test_dwg/line_2004.dwg")).expect("sample file");
        let directory =
            parse_section_directory(&bytes, &ParseConfig::default()).expect("directory");
        assert!(directory.record_count > 0);
        assert!(directory
            .records
            .iter()
            .any(|record| record.name.as_deref() == Some("AcDb:Handles")));
    }

    #[test]
    fn builds_object_index_from_handles_section() {
        let bytes = std::fs::read(fixture_path("test_dwg/line_2004.dwg")).expect("sample file");
        let index = build_object_index(&bytes, &ParseConfig::default()).expect("object index");
        assert_eq!(index.objects.len(), 199);
    }

    #[test]
    fn parses_object_record_from_acdbobjects() {
        let bytes = std::fs::read(fixture_path("test_dwg/line_2004.dwg")).expect("sample file");
        let config = ParseConfig::default();
        let index = build_object_index(&bytes, &config).expect("object index");
        let object = index.objects.first().expect("object");
        let record = parse_object_record(&bytes, object.offset, &config).expect("object record");
        assert!(record.size > 0);
    }

    #[test]
    fn parses_object_headers_from_records() {
        let bytes = std::fs::read(fixture_path("test_dwg/line_2004.dwg")).expect("sample file");
        let config = ParseConfig::default();
        let index = build_object_index(&bytes, &config).expect("object index");

        let mut header_count = 0usize;
        for object in &index.objects {
            let record =
                parse_object_record(&bytes, object.offset, &config).expect("object record");
            let _header =
                crate::objects::object_header_r2000::parse_from_record(&record).expect("header");
            header_count += 1;
        }
        assert!(header_count > 0);
    }

    #[test]
    fn resolves_basic_entity_type_codes_in_r2004_samples() {
        let config = ParseConfig::default();

        let line_bytes =
            std::fs::read(fixture_path("test_dwg/line_2004.dwg")).expect("line sample");
        let line_index = build_object_index(&line_bytes, &config).expect("line object index");
        let mut line_count = 0usize;
        for object in &line_index.objects {
            let record = parse_object_record(&line_bytes, object.offset, &config)
                .expect("line object record");
            let header = crate::objects::object_header_r2000::parse_from_record(&record)
                .expect("line header");
            if header.type_code == 0x13 {
                line_count += 1;
            }
        }
        assert_eq!(line_count, 1);

        let arc_bytes = std::fs::read(fixture_path("test_dwg/arc_2004.dwg")).expect("arc sample");
        let arc_index = build_object_index(&arc_bytes, &config).expect("arc object index");
        let mut arc_count = 0usize;
        for object in &arc_index.objects {
            let record =
                parse_object_record(&arc_bytes, object.offset, &config).expect("arc object record");
            let header = crate::objects::object_header_r2000::parse_from_record(&record)
                .expect("arc header");
            if header.type_code == 0x11 {
                arc_count += 1;
            }
        }
        assert_eq!(arc_count, 1);

        let poly_bytes = std::fs::read(fixture_path("test_dwg/polyline2d_line_2004.dwg"))
            .expect("polyline sample");
        let poly_index = build_object_index(&poly_bytes, &config).expect("poly object index");
        let mut lw_count = 0usize;
        for object in &poly_index.objects {
            let record = parse_object_record(&poly_bytes, object.offset, &config)
                .expect("poly object record");
            let header = crate::objects::object_header_r2000::parse_from_record(&record)
                .expect("poly header");
            if header.type_code == 0x4D {
                lw_count += 1;
            }
        }
        assert_eq!(lw_count, 1);
    }

    #[test]
    fn decodes_insert_entity_from_r2004_sample() {
        let bytes = std::fs::read(fixture_path("test_dwg/insert_2004.dwg")).expect("insert sample");
        let config = ParseConfig::default();
        let index = build_object_index(&bytes, &config).expect("object index");

        let mut insert_count = 0usize;
        let mut decoded_count = 0usize;
        for object in &index.objects {
            let record =
                parse_object_record(&bytes, object.offset, &config).expect("object record");
            let header =
                crate::objects::object_header_r2000::parse_from_record(&record).expect("header");
            if header.type_code != 0x07 {
                continue;
            }
            insert_count += 1;

            let mut reader = record.bit_reader();
            let _type = reader.read_bs().expect("type");
            let entity = crate::entities::decode_insert(&mut reader).expect("insert entity");
            assert!((entity.position.0 - 100.0).abs() < 1e-9);
            assert!((entity.position.1 - 50.0).abs() < 1e-9);
            decoded_count += 1;
        }

        assert_eq!(insert_count, 1);
        assert_eq!(decoded_count, 1);
    }

    #[test]
    fn legacy_polyline_sample_is_normalized_to_lwpolyline() {
        let bytes = std::fs::read(fixture_path("test_dwg/polyline2d_old_2004.dwg"))
            .expect("polyline sample");
        let config = ParseConfig::default();
        let index = build_object_index(&bytes, &config).expect("object index");

        let mut lwpolyline_count = 0usize;
        let mut legacy_polyline_count = 0usize;
        let mut vertex_2d_count = 0usize;
        let mut seqend_count = 0usize;

        for object in &index.objects {
            let record =
                parse_object_record(&bytes, object.offset, &config).expect("object record");
            let header =
                crate::objects::object_header_r2000::parse_from_record(&record).expect("header");
            match header.type_code {
                0x4D => lwpolyline_count += 1,
                0x0F => legacy_polyline_count += 1,
                0x0A => vertex_2d_count += 1,
                0x06 => seqend_count += 1,
                _ => {}
            }
        }

        assert_eq!(lwpolyline_count, 1);
        assert_eq!(legacy_polyline_count, 0);
        assert_eq!(vertex_2d_count, 0);
        assert_eq!(seqend_count, 0);
    }

    #[test]
    fn decodes_point_circle_ellipse_from_r2004_samples() {
        let config = ParseConfig::default();

        let point2d_bytes =
            std::fs::read(fixture_path("test_dwg/point2d_2004.dwg")).expect("point2d sample");
        let point2d_index =
            build_object_index(&point2d_bytes, &config).expect("point2d object index");
        let mut point2d_count = 0usize;
        for object in &point2d_index.objects {
            let record = parse_object_record(&point2d_bytes, object.offset, &config)
                .expect("point2d object record");
            let header =
                crate::objects::object_header_r2000::parse_from_record(&record).expect("header");
            if header.type_code != 0x1B {
                continue;
            }
            point2d_count += 1;
            let mut reader = record.bit_reader();
            let _type = reader.read_bs().expect("type");
            let entity = crate::entities::decode_point(&mut reader).expect("point");
            assert!((entity.location.0 - 50.0).abs() < 1e-9);
            assert!((entity.location.1 - 50.0).abs() < 1e-9);
        }
        assert_eq!(point2d_count, 1);

        let point3d_bytes =
            std::fs::read(fixture_path("test_dwg/point3d_2004.dwg")).expect("point3d sample");
        let point3d_index =
            build_object_index(&point3d_bytes, &config).expect("point3d object index");
        let mut point3d_count = 0usize;
        for object in &point3d_index.objects {
            let record = parse_object_record(&point3d_bytes, object.offset, &config)
                .expect("point3d object record");
            let header =
                crate::objects::object_header_r2000::parse_from_record(&record).expect("header");
            if header.type_code != 0x1B {
                continue;
            }
            point3d_count += 1;
            let mut reader = record.bit_reader();
            let _type = reader.read_bs().expect("type");
            let entity = crate::entities::decode_point(&mut reader).expect("point");
            assert!((entity.location.2 - 50.0).abs() < 1e-9);
        }
        assert_eq!(point3d_count, 1);

        let circle_bytes =
            std::fs::read(fixture_path("test_dwg/circle_2004.dwg")).expect("circle sample");
        let circle_index = build_object_index(&circle_bytes, &config).expect("circle object index");
        let mut circle_count = 0usize;
        for object in &circle_index.objects {
            let record =
                parse_object_record(&circle_bytes, object.offset, &config).expect("circle record");
            let header =
                crate::objects::object_header_r2000::parse_from_record(&record).expect("header");
            if header.type_code != 0x12 {
                continue;
            }
            circle_count += 1;
            let mut reader = record.bit_reader();
            let _type = reader.read_bs().expect("type");
            let entity = crate::entities::decode_circle(&mut reader).expect("circle");
            assert!((entity.radius - 50.0).abs() < 1e-9);
        }
        assert_eq!(circle_count, 1);

        let ellipse_bytes =
            std::fs::read(fixture_path("test_dwg/ellipse_2004.dwg")).expect("ellipse sample");
        let ellipse_index =
            build_object_index(&ellipse_bytes, &config).expect("ellipse object index");
        let mut ellipse_count = 0usize;
        for object in &ellipse_index.objects {
            let record = parse_object_record(&ellipse_bytes, object.offset, &config)
                .expect("ellipse record");
            let header =
                crate::objects::object_header_r2000::parse_from_record(&record).expect("header");
            if header.type_code != 0x23 {
                continue;
            }
            ellipse_count += 1;
            let mut reader = record.bit_reader();
            let _type = reader.read_bs().expect("type");
            let entity = crate::entities::decode_ellipse(&mut reader).expect("ellipse");
            assert!((entity.center.0 - 100.0).abs() < 1e-9);
            assert!((entity.center.1 - 100.0).abs() < 1e-9);
            assert!((entity.major_axis.0 + 50.0).abs() < 1e-9);
            assert!((entity.major_axis.1 + 50.0).abs() < 1e-9);
            assert!((entity.axis_ratio - 0.4242640687119287).abs() < 1e-12);
        }
        assert_eq!(ellipse_count, 1);
    }

    #[test]
    fn decodes_text_mtext_from_r2004_samples() {
        let config = ParseConfig::default();

        let text_bytes =
            std::fs::read(fixture_path("test_dwg/text_2004.dwg")).expect("text sample");
        let text_index = build_object_index(&text_bytes, &config).expect("text object index");
        let mut text_count = 0usize;
        for object in &text_index.objects {
            let record =
                parse_object_record(&text_bytes, object.offset, &config).expect("text record");
            let header =
                crate::objects::object_header_r2000::parse_from_record(&record).expect("header");
            if header.type_code != 0x01 {
                continue;
            }
            text_count += 1;
            let mut reader = record.bit_reader();
            let _type = reader.read_bs().expect("type");
            let entity = crate::entities::decode_text(&mut reader).expect("text");
            assert!(entity.text.contains("Hello"));
            assert!((entity.insertion.0 - 50.0).abs() < 1e-9);
            assert!((entity.insertion.1 - 50.0).abs() < 1e-9);
            assert!((entity.thickness - 0.0).abs() < 1e-9);
            assert!((entity.oblique_angle - 0.0).abs() < 1e-9);
            assert!((entity.height - 5.0).abs() < 1e-9);
            assert!(entity.style_handle.is_some());
        }
        assert_eq!(text_count, 1);

        let mtext_bytes =
            std::fs::read(fixture_path("test_dwg/mtext_2004.dwg")).expect("mtext sample");
        let mtext_index = build_object_index(&mtext_bytes, &config).expect("mtext object index");
        let mut mtext_count = 0usize;
        for object in &mtext_index.objects {
            let record =
                parse_object_record(&mtext_bytes, object.offset, &config).expect("mtext record");
            let header =
                crate::objects::object_header_r2000::parse_from_record(&record).expect("header");
            if header.type_code != 0x2C {
                continue;
            }
            mtext_count += 1;
            let mut reader = record.bit_reader();
            let _type = reader.read_bs().expect("type");
            let entity = crate::entities::decode_mtext(&mut reader).expect("mtext");
            assert!(entity.text.contains("Hello"));
            assert!((entity.insertion.0 - 50.0).abs() < 1e-9);
            assert!((entity.insertion.1 - 50.0).abs() < 1e-9);
            assert!((entity.text_height - 5.0).abs() < 1e-9);
            assert!((entity.rect_width - 100.0).abs() < 1e-9);
        }
        assert_eq!(mtext_count, 1);
    }

    #[test]
    fn loads_r2010_classes_section_without_error() {
        let bytes = std::fs::read(fixture_path("test_dwg/line_2010.dwg")).expect("r2010 sample");
        let dynamic_map =
            load_dynamic_type_map_r21(&bytes, &ParseConfig::default()).expect("dynamic map");
        assert_eq!(
            dynamic_map.get(&500).map(String::as_str),
            Some("ACDBDICTIONARYWDFLT")
        );
        assert_eq!(dynamic_map.get(&501).map(String::as_str), Some("MATERIAL"));
        assert_eq!(
            dynamic_map.get(&502).map(String::as_str),
            Some("VISUALSTYLE")
        );
    }

    #[test]
    fn dynamic_type_maps_preserve_explicit_class_numbers_and_kinds() {
        let classes = vec![
            ClassEntry {
                class_number: 644,
                item_class_id: 0x1F2,
                dxf_name: "CUSTOM_ENTITY".to_string(),
            },
            ClassEntry {
                class_number: 694,
                item_class_id: 0x1F3,
                dxf_name: "CUSTOM_OBJECT".to_string(),
            },
        ];

        let type_map = dynamic_type_map_from_classes(&classes);
        assert_eq!(
            type_map.get(&644).map(String::as_str),
            Some("CUSTOM_ENTITY")
        );
        assert_eq!(
            type_map.get(&694).map(String::as_str),
            Some("CUSTOM_OBJECT")
        );

        let class_map = dynamic_type_class_map_from_classes(&classes);
        assert_eq!(class_map.get(&644), Some(&ObjectClass::Entity));
        assert_eq!(class_map.get(&694), Some(&ObjectClass::Object));
    }

    #[test]
    fn parse_object_map_handles_reads_handle_deltas_as_unsigned() {
        // Handle offsets are unsigned modular chars (ODA: "no negation used;
        // handles in the object map are always in increasing order"), so a
        // terminating byte with bit 0x40 set is a plain value, not a sign.
        let bytes = vec![
            0x00, 0x08, // section_size = 8 (2 bytes header + 6 bytes payload)
            0x05, 0x0A, // +5, +10
            0x54, 0x01, // +84 (0x54 unsigned), +1
            0x1E, 0x05, // +30, +5
            0x00, 0x00, // crc
            0x00, 0x02, // terminator section
        ];
        let index = parse_object_map_handles(&bytes, &ParseConfig::default()).expect("index");
        let refs: Vec<(u64, u32)> = index
            .objects
            .iter()
            .map(|obj| (obj.handle.0, obj.offset))
            .collect();
        assert_eq!(refs, vec![(5, 10), (89, 11), (119, 16)]);
    }

    #[test]
    fn parse_object_map_handles_skips_negative_offsets_in_permissive_mode() {
        // Location offsets stay signed; a cumulative negative offset is skipped
        // in permissive mode and the running values are kept.
        let bytes = vec![
            0x00, 0x08, // section_size = 8 (2 bytes header + 6 bytes payload)
            0x05, 0x0A, // +5, +10
            0x01, 0x54, // +1, -20 -> cumulative offset negative (skip)
            0x1E, 0x05, // +30, +5
            0x00, 0x00, // crc
            0x00, 0x02, // terminator section
        ];
        let index = parse_object_map_handles(&bytes, &ParseConfig::default()).expect("index");
        assert_eq!(index.objects.len(), 2);
        assert_eq!(index.objects[0].handle.0, 5);
        assert_eq!(index.objects[0].offset, 10);
        assert_eq!(index.objects[1].handle.0, 35);
        assert_eq!(index.objects[1].offset, 15);
    }

    #[test]
    fn parse_object_map_handles_rejects_negative_offsets_in_strict_mode() {
        let bytes = vec![
            0x00, 0x06, // section_size = 6 (2 bytes header + 4 bytes payload)
            0x05, 0x0A, // +5, +10
            0x01, 0x54, // +1, -20 -> cumulative offset negative
            0x00, 0x00, // crc
            0x00, 0x02, // terminator section
        ];
        let mut config = ParseConfig::default();
        config.strict = true;
        let err = parse_object_map_handles(&bytes, &config).expect_err("strict error");
        assert!(err
            .to_string()
            .contains("AcDb:Handles contains negative handle or offset"));
    }

    #[test]
    fn parse_object_map_handles_resets_handle_and_offset_per_block() {
        let bytes = vec![
            0x00, 0x06, // block 1: 2-byte header + 4-byte payload
            0x01, 0x0A, // +1, +10
            0x02, 0x04, // +2, +4
            0x00, 0x00, // crc
            0x00, 0x06, // block 2: handle + offset both restart at 0
            0x07, 0x08, // abs 7, +8
            0x02, 0x03, // +2, +3
            0x00, 0x00, // crc
            0x00, 0x02, // terminator section
        ];
        let mut config = ParseConfig::default();
        config.strict = true;
        let index = parse_object_map_handles(&bytes, &config).expect("index");
        let refs: Vec<(u64, u32)> = index
            .objects
            .iter()
            .map(|obj| (obj.handle.0, obj.offset))
            .collect();
        // Handle and offset both reset per Handles page.
        assert_eq!(refs, vec![(1, 10), (3, 14), (7, 8), (9, 11)]);
    }

    #[test]
    fn parse_object_map_handles_reads_handle_deltas_longer_than_five_bytes() {
        // Handles above 2^35 need a six-byte delta. Reading only five bytes
        // left the sixth for the offset and shifted every later entry.
        let bytes = vec![
            0x00, 0x0B, // section_size = 11 (2 bytes header + 9 bytes payload)
            0x9A, 0xF1, 0xD9, 0xA2, 0xA3, 0x02, // +0x12_3456_789A (six bytes)
            0x0A, // +10
            0x01, 0x04, // +1, +4
            0x00, 0x00, // crc
            0x00, 0x02, // terminator section
        ];
        let index = parse_object_map_handles(&bytes, &ParseConfig::default()).expect("index");
        let refs: Vec<(u64, u32)> = index
            .objects
            .iter()
            .map(|obj| (obj.handle.0, obj.offset))
            .collect();
        assert_eq!(refs, vec![(0x12_3456_789A, 10), (0x12_3456_789B, 14)]);
    }

    #[test]
    fn parse_object_map_handles_reads_offset_deltas_longer_than_four_bytes() {
        // A signed offset delta of 2^27 or more takes five bytes. The old
        // reader stopped after four.
        let bytes = vec![
            0x00, 0x0A, // section_size = 10 (2 bytes header + 8 bytes payload)
            0x05, // +5
            0x85, 0x80, 0x80, 0x80, 0x01, // +(2^28 + 5) (five bytes)
            0x01, 0x04, // +1, +4
            0x00, 0x00, // crc
            0x00, 0x02, // terminator section
        ];
        let index = parse_object_map_handles(&bytes, &ParseConfig::default()).expect("index");
        let refs: Vec<(u64, u32)> = index
            .objects
            .iter()
            .map(|obj| (obj.handle.0, obj.offset))
            .collect();
        assert_eq!(refs, vec![(5, (1 << 28) + 5), (6, (1 << 28) + 9)]);
    }

    #[test]
    fn parse_object_map_handles_reads_a_ten_byte_handle_delta() {
        // A handle is unsigned 64-bit: one at or above 2^63 takes ten bytes.
        let bytes = vec![
            0x00, 0x0F, // section_size = 15 (2 bytes header + 13 bytes payload)
            0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01, // +2^63
            0x0A, // +10
            0x01, 0x04, // +1, +4
            0x00, 0x00, // crc
            0x00, 0x02, // terminator section
        ];
        let index = parse_object_map_handles(&bytes, &ParseConfig::default()).expect("index");
        let refs: Vec<(u64, u32)> = index
            .objects
            .iter()
            .map(|obj| (obj.handle.0, obj.offset))
            .collect();
        assert_eq!(refs, vec![(1 << 63, 10), ((1 << 63) + 1, 14)]);
    }

    #[test]
    fn parse_object_map_handles_rejects_a_handle_past_64_bits() {
        let bytes = vec![
            0x00, 0x0F, // section_size = 15 (2 bytes header + 13 bytes payload)
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01, // +(2^64 - 1)
            0x0A, // +10
            0x01, 0x0A, // +1: past 64 bits
            0x00, 0x00, // crc
            0x00, 0x02, // terminator section
        ];
        let err = parse_object_map_handles(&bytes, &ParseConfig::default()).expect_err("overflow");
        assert!(err.to_string().contains("AcDb:Handles handle overflow"));

        // A tenth byte with more than bit 63 is too long.
        let mut too_long = bytes.clone();
        too_long[11] = 0x03;
        let err =
            parse_object_map_handles(&too_long, &ParseConfig::default()).expect_err("too long");
        assert!(err
            .to_string()
            .contains("object map handle delta is too long"));

        // So is a tenth byte that asks for an eleventh.
        too_long[11] = 0x81;
        let err =
            parse_object_map_handles(&too_long, &ParseConfig::default()).expect_err("too long");
        assert!(err
            .to_string()
            .contains("object map handle delta is too long"));
    }

    #[test]
    fn r21_duplicate_rank_prefers_parsed_and_handle_match() {
        let object = ObjectRef {
            handle: Handle(130),
            offset: 100,
        };
        let bad = R21DuplicateCandidateInfo::default();
        let ok_no_match = R21DuplicateCandidateInfo {
            parsed_ok: true,
            type_code: 0x1F2,
            data_size: 50,
            decoded_common_entity_handle: Some(999),
        };
        let ok_match = R21DuplicateCandidateInfo {
            parsed_ok: true,
            type_code: 0x1F2,
            data_size: 50,
            decoded_common_entity_handle: Some(130),
        };
        assert!(r21_duplicate_rank(object, &ok_match) > r21_duplicate_rank(object, &ok_no_match));
        assert!(r21_duplicate_rank(object, &ok_no_match) > r21_duplicate_rank(object, &bad));
    }

    #[test]
    fn r21_duplicate_rank_tie_breaks_to_lowest_offset_via_sort() {
        let a = ObjectRef {
            handle: Handle(10),
            offset: 200,
        };
        let b = ObjectRef {
            handle: Handle(10),
            offset: 100,
        };
        let info = R21DuplicateCandidateInfo {
            parsed_ok: true,
            type_code: 0x33,
            data_size: 40,
            decoded_common_entity_handle: None,
        };
        assert_eq!(r21_duplicate_rank(a, &info), r21_duplicate_rank(b, &info));
        // Selection sort order: equal rank → lower offset first when using
        // b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)) after ranking best-first.
        let mut ranked = vec![
            (r21_duplicate_rank(a, &info), a.offset),
            (r21_duplicate_rank(b, &info), b.offset),
        ];
        ranked.sort_by(|x, y| y.0.cmp(&x.0).then_with(|| x.1.cmp(&y.1)));
        assert_eq!(ranked[0].1, 100);
    }
}

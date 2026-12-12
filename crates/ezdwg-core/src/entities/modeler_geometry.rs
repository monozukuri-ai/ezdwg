//! Modeler geometry of 3DSOLID, REGION, BODY and the surface entities: the
//! ACIS (ShapeManager) data the entity is made of.
//!
//! The data follows the common entity data (ODA specification, "3DSOLID,
//! REGION, BODY"):
//!
//! - `B` — the record holds no ACIS data. R2013 and later keep the data in the
//!   data store section instead (see [`crate::dwg::acds`]).
//! - `B` — unknown.
//! - `BS` — 1: text (SAT), 2: binary (SAB).
//!
//! Text is stored in blocks, each a `BL` byte count followed by that many
//! bytes; a count of 0 ends the list. Every printable character except the
//! space is stored as `159 - c`. Binary data has no length field: it ends with
//! the `End-of-ACIS-data` (or `End-of-ASM-data`) record of the SAB stream.
//!
//! R13 to R2000 drawings store text, R2004 to R2010 drawings store binary
//! data; the version field decides, not the drawing version.

use crate::bit::BitReader;
use crate::core::error::{DwgError, ErrorKind};
use crate::core::result::Result;
use crate::entities::common::{
    parse_common_entity_header, parse_common_entity_header_r14, parse_common_entity_header_r2007,
    parse_common_entity_header_r2010, parse_common_entity_header_r2013, CommonEntityHeader,
};

/// DXF names of the entities that consist of ACIS data.
pub const MODELER_GEOMETRY_TYPES: [&str; 10] = [
    "3DSOLID",
    "REGION",
    "BODY",
    "SURFACE",
    "PLANESURFACE",
    "EXTRUDEDSURFACE",
    "REVOLVEDSURFACE",
    "SWEPTSURFACE",
    "LOFTEDSURFACE",
    "NURBSURFACE",
];

/// How the ACIS data of an entity is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcisFormat {
    /// SAT: text, with the character substitution of the record undone.
    Sat,
    /// SAB: binary, starting with `ACIS BinaryFile` or `ASM BinaryFile`.
    Sab,
}

impl AcisFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sat => "sat",
            Self::Sab => "sab",
        }
    }
}

/// ACIS data of one entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcisData {
    pub format: AcisFormat,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct ModelerGeometryEntity {
    pub handle: u64,
    /// R2013+: the common entity data says the entity has data in the data
    /// store section.
    pub has_ds_binary_data: bool,
    /// ACIS data stored in the record itself. `None` when the record has none
    /// (the data store may have it) or when the stored data cannot be read.
    pub acis: Option<AcisData>,
}

pub fn decode_modeler_geometry(reader: &mut BitReader<'_>) -> Result<ModelerGeometryEntity> {
    let header = parse_common_entity_header(reader)?;
    Ok(decode_modeler_geometry_with_header(reader, &header))
}

pub fn decode_modeler_geometry_r14(
    reader: &mut BitReader<'_>,
    object_handle: u64,
) -> Result<ModelerGeometryEntity> {
    let mut header = parse_common_entity_header_r14(reader)?;
    if header.handle == 0 {
        header.handle = object_handle;
    }
    Ok(decode_modeler_geometry_with_header(reader, &header))
}

pub fn decode_modeler_geometry_r2007(reader: &mut BitReader<'_>) -> Result<ModelerGeometryEntity> {
    let header = parse_common_entity_header_r2007(reader)?;
    Ok(decode_modeler_geometry_with_header(reader, &header))
}

pub fn decode_modeler_geometry_r2010(
    reader: &mut BitReader<'_>,
    object_data_end_bit: u32,
    object_handle: u64,
) -> Result<ModelerGeometryEntity> {
    let mut header = parse_common_entity_header_r2010(reader, object_data_end_bit)?;
    header.handle = object_handle;
    Ok(decode_modeler_geometry_with_header(reader, &header))
}

pub fn decode_modeler_geometry_r2013(
    reader: &mut BitReader<'_>,
    object_data_end_bit: u32,
    object_handle: u64,
) -> Result<ModelerGeometryEntity> {
    let mut header = parse_common_entity_header_r2013(reader, object_data_end_bit)?;
    header.handle = object_handle;
    Ok(decode_modeler_geometry_with_header(reader, &header))
}

fn decode_modeler_geometry_with_header(
    reader: &mut BitReader<'_>,
    header: &CommonEntityHeader,
) -> ModelerGeometryEntity {
    // The ACIS data ends before the handle stream. A record whose data does
    // not read as ACIS data is reported as having none.
    let acis = decode_inline_acis(reader, u64::from(header.obj_size))
        .ok()
        .flatten();
    ModelerGeometryEntity {
        handle: header.handle,
        has_ds_binary_data: header.has_ds_binary_data,
        acis,
    }
}

/// ACIS data at the reader position, which must be right after the common
/// entity data. `data_end_bit` is where the object data ends (the start of the
/// handle stream); nothing is read past it.
///
/// `Ok(None)`: the record states that it holds no ACIS data, or it names an
/// encoding other than text and binary.
pub fn decode_inline_acis(
    reader: &mut BitReader<'_>,
    data_end_bit: u64,
) -> Result<Option<AcisData>> {
    let data_end_bit = data_end_bit.min(reader.total_bits());
    if reader.read_b()? != 0 {
        return Ok(None);
    }
    let _unknown = reader.read_b()?;
    match reader.read_bs()? {
        1 => read_sat_blocks(reader, data_end_bit).map(Some),
        2 => read_sab_stream(reader, data_end_bit).map(Some),
        _ => Ok(None),
    }
}

fn read_sat_blocks(reader: &mut BitReader<'_>, data_end_bit: u64) -> Result<AcisData> {
    let mut text = Vec::new();
    loop {
        let size = u64::from(reader.read_bl()?);
        if size == 0 {
            break;
        }
        let block_end = reader.tell_bits().saturating_add(size.saturating_mul(8));
        if block_end > data_end_bit {
            return Err(DwgError::new(
                ErrorKind::Format,
                "SAT block runs past the object data",
            ));
        }
        let block = reader.read_rcs(size as usize)?;
        text.extend(block.into_iter().map(decode_sat_byte));
    }
    if !looks_like_sat(&text) {
        return Err(DwgError::new(
            ErrorKind::Format,
            "SAT data does not start with a version line",
        ));
    }
    Ok(AcisData {
        format: AcisFormat::Sat,
        data: text,
    })
}

fn read_sab_stream(reader: &mut BitReader<'_>, data_end_bit: u64) -> Result<AcisData> {
    let mut data = Vec::new();
    while data.len() < SAB_SIGNATURE_LEN {
        data.push(next_sab_byte(reader, data_end_bit)?);
    }
    if !is_sab(&data) {
        return Err(DwgError::new(
            ErrorKind::Format,
            "binary ACIS data does not start with a SAB signature",
        ));
    }
    loop {
        data.push(next_sab_byte(reader, data_end_bit)?);
        if ends_with_sab_end_record(&data) {
            return Ok(AcisData {
                format: AcisFormat::Sab,
                data,
            });
        }
    }
}

fn next_sab_byte(reader: &mut BitReader<'_>, data_end_bit: u64) -> Result<u8> {
    if reader.tell_bits().saturating_add(8) > data_end_bit {
        return Err(DwgError::new(
            ErrorKind::Format,
            "SAB data has no end record within the object data",
        ));
    }
    reader.read_rc()
}

/// Undo the character substitution of stored SAT text: printable characters
/// other than the space are stored as `159 - c`.
fn decode_sat_byte(byte: u8) -> u8 {
    if (33..=126).contains(&byte) {
        159 - byte
    } else {
        byte
    }
}

/// SAT text starts with the save version, a decimal number.
fn looks_like_sat(text: &[u8]) -> bool {
    text.iter()
        .find(|byte| !byte.is_ascii_whitespace())
        .is_some_and(u8::is_ascii_digit)
}

const SAB_SIGNATURE_LEN: usize = 15;

/// Whether `data` starts with the signature of a SAB stream.
pub fn is_sab(data: &[u8]) -> bool {
    data.starts_with(b"ACIS BinaryFile") || data.starts_with(b"ASM BinaryFile")
}

/// The last record of a SAB stream is `End-of-ACIS-data` (`End-of-ASM-data`
/// in ShapeManager streams): four length-prefixed words, each behind a tag
/// byte (0x0D for the last word of a name, 0x0E for the others).
fn ends_with_sab_end_record(data: &[u8]) -> bool {
    let Some(rest) = strip_sab_word(data, b"data") else {
        return false;
    };
    let Some(rest) = strip_sab_word(rest, b"ACIS").or_else(|| strip_sab_word(rest, b"ASM")) else {
        return false;
    };
    strip_sab_word(rest, b"of")
        .and_then(|rest| strip_sab_word(rest, b"End"))
        .is_some()
}

fn strip_sab_word<'a>(data: &'a [u8], word: &[u8]) -> Option<&'a [u8]> {
    let rest = data.strip_suffix(word)?;
    let (&length, rest) = rest.split_last()?;
    let (&tag, rest) = rest.split_last()?;
    (usize::from(length) == word.len() && matches!(tag, 0x0D | 0x0E)).then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bit::{BitWriter, Endian};

    fn sab_end_record(name: &[u8]) -> Vec<u8> {
        let mut out = vec![0x0E, 3];
        out.extend_from_slice(b"End");
        out.extend_from_slice(&[0x0E, 2]);
        out.extend_from_slice(b"of");
        out.extend_from_slice(&[0x0E, name.len() as u8]);
        out.extend_from_slice(name);
        out.extend_from_slice(&[0x0D, 4]);
        out.extend_from_slice(b"data");
        out
    }

    fn encode_sat(text: &[u8]) -> Vec<u8> {
        text.iter().map(|&byte| decode_sat_byte(byte)).collect()
    }

    /// A record body: `lead` bits of padding (so the data is not byte
    /// aligned), then the ACIS fields. Returns the bytes and the bit where
    /// the fields end.
    fn record(lead: u8, write: impl FnOnce(&mut BitWriter)) -> (Vec<u8>, u64) {
        let mut writer = BitWriter::new();
        for _ in 0..lead {
            writer.write_b(1).unwrap();
        }
        write(&mut writer);
        let end = writer.tell_bits();
        (writer.into_bytes(), end)
    }

    fn decode(bytes: &[u8], lead: u8, end: u64) -> Result<Option<AcisData>> {
        let mut reader = BitReader::new(bytes);
        for _ in 0..lead {
            reader.read_b().unwrap();
        }
        decode_inline_acis(&mut reader, end)
    }

    fn write_prefix(writer: &mut BitWriter, version: u16) {
        writer.write_b(0).unwrap();
        writer.write_b(1).unwrap();
        writer.write_bs(version).unwrap();
    }

    #[test]
    fn substitution_is_its_own_inverse_and_keeps_the_space() {
        assert_eq!(decode_sat_byte(b' '), b' ');
        assert_eq!(decode_sat_byte(b'\n'), b'\n');
        assert_eq!(encode_sat(b"400 26 1 0"), b"koo mi n o");
        for byte in 0..=255u8 {
            assert_eq!(decode_sat_byte(decode_sat_byte(byte)), byte);
        }
    }

    #[test]
    fn text_is_read_block_by_block() {
        let text = b"400 26 1 0\nbody $-1 $1 $-1 $-1 #\nEnd-of-ACIS-data\n".to_vec();
        let stored = encode_sat(&text);
        for lead in [0u8, 3, 7] {
            let (bytes, end) = record(lead, |writer| {
                write_prefix(writer, 1);
                // A count stored in four bytes, a count stored in one, the end.
                writer.write_bb(0).unwrap();
                writer.write_rl(Endian::Little, 20).unwrap();
                writer.write_rcs(&stored[..20]).unwrap();
                writer.write_bl((stored.len() - 20) as u32).unwrap();
                writer.write_rcs(&stored[20..]).unwrap();
                writer.write_bl(0).unwrap();
            });
            let acis = decode(&bytes, lead, end).unwrap().unwrap();
            assert_eq!(acis.format, AcisFormat::Sat);
            assert_eq!(acis.data, text);
        }
    }

    #[test]
    fn binary_data_ends_with_its_end_record() {
        for (signature, name) in [
            (&b"ACIS BinaryFile"[..], &b"ACIS"[..]),
            (&b"ASM BinaryFile4"[..], &b"ASM"[..]),
        ] {
            let mut sab = signature.to_vec();
            // Bytes that look like the last word alone do not end the data.
            sab.extend_from_slice(&[0x40, 0x51, 0, 0, 0x11, 0x0D, 4]);
            sab.extend_from_slice(b"data");
            sab.extend_from_slice(&sab_end_record(name));
            for lead in [0u8, 5] {
                let (bytes, end) = record(lead, |writer| {
                    write_prefix(writer, 2);
                    writer.write_rcs(&sab).unwrap();
                    // Whatever follows the ACIS data is not part of it.
                    writer.write_rcs(&[0xFF; 4]).unwrap();
                });
                let acis = decode(&bytes, lead, end).unwrap().unwrap();
                assert_eq!(acis.format, AcisFormat::Sab);
                assert_eq!(acis.data, sab);
            }
        }
    }

    #[test]
    fn a_record_without_data_yields_none() {
        let (bytes, end) = record(2, |writer| writer.write_b(1).unwrap());
        assert_eq!(decode(&bytes, 2, end).unwrap(), None);
        let (bytes, end) = record(0, |writer| write_prefix(writer, 3));
        assert_eq!(decode(&bytes, 0, end).unwrap(), None);
    }

    #[test]
    fn damaged_data_is_an_error_not_a_payload() {
        // A block longer than the object data.
        let (bytes, end) = record(1, |writer| {
            write_prefix(writer, 1);
            writer.write_bl(4096).unwrap();
            writer.write_rcs(&encode_sat(b"400 1 1 0")).unwrap();
        });
        assert!(decode(&bytes, 1, end).is_err());
        // Text that does not start with a version line.
        let (bytes, end) = record(0, |writer| {
            write_prefix(writer, 1);
            writer.write_bl(4).unwrap();
            writer.write_rcs(&encode_sat(b"body")).unwrap();
            writer.write_bl(0).unwrap();
        });
        assert!(decode(&bytes, 0, end).is_err());
        // Binary data without a signature, and binary data without an end.
        let (bytes, end) = record(0, |writer| {
            write_prefix(writer, 2);
            writer.write_rcs(&[0u8; 32]).unwrap();
        });
        assert!(decode(&bytes, 0, end).is_err());
        let (bytes, end) = record(0, |writer| {
            write_prefix(writer, 2);
            writer.write_rcs(b"ACIS BinaryFile").unwrap();
            writer.write_rcs(&[0u8; 64]).unwrap();
        });
        assert!(decode(&bytes, 0, end).is_err());
    }

    #[test]
    fn nothing_is_read_past_the_object_data() {
        // The end record lies behind the stated end of the object data.
        let mut sab = b"ACIS BinaryFile".to_vec();
        sab.extend_from_slice(&[0u8; 8]);
        sab.extend_from_slice(&sab_end_record(b"ACIS"));
        let (bytes, end) = record(0, |writer| {
            write_prefix(writer, 2);
            writer.write_rcs(&sab).unwrap();
        });
        assert!(decode(&bytes, 0, end).unwrap().is_some());
        assert!(decode(&bytes, 0, end - 8).is_err());
    }

    #[test]
    fn the_end_record_is_matched_as_a_whole() {
        assert!(ends_with_sab_end_record(&sab_end_record(b"ACIS")));
        assert!(ends_with_sab_end_record(&sab_end_record(b"ASM")));
        assert!(!ends_with_sab_end_record(&sab_end_record(b"XYZ")));
        assert!(!ends_with_sab_end_record(b"\x0d\x04data"));
        assert!(!ends_with_sab_end_record(b""));
    }
}

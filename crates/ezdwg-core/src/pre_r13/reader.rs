//! Byte layout of an `AC1009` drawing.
//!
//! The file is a fixed header (section addresses, table descriptors and the
//! header variables at fixed offsets), tables of fixed-size records, and
//! sections of entity records. An entity record is
//! `kind, flags, length, layer, options`, the common fields its flags select,
//! the fields of its kind, the fields its options select, and a CRC.

use encoding_rs::SHIFT_JIS;

use crate::bit::bit_reader::{decode_tv_bytes, dwg_codepage_encoding};
use crate::core::error::{DwgError, ErrorKind};
use crate::core::result::Result;

use super::model::*;

const TABLE_BLOCK: usize = 0;
const TABLE_LAYER: usize = 1;
const TABLE_STYLE: usize = 2;
const TABLE_LTYPE: usize = 3;
/// Record sizes of the BLOCK, LAYER, STYLE and LTYPE tables this reader knows.
const TABLE_RECORD_SIZES: [usize; 4] = [45, 41, 198, 191];
const TABLE_NAMES: [&str; 4] = ["BLOCK", "LAYER", "STYLE", "LTYPE"];
const SECTION_SIZE_MASK: u32 = 0x3FFF_FFFF;

const KIND_LINE: u8 = 1;
const KIND_POINT: u8 = 2;
const KIND_CIRCLE: u8 = 3;
const KIND_SHAPE: u8 = 4;
const KIND_TEXT: u8 = 7;
const KIND_ARC: u8 = 8;
const KIND_TRACE: u8 = 9;
const KIND_SOLID: u8 = 11;
const KIND_BLOCK: u8 = 12;
const KIND_ENDBLK: u8 = 13;
const KIND_INSERT: u8 = 14;
const KIND_ATTDEF: u8 = 15;
const KIND_ATTRIB: u8 = 16;
const KIND_SEQEND: u8 = 17;
const KIND_JUMP: u8 = 18;
const KIND_POLYLINE: u8 = 19;
const KIND_VERTEX: u8 = 20;
const KIND_LINE3D: u8 = 21;
const KIND_FACE3D: u8 = 22;
const KIND_DIMENSION: u8 = 23;
const KIND_VIEWPORT: u8 = 24;

pub(crate) fn kind_name(kind: u8) -> &'static str {
    match kind {
        KIND_LINE => "LINE",
        KIND_POINT => "POINT",
        KIND_CIRCLE => "CIRCLE",
        KIND_SHAPE => "SHAPE",
        KIND_TEXT => "TEXT",
        KIND_ARC => "ARC",
        KIND_TRACE => "TRACE",
        KIND_SOLID => "SOLID",
        KIND_BLOCK => "BLOCK",
        KIND_ENDBLK => "ENDBLK",
        KIND_INSERT => "INSERT",
        KIND_ATTDEF => "ATTDEF",
        KIND_ATTRIB => "ATTRIB",
        KIND_SEQEND => "SEQEND",
        KIND_JUMP => "JUMP",
        KIND_POLYLINE => "POLYLINE",
        KIND_VERTEX => "VERTEX",
        KIND_LINE3D => "3DLINE",
        KIND_FACE3D => "3DFACE",
        KIND_DIMENSION => "DIMENSION",
        KIND_VIEWPORT => "VIEWPORT",
        _ => "UNKNOWN",
    }
}

fn format_error(message: impl Into<String>) -> DwgError {
    DwgError::new(ErrorKind::Format, message)
}

fn unsupported(message: impl Into<String>) -> DwgError {
    DwgError::new(ErrorKind::Unsupported, message)
}

/// A record cut short: the caller counts it and moves on.
struct Short;

type Field<T> = std::result::Result<T, Short>;

/// Reads little-endian values from one record.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }
    fn bytes(&mut self, n: usize) -> Field<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(Short)?;
        let out = self.data.get(self.pos..end).ok_or(Short)?;
        self.pos = end;
        Ok(out)
    }
    fn u8(&mut self) -> Field<u8> {
        Ok(self.bytes(1)?[0])
    }
    fn u16(&mut self) -> Field<u16> {
        let b = self.bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> Field<i16> {
        Ok(self.u16()? as i16)
    }
    fn f64(&mut self) -> Field<f64> {
        let b = self.bytes(8)?;
        let mut raw = [0u8; 8];
        raw.copy_from_slice(b);
        Ok(f64::from_le_bytes(raw))
    }
    fn point2(&mut self) -> Field<(f64, f64)> {
        Ok((self.f64()?, self.f64()?))
    }
    fn point3(&mut self) -> Field<(f64, f64, f64)> {
        Ok((self.f64()?, self.f64()?, self.f64()?))
    }
    /// A length-prefixed string, still in the drawing's code page.
    fn string(&mut self) -> Field<&'a [u8]> {
        let n = self.u16()? as usize;
        self.bytes(n)
    }
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let b = data.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let b = data.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn f64_at(data: &[u8], offset: usize) -> Option<f64> {
    let b = data.get(offset..offset + 8)?;
    let mut raw = [0u8; 8];
    raw.copy_from_slice(b);
    Some(f64::from_le_bytes(raw))
}

fn point3_at(data: &[u8], offset: usize) -> Option<(f64, f64, f64)> {
    Some((
        f64_at(data, offset)?,
        f64_at(data, offset + 8)?,
        f64_at(data, offset + 16)?,
    ))
}

/// Decodes the strings of one drawing.
struct TextDecoder {
    codepage: Option<u16>,
    guessed_shift_jis: usize,
    non_ascii: usize,
}

impl TextDecoder {
    fn new(codepage: u16) -> Self {
        Self {
            codepage: dwg_codepage_encoding(Some(codepage)).map(|_| codepage),
            guessed_shift_jis: 0,
            non_ascii: 0,
        }
    }

    fn decode(&mut self, bytes: &[u8]) -> String {
        let bytes = match bytes.iter().position(|b| *b == 0) {
            Some(end) => &bytes[..end],
            None => bytes,
        };
        if bytes.is_ascii() {
            return decode_tv_bytes(bytes, Some(1));
        }
        self.non_ascii += 1;
        if let Some(codepage) = self.codepage {
            return decode_tv_bytes(bytes, Some(codepage));
        }
        // No usable code page in the header: bytes that form valid Shift_JIS
        // are read as such, anything else byte by byte.
        let (text, _, malformed) = SHIFT_JIS.decode(bytes);
        if !malformed {
            self.guessed_shift_jis += 1;
            return text.into_owned();
        }
        decode_tv_bytes(bytes, Some(30))
    }
}

struct Section {
    start: usize,
    end: usize,
}

struct RawRecord<'a> {
    kind: u8,
    flags: u8,
    /// Offset of the record in its section.
    offset: usize,
    /// The record without its 4-byte head and its CRC.
    body: &'a [u8],
}

fn section(data: &[u8], start: u32, size: u32, name: &str) -> Result<Section> {
    let start = start as usize;
    let end = start
        .checked_add(size as usize)
        .filter(|end| *end <= data.len())
        .ok_or_else(|| format_error(format!("{name} section lies outside the file")))?;
    Ok(Section { start, end })
}

fn records<'a>(data: &'a [u8], section: &Section, stats: &mut ReadStats) -> Vec<RawRecord<'a>> {
    let mut out = Vec::new();
    let mut pos = section.start;
    while pos + 4 <= section.end {
        let kind = data[pos];
        let flags = data[pos + 1];
        let length = u16::from_le_bytes([data[pos + 2], data[pos + 3]]) as usize;
        if length < 6 || pos + length > section.end {
            *stats
                .problems
                .entry("record length outside its section".into())
                .or_default() += 1;
            return out;
        }
        if kind & 0x80 != 0 {
            stats.deleted += 1;
        }
        out.push(RawRecord {
            kind,
            flags,
            offset: pos - section.start,
            body: &data[pos + 4..pos + length - 2],
        });
        pos += length;
    }
    if pos != section.end {
        *stats
            .problems
            .entry("section does not end on a record".into())
            .or_default() += 1;
    }
    out
}

/// The common fields at the start of an entity body.
fn common(cursor: &mut Cursor<'_>, kind: u8, flags: u8) -> Field<(Common, u16, bool)> {
    let mut out = Common {
        layer: cursor.u16()?,
        ..Default::default()
    };
    let options = cursor.u16()?;
    let extra = if flags & 0x40 != 0 { cursor.u8()? } else { 0 };
    if extra & 0x02 != 0 {
        let n = cursor.u16()? as usize;
        cursor.bytes(n)?; // extended entity data
    }
    if flags & 0x01 != 0 {
        out.color = Some(cursor.u8()?);
    }
    if flags & 0x02 != 0 {
        out.linetype = Some(cursor.u16()?);
    }
    // For LINE, POINT and 3DFACE the bit says the Z coordinates are left out;
    // every other kind stores its elevation here.
    let no_z =
        flags & 0x04 != 0 && matches!(kind, KIND_LINE | KIND_POINT | KIND_LINE3D | KIND_FACE3D);
    if flags & 0x04 != 0 && !no_z {
        out.elevation = cursor.f64()?;
    }
    if flags & 0x08 != 0 {
        out.thickness = cursor.f64()?;
    }
    if flags & 0x20 != 0 {
        let n = cursor.u8()? as usize;
        let bytes = cursor.bytes(n)?;
        if n <= 8 {
            out.handle = Some(bytes.iter().fold(0u64, |acc, b| (acc << 8) | u64::from(*b)));
        }
    }
    if extra & 0x04 != 0 {
        out.paper_space = cursor.u16()? != 0;
    }
    Ok((out, options, no_z))
}

fn text_options(
    cursor: &mut Cursor<'_>,
    options: u16,
    text: &mut TextData,
    common: &mut Common,
) -> Field<()> {
    if options & 0x01 != 0 {
        text.rotation = cursor.f64()?;
    }
    if options & 0x02 != 0 {
        text.width_factor = Some(cursor.f64()?);
    }
    if options & 0x04 != 0 {
        text.oblique = cursor.f64()?;
    }
    if options & 0x08 != 0 {
        text.style = Some(cursor.u8()?);
    }
    if options & 0x10 != 0 {
        text.generation = cursor.u8()?;
    }
    if options & 0x20 != 0 {
        text.halign = cursor.u8()?;
    }
    if options & 0x40 != 0 {
        text.alignment = Some(cursor.point2()?);
    }
    if options & 0x80 != 0 {
        common.extrusion = Some(cursor.point3()?);
    }
    if options & 0x100 != 0 {
        text.valign = cursor.u8()?;
    }
    Ok(())
}

struct Parser<'a> {
    text: TextDecoder,
    stats: &'a mut ReadStats,
}

impl Parser<'_> {
    fn problem(&mut self, reason: impl Into<String>) {
        *self.stats.problems.entry(reason.into()).or_default() += 1;
    }

    fn partial(&mut self, reason: impl Into<String>) {
        *self.stats.partial.entry(reason.into()).or_default() += 1;
    }

    /// One record as an entity, without the records that follow it. `None`
    /// when the record is cut short.
    fn entity(&mut self, record: &RawRecord<'_>) -> Option<Entity> {
        let kind = record.kind & 0x7F;
        let mut cursor = Cursor::new(record.body);
        match self.shape(&mut cursor, kind, record.flags) {
            Ok((common, shape, unknown_options)) => {
                if unknown_options {
                    self.partial(format!(
                        "{} with options this reader does not know",
                        kind_name(kind)
                    ));
                } else if cursor.remaining() != 0
                    && !matches!(shape, Shape::Viewport | Shape::Unsupported(_))
                {
                    self.partial(format!("{} with bytes left unread", kind_name(kind)));
                }
                Some(Entity { common, shape })
            }
            Err(Short) => {
                self.problem(format!("{} cut short", kind_name(kind)));
                None
            }
        }
    }

    fn shape(
        &mut self,
        cursor: &mut Cursor<'_>,
        kind: u8,
        flags: u8,
    ) -> Field<(Common, Shape, bool)> {
        let (mut common, options, no_z) = common(cursor, kind, flags)?;
        let known: u16;
        let shape = match kind {
            KIND_LINE | KIND_LINE3D => {
                known = 0x01;
                let (start, end) = if no_z {
                    let (a, b) = (cursor.point2()?, cursor.point2()?);
                    ((a.0, a.1, 0.), (b.0, b.1, 0.))
                } else {
                    (cursor.point3()?, cursor.point3()?)
                };
                if options & 0x01 != 0 {
                    common.extrusion = Some(cursor.point3()?);
                }
                Shape::Line { start, end }
            }
            KIND_POINT => {
                known = 0x03;
                let location = if no_z {
                    let p = cursor.point2()?;
                    (p.0, p.1, 0.)
                } else {
                    cursor.point3()?
                };
                if options & 0x01 != 0 {
                    common.extrusion = Some(cursor.point3()?);
                }
                let x_axis_angle = if options & 0x02 != 0 {
                    cursor.f64()?
                } else {
                    0.
                };
                Shape::Point {
                    location,
                    x_axis_angle,
                }
            }
            KIND_CIRCLE => {
                known = 0x01;
                let center = cursor.point2()?;
                let radius = cursor.f64()?;
                if options & 0x01 != 0 {
                    common.extrusion = Some(cursor.point3()?);
                }
                Shape::Circle { center, radius }
            }
            KIND_ARC => {
                known = 0x01;
                let center = cursor.point2()?;
                let radius = cursor.f64()?;
                let start_angle = cursor.f64()?;
                let end_angle = cursor.f64()?;
                if options & 0x01 != 0 {
                    common.extrusion = Some(cursor.point3()?);
                }
                Shape::Arc {
                    center,
                    radius,
                    start_angle,
                    end_angle,
                }
            }
            KIND_TEXT => {
                known = 0x1FF;
                let mut text = TextData {
                    insert: cursor.point2()?,
                    height: cursor.f64()?,
                    ..Default::default()
                };
                text.text = self.text.decode(cursor.string()?);
                text_options(cursor, options, &mut text, &mut common)?;
                Shape::Text(text)
            }
            KIND_ATTDEF | KIND_ATTRIB => {
                known = 0x3FF;
                let mut attribute = AttributeData {
                    text: TextData {
                        insert: cursor.point2()?,
                        height: cursor.f64()?,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                attribute.text.text = self.text.decode(cursor.string()?);
                if kind == KIND_ATTDEF {
                    attribute.prompt = self.text.decode(cursor.string()?);
                }
                attribute.tag = self.text.decode(cursor.string()?);
                attribute.flags = cursor.u8()?;
                if options & 0x01 != 0 {
                    attribute.field_length = cursor.u8()?;
                }
                text_options(cursor, options >> 1, &mut attribute.text, &mut common)?;
                if kind == KIND_ATTDEF {
                    Shape::Attdef(attribute)
                } else {
                    Shape::Attrib(attribute)
                }
            }
            KIND_TRACE | KIND_SOLID => {
                known = 0x01;
                let points = [
                    cursor.point2()?,
                    cursor.point2()?,
                    cursor.point2()?,
                    cursor.point2()?,
                ];
                if options & 0x01 != 0 {
                    common.extrusion = Some(cursor.point3()?);
                }
                if kind == KIND_SOLID {
                    Shape::Solid { points }
                } else {
                    Shape::Trace { points }
                }
            }
            KIND_FACE3D => {
                known = 0x01;
                let mut points = [(0., 0., 0.); 4];
                for point in &mut points {
                    *point = if no_z {
                        let p = cursor.point2()?;
                        (p.0, p.1, 0.)
                    } else {
                        cursor.point3()?
                    };
                }
                let invisible_edges = if options & 0x01 != 0 {
                    cursor.u16()?
                } else {
                    0
                };
                Shape::Face3d {
                    points,
                    invisible_edges,
                }
            }
            KIND_INSERT => {
                known = 0x1FF;
                let block = cursor.u16()?;
                let insert = cursor.point2()?;
                let mut scale = (1., 1., 1.);
                if options & 0x01 != 0 {
                    scale.0 = cursor.f64()?;
                }
                if options & 0x02 != 0 {
                    scale.1 = cursor.f64()?;
                }
                let rotation = if options & 0x04 != 0 {
                    cursor.f64()?
                } else {
                    0.
                };
                if options & 0x08 != 0 {
                    scale.2 = cursor.f64()?;
                }
                let columns = if options & 0x10 != 0 {
                    cursor.u16()?
                } else {
                    1
                };
                let rows = if options & 0x20 != 0 {
                    cursor.u16()?
                } else {
                    1
                };
                let (mut column_spacing, mut row_spacing) = (0., 0.);
                let tail = if options & 0x100 != 0 { 24 } else { 0 };
                if options & 0x80 != 0 {
                    if options & 0x40 != 0 {
                        column_spacing = cursor.f64()?;
                    }
                    row_spacing = cursor.f64()?;
                } else if options & 0x40 != 0 {
                    // One bit covers both spacings; a spacing is stored for
                    // each direction that repeats.
                    if cursor.remaining() >= tail + 16 {
                        column_spacing = cursor.f64()?;
                        row_spacing = cursor.f64()?;
                    } else if columns > 1 || rows <= 1 {
                        column_spacing = cursor.f64()?;
                    } else {
                        row_spacing = cursor.f64()?;
                    }
                }
                if options & 0x100 != 0 {
                    common.extrusion = Some(cursor.point3()?);
                }
                Shape::Insert {
                    block,
                    insert,
                    scale,
                    rotation,
                    columns,
                    rows,
                    column_spacing,
                    row_spacing,
                    attributes: Vec::new(),
                }
            }
            KIND_POLYLINE => {
                known = 0x1FF;
                let flags = if options & 0x01 != 0 { cursor.u8()? } else { 0 };
                let start_width = if options & 0x02 != 0 {
                    cursor.f64()?
                } else {
                    0.
                };
                let end_width = if options & 0x04 != 0 {
                    cursor.f64()?
                } else {
                    0.
                };
                if options & 0x08 != 0 {
                    common.extrusion = Some(cursor.point3()?);
                }
                let m = if options & 0x10 != 0 {
                    cursor.u16()?
                } else {
                    0
                };
                let n = if options & 0x20 != 0 {
                    cursor.u16()?
                } else {
                    0
                };
                let m_density = if options & 0x40 != 0 {
                    cursor.u16()?
                } else {
                    0
                };
                let n_density = if options & 0x80 != 0 {
                    cursor.u16()?
                } else {
                    0
                };
                if options & 0x100 != 0 {
                    cursor.u16()?; // curve type
                }
                Shape::Polyline {
                    flags,
                    start_width,
                    end_width,
                    m,
                    n,
                    m_density,
                    n_density,
                    vertices: Vec::new(),
                }
            }
            KIND_DIMENSION => {
                known = 0xE7FF;
                let mut dim = DimensionData {
                    block: cursor.u16()?,
                    point10: cursor.point3()?,
                    text_midpoint: cursor.point2()?,
                    ..Default::default()
                };
                if options & 0x01 != 0 {
                    dim.point12 = Some(cursor.point2()?);
                }
                if options & 0x02 != 0 {
                    dim.flags = cursor.u8()?;
                }
                if options & 0x04 != 0 {
                    dim.text = self.text.decode(cursor.string()?);
                }
                if options & 0x08 != 0 {
                    dim.point13 = cursor.point3()?;
                }
                if options & 0x10 != 0 {
                    dim.point14 = cursor.point3()?;
                }
                if options & 0x20 != 0 {
                    dim.point15 = cursor.point3()?;
                }
                if options & 0x40 != 0 {
                    dim.point16 = cursor.point2()?;
                }
                if options & 0x80 != 0 {
                    dim.leader_length = cursor.f64()?;
                }
                if options & 0x100 != 0 {
                    dim.rotation = cursor.f64()?;
                }
                if options & 0x200 != 0 {
                    dim.oblique = cursor.f64()?;
                }
                if options & 0x400 != 0 {
                    dim.text_rotation = cursor.f64()?;
                }
                // The fields behind the two unknown bits cannot be skipped;
                // the points read so far are kept.
                if options & 0x1800 == 0 {
                    if options & 0x2000 != 0 {
                        dim.horizontal_direction = cursor.f64()?;
                    }
                    if options & 0x4000 != 0 {
                        common.extrusion = Some(cursor.point3()?);
                    }
                    if options & 0x8000 != 0 {
                        cursor.u16()?; // dimension style index
                    }
                }
                Shape::Dimension(dim)
            }
            KIND_VIEWPORT => {
                known = u16::MAX;
                Shape::Viewport
            }
            _ => {
                known = u16::MAX;
                Shape::Unsupported(kind)
            }
        };
        Ok((common, shape, options & !known != 0))
    }

    fn vertex(&mut self, record: &RawRecord<'_>) -> Option<Vertex> {
        let mut cursor = Cursor::new(record.body);
        let parsed = (|| -> Field<(Vertex, u16)> {
            let (common, options, _) = common(&mut cursor, KIND_VERTEX, record.flags)?;
            let mut vertex = Vertex {
                elevation: common.elevation,
                ..Default::default()
            };
            if options & 0x4000 == 0 {
                vertex.position = Some(cursor.point2()?);
            }
            if options & 0x01 != 0 {
                vertex.start_width = Some(cursor.f64()?);
            }
            if options & 0x02 != 0 {
                vertex.end_width = Some(cursor.f64()?);
            }
            if options & 0x04 != 0 {
                vertex.bulge = cursor.f64()?;
            }
            if options & 0x08 != 0 {
                vertex.flags = cursor.u8()?;
            }
            if options & 0x10 != 0 {
                cursor.f64()?; // curve fit tangent direction
            }
            for (bit, slot) in [(0x20, 0), (0x40, 1), (0x80, 2), (0x100, 3)] {
                if options & bit != 0 {
                    vertex.face[slot] = cursor.i16()?;
                }
            }
            Ok((vertex, options))
        })();
        match parsed {
            Ok((vertex, options)) => {
                if options & !0x41FF != 0 {
                    self.partial("VERTEX with options this reader does not know");
                } else if cursor.remaining() != 0 {
                    self.partial("VERTEX with bytes left unread");
                }
                Some(vertex)
            }
            Err(Short) => {
                self.problem("VERTEX cut short");
                None
            }
        }
    }

    /// The entities of a run of records, with VERTEX and ATTRIB records
    /// folded into the POLYLINE or INSERT they follow.
    fn entities(&mut self, records: &[RawRecord<'_>]) -> Vec<Entity> {
        let mut out = Vec::new();
        let mut index = 0;
        while index < records.len() {
            let record = &records[index];
            index += 1;
            let kind = record.kind & 0x7F;
            let deleted = record.kind & 0x80 != 0;
            *self.stats.records.entry(kind_name(kind)).or_default() += 1;
            match kind {
                KIND_POLYLINE => {
                    let mut entity = if deleted { None } else { self.entity(record) };
                    while let Some(next) = records.get(index) {
                        let next_kind = next.kind & 0x7F;
                        if next_kind != KIND_VERTEX && next_kind != KIND_SEQEND {
                            self.partial("POLYLINE without SEQEND");
                            break;
                        }
                        index += 1;
                        *self.stats.records.entry(kind_name(next_kind)).or_default() += 1;
                        if next_kind == KIND_SEQEND {
                            break;
                        }
                        if next.kind & 0x80 != 0 {
                            continue;
                        }
                        if let Some(Entity {
                            shape: Shape::Polyline { vertices, .. },
                            ..
                        }) = entity.as_mut()
                        {
                            if let Some(vertex) = self.vertex(next) {
                                vertices.push(vertex);
                            }
                        }
                    }
                    out.extend(entity);
                }
                KIND_INSERT => {
                    let mut entity = if deleted { None } else { self.entity(record) };
                    if record.flags & 0x80 != 0 {
                        while let Some(next) = records.get(index) {
                            let next_kind = next.kind & 0x7F;
                            if next_kind != KIND_ATTRIB && next_kind != KIND_SEQEND {
                                self.partial("INSERT attributes without SEQEND");
                                break;
                            }
                            index += 1;
                            *self.stats.records.entry(kind_name(next_kind)).or_default() += 1;
                            if next_kind == KIND_SEQEND {
                                break;
                            }
                            if next.kind & 0x80 != 0 {
                                continue;
                            }
                            let attribute = self.entity(next);
                            if let (
                                Some(Entity {
                                    shape: Shape::Insert { attributes, .. },
                                    ..
                                }),
                                Some(Entity {
                                    common,
                                    shape: Shape::Attrib(parsed),
                                }),
                            ) = (entity.as_mut(), attribute)
                            {
                                attributes.push((common, parsed));
                            }
                        }
                    }
                    out.extend(entity);
                }
                KIND_VERTEX | KIND_ATTRIB | KIND_SEQEND => {
                    if !deleted {
                        self.problem(format!("{} outside a sequence", kind_name(kind)));
                    }
                }
                KIND_JUMP => self.problem("JUMP record (relocated entities are not followed)"),
                KIND_BLOCK | KIND_ENDBLK => {}
                _ => {
                    if !deleted {
                        out.extend(self.entity(record));
                    }
                }
            }
        }
        out
    }
}

fn fixed_name(record: &[u8], start: usize, length: usize) -> &[u8] {
    &record[start..start + length]
}

fn check_tag(data: &[u8]) -> Result<()> {
    if data.len() < 6 || &data[..6] != super::VERSION_TAG.as_bytes() {
        return Err(unsupported("not an AC1009 (AutoCAD R11/R12) drawing"));
    }
    Ok(())
}

/// Read an `AC1009` drawing.
pub fn read_drawing(data: &[u8]) -> Result<Drawing> {
    check_tag(data)?;
    if data.len() < 0x5E {
        return Err(format_error("AC1009 header is cut short"));
    }
    let word = |offset: usize| u32_at(data, offset).unwrap_or(0);
    let entities_section = {
        let (start, end) = (word(0x14), word(0x18));
        if end < start {
            return Err(format_error("entity section ends before it starts"));
        }
        section(data, start, end - start, "entity")?
    };
    let blocks_section = section(data, word(0x1C), word(0x20) & SECTION_SIZE_MASK, "block")?;
    let extra_bytes = (word(0x28) & SECTION_SIZE_MASK) as usize;

    // Table descriptors: record size, record count, flags, address.
    let mut tables: [(usize, usize); 4] = [(0, 0); 4];
    for (index, table) in tables.iter_mut().enumerate() {
        let at = 0x2C + 10 * index;
        let size = u16_at(data, at).unwrap_or(0) as usize;
        let count = u16_at(data, at + 2).unwrap_or(0) as usize;
        let address = word(at + 6) as usize;
        if size != TABLE_RECORD_SIZES[index] {
            return Err(unsupported(format!(
                "AC1009 drawing with a {} table record of {size} bytes; this layout is not read",
                TABLE_NAMES[index]
            )));
        }
        if address
            .checked_add(size * count)
            .is_none_or(|end| end > data.len())
        {
            return Err(format_error(format!(
                "{} table lies outside the file",
                TABLE_NAMES[index]
            )));
        }
        *table = (address, count);
    }
    let table_record = |table: usize, index: usize| -> &[u8] {
        let (address, _) = tables[table];
        let size = TABLE_RECORD_SIZES[table];
        &data[address + index * size..address + (index + 1) * size]
    };

    // Header variables sit at fixed offsets in front of the entity section.
    let header_end = entities_section.start.min(data.len());
    let head = &data[..header_end];
    let defaults = Header::default();
    let header = Header {
        codepage: u16_at(head, 0x3F9).unwrap_or(0),
        insertion_base: point3_at(head, 0x5E).unwrap_or(defaults.insertion_base),
        ext_min: point3_at(head, 0x78).unwrap_or(defaults.ext_min),
        ext_max: point3_at(head, 0x90).unwrap_or(defaults.ext_max),
        ltscale: f64_at(head, 0x132).unwrap_or(defaults.ltscale),
        lunits: u16_at(head, 0x164).unwrap_or(defaults.lunits),
        luprec: u16_at(head, 0x166).unwrap_or(defaults.luprec),
        aunits: u16_at(head, 0x18A).unwrap_or(defaults.aunits),
        auprec: u16_at(head, 0x18C).unwrap_or(defaults.auprec),
        tilemode: u16_at(head, 0x631).unwrap_or(defaults.tilemode),
    };

    let mut stats = ReadStats {
        extra_section_bytes: extra_bytes,
        ..Default::default()
    };
    let mut text = TextDecoder::new(header.codepage);

    let layers = (0..tables[TABLE_LAYER].1)
        .map(|index| {
            let record = table_record(TABLE_LAYER, index);
            Layer {
                flags: record[0],
                name: text.decode(fixed_name(record, 1, 32)),
                color: i16::from_le_bytes([record[35], record[36]]),
                linetype: u16::from_le_bytes([record[37], record[38]]),
            }
        })
        .collect();
    let linetypes = (0..tables[TABLE_LTYPE].1)
        .map(|index| {
            let record = table_record(TABLE_LTYPE, index);
            let count = (record[84] as usize).min(12);
            let dashes = (0..count)
                .map(|dash| f64_at(record, 93 + 8 * dash).unwrap_or(0.))
                .collect();
            Linetype {
                flags: record[0],
                name: text.decode(fixed_name(record, 1, 32)),
                description: text.decode(fixed_name(record, 35, 48)),
                dashes,
            }
        })
        .collect();
    let styles = (0..tables[TABLE_STYLE].1)
        .map(|index| {
            let record = table_record(TABLE_STYLE, index);
            TextStyle {
                flags: record[0],
                name: text.decode(fixed_name(record, 1, 32)),
                height: f64_at(record, 35).unwrap_or(0.),
                width: f64_at(record, 43).unwrap_or(1.),
                oblique: f64_at(record, 51).unwrap_or(0.),
                generation: record[59],
                last_height: f64_at(record, 60).unwrap_or(0.),
                font: text.decode(fixed_name(record, 68, 64)),
                bigfont: text.decode(fixed_name(record, 132, 64)),
            }
        })
        .collect();
    let mut blocks: Vec<Block> = (0..tables[TABLE_BLOCK].1)
        .map(|index| {
            let record = table_record(TABLE_BLOCK, index);
            Block {
                flags: record[0],
                name: text.decode(fixed_name(record, 1, 32)),
                entity_name: None,
                base_point: (0., 0., 0.),
                entities: Vec::new(),
                defined: false,
            }
        })
        .collect();
    let block_offsets: Vec<usize> = (0..tables[TABLE_BLOCK].1)
        .map(|index| {
            (u32_at(table_record(TABLE_BLOCK, index), 35).unwrap_or(0) & SECTION_SIZE_MASK) as usize
        })
        .collect();

    let entity_records = records(data, &entities_section, &mut stats);
    let block_records = records(data, &blocks_section, &mut stats);
    let mut parser = Parser {
        text,
        stats: &mut stats,
    };
    let entities = parser.entities(&entity_records);

    // A block's records run from its BLOCK record to the next ENDBLK.
    for (block, offset) in blocks.iter_mut().zip(&block_offsets) {
        let Ok(first) = block_records.binary_search_by_key(offset, |record| record.offset) else {
            parser.problem("block record without a BLOCK entity");
            continue;
        };
        let head = &block_records[first];
        if head.kind & 0x7F != KIND_BLOCK {
            parser.problem("block record without a BLOCK entity");
            continue;
        }
        *parser.stats.records.entry("BLOCK").or_default() += 1;
        let mut cursor = Cursor::new(head.body);
        let parsed = (|| -> Field<((f64, f64, f64), u16)> {
            let (common, options, _) = common(&mut cursor, KIND_BLOCK, head.flags)?;
            let base = cursor.point2()?;
            Ok(((base.0, base.1, common.elevation), options))
        })();
        let Ok((base_point, options)) = parsed else {
            parser.problem("BLOCK cut short");
            continue;
        };
        block.base_point = base_point;
        let mut name_read = true;
        if options & 0x02 != 0 {
            name_read = cursor.string().is_ok(); // external reference path
        }
        if name_read && options & 0x04 != 0 {
            if let Ok(name) = cursor.string() {
                block.entity_name = Some(parser.text.decode(name));
            }
        }
        if options & !0x06 != 0 {
            parser.partial("BLOCK with options this reader does not know");
        }
        let end = block_records[first + 1..]
            .iter()
            .position(|record| matches!(record.kind & 0x7F, KIND_ENDBLK | KIND_BLOCK))
            .map_or(block_records.len(), |position| first + 1 + position);
        if block_records
            .get(end)
            .is_some_and(|record| record.kind & 0x7F == KIND_ENDBLK)
        {
            *parser.stats.records.entry("ENDBLK").or_default() += 1;
        } else {
            parser.partial("BLOCK without ENDBLK");
        }
        block.entities = parser.entities(&block_records[first + 1..end]);
        block.defined = true;
    }

    let (guessed, non_ascii) = (parser.text.guessed_shift_jis, parser.text.non_ascii);
    stats.guessed_shift_jis = guessed;
    stats.non_ascii_strings = non_ascii;
    Ok(Drawing {
        version: super::VERSION_TAG.to_string(),
        header,
        layers,
        linetypes,
        styles,
        blocks,
        entities,
        stats,
    })
}

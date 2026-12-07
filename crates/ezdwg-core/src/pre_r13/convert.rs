//! A pre-R13 drawing as a [`WriterDocument`].

use std::collections::{BTreeMap, HashSet};
use std::f64::consts::FRAC_PI_2;

use crate::bit::bit_reader::dwg_codepage_encoding;
use crate::bit::legacy_text::{is_representable, replace_unrepresentable};
use crate::core::error::{DwgError, ErrorKind};
use crate::core::result::Result;
use crate::dwg::version::DwgVersion;
use crate::writer::ir::{
    ArcEntity, AttributeEntity, BlockDef, CircleEntity, CommonEntityProps, DimensionEntity,
    DimensionKind, EntityFormatting, Face3dEntity, InsertEntity, LayerDef, LineEntity, LinetypeDef,
    PlanarFaceEntity, PointEntity, PolylineEntity, PolylineVertex, TextEntity, TextStyleDef,
    WriterDocument, WriterEntity, WriterMetadata,
};
use crate::writer::r2000::write_document;
use crate::writer::validation::validate_entity;
use crate::writer::WriterConfig;

use super::model::*;

/// An INSERT array is written as one INSERT per copy. This many copies beyond
/// the first of each array are written for the whole drawing.
const MAX_ARRAY_COPIES: usize = 100_000;
/// Faces written for one mesh, at most.
const MAX_MESH_FACES: usize = 1_000_000;
const BYBLOCK_LINETYPE: u16 = 32766;
const BYLAYER_LINETYPE: u16 = 32767;

/// What the conversion to AC1015 kept, changed and left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversionReport {
    pub source_version: String,
    /// `$DWGCODEPAGE` index of the source; 0 when it states none.
    pub source_codepage: u16,
    /// Code page index the converted drawing is written in.
    pub codepage: u16,
    /// Records read from the entity and block sections, per kind.
    pub records: BTreeMap<String, usize>,
    /// Entities written, per kind.
    pub written: BTreeMap<String, usize>,
    /// Entities and records left out, per reason.
    pub skipped: BTreeMap<String, usize>,
    /// Records kept although part of them was not read, per reason.
    pub partial: BTreeMap<String, usize>,
    /// Changes made on the way (renamed tables entries, replaced characters, ...).
    pub changes: BTreeMap<String, usize>,
}

fn finite(value: f64) -> bool {
    value.is_finite()
}

fn finite3(p: (f64, f64, f64)) -> bool {
    p.0.is_finite() && p.1.is_finite() && p.2.is_finite()
}

fn clean_name_chars(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| {
            if c.is_control() || "<>/\\\":;?*|,=`".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(255)
        .collect()
}

struct Converter<'a> {
    drawing: &'a Drawing,
    codepage: u16,
    report: ConversionReport,
    layer_names: Vec<String>,
    /// `None` = the continuous linetype.
    linetype_names: Vec<Option<String>>,
    style_names: Vec<Option<String>>,
    block_names: Vec<Option<String>>,
    /// Copies of INSERT arrays that may still be written.
    array_budget: usize,
}

impl<'a> Converter<'a> {
    fn changed(&mut self, what: &str, count: usize) {
        if count > 0 {
            *self.report.changes.entry(what.to_string()).or_default() += count;
        }
    }

    fn skip(&mut self, reason: impl Into<String>) {
        *self.report.skipped.entry(reason.into()).or_default() += 1;
    }

    /// `value` as the output code page stores it. A character the code page
    /// lacks is written as a `\U+XXXX` escape, which reads back as the character.
    fn text(&mut self, value: &str) -> String {
        if is_representable(self.codepage, value) != Some(false) {
            return value.to_string();
        }
        let mut out = String::with_capacity(value.len());
        let mut escaped = 0usize;
        let mut buffer = [0u8; 4];
        for character in value.chars() {
            if is_representable(self.codepage, character.encode_utf8(&mut buffer)) == Some(true) {
                out.push(character);
                continue;
            }
            let mut units = [0u16; 2];
            for unit in character.encode_utf16(&mut units) {
                out.push_str(&format!("\\U+{unit:04X}"));
            }
            escaped += 1;
        }
        self.changed(
            "characters outside the code page written as escapes",
            escaped,
        );
        out
    }

    /// A table name the writer accepts, unique in `taken` (upper case).
    fn name(&mut self, raw: &str, fallback: &str, taken: &mut HashSet<String>) -> String {
        let mut name = clean_name_chars(raw);
        if let Some((text, _)) = replace_unrepresentable(self.codepage, &name, "_") {
            name = text;
        }
        if name.is_empty() {
            name = fallback.to_string();
        }
        if name != raw {
            self.changed("table names rewritten", 1);
        }
        if !taken.insert(name.to_uppercase()) {
            let base = name.clone();
            let mut n = 2;
            loop {
                name = format!("{base}_{n}");
                if taken.insert(name.to_uppercase()) {
                    break;
                }
                n += 1;
            }
            self.changed("duplicate table names renamed", 1);
        }
        name
    }

    fn metadata(&mut self) -> WriterMetadata {
        let header = &self.drawing.header;
        let mut metadata = WriterMetadata {
            codepage: self.codepage,
            ..Default::default()
        };
        if (1..=5).contains(&header.lunits) {
            metadata.lunits = header.lunits;
        }
        if header.luprec <= 8 {
            metadata.luprec = header.luprec;
        }
        if header.aunits <= 4 {
            metadata.aunits = header.aunits;
        }
        if header.auprec <= 8 {
            metadata.auprec = header.auprec;
        }
        if finite(header.ltscale) && header.ltscale > 0. {
            metadata.ltscale = header.ltscale;
        }
        if finite3(header.insertion_base) {
            metadata.insertion_base = header.insertion_base;
        }
        let (min, max) = (header.ext_min, header.ext_max);
        let sane = |p: (f64, f64, f64)| {
            finite3(p) && p.0.abs() < 1e19 && p.1.abs() < 1e19 && p.2.abs() < 1e19
        };
        if sane(min) && sane(max) && min.0 <= max.0 && min.1 <= max.1 {
            metadata.ext_min = Some(min);
            metadata.ext_max = Some(max);
        }
        metadata
    }

    fn linetypes(&mut self) -> Vec<LinetypeDef> {
        let mut taken: HashSet<String> = ["BYLAYER", "BYBLOCK", "CONTINUOUS"]
            .into_iter()
            .map(String::from)
            .collect();
        let mut out = Vec::new();
        for (index, linetype) in self.drawing.linetypes.iter().enumerate() {
            let upper = linetype.name.trim().to_uppercase();
            if upper.is_empty() || matches!(upper.as_str(), "BYLAYER" | "BYBLOCK" | "CONTINUOUS") {
                self.linetype_names.push(None);
                continue;
            }
            let name = self.name(&linetype.name, &format!("LTYPE_{index}"), &mut taken);
            let dashes: Vec<f64> = linetype
                .dashes
                .iter()
                .copied()
                .filter(|dash| dash.is_finite())
                .take(12)
                .collect();
            let description = self.text(&linetype.description);
            self.linetype_names.push(Some(name.clone()));
            out.push(LinetypeDef {
                name,
                description,
                dashes,
            });
        }
        out
    }

    fn layers(&mut self) -> Vec<LayerDef> {
        let mut taken = HashSet::new();
        let mut out = Vec::new();
        for (index, layer) in self.drawing.layers.iter().enumerate() {
            let name = self.name(&layer.name, &format!("LAYER_{index}"), &mut taken);
            let color = layer.color.unsigned_abs();
            let linetype = self
                .linetype_names
                .get(layer.linetype as usize)
                .cloned()
                .flatten()
                .unwrap_or_else(|| "Continuous".to_string());
            self.layer_names.push(name.clone());
            out.push(LayerDef {
                name,
                color_index: if (1..=255).contains(&color) { color } else { 7 },
                linetype,
                frozen: layer.flags & 0x01 != 0,
                off: layer.color < 0,
                locked: layer.flags & 0x04 != 0,
                ..Default::default()
            });
        }
        if !taken.contains("0") {
            out.insert(0, LayerDef::default());
        }
        out
    }

    fn styles(&mut self) -> Vec<TextStyleDef> {
        let mut taken = HashSet::new();
        let mut out = Vec::new();
        for (index, style) in self.drawing.styles.iter().enumerate() {
            // A shape file entry (bit 0) is not a text style.
            if style.flags & 0x01 != 0 || style.name.trim().is_empty() {
                self.style_names.push(None);
                continue;
            }
            let name = self.name(&style.name, &format!("STYLE_{index}"), &mut taken);
            let font = self.text(&style.font);
            let bigfont = self.text(&style.bigfont);
            self.style_names.push(Some(name.clone()));
            out.push(TextStyleDef {
                name,
                vertical: style.flags & 0x04 != 0,
                height: if finite(style.height) && style.height >= 0. {
                    style.height
                } else {
                    0.
                },
                width: if finite(style.width) && style.width > 0. {
                    style.width
                } else {
                    1.
                },
                oblique: if finite(style.oblique) && style.oblique.abs() < FRAC_PI_2 {
                    style.oblique
                } else {
                    0.
                },
                generation: style.generation & 6,
                last_height: if finite(style.last_height) && style.last_height >= 0. {
                    style.last_height
                } else {
                    0.
                },
                font,
                bigfont,
            });
        }
        if !taken.contains("STANDARD") {
            out.push(TextStyleDef::default());
        }
        out
    }

    fn block_names(&mut self) {
        // Anonymous names (`*D12`) and plain names are told apart by the star.
        let mut taken_plain = HashSet::new();
        let mut taken_anonymous = HashSet::new();
        for (index, block) in self.drawing.blocks.iter().enumerate() {
            if !block.defined {
                self.block_names.push(None);
                continue;
            }
            // The contents of an external reference are not in the file.
            if block.flags & 0x04 != 0 {
                self.skip("block of an external reference");
                self.block_names.push(None);
                continue;
            }
            // The table has the prefix of an anonymous block (`*D`). The BLOCK
            // entity may have the full name; without one the block is numbered
            // by its place in the table.
            let anonymous = block.flags & 0x01 != 0;
            let table_name = block.name.trim();
            let entity_name = block
                .entity_name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .filter(|name| !(anonymous && name.eq_ignore_ascii_case(table_name)));
            let raw = match entity_name {
                Some(name) => name.to_string(),
                None if anonymous => format!("{table_name}{index}"),
                None => table_name.to_string(),
            };
            // The blocks of the two spaces hold nothing in this format: their
            // entities are in the entity section.
            let upper = raw.to_uppercase();
            if [
                "*MODEL_SPACE",
                "*PAPER_SPACE",
                "$MODEL_SPACE",
                "$PAPER_SPACE",
            ]
            .iter()
            .any(|reserved| upper.starts_with(reserved))
            {
                if !block.entities.is_empty() {
                    self.skip("block with the name of a space");
                }
                self.block_names.push(None);
                continue;
            }
            let fallback = format!("BLOCK_{index}");
            let name = match raw.strip_prefix('*') {
                Some(rest) => format!("*{}", self.name(rest, &fallback, &mut taken_anonymous)),
                None => self.name(&raw, &fallback, &mut taken_plain),
            };
            self.block_names.push(Some(name));
        }
    }

    fn common(&mut self, source: &Common) -> CommonEntityProps {
        let linetype = match source.linetype {
            None | Some(BYLAYER_LINETYPE) => String::new(),
            Some(BYBLOCK_LINETYPE) => "BYBLOCK".to_string(),
            Some(index) => match self.linetype_names.get(index as usize) {
                Some(Some(name)) => name.clone(),
                Some(None) => "CONTINUOUS".to_string(),
                None => String::new(),
            },
        };
        let mut formatting = EntityFormatting::default();
        if finite(source.thickness) {
            formatting.thickness = source.thickness;
        }
        if let Some(extrusion) = source.extrusion {
            let length = extrusion.0.hypot(extrusion.1).hypot(extrusion.2);
            if length.is_finite() && length > 1e-9 {
                formatting.extrusion = extrusion;
            }
        }
        CommonEntityProps {
            handle: None,
            layer_name: self
                .layer_names
                .get(source.layer as usize)
                .cloned()
                .unwrap_or_else(|| "0".to_string()),
            color_index: source.color.map(u16::from),
            true_color: None,
            linetype,
            style_name: String::new(),
            formatting,
        }
    }

    /// Common properties for kinds that carry neither thickness nor extrusion.
    fn plain_common(&mut self, source: &Common) -> CommonEntityProps {
        let mut common = self.common(source);
        common.formatting.thickness = 0.;
        common.formatting.extrusion = (0., 0., 1.);
        common
    }

    fn push(&mut self, out: &mut Vec<WriterEntity>, entity: WriterEntity, kind: &str) {
        match validate_entity(&entity, self.codepage) {
            Ok(()) => {
                *self.report.written.entry(kind.to_string()).or_default() += 1;
                out.push(entity);
            }
            Err(_) => self.skip(format!(
                "{kind} with values the AC1015 writer does not take"
            )),
        }
    }

    fn text_entity(
        &mut self,
        source: &Common,
        data: &TextData,
        allow_empty: bool,
    ) -> Option<TextEntity> {
        let style = data.style.unwrap_or(0) as usize;
        let style_name = self.style_names.get(style).cloned().flatten();
        let mut height = data.height;
        if !(finite(height) && height > 0.) {
            height = self
                .drawing
                .styles
                .get(style)
                .map_or(0., |style| style.height);
        }
        if !(finite(height) && height > 0.) || (data.text.is_empty() && !allow_empty) {
            return None;
        }
        let mut common = self.common(source);
        common.style_name = style_name.unwrap_or_default();
        let z = if finite(source.elevation) {
            source.elevation
        } else {
            0.
        };
        let formatting = &mut common.formatting;
        if finite(data.oblique) && data.oblique.abs() < FRAC_PI_2 {
            formatting.oblique = data.oblique;
        }
        if let Some(width) = data.width_factor {
            if finite(width) && width > 0. {
                formatting.width_factor = width;
            }
        }
        formatting.generation = u16::from(data.generation & 6);
        formatting.halign = u16::from(data.halign.min(5));
        formatting.valign = if formatting.halign >= 3 {
            0
        } else {
            u16::from(data.valign.min(3))
        };
        if formatting.halign != 0 || formatting.valign != 0 {
            let anchor = data.alignment.unwrap_or(data.insert);
            formatting.alignment = Some((anchor.0, anchor.1, z));
        }
        Some(TextEntity {
            common,
            text: self.text(&data.text),
            insert: (data.insert.0, data.insert.1, z),
            height,
            rotation_rad: if finite(data.rotation) {
                data.rotation
            } else {
                0.
            },
        })
    }

    fn attribute(
        &mut self,
        source: &Common,
        data: &AttributeData,
        with_prompt: bool,
    ) -> Option<AttributeEntity> {
        let text = self.text_entity(source, &data.text, true)?;
        Some(AttributeEntity {
            text,
            tag: self.text(&data.tag),
            prompt: if with_prompt {
                self.text(&data.prompt)
            } else {
                String::new()
            },
            flags: data.flags & 15,
            field_length: u16::from(data.field_length),
        })
    }

    fn insert(&mut self, out: &mut Vec<WriterEntity>, entity: &Entity) {
        let Shape::Insert {
            block,
            insert,
            scale,
            rotation,
            columns,
            rows,
            column_spacing,
            row_spacing,
            attributes,
        } = &entity.shape
        else {
            return;
        };
        let Some(Some(block_name)) = self.block_names.get(*block as usize).cloned() else {
            self.skip("INSERT of a block that is not in the file");
            return;
        };
        let mut common = self.common(&entity.common);
        common.formatting.thickness = 0.;
        let z = entity.common.elevation;
        let rotation = if finite(*rotation) { *rotation } else { 0. };
        let mut kept = Vec::new();
        let mut loose_texts = Vec::new();
        let mut tags = HashSet::new();
        for (attribute_common, data) in attributes {
            let Some(attribute) = self.attribute(attribute_common, data, false) else {
                self.skip("ATTRIB without a text height");
                continue;
            };
            let candidate = WriterEntity::Attrib(Box::new(attribute.clone()));
            if validate_entity(&candidate, self.codepage).is_ok()
                && tags.insert(attribute.tag.to_uppercase())
            {
                kept.push(attribute);
            } else if attribute.flags & 0x01 == 0 && !attribute.text.text.is_empty() {
                // The value stays visible as a text.
                loose_texts.push(attribute.text);
                self.changed("attributes written as texts", 1);
            } else {
                self.skip("ATTRIB the AC1015 writer does not take");
            }
        }
        let copies_x = (*columns).max(1) as usize;
        let copies_y = (*rows).max(1) as usize;
        let total = copies_x.saturating_mul(copies_y);
        let extra = (total - 1).min(self.array_budget);
        self.array_budget -= extra;
        if total > 1 {
            self.changed("INSERT arrays written as single inserts", 1);
        }
        if total - 1 > extra {
            *self
                .report
                .skipped
                .entry("copies of INSERT arrays beyond the limit".to_string())
                .or_default() += total - 1 - extra;
        }
        let (sin, cos) = rotation.sin_cos();
        let mut written = 0usize;
        'copies: for row in 0..copies_y {
            for column in 0..copies_x {
                if written > extra {
                    break 'copies;
                }
                let (dx, dy) = (column as f64 * column_spacing, row as f64 * row_spacing);
                let point = (
                    insert.0 + dx * cos - dy * sin,
                    insert.1 + dx * sin + dy * cos,
                    z,
                );
                let attributes = if written == 0 {
                    std::mem::take(&mut kept)
                } else {
                    Vec::new()
                };
                self.push(
                    out,
                    WriterEntity::Insert(Box::new(InsertEntity {
                        common: common.clone(),
                        block_name: block_name.clone(),
                        insert: point,
                        scale: *scale,
                        rotation_rad: rotation,
                        attributes,
                    })),
                    "INSERT",
                );
                written += 1;
            }
        }
        for text in loose_texts {
            self.push(out, WriterEntity::Text(text), "TEXT");
        }
    }

    fn polyline(&mut self, out: &mut Vec<WriterEntity>, entity: &Entity) {
        let Shape::Polyline {
            flags,
            start_width,
            end_width,
            m,
            n,
            m_density,
            n_density,
            vertices,
        } = &entity.shape
        else {
            return;
        };
        let spline_fit = flags & 0x04 != 0;
        if flags & 0x40 != 0 {
            self.polyface(out, entity, vertices);
            return;
        }
        if flags & 0x10 != 0 {
            self.mesh(
                out,
                entity,
                *flags,
                (*m, *n),
                (*m_density, *n_density),
                vertices,
            );
            return;
        }
        // A spline-fit polyline keeps its control frame next to the fitted
        // vertices; only the fitted ones are drawn.
        let shown: Vec<&Vertex> = vertices
            .iter()
            .filter(|vertex| vertex.position.is_some() && !(spline_fit && vertex.flags & 0x10 != 0))
            .collect();
        if shown.len() < 2 {
            self.skip("POLYLINE with fewer than two vertices");
            return;
        }
        if flags & 0x08 != 0 {
            let common = self.plain_common(&entity.common);
            let vertices = shown
                .iter()
                .map(|vertex| {
                    let p = vertex.position.unwrap_or((0., 0.));
                    PolylineVertex {
                        position: (p.0, p.1, vertex.elevation),
                        ..Default::default()
                    }
                })
                .collect();
            self.push(
                out,
                WriterEntity::Polyline3d(PolylineEntity {
                    common,
                    flags: u16::from(flags & 0x09),
                    width_start: 0.,
                    width_end: 0.,
                    vertices,
                }),
                "POLYLINE",
            );
            return;
        }
        let mut common = self.common(&entity.common);
        if finite(entity.common.elevation) {
            common.formatting.elevation = entity.common.elevation;
        }
        let width = |value: f64| {
            if value.is_finite() && value >= 0. {
                value
            } else {
                0.
            }
        };
        let (default_start, default_end) = (width(*start_width), width(*end_width));
        let vertices = shown
            .iter()
            .map(|vertex| {
                let p = vertex.position.unwrap_or((0., 0.));
                PolylineVertex {
                    position: (p.0, p.1, 0.),
                    start_width: vertex.start_width.map_or(default_start, width),
                    end_width: vertex.end_width.map_or(default_end, width),
                    bulge: if vertex.bulge.is_finite() {
                        vertex.bulge
                    } else {
                        0.
                    },
                }
            })
            .collect();
        if flags & 0x06 != 0 {
            self.changed("fitted polylines written with their fitted vertices", 1);
        }
        self.push(
            out,
            WriterEntity::Polyline2d(PolylineEntity {
                common,
                flags: u16::from(flags & 0x81),
                width_start: default_start,
                width_end: default_end,
                vertices,
            }),
            "POLYLINE",
        );
    }

    fn face(
        &mut self,
        out: &mut Vec<WriterEntity>,
        common: &CommonEntityProps,
        points: [(f64, f64, f64); 4],
        invisible: u16,
    ) {
        self.push(
            out,
            WriterEntity::Face3d(Box::new(Face3dEntity {
                common: common.clone(),
                points,
                invisible_edge_flags: invisible & 15,
            })),
            "3DFACE",
        );
    }

    fn polyface(&mut self, out: &mut Vec<WriterEntity>, entity: &Entity, vertices: &[Vertex]) {
        let common = self.plain_common(&entity.common);
        let points: Vec<(f64, f64, f64)> = vertices
            .iter()
            .filter_map(|vertex| vertex.position.map(|p| (p.0, p.1, vertex.elevation)))
            .collect();
        let mut faces = 0usize;
        for record in vertices.iter().filter(|vertex| vertex.position.is_none()) {
            let mut corners = Vec::with_capacity(4);
            let mut invisible = 0u16;
            for (slot, index) in record.face.iter().enumerate() {
                if *index == 0 {
                    break;
                }
                let Some(point) = points.get(index.unsigned_abs() as usize - 1) else {
                    corners.clear();
                    break;
                };
                if *index < 0 {
                    invisible |= 1 << slot;
                }
                corners.push(*point);
            }
            if corners.len() < 3 || faces >= MAX_MESH_FACES {
                continue;
            }
            let last = corners[corners.len() - 1];
            self.face(
                out,
                &common,
                [
                    corners[0],
                    corners[1],
                    corners[2],
                    *corners.get(3).unwrap_or(&last),
                ],
                invisible,
            );
            faces += 1;
        }
        if faces == 0 {
            self.skip("polyface mesh without readable faces");
        } else {
            self.changed("polyface meshes written as 3DFACE entities", 1);
        }
    }

    fn mesh(
        &mut self,
        out: &mut Vec<WriterEntity>,
        entity: &Entity,
        flags: u8,
        counts: (u16, u16),
        densities: (u16, u16),
        vertices: &[Vertex],
    ) {
        let common = self.plain_common(&entity.common);
        let point = |vertex: &Vertex| vertex.position.map(|p| (p.0, p.1, vertex.elevation));
        let fitted: Vec<(f64, f64, f64)> = vertices
            .iter()
            .filter(|vertex| vertex.flags & 0x10 == 0)
            .filter_map(point)
            .collect();
        let all: Vec<(f64, f64, f64)> = vertices.iter().filter_map(point).collect();
        let (rows, columns, grid) = if flags & 0x04 != 0
            && densities.0 > 0
            && densities.1 > 0
            && fitted.len() == densities.0 as usize * densities.1 as usize
        {
            (densities.0 as usize, densities.1 as usize, fitted)
        } else if counts.0 > 0 && counts.1 > 0 && all.len() == counts.0 as usize * counts.1 as usize
        {
            (counts.0 as usize, counts.1 as usize, all)
        } else {
            self.skip("polygon mesh whose vertices do not fill its grid");
            return;
        };
        let (wrap_m, wrap_n) = (flags & 0x01 != 0, flags & 0x20 != 0);
        let last_row = if wrap_m { rows } else { rows - 1 };
        let last_column = if wrap_n { columns } else { columns - 1 };
        if last_row.saturating_mul(last_column) > MAX_MESH_FACES {
            self.skip("polygon mesh beyond the face limit");
            return;
        }
        let at = |row: usize, column: usize| grid[(row % rows) * columns + column % columns];
        for row in 0..last_row {
            for column in 0..last_column {
                self.face(
                    out,
                    &common,
                    [
                        at(row, column),
                        at(row, column + 1),
                        at(row + 1, column + 1),
                        at(row + 1, column),
                    ],
                    0,
                );
            }
        }
        self.changed("polygon meshes written as 3DFACE entities", 1);
    }

    fn dimension(&mut self, out: &mut Vec<WriterEntity>, entity: &Entity, data: &DimensionData) {
        let Some(Some(block_name)) = self.block_names.get(data.block as usize).cloned() else {
            self.skip("DIMENSION whose block is not in the file");
            return;
        };
        let mut common = self.common(&entity.common);
        common.formatting.thickness = 0.;
        let kind = match data.flags & 0x07 {
            0 => DimensionKind::Linear {
                point13: data.point13,
                point14: data.point14,
                point10: data.point10,
                ext_line_rotation: data.oblique,
                dim_rotation: data.rotation,
            },
            1 => DimensionKind::Aligned {
                point13: data.point13,
                point14: data.point14,
                point10: data.point10,
                ext_line_rotation: data.oblique,
            },
            2 => DimensionKind::Angular2Ln {
                point16: data.point16,
                point13: data.point13,
                point14: data.point14,
                point15: data.point15,
                point10: data.point10,
            },
            3 => DimensionKind::Diameter {
                point15: data.point15,
                point10: data.point10,
                leader_length: data.leader_length,
            },
            4 => DimensionKind::Radius {
                point10: data.point10,
                point15: data.point15,
                leader_length: data.leader_length,
            },
            5 => DimensionKind::Angular3Pt {
                point10: data.point10,
                point13: data.point13,
                point14: data.point14,
                point15: data.point15,
            },
            _ => DimensionKind::Ordinate {
                point10: data.point10,
                point13: data.point13,
                point14: data.point14,
                flags2: u8::from(data.flags & 0x40 != 0),
            },
        };
        let dimension = WriterEntity::Dimension(Box::new(DimensionEntity {
            common: common.clone(),
            kind,
            text_midpoint: data.text_midpoint,
            elevation: entity.common.elevation,
            flags: u8::from(data.flags & 0x80 == 0) | (u8::from(data.flags & 0x20 != 0) << 1),
            user_text: self.text(&data.text),
            text_rotation: data.text_rotation,
            horizontal_direction: data.horizontal_direction,
            insert_scale: (1., 1., 1.),
            insert_rotation: 0.,
            attachment_point: 5,
            line_spacing_style: 1,
            line_spacing_factor: 1.,
            // R11/R12 do not store the measured value. A negative value
            // marks it as not computed; zero would read as a measurement.
            actual_measurement: -1.,
            insert_point: data.point12.unwrap_or((0., 0.)),
            dimstyle: "Standard".to_string(),
            block_name: block_name.clone(),
        }));
        if block_name.starts_with('*') && validate_entity(&dimension, self.codepage).is_ok() {
            *self
                .report
                .written
                .entry("DIMENSION".to_string())
                .or_default() += 1;
            out.push(dimension);
            return;
        }
        // The drawn geometry is the block; keep it as a plain insert.
        self.changed("dimensions written as inserts of their blocks", 1);
        self.push(
            out,
            WriterEntity::Insert(Box::new(InsertEntity {
                common,
                block_name,
                insert: (0., 0., 0.),
                scale: (1., 1., 1.),
                rotation_rad: 0.,
                attributes: Vec::new(),
            })),
            "INSERT",
        );
    }

    fn entity(&mut self, out: &mut Vec<WriterEntity>, entity: &Entity) {
        let z = entity.common.elevation;
        match &entity.shape {
            Shape::Line { start, end } => {
                let common = self.common(&entity.common);
                self.push(
                    out,
                    WriterEntity::Line(LineEntity {
                        common,
                        start: *start,
                        end: *end,
                    }),
                    "LINE",
                );
            }
            Shape::Point {
                location,
                x_axis_angle,
            } => {
                let common = self.common(&entity.common);
                self.push(
                    out,
                    WriterEntity::Point(PointEntity {
                        common,
                        location: *location,
                        x_axis_angle: *x_axis_angle,
                    }),
                    "POINT",
                );
            }
            Shape::Circle { center, radius } => {
                let common = self.common(&entity.common);
                self.push(
                    out,
                    WriterEntity::Circle(CircleEntity {
                        common,
                        center: (center.0, center.1, z),
                        radius: *radius,
                    }),
                    "CIRCLE",
                );
            }
            Shape::Arc {
                center,
                radius,
                start_angle,
                end_angle,
            } => {
                let common = self.common(&entity.common);
                self.push(
                    out,
                    WriterEntity::Arc(ArcEntity {
                        common,
                        center: (center.0, center.1, z),
                        radius: *radius,
                        angle_start_rad: *start_angle,
                        angle_end_rad: *end_angle,
                    }),
                    "ARC",
                );
            }
            Shape::Text(data) => match self.text_entity(&entity.common, data, false) {
                Some(text) => self.push(out, WriterEntity::Text(text), "TEXT"),
                None if data.text.is_empty() => self.skip("TEXT without characters"),
                None => self.skip("TEXT without a text height"),
            },
            Shape::Solid { points } | Shape::Trace { points } => {
                let common = self.common(&entity.common);
                let face = PlanarFaceEntity {
                    common,
                    points: points.map(|p| (p.0, p.1, z)),
                };
                if matches!(entity.shape, Shape::Solid { .. }) {
                    self.push(out, WriterEntity::Solid(face), "SOLID");
                } else {
                    self.push(out, WriterEntity::Trace(face), "TRACE");
                }
            }
            Shape::Face3d {
                points,
                invisible_edges,
            } => {
                let common = self.plain_common(&entity.common);
                self.face(out, &common, *points, *invisible_edges);
            }
            Shape::Insert { .. } => self.insert(out, entity),
            Shape::Attdef(data) => match self.attribute(&entity.common, data, true) {
                Some(attribute) => {
                    self.push(out, WriterEntity::Attdef(Box::new(attribute)), "ATTDEF")
                }
                None => self.skip("ATTDEF without a text height"),
            },
            Shape::Attrib(_) => self.skip("ATTRIB outside an INSERT"),
            Shape::Polyline { .. } => self.polyline(out, entity),
            Shape::Dimension(data) => self.dimension(out, entity, data),
            Shape::Viewport => self.skip("VIEWPORT (paper space viewports are not carried over)"),
            Shape::Unsupported(kind) => {
                self.skip(format!("{} (not read)", super::reader::kind_name(*kind)))
            }
        }
    }

    /// Indices of the blocks that lie on a reference cycle.
    fn cyclic_blocks(&self) -> HashSet<usize> {
        let count = self.drawing.blocks.len();
        let edges: Vec<Vec<usize>> = self
            .drawing
            .blocks
            .iter()
            .map(|block| {
                let mut out: Vec<usize> = block
                    .entities
                    .iter()
                    .filter_map(|entity| match &entity.shape {
                        Shape::Insert { block, .. } => Some(*block as usize),
                        Shape::Dimension(data) => Some(data.block as usize),
                        _ => None,
                    })
                    .filter(|index| *index < count)
                    .collect();
                out.sort_unstable();
                out.dedup();
                out
            })
            .collect();
        // Tarjan's strongly connected components, with an explicit stack: the
        // nesting depth is whatever the file says.
        const UNSEEN: usize = usize::MAX;
        let mut order = vec![UNSEEN; count];
        let mut low = vec![0usize; count];
        let mut on_stack = vec![false; count];
        let mut stack: Vec<usize> = Vec::new();
        let mut next = 0usize;
        let mut cyclic = HashSet::new();
        for root in 0..count {
            if order[root] != UNSEEN {
                continue;
            }
            let mut work: Vec<(usize, usize)> = vec![(root, 0)];
            while let Some(top) = work.len().checked_sub(1) {
                let (node, edge) = work[top];
                if edge == 0 && order[node] == UNSEEN {
                    order[node] = next;
                    low[node] = next;
                    next += 1;
                    stack.push(node);
                    on_stack[node] = true;
                }
                if let Some(&target) = edges[node].get(edge) {
                    work[top].1 += 1;
                    if order[target] == UNSEEN {
                        work.push((target, 0));
                    } else if on_stack[target] {
                        low[node] = low[node].min(order[target]);
                    }
                    continue;
                }
                work.pop();
                if let Some(&(parent, _)) = work.last() {
                    low[parent] = low[parent].min(low[node]);
                }
                if low[node] == order[node] {
                    let mut members = Vec::new();
                    while let Some(member) = stack.pop() {
                        on_stack[member] = false;
                        members.push(member);
                        if member == node {
                            break;
                        }
                    }
                    if members.len() > 1 || edges[node].contains(&node) {
                        cyclic.extend(members);
                    }
                }
            }
        }
        cyclic
    }
}

/// Rebuild `drawing` as a document the AC1015 writer encodes.
pub fn to_writer_document(drawing: &Drawing) -> (WriterDocument, ConversionReport) {
    let source = drawing.header.codepage;
    let codepage = match source {
        22 | 38 => 38,
        known if dwg_codepage_encoding(Some(known)).is_some() => known,
        _ if drawing.stats.guessed_shift_jis > 0 => 38,
        _ => 30,
    };
    let mut converter = Converter {
        drawing,
        codepage,
        report: ConversionReport {
            source_version: drawing.version.clone(),
            source_codepage: source,
            codepage,
            records: drawing
                .stats
                .records
                .iter()
                .map(|(kind, count)| (kind.to_string(), *count))
                .collect(),
            ..Default::default()
        },
        layer_names: Vec::new(),
        linetype_names: Vec::new(),
        style_names: Vec::new(),
        block_names: Vec::new(),
        array_budget: MAX_ARRAY_COPIES,
    };
    for (reason, count) in &drawing.stats.problems {
        *converter.report.skipped.entry(reason.clone()).or_default() += count;
    }
    converter.report.partial = drawing.stats.partial.clone();
    if drawing.stats.extra_section_bytes > 0 {
        converter
            .report
            .skipped
            .insert("section of relocated entities (not read)".to_string(), 1);
    }
    converter.changed(
        "strings read as Shift_JIS without a code page",
        drawing.stats.guessed_shift_jis,
    );

    let metadata = converter.metadata();
    let linetypes = converter.linetypes();
    let layers = converter.layers();
    let text_styles = converter.styles();
    converter.block_names();
    let mut cyclic: Vec<usize> = converter.cyclic_blocks().into_iter().collect();
    cyclic.sort_unstable();
    for index in cyclic {
        if converter.block_names[index].take().is_some() {
            converter.skip("block that contains itself");
        }
    }

    let mut blocks = Vec::new();
    for (index, block) in drawing.blocks.iter().enumerate() {
        let Some(name) = converter.block_names[index].clone() else {
            continue;
        };
        let mut entities = Vec::new();
        for entity in &block.entities {
            converter.entity(&mut entities, entity);
        }
        blocks.push(BlockDef {
            name,
            base_point: if finite3(block.base_point) {
                block.base_point
            } else {
                (0., 0., 0.)
            },
            description: String::new(),
            entities,
        });
    }
    let (mut modelspace, mut paperspace) = (Vec::new(), Vec::new());
    for entity in &drawing.entities {
        let target = if entity.common.paper_space {
            &mut paperspace
        } else {
            &mut modelspace
        };
        converter.entity(target, entity);
    }
    let document = WriterDocument {
        version: DwgVersion::R2000,
        modelspace,
        blocks,
        layers,
        linetypes,
        text_styles,
        metadata,
        paperspace,
        ..Default::default()
    };
    (document, converter.report)
}

/// Read an `AC1009` drawing and encode it as AC1015.
pub fn convert_to_r2000(data: &[u8]) -> Result<(Vec<u8>, ConversionReport)> {
    let drawing = super::read_drawing(data)?;
    let (document, report) = to_writer_document(&drawing);
    let bytes = write_document(&document, &WriterConfig::default()).map_err(|error| {
        DwgError::new(
            ErrorKind::Format,
            format!("AC1009 drawing could not be rebuilt as AC1015: {error}"),
        )
    })?;
    Ok((bytes, report))
}

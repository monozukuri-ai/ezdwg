//! The drawing as the pre-R13 file stores it.

use std::collections::BTreeMap;

/// Header values the conversion uses.
#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    /// `$DWGCODEPAGE` index; 0 when the file does not state one.
    pub codepage: u16,
    pub insertion_base: (f64, f64, f64),
    pub ext_min: (f64, f64, f64),
    pub ext_max: (f64, f64, f64),
    pub ltscale: f64,
    pub lunits: u16,
    pub luprec: u16,
    pub aunits: u16,
    pub auprec: u16,
    pub tilemode: u16,
}

impl Default for Header {
    fn default() -> Self {
        Self {
            codepage: 0,
            insertion_base: (0., 0., 0.),
            ext_min: (0., 0., 0.),
            ext_max: (0., 0., 0.),
            ltscale: 1.,
            lunits: 2,
            luprec: 4,
            aunits: 0,
            auprec: 0,
            tilemode: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub name: String,
    /// Bit 0 = frozen, bit 2 = locked.
    pub flags: u8,
    /// Negative when the layer is off.
    pub color: i16,
    pub linetype: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Linetype {
    pub name: String,
    pub flags: u8,
    pub description: String,
    pub dashes: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    pub name: String,
    /// Bit 0 = shape file entry, bit 2 = vertical.
    pub flags: u8,
    pub height: f64,
    pub width: f64,
    pub oblique: f64,
    pub generation: u8,
    pub last_height: f64,
    pub font: String,
    pub bigfont: String,
}

/// A block definition: its table record joined with its entities.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// Table name. Anonymous blocks only store their prefix (`*D`, `*X`, `*U`)
    /// here; `entity_name` has the full name.
    pub name: String,
    /// Bit 0 = anonymous, bit 1 = has attribute definitions, bit 2 = external reference.
    pub flags: u8,
    /// Name stored with the BLOCK entity (anonymous blocks).
    pub entity_name: Option<String>,
    pub base_point: (f64, f64, f64),
    pub entities: Vec<Entity>,
    /// False when the table record points at nothing readable.
    pub defined: bool,
}

/// Properties every entity record starts with.
#[derive(Debug, Clone, PartialEq)]
pub struct Common {
    pub layer: u16,
    /// `None` = BYLAYER, 0 = BYBLOCK.
    pub color: Option<u8>,
    /// `None` = BYLAYER, 32766 = BYBLOCK, otherwise a linetype table index.
    pub linetype: Option<u16>,
    pub elevation: f64,
    pub thickness: f64,
    pub handle: Option<u64>,
    pub paper_space: bool,
    pub extrusion: Option<(f64, f64, f64)>,
}

impl Default for Common {
    fn default() -> Self {
        Self {
            layer: 0,
            color: None,
            linetype: None,
            elevation: 0.,
            thickness: 0.,
            handle: None,
            paper_space: false,
            extrusion: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextData {
    pub insert: (f64, f64),
    pub height: f64,
    pub text: String,
    pub rotation: f64,
    pub width_factor: Option<f64>,
    pub oblique: f64,
    pub style: Option<u8>,
    pub generation: u8,
    pub halign: u8,
    pub valign: u8,
    pub alignment: Option<(f64, f64)>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AttributeData {
    pub text: TextData,
    pub tag: String,
    pub prompt: String,
    /// Bit 0 = invisible, 1 = constant, 2 = verify, 3 = preset.
    pub flags: u8,
    pub field_length: u8,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Vertex {
    /// `None` for a polyface face record, which stores indices only.
    pub position: Option<(f64, f64)>,
    pub elevation: f64,
    pub start_width: Option<f64>,
    pub end_width: Option<f64>,
    pub bulge: f64,
    pub flags: u8,
    /// Polyface vertex indices (1-based; negative = invisible edge; 0 = unused).
    pub face: [i16; 4],
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DimensionData {
    pub block: u16,
    pub point10: (f64, f64, f64),
    pub text_midpoint: (f64, f64),
    pub point12: Option<(f64, f64)>,
    /// DXF group 70: the type in bits 0-2, 32 = unique block, 64 = X ordinate,
    /// 128 = user-positioned text.
    pub flags: u8,
    pub text: String,
    pub point13: (f64, f64, f64),
    pub point14: (f64, f64, f64),
    pub point15: (f64, f64, f64),
    pub point16: (f64, f64),
    pub leader_length: f64,
    pub rotation: f64,
    pub oblique: f64,
    pub text_rotation: f64,
    pub horizontal_direction: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Line {
        start: (f64, f64, f64),
        end: (f64, f64, f64),
    },
    Point {
        location: (f64, f64, f64),
        x_axis_angle: f64,
    },
    Circle {
        center: (f64, f64),
        radius: f64,
    },
    Arc {
        center: (f64, f64),
        radius: f64,
        start_angle: f64,
        end_angle: f64,
    },
    Text(TextData),
    Solid {
        points: [(f64, f64); 4],
    },
    Trace {
        points: [(f64, f64); 4],
    },
    Face3d {
        points: [(f64, f64, f64); 4],
        invisible_edges: u16,
    },
    Insert {
        block: u16,
        insert: (f64, f64),
        scale: (f64, f64, f64),
        rotation: f64,
        columns: u16,
        rows: u16,
        column_spacing: f64,
        row_spacing: f64,
        attributes: Vec<(Common, AttributeData)>,
    },
    Attdef(AttributeData),
    /// An ATTRIB record on its own; the reader folds it into its INSERT.
    Attrib(AttributeData),
    Polyline {
        /// DXF group 70: 1 = closed, 2 = curve fit, 4 = spline fit, 8 = 3D,
        /// 16 = mesh, 32 = mesh closed in N, 64 = polyface, 128 = linetype generation.
        flags: u8,
        start_width: f64,
        end_width: f64,
        m: u16,
        n: u16,
        m_density: u16,
        n_density: u16,
        vertices: Vec<Vertex>,
    },
    Dimension(DimensionData),
    /// Paper-space viewport; its contents are not read.
    Viewport,
    /// A record kind whose layout is not read (the kind code).
    Unsupported(u8),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub common: Common,
    pub shape: Shape,
}

/// What the reader met, for diagnostics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReadStats {
    /// Records per kind name, in the entity and block sections.
    pub records: BTreeMap<&'static str, usize>,
    pub deleted: usize,
    /// Records that were left out, by reason.
    pub problems: BTreeMap<String, usize>,
    /// Records that were kept although part of them was not read, by reason.
    pub partial: BTreeMap<String, usize>,
    /// Bytes of the section that holds relocated entities; it is not read.
    pub extra_section_bytes: usize,
    /// Strings decoded as Shift_JIS although the file states no usable code page.
    pub guessed_shift_jis: usize,
    /// Strings that hold bytes above 0x7F.
    pub non_ascii_strings: usize,
}

/// A parsed drawing.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    pub version: String,
    pub header: Header,
    pub layers: Vec<Layer>,
    pub linetypes: Vec<Linetype>,
    pub styles: Vec<TextStyle>,
    pub blocks: Vec<Block>,
    /// Model-space and paper-space entities (`Common::paper_space`).
    pub entities: Vec<Entity>,
    pub stats: ReadStats,
}

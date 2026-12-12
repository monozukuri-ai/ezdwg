use pyo3::exceptions::{PyIOError, PyNotImplementedError, PyValueError};
use pyo3::prelude::*;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::bit::{BitReader, Endian, HandleRef};
use crate::core::error::{DwgError, ErrorKind};
use crate::dwg::decoder;
use crate::dwg::file_open;
use crate::dwg::version;
use crate::dwg::version::DwgVersion;
use crate::embedded_text;
use crate::entities;
use crate::objects;
use crate::writer;

type Point2 = (f64, f64);
type Point3 = (f64, f64, f64);

type SectionLocatorRow = (String, u32, u32);
type ObjectMapEntryRow = (u64, u32);
type ObjectHeaderRow = (u64, u32, u32, u16);
type ObjectHeaderWithTypeRow = (u64, u32, u32, u16, String, String);
type ObjectRecordBytesRow = (u64, u32, u32, u16, Vec<u8>);
type HandleStreamRefsRow = (u64, Vec<u64>);
type AcisCandidateInfoRow = (u64, u16, u32, String, Vec<u64>, u8);
type ProxyGraphicTextRow = (u64, u16, u32, String, Point3, Point3, f64, f64, f64);
type ProxyGraphicChunkInfoRow = (u64, u16, u32, u32, u32);
type EntityProxyGraphicRow = (u64, Option<Py<pyo3::types::PyBytes>>);
type EntityStyleRow = (u64, Option<u16>, Option<u32>, u64);
type EntityPlacementRow = (u64, u8, u64);
type ObjectLayerHandleRow = (u64, u64);
type LayerColorRow = (u64, u16, Option<u32>);
// TODO(task-2): fold LayerColorRow + LayerFlagsRow into one row/struct once
// Document.layers() (task list Task 6) lands, instead of two raw functions
// that each re-parse the file. Kept separate for now so this change doesn't
// alter decode_layer_colors()'s existing return shape.
// Tuple: (handle, frozen, off, frozen_in_new, locked, plotflag, lineweight_idx)
type LayerFlagsRow = (u64, bool, bool, bool, bool, bool, u8);
// FEATURE: color_index/true_color plus color_name/book_name (the
// color-book reference itself, e.g. "DIC COLOR GUIDE(R)"/"DIC 7"), kept as
// its own row type/function rather than changing LayerColorRow's existing
// shape -- same pattern as LayerFlagsRow being separate from
// LayerColorRow. See decode_layer_color_details' doc comment for the
// best-effort caveat on the two string fields.
type LayerColorDetailRow = (u64, u16, Option<u32>, Option<String>, Option<String>);
type LayerNameRow = (u64, String);
type HeaderVariablesRow = (
    Option<u16>,    // insunits
    Option<u16>,    // lunits
    Option<u16>,    // luprec
    Option<u16>,    // aunits
    Option<u16>,    // auprec
    Option<f64>,    // ltscale
    Option<f64>,    // textsize
    Option<Point3>, // extmin
    Option<Point3>, // extmax
    Option<Point2>, // limmin
    Option<Point2>, // limmax
);
type GraphEntityCommonRow = (
    u64,
    String,
    Option<u64>,
    Option<u16>,
    Option<u32>,
    u64,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Vec<u64>,
);
type GraphEdgeRow = (u64, String, u64);
type GraphLayerRow = (u64, Option<String>, Option<u16>, Option<u32>);
type GraphHeaderHandleRow = (String, Option<u64>);
type DocumentGraphRows = (
    String,
    Vec<ObjectHeaderWithTypeRow>,
    Vec<GraphEntityCommonRow>,
    Vec<GraphEdgeRow>,
    Vec<GraphLayerRow>,
    Vec<BlockHeaderNameRow>,
    Vec<GraphHeaderHandleRow>,
);

type LineEntityRow = (u64, f64, f64, f64, f64, f64, f64);
type PointEntityRow = (u64, f64, f64, f64, f64);
type ArcEntityRow = (u64, f64, f64, f64, f64, f64, f64);
type CircleEntityRow = (u64, f64, f64, f64, f64);
type LineArcCircleRows = (Vec<LineEntityRow>, Vec<ArcEntityRow>, Vec<CircleEntityRow>);
type EllipseEntityRow = (u64, Point3, Point3, Point3, f64, f64, f64);
type SplineFlagsRow = (u32, u32, bool, bool, bool);
type SplineToleranceRow = (Option<f64>, Option<f64>, Option<f64>);
type SplineEntityRow = (
    u64,
    SplineFlagsRow,
    SplineToleranceRow,
    Vec<f64>,
    Vec<Point3>,
    Vec<f64>,
    Vec<Point3>,
);
type TextMetricsRow = (f64, f64, f64, f64, f64);
type TextAlignmentRow = (u16, u16, u16);
type TextEntityRow = (
    u64,
    String,
    Point3,
    Option<Point3>,
    Point3,
    TextMetricsRow,
    TextAlignmentRow,
    Option<u64>,
    Option<u64>,
);
type AttribEntityRow = (
    u64,
    String,
    Option<String>,
    Option<String>,
    Point3,
    Option<Point3>,
    Point3,
    TextMetricsRow,
    TextAlignmentRow,
    u8,
    bool,
    (Option<u64>, Option<u64>),
);
type MTextBackgroundRow = (u32, Option<f64>, Option<u16>, Option<u32>, Option<u32>);
type MTextEntityRow = (
    u64,
    String,
    Point3,
    Point3,
    Point3,
    f64,
    f64,
    u16,
    u16,
    MTextBackgroundRow,
    Option<u64>,
);
type LeaderEntityRow = (u64, u16, u16, Vec<Point3>);
type HatchPathRow = (bool, Vec<Point2>);
type HatchEntityRow = (u64, String, bool, bool, f64, Point3, Vec<HatchPathRow>);
type HatchPatternLineRow = (f64, Point2, Point2, Vec<f64>);
type HatchPatternRow = (u64, f64, f64, bool, Vec<HatchPatternLineRow>);
type ToleranceEntityRow = (u64, String, Point3, Point3, Point3, f64, f64, Option<u64>);
type MLineVertexRow = (Point3, Point3, Point3);
type MLineEntityRow = (
    u64,
    f64,
    u8,
    Point3,
    Point3,
    u16,
    u8,
    Vec<MLineVertexRow>,
    Option<u64>,
);
type MInsertArrayRow = (u16, u16, f64, f64, Option<String>);
type DimExtrusionScaleRow = (Point3, Point3);
type DimAnglesRow = (f64, f64, f64, f64);
type DimStyleRow = (u8, Option<f64>, Option<u16>, Option<u16>, Option<f64>, f64);
type DimHandlesRow = (Option<u64>, Option<u64>);
/// Type-specific extra definition points: DXF code 15 (angular vertex /
/// second-line start) and DXF code 16 (2-line angular arc point). `None` for
/// dimension types that do not carry them.
type DimExtraPointsRow = (Option<Point3>, Option<(f64, f64)>);
type DimEntityRow = (
    u64,
    String,
    Point3,
    Point3,
    Point3,
    Point3,
    Option<Point3>,
    DimExtrusionScaleRow,
    DimAnglesRow,
    DimStyleRow,
    DimHandlesRow,
    DimExtraPointsRow,
);
type DimTypedEntityRow = (String, DimEntityRow);
type DimLinearDecodeFn = for<'a> fn(
    &mut BitReader<'a>,
    &version::DwgVersion,
    &ApiObjectHeader,
    u64,
) -> crate::core::result::Result<entities::DimLinearEntity>;
type InsertEntityRow = (u64, f64, f64, f64, f64, f64, f64, f64, Option<String>);
type InsertOwnerRow = (u64, Option<u64>);
type MInsertEntityRow = (u64, f64, f64, f64, f64, f64, f64, f64, MInsertArrayRow);
type InsertMInsertRows = (Vec<InsertEntityRow>, Vec<MInsertEntityRow>);
type InsertMInsertDimensionRows = (
    Vec<InsertEntityRow>,
    Vec<MInsertEntityRow>,
    Vec<DimTypedEntityRow>,
);
type BlockHeaderNameRow = (u64, String);
type BlockEntityNameRow = (u64, String, String);
type BlockEntityNameMapsRows = (Vec<BlockHeaderNameRow>, Vec<BlockHeaderNameRow>);
type Polyline2dEntityRow = (u64, u16, u16, f64, f64, f64, f64);
type Polyline2dInterpretedRow = (
    u64,
    u16,
    u16,
    String,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
);
type LwPolylineEntityRow = (u64, u16, Vec<Point2>, Vec<f64>, Vec<Point2>, Option<f64>);
type Polyline3dEntityRow = (u64, u8, u8);
type Vertex3dEntityRow = (u64, u8, f64, f64, f64);
type Polyline3dVerticesRow = (u64, u8, bool, Vec<Point3>);
type PolylineMeshEntityRow = (u64, u16, u16, u16, u16, u16, u16);
type VertexMeshEntityRow = (u64, u8, f64, f64, f64);
type PolylineMeshVerticesRow = (u64, u16, u16, u16, bool, Vec<Point3>);
type PolylinePFaceEntityRow = (u64, u16, u16);
type VertexPFaceEntityRow = (u64, u8, f64, f64, f64);
type VertexPFaceFaceEntityRow = (u64, u16, u16, u16, u16);
type PFaceFaceRow = (u16, u16, u16, u16);
type PolylinePFaceFacesRow = (u64, u16, u16, Vec<Point3>, Vec<PFaceFaceRow>);
type Face3dEntityRow = (u64, Point3, Point3, Point3, Point3, u16);
type SolidEntityRow = (u64, Point3, Point3, Point3, Point3, f64, Point3);
type TraceEntityRow = (u64, Point3, Point3, Point3, Point3, f64, Point3);
type ShapeEntityRow = (
    u64,
    Point3,
    f64,
    f64,
    f64,
    f64,
    f64,
    u16,
    Point3,
    Option<u64>,
);
type ViewportEntityRow = (u64,);
type ViewportViewRow = (Point3, Point3, f64, f64, f64, f64, f64, Point2, u32, u8);
type ViewportDetailRow = (
    u64,
    Option<Point3>,
    f64,
    f64,
    Option<ViewportViewRow>,
    Vec<u64>,
    Option<u64>,
    u64,
);
type OleFrameEntityRow = (u64,);
type LongTransactionEntityRow = (
    u64,
    Option<u64>,
    Vec<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Vec<u64>,
);
type RegionEntityRow = (u64, Vec<u64>);
type Solid3dEntityRow = (u64, Vec<u64>);
type BodyEntityRow = (u64, Vec<u64>);
type AcisDataRow = (u64, String, String, Py<pyo3::types::PyBytes>);
type RayEntityRow = (u64, Point3, Point3);
type ImageEntityRow = (
    u64,
    Point3,
    Point3,
    Point3,
    (f64, f64),
    u16,
    bool,
    (u8, u8, u8),
    u16,
    Vec<(f64, f64)>,
    u64,
    u64,
);
/// The fields of `ImageEntityRow` up to the clip vertices, then the clip
/// mode (R2010+).
type WipeoutEntityRow = (
    u64,
    Point3,
    Point3,
    Point3,
    (f64, f64),
    u16,
    bool,
    (u8, u8, u8),
    u16,
    Vec<(f64, f64)>,
    Option<u8>,
);
/// A MULTILEADER color: the color index and the 32-bit value (0 in R2000).
type MLeaderColorRow = (u16, u32);
/// Line index, points.
type MLeaderLineRow = (u32, Vec<Point3>);
/// Last point set, dogleg set, last point, dogleg vector, leader index,
/// dogleg length, lines, attachment direction (R2010+).
type MLeaderRootRow = (
    bool,
    bool,
    Point3,
    Point3,
    u32,
    f64,
    Vec<MLeaderLineRow>,
    Option<u16>,
);
/// Text, normal, text style handle, location, direction, rotation, width,
/// color, attachment, drawing direction, (background color, background scale,
/// background on).
type MLeaderTextRow = (
    String,
    Point3,
    u64,
    Point3,
    Point3,
    f64,
    f64,
    MLeaderColorRow,
    u16,
    u16,
    (MLeaderColorRow, f64, bool),
);
/// Block handle, normal, location, scale, rotation, color, the 16 matrix
/// values.
type MLeaderBlockRow = (u64, Point3, Point3, Point3, f64, MLeaderColorRow, Vec<f64>);
/// Leaders; (scale, content base, text height, arrow size, landing gap);
/// (left attachment, right attachment, text alignment, attachment type);
/// text; block; (plane origin, x axis, y axis, normal reversed).
type MLeaderContextRow = (
    Vec<MLeaderRootRow>,
    (f64, Point3, f64, f64, f64),
    (u16, u16, u16, u16),
    Option<MLeaderTextRow>,
    Option<MLeaderBlockRow>,
    (Point3, Point3, Point3, bool),
);
/// Handle; class version (R2010+); context; (style handle, override flags,
/// content type); (leader line type, color, linetype handle, lineweight,
/// landing enabled, dogleg enabled, dogleg length, arrowhead handle, arrow
/// size); (text style handle, left attachment, right attachment, text
/// frame); (block handle, block connection); block attributes (attribute
/// definition handle, index, width, text).
type MLeaderEntityRow = (
    u64,
    Option<u16>,
    MLeaderContextRow,
    (u64, u32, u16),
    (u16, MLeaderColorRow, u64, i32, bool, bool, f64, u64, f64),
    (u64, u16, u16, bool),
    (u64, u16),
    Vec<(u64, u16, f64, String)>,
);
type XLineEntityRow = (u64, Point3, Point3);
type PolylineVerticesRow = (u64, u16, Vec<Point3>);
type PolylineInterpolatedRow = (u64, u16, bool, Vec<Point3>);
type Vertex2dEntityRow = (u64, u16, f64, f64, f64, f64, f64, f64, f64);
type VertexDataRow = (f64, f64, f64, f64, f64, f64, f64, u16);
type PolylineVertexDataRow = (u64, u16, Vec<VertexDataRow>);
type PolylineSequenceMembersRow = (u64, String, Vec<u64>, Vec<u64>, Option<u64>);
type TextWriteRow = (u64, String, Point3, f64, f64);
type MTextWriteRow = (u64, String, Point3, Point3, f64, f64, u16, u16);
type PointWriteRow = (u64, f64, f64, f64, f64);

struct DimDecodeSpec {
    type_code: u16,
    type_name: &'static str,
    dimtype: &'static str,
    decode_entity: DimLinearDecodeFn,
}

const DIM_DECODE_SPECS: [DimDecodeSpec; 7] = [
    DimDecodeSpec {
        type_code: 0x15,
        type_name: "DIM_LINEAR",
        dimtype: "LINEAR",
        decode_entity: decode_dim_linear_for_version,
    },
    DimDecodeSpec {
        type_code: 0x14,
        type_name: "DIM_ORDINATE",
        dimtype: "ORDINATE",
        decode_entity: decode_dim_ordinate_for_version,
    },
    DimDecodeSpec {
        type_code: 0x16,
        type_name: "DIM_ALIGNED",
        dimtype: "ALIGNED",
        decode_entity: decode_dim_aligned_for_version,
    },
    DimDecodeSpec {
        type_code: 0x17,
        type_name: "DIM_ANG3PT",
        dimtype: "ANG3PT",
        decode_entity: decode_dim_ang3pt_for_version,
    },
    DimDecodeSpec {
        type_code: 0x18,
        type_name: "DIM_ANG2LN",
        dimtype: "ANG2LN",
        decode_entity: decode_dim_ang2ln_for_version,
    },
    DimDecodeSpec {
        type_code: 0x1A,
        type_name: "DIM_DIAMETER",
        dimtype: "DIAMETER",
        decode_entity: decode_dim_diameter_for_version,
    },
    DimDecodeSpec {
        type_code: 0x19,
        type_name: "DIM_RADIUS",
        dimtype: "RADIUS",
        decode_entity: decode_dim_radius_for_version,
    },
];

#[derive(Clone)]
struct InsertNameResolutionState {
    known_block_handles: HashSet<u64>,
    block_header_names: HashMap<u64, String>,
    named_block_handles: HashSet<u64>,
    insert_block_names: HashMap<u64, String>,
}

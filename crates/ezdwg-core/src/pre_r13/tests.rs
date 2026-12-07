use std::collections::BTreeMap;
use std::path::PathBuf;

use super::model::*;
use super::{convert_to_r2000, read_drawing, to_writer_document};
use crate::core::config::ParseConfig;
use crate::core::error::ErrorKind;
use crate::dwg::decoder::Decoder;
use crate::writer::ir::WriterEntity;

fn sample(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../test_dwg/r12")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

fn read(name: &str) -> Drawing {
    let drawing = read_drawing(&sample(name)).expect("sample reads");
    assert_eq!(drawing.stats.problems, BTreeMap::new(), "{name}");
    assert_eq!(drawing.stats.partial, BTreeMap::new(), "{name}");
    drawing
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

fn kinds(entities: &[WriterEntity]) -> Vec<&'static str> {
    entities
        .iter()
        .map(|entity| match entity {
            WriterEntity::Line(_) => "LINE",
            WriterEntity::Point(_) => "POINT",
            WriterEntity::Arc(_) => "ARC",
            WriterEntity::Circle(_) => "CIRCLE",
            WriterEntity::Solid(_) => "SOLID",
            WriterEntity::Trace(_) => "TRACE",
            WriterEntity::Face3d(_) => "3DFACE",
            WriterEntity::Polyline2d(_) => "POLYLINE_2D",
            WriterEntity::Polyline3d(_) => "POLYLINE_3D",
            WriterEntity::Text(_) => "TEXT",
            WriterEntity::Insert(_) => "INSERT",
            WriterEntity::Attdef(_) => "ATTDEF",
            WriterEntity::Attrib(_) => "ATTRIB",
            WriterEntity::Dimension(_) => "DIMENSION",
            _ => "OTHER",
        })
        .collect()
}

#[test]
fn reads_basic_entities() {
    let drawing = read("basic_r12.dwg");
    assert_eq!(drawing.version, "AC1009");
    assert_eq!(drawing.entities.len(), 4);
    match &drawing.entities[0].shape {
        Shape::Point { location, .. } => assert_eq!(*location, (11.0, 12.0, 0.0)),
        other => panic!("{other:?}"),
    }
    match &drawing.entities[1].shape {
        Shape::Circle { center, radius } => {
            assert_eq!(*center, (21.0, 22.0));
            assert_eq!(*radius, 23.5);
        }
        other => panic!("{other:?}"),
    }
    match &drawing.entities[2].shape {
        Shape::Arc {
            center,
            radius,
            start_angle,
            end_angle,
        } => {
            assert_eq!(*center, (31.0, 32.0));
            assert_eq!(*radius, 33.5);
            assert!(close(*start_angle, 30f64.to_radians()));
            assert!(close(*end_angle, 135f64.to_radians()));
        }
        other => panic!("{other:?}"),
    }
    match &drawing.entities[3].shape {
        Shape::Text(text) => {
            assert_eq!(text.text, "HELLO R12");
            assert_eq!(text.insert, (41.0, 42.0));
            assert_eq!(text.height, 2.5);
        }
        other => panic!("{other:?}"),
    }
    // Entities without stored properties are on layer 0, BYLAYER.
    let common = &drawing.entities[0].common;
    assert_eq!(
        (common.layer, common.color, common.linetype),
        (0, None, None)
    );
}

#[test]
fn reads_elevation_extrusion_and_point_angle() {
    let drawing = read("planar_r12.dwg");
    let entities = &drawing.entities;
    assert_eq!(entities.len(), 7);
    assert!(matches!(entities[0].shape, Shape::Circle { .. }));
    assert_eq!(entities[0].common.elevation, 5.0);
    assert_eq!(entities[2].common.extrusion, Some((0.0, 0.0, -1.0)));
    assert!(matches!(entities[3].shape, Shape::Arc { .. }));
    assert_eq!(entities[3].common.elevation, 6.0);
    match &entities[4].shape {
        Shape::Point { location, .. } => assert_eq!(*location, (11.0, 12.0, 4.0)),
        other => panic!("{other:?}"),
    }
    match &entities[5].shape {
        Shape::Point { x_axis_angle, .. } => assert!(close(*x_axis_angle, 30f64.to_radians())),
        other => panic!("{other:?}"),
    }
    match &entities[6].shape {
        Shape::Line { start, end } => {
            assert_eq!(*start, (1.0, 2.0, 0.0));
            assert_eq!(*end, (3.0, 4.0, 0.0));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(entities[6].common.extrusion, Some((0.0, 1.0, 0.0)));

    // The elevation of a planar entity becomes the Z of its points.
    let (document, report) = to_writer_document(&drawing);
    assert_eq!(report.skipped, BTreeMap::new());
    match &document.modelspace[0] {
        WriterEntity::Circle(circle) => assert_eq!(circle.center, (21.0, 22.0, 5.0)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn reads_text_options_and_styles() {
    let drawing = read("text_r12.dwg");
    let texts: Vec<(&Common, &TextData)> = drawing
        .entities
        .iter()
        .map(|entity| match &entity.shape {
            Shape::Text(text) => (&entity.common, text),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(texts.len(), 12);
    assert!(close(texts[0].1.rotation, 30f64.to_radians()));
    assert_eq!(texts[1].1.width_factor, Some(0.8));
    assert!(close(texts[2].1.oblique, 15f64.to_radians()));
    let style = texts[3].1.style.expect("style index") as usize;
    assert_eq!(drawing.styles[style].name, "S2");
    assert_eq!(texts[4].1.generation, 2);
    assert_eq!(
        (texts[5].1.halign, texts[5].1.alignment),
        (1, Some((51.0, 52.0)))
    );
    assert_eq!(texts[6].1.halign, 4);
    assert_eq!((texts[7].1.halign, texts[7].1.valign), (1, 2));
    assert_eq!(texts[9].0.extrusion, Some((0.0, 0.0, -1.0)));
    assert_eq!(texts[10].0.elevation, 3.0);
    let all = texts[11].1;
    assert_eq!(all.text, "TC");
    assert!(close(all.rotation, 30f64.to_radians()));
    assert_eq!(all.width_factor, Some(0.8));
    assert_eq!((all.generation, all.halign, all.valign), (4, 2, 3));

    let style = &drawing.styles[style];
    assert_eq!(
        (style.font.as_str(), style.bigfont.as_str()),
        ("romans", "bigfont")
    );
    assert_eq!(
        (style.height, style.width, style.generation),
        (1.25, 0.75, 2)
    );
    assert!(close(style.oblique, 10f64.to_radians()));

    let (document, report) = to_writer_document(&drawing);
    assert_eq!(report.written.get("TEXT"), Some(&12));
    match &document.modelspace[3] {
        WriterEntity::Text(text) => assert_eq!(text.common.style_name, "S2"),
        other => panic!("{other:?}"),
    }
    match &document.modelspace[10] {
        WriterEntity::Text(text) => assert_eq!(text.insert, (41.0, 42.0, 3.0)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn reads_layers_linetypes_and_entity_properties() {
    let drawing = read("tables_r12.dwg");
    let names: Vec<&str> = drawing
        .layers
        .iter()
        .map(|layer| layer.name.as_str())
        .collect();
    assert_eq!(names, ["0", "OFFL", "FROZ", "LOCK", "FL"]);
    let colors: Vec<i16> = drawing.layers.iter().map(|layer| layer.color).collect();
    assert_eq!(colors, [7, -3, 2, 4, 6]);
    let flags: Vec<u8> = drawing
        .layers
        .iter()
        .map(|layer| layer.flags & 0x05)
        .collect();
    assert_eq!(flags, [0, 0, 1, 4, 5]);
    let linetype = |layer: &Layer| drawing.linetypes[layer.linetype as usize].name.clone();
    assert_eq!(linetype(&drawing.layers[2]), "DASHED");
    assert_eq!(linetype(&drawing.layers[3]), "DOT3");
    let dashed = drawing
        .linetypes
        .iter()
        .find(|linetype| linetype.name == "DASHED")
        .expect("DASHED");
    assert_eq!(dashed.description, "Dashed __ __");
    assert_eq!(dashed.dashes, [0.5, -0.25]);

    let common: Vec<&Common> = drawing
        .entities
        .iter()
        .map(|entity| &entity.common)
        .collect();
    assert_eq!(common.len(), 5);
    assert_eq!(common[0].color, Some(0)); // BYBLOCK
    assert_eq!(common[1].color, None); // BYLAYER
    assert_eq!(common[2].linetype, Some(32766)); // BYBLOCK
    assert!(matches!(common[3].linetype, None | Some(32767)));
    assert_eq!(common[4].color, Some(255));
    assert_eq!(drawing.layers[common[4].layer as usize].name, "LOCK");

    let (document, report) = to_writer_document(&drawing);
    assert_eq!(report.skipped, BTreeMap::new());
    let layer = |name: &str| {
        document
            .layers
            .iter()
            .find(|layer| layer.name == name)
            .unwrap_or_else(|| panic!("layer {name}"))
    };
    assert!(layer("OFFL").off && layer("OFFL").color_index == 3);
    assert!(layer("FROZ").frozen && !layer("FROZ").locked);
    assert!(layer("LOCK").locked && !layer("LOCK").frozen);
    assert!(layer("FL").frozen && layer("FL").locked);
    assert_eq!(layer("FROZ").linetype, "DASHED");
    let names: Vec<&str> = document
        .linetypes
        .iter()
        .map(|linetype| linetype.name.as_str())
        .collect();
    assert_eq!(names, ["DASHED", "DOT3"]);
    match &document.modelspace[..] {
        [WriterEntity::Line(by_block), _, WriterEntity::Line(linetype_by_block), _, WriterEntity::Line(own)] =>
        {
            assert_eq!(by_block.common.color_index, Some(0));
            assert_eq!(linetype_by_block.common.linetype, "BYBLOCK");
            assert_eq!(own.common.color_index, Some(255));
            assert_eq!(own.common.linetype, "DOT3");
            assert_eq!(own.common.layer_name, "LOCK");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn decodes_text_in_the_code_page_of_the_drawing() {
    let japanese = read("text_cp932_r12.dwg");
    assert_eq!(japanese.header.codepage, 38);
    match &japanese.entities[0].shape {
        Shape::Text(text) => assert_eq!(text.text, "図面ABCテスト"),
        other => panic!("{other:?}"),
    }
    let (document, report) = to_writer_document(&japanese);
    assert_eq!((report.source_codepage, report.codepage), (38, 38));
    assert_eq!(document.metadata.codepage, 38);
    assert_eq!(report.changes, BTreeMap::new());

    let western = read("text_cp1252_r12.dwg");
    assert_eq!(western.header.codepage, 30);
    match &western.entities[0].shape {
        Shape::Text(text) => assert_eq!(text.text, "Caf\u{e9} \u{d8} 12"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn reads_header_values() {
    let drawing = read("header_r12.dwg");
    let header = &drawing.header;
    assert_eq!(header.ltscale, 3.25);
    assert_eq!((header.lunits, header.luprec), (4, 6));
    assert_eq!((header.aunits, header.auprec), (1, 3));
    assert_eq!(header.insertion_base, (1.5, 2.5, 3.5));
    assert_eq!(header.tilemode, 0);

    let (document, _) = to_writer_document(&drawing);
    let metadata = &document.metadata;
    assert_eq!(metadata.ltscale, 3.25);
    assert_eq!((metadata.lunits, metadata.luprec), (4, 6));
    assert_eq!((metadata.aunits, metadata.auprec), (1, 3));
    assert_eq!(metadata.insertion_base, (1.5, 2.5, 3.5));
    assert_eq!(metadata.ext_min.is_some(), metadata.ext_max.is_some());
}

#[test]
fn folds_vertices_into_polylines() {
    let drawing = read("polylines_r12.dwg");
    let polylines: Vec<(&Common, u8, &Vec<Vertex>)> = drawing
        .entities
        .iter()
        .map(|entity| match &entity.shape {
            Shape::Polyline {
                flags, vertices, ..
            } => (&entity.common, *flags, vertices),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(polylines.len(), 8);
    let counts: Vec<usize> = polylines.iter().map(|polyline| polyline.2.len()).collect();
    assert_eq!(counts, [3, 3, 2, 3, 6, 4, 2, 3]);
    let flags: Vec<u8> = polylines.iter().map(|polyline| polyline.1).collect();
    assert_eq!(flags[..7], [0, 1, 0, 8, 16, 64, 0]);

    let closed = polylines[1].2;
    assert_eq!(closed[0].position, Some((1.0, 2.0)));
    assert_eq!(closed[0].bulge, 0.5);
    assert_eq!(
        (closed[1].start_width, closed[1].end_width),
        (Some(0.25), Some(0.75))
    );
    assert_eq!(closed[2].bulge, -1.0);
    // A 3D polyline keeps the Z of each vertex.
    let heights: Vec<f64> = polylines[3]
        .2
        .iter()
        .map(|vertex| vertex.elevation)
        .collect();
    assert_eq!(heights, [3.0, 6.0, 9.5]);
    // A polyface mesh ends with face records: indices, no position.
    let face = &polylines[5].2[3];
    assert_eq!(face.position, None);
    assert_eq!(face.face, [1, 2, 3, 0]);
    assert_eq!(
        (polylines[6].0.elevation, polylines[6].0.thickness),
        (2.5, 0.5)
    );

    let (document, report) = to_writer_document(&drawing);
    assert_eq!(report.skipped, BTreeMap::new());
    assert_eq!(
        kinds(&document.modelspace),
        [
            "POLYLINE_2D",
            "POLYLINE_2D",
            "POLYLINE_2D",
            "POLYLINE_3D",
            "3DFACE",
            "3DFACE",
            "3DFACE",
            "POLYLINE_2D",
            "POLYLINE_2D"
        ]
    );
    match &document.modelspace[1] {
        WriterEntity::Polyline2d(polyline) => {
            assert_eq!(polyline.flags & 1, 1);
            assert_eq!(polyline.vertices[1].start_width, 0.25);
            assert_eq!(polyline.vertices[2].bulge, -1.0);
        }
        other => panic!("{other:?}"),
    }
    match &document.modelspace[3] {
        WriterEntity::Polyline3d(polyline) => {
            assert_eq!(polyline.vertices[2].position, (7.0, 8.0, 9.5))
        }
        other => panic!("{other:?}"),
    }
    match &document.modelspace[7] {
        WriterEntity::Polyline2d(polyline) => {
            assert_eq!(polyline.common.formatting.elevation, 2.5);
            assert_eq!(polyline.common.formatting.thickness, 0.5);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn reads_faces() {
    let drawing = read("faces_r12.dwg");
    let entities = &drawing.entities;
    assert_eq!(entities.len(), 5);
    match &entities[0].shape {
        Shape::Solid { points } => {
            assert_eq!(*points, [(1.0, 2.0), (3.0, 4.0), (5.0, 6.0), (7.0, 8.0)])
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(entities[1].shape, Shape::Trace { .. }));
    match &entities[2].shape {
        Shape::Face3d {
            points,
            invisible_edges,
        } => {
            assert_eq!(points[0], (1.0, 2.0, 0.5));
            assert_eq!(points[3], (7.0, 8.0, 3.5));
            assert_eq!(*invisible_edges, 0);
        }
        other => panic!("{other:?}"),
    }
    match &entities[3].shape {
        Shape::Face3d {
            invisible_edges, ..
        } => assert_eq!(*invisible_edges, 5),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        (entities[4].common.elevation, entities[4].common.thickness),
        (9.0, 1.25)
    );

    let (document, report) = to_writer_document(&drawing);
    assert_eq!(report.skipped, BTreeMap::new());
    assert_eq!(
        kinds(&document.modelspace),
        ["SOLID", "TRACE", "3DFACE", "3DFACE", "SOLID"]
    );
    match &document.modelspace[4] {
        WriterEntity::Solid(solid) => {
            assert_eq!(solid.points[0], (1.0, 2.0, 9.0));
            assert_eq!(solid.common.formatting.thickness, 1.25);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn folds_attributes_into_inserts_and_writes_arrays_as_inserts() {
    let drawing = read("inserts_r12.dwg");
    let names: Vec<&str> = drawing
        .blocks
        .iter()
        .map(|block| block.name.as_str())
        .collect();
    assert_eq!(names, ["B1", "B2"]);
    let block = &drawing.blocks[0];
    assert_eq!(block.base_point, (1.0, 2.0, 0.0));
    assert_eq!(block.entities.len(), 3);
    match &block.entities[2].shape {
        Shape::Attdef(attribute) => {
            assert_eq!(attribute.tag, "TAG1");
            assert_eq!(attribute.prompt, "PROMPT");
            assert_eq!(attribute.text.text, "DEFVAL");
        }
        other => panic!("{other:?}"),
    }

    assert_eq!(drawing.entities.len(), 6);
    let insert = |index: usize| match &drawing.entities[index].shape {
        Shape::Insert {
            block,
            insert,
            scale,
            rotation,
            columns,
            rows,
            column_spacing,
            row_spacing,
            attributes,
        } => (
            *block,
            *insert,
            *scale,
            *rotation,
            (*columns, *rows, *column_spacing, *row_spacing),
            attributes.len(),
        ),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        insert(0),
        (1, (100.0, 200.0), (1.0, 1.0, 1.0), 0.0, (1, 1, 0.0, 0.0), 0)
    );
    let scaled = insert(1);
    assert_eq!(scaled.2, (2.0, 3.0, 1.0));
    assert!(close(scaled.3, 45f64.to_radians()));
    assert_eq!(insert(2).2, (1.0, 1.0, 4.0));
    assert_eq!(insert(3).4, (3, 2, 11.0, 12.0));
    assert_eq!((insert(4).0, insert(4).5), (0, 1));
    match &drawing.entities[4].shape {
        Shape::Insert { attributes, .. } => {
            let (_, attribute) = &attributes[0];
            assert_eq!(attribute.tag, "TAG1");
            assert_eq!(attribute.text.text, "VALUE1");
            assert_eq!(attribute.text.insert, (301.0, 401.5));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(drawing.entities[5].common.elevation, 7.0);
    assert_eq!(drawing.entities[5].common.extrusion, Some((0.0, 0.0, -1.0)));

    let (document, report) = to_writer_document(&drawing);
    assert_eq!(report.skipped, BTreeMap::new());
    assert_eq!(document.blocks.len(), 2);
    assert_eq!(
        kinds(&document.blocks[0].entities),
        ["LINE", "CIRCLE", "ATTDEF"]
    );
    // The 3 x 2 array is six inserts, 11 apart in X and 12 apart in Y.
    assert_eq!(document.modelspace.len(), 11);
    let positions: Vec<(f64, f64, f64)> = document.modelspace[3..9]
        .iter()
        .map(|entity| match entity {
            WriterEntity::Insert(insert) => insert.insert,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(positions[0], (100.0, 200.0, 0.0));
    assert_eq!(positions[2], (122.0, 200.0, 0.0));
    assert_eq!(positions[5], (122.0, 212.0, 0.0));
    match &document.modelspace[9] {
        WriterEntity::Insert(insert) => {
            assert_eq!(insert.block_name, "B1");
            assert_eq!(insert.attributes.len(), 1);
            assert_eq!(insert.attributes[0].tag, "TAG1");
        }
        other => panic!("{other:?}"),
    }
    match &document.modelspace[10] {
        WriterEntity::Insert(insert) => {
            assert_eq!(insert.insert, (100.0, 200.0, 7.0));
            assert_eq!(insert.common.formatting.extrusion, (0.0, 0.0, -1.0));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn reads_attribute_options() {
    let drawing = read("attributes_r12.dwg");
    let definitions: Vec<(&Common, &AttributeData)> = drawing.blocks[0]
        .entities
        .iter()
        .filter_map(|entity| match &entity.shape {
            Shape::Attdef(attribute) => Some((&entity.common, attribute)),
            _ => None,
        })
        .collect();
    assert_eq!(definitions.len(), 11);
    assert_eq!(definitions[1].1.field_length, 9);
    assert!(close(definitions[2].1.text.rotation, 30f64.to_radians()));
    assert_eq!(definitions[3].1.text.width_factor, Some(0.8));
    assert!(close(definitions[4].1.text.oblique, 15f64.to_radians()));
    let style = definitions[5].1.text.style.expect("style index") as usize;
    assert_eq!(drawing.styles[style].name, "S2");
    assert_eq!(definitions[6].1.text.generation, 2);
    assert_eq!(definitions[7].1.text.halign, 1);
    assert_eq!(definitions[7].1.text.alignment, Some((51.0, 52.0)));
    assert_eq!(
        (definitions[8].1.text.halign, definitions[8].1.text.valign),
        (1, 2)
    );
    assert_eq!(definitions[9].1.flags, 3);
    assert_eq!(definitions[10].0.extrusion, Some((0.0, 0.0, -1.0)));
    for (_, definition) in &definitions {
        assert_eq!(
            (
                definition.tag.as_str(),
                definition.prompt.as_str(),
                definition.text.text.as_str()
            ),
            ("TG", "PR", "DEF")
        );
    }

    let attributes = match &drawing.entities[0].shape {
        Shape::Insert { attributes, .. } => attributes,
        other => panic!("{other:?}"),
    };
    assert_eq!(attributes.len(), 11);
    assert_eq!(attributes[1].1.field_length, 9);
    assert_eq!(attributes[9].1.flags, 1);

    // AC1015 stores one attribute per tag: the others stay visible as texts,
    // except the invisible one.
    let (document, report) = to_writer_document(&drawing);
    assert_eq!(report.changes.get("attributes written as texts"), Some(&9));
    assert_eq!(
        report.skipped.get("ATTRIB the AC1015 writer does not take"),
        Some(&1)
    );
    let written = kinds(&document.modelspace);
    assert_eq!(written.iter().filter(|kind| **kind == "INSERT").count(), 1);
    assert_eq!(written.iter().filter(|kind| **kind == "TEXT").count(), 9);
}

#[test]
fn reads_dimensions_with_their_blocks() {
    let drawing = read("dimensions_r12.dwg");
    assert_eq!(drawing.blocks.len(), 1);
    assert_eq!(drawing.blocks[0].flags & 0x01, 0x01);
    let dimensions: Vec<&DimensionData> = drawing
        .entities
        .iter()
        .map(|entity| match &entity.shape {
            Shape::Dimension(dimension) => dimension,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(dimensions.len(), 2);
    let first = dimensions[0];
    assert_eq!(first.block, 0);
    assert_eq!(first.flags & 0x07, 0);
    assert_eq!(first.point10, (30.0, 10.0, 0.0));
    assert_eq!(first.text_midpoint, (15.0, 11.75));
    assert_eq!(first.point13, (0.0, 0.0, 0.0));
    assert_eq!(first.point14, (30.0, 0.0, 0.0));
    assert_eq!(dimensions[1].text, "<> mm");
    assert!(close(dimensions[1].rotation, 15f64.to_radians()));

    let (document, report) = to_writer_document(&drawing);
    assert_eq!(report.skipped, BTreeMap::new());
    assert_eq!(kinds(&document.modelspace), ["DIMENSION", "DIMENSION"]);
    let block_name = &document.blocks[0].name;
    assert!(block_name.starts_with("*D"), "{block_name}");
    match &document.modelspace[1] {
        WriterEntity::Dimension(dimension) => {
            assert_eq!(&dimension.block_name, block_name);
            assert_eq!(dimension.user_text, "<> mm");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn keeps_paper_space_apart() {
    let drawing = read("paper_space_r12.dwg");
    let paper: Vec<bool> = drawing
        .entities
        .iter()
        .map(|entity| entity.common.paper_space)
        .collect();
    assert_eq!(paper, [false, true, true]);
    let (document, _) = to_writer_document(&drawing);
    assert_eq!(kinds(&document.modelspace), ["LINE"]);
    assert_eq!(kinds(&document.paperspace), ["LINE", "CIRCLE"]);
}

#[test]
fn names_anonymous_blocks_and_leaves_external_references_out() {
    let drawing = read("blocks_r12.dwg");
    assert_eq!(drawing.blocks.len(), 4);
    assert_eq!(drawing.blocks[0].flags & 0x04, 0x04);
    // The table stores the prefix of an anonymous block; the BLOCK entity has
    // the full name.
    assert_eq!(drawing.blocks[1].name, "*U");
    assert!(drawing.blocks[1]
        .entity_name
        .as_deref()
        .is_some_and(|name| name.starts_with("*U") && name.len() > 2));

    let (document, report) = to_writer_document(&drawing);
    assert_eq!(
        report.skipped.get("block of an external reference"),
        Some(&1)
    );
    let names: Vec<&str> = document
        .blocks
        .iter()
        .map(|block| block.name.as_str())
        .collect();
    assert_eq!(names.len(), 3);
    assert!(names[0].starts_with("*U") && names[1].starts_with("*X"));
    assert_eq!(names[2], "OUTER");
    assert_eq!(document.blocks[2].base_point, (3.0, 4.0, 0.0));
    match &document.blocks[2].entities[..] {
        [WriterEntity::Insert(nested)] => assert_eq!(nested.block_name, names[0]),
        other => panic!("{other:?}"),
    }
    assert_eq!(kinds(&document.modelspace), ["INSERT", "INSERT"]);
}

#[test]
fn converts_to_a_drawing_the_decoder_reads() {
    let (bytes, report) = convert_to_r2000(&sample("basic_r12.dwg")).expect("converts");
    assert_eq!(report.source_version, "AC1009");
    let written: Vec<(&str, usize)> = report
        .written
        .iter()
        .map(|(kind, count)| (kind.as_str(), *count))
        .collect();
    assert_eq!(
        written,
        [("ARC", 1), ("CIRCLE", 1), ("POINT", 1), ("TEXT", 1)]
    );
    assert_eq!(report.skipped, BTreeMap::new());
    let decoder = Decoder::new(&bytes, ParseConfig::default()).expect("decodes");
    assert_eq!(decoder.version().as_str(), "AC1015");
    assert!(!decoder
        .build_object_index()
        .expect("object index")
        .is_empty());
}

#[test]
fn rejects_other_versions_and_short_files() {
    let other = read_drawing(b"AC1015\0\0\0\0\0\0\0\0\0\0\0\0\0\0").unwrap_err();
    assert_eq!(other.kind, ErrorKind::Unsupported);
    assert_eq!(read_drawing(b"").unwrap_err().kind, ErrorKind::Unsupported);
    let bytes = sample("basic_r12.dwg");
    assert_eq!(
        read_drawing(&bytes[..0x40]).unwrap_err().kind,
        ErrorKind::Format
    );
}

fn block(name: &str, entities: Vec<Entity>) -> Block {
    Block {
        name: name.to_string(),
        flags: 0,
        entity_name: None,
        base_point: (0.0, 0.0, 0.0),
        entities,
        defined: true,
    }
}

fn insert_of(block: u16, columns: u16, rows: u16) -> Entity {
    Entity {
        common: Common::default(),
        shape: Shape::Insert {
            block,
            insert: (0.0, 0.0),
            scale: (1.0, 1.0, 1.0),
            rotation: 0.0,
            columns,
            rows,
            column_spacing: 1.0,
            row_spacing: 1.0,
            attributes: Vec::new(),
        },
    }
}

fn line() -> Entity {
    Entity {
        common: Common::default(),
        shape: Shape::Line {
            start: (0.0, 0.0, 0.0),
            end: (1.0, 0.0, 0.0),
        },
    }
}

fn drawing(blocks: Vec<Block>, entities: Vec<Entity>) -> Drawing {
    Drawing {
        version: "AC1009".to_string(),
        header: Header::default(),
        layers: Vec::new(),
        linetypes: Vec::new(),
        styles: Vec::new(),
        blocks,
        entities,
        stats: ReadStats::default(),
    }
}

#[test]
fn leaves_out_blocks_that_contain_themselves() {
    // A and B insert each other; C inserts A and is itself fine, D is a leaf
    // both of them use.
    let blocks = vec![
        block("A", vec![insert_of(1, 1, 1), insert_of(3, 1, 1)]),
        block("B", vec![insert_of(0, 1, 1)]),
        block("C", vec![insert_of(0, 1, 1), line()]),
        block("D", vec![line()]),
    ];
    let entities = vec![insert_of(0, 1, 1), insert_of(2, 1, 1), insert_of(3, 1, 1)];
    let (document, report) = to_writer_document(&drawing(blocks, entities));
    assert_eq!(report.skipped.get("block that contains itself"), Some(&2));
    let names: Vec<&str> = document
        .blocks
        .iter()
        .map(|block| block.name.as_str())
        .collect();
    assert_eq!(names, ["C", "D"]);
    assert_eq!(kinds(&document.blocks[0].entities), ["LINE"]);
    assert_eq!(kinds(&document.modelspace), ["INSERT", "INSERT"]);
    assert_eq!(
        report
            .skipped
            .get("INSERT of a block that is not in the file"),
        Some(&2)
    );
    crate::writer::r2000::write_document(&document, &Default::default()).expect("encodes");
}

#[test]
fn numbers_anonymous_blocks_by_their_place_in_the_table() {
    // Some writers repeat the prefix in the BLOCK entity instead of the name.
    let mut blocks = vec![
        block("PLAIN", vec![line()]),
        block("*X", vec![line()]),
        block("*X", vec![line()]),
        block("*D", vec![line()]),
        block("$MODEL_SPACE", Vec::new()),
    ];
    for anonymous in &mut blocks[1..4] {
        anonymous.flags = 0x41;
    }
    blocks[1].entity_name = Some("*X".to_string());
    blocks[2].entity_name = Some("*X7".to_string());
    let entities = vec![insert_of(1, 1, 1), insert_of(2, 1, 1), insert_of(3, 1, 1)];
    let (document, report) = to_writer_document(&drawing(blocks, entities));
    let names: Vec<&str> = document
        .blocks
        .iter()
        .map(|block| block.name.as_str())
        .collect();
    assert_eq!(names, ["PLAIN", "*X1", "*X7", "*D3"]);
    assert_eq!(report.skipped, BTreeMap::new());
    assert_eq!(report.changes, BTreeMap::new());
    match &document.modelspace[..] {
        [WriterEntity::Insert(a), WriterEntity::Insert(b), WriterEntity::Insert(c)] => {
            assert_eq!(
                [
                    a.block_name.as_str(),
                    b.block_name.as_str(),
                    c.block_name.as_str()
                ],
                ["*X1", "*X7", "*D3"]
            );
        }
        other => panic!("{other:?}"),
    }
    crate::writer::r2000::write_document(&document, &Default::default()).expect("encodes");
}

#[test]
fn writes_characters_outside_the_code_page_as_escapes() {
    let mut source = drawing(Vec::new(), Vec::new());
    source.header.codepage = 30;
    source.entities.push(Entity {
        common: Common::default(),
        shape: Shape::Text(TextData {
            insert: (0.0, 0.0),
            height: 1.0,
            text: "a\u{56f3}\u{e9}\u{fffd}".to_string(),
            ..Default::default()
        }),
    });
    let (document, report) = to_writer_document(&source);
    match &document.modelspace[..] {
        [WriterEntity::Text(text)] => assert_eq!(text.text, "a\\U+56F3\u{e9}\\U+FFFD"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        report
            .changes
            .get("characters outside the code page written as escapes"),
        Some(&2)
    );
}

#[test]
fn bounds_the_copies_of_insert_arrays() {
    let blocks = vec![block("A", vec![line()])];
    let entities = vec![insert_of(0, 1000, 1000), insert_of(0, 2, 1)];
    let (document, report) = to_writer_document(&drawing(blocks, entities));
    // Every array keeps its first insert; the copies share one budget.
    assert_eq!(document.modelspace.len(), 100_000 + 2);
    assert_eq!(
        report
            .skipped
            .get("copies of INSERT arrays beyond the limit"),
        Some(&(1_000_000 - 1 - 100_000 + 1))
    );
}

#[test]
fn rewrites_names_the_writer_does_not_take() {
    let mut source = drawing(Vec::new(), vec![line()]);
    for name in ["0", "WALL", "wall", "A|B", ""] {
        source.layers.push(Layer {
            name: name.to_string(),
            flags: 0,
            color: 7,
            linetype: 0,
        });
    }
    let (document, report) = to_writer_document(&source);
    let names: Vec<&str> = document
        .layers
        .iter()
        .map(|layer| layer.name.as_str())
        .collect();
    assert_eq!(names, ["0", "WALL", "wall_2", "A_B", "LAYER_4"]);
    assert_eq!(
        report.changes.get("duplicate table names renamed"),
        Some(&1)
    );
    assert_eq!(report.changes.get("table names rewritten"), Some(&2));
    crate::writer::r2000::write_document(&document, &Default::default()).expect("encodes");
}

/// A damaged file is an error or a partial drawing, never a panic.
#[test]
fn survives_damaged_files() {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for name in [
        "basic_r12.dwg",
        "inserts_r12.dwg",
        "polylines_r12.dwg",
        "dimensions_r12.dwg",
        "attributes_r12.dwg",
        "blocks_r12.dwg",
        "text_cp932_r12.dwg",
    ] {
        let bytes = sample(name);
        for cut in (0..bytes.len()).step_by(61) {
            let _ = convert_to_r2000(&bytes[..cut]);
        }
        for _ in 0..300 {
            let mut damaged = bytes.clone();
            for _ in 0..1 + random() % 4 {
                let at = (random() % damaged.len() as u64) as usize;
                damaged[at] = random() as u8;
            }
            let _ = convert_to_r2000(&damaged);
        }
    }
}

"""AutoCAD R11/R12 drawings (AC1009) through the high-level API."""

from __future__ import annotations

import gc
import math
import os
from collections import Counter
from pathlib import Path

import pytest

import ezdwg


SAMPLES = Path(__file__).resolve().parents[1] / "test_dwg" / "r12"


def read(name: str) -> ezdwg.Document:
    path = SAMPLES / name
    assert path.exists(), f"missing sample: {path}"
    return ezdwg.read(str(path))


def kinds(layout) -> dict[str, int]:
    return dict(Counter(entity.dxftype for entity in layout.query()))


def one(layout, kind: str) -> dict:
    entities = list(layout.query(kind))
    assert len(entities) == 1, f"{kind}: {len(entities)}"
    return entities[0].dxf


def test_r12_is_read_through_an_ac1015_copy() -> None:
    path = SAMPLES / "basic_r12.dwg"
    assert ezdwg.raw.detect_version(str(path)) == "AC1009"

    doc = ezdwg.read(str(path))

    assert doc.path == str(path)
    assert doc.version == "AC1009"
    assert doc.decode_version == "AC1015"
    assert doc.decode_path != doc.path and os.path.isfile(doc.decode_path)
    report = doc.conversion
    assert report["source_version"] == "AC1009"
    assert report["target_version"] == "AC1015"
    assert report["records"] == {"ARC": 1, "CIRCLE": 1, "POINT": 1, "TEXT": 1}
    assert report["written"] == {"ARC": 1, "CIRCLE": 1, "POINT": 1, "TEXT": 1}
    assert report["changes"] == {} and report["skipped"] == {} and report["partial"] == {}


def test_later_versions_have_no_conversion_report() -> None:
    doc = ezdwg.read(str(SAMPLES.parent / "line_2000.dwg"))
    assert doc.version == doc.decode_version == "AC1015"
    assert doc.decode_path == doc.path
    assert doc.conversion is None


def test_r12_basic_entities() -> None:
    msp = read("basic_r12.dwg").modelspace()
    assert kinds(msp) == {"POINT": 1, "CIRCLE": 1, "ARC": 1, "TEXT": 1}
    assert one(msp, "POINT")["location"] == (11.0, 12.0, 0.0)
    circle = one(msp, "CIRCLE")
    assert circle["center"] == (21.0, 22.0, 0.0) and circle["radius"] == 23.5
    arc = one(msp, "ARC")
    assert arc["center"] == (31.0, 32.0, 0.0) and arc["radius"] == 33.5
    assert arc["start_angle"] == pytest.approx(30.0)
    assert arc["end_angle"] == pytest.approx(135.0)
    text = one(msp, "TEXT")
    assert text["text"] == "HELLO R12"
    assert text["insert"] == (41.0, 42.0, 0.0) and text["height"] == 2.5
    assert text["color_index"] == 256 and text["linetype"] == "BYLAYER"


def test_r12_elevation_extrusion_and_point_angle() -> None:
    msp = read("planar_r12.dwg").modelspace()
    circles = [entity.dxf for entity in msp.query("CIRCLE")]
    assert [circle["center"][2] for circle in circles] == [5.0, 0.0, 0.0]
    assert circles[2]["extrusion"] == (0.0, 0.0, -1.0)
    assert one(msp, "ARC")["center"] == (31.0, 32.0, 6.0)
    points = [entity.dxf for entity in msp.query("POINT")]
    assert points[0]["location"] == (11.0, 12.0, 4.0)
    assert points[1]["x_axis_angle"] == pytest.approx(math.radians(30.0))
    line = one(msp, "LINE")
    assert (line["start"], line["end"]) == ((1.0, 2.0, 0.0), (3.0, 4.0, 0.0))
    assert line["extrusion"] == (0.0, 1.0, 0.0)


def test_r12_text_options() -> None:
    doc = read("text_r12.dwg")
    texts = {entity.dxf["text"]: entity.dxf for entity in doc.modelspace().query("TEXT")}
    assert len(texts) == 12
    assert texts["T1"]["rotation"] == pytest.approx(30.0)
    assert texts["T2"]["width"] == pytest.approx(0.8)
    assert texts["T3"]["oblique"] == pytest.approx(15.0)
    assert texts["T4"]["style_handle"] != texts["T1"]["style_handle"]
    assert texts["T5"]["text_generation_flag"] == 2
    assert texts["T6"]["halign"] == 1 and texts["T6"]["align_point"][:2] == (51.0, 52.0)
    assert texts["T7"]["halign"] == 4
    assert (texts["T8"]["halign"], texts["T8"]["valign"]) == (1, 2)
    assert texts["TA"]["extrusion"] == (0.0, 0.0, -1.0)
    assert texts["TB"]["insert"] == (41.0, 42.0, 3.0)
    last = texts["TC"]
    assert last["rotation"] == pytest.approx(30.0) and last["width"] == pytest.approx(0.8)
    assert (last["text_generation_flag"], last["halign"], last["valign"]) == (4, 2, 3)


def test_r12_layers_linetypes_and_entity_properties() -> None:
    doc = read("tables_r12.dwg")
    layers = {layer.name: layer for layer in doc.layers}
    assert set(layers) == {"0", "OFFL", "FROZ", "LOCK", "FL"}
    assert [layers[name].color for name in ("0", "OFFL", "FROZ", "LOCK", "FL")] == [7, 3, 2, 4, 6]
    assert not layers["OFFL"].on and layers["0"].on
    assert layers["FROZ"].frozen and not layers["FROZ"].locked
    assert layers["LOCK"].locked and not layers["LOCK"].frozen
    assert layers["FL"].frozen and layers["FL"].locked
    assert layers["FROZ"].linetype == "DASHED" and layers["LOCK"].linetype == "DOT3"

    linetypes = doc.linetypes()
    assert linetypes["DASHED"]["description"] == "Dashed __ __"
    assert linetypes["DASHED"]["dashes"] == [0.5, -0.25]
    assert linetypes["DOT3"]["dashes"] == [0.0, -0.125, 0.25, -0.125]

    lines = [entity.dxf for entity in doc.modelspace().query("LINE")]
    assert [line["color_index"] for line in lines] == [0, 256, 256, 256, 255]
    assert [line["linetype"] for line in lines] == ["BYLAYER", "BYLAYER", "BYBLOCK", "BYLAYER", "DOT3"]
    assert lines[4]["layer_handle"] == layers["LOCK"].handle
    assert lines[4]["resolved_color_index"] == 255
    assert lines[1]["resolved_color_index"] == 7


@pytest.mark.parametrize(
    ("name", "codepage", "expected"),
    [
        ("text_cp932_r12.dwg", 38, "図面ABCテスト"),
        ("text_cp1252_r12.dwg", 30, "Café Ø 12"),
    ],
)
def test_r12_text_is_decoded_in_the_code_page_of_the_drawing(
    name: str, codepage: int, expected: str
) -> None:
    doc = read(name)
    assert one(doc.modelspace(), "TEXT")["text"] == expected
    assert doc.conversion["source_codepage"] == codepage
    assert doc.conversion["codepage"] == codepage


def test_r12_header_values() -> None:
    header = read("header_r12.dwg").header_variables()
    assert header["ltscale"] == 3.25
    assert (header["lunits"], header["luprec"]) == (4, 6)
    assert (header["aunits"], header["auprec"]) == (1, 3)


def test_r12_polylines() -> None:
    doc = read("polylines_r12.dwg")
    msp = doc.modelspace()
    assert kinds(msp) == {"POLYLINE_2D": 5, "POLYLINE_3D": 1, "3DFACE": 3}
    flat = [entity.dxf for entity in msp.query("POLYLINE_2D")]
    assert flat[0]["points"] == [(1.0, 2.0, 0.0), (3.0, 4.0, 0.0), (5.0, 2.5, 0.0)]
    assert flat[1]["closed"] and flat[1]["bulges"] == [0.5, 0.0, -1.0]
    assert flat[1]["widths"][1] == (0.25, 0.75)
    assert flat[2]["widths"] == [(0.125, 0.375), (0.125, 0.375)]
    assert (flat[3]["elevation"], flat[3]["thickness"]) == (2.5, 0.5)
    assert one(msp, "POLYLINE_3D")["points"] == [(1.0, 2.0, 3.0), (4.0, 5.0, 6.0), (7.0, 8.0, 9.5)]
    # A 2 x 3 mesh is two faces and the polyface mesh has one.
    faces = [entity.dxf["points"] for entity in msp.query("3DFACE")]
    assert faces[2][:3] == [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 1.0, 0.5)]
    assert doc.conversion["changes"] == {
        "polygon meshes written as 3DFACE entities": 1,
        "polyface meshes written as 3DFACE entities": 1,
    }


def test_r12_faces() -> None:
    msp = read("faces_r12.dwg").modelspace()
    assert kinds(msp) == {"SOLID": 2, "TRACE": 1, "3DFACE": 2}
    solids = [entity.dxf for entity in msp.query("SOLID")]
    assert solids[0]["points"] == [(1.0, 2.0, 0.0), (3.0, 4.0, 0.0), (5.0, 6.0, 0.0), (7.0, 8.0, 0.0)]
    assert solids[1]["points"][0] == (1.0, 2.0, 9.0) and solids[1]["thickness"] == 1.25
    faces = [entity.dxf for entity in msp.query("3DFACE")]
    assert faces[0]["points"][3] == (7.0, 8.0, 3.5)
    assert [face["invisible_edge_flags"] for face in faces] == [0, 5]


def test_r12_inserts_and_attributes() -> None:
    doc = read("inserts_r12.dwg")
    msp = doc.modelspace()
    inserts = [entity.dxf for entity in msp.query("INSERT")]
    # Four single inserts, a 3 x 2 array written as six, and one with an attribute.
    assert len(inserts) == 11
    assert Counter(insert["name"] for insert in inserts) == {"B2": 10, "B1": 1}
    scaled = inserts[1]
    assert (scaled["xscale"], scaled["yscale"], scaled["zscale"]) == (2.0, 3.0, 1.0)
    assert scaled["rotation"] == pytest.approx(45.0)
    assert inserts[2]["zscale"] == 4.0
    array = sorted(insert["insert"] for insert in inserts[3:9])
    assert array == [
        (100.0, 200.0, 0.0),
        (100.0, 212.0, 0.0),
        (111.0, 200.0, 0.0),
        (111.0, 212.0, 0.0),
        (122.0, 200.0, 0.0),
        (122.0, 212.0, 0.0),
    ]
    assert doc.conversion["changes"] == {"INSERT arrays written as single inserts": 1}
    attribute = one(msp, "ATTRIB")
    assert (attribute["tag"], attribute["text"]) == ("TAG1", "VALUE1")
    assert attribute["insert"] == (301.0, 401.5, 0.0)
    definition = one(doc.entities(), "ATTDEF")
    assert (definition["tag"], definition["prompt"], definition["text"]) == ("TAG1", "PROMPT", "DEFVAL")
    # Block contents are read as well: the line and the circle of B1, the line of B2.
    assert kinds(doc.entities()) == {"LINE": 2, "CIRCLE": 1, "ATTDEF": 1, "INSERT": 11, "ATTRIB": 1}


def test_r12_attributes_with_the_same_tag_stay_visible() -> None:
    doc = read("attributes_r12.dwg")
    msp = doc.modelspace()
    # AC1015 keeps one attribute per tag on an INSERT; the values of the others
    # are written as texts at the same place, except the invisible one.
    assert kinds(msp) == {"INSERT": 1, "ATTRIB": 1, "TEXT": 9}
    assert doc.conversion["changes"] == {"attributes written as texts": 9}
    assert doc.conversion["skipped"] == {"ATTRIB the AC1015 writer does not take": 1}
    assert {entity.dxf["text"] for entity in msp.query("TEXT")} == {"VAL"}
    assert len(list(doc.entities().query("ATTDEF"))) == 11


def test_r12_dimensions_keep_their_blocks() -> None:
    doc = read("dimensions_r12.dwg")
    dimensions = [entity.dxf for entity in doc.modelspace().query("DIMENSION")]
    assert len(dimensions) == 2
    first = dimensions[0]
    assert first["dimtype"] == "LINEAR"
    assert first["defpoint"] == (30.0, 10.0, 0.0)
    assert first["defpoint2"] == (0.0, 0.0, 0.0) and first["defpoint3"] == (30.0, 0.0, 0.0)
    assert first["text_midpoint"] == (15.0, 11.75, 0.0)
    assert first["anonymous_block_name"].startswith("*D")
    assert dimensions[1]["text"] == "<> mm"
    assert dimensions[1]["angle"] == pytest.approx(15.0)
    # R11/R12 do not store the measured value: negative means not computed.
    assert [dimension["actual_measurement"] for dimension in dimensions] == [-1.0, -1.0]
    # The drawn form of the dimension is its block: three lines and the text.
    assert kinds(doc.entities()) == {"LINE": 3, "TEXT": 1, "DIMENSION": 2}


def test_r12_paper_space_entities_stay_out_of_model_space() -> None:
    doc = read("paper_space_r12.dwg")
    assert kinds(doc.modelspace()) == {"LINE": 1}
    paper = kinds(doc.paperspace())
    assert paper["LINE"] == 1 and paper["CIRCLE"] == 1


def test_r12_blocks_nested_anonymous_and_external() -> None:
    doc = read("blocks_r12.dwg")
    names = [entity.dxf["name"] for entity in doc.modelspace().query("INSERT")]
    assert names[0] == "OUTER" and names[1].startswith("*X")
    nested = [
        entity.dxf["name"]
        for entity in doc.entities().query("INSERT")
        if entity.dxf["name"].startswith("*U")
    ]
    assert len(nested) == 1
    assert doc.conversion["skipped"] == {"block of an external reference": 1}


def test_r12_copy_is_removed_with_the_document() -> None:
    doc = read("basic_r12.dwg")
    directory = os.path.dirname(doc.decode_path)
    assert os.path.isdir(directory)
    del doc
    gc.collect()
    assert not os.path.exists(directory)


def test_r12_documents_do_not_share_a_copy() -> None:
    first, second = read("basic_r12.dwg"), read("basic_r12.dwg")
    assert first.decode_path != second.decode_path
    assert kinds(first.modelspace()) == kinds(second.modelspace())


def test_convert_pre_r13_rejects_other_versions(tmp_path: Path) -> None:
    out = tmp_path / "out.dwg"
    with pytest.raises(ValueError, match="AC1009"):
        ezdwg.raw.convert_pre_r13_dwg(str(SAMPLES.parent / "line_2000.dwg"), str(out))
    assert not out.exists()


def test_older_versions_stay_unsupported(tmp_path: Path) -> None:
    path = tmp_path / "r10.dwg"
    path.write_bytes(b"AC1006" + bytes(200))
    with pytest.raises(ValueError, match="unsupported DWG version: AC1006"):
        ezdwg.read(str(path))


def test_damaged_r12_file_is_an_error_not_a_crash(tmp_path: Path) -> None:
    data = (SAMPLES / "basic_r12.dwg").read_bytes()
    path = tmp_path / "cut.dwg"
    path.write_bytes(data[:0x40])
    with pytest.raises(ValueError):
        ezdwg.read(str(path))
    assert not [name for name in os.listdir(tmp_path) if name != "cut.dwg"]


def test_r12_to_dxf(tmp_path: Path) -> None:
    ezdxf = pytest.importorskip("ezdxf")
    out = tmp_path / "out.dxf"
    result = ezdwg.to_dxf(str(SAMPLES / "inserts_r12.dwg"), str(out))
    assert result.written_entities > 0
    written = ezdxf.readfile(str(out))
    assert {block.name for block in written.blocks if not block.name.startswith("*")} >= {"B1", "B2"}
    assert tuple(written.blocks["B1"].block.dxf.base_point) == (1, 2, 0)
    assert len(written.modelspace().query("INSERT")) == 11
    angle = [insert.dxf.rotation for insert in written.modelspace().query("INSERT")][1]
    assert math.isclose(angle, 45.0)


def test_r12_to_dwg(tmp_path: Path) -> None:
    out = tmp_path / "out.dwg"
    result = ezdwg.to_dwg(str(SAMPLES / "inserts_r12.dwg"), str(out), version="AC1015")
    assert result.written_entities > 0
    written = ezdwg.read(str(out))
    assert written.version == "AC1015" and written.conversion is None
    msp = written.modelspace()
    assert len(list(msp.query("INSERT"))) == 11
    attribute = one(msp, "ATTRIB")
    assert (attribute["tag"], attribute["text"]) == ("TAG1", "VALUE1")

from __future__ import annotations

from collections import Counter
from pathlib import Path

import pytest

import ezdwg
from ezdwg import cli, convert

ezdxf = pytest.importorskip("ezdxf")

ROOT = Path(__file__).resolve().parents[1]
SAMPLES = ROOT / "test_dwg" / "acadsharp"
MECHANICAL = ROOT / "examples" / "data" / "mechanical_example-imperial.dwg"


@pytest.mark.parametrize("version", ["AC1015", "AC1032"])
@pytest.mark.parametrize("flatten", [False, True])
def test_dxf_block_base_point_applies_before_insert_transform(
    tmp_path, version, flatten
):
    source = tmp_path / "base.dwg"
    output = tmp_path / "base.dxf"
    drawing = ezdwg.new(version)
    base = (10000.0, 5000.0, 10.0)
    block = drawing.blocks.new("Part", base_point=base)
    block.add_line(base, (10002, 5000, 11))
    drawing.modelspace().add_blockref(
        "Part", (30, 40, 50), scale=(12, 12, 3), rotation=90
    )
    drawing.save(source)

    result = ezdwg.to_dxf(
        str(source), str(output), flatten_inserts=flatten, strict=True
    )
    doc = ezdxf.readfile(output)
    assert result.total_entities == result.written_entities == 1
    if flatten:
        (line,) = doc.modelspace()
    else:
        assert tuple(doc.blocks["Part"].block.dxf.base_point) == base
        (ref,) = doc.modelspace()
        (line,) = ref.virtual_entities()
    assert line.dxftype() == "LINE"
    assert tuple(line.dxf.start) == pytest.approx((30, 40, 50))
    assert tuple(line.dxf.end) == pytest.approx((30, 64, 53))
    assert not doc.audit().errors


def test_dxf_anonymous_block_base_points_follow_header_handles(tmp_path, monkeypatch):
    source = str(SAMPLES / "BLOCKPOINTPARAMETER.dwg")
    rows = ezdwg.raw.decode_write_blocks(source)
    # The two *U headers share the stored name but refer to different blocks.
    points = {642: (1, 2, 3), 668: (4, 5, 6)}
    assert {r["handle"] for r in rows if r["name"] == "*U"} == points.keys()
    for row in rows:
        if row["handle"] in points:
            row["base_point"] = points[row["handle"]]
        elif row["name"] == "block_translation_parameter":
            row["base_point"] = (float("nan"), 0, 0)
    monkeypatch.setattr(ezdwg.raw, "decode_write_blocks", lambda path: rows)

    output = tmp_path / "anonymous.dxf"
    ezdwg.to_dxf(source, str(output))
    blocks = ezdxf.readfile(output).blocks
    assert tuple(blocks["*U1"].block.dxf.base_point) == points[642]
    assert tuple(blocks["*U2"].block.dxf.base_point) == points[668]
    assert tuple(blocks["block_translation_parameter"].block.dxf.base_point) == (
        0,
        0,
        0,
    )


def test_dxf_layout_selection_keeps_definition_members_in_their_blocks(tmp_path):
    source = tmp_path / "layouts.dwg"
    output = tmp_path / "layouts.dxf"
    drawing = ezdwg.new()
    child = drawing.blocks.new("Child", base_point=(1000, 500, 0))
    child.add_line((1000, 500), (2000, 500))
    parent = drawing.blocks.new("Parent", base_point=(10, 20, 0))
    nested = parent.add_blockref("Child", (10, 20))
    parent.add_attrib(nested, "TAG", "nest", (11, 21))
    drawing.blocks.new("Unused").add_line((0, 0), (0, 42))
    drawing.modelspace().add_blockref("Parent", (5000, 0))
    drawing.modelspace().add_line((0, 1000), (100, 1000))
    drawing.paperspace().add_line((0, 2000), (100, 2000))
    drawing.save(source)
    doc = ezdwg.read(str(source))

    result = doc.export_dxf(str(output), strict=True)
    dxf = ezdxf.readfile(output)
    msp = dxf.modelspace()
    assert result.total_entities == result.written_entities == 3
    assert Counter(e.dxftype() for e in msp) == {"INSERT": 1, "LINE": 2}
    assert sorted(e.dxf.start.y for e in msp.query("LINE")) == [1000, 2000]
    (nested_ref,) = dxf.blocks["Parent"]
    assert nested_ref.get_attrib_text("TAG") == "nest"
    assert tuple(dxf.blocks["Child"].block.dxf.base_point) == (1000, 500, 0)
    assert tuple(dxf.blocks["Parent"].block.dxf.base_point) == (10, 20, 0)
    (nested_instance,) = msp.query("INSERT").first.virtual_entities()
    (line,) = nested_instance.virtual_entities()
    assert tuple(line.dxf.start) == pytest.approx((5000, 0, 0))
    assert tuple(line.dxf.end) == pytest.approx((6000, 0, 0))

    # A filter applies to top-level entities. An explicit all-entities layout
    # still lets callers select geometry in block-local coordinates.
    for layout, expected in [
        (doc, [1000, 2000]),
        (doc.modelspace(), [1000]),
        (doc.paperspace(), [2000]),
        (doc.entities(), [0, 500, 1000, 2000]),
    ]:
        result = layout.export_dxf(str(output), types="LINE", strict=True)
        assert result.total_entities == result.written_entities == len(expected)
        assert (
            sorted(e.dxf.start.y for e in ezdxf.readfile(output).modelspace())
            == expected
        )


@pytest.mark.parametrize("policy", ["smart", "native"])
def test_dxf_nested_dimension_keeps_its_display_block(tmp_path, policy):
    source = tmp_path / "nested.dwg"
    output = tmp_path / "nested.dxf"
    drawing = ezdwg.new()
    block = drawing.blocks.new("Assembly")
    block.add_linear_dim((0, 10), (0, 0), (50, 0))
    drawing.modelspace().add_blockref("Assembly", (100, 200))
    drawing.save(source)

    result = ezdwg.to_dxf(
        str(source), str(output), types="INSERT", dim_block_policy=policy, strict=True
    )
    doc = ezdxf.readfile(output)
    assert result.written_entities == 1
    (ref,) = doc.modelspace()
    assert ref.dxf.name == "Assembly"
    (display,) = doc.blocks["Assembly"]
    if policy == "native":
        assert display.dxftype() == "DIMENSION"
        assert display.get_measurement() == pytest.approx(50)
        name = display.dxf.geometry
    else:
        assert display.dxftype() == "INSERT"
        name = display.dxf.name
    assert name.startswith("*D")
    assert len(doc.blocks[name].query("LINE")) == 3
    assert not doc.audit().errors


@pytest.mark.parametrize(
    "z,expected", [(0.0, "DIMENSION"), (-4.2e-7, "DIMENSION"), (1e-4, "INSERT")]
)
def test_dxf_dimension_tolerates_elevation_noise(tmp_path, z, expected):
    source = tmp_path / "dim.dwg"
    output = tmp_path / "dim.dxf"
    drawing = ezdwg.new()
    drawing.modelspace().add_linear_dim(
        (5100, 250), (5000, 0), (5100, 0), text_midpoint=(5050, 250, z)
    )
    drawing.save(source)
    doc = ezdwg.read(str(source))
    (dim,) = doc.modelspace().query("DIMENSION")
    assert dim.dxf["insert"] == (0, 0, z)

    result = doc.export_dxf(str(output), explode_dimensions=False, strict=True)
    (entity,) = ezdxf.readfile(output).modelspace()
    assert result.written_entities == 1
    assert entity.dxftype() == expected
    if expected == "INSERT":
        assert entity.dxf.insert.z == z
        doc.export_dxf(str(output), dim_block_policy="native", strict=True)
        (entity,) = ezdxf.readfile(output).modelspace()
        assert entity.dxftype() == "DIMENSION"
        assert entity.dxf.insert.z == z
    else:
        assert entity.get_measurement() == pytest.approx(100)


def test_dxf_dimension_elevation_tolerance_only_applies_to_z():
    placeholder = convert._is_placeholder_anonymous_dimension_insert
    assert placeholder("*D1", (0, 0, 4.2e-7), 1, 1, 1, 0)
    assert not placeholder("*D1", (4.2e-7, 0, 0), 1, 1, 1, 0)
    assert not placeholder("*D1", (0, 0, 0), 1, 1.0000004, 1, 0)
    assert not placeholder("*D1", (0, 0, 0), 1, 1, 1, 4.2e-7)


@pytest.mark.parametrize("version", ["AC1015", "AC1032"])
def test_dxf_native_policy_keeps_all_dimension_kinds(tmp_path, version):
    source = ezdwg.read(str(SAMPLES / f"sample_{version}.dwg"))
    dims = list(source.modelspace().query("DIMENSION"))
    output = tmp_path / "native.dxf"
    result = source.export_dxf(
        str(output), types="DIMENSION", dim_block_policy="native", strict=True
    )
    doc = ezdxf.readfile(output)
    written = list(doc.modelspace())
    assert result.written_entities == len(written) == len(dims) == 11
    assert all(e.dxftype() == "DIMENSION" for e in written)
    assert {e.dimtype for e in written} == set(range(7))
    for original, entity in zip(dims, written):
        assert entity.dxf.geometry == original.dxf["anonymous_block_name"]
        assert len(entity.get_geometry_block()) > 0
        assert entity.dxf.actual_measurement == pytest.approx(
            original.dxf["actual_measurement"]
        )
        assert bool(entity.dxf.dimtype & 128) == (original.dxf["dim_flags"] & 1 == 0)
        for key in ("defpoint", "defpoint4", "text_midpoint"):
            if key in original.dxf:
                assert tuple(entity.dxf.get(key)) == pytest.approx(original.dxf[key])
    assert written[0].get_measurement() == pytest.approx(
        dims[0].dxf["actual_measurement"]
    )
    assert not doc.audit().errors


@pytest.mark.parametrize(
    "source,expected",
    [(SAMPLES / "sample_AC1015.dwg", 11), (MECHANICAL, 17)],
)
def test_cli_native_dimensions_keeps_or_renders_display_blocks(
    tmp_path, source, expected
):
    output = tmp_path / "native.dxf"
    args = ["convert", str(source), str(output), "--types", "DIMENSION"]
    assert cli.main([*args, "--native-dimensions", "--strict"]) == 0
    doc = ezdxf.readfile(output)
    dims = doc.modelspace().query("DIMENSION")
    assert len(doc.modelspace()) == len(dims) == expected
    assert all(len(dim.get_geometry_block()) > 0 for dim in dims)
    assert not doc.audit().errors


def test_dxf_native_policy_counts_render_failures_without_substitutes(
    tmp_path, monkeypatch
):
    def fail_render(self):
        raise ValueError("cannot render this dimension")

    monkeypatch.setattr(ezdxf.entities.Dimension, "render", fail_render)
    output = tmp_path / "skip.dxf"
    options = {"types": "DIMENSION", "dim_block_policy": "native"}
    result = ezdwg.to_dxf(str(MECHANICAL), str(output), **options)
    assert result.skipped_by_type == {"DIMENSION": 17}
    assert result.written_entities == len(ezdxf.readfile(output).modelspace()) == 0
    with pytest.raises(ValueError, match="DIMENSION:17"):
        ezdwg.to_dxf(
            str(MECHANICAL), str(tmp_path / "strict.dxf"), strict=True, **options
        )
    assert not (tmp_path / "strict.dxf").exists()

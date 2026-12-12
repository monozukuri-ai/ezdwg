from __future__ import annotations

import hashlib
import re
import struct
from pathlib import Path

import pytest

import ezdwg
import ezdwg.document as document_module
from ezdwg import raw

ROOT = Path(__file__).resolve().parents[1]
SAMPLES = ROOT / "test_dwg" / "acadsharp"

# The same drawing in every format version: two 3DSOLID entities and a REGION,
# with the same handles. Per version: how the ACIS data is stored, how it
# starts, its save version, and per handle its length and the first 16 hex
# digits of its SHA-256.
SOLID_A, REGION, SOLID_B = 0xD65, 0xD69, 0xD6A
EXPECTED = {
    # R14 and R2000: text in the record, behind a character substitution.
    "AC1014": ("sat", "106", 106, [(4758, "1822971733fb201b"), (2348, "42c4faf09742dccb"), (6444, "e9f7da8564ecbe53")]),
    "AC1015": ("sat", "400", 400, [(5209, "6da4b3e27e391133"), (2615, "6c14f9cfb04a3a2a"), (6960, "fa60202ed25c02cb")]),
    # R2004 to R2010: binary data in the record.
    "AC1018": ("sab", "ACIS BinaryFile", 20800, [(7620, "153c030bdbecdb98"), (2807, "42dc78a04177a918"), (7290, "273dea936e88fa13")]),
    "AC1021": ("sab", "ACIS BinaryFile", 21200, [(7660, "9081171468bbcc6a"), (2842, "9a72d02991c8bbf8"), (7340, "5c24dc56575f1502")]),
    "AC1024": ("sab", "ACIS BinaryFile", 21500, [(7660, "ec90ca6b59db5813"), (2842, "3f887e29735c41bb"), (7340, "05476ec9817d829f")]),
    # R2013 and later: binary data in the data store section.
    "AC1027": ("sab", "ACIS BinaryFile", 21800, [(7779, "2febd15f7b59bb84"), (2876, "85ad3e5566a259f4"), (7489, "4f16da360f52d997")]),
    "AC1032": ("sab", "ASM BinaryFile4", 22300, [(7779, "41ce9b5211e90946"), (2876, "ad3aa1e81ee587af"), (7489, "d6ec347992d26e0a")]),
}
SAB_END = re.compile(rb"\x0e\x03End\x0e\x02of\x0e(\x04ACIS|\x03ASM)\x0d\x04data\Z")


def _sample(version: str) -> str:
    path = SAMPLES / f"sample_{version}.dwg"
    assert path.exists(), f"missing sample: {path}"
    return str(path)


@pytest.mark.parametrize("version", sorted(EXPECTED))
def test_acis_data_of_every_format_version(version: str) -> None:
    data_format, start, save_version, payloads = EXPECTED[version]
    rows = raw.decode_acis_data(_sample(version))

    assert [(handle, name, fmt) for handle, name, fmt, _data in rows] == [
        (SOLID_A, "3DSOLID", data_format),
        (REGION, "REGION", data_format),
        (SOLID_B, "3DSOLID", data_format),
    ]
    for (_handle, _name, _fmt, data), (length, digest) in zip(rows, payloads):
        assert isinstance(data, bytes)
        assert len(data) == length
        assert hashlib.sha256(data).hexdigest()[:16] == digest
        if data_format == "sat":
            # Readable text: the save version, then one record per line.
            lines = data.decode("ascii").split("\r\n")
            assert lines[0].split()[0] == start == str(save_version)
            assert re.fullmatch(r"\d+ \d+ \d+ \d+ *", lines[0])
            assert any(line.startswith("body $") for line in lines)
            assert all(line.endswith("#") for line in lines[-4:-1])
        else:
            assert data.startswith(start.encode("ascii"))
            assert struct.unpack_from("<i", data, 15)[0] == save_version
            assert SAB_END.search(data)


def test_limit_and_drawings_without_acis_data() -> None:
    assert len(raw.decode_acis_data(_sample("AC1032"), limit=1)) == 1
    assert len(raw.decode_acis_data(_sample("AC1015"), limit=2)) == 2
    plain = str(ROOT / "examples" / "data" / "line_2000.dwg")
    assert raw.decode_acis_data(plain) == []
    assert ezdwg.read(plain).acis_data() == {}


@pytest.mark.parametrize("version", ["AC1015", "AC1024", "AC1032"])
def test_document_acis_data_is_keyed_by_entity_handle(version: str) -> None:
    data_format, _start, _save_version, payloads = EXPECTED[version]
    doc = ezdwg.read(_sample(version))

    acis = doc.acis_data()

    assert sorted(acis) == [SOLID_A, REGION, SOLID_B]
    assert {fmt for fmt, _data in acis.values()} == {data_format}
    assert [len(acis[handle][1]) for handle in (SOLID_A, REGION, SOLID_B)] == [
        length for length, _digest in payloads
    ]
    entities = {
        entity.handle: entity.dxftype for entity in doc.entities().query("3DSOLID REGION BODY")
    }
    assert entities == {SOLID_A: "3DSOLID", REGION: "REGION", SOLID_B: "3DSOLID"}


def test_surface_entities_are_queried_by_type(monkeypatch) -> None:
    for cached in (
        document_module._present_supported_types,
        document_module._entity_style_map,
        document_module._layer_color_map,
        document_module._entity_handles_by_type_name,
    ):
        cached.cache_clear()
    monkeypatch.setattr(
        document_module.raw,
        "list_object_type_names",
        lambda _path: ["LINE", "EXTRUDEDSURFACE", "NURBSURFACE"],
    )
    monkeypatch.setattr(
        document_module.raw,
        "list_object_handles_by_type_name",
        lambda _path, name: {"EXTRUDEDSURFACE": [700, 701], "NURBSURFACE": [702]}.get(name, []),
    )
    monkeypatch.setattr(
        document_module.raw,
        "decode_entity_styles",
        lambda _path: [(700, 256, None, 7), (701, 3, None, 7), (702, 256, None, 7)],
    )
    monkeypatch.setattr(document_module.raw, "decode_layer_colors", lambda _path: [(7, 5, None)])
    monkeypatch.setattr(
        document_module.raw,
        "decode_acis_data",
        lambda _path: [(701, "EXTRUDEDSURFACE", "sab", b"ASM BinaryFile4")],
    )

    doc = document_module.Document(path="dummy_surface.dwg", version="AC1032")
    surfaces = list(doc.entities().query("*SURFACE"))

    assert [(entity.dxftype, entity.handle) for entity in surfaces] == [
        ("EXTRUDEDSURFACE", 700),
        ("EXTRUDEDSURFACE", 701),
        ("NURBSURFACE", 702),
    ]
    assert surfaces[0].dxf["layer_handle"] == 7
    assert surfaces[0].dxf["resolved_color_index"] == 5
    assert surfaces[1].dxf["resolved_color_index"] == 3
    assert doc.acis_data() == {701: ("sab", b"ASM BinaryFile4")}
    for surface_type in document_module._SURFACE_ENTITY_TYPES:
        assert surface_type in document_module.SUPPORTED_ENTITY_TYPES

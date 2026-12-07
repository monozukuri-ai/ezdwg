# Reading DWG Files

## Opening a File

Use `ezdwg.read()` to open a DWG file:

```python
import ezdwg

doc = ezdwg.read("path/to/file.dwg")
```

This returns a `Document` object. The function detects the DWG version automatically and raises `ValueError` if the version is unsupported.

## Document Properties

```python
doc = ezdwg.read("path/to/file.dwg")

print(doc.version)         # e.g. "AC1015"
print(doc.decode_version)  # e.g. "AC1015"
print(doc.path)            # file path
```

## Accessing the Modelspace

The modelspace contains the main drawing entities:

```python
msp = doc.modelspace()
```

This returns a `Layout` object, which provides `query()` and `iter_entities()` to access entities.

## Supported Versions

| Version Code | AutoCAD Version | Support Level |
|-------------|-----------------|---------------|
| AC1009 | R11 / R12 | Read through an AC1015 copy ([below](#r11-and-r12-drawings)) |
| AC1012 | R13 | 2D entities |
| AC1014 | R14 | 2D entities |
| AC1015 | R2000 | Full |
| AC1018 | R2004 | Full |
| AC1021 | R2007 | Full |
| AC1024 | R2010 | Full |
| AC1027 | R2013 | Full |
| AC1032 | R2018 | Full |

!!! note "R13 / R14 Support"
    R13 (AC1012) and R14 (AC1014) files decode the 2D entity types (lines, arcs, circles, ellipses, points, polylines, text, attributes, block references, hatches, solids, splines, leaders, dimensions) with block membership and block names, as well as 3D polylines and meshes. These versions have no lineweights, no layer plot flag and no `$INSUNITS`, their symbol names (layers, blocks) are upper case, and their viewports state a window but no view.

## R11 and R12 Drawings

R11 and R12 drawings (`AC1009`) store fixed-size table records and byte-aligned
entity records; nothing of the object layout of R13 and later applies.
`ezdwg.read()` rebuilds such a drawing as AC1015 in a temporary copy and reads
the copy, so the rest of the API works as for any other file:

```python
doc = ezdwg.read("r12.dwg")

print(doc.version)         # "AC1009"
print(doc.decode_version)  # "AC1015"
print(doc.decode_path)     # the temporary copy; pass it to ezdwg.raw functions
print(doc.conversion["skipped"])  # what was left out, e.g. {}
```

The copy is removed when the document is garbage collected.
`doc.conversion` is `None` for R13 and later. For an R11/R12 drawing it holds:

| Key | Meaning |
|-----|---------|
| `source_version`, `target_version` | `"AC1009"` and `"AC1015"` |
| `source_codepage`, `codepage` | `$DWGCODEPAGE` index of the file (0 when it states none) and of the copy |
| `records` | Records read from the entity and block sections, per kind |
| `written` | Entities written to the copy, per kind |
| `changes` | What was written differently, per reason |
| `skipped` | Entities and records that were left out, per reason |
| `partial` | Records that were kept although part of them was not read, per reason |

Carried over:

- layers (color, linetype, off, frozen, locked), linetypes, text styles and blocks
- `LINE`, `POINT`, `CIRCLE`, `ARC`, `TEXT`, `SOLID`, `TRACE`, `3DFACE`,
  `POLYLINE` (2D with widths and bulges, 3D), `INSERT` with its `ATTRIB`s,
  `ATTDEF` and `DIMENSION` with its block
- color, linetype, elevation, thickness and extrusion of each entity
- `$LTSCALE`, `$INSBASE`, `$EXTMIN` / `$EXTMAX`, the unit formats and `$DWGCODEPAGE`;
  text is decoded in the code page of the drawing, and Shift_JIS is tried for
  a drawing that states none

Written differently (counted in `changes`):

- an `INSERT` array (columns and rows) becomes one `INSERT` per copy
- polygon and polyface meshes become `3DFACE` entities
- a curve-fit or spline-fit polyline keeps its fitted vertices as plain vertices
- attributes that repeat a tag on one `INSERT` become `TEXT` entities at the same place
- table names with characters AC1015 does not allow, and duplicate names, are rewritten
- a character outside the code page is written as a `\U+XXXX` escape and reads back unchanged

Left out (counted in `skipped`): paper space viewports, `SHAPE` entities,
and blocks of external references with the inserts of them.
Extended entity data and the entity handles of the file are not carried over
either: handles are those of the copy.

`ezdwg.raw.convert_pre_r13_dwg(path, output_path)` runs the rebuild on its own
and returns the same report. `AC1006` and older drawings are not supported.

## Lazy Loading

ezdwg uses lazy object loading internally. The `ObjectLocator` maps handles to file offsets, and objects are decoded only when accessed. This makes opening large files fast — entities are parsed on demand as you iterate over them.

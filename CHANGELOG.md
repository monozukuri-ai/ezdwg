# Changelog

## Unreleased

### DXF conversion

- DXF blocks keep their DWG base points, including under nested, rotated
  and scaled inserts.
- File and document exports combine model and paper space without copying
  block members into model space at local coordinates. Pass `doc.entities()`
  to include those copies as in earlier versions.
- Elevation noise up to `1e-6` drawing units no longer changes the choice
  between a DIMENSION and its display block for an otherwise zero offset.
  Use `dim_block_policy="native"` or `--native-dimensions` to require
  DIMENSION entities and count failed conversions as skips.
- Long formatted MTEXT and external IMAGE references now survive DWG to DXF
  conversion. IMAGE output targets DXF R2000 and later.
- Layout ownership heuristics that could discard block references and text now
  require `filter_layout_entities=True` or `--filter-layout-entities`.
  Model-space-only conversion follows the read API's placement data.
- `ConvertResult.unqueried_by_type` lists entity headers outside the default
  writable selection. With `include_unsupported=True` these entities count
  towards skips and strict checks. Filtered references, missing decode rows
  and annotations or references removed before save also count as skips.
- `to_dxf` writes the LTYPE table: every decoded linetype with its
  description and pattern, complex linetypes (text and shape elements with
  their STYLE reference) included. ByBlock, ByLayer and Continuous keep
  ezdxf's entries with the DWG description.
- `to_dxf` keeps layer linetypes, and the linetype and linetype scale of
  modelspace entities, block members and attributes.
- `to_dxf` writes the STYLE table (font file, big font, fixed height, width
  factor, oblique angle, generation and vertical flags, shape files, and the
  TrueType family, bold and italic data) and sets the text style on TEXT,
  MTEXT, ATTRIB and ATTDEF.
- `to_dxf` keeps the HATCH pattern angle, scale, double flag and pattern
  definition.
- HATCH pattern names of R2007+ drawings are read from the string stream.
  They were empty, and `to_dxf` named every such pattern ANSI31. A hatch
  with a definition but no name is now written as `_USER`.
- `to_dxf` writes HATCH boundaries as the DWG stores them: line, arc,
  ellipse and spline edges, and polylines with their bulges. They were
  flattened into dense polyline paths. A read HATCH path carries the stored
  boundary under `boundary` (a `raw.decode_hatch_boundaries` row); `points`
  stay the flattened boundary.
- `to_dxf` takes block members from the DWG owner data. Blocks were cut short
  when the BLOCK..ENDBLK span in the file was wrong.
- `to_dxf` writes `$LTSCALE` from the DWG header. With `modelspace_only=True`
  and no `types` filter it also writes `$EXTMIN` and `$EXTMAX`, from the
  header or else the modelspace bounding box.
- `to_dxf` keeps the extrusion of LINE, POINT, ARC, CIRCLE, ELLIPSE,
  LWPOLYLINE, 2D POLYLINE, SOLID, TRACE, TEXT, ATTRIB, ATTDEF, INSERT and
  HATCH. Entities with a flipped extrusion were drawn mirrored.
- `to_dxf` keeps the layer state: off (negative layer color, -7 when the
  layer has no usable color), frozen, locked and not plotted. Every layer
  was written on, thawed, unlocked and plotted.
- Linetypes, styles, hatch patterns, extrusions and layer states are kept
  whatever `preserve_colors` is.
- Records with unusable names or values are skipped, and references to them
  fall back to the default.
- `ezdwg.raw.decode_linetype_elements(path, limit=None)` returns
  `(handle, name, elements)` per linetype, with one element per dash:
  `(length, flags, shape_code, x_offset, y_offset, scale, rotation,
  style_handle, text)`. Rotation is in radians. A record whose elements cannot
  be read is left out.

### DWG reader
- The ACIS data of 3DSOLID, REGION, BODY and surface entities is read.
  `raw.decode_acis_data(path)` returns `(handle, type name, format, data)`
  rows and `Document.acis_data()` the same data by entity handle. The format
  is `"sat"` for text, with the character substitution of the record undone,
  and `"sab"` for binary data; AutoCAD writes text up to R2000 and binary data
  from R2004 on. In R2013 and later drawings the data is taken from the data
  store section (`AcDb:AcDsPrototype_1b`), following its index so that a
  record left over from an earlier save is not returned. The data is returned
  as stored: reading the shape out of it is left to an ACIS reader. The Rust
  crate has `entities::decode_inline_acis` and
  `dwg::acds::acis_data_by_handle`.
- Surface entities (`SURFACE`, `PLANESURFACE`, `EXTRUDEDSURFACE`,
  `REVOLVEDSURFACE`, `SWEPTSURFACE`, `LOFTEDSURFACE` and `NURBSURFACE`) are
  returned by `query()` with their handle, layer, color and linetype. They
  were not listed. `to_dxf` and `to_dwg` report them as before.
- A section of an R2004 or later drawing whose pages do not follow each other
  is assembled with the gaps its section map states. The data store section
  of such a drawing was read with its pages moved together.
- AutoCAD R11 and R12 drawings (`AC1009`) are read. Their layout has nothing
  in common with R13 and later, so `ezdwg.read()` rebuilds such a drawing as
  AC1015 in a temporary copy and reads the copy: `Document.version` is
  `AC1009`, `decode_version` is `AC1015` and `decode_path` is the copy, which
  is removed with the document. The new `Document.conversion` reports what was
  read, written, changed and left out. Carried over: layers, linetypes, text
  styles and blocks; LINE, POINT, CIRCLE, ARC, TEXT, SOLID, TRACE, 3DFACE,
  POLYLINE (2D, 3D and meshes), INSERT with its attributes, ATTDEF and
  DIMENSION; colors, linetypes, elevation, thickness and extrusion; text in
  the code page of the drawing. An INSERT array is written as single inserts,
  a polygon or polyface mesh as 3DFACE entities, and attributes that repeat a
  tag on one INSERT as texts. These versions do not store the measured value
  of a DIMENSION; `actual_measurement` is -1 (not computed). Paper space
  viewports, SHAPE entities, external references, extended entity data and
  entity handles are not carried over.
  `raw.convert_pre_r13_dwg(path, output_path)` runs the rebuild on its own;
  the Rust crate has it as `ezdwg_core::pre_r13`. `AC1006` and older drawings
  stay unsupported.
- A HATCH whose flattened boundary is over 262,144 points is read instead of
  dropped. Its boundaries are kept in full; the `points` of the path that went
  over the budget and of the paths after it are empty. Native DWG export
  reports an unwritable HATCH in its skipped counts and rejects it in strict mode.
- Clockwise arc and ellipse edges of a HATCH boundary are flattened along the
  right side: their stored angles are mirrored, as in DXF group codes 50/51.
  Such arcs bulged to the wrong side.
- The R2004 section map reader (AC1018, AC1024, AC1027, and AC1032) checks
  section and page counts before allocating memory. A malformed count now
  returns a format error. The page and section maps also honor the configured
  section size limit during decompression. Thanks to Jinquan for reporting
  the allocation issue.
- Coordinates beyond 1e8 are read: a drawing in a national grid drawn in
  millimetres is up to 1.5e8 from the origin. A `LINE` that far out was taken
  for a record decoded at a wrong offset and the bytes read without the object
  type were used instead, so every line of such a drawing came out with
  coordinates like `(1.0, 0.0)` or `1e-168`; a `HATCH` with a boundary point
  that far out was refused, so its fills were missing. The limit is now 1e12
  for both, and a `LINE` with a denormal coordinate (below 1e-100) is no longer
  accepted as plausible. The writer was not affected: the files it wrote hold
  the right coordinates (the ODA File Converter reads them back).
- `raw.decode_object_eed(path)` returns the extended data (DXF XDATA) of every
  object that has any, entities and non-graphical objects alike, as
  `(handle, [(app_handle, app_name, [(group_code, value)])])` in object map
  order. `app_name` is `None` when the APPID handle names no APPID record.
- EED handles (group codes 1003 and 1005) are read big-endian. They were read
  little-endian, so `raw.decode_layer_eed` returned them byte-reversed.
- R2010+: table record names, including APPID names, were not found. They are
  read from the string stream, using the data end in the object header.
- R2004+: the owned object count of a BLOCK_HEADER is read only for a block
  that is neither an xref nor an overlay, the only blocks it is written for.
  Reading it for every block misaligned an xref's record, so
  `raw.decode_write_blocks` dropped the block and the R2010+ block header
  readers failed on it. `raw.decode_write_blocks` rows also carry `xref`,
  `overlay` and `xref_path`.
- `raw.decode_spatial_filters(path)` returns each SPATIAL_FILTER, the clip
  boundary XCLIP sets on an INSERT: its points, plane, display flag, front and
  back clipping, both 12-real transforms, and the dictionary that owns it.
- `raw.decode_dictionary_owners(path)` returns each DICTIONARY's owner and
  entries (R2000 and later). Following the owners leads from a filter to the
  INSERT it clips.
- `$XCLIPFRAME` is read with the header variables on R2004 and later. If the
  read fails after INSUNITS, it is `None` and the variables before it are kept.
  The raw reader preserves its eleven-element tuple by default; request
  `include_xclipframe=True` to append the value. The high-level dictionary
  includes it automatically.
- `raw.decode_table_placements(path)` returns each ACAD_TABLE's insertion
  point, scale, rotation, extrusion and the `*T` block it draws. A table
  record begins as an INSERT does, so the INSERT decoder reads it.
- `raw.decode_hatch_boundaries(path)` returns each HATCH boundary path before
  flattening: a polyline with its bulges, or a list of line, arc, ellipse and
  spline edges. Spline definitions retain their degree, knots, control
  points, weights, fit points and optional tangents. `HatchPath` keeps the
  flattened points.
- Reject truncated or non-finite SPATIAL_FILTER data before returning a
  clipping boundary, and check point counts before allocating memory.
- Keep R2007+ ATTRIB/ATTDEF records read at their exact layout when their
  numbers are finite, including lone symbols, private-use characters and
  text heights below 1e-8. Fallback readers retain the plausibility check.
- `raw.decode_entity_proxy_graphics(path, handles, limit=None)` returns the
  proxy graphic of entities by handle: the bytes an application stored in the
  record so that a program without the code of the entity can still draw it.
  R14 to R2018. Rows follow the requested handle order; `None` means no
  proxy graphic, and an omitted row means the entity was not read. Truncated
  proxy graphics are rejected before copying their bytes.
- MULTILEADER entities are read (R2000 to R2018; R13 and R14 are not).
  `Document` layouts return them as `MULTILEADER`, and
  `raw.decode_mleader_entities` gives the rows: the leaders with their lines
  and points, the arrowhead, the landing and dogleg values, and the label, a
  text or a block with its attribute texts. The decoder checks the ends of
  all three record streams and rejects unsupported structures. See the
  entity guide for the supported layouts and evidence limits.
- WIPEOUT entities are read (R2000 and later; R13 and R14 are not, as for
  IMAGE). `Document` layouts return them as `WIPEOUT` with the placement
  frame and the clip boundary, which is the masked area, and
  `raw.decode_wipeout_entities` gives the rows: the fields of the IMAGE row up
  to the clip vertices, then the clip mode.
- WIPEOUT and MULTILEADER are read only. `to_dxf` counts explicitly selected
  entities of these types as skipped and raises in strict mode. Style rows
  include the new types; best effort drops entities with non-finite numbers.
  Their raw readers and `decode_entity_proxy_graphics` return no rows for
  `limit=0`.
- A class-based type (IMAGE, IMAGEDEF, WIPEOUT, MULTILEADER) matches on its
  class name only. An object whose type code reads as 0 was taken for an
  IMAGE and for an IMAGEDEF.
- IMAGE: reject clip boundaries larger than the remaining record before
  reserving memory, including a vertex with an incomplete final byte.
- R2004: a class whose DWG or maintenance version is above 255 no longer
  costs the drawing its class names. The two fields are bit longs, as in the
  later versions, and were read as bit shorts, so the classes after such a
  class were read out of step and the drawing lost or garbled its class
  names. This also applies to the fallback class reader for R2010 to R2018.
  ACIS candidate diagnostics based on unresolved class names may change;
  recognized history objects no longer appear as unknown ACIS candidates.
- The per-entity tables that a read keeps until `clear_decode_caches()`
  (placements, colors, linetypes, lineweights, layers, thickness/extrusion/
  elevation, MTEXT write properties, insert owners) share one object per
  distinct value instead of holding a new tuple for every entity. Most entities
  share a few values, so for production drawings of 185,000 to 220,000
  entities the peak of reading one into cad2d-ir falls by 15 % (638 → 540 MB,
  808 → 691 MB); building the tables takes about 0.3 s longer. `0.0` and
  `-0.0` are kept apart. The values are unchanged.
- Query present type names and type-specific handles directly from the shared
  Rust catalog. High-level type discovery and handle lookups no longer transfer
  or scan the complete object-header table in Python. Add
  `raw.list_object_type_names` and `raw.list_object_handles_by_type_name`.
- Share parsed object headers and type-specific offsets across decode passes.
  Typed entity and table readers reuse the per-file catalog instead of parsing
  every object's header again. Object-map order, dynamic class aliases, read
  limits, and strict/best-effort error handling are preserved; replacing a file
  or calling `clear_decode_caches()` also invalidates the catalog.
- Faster block-name recovery of R2010+ INSERTs and block headers, with the same
  results. The scan over the candidate ends of an INSERT's data reads the block
  header handle once per candidate end instead of once per candidate end and
  base handle, and the block header scans read with the new
  `BitReader::try_read_*` methods, which report a short read as `None` instead
  of building a `DwgError`. On three production drawings (5-9 MB, 8k-33k
  INSERTs) `decode_insert_owner_handles` takes 0.4-0.9 s instead of 1.5-3.1 s
  and `decode_block_header_names` 0.6-1.2 s instead of 1.0-2.4 s.
- `decode_entity_lineweights` shares the per-file pass of
  `decode_entity_linetypes` over the common entity data, so a read walks the
  entity records once for both instead of twice.
- R2007: an empty entry at the start of the section map no longer ends the map.
  Its position depends on the writer, and such files failed with
  `R2007 section map has no entries`.
- HATCH spline boundary edges of R2010+ drawings: the start/end tangent pair is
  stored only together with fit points. AutoCAD 2018 drawings with zero fit
  points (production files, 36 of 600 DWGs) were read 32 bytes off from the
  first spline edge on, so every following edge and path came back empty or
  shifted (``paths=[]``, corrupt pattern names, ``extrusion (0, 1, 0)``) and
  the hatches were dropped. The tangents are now read when fit points exist or
  when the next four doubles look like a tangent pair.
- A HATCH whose every decode candidate lacks a usable boundary is reported as a
  decode failure instead of an entity with empty paths.

### Rust crate distribution
- New public module `entities::mleader`: `decode_mleader` (R2000 and R2004),
  `decode_mleader_r2007`, `decode_mleader_r2010`, `decode_mleader_r2013`
  (also R2018), and the types `MLeaderEntity`, `MLeaderContext`,
  `MLeaderRoot`, `MLeaderLine`, `MLeaderText`, `MLeaderBlock`,
  `MLeaderAttribute` and `MLeaderColor`. `MLeaderEntity::has_finite_numbers`
  says whether every number of the record is finite.
- New public method `entities::ImageEntity::has_finite_numbers`: whether every
  number of the placement frame and of the clip boundary is finite. The
  WIPEOUT rows of the Python reader use it.
- New public function `entities::common::read_entity_proxy_graphic` and type
  `entities::common::ProxyGraphicLayout`: the proxy graphic of an entity
  record, read from the start of its common entity data.
- `writer::WriterEntity` boxes its large variants (`Spline`, `Face3d`,
  `Insert`, `Attdef`, `Attrib`, `Hatch`, `Dimension`, `Image`, `Viewport`),
  so the enum is 328 bytes instead of 568 and a document of a million lines
  and polylines is a quarter smaller. Code that constructs or matches these
  variants needs `Box::new(...)` / `*boxed` (hence 0.18.0).
- Prepare `ezdwg-core` for crates.io with package metadata, a Rust README and
  the MIT license. Verify the packaged crate and its documentation examples
  in CI, and publish tagged releases with `CARGO_REGISTRY_TOKEN`.
- Mark the Python extension crate as private to Cargo; Python builds continue
  to use the local Rust core and the shared workspace version.

### Native DWG writer
- Adding an entity to a `Drawing` no longer looks its new handle up in every
  layout and block. A handle the drawing allocates is past every handle it has
  held, so only a handle passed with `handle=` can collide, and only that one
  is still checked (`duplicate entity handle`). The lookup made building a
  drawing with many block definitions cost the number of entities times the
  number of blocks, and such a drawing spent most of its time there. The saved
  file is the same, byte for byte.
- (0.18.0, extended in 0.18.1) Saving a large drawing no longer builds every
  Python-side copy of every entity at once, nor a Rust document of every
  entity. `to_dwg` /
  `Drawing.save` prepare entities in batches of 4,096 (normalise, validate,
  encode strings, build rows) and hand each batch to the new incremental
  `ezdwg.raw.DwgWriter`. The writer knows the largest entity handle up front
  (`max_handle`), allocates the handles of tables and generated objects above
  it, and encodes every entity to its object record as soon as the next
  entity of its layout fixes the chain (`writer::DocumentEncoder`); only the
  record bytes, about a hundred per entity, and a handle index stay in memory
  until the tables, header and object map are written, and AC1015 files are
  streamed to the destination section by section. INSERTs wait for their
  ATTRIBs until the end. The code page is still selected from every string
  first, strict saves still fail before anything is written, and the output
  does not depend on the batch size. A synthetic drawing of 850,000
  three-point LWPOLYLINEs saves with a peak of 993 MB RSS instead of
  3,023 MB (document 834 MB), in 39 s instead of 40 s; the resident
  size after the save drops to 856 MB from 1,178 MB because the
  writer returns its freed heap to the operating system (glibc). A converter
  writing a 3-sheet DWF plot set of 850,000 entities as DWG peaked at
  2,479 MB instead of 4,624 MB for the whole process, and the save itself no
  longer sets the peak (it adds about 100 MB to the 2,000 MB the parsed
  drawing and the Python `Drawing` occupy).
- (0.19.0) `ezdwg.new_streaming(version, max_entities=16_777_216)` returns a
  write-only `StreamingDrawing`: the tables and `add_*` methods of `Drawing`,
  but no entity is kept. Each one is validated, normalised, encoded and queued,
  and every 4,096 the queue is written to object records by `raw.DwgWriter`,
  so a converter's Python side stays at a few megabytes whatever the drawing
  size (a 1.7-million-entity plot set used to hold 1.4 GB of entity
  dictionaries). Layers, linetypes, text styles, blocks and image definitions
  may still be added after entities (`raw.DwgWriter.add_tables`; a known name
  replaces that row), `set_paper` may follow the paper-space entities, and
  ATTRIBs attach to INSERTs written earlier. Set `header["codepage"]` before
  the first entity; `query`, `update`, `delete` and `attribs` are not available
  and `save` finishes the drawing. Entity handles are numbered from 1 up to
  `max_entities`; tables and generated objects follow.
- (0.18.1) Fresh handles (tables, polyline vertices, SEQENDs, image reactors,
  the paper viewport) are allocated above the largest input handle in arrival
  order, so files holding those objects get different handle numbers than
  0.17 wrote (same content), and image definitions no IMAGE references are no
  longer written. Without `max_handle` (the one-shot `write_dwg`) the
  entities are buffered in a document and encoded on `write`.
- Entities of a `Drawing` are now stored in their drawing (insertion) order,
  which AutoCAD uses as the draw order, instead of grouped by kind. Texts
  drawn before a solid hatch no longer end up on top of it. The one-shot raw
  `write_dwg` / `write_ac1015_dwg` keep their documented grouping by kind.
- `ezdwg.raw.DwgWriter(version)`: `set_tables(...)`, any number of
  `add(...)` batches (the `write_dwg` keyword groups plus `entity_attributes`,
  `entity_owners` and an optional `order` of group tags that interleaves the
  groups of one batch), then `write(path)`. ATTRIBs may arrive in a later
  batch than their INSERT. The writer returns freed heap to the operating
  system when it is created (so a parsed source document the caller already
  dropped does not count towards its peak) and after it has written. `ezdwg.raw.decode_entity_links(path)`
  returns the `(handle, previous, next)` chain of every entity, i.e. the
  stored draw order, and `ezdwg.raw.release_freed_heap()` exposes the trim.
- `Drawing` copies entity dictionaries with a JSON-like copy instead of
  `deepcopy` when adding, updating and saving entities (same result for the
  numbers, strings, tuples, lists and dicts they hold; several times faster).
- Add native AC1032 output with exact entity/layer RGB colors and UTF-16
  strings, including mixed-language names and supplementary characters.
  Select it with `ezdwg.new("AC1032")`, `to_dwg(..., version="AC1032")`,
  `Document.edit(version="AC1032")` or `--dwg-version AC1032`.
  The initial scope is basic model-space geometry, TEXT/MTEXT and nested static
  blocks with single-line attributes. AC1015 remains the default and retains
  its broader entity and paper-space support.
- Text whose cp1252 bytes start like a UTF-16 byte order mark (``ÿþ`` = FF FE,
  ``ï»¿`` = EF BB BF) is written as is: the writer's round-trip check decoded
  the bytes with BOM sniffing and rejected such strings as "not representable in
  DWG codepage 30" (DGN texts decoded with a code page start that way).
- The write preflight checks representability with the writer's own table
  (encoding_rs) as well as Python's codec, and ``ezdwg.is_representable`` /
  ``ezdwg.replace_unrepresentable`` expose that check. Characters only Python's
  codec maps (cp932's private-use U+F8F0–U+F8F3 for the undefined bytes A0 and
  FD–FF) are replaced by ``?`` with a diagnostic instead of failing the file.
- Add paper-space layouts: `Drawing.paperspace()` holds the entities of `*Paper_Space`
  (title block lines, text, ...) and `Drawing.layout` / `Drawing.set_paper(width, height,
  margins=..., name=...)` describe the sheet of the `Layout1` LAYOUT object (paper size in
  millimetres, margins, AutoCAD paper size name such as `ISO_A3_(420.00_x_297.00_MM)`, plot
  type/rotation/scale, limits and extents around the paper). Paper-space entities are stored
  as AutoCAD stores the current paper-space layout (entmode 1, owned by the `*Paper_Space`
  block record) and the header's paper-space limits follow the sheet.
- Add native VIEWPORT writing (`add_viewport(center, width, height, view_center=...,
  view_height=..., frozen_layers=..., locked=True)`): the complete R2000 body (view target,
  direction and twist, view height, lens length, clip planes, snap/grid, circle zoom, status
  flags, style sheet, render mode, viewport UCS) with the frozen layer, clip boundary,
  viewport entity header and UCS handle data. `view_height / height` is the scale
  denominator, so a 1:100 viewport shows `height * 100` drawing units. The writer puts the
  sheet's own viewport (AutoCAD id 1, status `0xC8020`, covering the paper) in front of the
  user's viewports and names it as the LAYOUT's active viewport. Verified bit for bit against
  AutoCAD-written AC1015 viewports, by reader roundtrips and by ODA read/resave; `ezdwg.read`
  returns the viewports through `Document.paperspace()` and the sheet through
  `Document.layouts()`. `Document.edit()` and `to_dwg` from a file still import model space
  and blocks only; the paper space of an existing drawing is reported as before
  (`DOCUMENT.spaces`, dropped; strict imports keep rejecting it) and is not carried over yet.
- Choose the legacy code page per drawing from `WRITE_CODEPAGES` (ANSI_1252, 932, 936,
  949, 950, 1250–1257, 874) instead of cp1252-or-cp932: the first page that stores every
  string wins (Japanese stays ANSI_932, Hangul prefers ANSI_949, Cyrillic/Thai/Hebrew/Arabic
  text without CJK takes its own Windows page), otherwise the one with the fewest
  replacements. `Drawing.header["codepage"]` forces a page; `ezdwg.select_codepage` exposes
  the choice. Chinese, Korean and Cyrillic text is no longer written as `?`.
- Add native HATCH writing: `add_hatch` with polyline paths (bulges) or
  line/arc/ellipse/spline edge paths, solid fills and pattern fills with their
  definition lines (built-in `ANSI31`/`ANSI32`/`ANSI33`/`ANSI37`/`DOTS`/`LINE`/
  `NET` or `acad.pat` rows, rotated and scaled on insertion), hatch style,
  elevation, extrusion, pixel size and seed points. Editable imports keep the
  tessellated boundaries of a read hatch; `to_dwg` carries HATCH through a
  re-export. Verified by reader roundtrips and ODA read/resave.
- Add native DIMENSION writing for linear, aligned, radius, diameter, angular
  (3-point and 2-line) and ordinate dimensions with the common dimension data,
  a `Standard` DIMSTYLE record (ISO-25 like defaults, `.` decimal separator,
  header `DIMSTYLE` handle) and an anonymous block (`*D1`, ...) rendered from
  the definition points: extension lines, dimension line, filled arrowheads and
  measurement text. Helpers `add_linear_dim`, `add_aligned_dim`,
  `add_radius_dim`, `add_diameter_dim`, `add_angular_dim`, `add_ordinate_dim`
  and `add_dimension`; `update()` renders the block again; `geometry` selects a
  user-built block. Editable imports and re-exports keep existing dimension
  blocks. Verified by reader roundtrips and ODA read/resave.
- Add native IMAGE writing (`AcDbRasterImage` class) with `Drawing.image_defs`
  and `add_image`: insertion, pixel step vectors, size, display properties,
  brightness/contrast/fade, rectangular or polygonal clip boundary, plus the
  IMAGEDEF, IMAGEDEF_REACTOR and RASTERVARIABLES objects, the `IMAGE` classes
  and the `ACAD_IMAGE_DICT`/`ACAD_IMAGE_VARS` dictionary entries. The reader
  decodes IMAGE entities (`decode_image_entities`, `decode_image_defs`) and
  `Document.edit()` recreates `image_defs`. Verified by ODA read/resave.
- Accept `true_color` (`0xRRGGBB`) on entities, layers and imported documents:
  AC1015 stores ACI only, so the nearest of the 255 palette entries is written
  (black and white map to 7) and reported with action `approximated`, which no
  longer fails strict saves or strict `Document.edit()` imports.
- The DWG header now writes `DIMDSEP` as `.` (46) instead of `,`.
- Add native SPLINE writing, `add_spline` / `add_spline_fit`, editable imports,
  block support and keyword-only raw spline rows. Retain control points, knots,
  rational weights, closure/periodicity, tolerances, fit points and endpoint tangents.
  Validate knot/control/weight counts and reject incompatible mixed representations,
  closed/non-cubic fit splines and unsupported newer fit parameterization.
- Read spline weights using their explicit presence bit and select R2013+ spline
  bodies using fit flags and knot parameterization. Add supplementary spline
  metadata without changing the existing raw tuple shape. Verify ODA read/resave,
  evaluated curves and independent AC1015/AC1018/AC1027 import/edit/export.
- Add SOLID/TRACE/3DFACE writing, creation helpers, editable imports and block
  support. Preserve stored corner order, planar OCS elevation/thickness/extrusion,
  WCS 3D corners and invisible edge masks. Reject invalid corner counts, unequal
  planar elevations and invalid edge masks before replacing output. Verify native
  roundtrips and ODA read/resave and independent AC1015/AC1018/AC1027 edits.
- Preserve raw-row geometry formatting when applying a partial entity attribute
  dictionary, including SOLID/TRACE thickness and extrusion and ELLIPSE normals.
- Add ordinary legacy POLYLINE_2D/POLYLINE_3D writing with owned VERTEX/SEQEND
  records, `add_polyline2d` / `add_polyline3d`, editable imports and block support.
  Retain 2D widths/bulges/elevation/extrusion/thickness and 3D WCS vertices.
  Rebuild structural child handles; diagnose unsupported child properties, XDATA,
  vertex IDs, fit/mesh data and missing/inconsistent references before strict saves.
- Resolve legacy polyline vertices through first/last and next references,
  retain the last closed-2D vertex's widths/bulge when no closure point was removed,
  and consume the R2010+ vertex ID before reading tangent direction.
- Add full and partial ELLIPSE writing, `EditableLayout.add_ellipse`, editable
  imports and block-contained ellipses. Retain WCS center/major-axis vectors,
  extrusion, axis ratio and radian parameters; validate degenerate geometry.
  Add existing R14/R2004/R2007/R2010/R2013 fixture roundtrips and independent
  ODA read/resave and import/edit/export checks.
- Add static named/anonymous blocks, nested INSERT references and single-line
  ATTDEF/ATTRIB writing, including base points, per-axis scale, normals and text
  formatting. Preserve the ownership graph and attribute SEQEND records.
- Add `Drawing.blocks`, block creation, `add_blockref`, `add_attdef`, `add_attrib`
  and attribute editing/deletion. Import definitions and attached attributes into
  independent editable snapshots; include block dependencies in filtered exports.
- Reject undefined/cyclic references, duplicate handles/tags and invalid ownership
  before replacing output. Include unsupported block contents in strict diagnostics.
- Preserve ATTRIB order through legacy links and newer owned-handle arrays;
  diagnose missing or inconsistent attribute references during editable import.
- Read INSERT colors and normals, and follow INSERT ownership for nested attribute
  layout membership. Add ODA nested/reflected block and independent-input regressions.
- Add `ezdwg.new()`, independent `Document.edit()` snapshots, and `Drawing.save()`.
  Add, update, query and delete the nine supported model-space entity types with
  stable handles; edit layer/linetype/text-style definitions and unit settings.
  Import diagnostics remain visible and strict saves reject known losses.
- Write completed DWGs to synced sibling temporary files before atomic replacement;
  clean temporary files on failure and invalidate decode caches after saving.
  Add failure-injection, same-path edit/save and ODA edit/resave regressions.
- Preserve referenced layers, ACI/BYLAYER/BYBLOCK, simple linetypes, lineweights,
  visibility, units, basic text styles, text placement/spacing, and polyline
  elevation/extrusion/thickness. Read/write Japanese legacy text without byte replacement.
- Add `WriteResult.diagnostics` and strict rejection of detected attribute loss,
  including TrueColor, transparency, XDATA and unresolved/unsupported references.
  Validate finite geometry, positive radii/heights and nonzero directions before saving.
- Extend raw writer calls with optional attribute/table/metadata keywords while
  retaining existing positional arguments. Add styled external roundtrip/loss tests.
- Build the minimal AC1015 database graph, header variables, standard tables,
  dictionaries and layouts; write CRCs, explicit entity links and paged object maps.
- Correct native LWPOLYLINE closure and TEXT/MTEXT style references.
- Export model space by default and include unsupported/undecoded entities in
  strict validation and skipped counts. Block definition geometry no longer leaks
  into the output model space. Explicit type filters retain their selection scope.
- Add an opt-in ODA read/resave regression for empty, mixed and multi-page output.

### Added
- Structured `Document.layers` (`Layer` / `LayerTable`) with callable legacy
  `doc.layers()` access, lineweight conversion, and EED transparency/description.
- Layer-state discovery, masked in-memory diff/apply, property/nested filter
  discovery, and viewport layer override metadata. These metadata changes are
  not written to DWG/DXF or used by plotting.
- Shared native layer decode cache with file metadata invalidation and
  `clear_decode_caches()` support.
- Native `AC1021` (`R2007`) read path in the high-level API (`ezdwg.read`) without compatibility conversion.
- Native `AC1024` (`R2010`) read path in the high-level API (`ezdwg.read`) for `LINE`, `ARC`, and `LWPOLYLINE`.
- Native `AC1027` (`R2013`) read path in the high-level API (`ezdwg.read`) for `LINE`, `ARC`, and `LWPOLYLINE`.
- AC1021 regression suite covering:
  - Rust object/entity decode checks for `LINE`, `ARC`, `LWPOLYLINE`.
  - Python high-level and raw API checks with paired sample files.
  - CLI `inspect` verification for native `decode_version: AC1021`.
- AC1024 regression suite covering high-level and raw geometry checks against paired DXF samples for:
  - `LINE`
  - `ARC`
  - `LWPOLYLINE`
- AC1027 regression suite covering high-level and raw geometry checks against paired DXF samples for:
  - `LINE`
  - `ARC`
  - `LWPOLYLINE`
- R2007+/R2010+/R2013+ regression coverage for:
  - `POINT`
  - `CIRCLE`
  - `ELLIPSE`
- TEXT/MTEXT regression coverage for `R2000`/`R2004` sample pairs.

### Changed
- Centralized the Rust and Python release version in the root `Cargo.toml`, with
  `uv run scripts/bump_version.py <version>` to refresh locks and CI checks for
  version/tag mismatches.
- Removed the external DWG compatibility-conversion path from `ezdwg.read`; AC10xx versions in scope now use native decode paths.
- R2007/R2010/R2013 entity decoding now uses version-aware common header paths for:
  - `LINE`
  - `ARC`
  - `LWPOLYLINE`
  - `POINT`
  - `CIRCLE`
  - `ELLIPSE`
  - `TEXT`
  - `MTEXT`
  - `DIMENSION` (linear/radius/diameter)
  to account for `material flags`, `shadow flags`, R2010 visual-style bits, and the R2013+ ds-binary-data flag.

### Fixed
- Reading POLYLINE_2D / POLYLINE_3D sequences no longer rebuilds the handle → offset
  index once per polyline. `decode_polyline_sequence_members`, the 2D/3D vertex rows
  and the write-polyline metadata build the index once per pass, so a drawing with
  23k POLYLINE_2D among 163k objects reads in seconds instead of 65 s. Output is
  unchanged.
- `list_object_headers_with_type`, `decode_block_header_names` and
  `decode_entity_linetypes` now decode once per file and serve repeated calls from
  the shared path-keyed cache (`FileDecodeState` in `cache.rs`, keyed by path, size
  and mtime like the LAYER table; `limit` is applied to the cached rows). One read of
  a Document asked for the object headers seven times and for the other two tables
  twice. `clear_decode_caches()` drops these entries as well. Output is unchanged.
- Every decode pass now starts from one shared `DecodedFile` per (path, size,
  mtime): the file bytes, the decompressed objects section (R2004+/R2007), the
  object index and the CLASSES maps are built once and each pass only parses its
  own records. Reading a 200k-object drawing ran that prologue about 25 times
  (0.15-0.2 s each). `Decoder::with_objects_section`/`objects_section` share the
  section between decoders.
- The block-name resolution tables (`InsertNameResolutionState`) are built once
  per file and shared by the BLOCK_HEADER, INSERT, MINSERT and DIMENSION passes;
  before, each pass rebuilt them (3.8 s each on a drawing with 31k block
  headers). Inside the build, assigning INSERT handles to block headers used
  linear scans over the sorted handle list that turned quadratic once most
  handles were assigned (2.7 s); two ordered sets answer the same lookups, and
  the bit-by-bit handle scan tests membership with a bitmap instead of a hash
  map. Results are unchanged.
- Object-map page offsets, body-handle identity, 64-bit handle references, and
  string-stream size metadata. Layer-state lineweights and viewport colors/
  transparency now use decoded units, including true-color black and ACI restore.
- `POLYLINE_2D` / `POLYLINE_3D` / `POLYLINE_PFACE` / `POLYLINE_MESH`: the "Owned Object
  Count" BL is only read for R2004+ layouts (ODA spec 20.4.16 / 20.4.17 / 20.4.33 / 20.4.34).
  R2000 files used to read the count from unrelated bits, which silently dropped most 2D
  polylines (6 of 334 decoded in one R2000 drawing) and, when the garbage value was large,
  aborted the whole process with `memory allocation of N bytes failed`.
- Handle-reference counts (owned objects, reactors) are validated against the remaining
  handle stream before `Vec::with_capacity`, so corrupted R2004+ objects fail with a
  `Format` error for that entity instead of aborting the process.
- R2007 (`AC1021`) data pages: the Reed-Solomon block count is now derived from the
  compressed size padded to the 8-byte CRC block (ODA 5.4). A bare
  `ceil(compressed / 251)` was one block short whenever that padding crossed a
  251-byte boundary, so the de-interleave stride was wrong and decompression
  failed with "back-reference offset exceeds decompressed prefix" (seen on the
  `AcDb:Handles` section of real files). A page-size based stride is tried as a
  fallback before giving up.

- HATCH on R2007+ (`AC1021`+): the pattern/gradient names live in the object's
  string stream and consume no bits in the data stream. The decoder used to read
  them inline, which shifted every following field; most R2007+ hatches only
  survived through the polyline-scan fallback and some produced empty
  boundaries. Candidate scoring now penalizes empty/degenerate paths and a
  zero extrusion, so a misaligned candidate can no longer outrank the real one.
- HATCH spline boundary edges (edge type 4, including the R2010+ fit-point
  block) are decoded and sampled instead of failing the entity.

- DIMENSION on R2007 (`AC1021`) now tries the string-stream layout first (no
  version byte, user text not in the data stream) — the same class of bug as
  the HATCH one; the R2000-style inline-text variants remain a fallback. Real
  R2007 drawings no longer yield dimensions with absurd/non-planar values.
- DIMENSION plausibility scoring now penalizes garbage magnitudes
  (`0 < |v| < 1e-30`, the signature of doubles read at the wrong bit offset)
  and the R2000/R2004 spec layout is tried first, so a mis-aligned candidate can
  no longer win a tie against the correct one (real AC1018 files had 31/108
  dimensions with unit-vector-like definition points and spurious Z values).
- DIAMETER/RADIUS dimensions on R2000-R2007 decode their own specific data
  (`15-pt / 10-pt / leader length`) instead of being delegated to the LINEAR
  layout.
- ANG2LN / ANG3PT / ALIGNED / ORDINATE dimensions decode their own type-specific
  tail (ODA 20.4.23-20.4.27: ANG2LN `2RD 16-pt, 3BD 13/14/15/10`, ANG3PT
  `3BD 10/13/14/15`, ALIGNED without the dimension rotation, ORDINATE
  `3BD 10/13/14, RC flags`) instead of the LINEAR tail. With the LINEAR tail
  every point after the 12-pt was read at the wrong bit offset (for ANG2LN the
  leading 16 raw bytes of the 16-pt shifted everything), the candidate was
  rejected as implausible and the entity surfaced as an all-zero placeholder row.
  Verified against the paired ACadSharp DXF samples for AC1015-AC1032.
- Dimension rows gained a 12th element `(point15, point16)` — DXF codes 15/16
  (angular vertex / second line start, and the 2-line angular arc point;
  RADIUS/DIAMETER expose their 15-pt there too). The high-level document maps
  them to `defpoint4` / `defpoint5`; the first 11 elements are unchanged.
- R13 (`AC1012`) files are accepted and decoded through the R13/R14 path.
- The R13/R14 common entity header is parsed with the ODA layout first
  (`RL bitsize, BB entmode, BL numreactors, B isbylayerlt, B nolinks, BS color,
  BD ltscale, BS invisibility` — no xdictionary flag, no ltype/plotstyle flag
  pair, no lineweight byte); the previous guessed layouts remain as fallbacks.
  Real R13 drawings that decoded to garbage coordinates now decode cleanly.

### Notes
- This release keeps API signatures stable (`ezdwg.read`, `ezdwg.raw`, entity decode functions).
- ARC angles remain radians in `ezdwg.raw` and degrees in the high-level API.
- AC1021/AC1024/AC1027 style-handle and layer-color resolution for LINE/ARC/LWPOLYLINE is currently best-effort on some files.

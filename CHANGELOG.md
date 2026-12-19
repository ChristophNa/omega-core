# Changelog

All notable changes to `omega-core` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
where `### Breaking` lists changes that require updating existing code to the new version,
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html)
(breaking changes increment the minor version while pre-`1.0.0` (`0.y.z`) and the major version
from `1.0.0` onward).

## [Unreleased]

### Added

- **Imported meshes differentiate**: `bvhSdf(i)` and `vdbSdf(i, ..)` have derivatives. `.dp` and
  `.d(var)` of an expression reading an imported mesh expand to the new `bvhSdfGradient` /
  `vdbSdfGradient` builtins, a vec3 that takes its field's arguments: for `bvhSdf` the exact unit
  vector from the nearest point on the mesh, for `vdbSdf` a central difference of the level set.
  They are read at the coordinate a remap places the mesh at, so `.d(var)` takes the chain rule
  through a mesh's placement and is zero for a mesh nothing moves. That lifts the "cannot
  differentiate builtin bvhSdf" error from `.dp`, `.d(var)`, face tags and design velocities on
  mesh-based parts, and from the blends that read their operands' normals (`unionRoundExact`, the
  normalized chamfers, `edgeDistance`).
  - Fidget lowers each gradient to three oracle leaves over the field oracle
    (`tree_mesh_oracle_gradient`). A leaf's own gradient, which the mesher reads to place
    vertices, is its row of the mesh's Hessian, so a mesh under an exact blend meshes with the
    blend's true normals. The WGSL preview takes central differences of the baked grid.
  - A gradient's own derivative (a second derivative of the mesh field) is a central difference
    along the tangent's direction. The step is 1e-3 of the distance to the mesh, with a floor of
    1e-5 of the point's distance from the origin near the surface, so it holds in any model unit.
  - The parser checks the gradients' arguments as it does their fields'.
  - Tapes replayed in another process (`gsl compile -t field`, the browser) do not yet rebind
    gradient leaves.

### Fixed

- **WGSL preview of a mesh read inside a larger expression**: `bvhSdf` / `vdbSdf` (and their
  gradients) lower to one inline sample instead of `let` bindings. A remap's or exact blend's
  helper function keeps only the lets its return reads, and those reads are fixed before the
  sample named its lets, so `remap(2 * bvhSdf(0) + 1, q)` or a mesh operand of `unionRoundExact`
  produced WGSL that referenced an undefined `gsl_msVal`.
- **WGSL preview of the derivative of an exact blend**: a `select` between a scalar and a vector
  (the derivative of `clamp(v, lo, hi)` for a vector `v` and scalar bounds) splats the scalar.
  `.dp` and `.d(var)` of a three-argument `unionRoundExact` produced WGSL naga rejects.

## [0.3.0] - 2026-12-17

### Breaking

- **The `program` Go API keeps annotations on what they annotate**: `program.Annotation` and
  `PackageFile.annotations` are removed. A function's or assignment's `@material`, `@finish` or `@surface` is
  its `surface` (`program.Surface`), and a function's `@deprecated` message is `Function.deprecated`.
  `Parameter.kind` and `Parameter.anchor` are replaced by `Parameter.uiControl` (`program.UIControl`), which
  `Operand.uiControl` also carries. Go code that reads them must move to the new fields (see Changed).
- **Removed `program.GetImportFunc` in favor of `*program.Program` (`S7`)**: deleted
  `program.GetImportFunc` from `program/get_import.go` and updated exported Go SDK signatures
  (`assembler.AnalyzePackage`, `assembler/ui.Extract`, `assembler/ui.ExtractWithOperands`,
  `assembler/meshslots.Assign`, `program/refs.CollectMeshReferencesWithImports`) and internal
  compiler passes to resolve imports directly from `*program.Program` / `prog.Dependencies`.
- **Removed legacy `uiPoint`, `uiTransform`, `uiDirection`, `uiSpline`, and `uiColor` calls**:
  calling these legacy UI wrapper functions directly in GSL source is now a parse error advising
  users to use `@point`, `@transform`, `@direction`, `@spline`, and `@color` annotations or run
  `gsl fix` (`-uicontrol`). The names remain reserved in `program/reserved.go`.
- **Removed legacy `"omega"` import support**: `import . "omega";`, `import "omega";`, and aliased
  `import o "omega";` now produce a compile-time error on the cold package-load path advising users
  to remove them or run `gsl fix` (since `builtin` is implicitly imported). Removed the legacy
  `"omega"` -> `"vector"` / `"builtin"` compatibility rewrite shims from `parser/internal/parser2`,
  `internal/scope`, and `program/auto_import.go`. Run `gsl fix` (`-omegaimport`) to migrate existing
  documents automatically.

### Added

- **musl Linux wheels (x86_64, aarch64)**: `pip install omega-core` on Alpine and other musl 1.2+ systems installs
  the musllinux_1_2 wheel. It is built in the musllinux_1_2 image, with `compile` linking libstdc++ in, so it loads
  only musl's libc and Alpine needs nothing installed (`tool/build-wheel.sh` checks this). The wheel's tests run
  in `python:3.12-alpine`. `wheel-musllinux-x86_64.yml` builds x86_64 on pull requests and main, and
  `wheel-musllinux-arm64.yml` builds aarch64 on main, as glibc Linux arm64 does; `wheels.yml` publishes both.
- **Video export in the viewer**: the Export panel's `Video (MP4)` format writes the view as H.264,
  from time 0 to the document's `@duration`, or to the Parameters panel's end time without one, at
  1/4, 1/2 or 1× the view's size and 30 frames a second. Each frame is drawn at its own time, so a
  slow document takes longer and drops none. Captions, the grid and the section are in the picture;
  handles and the view cube are not. A program with `audio(...)` gets an AAC track where the browser
  can encode one. Pages `gsl export` writes offer it too.
- **Image (PNG) As drawn**: the Export panel's Image (PNG) gets a Render choice. `Path traced` is the
  background path trace it was; `As drawn` saves the view at once as the viewer draws it, at 1×, 2× or
  4×, with the grid, section and captions and without handles or the view cube, named after the
  document. A size past the GPU's texture limit (4× on most Retina screens) is refused with a message.
- **CPU WGSL validation (`backend/wgsl.Validate` and `backend/wgsl.ValidateFragment`)**:
  added a `validate_wgsl` C FFI entry point in `internal/rust/render` backed by `naga` (already
  in the Rust workspace) and exposed `wgsl.Validate` (standalone WGSL) and
  `wgsl.ValidateFragment` (GSL `sdShape` fragments wrapped via `wgsl.Host`) so tests can
  parse and type-check generated WGSL on CPU without a GPU or browser.
- **`gsl fix -uicontrol`**: added a source/token-level fixer that rewrites legacy `uiPoint(...)`,
  `uiTransform(...)`, `uiDirection(...)`, `uiSpline(...)`, and `uiColor(...)` calls into `@point`,
  `@transform`, `@direction`, `@spline`, and `@color` annotations.
- **`gsl fix` works from the wheel**: the omega-core wheel ships `fix` beside `gsl` and `compile`, so
  `gsl fix` (and `python -m omega_core fix`) runs instead of reporting a missing tool binary;
  `omega_core.executable("fix")` is its path. `fix` takes `-version` / `--version`, printing `fix <version>`
  like the other programs.
- **A Windows (x86_64) wheel**: `pip install omega-core` on Windows installs `gsl.exe`, `compile.exe` and
  `fix.exe` (wheel tag `win_amd64`). They are built with MinGW-w64 and Rust's GNU target, with libstdc++,
  libgcc and winpthreads linked in, so `compile.exe` imports only Windows' own DLLs, which the build and the
  wheel's tests check. `tool/build-wheel.sh` builds it from Git Bash;
  `.github/workflows/wheel-windows-x86_64.yml` builds and tests it on pull requests and main, through the shared
  `_wheel-platform.yml`, and `wheels.yml` publishes it with the other platforms.

### Changed

- **Removed global `stdPackage` fallback from `(*program.Program).GetImport` (`S7`)**:
  `(*program.Program).GetImport` in `program/get_import.go` now resolves imports strictly from
  `prog.Dependencies` without falling back to embedded stdlib packages, enforcing self-contained
  `Program` values across compiler passes and unit tests.
- **Stored `@material`, `@finish`, and `@surface` directly on `program.Function` and `program.Assignment`**:
  added `program.SurfaceKind` (`SURFACE_MATERIAL`, `SURFACE_FINISH`, `SURFACE_PRESET`) and
  `program.Surface` (`start`, `end`, `kind`) on `Function.surface` and `Assignment.surface`,
  removed `program.Annotation`, `PackageFile.annotations`, `BuilderScope.AddAnnotation`, and
  `annotation.Validate`, enforced `@material` on functions at parse time, and simplified
  `annotation.ValidateReturns`, `types.Analyze`, `tool/materialswatch`, and `cmd/fix` to read
  surface metadata directly off the annotated declaration.
- **Granular per-platform wheel CI workflows and live README CI badges**: extracted shared wheel
  build/test steps into `.github/workflows/_wheel-platform.yml` with dedicated per-platform CI
  workflows (`wheel-linux-x86_64.yml`, `wheel-linux-arm64.yml`, `wheel-macos-x86_64.yml`,
  `wheel-macos-arm64.yml`) while keeping `wheels.yml` for tag/manual PyPI releases, folded macOS
  wheel tests into an isolated venv on the macOS build runner to halve `macos-15` runner
  acquisitions, and updated `README.md` with a live red/green Cloud Build check-run badge plus
  four native per-platform wheel badges.
- **Stored UI control annotations directly on `program.Operand` and `program.Parameter`**: added
  `UIControlKind` and `UIControl` to `program/program.proto`, replacing `Parameter.kind`/`anchor`
  and removing synthetic `uiPoint`/`uiTransform`/`uiDirection`/`uiSpline`/`uiColor` `FnCall`
  lowering across the parser, linker, deadcode, type checker, constant folder, inliner, builder,
  and UI extractor.
- **Stored `@deprecated` messages directly on `program.Function`**: replaced the `message` and
  `paramCount` fields on `program.Annotation` with a dedicated `string deprecated = 5` field on
  `program.Function` in `program/program.proto` and regenerated stdlib `.pb` packages. The linker
  now checks for deprecated function calls in O(1) via the resolved function overload and skips
  warning-only checks during internal re-links when no diagnostic sink is attached.

### Removed

- Retired the reusable GitHub Actions workflow `.github/workflows/build-native-libs.yml` now that
  downstream CI (`omega-release`) consumes prebuilt SHA256-verified `.so` and WASM tarballs
  directly from GCS (`gs://gcl-test-475901-omega-core-ci-artifacts/omega-core/`).
### Fixed

- **`gsl` in the wheel no longer offers `gsl serve`**: where no `serve` program is installed beside `gsl` or on
  PATH, as in the wheel, `gsl --help` leaves `serve` out, and `gsl serve` says that `gsl viewer` opens the viewer
  instead of saying to run `./tool/build-cli.sh`.
- **Tightened standard library auto-import resolution (`S30`)**: `program.UpdateImports` now
  respects explicit import prefixes, package-level declarations, function parameters, local
  variables, and nested functions so stdlib packages are not auto-imported when an identifier
  already resolves locally, and defers auto-import on files with explicit non-`builtin`
  dot-imports to `internal/link` (which now also converts swizzle accesses on dot-imported or
  forward-referenced variables and rejects bare undefined stdlib prefixes). Also restricted
  `internal/types` lazy package lookups to `stdlib` prefixes and replaced `gsllibs.All()` file
  loading in `eval.isAutoImportable` with an O(1) `gsllibs.PathForPrefix` lookup.
- **Colour and material fields that grew exponentially when compiled**: an uncoloured `ellipsoid`
  unioned with two or more coloured (or material) shapes took the assembler past 2 GB in about a
  second. The union's field is differentiated through `quadricDistance`'s chained Newton steps,
  which share subexpressions; `flattenRemaps` (`internal/assembler/property/color.go`) now
  rewrites each shared operand once, and `LowerReturnProperties` hoists a field's shared nodes into
  a synthesized function's locals as it already did for return derivatives, so the linker and type
  passes no longer walk them once per path.
- **Export panel's image size row**: the 1×, 2× and 4× buttons show only for `Image (PNG)`; they showed
  for every format.
- **Preserved `Operand.UiControl` and source spans when inlining nested calls inside multi-return functions**:
  updated `internal/assembler/inline/substitute.go` to copy `T`, `ConstValues`, and `Type` onto
  `subExpr` (matching `inline.go`) instead of replacing `subExpr` outright, so `@transform`
  controls initialized via helper calls inside multi-return functions (such as `branch()`) retain
  their UI metadata and source spans for `ui.Extract` / `ui.RewriteSplineControls`.
- **WGSL lowering of nested matrix collections (such as `matrix.inverse`)**: updated
  `WGSLType` in `backend/wgsl/internal/wgsl/type.go` to lower `TypeKind_MATRIX` values whose
  element type is itself a matrix or nested non-scalar list to `array<ElemType, N>` (e.g.,
  `array<mat4x4<f32>, 2>`) instead of flattening them to `mat2x4<f32>`, preventing invalid
  `cannot index into expression of type 'f32'` WGSL in `matrix_swapRows`.
- **Scalar calls to functions also called with vectors or matrices stay scalar (#246)**: added a
  `typespec` assembler pass that specializes type-directed functions once per argument operator
  class (scalar / vector / matrix / other) before lowering, so scalar callers (such as `mix` on
  `f32` alongside `vec3` callers) lower to plain arithmetic instead of routing through the vector
  library and emitting `array<f32, 1>` in WGSL; also updated the build layer so `map` over a single
  scalar returns a scalar.

## [0.2.0] - 2026-12-06

### Breaking

- **Removed legacy functional operator primitives (`add`, `sub`, `mul`, `div`, `mod`, `neg`, `and`, `or`, `not`)**:
  Calling any of these 9 legacy functional primitives is now a parse error suggesting the equivalent
  prefix/infix operator (`+`, `-`, `*`, `/`, `%`, unary `-`, `&&`, `||`, `!`) and `gsl fix`
  (matching `eq`, `ne`, `gt`, `ge`, `lt`, `le`, and `modulo`). `"mod"` is now reserved alongside
  `"modulo"`, `and`/`or`/`not`/`neg` are no longer listed as callable primitives by `gsl skill`, and
  all `stdlib/` and `examples/` documents have been migrated. Run `gsl fix` (`-operators` /
  `-logical`) to migrate existing documents automatically.
- **`tolerance.shaftDia` / `holeDia` and `bearing.seatDia` / `housingDia` give the size made**: the
  three-argument forms that took a material condition, and `tolerance.maxMaterial` / `minMaterial`,
  are removed. The two-argument forms return the zone's middle, the size a part is made to
  (`tolerance.shaftDia(25.0, tolerance.k5)` is 25.0065), and `tolerance.shaftZone` / `holeZone`,
  `bearing.seatZone` / `housingZone` give the zone about it as a working tolerance for the value's
  `.tolerance`. `gsl fix -stdlib` rewrites an old call to the size it gave, the nominal plus that
  condition's deviation (`(25.0 + tolerance.shaftUpper(25.0, tolerance.k5))`), so a migrated document
  does not move; a condition it cannot read is reported. `examples/shaft/bearings.gsl` now seats its
  bearings at the k5 zone's middle with the zone as the seat's tolerance.
- **The `map` package is renamed `domain`**: `map.rotateXY(...)` is now `domain.rotateXY(...)` and
  `import "map";` is `import "domain";`, so the package no longer shares its name with the
  `map(fn, list)` primitive. A document that still says `map.` gets an error naming `domain`, and
  `gsl fix -domain` rewrites the references and imports. `rotateYZ`, `rotateZX` and `eulerAngles`
  are now documented.
- **Honeycomb lattices drop the repeated name**: `honeycomb.squareHoneycomb`, `squareDiagonalHoneycomb` and
  `squareHoneycombReinforced` are `rectangular`, `rectangularDiagonal` and `rectangularReinforced`;
  `hexagonalHoneycomb`, `triangularHoneycomb` and `octetHoneycomb` are `hexagonal`, `triangular` and
  `octet`. `gsl fix -stdlib` rewrites them.
- **`matrix.inverse` inverts any square matrix**: it was the affine 4×4 inverse, now `matrix.inverseAffine`.
  An affine matrix gets the same result from either; `inverseAffine` is cheaper.
- **Graded spinodoids take a `box`**: `gaborGraded(..., box)` and the other graded forms end with `box`, the
  [min, max] corners, in the field's own coordinates, of the region the field is evaluated over; the table is
  baked there and nowhere else. The scene and imported-geometry bounds and the periodic fallback are no
  longer used for spinodoid tables, and the spinodoid builtins take `box` as a 13th argument.
- **`list` is a builtin**, so a document can no longer declare its own `list` function or variable.
- **`gaborSpinodoid` is the reference spinodoid everywhere**: the `gabor*` library forms now evaluate the
  reference field (jittered kernels, untapered envelopes) in the preview, meshing, export and the oracle,
  where every backend used to evaluate the fast field for both names. It is several times slower to
  evaluate than `fastGabor*`, and a different field pointwise; a document that wants the field it rendered
  before calls the `fastGabor*` form with the same arguments.
- **Spinodoid tapes**: each spinodoid leaf loads as the oracle its payload names (`fast` or `reference`).
  `omega_tape.Tape(..., backend=...)` takes `"fast"` or `"reference"`, tape-wide or per payload, to ask
  for the other. `omega_tape.register_reference_gabor_spinodoid` and the no-payload spinodoid path are
  removed, the tape's `SpinodoidParams.levelBias` field is deleted, and a graded spinodoid bake without a
  box is an error rather than a periodic table.
- **Spinodoid Go and C names**: the fast table is `spinodoid.FastGaborTable` (`FastGaborBake`,
  `FastGaborTableConstants`), `spinodoid.Baked` has `Fast` and `Reference` fields in place of `Table`, and
  the fidget wrappers and C exports are `RegisterFastGaborSpinodoid` / `register_fast_gabor_spinodoid` and
  likewise. `Baked.GPUTable` packs either kind for a preview. The reference field's table is
  `spinodoid.ReferenceGaborTable`, with `ReferenceGaborBake`, `ReferenceGaborConstants` and
  `ReferenceGaborTableConstants` (renamed, no aliases).
- **`eval.Render` and `eval.RenderFramed` are removed**, with their `RenderGlslResponse` and `RenderInput`
  types and `internal/fidget`'s `RenderPng`: they drew an unlit grey PNG of the union of the returns. Draw
  with `eval.RenderLit` and `LitOptions{Device: "fidget"}` for fidget's render, lit.
- **Changed Go module path to `github.com/Gradient-Control-Laboratories/omega-core`**: The root
  `go.mod` module declaration and all internal package import paths changed from
  `gradientcontrol.com/omega/core` to `github.com/Gradient-Control-Laboratories/omega-core` so
  downstream Go modules can resolve and vendor `omega-core` directly from GitHub via `go get` and
  `go mod vendor` without local `replace` directives.
- **Exact rounds take field values and a radius (`intersectRoundExact`, `unionRoundExact`)**: The
  two-argument forms and nullary-function (thunk) arguments are removed, and the one-step forms
  `(field1, field2, normal1, normal2)` are now `(field1, field2, radius, normal1, normal2)` taking
  plain field values. Pass `radius = 0` to keep the previous sharp exact union/intersection
  (`unionRoundExact(a, b, 0, a.dp, b.dp)` replaces `unionRoundExact(() { return a; }, () { return b; })`).
  `gsl fix -stdlib` rewrites 2-argument and 4-argument thunk calls to value-based calls with
  `radius = 0`.
- **Removed `sweepLoft` and `bezierTubeDir` from `builtin`**: `sweepLoft`, `sweepLoftScale`,
  `sweepLoftScaleSmooth`, `sweepLoftScaleSmoothSeparateCaps` and `bezierTubeDir` were removed from
  `builtin`. They lofted two sections along a 3D quadratic Bezier, but mixed the sections' distances
  by the curve's parameter and scaled by it, so the field was not a distance bound, and they carried
  no frame, box or material. Existing documents calling them will fail to compile. For constant-section
  planar sweeps (including quadratic Bezier paths), migrate to `sweep`, `sweepOpen`, or
  `sweepOpenEdges` with `edgeBezier`. There is no direct 3D lofting replacement, so `gsl fix -stdlib`
  cannot rewrite them automatically and instead prints manual migration suggestions at each call site;
  documents that need the old 3D lofting behavior can keep a copy in their own library.
- **Removed `.min`, `.max` and `.period` slider properties (replaced by `@range`)**: A document that
  sets `.min`, `.max` or `.period` no longer compiles: the error is at its first such statement and
  names `@range(min, max[, period])` and `gsl fix -range`, which rewrites the document. The parser
  still reads them so the fixer can. The language description served by `gsl skill` and the viewer's
  Help panel teaches `@range` and notes that the properties were removed.
- **Examples live in folders by subject**: the documents in `examples/` moved into `ai/`, `assemblies/`,
  `audio/`, `blends/`, `color/`, `detail/`, `lattice/`, `material/` (with `material/debug/`, the former
  `material_test_*` scenes), `math/`, `mechanical/`, `motion/`, `profile/`, `proof/`, `shaft/` and `text/`, each
  name dropping its folder's word (`material_brick.gsl` is `material/brick.gsl`, `shaft_crank.gsl` is
  `shaft/crank.gsl`). A script, link or `?file=` naming an example by its old path must use the new one.
  `/api/examples` lists documents by slash path, at most two folders deep (as `gsl viewer part.gsl` lists the
  file's own folder), and `/api/example`, `/api/save` and the page export take that path; a name holding `..`, a
  leading `/`, a hidden segment or a backslash is refused, and Save As writes only into a folder that exists. The
  viewer's menu groups documents by folder and opens on `mechanical/gears.gsl`; downloads and exported pages are
  named by the file alone. The Python wheel ships the folders.
- **`texture` is split into `pattern` and `material/texture`**: the fields of position and their filtering at
  the pixel (`mask`, `fadeDetail`, `fadeTo`, `coverageLine`, `coverageDisc`, `squareWave`, `domainWarp`, `flow`,
  `flowPoints`, `flowMix`, `weave`, `bands`, `rings`, `triplanarWeights`, `tiles`, `hexCells`, `herringbone`) are
  the new top-level `pattern` package, which imports no material package, so `texture.mask(...)` is now
  `pattern.mask(...)`. What the material presets paint with (`paint`, `paintMaterial`, `grainRelief`,
  `grainSpecks`, `grainShade`, `reliefRoughness`) is `material/texture`, still called as `texture.`, so
  `import "texture";` becomes `import "material/texture";`, `import "pattern";` or both. An old reference fails
  to compile with an unknown member; `gsl fix -texture` rewrites the references and imports.
- **`@range` inside an expression is an error**: `r = @range(1, 5) 2.5;` and `sphere(@range(1, 5) 2.0)` made no
  slider and were ignored without a word; they are now a parse error that points at the top-level form,
  `@range(min, max) name = value;`. Move the annotation onto a top-level variable.
- **The oracle type aliases deprecated for 0.2.0 are removed**: `mesh.MeshSdfOracle` and `tape.MeshSdfOracle`
  are `meshasset.MeshSdfOracle`, `mesh.VdbOracle` and `tape.VdbOracle` are `meshasset.VdbOracle`
  (`program/meshasset`), `mesh.BakedSpinodoid` is `spinodoid.Baked` and `tape.SpinodoidOracle` is
  `spinodoid.Oracle` (`program/noise/spinodoid`). Only the second names go; the types and the meshing and tape
  options that take them are unchanged.

### Added

- **GCP Cloud Build CI cutover & downstream GCS artifact publishing (`cloudbuild.yaml`,
  `cloudbuild-docs.yaml`, `tool/run-ci-tests.sh`, `tool/ci/Dockerfile`, `tool/terraform/ci/`,
  `doc/gcp_ci.md`)**: migrated primary `omega-core` CI checks from `.github/workflows/check.yml`
  (now retired) to `E2_HIGHCPU_8` Cloud Build pipelines with `cancel-previous`, 4-way split `zstd`
  caches, a 2x4 dynamic LPT test queue across 18 units (`--skip-stdlib` in `tool/check.sh`),
  `tool/mdpath` markdown path checks (`--shard docs`), `tool/cloudbuild_test.go` toolchain drift
  tests, declarative Terraform IaC (using `gcl-test-475901-ci-terraform-state`), and SHA256-verified
  Linux `.so` and browser WASM tarball publishing to `gs://gcl-test-475901-omega-core-ci-artifacts`
  for downstream repos. `.github/workflows/wheels.yml` remains on GitHub Actions and
  `.github/workflows/build-native-libs.yml` is retained until `omega-release` migrates.
- **`@deprecated("use ...")` on a function**: a library marks an overload it is going to remove, and
  says what to use instead. A document that calls the marked overload compiles as before and gets a
  warning at each call, with that text: `domain.rotateXY is deprecated: use transform.rotateZ(shape,
  angle)`. The annotation marks one overload, not the name, so the other overloads of a function stay
  current; the text is required. Calls made inside libraries are not reported. Nothing in the standard
  library is marked yet.
- **`assembler.Result.UsesTime`**: with `ExtractUI`, the assembler says whether the animation clock
  changes anything the document shows (it reads `time`, a slider has a period, or it has a
  `@caption`, a `@duration` or audio), so a host that runs the assembler itself can hide the viewer's
  Time panel as `gsl serve` does. The compile response's `usesTime` now comes from it; the rule is
  unchanged.
- **Embedded viewer options for articles**: on a `gsl export` page opened with `?embed`, `&play` starts
  the animation clock as the page opens and `&play=hover` when the pointer first comes over it, its
  sound playing at once if the reader has already clicked on the page and otherwise joining at
  their first click or key (browsers start audio on nothing else); with `&embed`, a running clock
  pauses once less than half of the view is on screen and runs on when half is back;
  `&transport` puts a video's controls along the bottom of the view (play / pause, a scrubber, the
  time, and for a program with sound a speaker that turns it on or mutes it) and keeps the
  Parameters panel shut; `&renderScale=0.5` opens at that resolution and
  `&fullscreenScale=0.25` draws at that one while full screen, each one of the Render panel's.
- **Examples for the omega-core announcement**: `kepler_planet.gsl` (a lumpy moon on a Kepler orbit
  round Terrain Planet, its velocity and acceleration arrows read off `center.dtime`, the moon colored
  by how fast its distance from the planet changes), `sensitivity_map.gsl` (a pocketed, filleted
  connecting rod shaded by `link.d(centerDistance)`), `bolted_joint_transform.gsl` (an M6 joint placed
  by one `@transform`, through a stepped lid whose step face is a plane set by an `@direction`, into a
  tapped base) and `bearing_seat_k5.gsl` (a 6205 on a k5 seat colored by where its surface as made
  sits in the zone, with feed, nose radius, grinding, undercut and zinc plate on sliders, and the
  certify claims that prove or disprove the fit). `sphere_cube_torus.gsl` gains a point handle on the
  sphere and a transform handle on the torus. `kepler_orbit.gsl` is retired in favor of `kepler_planet.gsl`.
- **Streaming and zero-copy local asset resolution (`assembler/source`)**: Added optional
  `AssetOpener` (`OpenAsset`) and `LocalAssetResolver` (`LocalAssetPath`) interfaces, fallback
  helpers `source.OpenAsset` and `source.LocalAssetPath`, and sentinel `source.ErrAssetNotFound`
  so large `.stl`/`.step`/`.vdb` assets can stream or resolve directly to local paths without
  copying into heap `[]byte`. Deprecated `source.Manager.Asset` in favor of `AssetOpener.OpenAsset`
  (to be replaced in a future release). Eliminated heap allocations on `ErrPkgNotFound` /
  `ErrAssetNotFound` lookup misses across `internal/source` managers, added shadowing-aware
  `MultiSourceManager.LocalAssetPath`, and hardened `LocalManager` against path traversal and
  symlink escapes.
- **`gsl fix -texture` rewriter & graded spinodoid notes**: Added a default-enabled `texture` fixer
  to `cmd/fix` that migrates references and imports after splitting stdlib `"texture"` into
  `"pattern"` and `"material/texture"` (rewriting moved pattern symbols from `texture.*` to
  `pattern.*` while keeping `material/texture` symbols under `texture.*`), and added line-numbered
  manual migration notes in `gsl fix -stdlib` for graded spinodoid calls missing their trailing
  `box` argument.
- **45 more examples in `examples/`**: the documents omega-release's web application offered and
  this folder lacked (`glass_block_blends.gsl`, `gyroid_tpms.gsl`, `violin.gsl`, `water_waves.gsl`,
  the three `ai_*` documents and 23 `material_*` documents among them), under this folder's
  snake_case names. Their text is the copy in `internal/testdata/example/`; `material/brick.gsl`,
  `material/concrete.gsl` and `material/debug/no_displacement.gsl` take the larger `@scene` that
  omega-release gave them so the scene holds all their geometry. omega-release then needs no
  examples of its own.
- **`gsl fix -operators` rewriter**: Added a default-enabled `operators` fixer to `cmd/fix` that
  rewrites legacy `neg(...)`, `add(...)`, `sub(...)`, `mul(...)`, `div(...)`, and `mod(...)` calls
  to unary `-` and infix `+`, `-`, `*`, `/`, `%` with operator-precedence and associativity-preserving
  parenthesization.
- **`mdc-repair` as default mesher**: Made `mdc-repair` (Manifold Dual Contouring with fold repair
  against the field) the default meshing algorithm across `gsl compile`, `gsl eval`, and the viewer
  Export panel.
- **Server-side Manifold mesh booleans**: Composed multi-body mesh plans server-side using Manifold
  CSG booleans, with static Manifold linking in the Python wheel.
- **Omega tape export (protobuf & JSON)**: Added Export panel support for saving compiled omega
  tapes as binary protobuf or JSON. `/api/tape` takes `"format": "json"` for the same tape as indented
  protojson with zero fields written (an unknown format is refused), and a format that meshes nothing
  hides the Detail, Mesher and Clean rows.
- **Vector-over-list broadcast & single-list `min`/`max`**: Supported broadcasting a vector over a
  list of vectors of the same width, and single-list `min(list)` / `max(list)` reductions.
- **GSL diagnostic improvements**: Added did-you-mean suggestions with inline documentation,
  reserved-name call replacements, `remap` point checks, and inline `@range` error diagnostics.
- **Meshes with their coats on (`--coatings`, `--relief`)**: `gsl compile -t stl|3mf|glb --coatings --relief`,
  `gsl eval`'s mesh op (`"coatings"`, `"relief"`), the server's mesh request (`coatings`, `relief`), the
  viewer's Export panel (Coatings and Relief, for the server meshers) and `mesh.WithDisplacement`
  mesh each surface moved by its materials' coatings (the film a coat stands proud by, its build,
  which is size) and by their relief (the marks on it, which are texture), as the CPU
  renderer draws them. Coats laid inside a return move by their layered distance; a return whose
  own material has a height moves as a whole. A box worked out for the part (its `.box`,
  `--bbox auto`, its `@scene`) is grown 3 mm for them, since those boxes hold the field as built;
  a box named outright is meshed as given, and the Export panel grows the box it measures by the
  same 3 mm. Off, the default, the mesh is byte for byte what it was.
  A 20 mm cube with a 0.1 mm build meshes to 8241.94 mm³ against 8241.89 exact. Relief finer than a
  cell is not resolved, and on noisy relief (a wood's pores) `mdc` can throw vertices off the
  surface; `marching-cubes` stays on it. `displacementDrawn()` follows the relief flag.
- **Section view Coatings and Relief toggles**: the viewer's Section panel draws its field with each
  surface moved by its materials' coatings (builds) and relief (`gsl_sectionShape`), off by default, so the
  section shows the field as built as it always has. `buildScale()` has its own WGSL var, and
  `gsl_sdShapeDisplaced` takes a relief scale and a build scale (the march passes its knob to both,
  so nothing drawn changes); `gsl_heights` reads each return's volume row once and returns its
  height and build. Sixteen WGSL goldens change in text (0.5 to 3.6%), none in which programs get
  the per-return composite.
- **Section view Color option, and a clipped section**: the Section panel's controls are reordered
  (Direction, Offset, Model, then Color, Coatings and Relief, then the contour controls), and Color
  shows the cut faces in each shape's color field (decoded from sRGB, as shading decodes it) in
  place of the contours, which it takes out of play. While the section is open the viewer's field
  is clipped at the plane (sdShape wraps the compiled field, renamed gsl_sdShapeUnclipped), so
  nothing is drawn in front of the section and what lies behind it shows whole. The Model opacity
  slider is gone; the slider that was Section, the opacity of the section's background over the
  model behind it, is now labelled Model.
- **Field queries at a condition (`Evaluator.SetCondition`, `gsl eval`'s `"condition"`)**: `as-built`
  (the default, the field as the document builds it, exactly as before), `nominal` (each surface
  moved out by its materials' builds) and `as-made` (by their builds and their relief, as the CPU
  renderer draws them). Eval, Extremum, Certify (with its parameters and over the sliders), Bounds,
  Enclose, Volume, SurfacePoint and Mesh read it; Mesh takes it as its Coatings and Relief flags.
  Render, describe and shader do not, and `gsl eval` refuses it on them. `max-material` is the
  builds with each relief at its peaks (the same surface as `nominal` until builds have spreads);
  `min-material` is refused as a field: a least-material claim shifts its band by the surface's
  `material.reliefDepth`. A claim
  moves only the shapes inside it: `max(rMax - r, seat)` moves `seat`, so a tolerance claim no
  longer writes the displacement by hand. `convert.ToSurfaceTrees` builds every query's field at a
  condition.
- **Working tolerances (`x.tolerance`, `tolerance.limits`, `tolerance.symmetric`)**: a scalar a part is
  made from carries the offsets its value may take, `zinc.tolerance = tolerance.limits(-0.0015, 0.0015);`,
  constant or varying over the part, and reads them back as `zinc.tolerance`. `eval`'s
  `CertifyOverTolerances` and `gsl eval`'s certify `"overTolerances"` prove a claim for every value
  each toleranced declaration takes between its limits, and a disproof names each one's failing share
  of its tolerance. The parse error for an unknown property lists `tolerance` among those that may be
  assigned. A value that declares no tolerance reads its own, propagated to first order from the
  document's working tolerances: `(boreR - zinc).tolerance` is the two combined, and a shape's is a
  field, its range at each point (on a plated bore, the boring's and the zinc's on the bore, the
  zinc's alone outside). Read in a `gsl eval` query, it counts the coats at the request's condition.
- **Viewer: parts at their most or least material**: for a document with working tolerances, the
  Render panel's Detail section draws each part at its most material, nominal, or least material,
  each surface moved by its own propagated tolerance (`Program.ToleranceReturns`, the WGSL
  `gsl_toleranceField`), with an Exaggerate slider (x1 to x1000) so micrometre tolerances read at a
  glance; the Section panel's Band shades where each surface may lie, at least a pixel wide. Documents
  without tolerances compile as before.
- **Requirements as claims (`tolerance.mostMaterialClaim`, `leastMaterialClaim`, `shaftBand`,
  `holeBand`, `gradientClaim`)**: the two claims that a surface lies in a band about a reference field,
  for certify to prove with a measurement slack (over the working tolerances, for every value), ISO 286
  zones as bands about a cylinder's radial field, and a check that the reference has unit gradient
  where the band is read.
- **Relief depth (`material.reliefDepth`, `material.withReliefDepth`)**: a material declares how far
  its relief reaches below its peaks, in row 0's fourth component (until now reserved, 0 for every
  record that sets none). Relief is measured down from the peaks, so the depth is its whole
  envelope. `machined`'s groove finishes declare the tool nose's exact groove depth,
  `r - sqrt(r^2 - f^2 / 4)`, on the finish and its stand-in, and `coating.levelled` the coat's own
  depth plus the share of the depth beneath that it keeps.
- **A fidget device for the lit render**: `LitOptions.Device` is `"trace"` (the sphere tracer, the default) or
  `"fidget"`, fidget's CPU voxel render of each return, merged nearest first, with fidget's ambient occlusion,
  as the viewer's Fidget device draws in the browser. Colours, materials, glass and lighting are the same
  for both. `gsl compile -t png --device fidget` and `/api/render-lit`'s `device` field ask for it.
- **`list(n)` and `list(n, fn)`**: the list `[0, 1, ..., n - 1]`, or `[fn(0), ..., fn(n - 1)]`, with n known when
  the document compiles; a function whose parameter sets a list's length is specialized for each constant
  its calls pass.
- **Matrices of any size**: `matrix.transpose`, `identity(n)`, `determinant` and `inverse` take any size
  (`determinant` and `inverse` pivot, so a zero on the diagonal works), and a matrix that varies at run
  time unrolls them. The sized names (`transpose2/3/4`, `identity3/4`, `determinant2/3/4`, `inverse2/3/4`)
  and `matrix.scale` (now `multiplyScalar`) are deprecated; `gsl fix -stdlib` rewrites them.
- **Lattices take a boolean**: every beam lattice that joins struts has a `combine` form that blends every
  junction. `foam.kelvin` and `foam.rhombicDodecahedral` are the Voronoi foams, the duals of `beam.bcc`
  and `beam.octet`, and each lattice's docs name its dual. `lattice.bcc` is deprecated for
  `beam.bcc(cellSize, combine) - beamRadius`, which `gsl fix -stdlib` writes.
- **Go options are all `With…`**: `assembler.WithSourcePaths`, `WithParser`, `WithExtractUI` and the rest,
  `mesh.WithMeshOracles`, `tape.WithBbox`, `wgsl.WithStandalone`; the bare names are deprecated for a
  release. `eval.RenderLitSized`, `RenderLitSizedView` and `RenderLitSizedViewRadiance` are deprecated for
  `RenderLit(prog, view.Options(width, height, extent, time))`.
- **Shapes and booleans**: `torus(center, ...)` and `octahedron(center, size)`; every difference takes a list
  `[target, tool, ...]` and has an operator form, as unions and intersections do.
- Crank counterweights: `shaft.web` takes `shaft.counterweight(swingR, balance, pinDia, pinLen)` as a
  seventh argument, adding a sector opposite the pin in the web's own planes. Its span is solved so
  that its first moment about the axis is `balance` times that of the throw's pin side (this web's
  hull and half the pin), a ratio of moments of one material, so it needs no density and stays
  balanced as the throw, pin and web sliders move. A `balance` of 1 balances the throw statically,
  whatever the webs' thicknesses, and its couple too when the webs' centre planes stand equally far
  from the pin's. The span stops at half a circle when the swing radius cannot reach `balance`;
  `shaft.minSwingRadius(mainR, pinR, offset, from, to, balance, pinDia, pinLen)` gives the smallest
  radius that can. Exact outside, and the body's box holds the swing radius. The six-argument `web`
  is unchanged. `examples/shaft/crank.gsl` now counterweights its webs, with `balance` and `margin`
  sliders.
- The viewer's hosts export `saves`: a host that keeps no documents sets it false and the page
  hides Save As. `host.js` sets it true and `host-static.js` false, so `gsl serve`, `gsl viewer`
  and `gsl export` are unchanged (an exported page already hid Save As).
- The viewer can mesh in the browser again, for a host that feeds it. `examples/viewer/mesh/` holds
  marching cubes on a WebGPU compute device, dual contouring of a tape with fidget-wasm, the
  Manifold booleans and the 3MF writer. A host says what it answers with three flags beside
  `editable`: `serverMeshing` (the Server meshers), `meshPlans` (`exportPlan()` slices a document
  into an export plan, for Browser MC) and `bodyTapes` (`tape()` answers one return's tape over
  its own box, for Browser DC). `main.js` loads the meshers only for a host with one of the last
  two, so a page `gsl export` wrote loads none of them. `gsl serve` sets neither yet: its page
  still offers the Server meshers alone.
- The viewer shows the Omega mark at the left of its top bar and uses it as the page's icon
  (`examples/viewer/favicon.svg`).
- The viewer draws spinodoid documents when its host bakes their tables. It sends the hash of the
  spinodoid texture it holds with each compile (`spinodoidHash`), takes the texture from the
  compile answer's `spinodoidBinding` (`{ hash, dims, texelsB64 }`) and binds it as `spinodoidTex`.
- The viewer's hosts export `attach(page)`, which `main.js` calls once the panels are up with
  `{ getSource, setSource, compile }`: the document's source, a way to replace it and the compile
  path. A host that takes `host.js`'s place can add its own panels to the page without changing
  `main.js`. `host.js` and `host-static.js` add nothing, so `gsl serve`, `gsl viewer` and
  `gsl export` are unchanged.
- A viewer host can give an error in the editor its own quick fixes: the page passed to `attach`
  has `setErrorActions(fn)`, where `fn` maps the error's text to `[{ name, apply }]`, shown as
  links in the error's tooltip. No host here sets any.
- Emitted `program.SeverityWarning` deprecation diagnostics in `parser/internal/parser2` for
  functional `not(...)`, `and(...)`, and `or(...)` calls advising `!x`, `&&`, `||`, and `gsl fix`,
  and added a 2-argument `atan(y, x)` hint when reserved `atan2` is referenced.
- Added the `logical` fixer to `gsl fix` (`cmd/fix/internal/fix/logical.go`) to rewrite legacy
  `not(...)`, `and(...)`, and `or(...)` calls to `!`, `&&`, and `||` with precedence-preserving
  parenthesization.
- Migrated GSL compiler architecture, language specification/migration, golden verification, and
  stdlib tolerance-table documentation from `omega-release/doc/` into `doc/`, synced
  `doc/gsl_lang_spec_future.md`, extracted `doc/roadmap.md` from `README.md`, and documented Go
  SDK consumption (`go get` + `tool/ensure-native-libs.sh`) in `README.md`.
- Emitted a `program.SeverityWarning` diagnostic in `parser/internal/parser2` when unnecessary
  `import . "omega"` statements are parsed, advising that `builtin` is implicitly imported, and
  added the `omegaimport` fixer to `gsl fix` (`cmd/fix`) to remove them automatically.
- Shared consumer-reusable native library provisioning (`tool/ensure-native-libs.sh` and reusable
  GitHub Actions workflow `.github/workflows/build-native-libs.yml`): detects host OS/arch,
  downloads and SHA256-verifies prebuilt `librender` and `libmanifold_glue` release tarballs when
  available, and falls back to `tool/build-fidget.sh --no-prompt` when offline, uncached, pinned
  to an untagged commit, or invoked with `--force-build`.
- Stand-ins anywhere: `name.simple = proxy` now works on any named shape anywhere in an expression
  (including intersections and remaps), not only top-level parts, and measures switch size at the
  point drawn (`gsl_featurePixel`) rather than at the eye's distance to the part's box. When paired
  with `name.featureSize = size`, the stand-in switches at `size` (using `builtin.simplified`'s
  5-argument form) even on unbounded shapes or inside library helpers; `gears.gearProfile` and
  `thread.basicForm`/`sinForm` use `.simple` + `.featureSize` so gear teeth and threads switch to
  their pitch cylinder in a single pass.
- Feature pruning: `name.featureSize = size` (mm) marks a value as a geometric feature that the viewer drops
  once it is too small to see, even when its part is large: a hole closes, a bump goes. The size is measured
  against the pixel at the point, from the camera, so it holds inside any rigid placement, and the feature
  fades across the Detail slider's band, as a part does, and is not evaluated once gone. A size of 0 takes
  the smallest extent of the value's box. A feature may stand only in a union or as what a difference takes
  away (`pruneBelow(field, size)` in `builtin`). Gear teeth (`gears.gearProfile`, so every gear and
  `shaft.gear`) give way to the pitch cylinder; threads (`thread.male`, `female`, `maleSin`, `femaleSin`, so
  `shaft.thread`, the threaded fastener shanks and nuts, and `drill.tapThreaded`) give way to the cylinder at
  their pitch diameter, crests and roots each half a pitch; and `drill.hole` voids close, sized by their own
  field at the mouth. Drawn, a gear's and a thread's field is its profile's, as before. CPU evaluation,
  meshing and export are unchanged.
- Layered surfaces: a material's height now moves the shape that sets it, before the booleans that
  use it, by what the material adds over the one the shape inherits. Coats laid as new names over
  the shape they cover (`coat1 = part; coat1.material = coating.levelled(paint, partMat, build,
  underSize)`) stack on the part and on each other; a cut taken after them stays flat and shows
  each coat as a band over what it covers; paint laid over the cut covers it again. Lowered as
  `Program.DisplacedReturns` (`program.proto` field 14), which the viewer and the CPU lit renderer
  march; meshing and export keep the undisplaced returns. Example: `examples/material/coated_oak_stick.gsl`.
- `material.withBuild(m, thickness)`, `material.build(m)` and `material.relief(m)`: row 2's fourth
  component, reserved until now, is the part of a material's displacement that is film standing on
  the surface beneath, so a film's thickness and the marks on it are kept apart.
- `wood.prepWavelength(prep)`: how far apart a prepared surface's relief is (2 mm for a bandsaw),
  for a coat laid over the wood to take as `coating.levelled`'s `underSize`.
- `displacementScale()` builtin: how far the renderer is moving surfaces by their materials'
  heights where a distance is evaluated (the viewer's displacement knob in its march, 1 in the CPU
  lit renderer, 0 elsewhere).
- `gsl fix -stdlib`: migrates removed 2-argument and 4-argument thunk calls to `unionRoundExact` and
  `intersectRoundExact` into field-value calls with `radius = 0`, and prints manual migration
  suggestions for calls to removed `builtin` functions (`sweepLoft`, `sweepLoftScale`,
  `sweepLoftScaleSmooth`, `sweepLoftScaleSmoothSeparateCaps`, `bezierTubeDir`).
- `intersectChamferSetbacksSteps(field1, field2, setback1, setback2, steps)` and
  `intersectChamferAngleSteps(field1, field2, distance, angle, steps)` in builtin, with their union and
  difference counterparts: flat chamfers between faces that may be curved, the Steps tier of the chamfer family
  after `intersectChamfer` and the Normalized and Setbacks chamfers, which are exact only where both faces are
  straight in section. For each point, exact round's Newton steps find the nearest point of the edge and the
  faces' normals there; in the plane normal to the edge the chamfer is the straight line through the point of
  face 1 at the first distance from the edge and the point of face 2 at the second (each a straight-line
  distance, found by Newton steps on the face), or from face 1's point at the angle until it meets face 2. Flat
  on a ball as on a plane, as a boundary-representation chamfer is. A sixth argument, `seed`, starts the steps
  elsewhere than p, to select one edge where the faces meet in several. Where the steps miss the edge, or the
  frame degenerates far from it, there is no chamfer and the field stays finite. On brep-bench's 27 chamfer
  cases with a ball face, they meet the grade in 26 at about 30 times the time of a hand-placed cone.
- `intersectRoundExact(field1, field2, radius)` and `unionRoundExact(field1, field2, radius)` in builtin: exact
  rolling-ball rounds for curved faces. They find the seam's point nearest p by four Newton steps (each moves to
  both fields' tangent planes, then slides along the seam to the foot of p) and judge whether p is nearest the
  seam at the point they reach: three steps are right to 1e-6 mm where the seam is a circle, five where it is
  not, where the one-step form is off by up to 0.14 mm on a sphere and a plane rounded by 2.
  `intersectRoundExactSteps(field1, field2, radius, steps)` and `unionRoundExactSteps(...)` take the step count;
  steps not taken are dropped at compile time, so pass it as a constant. Each step evaluates both fields again,
  and fillet/ball-and-post meshes in about 17 to 25 times the CPU of the one-step form.
  `intersectRoundExact(field1, field2, field3, radius)`, `unionRoundExact(field1, field2, field3, radius)` and
  their `Steps` forms round three fields: each edge as the two-field form does, and the corner with the patch
  of the ball touching all three faces, found by Newton steps on the three fields at once; right to 1e-6 mm at
  a box's corner, a pyramid's and a ball cut by two planes. `intersectRoundExact(fields, radius)`,
  `unionRoundExact(fields, radius)` and their `Steps` forms round a list of fields: the largest of every pair's
  edge distance and every three's corner distance, which is exact where the intersection is convex, at any
  number of faces to a corner, among them the apex of fillet/rectangular-pyramid-all-edges, where four faces
  meet and no ball touches all four. `.dp` cannot follow a field through `map`'s functions, so the list forms
  take their gradients by central differences (`differenceGradient`); for three fields they cost about eight
  times the three-field forms, N fields need N(N-1)/2 edges and N(N-1)(N-2)/6 corners, and Fidget's JIT
  cannot build eight. A seam or corner point is accepted only where the fields vanish at it and the faces
  make an edge (normals more than about 0.6 degrees from parallel) or a corner (normals not near coplanar).
  `intersectRoundExact(radius)`, `intersectRoundExactSteps(radius, steps)` and their union duals bind the
  radius and return the operator, to hand a primitive that blends two fields, as `extrude` does.
  `edgeDistance`, `cornerDistance`, `intersectDistance` and their `Differenced` forms, `edgeProject`,
  `edgeNewtonStep`, `cornerNewtonStep` and the `...From` and `...Verdict` arithmetic they share are their
  parts. `examples/blends/ball_and_post.gsl` shows them.
- Exact distances to conics and quadrics in builtin: `ellipseXY(center, radii)`, `parabolaXY(vertex, focalLength)`,
  `hyperbolaXY(center, semiAxes)`, `ellipsoid(center, radii)` and `paraboloid(vertex, focalLength)`, and under them
  `quadricDistance(q, m, b, c, steps)` for any quadric Σ m_i x_i² + 2 Σ b_i x_i + c = 0 in its own frame. The nearest
  point is x(t) = (q - t·b) / (1 + t·m) for one Lagrange multiplier t, the single root of a function that decreases
  strictly over a known interval for every conic and quadric alike; twelve Newton steps from t = 0, each kept within
  the interval, find it, and on an axis of symmetry, where the nearest points are a ring or a pair and the root is at
  the interval's end, the closed form there gives the distance. No step branches on the point. Against brute force
  they are within 2.6e-6 near the surface and 7.5e-6 of the distance far from it, on the axes too.
- A `draft` package: faces tapered from a hinge curve by an angle to a pull direction.
  `draft.horizontalCurve(horizontal, vertical, angle)` is the surface through a curve in a plane normal to the
  pull, `horizontal·cos(angle) + vertical·sin(angle)`, from the signed distance to the curve within planes
  normal to the pull and the height above the curve's plane; the section at height h is the profile offset
  inward by h·tan(angle), with unit gradient. `draft.point(center, pull, angle)` is the cone with its apex at a
  point. A profile with sharp corners is given as the max or min of its sides' half-planes, so that its
  corners stay sharp as draft keeps them.
- `nested(fields)` combines exact fields whose surfaces do not cross, each wound with its solid on the negative
  side (counterclockwise outlines and islands, clockwise holes), into one exact distance in any order: an outline
  with holes in a single profile, or a 3D solid with a void.
- Corners per vertex on `profileXY`: `profileXY(points, curvatures, corners)` and
  `profileXY(points, curvatures, corners, blend)`, with `cornerSharp()`, `cornerFillet(radius)`,
  `cornerChamfer(setback)`, `cornerBlend()` and `everyCorner(points, corner)`. Fillets and chamfers are edges of
  the loop, so the distance stays exact, and are clamped to fit; `cornerBlend()` applies any edge-blend operator
  (`intersectRound(r)`, `intersectChamfer(d)`, …) at that vertex. Corners between two straight edges.
- `revolve(profile, axisPoint, axisDirection, angle)`, a partial revolve with flat caps, exact; `.u` is the angle
  and `.v` the profile's `.u`.
- `sweep(section, path)` sweeps a 2D section along a closed planar path, any exact 2D field: exact while the
  section stays inside the path's tube, never more than the distance anywhere. `.u` runs along the path and `.v`
  round the section.
- `openProfileXY(points)` and `openProfileXY(points, curvatures)`, an open chain of lines and arcs whose ends carry
  on as rays along their tangents: the exact signed distance to that extended chain, positive to the right of
  travel. `.u` runs along the chain.
- `sweepOpen(section, points)` and `sweepOpen(section, points, curvatures)` sweep a section along an open chain,
  capped flat at both ends: exact beside the chain and over the caps; beyond a cap where another part of the sweep
  is nearer, the distance reads that cap's and is too large, though its sign stays right.
- Quadratic Bezier edges: `edgeLine()`, `edgeArc(curvature)` and `edgeBezier(control)` name each edge of
  `profileEdgesXY(points, edges)`, `openProfileEdgesXY(points, edges)` and
  `sweepOpenEdges(section, points, edges)`, so lines, arcs and Beziers mix in one profile, still exact;
  `.u` is the arc length along a curve. Each edge computes only its own kind's step on the GPU (by `choose`);
  for lines and arcs alone `profileXY` is still the faster form.
- **`gsl skill` reads in tiers, looks names up and searches**: the index carries `builtin` in brief, one line per
  function with its forms and the first sentence of its doc, so a document can be written from the index alone;
  the specialist built-ins are four groups read on request (`gsl skill builtin/mesh`, `builtin/topology`,
  `builtin/noise`, `builtin/render`), and `--all` still prints every built-in and the reserved words.
  `gsl skill NAME` takes a package by path or prefix, a group, a built-in (`length`), `prefix.member`
  (`transform.rotate`) or a bare member (`unionRound`), and exits 2 for an unknown name; `gsl skill --grep TEXT`
  searches names and docs, ignoring case, and exits 1 when nothing matches. Full package docs group a name's
  forms under one entry. `gsl serve` serves the same text at `/docs/skill`, `/docs/skill/NAME`,
  `/docs/skill?member=NAME` and `/docs/skill?grep=TEXT`. The index now ends with the common pitfalls, documents
  `@spline`, `@material` and `@finish`, and no longer lists the `ui*` built-ins the annotations compile to; the
  repository's agent skill is named `gsl`.
- **`gsl eval`'s `render` takes the lit renderer's whole setup, and returns its buffers**: in place of `views` a
  render can name a `camera` (`{pos, right, up, fwd, tanFov, ortho}`, world Z-up; with `ortho`, `tanFov` is the
  half-size in mm; it needs `extent`), and it takes a `device` (`trace` or `fidget`, as
  `gsl compile -t png --device`), `colors`, `noMaterials`, an `environment` (`Viewer`, `Softbox`, `Overcast`,
  `Horizon`) turned `environmentTurn` degrees, and `glassSamples`. `buffers` (any of `depth`, `body`, `glass`,
  `rgb`, `radiance`) come from the same render, written beside the PNG as raw little-endian files
  (`cut.depth.raw`, `cut.2.depth.raw` for the second view), rows from the top and 0 where nothing is hit; the
  response lists each one's view, name, path, format, components and size, and the body index of each return. A
  camera with `views`, a camera without `extent`, an unknown or repeated buffer and a negative `glassSamples` are
  refused. In Go, `Evaluator.RenderPanels(ctx, manifest, code, defs, expr, panels []LitOptions)` renders whole
  `LitOptions` per panel, and `Evaluator.RenderPanelsWithLinear` also returns each panel's `LitLinear`.
- **The Python client speaks `gsl eval` as it is now**: `omega_core`'s `Document` takes `condition=` (`as-built`,
  `nominal`, `as-made`, `max-material`) on `eval`, `extremum`, `certify`, `bounds`, `surface`, `volume` and
  `mesh`, and `certify(over_tolerances=)` and `mesh(coatings=, relief=)`; `omega_core.skill(grep=)` searches,
  returning `""` when nothing matches. `render(...)` takes `camera`, `device`, `colors`, `materials` (`False`
  draws without them), `environment`, `environment_turn`, `glass_samples` and `buffers`, and its `views`
  defaults to `None`, the iso view, so a camera with any `views` is refused. `omega_core.Camera` (`eye`,
  `right`, `up`, `forward`, `tan_fov`, `ortho`) comes from `Camera.look_at(eye, target, up=, fov=, aspect=,
  half_height=None)`, orthographic with `half_height`. `Picture.buffers` (each a `RenderBuffer`, whose `read()`
  needs no numpy and whose `dtype` suits `numpy.fromfile`) are the files written, and `Picture.bodies` maps each
  index the body buffer holds to its body's name. `Bounds.evals`, `Picture.bytes` and `Mesh.bytes` are no longer
  dropped. With default arguments the client sends the requests it did. `skill()` passes its flags before the
  names, so `skill("wood", everything=True)` reports the conflict instead of "unknown name --all".
- **A lit render reports its progress (`LitOptions.Progress`)**: `Progress func(share float64)` is called from the
  rendering goroutine with the share done in [0, 1], never going back and ending at 1; it is an estimate, not a
  time left, and must be quick. A render through the viewer's march (`ViewerMarch`, as the CPU device draws)
  reports along the way; any other reports 1 when done. The image is unchanged.
- **`choose(condition, onTrue, onFalse)`**: in GSL it is `condition ? onTrue : onFalse`, so CPU and interval
  evaluation are unchanged, but the WGSL writes it as a branch that evaluates only the side taken, where a
  ternary's `select` computes both. Use it where the condition is the same at every point (a constant, a
  slider, a kind handed to a function); where it varies, both sides may run, as a ternary's do. A constant or
  vector condition stays a select.
- **Music from `time` (`synth`, `synth/seq`, `synth/drum`, `synth/fm`)**: a library for the `audio(L, R)` return
  in which every sound is a closed-form function of `time`, with no state, delay lines or IIR filters. `synth`
  has band-limited additive oscillators (saw, square, triangle, modal), filters applied as a gain per partial
  (so a sweep is exact and click-free), envelopes, glide, vibrato, white noise, pan, softclip and echo;
  `synth/seq` a swung clock and patterns as step lists, two voices a track, choke, sections and humanize;
  `synth/drum` kick, snare, clap, hats, cymbal, toms, rim and cowbell; `synth/fm` six-operator FM with the 32
  DX7 algorithms, four-rate/four-level envelopes, feedback, an LFO and original patches (no Yamaha ROM data). The
  viewer's Export panel has an Audio (.wav) format, rendered from time 0 at the current slider values, and
  `examples/audio/drum_machine.gsl` plays a two-bar groove with shapes moving to it.
- **Two more examples**: `math/koch_snowflake.gsl`, a Koch snowflake with exact signed distance inside and out,
  made by folding space onto one edge and subdividing it six times by folds (after Matt Keeter's snowflake post),
  and `color/hedgehog.gsl`, quills grown from a UV chart of the back in three offset cellular layers, banded and
  lightened toward the belly.

### Changed

- **Point parameters are named for what they locate**: a sphere or a box has a `center`, an axis or a
  plane an `origin`, a cone a `vertex`. `axis`, `axisX/Y/Z`, `axisAngle`, `axisDistance`,
  `axisCylindrical`, `cylinder` and `cylinderX/Y/Z` take `origin` (was `center`); `plane`, `joint.planar`,
  `planarFace`, `prismatic`, `slide`, `domain.axisAt` and `drill.axisAt` take `origin` (was `point`);
  `cone` and `draft.point` take `vertex` (were `origin` and `center`); `revolve` takes `axisOrigin` (was
  `axisPoint`). Arguments are positional, so no call changes; signatures in the library pages and in
  "did you mean" messages show the new names.
- **`gsl fix -stdlib` rewrites the renamed functions**: `domain.pattern*` to `domain.repeat*`,
  `domain.remapCylindrical` to `unrollCylinderZ`, `noise.gradient4`, `gradientBump4` and
  `gradient4LipschitzBound` to `gradientTime*`, and `openProfileXY` / `openProfileEdgesXY` to
  `profileOpenXY` / `profileOpenEdgesXY`. Not rewritten, and left to the warning at the call:
  `domain.checker` / `checkerXY` (now in `pattern`), the deprecated rotations and the Euler-angle
  functions, whose replacements depend on how they are used.
- **The viewer's library pages show only their own package**: every page under Help ▸ Libraries
  opened with the same preface (call the library's functions, how standard packages are
  auto-imported, how to import a custom library). It is now its own Overview page, first in the
  Libraries menu.
- **Assembly lifts out what a function computes from constants**: a function that reads `p` and
  is called more than once stays a function in the shader, so what it works out from its
  parameters alone (a catalog lookup, a thread's pitch, a cone's sine and cosine) ran at every
  sample even where each call passes constants. A new pass gives each such call a copy of the
  function that is handed those values, folded to numbers at the call. The field is the same; the
  shader is faster where library parts look their sizes up (an M4 Max, 67 M field evaluations: a
  22-part gearbox 363 ms to 124 ms, `fastener_cosmetics` 63 ms to 14 ms) and no slower elsewhere.
  It is on by default; `assembler.WithDisableParameterLift()` turns it off.
- **Render image is the Export panel's Image (PNG)**: the Render panel's Render image button and
  its size buttons move to the Export panel as a format; choosing it shows the 1×, 2× and 4× size
  row, and while it traces the Export button shows its progress and cancels it. A page `gsl export`
  wrote, which meshes nothing, now has the Export panel with Image (PNG) alone. Coatings and Relief
  are hidden with the other meshing rows when the format is not meshed.
- **Image (PNG) is faster**: a 1× image of a view Progressive has finished is that sum, read back
  at once instead of traced again; a 2× or 4× image takes 1024 / scale² samples a pixel, so it
  costs about what 1× does; and a pixel stops sampling once the standard error of its luminance is
  within 1% of its mean (after at least 64 samples), a tile ending when all its pixels have. On
  the gears example at 736 × 401, 1× went from 38 s to 31 s and 2× from about 150 s to 26 s; on
  the brick, 1× went from 33 s to 12 s, with the error against a 4096-sample reference rising
  from 0.25 to 0.5 of an 8-bit level.
- **The viewer's address names the open document**: choosing an example sets `?file=` and adds a
  history entry, so Back and Forward step between documents and a reload or a copied link opens the
  same one. A `.gsl` file dropped anywhere on the page opens as the document under its own name;
  a dropped folder, or several files at once, also lists its `.gsl` files (two folders deep, as
  the examples are) above the examples in the dropdown and opens the first. Nothing dropped is
  saved, and its history entry keeps its source for Back and Forward. Save As moves the address to
  the saved name.
- **Examples sorted again**: `noise/` is now `color/` (`gradient.gsl` is `gradient_noise.gsl`,
  `color.gsl` is `color_test.gsl`), and `sphere_cube_torus.gsl` joins it; the other `sphere/`
  documents (`box`, `function`, `sphere`) and `assemblies/cpu_fan_assembly`, `violin` and
  `printer_gantry` are removed. The top-level documents move into folders: `proof/bearing_seat_k5`,
  `mechanical/bolted_joint_transform`, `motion/kepler_planet`, `math/sensitivity_map` and
  `text/glyphs` (was `text_glyphs`).
- **The viewer builds a program's pipelines without stalling the browser**: the first time a pass
  is drawn after a compile, its pipeline is built with `renderer.compileAsync`
  (`createRenderPipelineAsync`) and the pass waits for it, showing what it last drew. Built
  synchronously on first draw, a large program's uncached shader compile held the browser's GPU
  process for seconds, and every page stopped drawing: 2.4 s for the motorcycle gearbox and 1.5 s
  for the casting demo in Chrome, now at most about 0.1 s. Captures still draw at once.

- **The example fixtures declare their scene with `@scene`**: `gsl fix` was run over
  `internal/testdata/example/` and the three `gallery_*.gsl` documents in
  `backend/wgsl/internal/codegen/testdata/`, replacing their legacy `// Scene Size:` and
  `// Scene Grid:` comments (the only thing it changed). Where two comment lines became one
  directive, the lines below moved up by one, and 21 goldens in
  `backend/wgsl/internal/codegen/testdata/example/` follow: a generated parameter name carries its
  source line (`gsl_param_7_28` is now `gsl_param_6_28`), and nothing else in them changed.
- **Aligned non-Go directory layout (`internal/rust/`, `third_party/fidget/`, `third_party/cpp/`)**:
  Consolidated all 9 internal Rust crates (`render`, `manifold_glue`, `tape-core`, `tape-py`,
  `wgpu-gbuf`, `gpu-eval`, `wgpu-render`, `wasm`, `wgpu-web`) under `internal/rust/`, moved the
  vendored `Gradient-Control-Laboratories/fidget` fork (preserving upstream layout) to
  `third_party/fidget/`, unified all 6 C++ submodules (`blosc`, `imath`, `manifold`, `openvdb`,
  `tbb`, `zlib`) under `third_party/cpp/`, and added strict absolute-path `OMEGA_CPP_DEPS_DIR` and
  `OMEGA_TAPE_PROTO` environment overrides in `build.rs` for offline downstream builds.
- **Process and coat reliefs are measured down from their peaks**: `sheet.checkerPlateSteel` and
  `stuccoEmbossedAluminum`, `coating.powderCoat`, `wrinkleCoat`, `sandCoat`, `hammertone` and
  `chippedPaint`, `cast.sandCast`, `printed.fdm`, `resin` and `powderBed`, and `molded.leatherGrain`
  and `rubberGrip` now draw the surface at their peaks, the relief below it, so each surface (and
  its stand-in) sits lower by the relief's former peak: 1.2 mm for the checker plate's lugs,
  0.107 L for an FDM wall, 3.1 / GFN for a sand casting (its mean profile peak, Rpm, as a
  profilometer measures it). Each declares its relief depth. Bulk and collection materials keep
  their reliefs; see the track's datum audit.
- **Finishes keep their relief under threads and shafts**: `shaft.body` and `fastener.maleFinish` /
  `femaleFinish` add the thread or knurl heights onto the finish's relief instead of replacing it,
  so a turned finish keeps its grooves and a finish with a build keeps it as film.
- **A layer's build and its relief are moved apart (`buildScale`, `displacementScale`)**: a coat's
  displaced distance is now `under - buildScale() * build - displacementScale() * relief`, where it
  was `under - displacementScale() * height`. A build is size and a relief is texture, so the export
  and section flags and the evaluation conditions of the Unified Surface Model track can move one
  without the other. `buildScale()` is new; `displacementScale()` now scales relief only. Both are
  the displacement knob in the viewer, 1 in the CPU renderer and 0 elsewhere, so nothing drawn
  changes. Reads at a surface point pack four to a remap, so a coat's height and build share one and
  the march evaluates as many remaps as before; the *Material - Layered Paint* and
  *Material - Machined* WGSL goldens change in text only.
- The viewer's bundled libraries moved from `examples/viewer/vendor/` to `examples/viewer/lib/`
  (three.js, CodeMirror, Manifold, and the fidget bundles `tool/build-fidget.sh --wasm-out` writes).
  Go leaves every `vendor/` directory out of a module, so a project that takes the viewer from the
  omega-core module got it without them. Build the browser Fidget bundle with
  `--wasm-out examples/viewer/lib`.
- Gear teeth and threads keep their detail longer when zooming out: their `featureSize` is four
  times what it was for gears (`4 * pi * m / 2` for `gears.gearProfile`, so every gear and
  `shaft.gear`) and eight times for threads (`8 * P / 2` for `thread.basicForm` and `sinForm`, so
  every thread and `shaft.thread`). A tooth now gives way to the pitch cylinder at a quarter of the
  screen size it did, and a crest at an eighth, instead of reading as simple while still plainly
  visible.
- `intersectExponential` (and `unionExponential`, `differenceExponential`) blends with a log-sum-exp
  scale of `width / 2`, where it used `width / e`. As the exponent grows, `intersectLp(fields,
  width * p / 2, p)` converges to it: the exponential blend at a width is the infinite-exponent end
  of the Lp blends that are the round fillet of that width at p = 2. At the same width an
  exponential blend now rounds about 36% more.
- `coating.levelled` (and every coating laid over a base through it: `clearCoat`, `galvanized`, and
  the `powderCoat`, `wrinkleCoat`, `sandCoat` and `hammertone` overloads) adds the film's `build` to
  the base's build and levels only the base's relief, where it used to level the base's whole
  displacement and add no thickness. A coated surface is drawn `build` mm proud of the one beneath.
- Wood's finishes level a sawn surface's marks by their real spacing, `2 + 2 * noisiness` mm (2 mm
  for a bandsaw), where they used `1 + 3 * noisiness`; a topcoat over bandsawn wood keeps a little
  more of the saw's texture.
- A shape inside a return that sets a material with a height is displaced before the booleans that
  use it, where the return used to be displaced as a whole by its blended material: a face finish
  set on each face of a `max` moves that face, and a cut taken after a displaced material no longer
  moves the cut face. A return that is one shape with its own material, placed by moves or a
  stand-in, compiles exactly as before.
- `mechanical/shaft` segments evaluate their 2D section (gear profile, spline, thread, bevel teeth,
  taper, etc.) once and return all four capped/extended distances together as a `vec4` instead of
  being invoked four times per segment in `shaft.body` and `shaft.envelope`. This eliminates 4×
  section duplication at the source: `shaft_pinion` WGSL shrinks from 87 KB to 35 KB (−60%) and
  `shaft_hobbed` from 51 KB to 20 KB (−60%) with identical fields.
- `gears.gearProfile` now chamfers its tooth tips with `intersectChamferNormalized` (given the flank's
  and tip circle's normals at the edge) in place of `intersectChamfer`. The tip chamfer is now `kSmall`
  deep, measured from the edge to the bevel, about 1.7 to 1.8 times as deep as before at these obtuse
  edges (116 to 129 degrees through the material); the body, standoff and bore chamfers are unchanged.
  Callers compile without changes (no `gsl fix` is needed); callers needing the shallower tip chamfer
  can adjust `kSmall` on `gearProfile`. Gear and bevel-gear WGSL grows by 582 bytes.
- The box analysis folds `&&`, `||` and `!` of constants, so a select on them takes one branch: a shaft
  segment whose field branch has no guard of its own no longer leaves the shaft's box unbounded.
- `shaft.body` and `shaft.envelope` no longer bridge their first segment to nothing, which evaluated it
  twice for no effect: every shaft's WGSL is 1 to 22% smaller, its field unchanged.
- A colour or material built in a local with a stand-in or fine detail of its own (`t.simple`, `t.detail`)
  and set on a part inside a function (`s.color = t`) keeps them out of the function, as one returned from a
  function always did; before, the part's colour lost its stand-in and stayed textured with textures off.
- PNG renders frame a part too thin to be sampled inside beside a thick one (a threaded shaft's thread
  went missing without `--extent`).
- The fast chamfers' parameter is named `offset`, not `setback`, in builtin's `intersectChamfer`,
  `unionChamfer`, `differenceChamfer`, `intersectChamferEdges`, `intersectChamferVertices`, their union
  counterparts, and the `ChamferRound` and `ChamferBlend` families (`[edgeOffset, vertexOffset]` for the
  list forms). It is added to the two fields before dividing by sqrt2, so it is a setback along each face
  only at a square edge; `intersectChamferSetbacks` and `chamferDepthFromSetback` take true setbacks.
  Arguments are positional, so callers are unchanged.
- The viewer reaches its server through one module, `examples/viewer/host.js`; `host-static.js` answers the same
  calls from files beside the page, and takes its place in a page `gsl export` writes.
- A part's box declares what its corners repeat once, as a value before the part, instead of writing every copy
  out in the WGSL, where the viewer evaluates it per point to cull. The box is unchanged; parts whose boxes read
  profile bounds shrink most: `examples/profile/cylinder.gsl` from 190 KB of WGSL to 83 KB, about half its time
  per point on the GPU.
- The viewer's Render panel is regrouped. Resolution comes first, then At rest, Field of view, Depth of field,
  Render image and Frame rate, with two folded sections: Detail (the detail ladder, Pixel filter, and the Relief and
  Fine relief switches) and Advanced (Moving, Environment, Light rotation, and the Shadows, Occlusion and Back faces
  switches). A switch is a chip that wears the label of its state ("Shadows on", "Shadows off"). Occlusion, the loop
  Standard draws that marches the field out along each normal, has a chip of its own and no longer goes off with
  Shadows. The labels of the Render, Scene, Section and Export panels are as light as the Parameters panel's.
- The six `examples/` models that set slider limits with `.min`, `.max` and `.period` (blend, can, gyroid,
  hybrid_bracket, kinetic_sculpture, slider_mechanism) use `@range`, as `gsl fix -range` writes it. Their sliders and
  compiled shaders are unchanged. So are the example documents under `internal/testdata/example` and three codegen
  fixtures, whose WGSL goldens move only in their `gsl_param_<line>_<col>` names (every golden is identical with those
  names normalized), and the tests that used the properties only to declare a slider. Tests about the properties
  themselves keep them.
- The viewer's Materials panel writes `@range(min, max) <body><Param> = value;` for a preset's scalar parameters in place of
  the `.min`/`.max` lines, reads a variable's limits from its `@range` (or from `.min`/`.max` in an older document),
  and prunes either shape. A document already on `@range` used to have its limits read as the catalog's defaults the
  next time the panel adjusted it.
- `profileXY` fills its three distance pools in one pass instead of three, with the same values: 2.6 to 11 times
  faster on the GPU across the profile examples.
- A profile's box is exact: the union of its edges' own boxes, an arc's extremes where they lie on it and a
  Bezier's extremum along each axis, for `profileXY` with arcs, its corner forms (the loop's box without the
  corners, which holds every fillet) and `profileEdgesXY`; it was the points' box grown by the most an edge can
  bulge, 28 mm loose a side on an L with arcs. `sweepOpen` and `sweepOpenEdges` grow their chain's exact box.
- **Meshing with no box takes the returned value's box**: given one file and no `--bbox`, `gsl compile -t
  stl|3mf|glb` and `gsl eval`'s mesh op mesh the box the returned value declares (`name.box = [lo, hi]`, as
  written), or else the box the analysis infers when it is bounded, ahead of `@scene` and the sampled automatic
  fit, which could clip a sharp tip or miss a part thinner than its grid. The mesher pads that box by one cell
  of its own octree, so a face lying on it is meshed. `--bbox` and `--bbox auto` mesh as before, as does a
  document whose return has no bounded box. `gsl compile -t tape` writes the same box, unpadded, in the tape's
  bbox field. `Evaluator.ReturnBox` gives it.
- **The viewer shows time only for a document that has it**: the Time slider and transport appear only when the
  animation clock changes something: the program still reads `time` after dead code is removed, a `@range`
  slider has a period, or the document has `@caption`, `@duration` or audio. A Parameters panel with nothing
  else to show is hidden. The compile answer (`/api/compile`, `gsl compile -t field`, a page `gsl export`
  writes) carries `usesTime`; a bundle without it keeps the controls. The Time row is a slider row like the
  parameters above it.
- **Help ▸ Libraries opens in flyout menus**: pages are grouped by path, a package with sub-packages (`lattice`,
  `mechanical`, `synth`, and `material`, which nests a second level) opens a flyout, and `builtin` is one page
  per file (`/docs/gsl_library_pages.md`), its booleans split into `booleans_basic` (sharp, round, Lp,
  exponential and the chamfer families) and `booleans_advanced` (exact rounds and their Newton-step distances,
  the Normalized and Setbacks chamfers, `nested`, `remapEdges`, Rvachev). The `gsl skill` text and
  `/docs/gsl_libraries.md` are unchanged. Bold around a code span holding `*`, and each library's
  introduction, now render.

### Deprecated

Each of these keeps working and warns at the call, with what to use instead. Deprecated functions are
left out of Help ▸ Libraries and of `gsl skill` listings and searches; `gsl skill <package>.<name>` still
describes one by name.

- **`domain.rotateXY`, `rotateYZ` and `rotateZX` are deprecated**: a document that calls one still
  compiles, with a warning at the call. To turn a shape use `transform.rotateZ` / `rotateX` /
  `rotateY(shape, angle)`, which also keep its box; to turn a vector use `domain.rotateAxis(v,
  vector.zero, vector.dirZ, -angle)`. The three turn a vector clockwise for a positive angle, the
  opposite sense to `rotateAxis`, hence the `-angle`; their documentation now says so. Nothing is
  rewritten by `gsl fix`.
- **The Euler-angle functions are deprecated**: `domain.eulerAngles`, `matrix.rotationEuler3`,
  `matrix.rotationEuler`, both `matrix.compose` overloads and `matrix.rotation(spin, orient)` warn at the
  call and keep working. Their angles turn clockwise, the opposite sense to `matrix.rotation(axisOrigin,
  axisDirection, angle)`, which stays. Build a placement as `matrix.multiply(matrix.translation(position),
  R)`, with `R` a `matrix.multiply` of `matrix.rotation(vector.zero, axis, -angle)` about Z, Y and X; it
  folds for `mesh(index, M)` to the same sixteen values. The examples `color/color_test.gsl`,
  `assemblies/aerospace_bracket.gsl`, `material/terrain_bracket.gsl` and `blends/blend_separation.gsl` no
  longer call the deprecated rotations.
- **Functions that were deprecated in a comment now warn**: `matrix.transpose2/3/4`,
  `determinant2/3/4`, `inverse2/3/4`, `identity3/4`, `matrix.scale` and both `lattice.bcc` overloads
  carry `@deprecated`, so a document that calls one is told at the call to use `matrix.transpose`,
  `determinant`, `inverse`, `identity(n)`, `multiplyScalar`, or `beam.bcc(cellSize) - beamRadius`.
  They keep working.
- **`domain`'s repeats are named `repeat*`, and the checkers move to `pattern`**: the repeats carried
  the name of the package of surface patterns. `domain.patternRepeat` is `repeat`, `patternRepeatXY`
  `repeatXY`, `patternRepeatMirror` `repeatSymmetric` (each cell folded into its positive octant),
  `patternRectangularXY` `repeatMirroredXY` (alternate cells mirror images), `patternPolarXY`
  `repeatPolarXY`, `patternTriangularXY` `repeatTriangularXY` and `patternHexagonalXY`
  `repeatHexagonalXY`. `domain.checker` and `checkerXY`, which give a sign and not a coordinate, are
  `pattern.checker` and `pattern.checkerXY`. The old names keep working and warn at the call with the
  new one; the standard library and the examples use the new names.
- **Four smaller naming fixes in the standard library**:
  - The lattices call their joining operator `blend`, as `box`, `extrude` and the `...ChamferBlend`
    booleans do (it was `combine`). A parameter name only.
  - In `noise` a trailing digit counts octaves, so the three functions that used it for the time axis
    are `gradientTime`, `gradientTimeBump` and `gradientTimeLipschitzBound` (were `gradient4`,
    `gradientBump4`, `gradient4LipschitzBound`). The old names keep working and warn.
  - `domain.remapCylindrical` is `domain.unrollCylinderZ`; the old name keeps working and warns.
  - Thread and gear parameters `pitchVal` and `moduleVal` are `pitch` and `gearModule` (`module` is a
    reserved word). Parameter names only.
- **`openProfileXY` and `openProfileEdgesXY` are `profileOpenXY` and `profileOpenEdgesXY`**, noun first as
  `sweepOpen` and `cylinderCapped` are. The old names keep working and warn at the call with the new
  one. The viewer's editor highlights the current builtin functions: its list had fallen behind and
  named functions that no longer exist.

### Fixed

- **A shaft keeps its library box in the document that builds it**: `shaft.body` takes its
  segments as functions, so assembly copies it into the calling document, and its box was then
  applied as the document's own `.box`, a crop whose solid is left unbounded. A part built from a
  shaft never got the viewer's skip of parts far from the ray, and paid for a crop it did not need.
  Library boxes are now applied before that copy is made, so the box stays the library's proven
  one. The field is unchanged; a 22-part gearbox draws about 1.3 times as fast in the viewer,
  and eight shaft examples gain the skip.
- **A variable named like a package no longer leaks `is property reference`**: with
  `pattern = max(a, b);` in a document, `pattern.fadeDetail(1.0)` failed at `1:1` with the linker's
  internal sentinel. The call now reports `"pattern" is a variable here, not the pattern package, so
  pattern.fadeDetail cannot be called; rename the variable`, at the call. The `texture` and
  `domain` fixers (`texture.*` to `pattern.*`, `map.*` to `domain.*`) made that collision
  themselves in a document that already used the new name for a variable. They now leave such a
  file unchanged and report the line, and the rename is left to you.
- **The viewer no longer logs a failed pipeline build on load**: building the shape pass's pipeline
  ahead of drawing (#203) failed on every first load with "Async render pipeline creation failed …
  Required member is undefined", and drawing then built it on the main thread after all. The
  resize observer's first callback rebuilt the render targets, disposing the ones the build had
  been started for, and three.js reads a target's formats only when it gets to the pipeline. The
  old targets are now disposed once the builds running at the time have finished.
- **Six examples compile again**: `material/brick`, `material/canyon_strata` and `material/concrete`
  still called `texture.mask` (now `pattern.mask`), and `bearing_seat_k5`, `bolted_joint_transform`
  and `sensitivity_map` still called `neg(...)`; `gsl fix` rewrote all six. Each had been added
  while the change that broke it was in review. `TestExamplesCompile` (`internal/compile`) now
  compiles every document under `examples/` the way `gsl serve` does, so an example a language or
  library change leaves behind fails the tests.
- **WGSL no longer calls a function it never wrote**: a library specialization accelerated to an
  operator (`vector.multiplyScalar` as `v * s`) has no function of its own, but the specialization
  cache could hand it a call whose bool argument doesn't fit the operator (`mix(a, b, t)` with a
  bool `t`), and the shader named the missing function, so the viewer drew nothing. Such a call now
  reads the bool as 0 or 1 and is accelerated too.
- **A ternary between materials compiles to valid WGSL**: WGSL's `select` takes scalars and vectors
  only, so a `?:` between two material records (mat4x4) failed shader validation. Matrices are now
  selected column by column.
- **`@point`, `@transform`, `@direction`, `@color` and `@spline` values are differentiable**: the
  handles are identities, but `.dp` and `.d(var)` stopped at them with "cannot differentiate
  builtin". The derivative now passes straight through to the value's own.
- **Multi-return tail-forwarding across properties and derivatives**: Fixed functions that
  tail-forward a multi-return call (`return fn(...);`) so `.color`, `.material`, `.dp`
  differentiation, and carried properties unwrap and propagate cleanly without requiring manual
  destructuring (`m, c = fn(...); return m, c;`).
- **Stand-in (`.simple`) scope resolution**: Fixed variable scoping when emitting stand-in proxy
  expressions in WGSL codegen so stand-ins declared in nested scopes resolve cleanly.
- **Feature-weight shadowing**: Fixed variable shadowing in feature-pruning weight calculations so
  pruned features do not collide with outer-scope bindings.
- **`fract` keeps its interval bounds on the CPU (fidget) path**: it was built as `x - floor(x)`,
  which interval arithmetic bounds by `[-10, 10]` over `x` in `[100, 110]`, so every periodic
  surface built on it (turned grooves, face-mill arcs) lost its bounds and certify, interval
  pruning and the meshers subdivided below the period. It is now fidget's modulo, whose interval is
  `[0, 1]` wherever the range crosses an integer; values are unchanged. Certifying that a turned
  25 k5 journal's cusps stay inside the maximum-material envelope over the whole 15 mm seat now
  takes 43.7 thousand interval evaluations, where 2 million did not decide it.
- **`.dp` through a material record**: differentiating a value read from a material whose rows
  only partly vary (`material.displacement(m).dp`) failed with "collection elements must be all
  scalars or all vectors", since a constant row's derivative was a scalar 0 beside vector rows. A
  zero tangent now takes its row's shape.
- **A query's derivatives see the coats** (`assembler.WithConditionDerivatives`, which `eval`
  sets): a `.d(var)` or `.dp` in a query's expressions was taken of each shape as built, so
  `plated.d(zinc)` read 0 at every condition. It is now taken of the field the condition reads:
  as made, the plated surface's derivative with respect to its zinc thickness is -1. Documents keep
  their derivatives as built.
- **A coated shape returned bare beside a return that layers it moves by its own build**: with
  `return coat, max(coat, …);` the bare `coat` was moved as a whole by its material, but that
  material is its layer's shading switch, the material beneath within 1 µm of the solid beneath and
  inside it, whose height is not the coat's; the displaced surface stood where the switch flipped,
  leaving a thin shell outside the field inside the coat. Such a return now moves by its layered
  distance, in the viewer, displaced meshes and the field queries alike.
- **A coat over a shape with its own finish keeps its interval bounds**: plating laid on a turned seat
  (`plated = seat; seat.material = turned;`) was moved by its increment over the seat, which reads the
  turning's relief three times, so interval bounds on it were four times the groove depth and a
  5 µm plating claim certify proves in 5 thousand evaluations went undecided at 200 thousand. The
  chain now telescopes as a chain on an undisplaced shape does: the seat's own distance less the
  top coat's height, read once. Values are unchanged.
- **`molded.rubberGrip` keeps its rubber**: its dots replaced the displacement of a rubber laid 2 mm
  thick, leaving the 2 mm film as relief from -2 to -1.2 mm; they now sit on the rubber.
- **`coating.chippedPaint` keeps the base's build**: blending the paint over the base mixed the
  build away where the paint was intact, so a built base's film read as relief there.
- **The composite fabrics' stand-in keeps the resin**: it dropped the 0.15 mm epoxy build and the
  share of the crimp the film keeps, so it jumped about 0.1 mm where the weave fades out.
- **Relief amplitudes in the docs**: `natural.water`, `lava` and `cloudMaterial` give the heights
  their parameters reach (about 0.06 to 0.08 times the amount times the size, sampled), and
  `glazing.reeded` and `organic.orangePeel` say how their reliefs stand.
- **An orthographic lit camera no longer swells every shape**: outside the viewer's march, the lit
  render's hit tolerance grew with distance as for a perspective camera, so parts far from an
  orthographic camera drew a few pixels fat; a pixel is now the same size at every distance there.
- **A round chamfer over a list no longer sinks every face**: `intersectChamferRound`, `unionChamferRound`,
  `differenceChamferRound` and the `…ChamferBlend` forms on a list, and every primitive handed one as its
  blend, blended the face with itself up to three times, so each face moved in: by about 0.42 of the radius
  under a round blend, with the field's gradient √3 long there, and by other amounts under Lp and
  exponential blends. The list forms now equal their two- and three-field forms. `intersectChamferEdges` and
  `intersectChamferVertices` give `-nothing`, not the sharp intersection, for a list too short to hold an
  edge or a vertex.
- **`.second` of a sharp chamfer names the runner-up**: on `intersectChamfer` over a list, and so on a box
  with a chamfer blend, `.second` equalled the field itself everywhere, and the no-second sentinel (1e30)
  reached its mins and maxes, so f32 backends and the Go evaluator disagreed on its gradient. A ternary whose
  condition the build knows (a library's test on constant list indices) now takes its branch before
  `.second` is expanded, and `.second` names the next face slab or chamfer plane with that piece's gradient.
- `topofold` now evaluates general UI-derived constant expressions via a scoped `ConstEvalFunc`
  fallback (`eval.ConstPkgSlotsAt`) in `assembler`, rejecting non-finite results, and Rust Cargo
  build scripts (`internal/fidget/internal/rust/build.rs`, `internal/fidget/internal/tape-core/build.rs`,
  `backend/mesh/manifold/internal/rust/build.rs`) read `CARGO_MANIFEST_DIR` at runtime via
  `std::env::var_os` instead of compile-time `env!`.
- `remap(field, [x, y, z])` with a constant point reads the field at that point in the WGSL too. The viewer
  drew it as the field moved by that point, while CPU evaluation and exports read the point, as the language
  defines it. Such a remap now folds to its value when the field reads nothing but p and constants.
- Viewer: a part whose relief has faded out on the Detail ladder no longer evaluates the displaced
  field when its program displaces per return; it marches its undisplaced sample, which is exact,
  since every height is scaled by the part's weight.
- Keyed `.github/workflows/check.yml` and `.github/workflows/wheels.yml` concurrency groups on
  `github.event.pull_request.number || github.ref` so `pull_request` `closed` events no longer
  collide with and cancel `push` runs on `main`.
- `--algo marching-cubes` meshes are watertight. Each cell worked out the crossing on each of its edges, and
  four of a cell's twelve edges run down their axis, so the cell across such an edge read it from the far end and
  rounded `t = -v0 / (v1 - v0)` differently in float32: the two cells' copies of one vertex differed in the last
  bit, and the mesh was open along the edge (at depth 9, 2,528 unmatched edges on a sphere, 3,128 on a box with
  every edge filleted). Every edge is now read up its axis, so a crossing depends on the grid edge alone. Triangle
  counts, area and volume are unchanged, and `mdc` output is byte-identical.
- Inlining was quadratic in a program's size: before inlining a local it counted every later use of it, over
  bodies whose calls were already inlined, where it needs only to know whether there are two. It now stops at
  the second. The eight-field exact round of fillet/octahedron-all-edges compiles in 8.9 s, from 35.9 s; the
  compiled output is unchanged.
- `.dp` through `map` and `reduce`: a fold over a list of fields whose function applies `.dp` to its element,
  directly or through a function it calls, failed with "the .dtime/.dp derivative operators are only supported
  in top-level expressions". The property pass, which expands `.dp`, runs before folds are unrolled, and it
  differentiates a parameter only at a call whose argument it can see. Such a fold over a list written at its
  site is now unrolled first, as a fold over functions already was, its lambda given what it reads of the
  function it is written in as parameters and moved to the file's own functions; nested folds, such as every
  pair or every three of a list, unroll in turn. A list passed to a function that folds it so, directly or
  through the functions it calls, is bound into that function's specialized clone, as a list of functions is.
- `.dp` through a remap of a function's parameter. A call binds a parameter to its argument's value at the
  caller's p, and a remap inside the function read that value unmoved, so `f(v) { return remap(v, q); }` lost
  the chain rule through q: the value was right and its gradient was not. The argument is now evaluated again
  where the remap reads it, and a parameter counts as varying with p when its argument does.
- A box declared in a function from a `reduce` whose step indexes a list by its `index`, such as
  `points[mod(index + 1, count)]`, now holds: read with `.box` it failed to link ("undefined identifier: index"),
  and in builtin the part it bounds lost its box without a word.
- A box declared in a function written in the document may read locals assigned after the shape it bounds:
  the crop that applies it was written on the shape's own line, so such a local was read before its assignment
  ("undefined identifier"). A cropped body is now put in an order its reads allow; one that compiled before is
  unchanged, and every reader of the shape still reads it cropped.
- A one-element list indexed at run time, such as `curvatures[0]` of `[0.1]` read in a reduce, failed on the CPU
  paths (`gsl eval`, tape and meshing) with "target must be a collection, got num": the fidget backend builds the
  list as one value. Index 0 now reads it there as WGSL already did; past 0 is an error.
- A declared `.box` that reduces over a list a function call returned failed to assemble ("vector subtraction
  dimension mismatch", "collection elements must be all scalars or all vectors"): the box pass handed the
  reduce the whole list as one element. `profileXY(points, curvatures)` with its curvatures made by a function
  (a `map` in a helper) failed this way once the profile was named.
- A declared `.box` that reads names assigned after its shape (`form = ...; low, high = ...; form.box = ...`)
  failed with "undefined identifier" wherever the function's body was inlined into its caller: any document
  function called with constants, or a library function handed a blend made from a slider. The shape's
  assignment now moves after the names its box reads; a shape read in between is refused with a message.
- A function that passes its function parameter on to another only inside a fold's callback
  (`f(blend) { return reduce(..., (best, q) { ... inner(q, blend) ... }) }`) failed to assemble with
  "undefined identifier" once called with a closure: the closure transform pruned the template it called but
  kept it, not seeing that its callback made it a template too.
- A three-way select on a constant vector condition folded to its positive branch whatever the condition's signs:
  `[-1, -2] ? a : b : c` compiled as `a`, where the shader picks `c`. It now folds per component, as the shader
  selects, and is pruned to one branch only when every component picks it.
- A `reduce` whose function takes the index, `(accumulator, element, index)`, now folds to a constant; it was
  left to run per point, so a box written with one did not fold to numbers.
- A constant that folds to infinity or NaN (such as division or `mod` by zero) is now a compile error naming
  it, instead of emitting `+Inf.0` or `NaN.0` into a WGSL shader the browser refuses.
- A bound of an explicit `@range` that reads another top-level variable works: `@range(abs(a - b) - offset, a + b - offset)`
  lost its slider, and its `.period` animation, whenever `offset` was a plain constant. The assembler's passes (link,
  closure, inline, constspec, types and dead-code removal) walked a variable's `.min`/`.max`/`.period` expressions but
  not the bounds written in `@range`, so `offset` was inlined away while the bound still named it and could no longer
  fold. They walk the bounds now. A range synthesized from `.min`/`.max`/`.period` is unchanged.
- `.box` treats a variable declared with `@range` as a slider, as it does one declared with `.min`/`.max`. It found
  sliders by their properties alone, so an `@range` variable read as the constant it starts as: `min(a, r).box` was
  bounded by `a` for an `@range` `r`, a box that is wrong once `r` moves, and unbounded for a `.min`/`.max` one.
- A slider set with `.min`/`.max`/`.period` keeps its slider when a bound reads a computed constant: with
  `hi = 10 + 2;`, `x.max = hi * 2;` lost the slider. The range synthesized from the properties shares their expressions
  until a pass folds a property's expression to a new one; the range kept the old tree, which read `hi`, and `hi` was
  removed as dead. Slider extraction now reads such a range's bounds from the properties as the passes left them
  (`Assignment.LiveRange`).
- `domain.bendXZ(v, curvature)` bends space in the XZ plane for `remap`: the plane x = 0 becomes an arc of the
  given curvature, 1 / radius, with lengths along it kept, for a bow, a camber or a warp, as in
  `remap(plate, domain.bendXZ(p - origin, 1 / 400) + origin)`. A curvature of 0 is no bend.
- `gsl export part.gsl [more.gsl ...] -o dir` writes the WebGPU viewer and each file's compiled field as a folder
  of static web pages, which any web server can host: the page draws what `gsl viewer` draws, with its sliders,
  gizmos, time, sections and render settings, and compiles nothing, so the source is shown read-only and Save As,
  Imports, Export, Materials and Help are not offered. Several files share the one page and are picked from its
  menu. The folder is about 12 MB, without the material catalog's previews.
- `intersectChamferNormalized`, `unionChamferNormalized` and `differenceChamferNormalized` in builtin:
  chamfers by depth, the bevel the plane `depth` in from the edge, square to the bisector of the angle
  between the faces, with a field of unit gradient at an edge of any angle: the sum of the two fields
  divided by the length of the sum of their normals, offset by the depth. `intersectChamfer`'s bevel is the
  same plane, but its field is divided by sqrt2, which is right only at a square edge (at a 120-degree
  edge it changes 1.22 times as fast as distance and at 150 degrees 1.37), and its parameter is added
  before dividing, so it is a setback along each face only at a square edge. Pass the normals, or omit
  them to take each field's gradient. `intersectChamfer` and its callers are unchanged.
- `chamferDepthFromSetback(setback, normal1, normal2)` and `chamferDepthFromWidth(width, normal1, normal2)`
  in builtin: the depth of a chamfer set back `setback` along each face, s·cos(φ/2), or `width` across,
  (w/2)·cot(φ/2), with φ the angle between the faces through the material, taken from the faces' normals.
- `intersectChamferSetbacks(d1, d2, setback1, setback2, normal1, normal2)` in builtin, with
  `unionChamferSetbacks` and `differenceChamferSetbacks`: a bevel that meets the first face `setback1` from
  the edge and the second `setback2` from it, with a field of unit gradient. Equal setbacks give the
  Normalized chamfer at `chamferDepthFromSetback`'s depth.
- The viewer's Export panel has a `Web page (.zip)` format: it downloads the same folder for the open document,
  as the editor shows it, zipped (`POST /api/export`).
- `mechanical/shaft`: generalized shafts as a stack of segments along +Z, each placed by its two planes:
  `shaft.diameter`, `taper`, `section` (any 2D field), `hex`, `dFlat`, `doubleD`, `spline` and `gear` (spur or
  helical). `shaft.body(segments)` joins them with no surface inside the solid at any joint, whatever the
  convexity on either side. `shaft.body(segments, bottomHole, topHole)` cuts a `drill` hole stack into each end
  face. Gears and splines can name their ends: `shaft.runout(cutterDia)` runs the gaps on into the neighbour
  along the cutter's arc, and `shaft.chamferEnd(size)` chamfers the tips. `shaft.thread(major, pitch, from,
  to)` cuts an ISO 68-1 thread (`thread.male`) that engages `drill.tap` of the same size; its ends can be
  chamfered or run out as a lathe tool retracts, `shaft.threadRunout(length)`. A joint is blended by an
  entry between its two segments, `shaft.fillet(r)` or `shaft.chamfer(c)`: exact at a square shoulder
  between round segments, and free on a shaft that has none. Cranks: `shaft.eccentric(dia, offset, angle,
  from, to)` is a crank pin or an eccentric journal, and `shaft.web(mainR, pinR, offset, angle, from, to)`
  the exact hull of a circle about the axis and one about the pin.
- `mechanical/bearing`: deep-groove ball bearings (series 60, 62, 63, bores 10 to 50) by designation, as
  `bearing.deepGroove(6205.0, at)`, rings and balls, or `bearing.deepGrooveEnvelope`, the boundary dimensions
  alone; their seat dimensions (`shoulderDia`, `filletMax`); ISO 4379 plain and flanged bushes by series; and
  DIN 471 retaining-ring grooves. Every table cites its sources. Fits are nominal.
- `shaft.body` declares its `.box` (its end faces and its segments' farthest reach), so the renderer skips
  everything outside it; set `.box` on the result to override it. `shaft.envelope(segments[, bottomHole,
  topHole])` is the simplified model: gears at their tip circles, splines and threads at their major
  diameters, no runouts, for proofs, meshing and assemblies.
- `shaft.bevel(numTeeth, mateTeeth, moduleVal, pressureAngle, shaftAngle, spiralAngle, faceWidth, backlash,
  apex, from, to)`: a bevel gear as a shaft segment, placed by its pitch apex and its two flat faces, facing
  whichever way the apex lies, with `gears.bevelGear`'s tooth and ends; its toe teeth may stand past its toe
  face and the box holds them. `shaft.gear(..., bottomEnd, topEnd, backlash)` thins the teeth for a running
  pair, and `gears.bevelApexToCrown` gives the distance the faces are placed from. The gear and bevel gear
  examples are now shafts.
- `shaft.knurl(dia, pitch, pattern, from, to)`: an ISO 13444 knurl on a shaft, straight, left- or
  right-hand, diamond with its points raised or sunk, or annular. The geometry is the blank, a plain
  diameter; the teeth are a displacement height, `shaft.relief(segments)`, painted on where they are not
  drawn, `shaft.paint(color, segments)`. `shaft.body(segments, finish)` applies both and the envelope as the
  stand-in, as a fastener's finish does.
- `shaft.undercut(form)`: a thread's end against a shoulder, with the DIN 76-1 form A (`thread.din76A`) or
  ISO 4755 (`thread.iso4755`) undercut a threading tool runs out into: the floor a little under the minor
  diameter, a 30-degree flank cutting the last teeth down, and a radius at the shoulder.
  `thread.undercutDia`, `undercutLength` and `undercutRadius` give its sizes, pitch 0.2 to 6, with sources.
- Cross holes: `shaft.crossVoid(features, dia, z, angle)` drills a `drill` stack radially into a shaft, its
  depths from the surface, and `shaft.crossHole(void)` cuts it in a shaft's list; `shaft.crossPlace(part,
  dia, z, angle)` puts a part, a set screw say, on the same axis. `fastener.setScrew(nominalDia, length,
  point)`: hexagon socket set screws to ISO 4026, 4027, 4028 and 4029 (flat, cone, dog and cup point),
  M3 to M12, from a sourced table, plain or finished with their thread as relief.
- `mechanical/tolerance`: ISO 286 limits and fits, the grades IT5 to IT7 and the limit deviations of shaft
  zones j5 to p6 and hole zones H6 to M7 over 6 up to 120 mm (`tolerance.shaftUpper`, `shaftLower`,
  `holeUpper`, `holeLower`, `grade`, `shaftDia`, `holeDia`), with sources. `bearing.seatDia` and
  `bearing.housingDia` give the size a bearing's journal and housing bore are made to, their zone's middle.
- A shaft with a gear, spline, thread, knurl or bevel stands in as its envelope (`.simple`) far off; a plain
  turned shaft has no stand-in and compiles as before. A part whose stand-in is `nothing` is drawn as itself.
- A `reduce` over a list of functions can take the element before this one as a fourth callback parameter,
  `reduce((acc, f, i, prev) { ... }, fs, seed)`; the first element is handed itself.
- `@caption("text", startTime, endTime [, fade])` is a top-level directive that shows a line of text centred at
  the bottom of the viewer while the animation clock is between the two times, in seconds. It fades in after
  `startTime` and out before `endTime` over `fade` seconds (0.5 by default, at most half the interval; `0` cuts).
  Captions whose times overlap stack. They reach the compile response as `captions`, so a page `gsl export`
  writes shows them too. Only the primary package's captions show.
- `@duration(seconds)` is a top-level directive, written with `@scene` at the top of the first file, that
  gives the length of the document's animation. It is to time what `@scene` is to space: the viewer's Time
  slider and end time span it, and the animation clock starts over on passing it, so an animation and its
  captions loop. It reaches the compile response as `duration`, so a page `gsl export` writes loops too.
- `gsl serve` answers `POST /api/render-lit` with the lit renderer's frame of a document from the viewer's camera:
  the request names the source, the frame's size (at most 4096 x 4096 pixels), the camera, the world extent, the
  colours, the tier (standard, color or Schematic) and the back-face brightness; the reply is the frame as raw
  bytes, five little-endian float32s a pixel (the colour, the return hit, 0 for none, and the depth), its size in
  `X-Frame-Width` and `X-Frame-Height`. While it draws, the share done goes to the asking client on
  `/api/progress` as stage `render`, in thousandths.
- The viewer can draw the frame at rest on the server's CPU: Render > Advanced > Draw on > CPU asks `gsl serve` for the
  lit renderer's frame of the document from the viewer's camera (`POST /api/render-lit`) and shows it in the GPU
  frame's place once it arrives, in the tier chosen at rest (Schematic, Color or Standard). The note beside the
  buttons counts the seconds and the percent done; the GPU button is outlined while the GPU's frame is the one on
  screen and the CPU's is still to come, and a change of view takes the screen back to the GPU and asks again. A
  view over 2 megapixels is not drawn, and the note says to lower Resolution. The page `gsl export` writes has no
  server to ask, and does not offer the device. The CPU frame has no axis lines, which the GPU draws in its shape
  pass.
- The viewer can draw the frame at rest with fidget's own GPU pipeline, run in the page: Render > Advanced > Draw on >
  Fidget, or Fidget only, which draws no shapes on the GPU and shows only fidget's frame (the last one stays up until
  the next lands, and hover, outlines and picking, which read the GPU frame, do not see shapes). The page asks
  `gsl serve` for the document's tape, with each return's colour and material fields (`POST /api/tape`), and
  fidget-wgpu, compiled to WebAssembly, finds each pixel's hit, its return, and its colour and material there; the
  standard frame's own shading lights it, with fidget's ambient occlusion and glass drawn opaque. A document that
  reads an imported mesh or noise has no such tape and is refused with a message. The buttons appear only where the
  bundle is built: `tool/build-fidget.sh --wasm-out examples/viewer/lib` puts it in `examples/viewer/lib/fidget-wgpu`
  (ignored by git).
- The viewer draws its moving frames smaller when it cannot keep 5 frames a second. While the view moves, four frames
  in a row slower than that halve the size the moving frames are drawn at (Draft draws them at half the still frame's,
  so this takes them to a quarter, and at the least an eighth); it steps back up when the frame time at the larger size,
  predicted from the pixel count, would clear 7.5 frames a second, and waits longer after a step up that turned out
  wrong. The still frame is always the size chosen. The Resolution buttons show it: the one chosen stays filled, the
  size being drawn is outlined, and a note beside them says "moving at 1/4: under 5 fps". The wait that takes the view
  for still, 150 ms without input, now follows the frame time when frames are slower than that (one and a half times the
  slowest of the last four, at most 1.5 s): input reaches the page once a frame, so with half-second frames the wait ran
  out between every two and a standard frame, as slow as the rest, was drawn in each gap.
- The viewer's Render panel has a Normals switch, Numeric or Analytic. Analytic asks `/api/compile`
  (`analyticNormals`) for each return's spatial gradient, taken by the assembler's forward-mode derivative
  (`assembler.WithAnalyticGradient`, `PackageFile.gradientReturns`) and emitted as `gsl_gradField`, which
  `gsl_calcNormal` uses in place of central differences. A return the derivative cannot go through, a program that
  places meshes, and a displaced material keep numeric normals, and the panel says which (`gradientNotes`). Frame
  time is unchanged within noise; the shader is larger and compiles slower (boolean_blends: 37 to 614 KB of WGSL,
  about 2.7 s more per compile).
- `gsl fix` has a `range` fixer: it replaces a top-level variable's `.min`, `.max` and `.period` property statements
  with one `@range(min, max[, period])` in front of the variable, copying the expressions as written, so
  Slider Mechanism's `slidePos`, whose bounds read other variables, converts too. The annotation shares the
  assignment's line when that fits in 100 columns and takes the line above otherwise. A variable is left as it is
  when it has an explicit `@range` already, shares its assignment with other variables, or has a comment inside a
  property's expression; a comment after a removed property stays on its own line. Run on the examples and the
  example documents (30 files), every slider (name, bounds, period, initial value) and every compiled shader is
  unchanged.
- A gradient's interval bound is no longer NaN over a box that holds a length's zero. The derivative of
  `length`, `distance` and the cellular F1, F2 and wall fields divided by the norm with a guard that holds at a
  point but not over an interval, so `.dp` of a circle, a cylinder or a ball read NaN over any box holding its
  axis or centre, and up to 1e16 near it. It is now the clamped unit vector dotted with the tangent, bounded by
  the tangent's length over any box; no value changes. `clamp`'s derivative compares the clamped value with its
  argument, not the argument with the bounds, so it differentiates a vector clamped by scalar bounds.
- **The viewer without WebGPU draws on the server's CPU instead of coming up blank**: three.js fell back to WebGL
  2, which cannot run the viewer's passes, and start-up threw, leaving no model, editor or example menu. The
  page now starts as usual, says why WebGPU would not start, and draws every frame with `gsl serve`'s lit
  renderer (`/api/render-lit`), at up to 0.02 megapixels while the view moves and 0.25 at rest, scaled to the
  view; orbit, picking, hover and the focus tool read that frame. A GPU device lost mid-session (a driver
  reset, the GPU watchdog, sleep) switches to the same CPU frames until the page is reloaded. Sections, imported
  meshes, the grid, handles and hover outlines are not drawn without a GPU, and a page `gsl export` wrote, which
  has no server, says so. GPU out-of-memory and internal errors are labelled as the GPU's.
- **`gsl serve`'s viewer draws spinodoids**: they drew as solid blocks, because the compile never baked the tables
  the shader reads (`spinodoidTex`), so every spinodoid read 0. The compile answer (`gsl serve`,
  `gsl compile -t field`, a page `gsl export` writes) now carries `spinodoidBinding` when the shader has
  spinodoid slots, and only the hash when the request's `spinodoidHash` matches.
- **A transform of a local field inside a function moves it in the viewer**: a function kept as a WGSL function
  of its own that built a field in a local and handed it to a transform (`turned = transform.rotateZ(lugs,
  phase)`) returned the field unmoved, its target read as a plain value at the caller's point; the same lines at
  file level worked. A local that varies with `p`, passed to a function that is a remap's target, was read at
  the unmoved point too. Both now read the field at the moved point.
- **Tapes carry their materials**: a tape written with each return's appearance (`tape.WithAppearance`,
  `/api/tape`'s `appearance`) copied a material only when it had twelve entries, but a material has sixteen
  (four rows, the lay last), so every authored material was dropped and each return drew with the default
  record. All sixteen are written, a colour or material of another length is an error, and the fidget device's
  decoder reads exactly sixteen, refusing a twelve-entry record.
- **A function's parameters resolve to its own bindings**: a callee reached from a higher-order call was
  specialized in the caller's scope, so a parameter sharing a name the caller binds was rewritten (`osc(f, t)`
  reached from `apply(f, x)` with `f = voice` had its own `f` replaced by `voice`), and a lambda parameter's
  arity could come from an unrelated function of that name declared inside another. Callees now resolve in
  their own lexical scope, and arity is looked up through the enclosing functions, the file, then the package.
- **A parameter may share a built-in's name**: `f(length) { return length(p) - length; }` read `length(p)` as a
  call through the parameter, so `f` was pruned and `f(2)` failed as `undefined identifier: f`; a call to a
  built-in now reaches the built-in. Passing a non-function for a parameter the callee calls (`g(op) { return
  op(1); }` as `g(2)`) failed the same way and now reports `g calls its parameter op as a function`.
- **WGSL brackets `&&` beside `||`**: `a || b && c` without brackets compiled to WGSL that browsers refuse (WGSL
  forbids the two side by side whatever their precedence), so the viewer drew nothing; an operand that is the
  other logical operation is now bracketed.
- **Audio compiles more of GSL**: `noiseHash3` in an audio return is a bit-for-bit port of the geometry noise, so
  sound and shape share one field; duplicate function specializations and locals get unique JS names (they
  replaced each other or were a SyntaxError); `tanh`, the other hyperbolics and `trunc` call `Math.*` (the
  helpers they named were never written); a member of a ternary is bracketed; a `reduce` fold no longer grows
  exponentially. `gsl compile -t audio` compiles the audio returns alone, as the viewer does, where it failed on
  `barberpole.gsl`, and a program that returns only audio shows an empty scene, not the previous model.
- **`gsl compile -t field` names the bundle by its file**: the bundle's `id` was the path it was given, folders
  and all, which carried them into any page that showed it; it is now the file name alone (`slab.gsl`).

## [0.1.3] - 2026-11-17

### Added

- Surfaced non-blocking `SeverityWarning` diagnostics on `compile.Response` (`warnings`)
  across `gsl serve`'s `/api/compile` and `gsl compile -t field`.
  `gsl viewer` (`examples/viewer/`) now displays inline amber warning underlines, gutter
  highlights, and a code-panel warning banner when the code editor panel is open.
- Added `Diagnostics []program.Diagnostic` to `parser.Result` (preserved by `parser.CachingParser`)
  and propagated parser diagnostics into `assembler.Result.Diagnostics`.
- Emitted a `program.SeverityWarning` diagnostic in `parser/internal/parser2` when legacy
  `// Scene Size:` comments are parsed, advising `@scene(...)` and `gsl fix`.

### Changed

- `gsl eval`'s `volume` stops after 10 seconds unless the request names a longer `timeLimit` (Python
  `Document.volume(time_limit=...)`), and answers with the bracket it has, `"converged": false` and the new reason
  `time`. On a part whose intervals are loose, as a round blend's are, it ran to its evaluation budget for about
  100 seconds. The bracket and the budget are unchanged.

### Fixed

- A field's gradient (`.dp`) did not compile where the field is a `reduce` whose step reads its index, as
  `profileXY` and every extrusion of one do (`undefined identifier: index`). The gradient's evaluation of a
  `reduce` now hands the step its index as lowering does, and an index that reads such a name is evaluated rather
  than copied into the output.

- `gsl eval`'s `bounds` answered `"proven": true` with a box several millimetres off the part where the search
  ended on boxes it could not rule out (an angle folded with `atan`, across its seam). Such a box is now the
  grid's, with `"proven": false` and the new reason `loose`; a proven box stands within 1/64 of the part's span
  of points known to be inside, however its search ended.
- A slider read by a field that a `remap` re-derives inside a function's body (as `unionRoundExact` does with
  its closures) was emitted as a name the WGSL did not define, so `gsl eval`'s `shader` refused the model in
  `glsl-es300` and `gsl compile -t wgsl` wrote a module that does not validate. The helper now takes the slider
  as a parameter.

## [0.1.2] - 2026-11-15

### Added

- Added the `shader` op to `gsl eval` (`eval.Evaluator.Shader`, Python `Document.shader`): a
  document's field as a library a host's own shader calls, in `wgsl` for WebGPU or `glsl-es300`
  for WebGL2. It declares one uniform block for time and the sliders, with each member's byte
  offset in the response, and defines `gsl_field(p)` and `gsl_march(...)`, the front face of the
  viewer's primary march, with no entry point. Textures the field reads (the noise tile, a mesh's
  distance grid) are written as raw texels under `outDir`. For a document with parts the march
  guards them only when its `detail` argument names a rung. Both targets are one WGSL module
  (`backend/wgsl.Host`); the GLSL is its transpile.
- Added the `mesh` op to `gsl eval` (`eval.Evaluator.Mesh`, Python `Document.mesh`): the document,
  with `defs`, as one indexed `.glb` with a node per return and a normal per vertex from the
  field's gradient. The response gives the box meshed and, per body, its vertex and triangle
  counts, open and non-manifold edge counts and enclosed volume.
- `gsl eval`'s `volume` op takes `defs` (`eval.Evaluator.VolumeOf`, Python
  `Document.volume(defs=...)`), so the bracket is of the part a slider was moved to.
- Added `mesh.GLBNormals`, an option of `mesh.WriteGLB` that writes a normal per vertex, and
  `mesh.MeasureIndexed`, the edge counts and signed volume of an indexed mesh.
- The `render` Rust library links naga 30 (`wgsl-in`, `glsl-out`), already resolved in
  `Cargo.lock` for the vendored `fidget-wgpu`, for the `glsl-es300` target
  (`fidget.GLSLES300`). It adds about 1.9 MB.
- Added `gsl compile -t field` (`compile -t field`, default `<source>.field.json`) and shared
  `internal/fieldbundle` compilation so CLI field bundles and `gsl serve`'s `/api/compile` emit
  identical WGSL, shape, part, slider, UI control, `@scene`, mesh preview grid, audio, and
  structured diagnostic JSON.
- Added generalized left-to-right postfix modifier chaining (`Modifiers []*Modifier`) in
  `parser/internal/parser2`, supporting valid `.member`, `.dp`/`.dtime`/`.d(var)`, and
  `[index]` sequences (such as `m[0][1]`, `pts[0].x`, `body.box[0]`, and `v.d(t)[0]`) while
  rejecting invalid modifier sequences at parse time.
- Added `noise.cellularWalls(size)`, the exact distance to the nearest Voronoi wall
  (https://iquilezles.org/articles/voronoilines/), and the builtins it reads, `worleyWall` and
  `worleyWallFeature`. Unlike `cellularEdges` (F2 − F1, about twice the distance beside a wall), it
  is 1-Lipschitz, so a threshold gives walls of one thickness. Native in the cellular oracle and
  the WGSL emitter; shaders that do not call it are unchanged. `natural.lava`'s cracks,
  `ceramic.crackle`'s lines and the cracked-mud example now use it, so their cracks are one width
  (lava's stand-in coverage is 16.3%, crackle's line share 0.59, re-measured), and the cellular
  noise example shows it beside F2 − F1.
- Added `gsl viewer [part.gsl]` (`compile viewer`, in `cmd/serve/viewer`), which serves the
  WebGPU viewer on a file's folder, or on the examples without one, and opens the default browser
  on it (`?file=` in the viewer picks the file it starts on). The omega-core wheel now ships the
  viewer (`omega_core/viewer`) and the examples (`omega_core/examples`) for it.
- Added `gsl skill` (`compile skill`), Python `omega_core.skill(...)`, and `preamble` package-index
  helpers (`GSLSkillIndex`, `PackageIndexText`, `PackageDescriptiveText`, `PackageSummary`, and
  `PackageNames`) to emit GSL language and per-package reference docs directly from the embedded
  standard library (`stdlib/`), and served `/docs/gsl_description.md` and `/docs/gsl_libraries.md`
  dynamically in `cmd/serve`.
- Added canonical pure-Go oracle structs `meshasset.MeshSdfOracle` and `meshasset.VdbOracle` in
  `program/meshasset/oracle.go`, plus `spinodoid.Baked` and `spinodoid.Oracle` in
  `program/noise/spinodoid/oracle.go`.
- Exported `eval.RenderLitWithLinear` and `eval.LitEnvironment` in `eval/litview.go`.
- Separated pure-Go `eval` result types and helpers (`BoundsResult`, `CertifyResult`,
  `ExtremumResult`, `SurfaceSample`, `VolumeBounds`, `LitView`, `LitOptions`, `SliderRanges`,
  `TopLevelNames`, `TopLevelReturnExprs`, `ComposeSheet`, `ParseView`, `ParseViews`,
  `ViewPresetNames`, and `ParseVec3`) plus `eval/joints` from `//go:build cgo` files so pure-Go
  binaries (`CGO_ENABLED=0`, without linking the native Rust/C++ Fidget library) can use them.

### Changed

- `gsl eval`'s `bounds` op answers with a box proven by interval arithmetic to hold the part
  (`eval.Evaluator.Enclose`, `"proven": true`), where it used to fit one on a grid that missed walls
  thinner than a cell and could fall short of the surface. `cellSize` is then how far the box can
  stand off the part. Where a field's intervals prove nothing (a field divided by its own gradient,
  as `normalizeField` of a TPMS) it answers with the grid's box as before, `"proven": false` and a
  `reason`. `eval.Evaluator.Bounds`, the mesher's box fit and `gsl compile --bbox auto` are unchanged.
- `intersectRound(fields, radius)`, which every `box` is built on, writes its sharp term
  `min(sharp, 1e-30 - radius)` where it wrote `sharp - max(sharp + radius, 0)`. Values are the same,
  and so are gradients at radius 0. Interval arithmetic could not cancel the two `sharp`s, so every
  bound outside a box was off by the box's own width: `bounds` of an 80 mm plate is now proven in
  about 13 thousand evaluations where 600 thousand left it half a millimetre loose, and `volume` at
  the default tolerance takes a quarter of the evaluations. At a radius above 0 the gradient is now
  zero on the level set `sharp = -radius`, inside the part.
- `gsl eval`'s `eval` op defaults `exprs` to the document's returns, as `expr` does for the other ops.
- Updated `cmd/serve/internal/compiler` to assemble GSL sources in a single pass using
  `assembler.Result.AudioReturns` and `assembler/variation` instead of splitting source strings
  and assembling twice, preserving sliders, UI controls, and scene metadata on audio-only models.
- Enforced `go run ./tool/analyze-deps -rules` in `tool/check.sh`, decoupled
  `internal/assembler/topofold` from `internal/eval` and `internal/meshfold`, removed unused
  `internal/pkg`, and narrowed `internal/fidget/environment` to `eval/internal/environment`.
- Restricted `.color` validation in `internal/assembler/propval` and GSL specs to `[r, g, b]`,
  along with a `.material` transparency hint when a 4-element RGBA vector is supplied.
- Updated `mesh.MeshOracles`, `mesh.VdbOracles`, and `mesh.BakeSpinodoids` in `backend/mesh/emit.go`
  along with `tape.MeshOracles`, `tape.VdbOracles`, `tape.GenerateTapeWithSpinodoids`,
  `tape.GenerateTapeWithAppearanceAndSpinodoids`, `tape.StampSpinodoids`, and `tape.EmbedLevelSets`
  in `backend/tape/emit.go` to reference the canonical `meshasset` and `spinodoid` oracle types
  (compatible with existing callers via Go type aliases).

### Deprecated

- Deprecated redundant oracle type aliases in `backend/mesh` and `backend/tape` in favor of single
  canonical definitions in `program/meshasset` and `program/noise/spinodoid`; these aliases are
  scheduled for removal in `0.2.0`:
| Deprecated Alias       | Canonical Type            | Canonical Package Import Path                            |
| :--------------------- | :------------------------ | :------------------------------------------------------- |
| `mesh.MeshSdfOracle`   | `meshasset.MeshSdfOracle` | `gradientcontrol.com/omega/core/program/meshasset`       |
| `tape.MeshSdfOracle`   | `meshasset.MeshSdfOracle` | `gradientcontrol.com/omega/core/program/meshasset`       |
| `mesh.VdbOracle`       | `meshasset.VdbOracle`     | `gradientcontrol.com/omega/core/program/meshasset`       |
| `tape.VdbOracle`       | `meshasset.VdbOracle`     | `gradientcontrol.com/omega/core/program/meshasset`       |
| `mesh.BakedSpinodoid`  | `spinodoid.Baked`         | `gradientcontrol.com/omega/core/program/noise/spinodoid` |
| `tape.SpinodoidOracle` | `spinodoid.Oracle`        | `gradientcontrol.com/omega/core/program/noise/spinodoid` |

### Removed

- Removed `audio.ExtractAudio` from `backend/audio` and deleted the string-based
  `backend/audio/internal/extract` splitter package.

### Fixed

- `shell(d, thickness, bias)` moves the wall as documented: -1 inward, +1 outward. It ran the other
  way. A model that passed a bias gets the opposite wall.
- `gsl eval`'s `volume` op says whether its bracket met the tolerance (`converged`) and, where the
  evaluation budget or the subdivision depth ended it first, which (`reason`). It reported neither.
- The lattice library's comments no longer call TPMS fields unit-normalized. A gyroid's gradient is
  about 1.5 at its surface, so a sheet asked to be 1.0 mm is about 0.64 mm unless the field is
  passed through `normalizeField` first.
- Fixed `topofold` constant evaluation for `uiTransform`-derived expressions using column
  indexing and `vector.multiplyScalar` (e.g. scaled part transforms passed to
  `facePointNormal`).
- Fixed Manifold Dual Contouring (`fidget-mesh`) corner chamfering and octree over-collapse when an
  edge-crossing midpoint lands on an exact `min`/`max` constant tie (`grad == 0`, #38) by evaluating
  the gradient again a hair off the crossing, and marking leaves that still lack a plane normal as
  non-collapsible (`QEF_ERR_INVALID`).
- Fixed `volume` queries without a tolerance (`gsl eval`'s `relativeTolerance`, Python's
  `Document.volume` default) failing with "volume tolerance must be between zero and
  one": `eval.Volume` now reads a tolerance `<= 0` as the default `0.05`, as `surface` and `extremum`
  do.
- Fixed queries that default to the union of a document's returns (`gsl eval` with no `expr`:
  `volume`, `bounds`, `extremum`, `certify`), and `gsl compile --bbox auto`, failing with "failed to
  assemble query" when a comment stood above `return`, or `return` was the first statement after
  `@scene`: `eval.TopLevelReturnExprs` now starts at the `return` keyword (#46).
- Fixed a ternary whose condition varies over space being NaN when the branch it does not take is
  infinite or NaN there (`(p.x > 0) ? p.x : 1 / z`). This affected eval, the meshers, `volume` and
  `certify`, but not the WGSL viewer, and made `unionRoundExact` NaN on the line through both
  shapes' centres. Each branch is now masked with Fidget's `and` instead of being multiplied by its
  0/1 condition (#51).

## [0.1.1] - 2026-11-11

### Added

- Added `gsl eval` (`compile eval`) JSON query CLI (`eval`, `extremum`, `certify`, `bounds`,
  `surface`, `volume`, `describe`, and `render` operations, plus `--stdio` persistent sessions),
  `gsl render` shorthand for `compile -t png`, Python `omega_core.Session` / `omega_core.Document`
  query client (and reference documentation in `python/omega-core/README.md`), and
  `(*eval.Evaluator).RenderViews`.
- Added `STLStats.SignedVolume` in `backend/mesh/measure.go` so `mesh.MeasureClosedSTL` rejects
  inside-out meshes.

### Changed

- Changed `compile -t stl` defaults to `--subdivision 9`, `--algo mdc`, and the `@scene` box
  (`--bbox auto` when no `@scene` is declared), matching the viewer, and bumped default viewer
  export Detail to `9`.

### Fixed

- Fixed marching-cubes triangle winding (`marching_cubes.rs`) so exported meshes and normals face
  outward, and wired the standalone viewer's `Server DC` / `Server MC` export options to `mdc` and
  `marching-cubes` respectively.
- Fixed `compile --bbox auto` clipping thin or tilted geometry by iteratively widening and
  rescanning the search region until the fitted box stops reaching the search boundary.
- Fixed degenerate `0/0` NaN gradients at `sqrt(0)` and NaN QEF vertices from zero-gradient cells
  in Fidget (`fidget-core`, `fidget-jit`, and `fidget-mesh`), keeping shelled exact boxes closed.
- Fixed `eval` query `defs` overrides to match declarations preceded by `@scene(...)` or
  `@range(...)` annotations (replacing slider range annotations so queries can test out-of-range
  values) and ignore `.prop = ...` property statements.

## [0.1.0] - 2026-11-11

- Initial standalone release of `omega-core` (GSL parser, assembler, standard library, evaluator,
  backends, CLI tools, and `omega-core` Python wheel).

[Unreleased]: https://github.com/Gradient-Control-Laboratories/omega-core/compare/v0.3.0...HEAD
[0.3.0]: https://github.com/Gradient-Control-Laboratories/omega-core/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Gradient-Control-Laboratories/omega-core/compare/v0.1.3...v0.2.0
[0.1.3]: https://github.com/Gradient-Control-Laboratories/omega-core/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/Gradient-Control-Laboratories/omega-core/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/Gradient-Control-Laboratories/omega-core/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/Gradient-Control-Laboratories/omega-core/releases/tag/v0.1.0

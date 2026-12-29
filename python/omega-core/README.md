# omega-core

The GSL toolchain from omega-core, packaged as a Python wheel. GSL is omega's language for implicit
(signed-distance) models. The wheel contains the `gsl` command and a Python client, standard library only,
for querying a model's field.

```sh
pip install omega-core
```

## What it does

- **Compile** a GSL model to a WebGPU shader (WGSL), a mesh (STL, 3MF with each body an object in its
  own colour, or GLB with each body a node in its own colour), a picture (PNG), a bytecode tape, Web
  Audio JavaScript, or its AST as JSON. Each comes with a JSON record of the model's sliders, controls and
  scene.
- **Mesh** by dual contouring or marching cubes, at any octree depth, over the `@scene` box, the box the
  field fills, or a box you name.
- **Render** the field itself on the CPU, without meshing it: one or several cameras, on a dark or light
  ground.
- **Query the field**, from the command line as JSON or from Python:
  - values and gradients at points;
  - derivatives in space, in time, and with respect to any slider;
  - a model's sliders and declared names;
  - global extrema;
  - sound proofs that an expression stays above a threshold over a region, for every slider value;
  - the occupied box;
  - points projected onto the surface;
  - a bracketed volume;
  - pictures with sliders set or the part cut open;
  - a mesh of the part as a `.glb`, with what its triangles say of each body;
  - the field as a shader library, in WGSL or GLSL ES 3.00, for a host that draws it itself.

All lengths are millimetres.

## Command line

| Command | Does |
|---|---|
| `gsl compile [flags] part.gsl` | compile to a target (below) |
| `gsl render [flags] part.gsl` | shorthand for `gsl compile -t png` |
| `gsl eval REQUEST.json`, `gsl eval -`, `gsl eval --stdio` | answer field queries as JSON |
| `gsl skill`, `gsl skill NAME...`, `gsl skill --grep TEXT`, `gsl skill --all` | the GSL reference for a model to read (below) |
| `gsl viewer [part.gsl]` | open a model, or the examples, in the interactive WebGPU viewer (below) |
| `gsl export part.gsl... -o dir` | write the viewer and the models as a folder of static web pages, for any web server |
| `gsl fix [-diff] path...` | rewrite GSL files to current syntax; `gsl help fix` lists the fixers |
| `gsl --version`, `gsl help [command]` | the release; a command's help |

`python -m omega_core` runs `gsl` too. The wheel does not include `gsl serve` (the viewer's development server,
which `gsl viewer` replaces here).

### `gsl viewer`

`gsl viewer part.gsl` serves the viewer on `part.gsl`'s folder and opens the default browser on it: the folder's
`.gsl` files are in the viewer's list, its imports are found there, and Save writes back to it. `gsl viewer` alone
opens the examples installed with the package. The viewer needs a browser with WebGPU. It listens on
`127.0.0.1:8080`, or on a free port when that is taken (`-a host:port` names one), prints its address, and runs
until Ctrl-C. `--no-open` prints the address without opening a browser.

### `gsl compile`

| `-t` | Writes | Default output |
|---|---|---|
| `wgsl` (default) | a WebGPU raymarching shader; `--standalone` appends a runner harness | `part.wgsl` |
| `stl` | a binary STL mesh; with several top-level returns, a zip of one STL per body | `part.stl`, or `part.zip` for several bodies |
| `3mf` | one 3MF, each top-level return an object in its own colour | `part.3mf` |
| `glb` | one binary glTF, each top-level return a node in its own colour; millimetres and Z up under a root node that makes them metres and Y up | `part.glb` |
| `png` | a picture of the field, raymarched on the CPU | `part.png` |
| `tape` | the field as a bytecode tape (for Fidget) | `part.tape` |
| `audio` | Web Audio JavaScript for the model's sound | `part.js` |
| `ast` | the linked program as JSON | `part.ast.json` |
| `field` | the field bundle a viewer draws, as one JSON: the WGSL with its shapes, parts, sliders, UI controls, `@scene` and imported meshes' preview grids, the same as `gsl serve`'s `/api/compile` answers. A model with errors gets a bundle listing them (`lineNum`, `column`, `message`), and the command exits 1. No companion JSON: the bundle holds it | `part.field.json` |

General flags:

| Flag | Meaning |
|---|---|
| `-o PATH` | where to write (`-` for stdout) |
| `-m PATH`, `--no-meta` | where to write the companion JSON (sliders, controls, scene, diagnostics), or not at all |
| `-I DIR` | a root for package resolution (repeatable; default: the model's folder) |
| `--time S` | the animation time |
| `-O 0` | debug build: keeps dead code |
| `-v` | verbose |

With no source files, the model is read from stdin.

Mesh flags (`-t stl`, `-t 3mf`, `-t glb`):

| Flag | Default | Meaning |
|---|---|---|
| `--algo` | `certified-mdc` | `certified-mdc` (adaptive isotropic certified MDC with crossing-guarded QEM & isotropic remeshing), `simplex` (quality-guarded simplex mesher with crossing-guarded QEM decimation), `mdc-repair` (`mdc` with its folds repaired), `mdc` (manifold dual contouring: flat faces stay flat, sharp edges sharp) or `marching-cubes` |
| `--remesh-iterations` | `5` | Stage 3 isotropic remeshing iterations for `certified-mdc` (`0` disables Stage 3 for raw Stage 1+2 output) |
| `--crease-angle` | `30` | sharp crease dihedral angle threshold in degrees for `certified-mdc` remeshing |
| `--target-edge-length` | `0` (auto) | target edge length in mm for `certified-mdc` remeshing (`0` derives it automatically) |
| `--remesh-adaptive` | `false` | curvature-adaptive edge sizing for `certified-mdc` remeshing (default: uniform) |
| `--simplify-tol` | auto | post-meshing QEM decimation tolerance in mm for `simplex` (default: 1% of characteristic cell size; `0` disables decimation for raw output) |
| `--coatings`, `--relief` | off | mesh each surface moved by its materials' coatings, or by their relief |
| `--subdivision` | `9` | octree depth: 2^N cells across the box |
| `--bbox` | the `@scene` box | `x0,y0,z0,x1,y1,z1`, or `auto` for the box the field fills. The `@scene` box is an edge of the scene's size centred on the origin; without `@scene`, `auto` is used. |

Picture flags (`-t png`, `gsl render`):

| Flag | Default | Meaning |
|---|---|---|
| `--views` | `iso` | presets (`iso`, `iso-below`, `front`, `back`, `left`, `right`, `top`, `bottom`) or `x,y,z` directions, comma-separated; several tile two across |
| `--size` | `640x480` | each view's size in pixels |
| `--light` | off | a light studio ground instead of the dark canvas |
| `--extent` | `0` | the scene's half-size in mm; 0 frames the geometry |
| `--device` | `trace` | what finds the hits: `trace`, the sphere tracer, or `fidget`, fidget's voxel render with its ambient occlusion |

### `gsl eval`

`gsl eval` answers one JSON request from a file or stdin (`-`). With `--stdio` it answers one request per
line until stdin closes, keeping its evaluator between requests so a repeated question isn't reassembled.
A request names its `op` and its document, by path (`"source"`) or by text (`"code"`):

```json
{"id": 1, "op": "eval", "source": "part.gsl", "exprs": ["body", "body.dp"], "points": [[0, 0, 5]]}
```

| `op` | Fields | Answers |
|---|---|---|
| `eval` | `exprs`, `points` | each expression's value and gradient at each point; `exprs` defaults to the returns |
| `extremum` | `expr`, `region`, `mode` (`min`, `max`, `both`), `tolerance`, `lipschitz` | the global min and/or max, where it is, and a bound that assumes the Lipschitz constant |
| `certify` | `expr`, `region`, `threshold`, `tolerance`, `params` or `overSliders` or `overTolerances` | a sound proof that `expr >= threshold` over the region and the parameter ranges (or every `x.tolerance`), or a box where it fails |
| `bounds` | `expr`, `region`, `resolution` | a box proven to hold all of `expr < 0` (`proven`), or a fit on a grid with the `reason` no proof was had |
| `surface` | `expr`, `points`, `maxIters`, `tolerance` | each point moved onto `expr = 0`, with the normal there |
| `volume` | `expr`, `region`, `relativeTolerance`, `timeLimit` | the volume where `expr < 0`, bracketed; `converged` says the bracket met the tolerance; it stops after `timeLimit` seconds, 10 unless named |
| `describe` | (none) | the sliders and their ranges, top-level names and returns |
| `render` | `out`, `expr`, `views` or `camera`, `width`, `height`, `light`, `extent`, `time`, `device`, `colors`, `noMaterials`, `environment`, `environmentTurn`, `glassSamples`, `buffers` | a PNG at `out`, as `gsl compile -t png` draws it; with `buffers`, its linear images (`depth`, `body`, `glass`, `rgb`, `radiance`) as raw files beside it |
| `mesh` | `out`, `region`, `subdivision`, `algorithm`, `time`, `coatings`, `relief` | a `.glb` at `out`: a node per return, a gradient normal per vertex; and each body's counts and volume |
| `shader` | `target` (`wgsl`, `glsl-es300`), `outDir` | the field as a library a host's shader calls: `gsl_field` and `gsl_march`, a uniform block for time and the sliders, and its textures as files under `outDir` |

- **Condition:** `condition` on `eval`, `extremum`, `certify`, `bounds`, `surface`, `volume` and `mesh` is the
  state of the surfaces it reads: `as-built` (the default: the field as the document builds it), `nominal`
  (each surface moved out by its materials' coatings), `as-made` (by their coatings and their relief, as
  `render` draws it) or `max-material` (coatings on, relief at its peaks). `min-material` is refused: shift the
  claim's band by the surface's `material.reliefDepth`.
- **Responses:** each is `{"id", "ok": true, ...}` or `{"id", "ok": false, "error"}`. A value that is not
  finite is `null`.
- **Exit codes** (one request): 0 answered, 1 the query failed, 2 a malformed request.
- **More detail:** `gsl eval --help`.

### `gsl skill`

`gsl skill` prints the GSL reference, written for a model to read before it writes GSL and generated from
the standard library this release compiles. Without arguments it prints the language, the built-ins, how
packages are referenced and one line per package, about 70 KB. `gsl skill NAME...` prints each name in
full: a package by import path or prefix (`gsl skill builtin wood`), a built-in group (`builtin/mesh`), a
built-in (`length`) or a member (`transform.rotate`, or `unionRound` in every package that has one).
`gsl skill --grep TEXT` lists every built-in and member whose name or doc contains `TEXT`, one line each, and
`gsl skill --all` prints everything, about 470 KB. From Python, `omega_core.skill()`,
`omega_core.skill("wood")` and `omega_core.skill(grep="chamfer")` return the same text.

## Python

```python
import omega_core

with omega_core.Session() as gsl:
    part = gsl.document("part.gsl")
    part.describe().sliders                        # {"skin": (1.2, 4.0)}
    f = part.eval(["body", "body.d(skin)"], points=[(40, 0, 9)], defs="skin = 1.6;")
    f["body"].values[0], f["body"].gradients[0]    # value and (dx, dy, dz) at the point
    part.certify("body", region=(-60, -60, 0, 60, 60, 50), threshold=0, over_sliders=True).verdict
    part.render("cut.png", "max(body, p.y)", views="iso,top", light=True)
```

### `Session`

`omega_core.Session(source_paths=(), program=None)` runs one `gsl eval --stdio` process until `close()`
or the end of the `with` block.

- `source_paths` are its `-I` roots; by default, each document's folder.
- `program` is the `gsl` to run; by default, this package's.

| Method | Returns |
|---|---|
| `document(path)` | a `Document` read from `path` again for each question, so an edit between questions is seen |
| `code(text)` | a `Document` given as its text |
| `request(mapping)` | one raw `gsl eval` request's response, as a dict |
| `close()` | stops the process |

### `Document`

| Method | Returns |
|---|---|
| `describe()` | `Description` |
| `eval(exprs, points, *, defs="", condition="")` (`exprs` `None`: the returns) | `Fields` |
| `extremum(expr=None, *, region, mode="min", tolerance=0, lipschitz=0, defs="", condition="")` | `Extremum` |
| `certify(expr=None, *, region, threshold, tolerance=0, params=None, over_sliders=False, over_tolerances=False, defs="", condition="")` | `Certificate` |
| `bounds(expr=None, *, region=None, resolution=0, defs="", condition="")` | `Bounds` |
| `surface(points, expr=None, *, max_iters=0, tolerance=0, defs="", condition="")` | a tuple of `SurfaceSample` |
| `volume(expr=None, *, region, relative_tolerance=0, defs="", time_limit=0, condition="")` | `Volume` |
| `render(out, expr=None, *, views=None, width=640, height=480, light=False, extent=0, time=0, defs="", camera=None, device="", colors=None, materials=True, environment="", environment_turn=0, glass_samples=0, buffers=())` | `Picture` |
| `mesh(out, *, region=None, subdivision=0, algorithm="", time=0, coatings=False, relief=False, defs="", condition="")` | `Mesh` |
| `shader(target, *, out_dir=None, defs="")` | `Shader` |

A zero `tolerance`, `lipschitz`, `resolution`, `max_iters` or `relative_tolerance` takes the evaluator's
default. `views` is a string as for `--views`, or a list of them; `None` is `iso`. `condition` is as for `gsl eval` (above);
`""` is `as-built`.

`render` draws with the lit CPU renderer, as `gsl compile -t png` does:

- `camera` places one view instead of `views`: `omega_core.Camera.look_at(eye, target, up=(0, 0, 1), fov=50,
  aspect=640/480)`, or orthographic with `half_height=` in mm. It draws the box of half-size `extent` about
  the origin, so it needs `extent`.
- `device` is `"trace"` (the sphere tracer, the default) or `"fidget"` (fidget's voxel render), as
  `--device`.
- `colors` are the bodies' `(r, g, b)` in 0..1 where the document authors no colour; `materials=False` draws
  without its materials.
- `environment` is a viewer lighting preset (`"Viewer"`, `"Softbox"`, `"Overcast"`, `"Horizon"`), turned
  `environment_turn` degrees. `glass_samples` is how many rays a rough glass interface takes (0: 4).
- `buffers` also writes each view's linear images beside the PNG, from the same render, as raw
  little-endian files (`cut.depth.raw`, or `cut.2.depth.raw` for the second view): `depth` (float32 mm along
  the camera's forward axis), `body` (int32, the index of the body hit, 0 for none), `glass` (uint8),
  `rgb` (3 float32, tone-mapped linear colour) and `radiance` (3 float32, before tone mapping). Each is 0
  where nothing is hit. `RenderBuffer.read()` gives the values without numpy; with numpy,
  `numpy.fromfile(b.path, b.dtype).reshape(height, width, b.components)`.

```python
cam = omega_core.Camera.look_at((60, -80, 50), (0, 0, 0))
pic = part.render("part.png", camera=cam, extent=40, buffers=["depth", "body"])
depth, body = pic.buffers            # one view: one RenderBuffer per name, in the order asked
pic.bodies                           # {1: "plated", 2: "shaft"}: the body each index in the body buffer is
```

### Results

All results are frozen dataclasses of floats and tuples (and one dict, `Picture.bodies`).

| Type | Fields |
|---|---|
| `Description` | `sliders` (`{name: (min, max)}`), `names`, `returns` |
| `Fields` | the `Field`s an eval asked for, by place or by expression (`f["body"]`) |
| `Field` | `expr`; `type` (the GSL type, `"num"` for a scalar); `values[i]` and `gradients[i]` at point `i`: a float and a `(dx, dy, dz)` for a scalar, a tuple of them per component for a vector |
| `Extremum` | `min` and `min_at`, `max` and `max_at`; `min_conditional_bound` and `max_conditional_bound`; `min_converged` and `max_converged`; `assumed_lipschitz`, `tolerance`, `evals` |
| `Certificate` | `verdict` (`"proven"`, `"disproven"` or `"indeterminate"`) and `.proven`; `counter_box`, `counter_upper` and `counter_params` where it fails; `reason`, `worst_box`, `worst_lower` and `worst_params` when undecided; `params`, `region_lower`, `region_upper`, `evals` |
| `Bounds` | `found`, `bbox_min`, `bbox_max`, `cell_size`, `resolution`; `proven`, and the `reason` when not; `min_value` and `min_at`, the least sample; `evals` |
| `SurfaceSample` | `point`, `normal`, `value`, `converged` |
| `Volume` | `lower_mm3`, `upper_mm3`, `evals`; `converged`, and the `reason` when not |
| `Picture` | `path`, the sheet's `width` and `height` in pixels, and the file's `bytes`; with `buffers` asked for, its `buffers` and `bodies` (`{index: name}`, the body each index in the `body` buffer is) |
| `RenderBuffer` | `view` (from 1), `name`, `path`, `format` (`"float32"`, `"int32"`, `"uint8"`), `components`, `size` (`(width, height)`); `dtype` (numpy's spelling) and `read()` |
| `Camera` | `eye`, `right`, `up`, `forward`, `tan_fov`, `ortho`; `Camera.look_at(...)` makes one |
| `Mesh` | `path`, the `region` meshed, its `bodies` (`MeshBody`: `name`, `index`, `vertices`, `triangles`, `open_edges`, `non_manifold_edges`, `volume_mm3`), and the file's `bytes` |

A question that fails raises `omega_core.EvalError` in the compiler's words.

`omega_core.skill(*names, everything=False, grep="")` is the text `gsl skill` prints (above); `grep` that
matches nothing gives `""`.

`omega_core.executable()` is the path to the bundled `gsl`; it raises `FileNotFoundError` on a platform
the wheel was not built for. `omega_core.version()` is the release, such as `"0.3.0"`.

## Conventions

- **Expressions:** an `expr` is any GSL expression in the document's scope. When omitted, it is the union
  of the document's returns; `render` instead draws each return in its own colour.
- **`defs`:** GSL statements for one question only. One that names a declared name, `@range` sliders
  included, replaces it for that question (`"skin = 1.6;"`), even outside the slider's range.
- **Derivatives:** `f.dp` (space), `f.dtime` (time) and `f.d(var)` (a top-level scalar, such as a slider)
  are expressions like any other. `-f.d(var) / length(f.dp)` is how fast the surface moves along its
  normal as `var` grows.
- **Regions:** `(x0, y0, z0, x1, y1, z1)` in mm. `extremum`, `certify` and `volume` need one, because a
  proof's region is part of its claim.
- **Numbers:** values are float32, as the evaluator computes them. A value that is not finite is `None`.
- **What each answer guarantees:**
  - `certify` is a sound proof by interval arithmetic.
  - `extremum`'s sample is a true value of the field, but its bound holds only under the Lipschitz
    constant it assumed (1 unless given). That is correct for a distance field, and wrong for a sum of two
    fields, a lattice, or a blend that overstates distance. To claim a minimum, certify it.
  - `bounds` is a proof when it says `proven`: nothing of the part lies outside the box, which stands off it
    by at most `cell_size`. Otherwise it is a fit on a grid that can miss a thin wall and fall a cell short
    of the surface, and `reason` says why (`unbounded` intervals, as a field divided by its own gradient
    has; `loose` ones, as an angle folded with `atan` has across its seam; or `budget`).
  - `volume`'s bracket always holds. `converged` says whether it is as narrow as was asked; it stops after 10
    seconds unless given a longer `time_limit`, and `reason` is then `time`.

## Platforms

Each wheel holds `gsl`, `compile` and `fix` (what `gsl fix` runs) for one platform: macOS 11+ (arm64,
x86_64), Linux with glibc 2.28+ (x86_64, aarch64), Linux with musl 1.2+, such as Alpine (x86_64, aarch64), and
Windows 10+ (x86_64). `compile` links omega's render library statically, so no program loads anything but the
system's libraries; on musl it links the C++ library in too, so Alpine needs nothing installed.

## Building

You need an omega-core checkout with its submodules (`git submodule update --init --recursive`), plus
Go, Rust, CMake and Python's `build` package:

```sh
tool/build-wheel.sh          # builds the programs into target/static/bin, then the wheel into dist/
```

The wheel's version is omega-core's own (`internal/version/version.go`). CI
(`.github/workflows/wheels.yml`) builds and tests every platform's wheel and publishes them to PyPI.

## Licence

omega-core and this launcher are MIT. The programs link code under other licences:

- the Go and Rust standard libraries, three Go modules, about 200 Rust crates, and egui's default fonts;
- omega's render library, with Fidget and dynasm (MPL-2.0), OpenVDB and oneTBB (Apache-2.0), Imath and
  c-blosc (BSD-3-Clause), and zlib.

`omega_core/licenses/THIRD_PARTY_LICENSES.txt` in the wheel lists every one with its licence text. The
build writes it from the sources it built (`tool/third_party_licenses.py`), and no wheel is built without
it. The MPL-2.0 source is omega-core's repository at the commit named in the wheel's
`omega_core/_bin/manifest.json`, together with crates.io.

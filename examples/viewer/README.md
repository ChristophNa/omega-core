# GSL Interactive WebGPU Example Viewer

An interactive WebGPU 3D viewport and live GSL code editor for the `omega-core` SDK, served by the
local `gsl serve` HTTP server (`cmd/serve`).

## Quickstart

From the `omega-core` repository root, build and launch the viewer server:

```bash
./tool/build-cmds.sh
./bin/gsl serve --open
```

Or run directly with `go run`:

```bash
go run ./cmd/serve --open
```

The `--open` (`-o`) flag tells `serve` to automatically open `http://127.0.0.1:8080`
in your default WebGPU-capable browser (Chrome 113+, Edge 113+, or Safari 18+ on macOS Sequoia).

## Features

- **Unified Top Bar**:
  - **Code Toggle**: Slide out the 50% width CodeMirror 6 GSL/WGSL editor (`GSL` and `WGSL` tabs,
    line-wrap toggle, and built-in GSL language/library reference).
  - **Example Selector**: Switch between any `.gsl` file in `examples/` or its folders (up to two
    deep, such as `material/debug/`; the menu groups them by folder) and immediately compile and
    render it.
  - **Save As**: When you modify an example (via the code editor, parameter sliders, 3D gizmos,
    mesh imports, or surface point picking), click **Save As** to save a new `.gsl` file into
    `examples/`, or into an existing folder of it by naming the path (`material/brick_copy.gsl`).
- **WebGPU Raymarching Viewport (`render/`)**:
  - Multi-tier rendering (**Simple**, **Full** PBR with environment lighting, refractions, and
    surface displacement, and progressive **Trace** path tracing).
  - Interactive 3D gizmos (`@point`, `@direction`, `@transform`, `@spline`) and orthographic /
    perspective orientation gizmo.
  - Surface picking tools on the left canvas toolbar to insert `[x, y, z]` points or
    `[x, y, z], [nx, ny, nz]` point + normal pairs directly at the editor cursor.
- **Inspector Panels (`panels/`)**:
  - **Parameters**: Live sliders for `.min`/`.max` variables and color chips for `@color` controls
    that update uniforms at 60 FPS and rewrite GSL source spans, with the animation transport at
    the bottom: a `time` range, rewind / play-pause / fast-forward, the end time, and the
    synthesized Web Audio volume for programs with `audio(...)` outputs. A document's
    `@caption("text", start, end [, fade])` lines show at the bottom of the canvas as the clock
    passes through them (`ui/captions.js`). A document's `@duration(seconds)` sets the end time
    and the `time` range, and the clock starts over there.
  - **Imports**: Drag-and-drop `.stl` or `.obj` files to render hybrid B-rep meshes alongside
    implicit SDFs.
  - **Scene**: The bounding box size and grid spacing in mm; a document's `@scene` directive sets
    them, and the Section ranges follow the size.
  - **Render**: Select viewer resolution, rest rendering tier, environment preset, detail threshold,
    and high-sample PNG render jobs.
  - **Section**: Slice the SDF field along an arbitrary plane with isolevel contours and
    adjustable model/section opacity.
  - **Bodies**: Every body the document returns with its visibility, color and surface; picking a
    color or a swatch from the material catalog writes the `.color` / `.material` lines into the
    GSL source, and the palette strip sets the viewer's default colors.
  - **Export**: Server-side Dual Contouring / Marching Cubes export (`POST /api/mesh`) with live
    stage progress, as 3MF (each body an object in its Bodies-panel color), GLB (each body a node in
    its Bodies-panel color) or STL (a zip of one STL per body when several are shown). Only the bodies
    the Bodies panel shows are exported. `Image (PNG)` path traces the view in the background or,
    with Render `As drawn`, saves it at once as the viewer draws it, captions included. `Video (MP4)`
    draws the view in the browser from time 0 to the document's `@duration`, or to the end time
    without one, at 1/4, 1/2 or 1× the view's size and 30 frames a second, with its captions and
    sound (`render/gsl-video.js`). The view is held while it runs, and the Export button cancels it.

## Static Export

`gsl export` writes the viewer as a folder that any static web server can host, with no `gsl serve`
behind it:

```bash
./bin/gsl export examples/mechanical/gears.gsl examples/proof/can.gsl -o site
```

The folder holds this viewer's files and, under `models/`, each document's source with the field it
compiles to (the bundle `/api/compile` answers). The page draws what the viewer draws, and its
sliders, gizmos, time, sections and render settings work, since those only set shader uniforms. It
compiles nothing, so the code panel is read-only and Save As, Imports, Export, Materials and Help
are not offered. Several documents share the one page: the menu lists them, and `?file=can.gsl`
on the address opens one, and adding `&embed` hides the menu, for a page set into another as a
frame. `&play` starts the animation clock as the page opens, and `&play=hover` starts it when the
pointer first comes over the page. Browsers start audio only after a click, tap or key press, so
the sound plays at once if the reader has already clicked somewhere on the page, and otherwise
joins at their first click or key. With `&embed`, a running clock pauses once less than half of
the view is on screen and runs on when half of it is back, unless the reader paused it. `&transport` puts a video's controls along the bottom of the
view (play / pause, a scrubber, the time, and a speaker for a program with sound, which turns the
sound on or mutes it) and keeps the Parameters panel shut,
`&renderScale=0.5` opens the page at half resolution, and `&fullscreenScale=0.25` draws at a
quarter while the page is full screen (each one of the Render panel's resolutions). Browsers do not
load the page from a `file://` address.

The Export panel's `Web page (.zip)` format downloads the same folder for the open document, as the
editor shows it, saved or not (`POST /api/export`). Unzip it onto a web server.

## Directory Layout

- `index.html`, `main.js`, `style.css`: Top-level application shell and panel wiring.
- `host.js`: The viewer's host, the HTTP `/api/*` client: where documents come from, what compiles
  them and where they are saved. `host-static.js` answers the same calls from files beside the page
  and compiles nothing; `gsl export` saves it as `host.js` (see Static Export). A host's
  `attach(page)` is where it adds to the page; `main.js` calls it once the panels are up.
- `render/`: Three.js/WebGPU raymarching viewport (`viewer.js`), TSL/WGSL render graph, shading,
  glass, displacement, path tracing, 3D gizmos, and audio worklet processor.
- `panels/`: Inspector panel controllers and styles (`slider-panel`, `mesh-import`, `export-panel`,
  `detail-slider`, `body-panel` with `body-palette`, `material-grid`, `material-assign` and
  `finish-tint`).
- `materials/`: The swatch catalog the Bodies panel reads (`catalog.json`, the swatch sheet, and the
  large previews), generated from the `@material` / `@finish` annotations in `stdlib/`.
- `ui/`: Shared UI widgets (`event-manager`, `notification`, `error`, `progress-bar`, `panel-resize`,
  `tooltip`).
- `editor/`: CodeMirror 6 GSL/WGSL editor, syntax diagnostics, search panel, and buffer tabs.
- `docs/`: Built-in GSL language guide and standard library reference viewer.
- `lib/`: Bundled browser dependencies (Three.js WebGPU/TSL, CodeMirror 6, `three-mesh-bvh`,
  Manifold).

# FEA-Ready Implicit Meshing Architecture & Empirical Findings

This document is the canonical engineering reference for surface meshing in
`omega-core`. It consolidates:

1. Our hard requirements for downstream Finite Element Analysis (FEA) surface meshes.
2. The exact geometric failure modes observed in Dual Contouring (DC), Manifold Dual
   Contouring (MDC), and Simplex Marching Tetrahedra (`ISO_SIMPLEX`).
3. Side-by-side empirical benchmarks comparing Matt Keeter's original `libfive`
   meshers (`DC`, `Simplex`, `Hybrid`), `fidget` (`mdc`, `mdc-repair`), and the
   earlier Simplex + QEM experiments (PRs #8–#12 and closed PR #14), explaining
   **which approaches were ruled out and why**.
4. The agreed greenfield target architecture (**Option A**: Adaptive Certified
   Hybrid Contouring + Crossing-Guarded Feature-Preserving QEM & Isotropic
   Remeshing), verification harness, and implementation milestones.

Any human engineer or autonomous agent working on meshing in this repository
should read this document before modifying `third_party/fidget/fidget-mesh/` or
`internal/rust/render/`.

---

## 1. Hard Requirements for FEA Surface Meshes

Downstream tetrahedral volume meshers (Gmsh, Netgen, TetGen, CalculiX, OpenFOAM)
and CAD inspections require **every** exported surface mesh to satisfy all of the
following invariants simultaneously:

| Requirement | Target / Gate | Verified By |
|---|---|---|
| Watertight & 2-manifold | `0` open edges, `0` non-manifold edges, `0` flipped edges | `tool/meshreview`, `internal/meshcheck` |
| Crossing-free | `0` exact triangle-triangle self-intersections | `internal/meshcheck.Crossings` (exact Shewchuk `orient3d`) |
| Non-degenerate | `0` collapsed / zero-area triangles; finite aspect ratios | `tool/meshreview` |
| Sharp CAD creases | Sharp 90° edges & curved intersections stay razor-sharp (`~0.00 mm` deviation, no chamfering or sawtoothing) | Minimal repros #1 & #2 |
| Smooth fillets | No spikes, ticks, pinholes, or faceted ridges across fillets (`R = 2–3 mm`) | Minimal repro #2 |
| FEA element quality | Homogeneous, curvature-graded triangles (high min angle, low max aspect ratio — no `0.00°` slivers or long flat-face fans) | Stage 3 remeshing |
| Adaptive resolution | Coarse on flat faces, fine only on curved/sharp/problematic cells — **no uniform-depth grid everywhere** | Stage 1 adaptive octree |

---

## 2. Failure Mode Taxonomy

### 2.1 Why Standard Dual Contouring (`libfive` DC / `fidget` `mdc`) Crosses

Dual Contouring samples inside/outside signs at grid corners, finds surface crossings
and normals along sign-changing edges, places one QEF vertex per cell (or one per
topological sheet in Manifold Dual Contouring), and connects neighboring cells across
sign-changing edges with dual quads.

Outside a tiny fraction (`< 0.5%`) of cells, DC/MDC produces **outstanding CAD
geometry**: razor-sharp `0.0000 mm` edges, regular quad-derived triangles, smooth
fillets, and natural octree adaptivity. However, it has four well-understood failure
modes:

1. **Corner blindness (sub-cell thin walls vanish):** A wall thinner than a cell can
   pass between grid corners with no corner sign change, disappearing silently while
   remaining watertight.
2. **Unbounded QEF extrapolation / scale-invariant slivers:**
   In [examples/proof/sliver_rim.gsl](../../examples/proof/sliver_rim.gsl) (and
   [examples/mechanical/bolt_seat_sliver.gsl](../../examples/mechanical/bolt_seat_sliver.gsl)),
   a counterbore starts flush with a flat boss face that meets a `3 mm` blend, leaving
   a crescent sliver that thins continuously to thickness `0` (a knife edge). Inside
   any cell spanning the sliver tip, two nearly-opposite faces enter the same cell
   while the tiny end face is missed. The QEF shoots the cell vertex outside its
   valid neighborhood, overtaking adjacent vertices and folding the dual quad over
   itself (**self-intersection**).
   - **Critical insight:** A zero-angle sliver is **scale-invariant**. Locally
     refining the octree shrinks the cell around the exact same wedge geometry —
     refinement alone can *never* eliminate crossings on a knife-edge sliver.
3. **Tilted sharp edges & tight feature transitions:**
   In [examples/proof/inner_fillet_pocket.gsl](../../examples/proof/inner_fillet_pocket.gsl),
   a `3 mm` step fillet meets a `1 mm` flat land immediately before a sharp `90°`
   pocket rim (`R = 2 mm` corner). When a cell spans both the fillet curvature and
   the sharp rim — or when one cell sees two planes and its neighbor sees only one —
   the QEF vertex can cross past its neighbor's quad plane.
   - Unlike scale-invariant slivers, finite-thickness transitions *do* benefit from
     targeted local refinement, because refining puts the fillet and pocket rim into
     separate cells.
4. **Octree cell merging folds:** Merging 8 fine cells into 1 coarse cell near curved
   transitions can place the merged vertex such that the incident fan folds back onto
   neighboring faces.

Note also why `fidget`'s `mdc-repair` pass is **not sufficient**: it only perturbs
vertices attached to locally backward-facing normals ("folded triangles"), which
misses crossings where two valid sheets pierce each other without flipping normal
sign (leaving `28` crossings on `conrod_cap` at depth 8 and `2` on `conrod_rod` at
depth 7).

---

### 2.2 Why 48-Tet Simplex (`ISO_SIMPLEX`) + Greedy QEM Was Ruled Out

Earlier work (PRs #8–#12 on `main`, and the closed PR #14 experiment) implemented a
bounded-QEF 48-tetrahedra Simplex mesher inspired by Matt Keeter (SIGGRAPH 2020)
with exact Shewchuk snapping (`snap_alpha = 0.05`), uniform-depth `EMPTY` halo, and
crossing-guarded QEM decimation.

That implementation **did** achieve `0` crossings, `0` collapsed triangles, and
watertight 2-manifoldness across all test shapes, including full `conrod.gsl`.
However, side-by-side inspection against `libfive` DC / `fidget` `mdc` revealed
**three structural defects** that make 48-tet Simplex + greedy QEM unsuitable for
FEA-grade CAD surfaces:

1. **Cell-margin blunting (`margin_mu = 0.10`):** Locking QEF vertices inside
   `[0.10, 0.90]^3` forbids **48.8% of every 3D cell** (`1 - 0.8^3`) and **36% of
   every 2D face** (`1 - 0.8^2`) from holding a sharp edge. Whenever a sharp CAD rim
   passes within `0.10 * h` of a cell wall, its vertex is forced inward, visibly
   chamfering and sawtoothing sharp edges (`0.08–0.17 mm` deviation vs DC's
   `0.0000 mm`).
2. **Tetrahedral edge interpolation bevels sharp features:** In Dual Contouring,
   every mesh vertex *is* a cell's QEF feature vertex. In 48-tet Marching Tetrahedra,
   unless the cell QEF vertex lands squarely on `f = 0` and snaps, Marching
   Tetrahedra cuts across tet edges by linear interpolation, producing a `15x–30x`
   denser irregular mesh with sub-cell sawtooth ridges.
3. **Greedy QEM destroys element uniformity:** Decimating `90%+` of a noisy 48-tet
   mesh by geometric quadric error collapses flat regions into long, stretched fan
   triangles while leaving irregular, faceted clusters on fillets (`56.1°` max fillet
   dihedral vs DC's `33.1°`).
4. **Even Matt Keeter's original `libfive` Simplex (`-alg 1`) fails badly on both
   minimal repros:** Using unconstrained `1e-9` margins + floating-point snapping
   inside 48 tets produces **48–308 crossings, 3,700–18,800 non-manifold edges, and
   7,500–41,000 collapsed triangles** with visible spikes and pinholes. The crisp,
   sharp edges people associate with `libfive` actually come from **`libfive` Dual
   Contouring (`-alg 0`)**, *not* `libfive` Simplex.

**Decision:** Do **not** continue tuning 48-tet Simplex (`margin_mu`, QEM heuristics,
or raw MT edge flips) as the primary FEA mesher. Keep the existing `simplex` backend
working as a verified fallback until the new mesher supersedes it, and build the
greenfield architecture below.

---

## 3. Empirical Benchmarks

All runs below used identical tapes/fields and exact crossing detection via
`internal/meshcheck.Crossings`.

### 3.1 Minimal Repro 1 — Sliver + Sharp Curved Rim

Source: [examples/proof/sliver_rim.gsl](../../examples/proof/sliver_rim.gsl)
(`bbox 2,14,-13,28,40,13`, depth 6 → `0.406 mm` cubic cell):

| Algorithm | Tris | Non-manif | Collapsed | Crossings | Min Angle | Max AR | Runtime | Sharp Rim Quality |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| `libfive` DC (`-alg 0`) | 6,260 | 0 | 0 | **0** | 0.23° | — | — | Crisp single QEF rim |
| `libfive` Simplex (`-alg 1`) | 140,764 | 15,161 | 31,736 | **105** | 0.00° | — | — | Jagged spikes (`180°` folds) |
| `libfive` Simplex (unmerged) | 421,284 | 18,888 | 41,403 | **92** | 0.00° | — | — | Jagged spikes (`180°` folds) |
| `libfive` Hybrid (`-alg 2`) | 410,304 | 49,522 | 289,229 | **6** | 0.00° | — | — | Rim ticks (`180°` folds) |
| `fidget` `mdc` | 3,284 | 0 | 0 | **2** | 0.00° | — | — | Crisp |
| `fidget` `mdc-repair` | 3,284 | 0 | 0 | **0** | 0.46° | — | — | **0.0085 mm** crease dev |
| Closed PR #14 `simplex` (raw) | 302,500 | 0 | 0 | **0** | 0.04° | — | — | 0.0996 mm (`~12x` rougher) |
| Closed PR #14 `simplex` (dec) | 2,986 | 0 | 0 | **0** | 0.81° | — | — | 0.0996 mm (`~12x` rougher) |
| **`certified-mdc` (Stage 1+2 raw, `--remesh-iterations 0`)** | 25,092 | 0 | 0 | **0** | 0.29° | 341.5 | 0.72s | **0.0021 mm** crease med |
| **`certified-mdc` (Stage 1+2+3, default)** | 24,430 | 0 | 0 | **0** | **20.10°** | **3.8** | 11.60s | **0.000001 mm** crease med |
| **`certified-mdc` (Stage 1+2+3, `--remesh-adaptive`)** | 6,188 | 0 | 0 | **0** | **12.18°** | **5.9** | 2.77s | Crisp (`< 0.015 mm`) |

Depth scaling (`go run ./tool/meshreview -bbox 2,14,-13,28,40,13 examples/proof/sliver_rim.gsl`, `0` open/non-manifold/flipped/collapsed/folds/crossings on every row):

| Mode & Depth | Tris | Crossings | Min Angle | Max AR | Runtime |
|---|---:|---:|---:|---:|---:|
| `certified-mdc` raw (`--remesh-iterations 0`) d6 / d7 / d8 | 25,092 / 98,880 / 391,960 | **0 / 0 / 0** | 0.29° / 0.03° / 0.01° | 341.5 / 3,484 / 7,607 | 0.72s / 2.24s / 8.70s |
| `certified-mdc` default (Stage 1+2+3) d6 / d7 / d8 | 24,430 / 96,866 / 384,768 | **0 / 0 / 0** | **20.10° / 12.53° / 14.26°** | **3.8 / 7.1 / 4.6** | 11.60s / 25.09s / 129.94s |
| `certified-mdc` `--remesh-adaptive` d6 / d7 / d8 | 6,188 / 24,724 / 97,938 | **0 / 0 / 0** | **12.18° / 11.58° / 9.31°** | **5.9 / 7.1 / 6.6** | 2.77s / 7.41s / 32.52s |

### 3.2 Minimal Repro 2 — Conrod Inner Step-Fillet + Pocket Corner

Source: [examples/proof/inner_fillet_pocket.gsl](../../examples/proof/inner_fillet_pocket.gsl)
(`bbox 0,-35,-35,70,35,35`, depth 6 → `1.094 mm` cubic cell, matching full `conrod` d7):

| Algorithm | Tris | Non-manif | Collapsed | Crossings | Min Angle | Max AR | Runtime | Fillet Max Dih | Pocket Rim Dev (`med`) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `libfive` DC (`-alg 0`) | 5,444 | 0 | 0 | **0** | — | — | — | **33.1°** | **0.0000 mm** |
| `libfive` Simplex (`-alg 1`) | 115,208 | 8,318 | 14,029 | **308** | — | — | — | 180.0° | Pinholes + rim bumps |
| `fidget` `mdc-repair` | 3,514 | 0 | 0 | **0** | — | — | — | **33.1°** | **0.0000 mm** |
| Closed PR #14 `simplex` (dec) | 7,644 | 0 | 0 | **0** | — | — | — | **56.1°** | 0.0229 mm |
| **`certified-mdc` (Stage 1+2 raw, `--remesh-iterations 0`)** | 17,596 | 0 | 0 | **0** | 0.00° | 404,164 | 0.49s | **19.64°** | **0.000004 mm** |
| **`certified-mdc` (Stage 1+2+3, default)** | 29,850 | 0 | 0 | **0** | **25.58°** | **3.4** | 10.22s | **11.93°** | **0.000000 mm** |
| **`certified-mdc` (Stage 1+2+3, `--remesh-adaptive`)** | 17,186 | 0 | 0 | **0** | **21.74°** | **3.7** | 4.13s | **18.20°** | **0.000000 mm** |

Depth scaling (`go run ./tool/meshreview -bbox 0,-35,-35,70,35,35 examples/proof/inner_fillet_pocket.gsl`, `0` defects on every row):

| Mode & Depth | Tris | Crossings | Min Angle | Max AR | Runtime |
|---|---:|---:|---:|---:|---:|
| `certified-mdc` raw (`--remesh-iterations 0`) d6 / d7 / d8 | 17,596 / 42,788 / 140,358 | **0 / 0 / 0** | 0.00° / 0.27° / 0.06° | 404,164 / 347.9 / 1,504 | 0.49s / 0.94s / 8.94s |
| `certified-mdc` default (Stage 1+2+3) d6 / d7 / d8 | 29,850 / 32,772 / 131,118 | **0 / 0 / 0** | **25.58° / 27.29° / 14.46°** | **3.4 / 3.3 / 5.4** | 10.22s / 9.86s / 45.60s |
| `certified-mdc` `--remesh-adaptive` d6 / d7 / d8 | 17,186 / 17,542 / 39,308 | **0 / 0 / 0** | **21.74° / 22.54° / 11.67°** | **3.7 / 4.0 / 5.4** | 4.13s / 4.64s / 19.38s |

### 3.3 Full Connecting Rod (`examples/mechanical/conrod.gsl`)

| Algorithm & Grid | Body | Tris | Collapsed | Crossings | Min Angle | Max AR | Runtime |
|---|---|---:|---:|---:|---:|---:|---:|
| `fidget` `mdc` d7 | cap / rod | 11,926 / 36,552 | 0 / 0 | **55 / 160** | 0.12° / 0.00° | 734 / 172,668 | — |
| `fidget` `mdc-repair` d7 | cap / rod | 11,926 / 36,552 | 0 / 0 | **0 / 2** | 0.12° / 0.29° | 734 / 258 | — |
| `fidget` `mdc` d8 | cap / rod | 20,294 / 64,184 | 0 / 0 | **28 / 72** | 0.18° / 0.05° | 458 / 1,575 | — |
| `fidget` `mdc-repair` d8 | cap / rod | 20,294 / 64,184 | 0 / 0 | **28 / 0** | 0.18° / 0.05° | 458 / 1,575 | — |
| `libfive` DC cubic d7 (`1.45 mm`) | cap / rod | 5,748 / 14,848 | 0 / 0 | **0 / 0** | 0.08° / 0.00° | 1,401 / 8.8e7 | — |
| `libfive` DC cubic d8 (`0.73 mm`) | cap / rod | 20,876 / 55,444 | 0 / 0 | **0 / 20** | 0.21° / 0.00° | 300 / 8.8e6 | — |
| `libfive` DC tight d6 (`0.44 mm`) | cap / rod | 11,244 / 26,984 | 0 / 2 | **0 / 44** | 0.12° / 0.00° | 805 / `+Inf` | — |
| `libfive` DC tight d7 (`0.22 mm`) | cap / rod | 42,020 / 101,012 | 0 / 12 | **24 / 118** | 0.10° / 0.00° | 598 / `+Inf` | — |
| `libfive` DC tight d8 (`0.11 mm`) | cap / rod | 161,356 / 392,812 | 0 / 5 | **48 / 378** | 0.07° / 0.00° | 1,160 / 8.3e9 | — |
| Closed PR #14 `simplex` d7 | cap / rod | 6,380 / 18,990 | 0 / 0 | **0 / 0** | 0.80° / 1.28° | 73 / 51 | — |
| Closed PR #14 `simplex` d8 | cap / rod | 11,960 / 41,048 | 0 / 0 | **0 / 0** | 0.16° / 0.21° | 364 / 273 | — |
| **`certified-mdc` raw (`--remesh-iterations 0`) d6** | cap / rod | 6,068 / 17,920 | 0 / 0 | **0 / 0** | 0.79° / 1.30° | 110.6 / 79.9 | 1.44s |
| **`certified-mdc` raw (`--remesh-iterations 0`) d7** | cap / rod | 13,428 / 47,296 | 0 / 0 | **0 / 0** | 0.00° / 0.00° | 50,442 / 4.07e6 | 3.07s |
| **`certified-mdc` raw (`--remesh-iterations 0`) d8** | cap / rod | 39,228 / 119,564 | 0 / 0 | **0 / 0** | 1.05° / 0.02° | 77.8 / 3,758 | 4.98s |
| **`certified-mdc` default (Stage 1+2+3) d6** | cap / rod | 9,892 / 26,568 | 0 / 0 | **0 / 0** | **25.77° / 24.00°** | **4.0 / 3.7** | 11.48s |
| **`certified-mdc` default (Stage 1+2+3) d7** | cap / rod | 20,050 / 72,880 | 0 / 0 | **0 / 0** | **20.90° / 20.09°** | **3.3 / 4.3** | 29.63s |
| **`certified-mdc` default (Stage 1+2+3) d8** | cap / rod | 33,028 / 129,028 | 0 / 0 | **0 / 0** | **16.73° / 18.32°** | **4.6 / 3.5** | 62.38s |
| **`certified-mdc` `--remesh-adaptive` d6** | cap / rod | 11,820 / 42,800 | 0 / 0 | **0 / 0** | **20.79° / 21.16°** | **4.2 / 3.8** | 15.02s |
| **`certified-mdc` `--remesh-adaptive` d7** | cap / rod | 14,862 / 55,722 | 0 / 0 | **0 / 0** | **19.09° / 15.99°** | **4.0 / 4.4** | 25.78s |
| **`certified-mdc` `--remesh-adaptive` d8** | cap / rod | 16,068 / 64,866 | 0 / 0 | **0 / 0** | **11.61° / 12.76°** | **6.1 / 6.1** | 20.83s |

Note: `Max AR` in this table follows `tool/meshreview`'s strict altitude ratio
`max_edge / min_altitude` (`2 / sqrt(3) ≈ 1.155` for an equilateral triangle);
all `certified-mdc` rows have `0` open edges, `0` non-manifold edges, `0`
flipped edges, `0` collapsed triangles, `0` isolated folds, and `0` exact
crossings.

**Spatial clustering of `libfive` DC crossings on `conrod.gsl`:**
100% of `libfive` DC's self-intersections fall into the exact two geometries isolated
by our minimal repros:
- Bolt-seat counterbore sliver rim (`(x = ±13..17, y = ±22..27, z = ±5..6.6)`): all
  20 crossings in `cubic d8 rod` and all 24 in `tight d7 cap`.
- Inner step-fillet / pocket rim (`(x ≈ 31, z = ±7)` and `(x ≈ 101.5, z = ±7)`): all
  44 crossings in `tight d6 rod` and all 118 in `tight d7 rod`.

---

## 4. Target Architecture (Option A)

**Goal:** Keep 100% of Dual Contouring's sharpness, smoothness, speed, and adaptivity;
make 0 self-intersections an **enforced geometric invariant** (even on scale-invariant
slivers); and finish with a feature-preserving QEM + isotropic remeshing pass that
delivers FEA-grade homogeneous triangles.

```text
Implicit SDF f(x), ∇f(x)
        │
        ▼
┌───────────────────────────────────────────────────────────────────────┐
│ Stage 1: Adaptive Isotropic Manifold Dual Contouring (MDC)            │
│  • 2:1 balanced cubic adaptive octree (coarse flats, fine curves)     │
│  • Targeted local refinement up to d_max on high-residual /           │
│    multi-sheet / crossing cells                                       │
│  • Sharp QEF inside [ε, 1-ε]^3 (ε ≈ 1e-4) → 0.0000 mm sharp edges     │
└───────────────────────────────────┬───────────────────────────────────┘
                                    │ (~99.5% of quads already clean)
                                    ▼
┌───────────────────────────────────────────────────────────────────────┐
│ Stage 2: Cell-Contained Crossing Guarantee (Ju & Udeshi 2006)         │
│  • Exact Shewchuk orient3d local crossing audit on all dual quads     │
│  • Clean quads (~99.5%): kept verbatim as DC quads                    │
│  • Crossing quads (~0.5%, incl. scale-invariant slivers at d_max):    │
│    split around grid edge-crossing points p_e so every triangle lies  │
│    strictly inside its own convex cell C, and pull v_C along          │
│    v_centroid -> v_qef into the strictly non-crossing kernel of ∂C    │
│  • Hard post-condition: 0 crossings, 0 collapsed, 2-manifold closed   │
└───────────────────────────────────┬───────────────────────────────────┘
                                    │ (clean, sharp, 0-crossing CAD mesh)
                                    ▼
┌───────────────────────────────────────────────────────────────────────┐
│ Stage 3: Crossing-Guarded Feature-Preserving QEM + Isotropic Remesh   │
│  3a. Planar-quadric QEM pre-pass (preserve topology, normals, crease, │
│      quality threshold, exact local crossing guard)                   │
│  3b. Botsch & Kobbelt 4-op isotropic remeshing (split, collapse,      │
│      flip toward valence 6, tangential smooth) with:                  │
│      1. Crease lock (dihedral > crease_angle_deg; slide along curve)  │
│      2. Implicit Newton projection onto f(x) = 0 (and crease line)    │
│      3. Exact Shewchuk orient3d local crossing guard on every edit    │
└───────────────────────────────────────────────────────────────────────┘
        │
        ▼
FEA-Ready Surface Mesh (0 crossings, sharp creases, homogeneous tris)
```

### 4.1 Stage 1 — Adaptive Isotropic Manifold Dual Contouring

- **Isotropic cubic cells:** Always pad the target bounding box to a cube so every
  octree cell has `1:1:1` aspect ratio (eliminating the anisotropic "pancake cell"
  artifacts seen in earlier non-cubic runs).
- **Adaptive 2:1 balanced octree:** Do **not** refine to a uniform depth everywhere.
  Subdivide only where:
  - interval evaluation indicates the cell is ambiguous (`AMBIGUOUS`), and
  - either the cell depth is `< d_base`, or (up to `d_max = d_base + 2`) the cell has
    high QEF residual, multiple disconnected sign components, or a flagged local
    crossing from Stage 2.
  Enforce 2:1 balance across faces/edges so coarse-to-fine transitions have a simple,
  finite set of boundary configurations.
- **Manifold sheet separation (Schaefer et al. 2007):** One QEF vertex per connected
  component of the cell's sign-change graph so thin sheets never pinch into
  non-manifold vertices.
- **Unblunted QEF placement:** Solve the exact sharp-feature QEF with boundary clamp
  `[ε, 1-ε]^3` (`ε = 1e-4`), *not* `0.10`. When a cell has rank-deficient normals
  (e.g., flat face or nearly antiparallel sliver planes), bias the nullspace toward
  the cell's edge-crossing mass point (SVD threshold tuned so nearly-parallel sliver
  planes do not extrapolate wildly).

### 4.2 Stage 2 — Cell-Contained Crossing Guarantee (Ju & Udeshi 2006)

Why this is **not** a heuristic or "whack-a-mole" patch:

- **Theorem (Cell Containment):** If every triangle generated for cell `C` connects
  only vertices strictly inside `int(C)` to surface crossing points `p_e` on the
  boundary `∂C` (and face-interior vertices on `∂C` for ambiguous faces), then every
  triangle lies completely inside the convex cell `C`. Because distinct octree leaves
  have disjoint interiors (`int(C_1) ∩ int(C_2) = ∅`), **two triangles from different
  cells cannot intersect each other in exact arithmetic.**
- **Local visibility kernel (intra-cell guarantee):** Inside a single flagged cell
  `C`, each sheet forms a cone from its interior vertex `v_C` to a simple closed
  boundary loop `L ⊂ ∂C` (typically `3–12` edges). Checking whether `v_C` introduces
  any self-intersection or inverted triangle inside `C` requires testing only those
  `3–12` local triangles with exact Shewchuk `orient3d`.
  - Binary-search `t ∈ [0, 1]` along `v(t) = (1 - t) * v_safe + t * v_qef` to keep
    `v_C` as close as possible to the sharp QEF optimum while staying strictly inside
    the non-crossing kernel.
  - If two sheets inhabit the same cell `C` and their cones intersect, locally refine
    `C` once (up to `d_max`); if still multi-sheet at `d_max`, separate their interior
    vertices into disjoint half-spaces (each toward its own loop centroid) or apply a
    cell-local primal triangulation inside `C` alone.
- **Fast hybrid activation:** Because `~99.5%` of MDC dual quads already have `0`
  crossings, run an exact spatial-hash / BVH crossing audit first and apply
  cell-contained splitting **only** to the small connected neighborhood of cells
  involved in a crossing (plus their face-adjacent cells so boundary edges match
  watertightly). Thus `~99.5%` of the mesh stays pure, crisp MDC, while `100%` of the
  output is certified `0`-crossing by exact arithmetic.

### 4.3 Stage 3 — Crossing-Guarded Feature-Preserving QEM & Isotropic Remeshing

Stage 3 mirrors the proven PyMeshLab FEA pipeline (`planarquadric` QEM followed by
crease-preserving isotropic explicit remeshing), upgraded with exact implicit
projection and exact crossing guards:

```python
# Reference PyMeshLab pipeline that produced FEA-ready meshes on CAD parts:
# 1. meshing_decimation_quadric_edge_collapse(
#        targetfacenum=..., preserveboundary=True, preservenormal=True,
#        preservetopology=True, planarquadric=True, qualitythr=...,
#        optimalplacement=True)
# 2. meshing_isotropic_explicit_remeshing(
#        iterations=..., targetlen=..., adaptive=...,
#        checksurfdist=True, maxsurfdist=..., featuredeg=crease_angle_deg)
```

Translated to pure Rust with access to the exact GSL field `f(x), ∇f(x)`:

1. **Stage 3a — Planar-Quadric QEM Pre-Pass (optional / configurable):**
   - Collapses ultra-short edges and redundant flat-face triangulation while enforcing:
     - `preserve_topology` (link condition, 2-manifold)
     - `preserve_normal` (reject flips / large normal rotation)
     - `planar_quadric` + `quality_threshold` (prevent skinny/sliver triangles)
     - **Crease preservation:** edges with dihedral `>= crease_angle_deg` (default
       `30°`) are tagged as sharp features; a crease vertex may only collapse along
       its crease edge, and corners (3+ incident crease edges) are pinned.
     - **Exact crossing guard:** every candidate collapse verifies that the new
       1-ring creates `0` crossings against the local triangle BVH/hash.
2. **Stage 3b — Botsch & Kobbelt Isotropic Explicit Remeshing (`N` iterations):**
   Given target edge length `L` (constant or curvature-adaptive `L(x)` bounded by
   `[L_min, L_max]`):
   - **Split** edges longer than `(4/3) * L`; project the new midpoint onto `f = 0`
     (or along the 1D crease curve if splitting a sharp crease edge).
   - **Collapse** edges shorter than `(4/5) * L` (skipping corners; allowing crease
     vertices to collapse only along the crease; rejecting collapses that create
     edges `> (4/3) * L`, flip normals, or violate the exact crossing guard).
   - **Flip** non-crease interior edges that improve vertex valence toward `6` (and
     strictly respect normal deviation, min-angle quality, and exact crossing guard).
   - **Tangential smooth** non-corner vertices:
     - Smooth interior vertices tangentially toward their 1-ring area-weighted
       centroid, then project back onto `f(x) = 0` via 2–3 damped Newton steps
       `p ← p - (f(p) / |∇f(p)|^2) * ∇f(p)` (reject if step exceeds `max_surf_dist`
       or fails exact crossing guard).
     - Smooth crease vertices strictly along the tangent of their two incident crease
       edges, then re-project onto the 2-plane sharp-edge intersection via local
       2-plane Newton/QEF (keeping `0.0000 mm` crease fidelity!).

**Why having the implicit field makes Stage 3 strictly stronger than PyMeshLab:**
PyMeshLab's `checksurfdist` can only bound drift against the *input triangle mesh*
(which still has discretization error) and cannot guarantee 0 self-intersections. In
`omega-core`, every remesh operation projects directly onto the true analytical
implicit surface `f(x) = 0` AND is guarded by exact `orient3d` crossing predicates.

---

## 5. Verification Harness & Implementation Milestones

### 5.1 Standard Audit Command & Curated Engineering Corpus

Every meshing PR must be verified with the repo's Go audit tool (`tool/meshreview`),
which compiles `.gsl` files (or the canonical 19-file / 21-body engineering corpus
defined in `internal/meshcheck/corpus.go`) to welded indexed `.obj` meshes, writes a
Markdown summary report (`<out>/report.md`), and fails if any body has holes,
non-manifold edges, flipped edges, collapsed triangles, isolated folds, or exact
crossings:

```bash
CARGO_BUILD_JOBS=4 ./tool/build-fidget.sh --no-prompt && ./tool/build-cli.sh

# Full canonical engineering corpus (8 primitives + 3 repros + 8 real CAD parts)
go run ./tool/meshreview -out tmp/meshreview

# Named corpus subset (primitive, repro, engineering, or comma-separated names)
go run ./tool/meshreview -corpus primitive,repro -out tmp/meshreview
go run ./tool/meshreview -corpus conrod -out tmp/meshreview

# Explicit file invocations (still supported verbatim)
go run ./tool/meshreview -algo certified-mdc -subdivision 6 -bbox 2,14,-13,28,40,13 \
    -out tmp/review examples/proof/sliver_rim.gsl
go run ./tool/meshreview -algo certified-mdc -subdivision 6 -bbox 0,-35,-35,70,35,35 \
    -out tmp/review examples/proof/inner_fillet_pocket.gsl
go run ./tool/meshreview -algo certified-mdc -subdivision 7 \
    -out tmp/review examples/mechanical/conrod.gsl
```

#### Canonical Engineering Corpus Baseline (`certified-mdc` Stage 1+2+3 default)

Measured via `go run ./tool/meshreview -out tmp/corpus-full` (`0` open, `0` non-manifold,
`0` flipped, `0` collapsed, `0` isolated folds, `0` exact crossings on all 21 bodies):

| Body | Cat | Depth | Tris | Min Ang | p01 Ang | Max AR | p99 AR | Edge CV | p95 Err (mm) | Inv | >10° | >20° | Stage 1+2 | Stage 3 | Total |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| [cube](../../examples/proof/cube.gsl) | primitive | 5 | 3,444 | 41.13° | 43.34° | 2.00 | 1.78 | 0.073 | 5.72e-6 | 0 | 0.00% | 0.00% | 0.08s | 0.65s | 0.91s |
| [tilted_cube](../../examples/proof/tilted_cube.gsl) | primitive | 5 | 7,692 | 17.03° | 34.50° | 5.85 | 2.20 | 0.102 | 3.81e-6 | 0 | 0.40% | 0.38% | 0.26s | 1.48s | 2.04s |
| [cylinder](../../examples/proof/cylinder.gsl) | primitive | 5 | 3,494 | 26.45° | 35.74° | 3.03 | 2.08 | 0.099 | 3.81e-6 | 0 | 0.00% | 0.00% | 0.07s | 1.11s | 1.41s |
| [tilted_cylinder](../../examples/proof/tilted_cylinder.gsl) | primitive | 5 | 7,792 | 1.44° | 30.78° | 54.28 | 2.48 | 0.109 | 3.81e-6 | 0 | 0.60% | 0.44% | 0.69s | 2.72s | 3.73s |
| [tilted_wedge_60](../../examples/proof/tilted_wedge_60.gsl) | primitive | 5 | 8,244 | 2.66° | 30.80° | 22.84 | 2.46 | 0.120 | 2.86e-6 | 3 | 1.48% | 0.99% | 0.24s | 1.51s | 1.96s |
| [tilted_wedge_30](../../examples/proof/tilted_wedge_30.gsl) | primitive | 5 | 56,702 | 1.64° | 37.77° | 52.05 | 2.09 | 0.109 | 2.50e-6 | 47 | 0.97% | 0.83% | 0.86s | 16.97s | 18.08s |
| [tilted_wedge_10](../../examples/proof/tilted_wedge_10.gsl) | primitive | 5 | 187,604 | 1.23° | 37.49° | 47.40 | 2.08 | 0.107 | 1.91e-6 | 190 | 1.44% | 1.33% | 5.34s | 77.92s | 83.55s |
| [tilted_wedge_05](../../examples/proof/tilted_wedge_05.gsl) | primitive | 5 | 161,032 | 0.01° | 30.33° | 7558.41 | 2.55 | 0.121 | 1.58e-6 | 286 | 3.34% | 2.94% | 16.72s | 62.14s | 79.14s |
| [sliver_rim](../../examples/proof/sliver_rim.gsl) | repro | 6 | 24,430 | 20.10° | 41.61° | 3.80 | 1.82 | 0.076 | 1.34e-5 | 0 | 0.01% | 0.01% | 0.45s | 10.13s | 10.82s |
| [inner_fillet_pocket](../../examples/proof/inner_fillet_pocket.gsl) | repro | 6 | 29,850 | 25.58° | 37.54° | 3.41 | 2.09 | 0.130 | 2.00e-5 | 0 | 0.13% | 0.00% | 0.43s | 8.68s | 9.28s |
| [bolt_seat_sliver](../../examples/mechanical/bolt_seat_sliver.gsl) | repro | 6 | 17,488 | 15.06° | 35.29° | 4.66 | 2.13 | 0.103 | 1.72e-5 | 0 | 0.05% | 0.03% | 0.44s | 7.63s | 8.44s |
| [conrod](../../examples/mechanical/conrod.gsl) (`rod`) | engineering | 7 | 72,880 | 20.09° | 35.57° | 4.30 | 2.12 | 0.101 | 7.25e-5 | 0 | 0.19% | 0.01% | 1.54s | 21.88s | 23.43s |
| [conrod](../../examples/mechanical/conrod.gsl) (`cap`) | engineering | 7 | 20,050 | 20.90° | 36.98° | 3.29 | 2.17 | 0.123 | 1.81e-5 | 0 | 0.42% | 0.04% | 0.54s | 5.65s | 6.20s |
| [aerospace_bracket](../../examples/assemblies/aerospace_bracket.gsl) | engineering | 4 | 4,968 | 1.49° | 11.25° | 38.60 | 5.65 | 0.229 | 3.62e-5 | 11 | 8.13% | 4.43% | 0.24s | 1.47s | 2.22s |
| [crank](../../examples/shaft/crank.gsl) | engineering | 6 | 18,684 | 10.67° | 35.25° | 6.31 | 2.16 | 0.102 | 3.62e-5 | 2 | 1.38% | 0.03% | 1.72s | 7.21s | 10.79s |
| [pinion](../../examples/shaft/pinion.gsl) | engineering | 6 | 80,160 | 2.57° | 33.47° | 22.73 | 2.33 | 0.121 | 3.15e-5 | 4 | 6.90% | 0.61% | 4.74s | 23.51s | 30.43s |
| [turned](../../examples/shaft/turned.gsl) | engineering | 6 | 5,948 | 21.98° | 29.84° | 3.38 | 2.40 | 0.125 | 2.43e-5 | 0 | 0.00% | 0.00% | 0.12s | 1.18s | 2.87s |
| [blended](../../examples/shaft/blended.gsl) | engineering | 6 | 11,566 | 27.32° | 35.89° | 3.41 | 2.26 | 0.119 | 2.48e-5 | 0 | 2.38% | 0.03% | 0.42s | 3.27s | 5.76s |
| [gears](../../examples/mechanical/gears.gsl) (`gear1`) | engineering | 6 | 77,352 | 6.90° | 31.99° | 11.84 | 2.42 | 0.118 | 5.06e-5 | 1 | 4.26% | 0.71% | 5.09s | 20.95s | 26.04s |
| [gears](../../examples/mechanical/gears.gsl) (`gear2`) | engineering | 6 | 108,036 | 0.61° | 32.18° | 93.62 | 2.37 | 0.115 | 6.19e-5 | 4 | 4.17% | 0.71% | 6.28s | 36.85s | 43.13s |
| [ball_and_post](../../examples/blends/ball_and_post.gsl) | engineering | 6 | 10,906 | 7.77° | 40.77° | 8.15 | 1.95 | 0.100 | 1.05e-5 | 0 | 0.08% | 0.01% | 1.22s | 2.72s | 4.35s |

Analytical primitive recovery baseline (known tilted-feature defects tracked in `#24`
are ratcheted in `internal/meshcheck/corpus.go` and enforced by `TestRun_STL_EngineeringCorpus`):

| Primitive | Off-Plane >10° | Off-Plane >20° | Max Corner Err (mm) | Rim Med / Max Err (mm) | Apex Max X / Blunting (mm) |
|---|---:|---:|---:|---:|---:|
| `cube` | 0 | 0 | 0.0004 | — | — |
| `tilted_cube` | 31 | 29 | 0.7066 | — | — |
| `cylinder` | 0 | 0 | — | 0.000001 / 0.000006 | — |
| `tilted_cylinder` | 47 | 34 | — | 0.000001 / 0.250867 | — |
| `tilted_wedge_60` | 122 | 79 | 0.3545 | — | 6.0000 / 0.0000 |
| `tilted_wedge_30` | 545 | 442 | 0.1804 | — | 6.0000 / 0.0000 |
| `tilted_wedge_10` | 2,672 | 2,369 | 0.4273 | — | 5.9930 / 0.0070 |
| `tilted_wedge_05` | 5,306 | 4,425 | 0.1731 | — | 5.9939 / 0.0061 |

#### Repeatable `conrod.gsl` Quality & Runtime Benchmark

Run the repeatable `conrod` benchmark before and after meshing changes to verify there
is no runtime or quality regression:

```bash
go test -bench=BenchmarkConrod -benchtime=1x -run='^$' -v ./cmd/compile
```

Reference baseline (AMD Ryzen AI Max Pro 390, default `certified-mdc` Stage 1+2+3):

| Benchmark | Depth | Total Wall Time | Rod (S1+2 / S3) | Cap (S1+2 / S3) | Total Tris | Worst Min Ang | Worst Max AR |
|---|---:|---:|---:|---:|---:|---:|---:|
| `BenchmarkConrodCertifiedMDC_D6` | 6 | `11.41s` | `0.57s / 7.29s` | `0.24s / 2.81s` | 36,472 | 24.00° | 4.02 |
| `BenchmarkConrodCertifiedMDC_D7` | 7 | `30.13s` | `1.98s / 21.73s` | `0.42s / 5.28s` | 92,930 | 20.09° | 4.30 |

### 5.2 Acceptance Gates for the New Pipeline

All three benchmark parts (`sliver_rim.gsl`, `inner_fillet_pocket.gsl`, and
`conrod.gsl` at depths 6, 7, and 8), plus the existing 19-shape exact crossing suite:

1. **Topology & crossings (hard gate):** `0` open edges, `0` non-manifold edges, `0`
   flipped edges, `0` collapsed triangles, **`0` exact crossings**.
2. **Sharp CAD fidelity:**
   - `inner_fillet_pocket.gsl` (`1.09 mm` cell): pocket rim median deviation
     `< 0.005 mm` (matching DC's `0.0000 mm` rather than Simplex's `0.023–0.077 mm`).
   - `sliver_rim.gsl` (`0.41 mm` cell): counterbore rim median crease deviation
     `< 0.015 mm` (matching `mdc-repair`'s `0.0085 mm` rather than Simplex's
     `0.100 mm`).
3. **Fillet smoothness:** `inner_fillet_pocket.gsl` step-fillet max dihedral
   `<= 35°` (`0` edges `> 45°`, no pinholes or ticks).
4. **FEA element quality (after Stage 3):**
   - `min_angle >= 15°` (target `>= 20°` outside unavoidable sub-cell knife-edge tips).
   - `max_aspect_ratio <= 10` (target `<= 5` on `conrod.gsl`).
   - Homogeneous element size distribution across flat faces and fillets.

### 5.3 Suggested Issue Breakdown

To keep every PR small, reviewable, and independently testable:

- **Milestone 1 (Stage 1 + 2 core in `fidget-mesh`):** Adaptive isotropic 2:1 MDC +
  Ju & Udeshi cell-contained splitting and exact-predicate visibility-kernel pullback
  for crossing cells. Verified on `sliver_rim.gsl`, `inner_fillet_pocket.gsl`, the
  19-shape suite, and `conrod.gsl` (`0` crossings, `~0.00 mm` sharp rims, smooth
  fillets).
- **Milestone 2 (Stage 3a + 3b in `fidget-mesh`):** Crossing-guarded feature-preserving
  planar-quadric QEM + Botsch & Kobbelt isotropic remeshing with crease lock and
  implicit `f(x) = 0` Newton projection. Verified for FEA element uniformity, min
  angle, max AR, sharp-crease retention, and `0` crossings.
- **Milestone 3 (CLI & default promotion):** Wire options (`--algo`, target edge
  length / crease angle / remesh iterations) through `internal/rust/render` and
  `cmd/gsl`, run full benchmarks, and promote the new pipeline to default.

---

## 6. References

- Ju, T., Losasso, F., Schaefer, S., & Warren, J. (2002). *Dual Contouring of
  Hermite Data.* ACM SIGGRAPH 2002.
- Botsch, M., & Kobbelt, L. (2004). *A Remeshing Approach to Multiresolution
  Modeling.* Symposium on Geometry Processing (SGP 2004).
- Ju, T., & Udeshi, T. (2006). *Intersection-Free Contouring on an Octree Grid.*
  Pacific Graphics / The Visual Computer.
- Schaefer, S., Ju, T., & Warren, J. (2007). *Manifold Dual Contouring.* IEEE TVCG.
- Garland, M., & Heckbert, P. S. (1997). *Surface Simplification Using Quadric Error
  Metrics.* ACM SIGGRAPH 1997.
- Shewchuk, J. R. (1997). *Adaptive Precision Floating-Point Arithmetic and Fast
  Robust Geometric Predicates.* Discrete & Computational Geometry.
- Keeter, M. J. (2020). *Massively Parallel Rendering of Complex Closed-Form
  Implicit Surfaces.* ACM SIGGRAPH 2020 (`libfive`).

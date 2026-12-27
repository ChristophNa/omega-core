//! Parallel uniform-depth Simplex Octree with 1-cell `EMPTY` halo and
//! integer-keyed shared scaffold vertices.
//!
//! Adapts the simplex octree vertex scaffold (8 corners + 12 edge vertices +
//! 6 face vertices + 1 cell vertex per active cell) from Matt Keeter's
//! SIGGRAPH 2020 paper (*Massively Parallel Rendering of Complex Closed-Form
//! Implicit Surfaces*, ACM Trans. Graph. 39(4), 2020) and `libfive`, keeping
//! cells at uniform leaf depth with a 1-cell `EMPTY` halo around `AMBIGUOUS`
//! leaves so neighboring cells never mismatch in depth during surface
//! extraction and snapping.

use super::qef::SimplexQef;
use crate::ProgressSink;
use fidget_core::{
    eval::Function,
    render::{CancelToken, RenderHandle, RenderHints, ThreadPool},
    shape::{
        BoundShape, Shape, ShapeBulkEval, ShapeBulkEvalError,
        ShapeTracingEval, ShapeTracingEvalError, ShapeVars,
    },
    types::{Grad, Interval},
};
use rayon::prelude::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};

/// Default safe interior margin `mu` for Invariant 1 bounded QEF placement.
pub const DEFAULT_MARGIN_MU: f64 = 0.10;

/// Default near-vertex snapping fraction `alpha` for Invariant 2 surface
/// snapping.
pub const DEFAULT_SNAP_ALPHA: f64 = 0.05;

/// Maximum supported octree depth (21 bits per packed doubled grid coordinate:
/// `2 * 2^19 = 2^20 < 2^21`).
pub const MAX_SIMPLEX_DEPTH: u8 = 19;

/// Chunk size for bulk slice evaluation (`GradSliceEval` / `FloatSliceEval`).
const EVAL_CHUNK_SIZE: usize = 4096;

/// Settings for building a [`SimplexGrid`].
pub struct SimplexSettings<'a> {
    /// Depth to subdivide the octree (`2^depth` uniform cells per axis).
    pub depth: u8,

    /// Transform mapping canonical `[-1, 1]^3` grid coordinates to model space.
    pub world_to_model: nalgebra::Matrix4<f32>,

    /// Optional canonical clip box `(min, max)` within `[-1, 1]^3`.
    ///
    /// When set, octree nodes and 1-cell halo neighbors lying completely
    /// outside `[min, max]` are pruned while preserving the grid's exact cell
    /// aspect ratio (enabling exact `1:1:1` isotropic cubic cells over
    /// anisotropic world bounding boxes).
    pub clip_canonical: Option<([f32; 3], [f32; 3])>,

    /// Safe interior margin `mu` in `(0.0, 0.5)` for bounded QEF placement
    /// (default [`DEFAULT_MARGIN_MU`] = `0.10`).
    pub margin_mu: f64,

    /// Near-vertex snapping fraction `alpha` used during surface extraction
    /// (default [`DEFAULT_SNAP_ALPHA`] = `0.05`).
    pub snap_alpha: f64,

    /// Thread pool for parallel evaluation (`None` runs single-threaded).
    pub threads: Option<&'a ThreadPool>,

    /// Cancellation token to abort grid construction.
    pub cancel: CancelToken,

    /// Optional progress callback invoked as `(completed, total)` during
    /// octree subdivision.
    pub progress: Option<ProgressSink>,
}

impl Default for SimplexSettings<'_> {
    fn default() -> Self {
        Self {
            depth: 3,
            world_to_model: nalgebra::Matrix4::identity(),
            clip_canonical: None,
            margin_mu: DEFAULT_MARGIN_MU,
            snap_alpha: DEFAULT_SNAP_ALPHA,
            threads: Some(&ThreadPool::Global),
            cancel: CancelToken::new(),
            progress: None,
        }
    }
}

/// Classification of a uniform-depth cell in the 1-cell neighborhood of the
/// surface.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CellKind {
    /// Leaf cell at `depth` whose interval contains `0.0`.
    Ambiguous,
    /// Immediate 26-neighbor of an [`Ambiguous`](Self::Ambiguous) cell that is
    /// strictly empty (`f > 0`), materialized at matching `depth` so boundary
    /// scaffold vertices have complete uniform-depth tet stars.
    EmptyHalo,
    /// Immediate 26-neighbor of an [`Ambiguous`](Self::Ambiguous) cell that is
    /// strictly filled (`f < 0`).
    Filled,
}

/// Unique integer key for a shared scaffold vertex in doubled grid coordinates.
///
/// For cell `(ix, iy, iz)` and local offset `(dx, dy, dz)` in `{0, 1, 2}^3`,
/// the key is `(2 * ix + dx, 2 * iy + dy, 2 * iz + dz)`:
/// - Even coordinate (`0` or `2`): fixed on a cell corner/boundary plane.
/// - Odd coordinate (`1`): interior of an edge, face, or cell.
///
/// Adjacent cells automatically compute identical keys for shared corners
/// (up to 8 cells), edges (up to 4 cells), and faces (up to 2 cells).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct VertexKey {
    /// Doubled X coordinate in `0..=2 * 2^depth`.
    pub x: u32,
    /// Doubled Y coordinate in `0..=2 * 2^depth`.
    pub y: u32,
    /// Doubled Z coordinate in `0..=2 * 2^depth`.
    pub z: u32,
}

impl VertexKey {
    /// Constructs a new doubled grid vertex key.
    #[inline]
    pub const fn new(x: u32, y: u32, z: u32) -> Self {
        Self { x, y, z }
    }

    /// Returns the subspace dimension: `0` = corner, `1` = edge, `2` = face,
    /// `3` = cell interior.
    #[inline]
    pub const fn subspace_dim(self) -> u8 {
        ((self.x & 1) + (self.y & 1) + (self.z & 1)) as u8
    }

    /// Returns `[free_x, free_y, free_z]` where `true` indicates an odd
    /// (interior) coordinate.
    #[inline]
    pub const fn free_axes(self) -> [bool; 3] {
        [(self.x & 1) != 0, (self.y & 1) != 0, (self.z & 1) != 0]
    }

    /// Packs the key into a `u64` ordered lexicographically by `(z, y, x)`.
    #[inline]
    const fn pack(self) -> u64 {
        ((self.z as u64) << 42) | ((self.y as u64) << 21) | (self.x as u64)
    }

    /// Unpacks a `u64` created by [`Self::pack`].
    #[inline]
    const fn unpack(packed: u64) -> Self {
        const MASK: u64 = (1 << 21) - 1;
        Self {
            x: (packed & MASK) as u32,
            y: ((packed >> 21) & MASK) as u32,
            z: ((packed >> 42) & MASK) as u32,
        }
    }
}

/// Packs cell coordinates `[ix, iy, iz]` ordered by `(iz, iy, ix)`.
#[inline]
const fn pack_coord(c: [u32; 3]) -> u64 {
    ((c[2] as u64) << 42) | ((c[1] as u64) << 21) | (c[0] as u64)
}

/// Unpacks a cell coordinate packed by [`pack_coord`].
#[inline]
const fn unpack_coord(packed: u64) -> [u32; 3] {
    const MASK: u64 = (1 << 21) - 1;
    [
        (packed & MASK) as u32,
        ((packed >> 21) & MASK) as u32,
        ((packed >> 42) & MASK) as u32,
    ]
}

/// A shared scaffold vertex in a [`SimplexGrid`].
#[derive(Copy, Clone, Debug)]
pub struct SimplexVertex {
    /// Unique doubled integer grid key.
    pub key: VertexKey,
    /// Implicit field value evaluated at `pos`.
    pub value: f32,
    /// Whether the vertex is strictly inside (`value < 0.0`).
    pub inside: bool,
    /// Vertex position in model space (`f64`).
    pub pos: [f64; 3],
}

/// A materialized leaf cell (`Ambiguous` or `EmptyHalo`) in a [`SimplexGrid`].
#[derive(Copy, Clone, Debug)]
pub struct SimplexCell {
    /// Integer cell coordinates `[ix, iy, iz]` in `[0, 2^depth)^3`.
    pub coord: [u32; 3],
    /// Classification (`CellKind::Ambiguous` or `CellKind::EmptyHalo`).
    pub kind: CellKind,
    /// Shared vertex IDs into [`SimplexGrid::vertices`] for all 27 local
    /// scaffold positions `(dx, dy, dz)` in `{0, 1, 2}^3`, indexed as
    /// `dz * 9 + dy * 3 + dx`.
    pub verts: [usize; 27],
}

impl SimplexCell {
    /// Returns the shared vertex ID at local offset `(dx, dy, dz)` in
    /// `{0, 1, 2}^3`.
    #[inline]
    pub const fn vertex(&self, dx: usize, dy: usize, dz: usize) -> usize {
        self.verts[dz * 9 + dy * 3 + dx]
    }
}

/// Local vertex indices in `0..27` for the 48 positively-oriented tetrahedra
/// decomposing a canonical cell (`(dx, dy, dz)` -> `dz * 9 + dy * 3 + dx`).
///
/// Each entry is `[v_corner, v_a, v_b, v_cell]` where `{v_a, v_b}` is
/// `{v_edge, v_face}` ordered so `det[v_a - v_0, v_b - v_0, v_3 - v_0] > 0`.
const CELL_48_TETS: [[u8; 4]; 48] = build_cell_48_tets();

const fn build_cell_48_tets() -> [[u8; 4]; 48] {
    const PERMS: [([usize; 3], i32); 6] = [
        ([0, 1, 2], 1),
        ([1, 2, 0], 1),
        ([2, 0, 1], 1),
        ([0, 2, 1], -1),
        ([2, 1, 0], -1),
        ([1, 0, 2], -1),
    ];

    const fn local_idx(d: [usize; 3]) -> u8 {
        (d[2] * 9 + d[1] * 3 + d[0]) as u8
    }

    let mut out = [[0u8; 4]; 48];
    let mut t = 0usize;
    let mut corner_bits = 0usize;
    while corner_bits < 8 {
        let cx = if (corner_bits & 1) != 0 { 2 } else { 0 };
        let cy = if (corner_bits & 2) != 0 { 2 } else { 0 };
        let cz = if (corner_bits & 4) != 0 { 2 } else { 0 };
        let sx = if cx == 0 { 1 } else { -1 };
        let sy = if cy == 0 { 1 } else { -1 };
        let sz = if cz == 0 { 1 } else { -1 };
        let corner_sign = sx * sy * sz;

        let c = [cx, cy, cz];
        let v_corner = local_idx(c);
        let v_cell = local_idx([1, 1, 1]);

        let mut p = 0usize;
        while p < 6 {
            let (axes, perm_sign) = PERMS[p];
            let mut e = c;
            e[axes[0]] = 1;
            let mut f = e;
            f[axes[1]] = 1;

            let v_edge = local_idx(e);
            let v_face = local_idx(f);

            if corner_sign * perm_sign > 0 {
                out[t] = [v_corner, v_edge, v_face, v_cell];
            } else {
                out[t] = [v_corner, v_face, v_edge, v_cell];
            }
            t += 1;
            p += 1;
        }
        corner_bits += 1;
    }
    out
}

/// Linear frame derived from `world_to_model` so QEF planes are solved in
/// scaled-canonical coordinates with true physical edge lengths and physical
/// gradient angles.
#[derive(Copy, Clone, Debug)]
struct TransformFrame {
    /// `world_to_model` promoted to `f64`.
    mat: nalgebra::Matrix4<f64>,
    /// Physical length of each canonical axis vector `||A e_k||`.
    axis_scale: [f64; 3],
    /// Unit physical direction vectors `b_hat_k = (A e_k) / ||A e_k||`.
    axis_dir: [[f64; 3]; 3],
    /// Whether `det(A) < 0` (reflection, requiring flipped tet orientation).
    flip_orientation: bool,
    /// Minimum physical cell edge length at `depth`.
    min_cell_extent: f64,
}

impl TransformFrame {
    fn from_matrix(m: &nalgebra::Matrix4<f32>, depth: u8) -> Self {
        let mat = m.cast::<f64>();
        let w = if mat[(3, 3)].abs() > 1e-30 {
            mat[(3, 3)]
        } else {
            1.0
        };
        let a = nalgebra::Matrix3::new(
            mat[(0, 0)] / w,
            mat[(0, 1)] / w,
            mat[(0, 2)] / w,
            mat[(1, 0)] / w,
            mat[(1, 1)] / w,
            mat[(1, 2)] / w,
            mat[(2, 0)] / w,
            mat[(2, 1)] / w,
            mat[(2, 2)] / w,
        );

        let mut axis_scale = [1.0; 3];
        let mut axis_dir = [[0.0; 3]; 3];
        for k in 0..3 {
            let col = a.column(k);
            let len = col.norm();
            if len > 1e-30 {
                axis_scale[k] = len;
                axis_dir[k] = [col[0] / len, col[1] / len, col[2] / len];
            } else {
                axis_scale[k] = 1.0;
                axis_dir[k][k] = 1.0;
            }
        }

        let cell_h = 2.0 / ((1u64 << depth) as f64);
        let min_cell_extent = axis_scale
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
            * cell_h;

        Self {
            mat,
            axis_scale,
            axis_dir,
            flip_orientation: a.determinant() < 0.0,
            min_cell_extent,
        }
    }

    /// Maps a canonical `[-1, 1]^3` point to model space.
    #[inline]
    fn canonical_to_model(&self, u: [f64; 3]) -> [f64; 3] {
        let pt = self
            .mat
            .transform_point(&nalgebra::Point3::new(u[0], u[1], u[2]));
        [pt.x, pt.y, pt.z]
    }

    /// Maps a canonical coordinate to scaled-canonical space (physical edge
    /// lengths along canonical axes).
    #[inline]
    fn canonical_to_scaled(&self, u: [f64; 3]) -> [f64; 3] {
        [
            u[0] * self.axis_scale[0],
            u[1] * self.axis_scale[1],
            u[2] * self.axis_scale[2],
        ]
    }

    /// Projects a model-space gradient into scaled-canonical space (`B^T g_p`).
    #[inline]
    fn model_grad_to_scaled(&self, g: [f64; 3]) -> [f64; 3] {
        let mut out = [0.0; 3];
        for k in 0..3 {
            let d = self.axis_dir[k];
            out[k] = d[0] * g[0] + d[1] * g[1] + d[2] * g[2];
        }
        out
    }
}

/// Uniform-depth simplex octree with 1-cell `EMPTY` halo and shared bounded-QEF
/// scaffold vertices.
#[derive(Debug)]
pub struct SimplexGrid {
    depth: u8,
    world_to_model: nalgebra::Matrix4<f32>,
    margin_mu: f64,
    snap_alpha: f64,
    flip_orientation: bool,
    /// Shared scaffold vertices in deterministic `(kz, ky, kx)` order.
    vertices: Vec<SimplexVertex>,
    /// Active materialized cells (`Ambiguous` and `EmptyHalo`) in deterministic
    /// `(iz, iy, ix)` order.
    cells: Vec<SimplexCell>,
    /// Sorted `(packed_coord, CellKind)` map covering all `Ambiguous`,
    /// `EmptyHalo`, and 1-cell `Filled` neighbor cells.
    neighborhood: Vec<(u64, CellKind)>,
}

impl SimplexGrid {
    /// Builds a uniform-depth simplex grid with 1-cell `EMPTY` halo and
    /// bounded-QEF scaffold vertices for the given bound shape.
    ///
    /// Returns `None` if cancelled via [`SimplexSettings::cancel`].
    ///
    /// # Panics
    /// Panics if `settings.depth > MAX_SIMPLEX_DEPTH`.
    pub fn build<F: Function + RenderHints + Clone>(
        b: &BoundShape<F, f32>,
        settings: &SimplexSettings,
    ) -> Option<Self> {
        assert!(
            settings.depth <= MAX_SIMPLEX_DEPTH,
            "simplex octree depth {} exceeds maximum {}",
            settings.depth,
            MAX_SIMPLEX_DEPTH
        );

        let depth = settings.depth;
        let margin_mu = if settings.margin_mu.is_finite() {
            settings.margin_mu.clamp(0.0, 0.5)
        } else {
            DEFAULT_MARGIN_MU
        };
        let snap_alpha = settings.snap_alpha;
        let frame = TransformFrame::from_matrix(&settings.world_to_model, depth);

        let shape = b.shape();
        let vars = b.vars();
        let world_to_model_opt =
            if settings.world_to_model == nalgebra::Matrix4::identity() {
                None
            } else {
                Some(&settings.world_to_model)
            };

        // Pre-populate interval, float-slice, and grad-slice tapes once so
        // worker threads share compiled tapes via Arc clones.
        let mut base_rh = RenderHandle::new(shape.clone());
        let mut scratch_tapes = vec![];
        let _ = base_rh.i_tape(&mut scratch_tapes);
        let _ = base_rh.f_tape(&mut scratch_tapes);
        let _ = base_rh.g_tape(&mut scratch_tapes);

        // Stage 1: Parallel octree interval culling with tape simplification.
        let mut ambiguous = collect_ambiguous_cells(
            &base_rh,
            vars,
            world_to_model_opt,
            settings,
        )?;
        ambiguous.sort_unstable();
        ambiguous.dedup();

        if settings.cancel.is_cancelled() {
            return None;
        }

        if ambiguous.is_empty() {
            return Some(Self {
                depth,
                world_to_model: settings.world_to_model,
                margin_mu,
                snap_alpha,
                flip_orientation: frame.flip_orientation,
                vertices: vec![],
                cells: vec![],
                neighborhood: vec![],
            });
        }

        // Stage 2: Materialize uniform-depth 1-cell EMPTY halo around AMBIGUOUS
        // cells and classify 1-cell FILLED neighbors.
        let res = 1u32 << depth;
        let cell_h = 2.0 / (res as f64);

        let mut neighbor_candidates = Vec::with_capacity(ambiguous.len() * 6);
        for &packed in &ambiguous {
            let [ix, iy, iz] = unpack_coord(packed);
            for dz in -1i32..=1 {
                let nz = iz as i32 + dz;
                if nz < 0 || nz >= res as i32 {
                    continue;
                }
                for dy in -1i32..=1 {
                    let ny = iy as i32 + dy;
                    if ny < 0 || ny >= res as i32 {
                        continue;
                    }
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 && dz == 0 {
                            continue;
                        }
                        let nx = ix as i32 + dx;
                        if nx < 0 || nx >= res as i32 {
                            continue;
                        }
                        let n_coord = [nx as u32, ny as u32, nz as u32];
                        if let Some(clip) = settings.clip_canonical {
                            let ivs = OctreeNode {
                                level: depth,
                                coord: n_coord,
                            }
                            .canonical_intervals();
                            if node_is_outside_clip(ivs, clip) {
                                continue;
                            }
                        }
                        let n_packed = pack_coord(n_coord);
                        if ambiguous.binary_search(&n_packed).is_err() {
                            neighbor_candidates.push(n_packed);
                        }
                    }
                }
            }
        }
        sort_and_dedup(&mut neighbor_candidates, settings.threads);

        // Evaluate the center of each non-ambiguous 26-neighbor in bulk: since
        // every such cell was pruned as strictly EMPTY or strictly FILLED by
        // Stage 1, its center sign classifies it unambiguously.
        let center_pts: Vec<[f64; 3]> = neighbor_candidates
            .iter()
            .map(|&packed| {
                let [ix, iy, iz] = unpack_coord(packed);
                let u = [
                    -1.0 + (ix as f64 + 0.5) * cell_h,
                    -1.0 + (iy as f64 + 0.5) * cell_h,
                    -1.0 + (iz as f64 + 0.5) * cell_h,
                ];
                frame.canonical_to_model(u)
            })
            .collect();
        let center_vals = eval_float_bulk(
            &base_rh,
            vars,
            &center_pts,
            settings.threads,
            &settings.cancel,
        )?;

        let mut active_entries: Vec<(u64, CellKind)> =
            Vec::with_capacity(ambiguous.len() + neighbor_candidates.len());
        let mut neighborhood: Vec<(u64, CellKind)> =
            Vec::with_capacity(ambiguous.len() + neighbor_candidates.len());

        for &packed in &ambiguous {
            active_entries.push((packed, CellKind::Ambiguous));
            neighborhood.push((packed, CellKind::Ambiguous));
        }
        for (&packed, &val) in neighbor_candidates.iter().zip(&center_vals) {
            if val < 0.0 {
                neighborhood.push((packed, CellKind::Filled));
            } else {
                active_entries.push((packed, CellKind::EmptyHalo));
                neighborhood.push((packed, CellKind::EmptyHalo));
            }
        }
        sort_by_key_pair(&mut active_entries, settings.threads);
        sort_by_key_pair(&mut neighborhood, settings.threads);

        if settings.cancel.is_cancelled() {
            return None;
        }

        // Stage 3: Collect all unique corner keys and scaffold vertex keys
        // across active (AMBIGUOUS + EMPTY halo) cells.
        let mut corner_keys = Vec::with_capacity(active_entries.len() * 8);
        let mut vertex_keys = Vec::with_capacity(active_entries.len() * 27);
        for &(packed, _) in &active_entries {
            let [ix, iy, iz] = unpack_coord(packed);
            let bx = 2 * ix;
            let by = 2 * iy;
            let bz = 2 * iz;
            for dz in 0..=2u32 {
                for dy in 0..=2u32 {
                    for dx in 0..=2u32 {
                        let k = VertexKey::new(bx + dx, by + dy, bz + dz).pack();
                        vertex_keys.push(k);
                        if (dx & 1) == 0 && (dy & 1) == 0 && (dz & 1) == 0 {
                            corner_keys.push(k);
                        }
                    }
                }
            }
        }
        sort_and_dedup(&mut corner_keys, settings.threads);
        sort_and_dedup(&mut vertex_keys, settings.threads);

        if settings.cancel.is_cancelled() {
            return None;
        }

        // Evaluate `(value, grad)` at all unique corners in model space using
        // GradSliceEval (with zero-gradient nudging for exact min/max ties).
        let corner_data = eval_corners_grad(
            &base_rh,
            vars,
            &corner_keys,
            cell_h,
            &frame,
            settings.threads,
            &settings.cancel,
        )?;

        // Stage 3b: Collect all unique sign-changing grid edges (each 1D edge
        // vertex key in `vertex_keys` uniquely identifies a grid edge), bisect
        // them to exact `f = 0` via bulk `FloatSliceEval`, and evaluate
        // `grad_f(p_cross)` directly on the zero isosurface via bulk
        // `GradSliceEval`.
        let mut crossing_edge_keys: Vec<u64> = Vec::new();
        let mut crossing_endpoints: Vec<(usize, usize)> = Vec::new();
        for &packed_key in &vertex_keys {
            let key = VertexKey::unpack(packed_key);
            if key.subspace_dim() != 1 {
                continue;
            }
            let (k0, k1) = if (key.x & 1) != 0 {
                (
                    VertexKey::new(key.x - 1, key.y, key.z).pack(),
                    VertexKey::new(key.x + 1, key.y, key.z).pack(),
                )
            } else if (key.y & 1) != 0 {
                (
                    VertexKey::new(key.x, key.y - 1, key.z).pack(),
                    VertexKey::new(key.x, key.y + 1, key.z).pack(),
                )
            } else {
                (
                    VertexKey::new(key.x, key.y, key.z - 1).pack(),
                    VertexKey::new(key.x, key.y, key.z + 1).pack(),
                )
            };
            let i0 = corner_keys
                .binary_search(&k0)
                .expect("edge corner 0 must exist");
            let i1 = corner_keys
                .binary_search(&k1)
                .expect("edge corner 1 must exist");
            let v0 = corner_data[i0].value;
            let v1 = corner_data[i1].value;
            if v0.is_finite() && v1.is_finite() && (v0 < 0.0) != (v1 < 0.0) {
                crossing_edge_keys.push(packed_key);
                crossing_endpoints.push((i0, i1));
            }
        }

        let crossing_data = eval_edge_crossings(
            &base_rh,
            vars,
            &crossing_endpoints,
            &corner_data,
            &frame,
            settings.threads,
            &settings.cancel,
        )?;

        if settings.cancel.is_cancelled() {
            return None;
        }

        // Stage 4: Solve bounded QEF in parallel for every unique scaffold
        // vertex (corners, edges, faces, cell centers). Subspaces with
        // sign-changing boundary grid edges solve a surface-crossing QEF from
        // exact `f = 0` edge crossings (eliminating V-notches on concave sharp
        // CSG intersections); subspaces without sign-changing boundary edges
        // fall back seamlessly to the 4D corner QEF so sub-cell thin features
        // (`plate05`, `slot05`, `needle02`) remain intact.
        let solve_vertex = |&packed_key: &u64| -> [f64; 3] {
            let key = VertexKey::unpack(packed_key);
            let free = key.free_axes();
            let mut u_lo = [0.0f64; 3];
            let mut u_hi = [0.0f64; 3];
            let coords = [key.x, key.y, key.z];
            for a in 0..3 {
                if free[a] {
                    let i = (coords[a] - 1) / 2;
                    u_lo[a] = -1.0 + (i as f64) * cell_h;
                    u_hi[a] = -1.0 + ((i + 1) as f64) * cell_h;
                } else {
                    let i = coords[a] / 2;
                    let u_a = -1.0 + (i as f64) * cell_h;
                    u_lo[a] = u_a;
                    u_hi[a] = u_a;
                }
            }

            let dim = key.subspace_dim();
            // 0D corner: fixed directly at grid corner position.
            if dim == 0 {
                return frame.canonical_to_model(u_lo);
            }

            // 1D sign-changing grid edge: place directly at the exact `f = 0`
            // crossing clamped inside `[mu, 1 - mu]`.
            if dim == 1 {
                if let Ok(ci) = crossing_edge_keys.binary_search(&packed_key) {
                    let mut u = u_lo;
                    let u_cross = crossing_data[ci].canonical_pos;
                    for a in 0..3 {
                        if free[a] {
                            let lo_m = u_lo[a] + margin_mu * cell_h;
                            let hi_m = u_hi[a] - margin_mu * cell_h;
                            u[a] = if u_cross[a].is_finite() {
                                u_cross[a].clamp(lo_m.min(hi_m), lo_m.max(hi_m))
                            } else {
                                0.5 * (u_lo[a] + u_hi[a])
                            };
                        }
                    }
                    return frame.canonical_to_model(u);
                }
            }

            let xs: &[u32] = if free[0] {
                &[key.x - 1, key.x + 1]
            } else {
                &[key.x]
            };
            let ys: &[u32] = if free[1] {
                &[key.y - 1, key.y + 1]
            } else {
                &[key.y]
            };
            let zs: &[u32] = if free[2] {
                &[key.z - 1, key.z + 1]
            } else {
                &[key.z]
            };

            let s_lo = frame.canonical_to_scaled(u_lo);
            let s_hi = frame.canonical_to_scaled(u_hi);

            // 2D face or 3D cell: accumulate exact `f = 0` boundary edge
            // crossings first and solve with `w = 0` fixed when available.
            let sol = if dim >= 2 {
                let mut surf_qef = SimplexQef::new();
                let mut add_edge_crossing = |ek: u64| {
                    if let Ok(ci) = crossing_edge_keys.binary_search(&ek) {
                        let cr = crossing_data[ci];
                        let s_grad = frame.model_grad_to_scaled(cr.grad);
                        let gn = (s_grad[0] * s_grad[0]
                            + s_grad[1] * s_grad[1]
                            + s_grad[2] * s_grad[2])
                            .sqrt();
                        if gn > 1e-15 && gn.is_finite() {
                            let unit_g = [
                                s_grad[0] / gn,
                                s_grad[1] / gn,
                                s_grad[2] / gn,
                            ];
                            surf_qef.add_sample(
                                frame.canonical_to_scaled(cr.canonical_pos),
                                unit_g,
                                0.0,
                            );
                        }
                    }
                };
                if free[0] {
                    for &cz in zs {
                        for &cy in ys {
                            add_edge_crossing(
                                VertexKey::new(key.x, cy, cz).pack(),
                            );
                        }
                    }
                }
                if free[1] {
                    for &cz in zs {
                        for &cx in xs {
                            add_edge_crossing(
                                VertexKey::new(cx, key.y, cz).pack(),
                            );
                        }
                    }
                }
                if free[2] {
                    for &cy in ys {
                        for &cx in xs {
                            add_edge_crossing(
                                VertexKey::new(cx, cy, key.z).pack(),
                            );
                        }
                    }
                }

                if surf_qef.sample_count() > 0 {
                    // Solve with `w = 0` fixed on exact `f = 0` crossings so
                    // flat planes, sharp edges, concave pocket corners
                    // (`conrod`), curved rims (`bolt_seat`), and fillets lock
                    // directly onto the zero isosurface instead of drifting
                    // toward their center of curvature `(c, ±R)`. Check
                    // consistency against the unconstrained 3D residual (so
                    // shrunk-box `[mu, 1-mu]` clamping of a clean sharp corner
                    // in the `[0, mu]` strip never falsely triggers a 4D
                    // fallback); when the unconstrained 3D RMS residual
                    // exceeds `0.08 * min_cell_extent` (conflicting
                    // multi-sheet strips like `wedge10cut`), fall back to the
                    // 4D solver so sub-cell thin strips stay accurate.
                    let (sol_3d, unconstrained_err) = surf_qef
                        .solve_bounded_surface_with_unconstrained_error(
                            s_lo, s_hi, free, margin_mu,
                        );
                    let rms_3d = (2.0 * unconstrained_err
                        / f64::from(surf_qef.sample_count()))
                    .sqrt();
                    if rms_3d <= 0.08 * frame.min_cell_extent {
                        Some(sol_3d)
                    } else {
                        Some(surf_qef.solve_bounded(s_lo, s_hi, free, margin_mu))
                    }
                } else {
                    None
                }
            } else {
                None
            };

            let sol = sol.unwrap_or_else(|| {
                // Fallback: 4D distance-field QEF from the 2^d bounding corners
                // (captures sub-cell thin features with no sign-changing edges).
                let mut qef = SimplexQef::new();
                for &cz in zs {
                    for &cy in ys {
                        for &cx in xs {
                            let ck = VertexKey::new(cx, cy, cz).pack();
                            let idx = corner_keys
                                .binary_search(&ck)
                                .expect("subspace corner must exist");
                            let c = corner_data[idx];
                            let s_pos = frame.canonical_to_scaled(c.canonical_pos);
                            let s_grad = frame.model_grad_to_scaled(c.grad);
                            qef.add_sample(s_pos, s_grad, c.value);
                        }
                    }
                }
                qef.solve_bounded(s_lo, s_hi, free, margin_mu)
            });

            let mut u = u_lo;
            for a in 0..3 {
                if free[a] {
                    let raw_u = sol.pos[a] / frame.axis_scale[a];
                    let lo_m = u_lo[a] + margin_mu * cell_h;
                    let hi_m = u_hi[a] - margin_mu * cell_h;
                    u[a] = if raw_u.is_finite() {
                        raw_u.clamp(lo_m.min(hi_m), lo_m.max(hi_m))
                    } else {
                        0.5 * (u_lo[a] + u_hi[a])
                    };
                }
            }
            frame.canonical_to_model(u)
        };

        let model_pts: Vec<[f64; 3]> =
            if let Some(threads) = settings.threads {
                threads.run(|| vertex_keys.par_iter().map(solve_vertex).collect())
            } else {
                vertex_keys.iter().map(solve_vertex).collect()
            };

        if settings.cancel.is_cancelled() {
            return None;
        }

        // Stage 5: Bulk FloatSliceEval for inside/outside flags on all
        // scaffold vertices so signs match Part 2's FloatSliceEval root-finding.
        let vert_vals = eval_float_bulk(
            &base_rh,
            vars,
            &model_pts,
            settings.threads,
            &settings.cancel,
        )?;

        let vertices: Vec<SimplexVertex> = vertex_keys
            .iter()
            .zip(model_pts.into_iter())
            .zip(vert_vals.into_iter())
            .map(|((&packed_key, pos), value)| SimplexVertex {
                key: VertexKey::unpack(packed_key),
                value,
                inside: value < 0.0,
                pos,
            })
            .collect();

        // Stage 6: Populate each active cell's 27 shared vertex indices.
        let build_cell = |&(packed, kind): &(u64, CellKind)| -> SimplexCell {
            let coord = unpack_coord(packed);
            let bx = 2 * coord[0];
            let by = 2 * coord[1];
            let bz = 2 * coord[2];
            let mut verts = [0usize; 27];
            for dz in 0..=2usize {
                for dy in 0..=2usize {
                    for dx in 0..=2usize {
                        let k = VertexKey::new(
                            bx + dx as u32,
                            by + dy as u32,
                            bz + dz as u32,
                        )
                        .pack();
                        let id = vertex_keys
                            .binary_search(&k)
                            .expect("cell scaffold vertex must exist");
                        verts[dz * 9 + dy * 3 + dx] = id;
                    }
                }
            }
            SimplexCell { coord, kind, verts }
        };

        let cells: Vec<SimplexCell> = if let Some(threads) = settings.threads {
            threads.run(|| active_entries.par_iter().map(build_cell).collect())
        } else {
            active_entries.iter().map(build_cell).collect()
        };

        Some(Self {
            depth,
            world_to_model: settings.world_to_model,
            margin_mu,
            snap_alpha,
            flip_orientation: frame.flip_orientation,
            vertices,
            cells,
            neighborhood,
        })
    }

    /// Returns the uniform octree depth.
    #[inline]
    pub fn depth(&self) -> u8 {
        self.depth
    }

    /// Returns the grid resolution per axis (`2^depth`).
    #[inline]
    pub fn resolution(&self) -> u32 {
        1u32 << self.depth
    }

    /// Returns the `world_to_model` matrix used to build this grid.
    #[inline]
    pub fn world_to_model(&self) -> &nalgebra::Matrix4<f32> {
        &self.world_to_model
    }

    /// Returns the effective interior QEF margin `mu`.
    #[inline]
    pub fn margin_mu(&self) -> f64 {
        self.margin_mu
    }

    /// Returns the configured near-vertex snapping fraction `alpha`.
    #[inline]
    pub fn snap_alpha(&self) -> f64 {
        self.snap_alpha
    }

    /// Returns the geometric-mean physical cell edge length
    /// `(h_x * h_y * h_z)^(1/3)` at this grid's depth.
    ///
    /// Equals the physical cell edge length on isotropic grids and provides a
    /// balanced characteristic cell size on anisotropic bounding boxes.
    #[inline]
    pub fn mean_cell_extent(&self) -> f64 {
        let frame = TransformFrame::from_matrix(&self.world_to_model, self.depth);
        let cell_h = 2.0 / ((1u64 << self.depth) as f64);
        (frame.axis_scale[0] * frame.axis_scale[1] * frame.axis_scale[2]).cbrt() * cell_h
    }

    /// Returns all shared scaffold vertices in deterministic `(kz, ky, kx)`
    /// order.
    #[inline]
    pub fn vertices(&self) -> &[SimplexVertex] {
        &self.vertices
    }

    /// Returns all active materialized cells (`Ambiguous` and `EmptyHalo`) in
    /// deterministic `(iz, iy, ix)` order.
    #[inline]
    pub fn cells(&self) -> &[SimplexCell] {
        &self.cells
    }

    /// Iterates over all `Ambiguous` leaf cells.
    pub fn ambiguous_cells(&self) -> impl Iterator<Item = &SimplexCell> {
        self.cells
            .iter()
            .filter(|c| c.kind == CellKind::Ambiguous)
    }

    /// Iterates over all materialized 1-cell `EmptyHalo` cells.
    pub fn halo_cells(&self) -> impl Iterator<Item = &SimplexCell> {
        self.cells
            .iter()
            .filter(|c| c.kind == CellKind::EmptyHalo)
    }

    /// Looks up the classification of a uniform-depth cell `[ix, iy, iz]` in
    /// the 1-cell neighborhood of `Ambiguous` cells.
    ///
    /// Returns `Some(CellKind::Ambiguous | CellKind::EmptyHalo | CellKind::Filled)`
    /// for every `Ambiguous` cell and every in-bounds 26-neighbor of an
    /// `Ambiguous` cell, or `None` for far-away pruned cells outside that
    /// 1-cell neighborhood.
    pub fn cell_kind(&self, coord: [u32; 3]) -> Option<CellKind> {
        let res = self.resolution();
        if coord[0] >= res || coord[1] >= res || coord[2] >= res {
            return None;
        }
        let target = pack_coord(coord);
        self.neighborhood
            .binary_search_by_key(&target, |&(k, _)| k)
            .ok()
            .map(|idx| self.neighborhood[idx].1)
    }

    /// Looks up the shared vertex ID for a doubled grid [`VertexKey`].
    pub fn vertex_id(&self, key: VertexKey) -> Option<usize> {
        let target = key.pack();
        self.vertices
            .binary_search_by_key(&target, |v| v.key.pack())
            .ok()
    }

    /// Iterates over the 48 positively-oriented tetrahedra `[v0, v1, v2, v3]`
    /// (as indices into [`Self::vertices`]) decomposing `cell`.
    pub fn cell_tets<'a>(
        &'a self,
        cell: &'a SimplexCell,
    ) -> impl ExactSizeIterator<Item = [usize; 4]> + 'a {
        let flip = self.flip_orientation;
        CELL_48_TETS.iter().map(move |&[a, b, c, d]| {
            let va = cell.verts[a as usize];
            let vb = cell.verts[b as usize];
            let vc = cell.verts[c as usize];
            let vd = cell.verts[d as usize];
            if flip {
                [va, vc, vb, vd]
            } else {
                [va, vb, vc, vd]
            }
        })
    }

    /// Iterates over all `48 * cells().len()` positively-oriented tetrahedra
    /// across all active `Ambiguous` and `EmptyHalo` cells.
    pub fn all_tets(&self) -> impl Iterator<Item = [usize; 4]> + '_ {
        self.cells.iter().flat_map(|cell| self.cell_tets(cell))
    }
}

////////////////////////////////////////////////////////////////////////////////
// Stage 1: Octree interval culling with tape simplification

#[derive(Copy, Clone, Debug)]
struct OctreeNode {
    level: u8,
    coord: [u32; 3],
}

impl OctreeNode {
    #[inline]
    fn child(self, octant: u8) -> Self {
        Self {
            level: self.level + 1,
            coord: [
                (self.coord[0] << 1) | u32::from((octant & 1) != 0),
                (self.coord[1] << 1) | u32::from((octant & 2) != 0),
                (self.coord[2] << 1) | u32::from((octant & 4) != 0),
            ],
        }
    }

    #[inline]
    fn canonical_intervals(self) -> [Interval; 3] {
        let step = 2.0f64 / ((1u64 << self.level) as f64);
        [0, 1, 2].map(|a| {
            let lo = -1.0 + (self.coord[a] as f64) * step;
            let hi = -1.0 + ((self.coord[a] + 1) as f64) * step;
            Interval::new(lo as f32, hi as f32)
        })
    }
}

/// Returns `true` if the canonical octree node intervals `ivs` lie completely
/// outside the clip box `(cmin, cmax)`.
#[inline]
fn node_is_outside_clip(
    ivs: [Interval; 3],
    (cmin, cmax): ([f32; 3], [f32; 3]),
) -> bool {
    for a in 0..3 {
        if !cmin[a].is_finite() || !cmax[a].is_finite() || cmin[a] > cmax[a] {
            return true;
        }
        if cmin[a] < cmax[a] {
            if ivs[a].upper() <= cmin[a] || ivs[a].lower() >= cmax[a] {
                return true;
            }
        } else if ivs[a].upper() < cmin[a] || ivs[a].lower() > cmax[a] {
            return true;
        }
    }
    false
}

struct IntervalCuller<'a, F: Function + RenderHints> {
    max_depth: u8,
    world_to_model: Option<&'a nalgebra::Matrix4<f32>>,
    clip_canonical: Option<([f32; 3], [f32; 3])>,
    vars: &'a ShapeVars<f32>,
    cancel: CancelToken,

    eval_interval: ShapeTracingEval<F::IntervalEval>,
    tape_storage: Vec<F::TapeStorage>,
    shape_storage: Vec<F::Storage>,
    workspace: F::Workspace,

    progress: Option<&'a ProgressSink>,
    progress_depth: u8,
    progress_done: u32,
    progress_total: u32,
}

impl<'a, F: Function + RenderHints> IntervalCuller<'a, F> {
    fn new(
        settings: &'a SimplexSettings,
        world_to_model: Option<&'a nalgebra::Matrix4<f32>>,
        vars: &'a ShapeVars<f32>,
    ) -> Self {
        Self {
            max_depth: settings.depth,
            world_to_model,
            clip_canonical: settings.clip_canonical,
            vars,
            cancel: settings.cancel.clone(),
            eval_interval: Shape::<F>::new_interval_eval(),
            tape_storage: vec![],
            shape_storage: vec![],
            workspace: Default::default(),
            progress: None,
            progress_depth: 0,
            progress_done: 0,
            progress_total: 0,
        }
    }

    fn track_progress(&mut self, p: &'a ProgressSink) {
        self.progress = Some(p);
        self.progress_depth = self.max_depth.min(2);
        self.progress_done = 0;
        self.progress_total = 8u32.pow(u32::from(self.progress_depth));
        p(0, self.progress_total);
    }

    #[must_use]
    fn recurse(
        &mut self,
        eval: &mut RenderHandle<F>,
        node: OctreeNode,
        out: &mut Vec<u64>,
    ) -> bool {
        if self.cancel.is_cancelled() {
            return false;
        }
        let [ix, iy, iz] = node.canonical_intervals();
        let clipped = self
            .clip_canonical
            .is_some_and(|clip| node_is_outside_clip([ix, iy, iz], clip));
        let pruned = if clipped {
            true
        } else {
            let (interval, trace) = match self.eval_interval.eval_raw(
                eval.i_tape(&mut self.tape_storage),
                ix,
                iy,
                iz,
                self.world_to_model,
                self.vars,
            ) {
                Ok(v) => v,
                Err(ShapeTracingEvalError::MissingVar(..)) => unreachable!(),
            };

            let iv_pruned = interval.upper() < 0.0 || interval.lower() > 0.0;
            if !iv_pruned {
                if node.level == self.max_depth {
                    out.push(pack_coord(node.coord));
                } else {
                    let sub_eval = if F::simplify_tree_during_meshing(
                        usize::from(node.level),
                    ) {
                        if let Some(tr) = trace.as_ref() {
                            eval.simplify(
                                tr,
                                &mut self.workspace,
                                &mut self.shape_storage,
                                &mut self.tape_storage,
                            )
                        } else {
                            eval
                        }
                    } else {
                        eval
                    };
                    for octant in 0..8u8 {
                        if !self.recurse(sub_eval, node.child(octant), out) {
                            return false;
                        }
                    }
                }
            }
            iv_pruned
        };

        if let Some(p) = self.progress {
            if node.level == self.progress_depth
                || (pruned && node.level < self.progress_depth)
            {
                self.progress_done +=
                    8u32.pow(u32::from(self.progress_depth - node.level));
                p(self.progress_done, self.progress_total);
            }
        }
        true
    }
}

fn collect_ambiguous_cells<F: Function + RenderHints + Clone>(
    base_rh: &RenderHandle<F>,
    vars: &ShapeVars<f32>,
    world_to_model: Option<&nalgebra::Matrix4<f32>>,
    settings: &SimplexSettings,
) -> Option<Vec<u64>> {
    let root = OctreeNode {
        level: 0,
        coord: [0, 0, 0],
    };
    if let Some(clip) = settings.clip_canonical {
        if node_is_outside_clip(root.canonical_intervals(), clip) {
            if let Some(p) = settings.progress.as_ref() {
                p(1, 1);
            }
            return Some(vec![]);
        }
    }

    if let Some(threads) = settings.threads {
        // BFS split to create enough subtree tasks to saturate the thread pool,
        // pruning out-of-clip octants early so workers stay evenly balanced on
        // thin anisotropic domains.
        let mut todo = VecDeque::new();
        todo.push_back(root);
        let max_leaves = 8usize.saturating_pow(u32::from(settings.depth));
        let target_count = max_leaves.min(threads.thread_count() * 16).max(1);

        while todo.len() < target_count {
            let Some(front) = todo.front() else {
                break;
            };
            if front.level >= settings.depth {
                break;
            }
            let node = todo.pop_front().unwrap();
            for octant in 0..8u8 {
                let child = node.child(octant);
                if let Some(clip) = settings.clip_canonical {
                    if node_is_outside_clip(child.canonical_intervals(), clip) {
                        continue;
                    }
                }
                todo.push_back(child);
            }
        }
        if todo.is_empty() {
            if let Some(p) = settings.progress.as_ref() {
                p(1, 1);
            }
            return Some(vec![]);
        }

        let tasks: Vec<OctreeNode> = todo.into_iter().collect();
        let completed = AtomicU32::new(0);
        let total = tasks.len() as u32;
        if let Some(p) = settings.progress.as_ref() {
            p(0, total);
        }

        let parts: Vec<Vec<u64>> = threads.run(|| {
            tasks
                .par_iter()
                .map_init(
                    || {
                        (
                            IntervalCuller::<F>::new(
                                settings,
                                world_to_model,
                                vars,
                            ),
                            base_rh.clone(),
                        )
                    },
                    |(culler, eval), &node| {
                        let mut local = Vec::new();
                        if !culler.recurse(eval, node, &mut local) {
                            return None;
                        }
                        if let Some(p) = settings.progress.as_ref() {
                            let done =
                                completed.fetch_add(1, Ordering::Relaxed) + 1;
                            p(done, total);
                        }
                        Some(local)
                    },
                )
                .collect::<Option<Vec<_>>>()
        })?;

        let total_len: usize = parts.iter().map(Vec::len).sum();
        let mut out = Vec::with_capacity(total_len);
        for part in parts {
            out.extend(part);
        }
        Some(out)
    } else {
        let mut eval = base_rh.clone();
        let mut culler =
            IntervalCuller::<F>::new(settings, world_to_model, vars);
        if let Some(p) = settings.progress.as_ref() {
            culler.track_progress(p);
        }
        let mut out = Vec::new();
        if culler.recurse(&mut eval, root, &mut out) {
            Some(out)
        } else {
            None
        }
    }
}

////////////////////////////////////////////////////////////////////////////////
// Stage 3 & 5: Bulk GradSliceEval and FloatSliceEval helpers

#[derive(Copy, Clone, Debug)]
struct CornerSample {
    canonical_pos: [f64; 3],
    grad: [f64; 3],
    value: f64,
}

fn eval_corners_grad<F: Function + RenderHints + Clone>(
    base_rh: &RenderHandle<F>,
    vars: &ShapeVars<f32>,
    corner_keys: &[u64],
    cell_h: f64,
    frame: &TransformFrame,
    threads: Option<&ThreadPool>,
    cancel: &CancelToken,
) -> Option<Vec<CornerSample>> {
    if corner_keys.is_empty() {
        return Some(vec![]);
    }

    let eval_chunk =
        |eval: &mut RenderHandle<F>,
         grad_eval: &mut ShapeBulkEval<F::GradSliceEval>,
         tape_storage: &mut Vec<F::TapeStorage>,
         chunk: &[u64]|
         -> Option<Vec<CornerSample>> {
            if cancel.is_cancelled() {
                return None;
            }
            let n = chunk.len();
            let mut canonical_pts = Vec::with_capacity(n);
            let mut model_pts = Vec::with_capacity(n);
            let mut xs = Vec::with_capacity(n);
            let mut ys = Vec::with_capacity(n);
            let mut zs = Vec::with_capacity(n);

            for &packed in chunk {
                let k = VertexKey::unpack(packed);
                let u = [
                    -1.0 + ((k.x / 2) as f64) * cell_h,
                    -1.0 + ((k.y / 2) as f64) * cell_h,
                    -1.0 + ((k.z / 2) as f64) * cell_h,
                ];
                let p = frame.canonical_to_model(u);
                canonical_pts.push(u);
                model_pts.push(p);
                xs.push(Grad::new(p[0] as f32, 1.0, 0.0, 0.0));
                ys.push(Grad::new(p[1] as f32, 0.0, 1.0, 0.0));
                zs.push(Grad::new(p[2] as f32, 0.0, 0.0, 1.0));
            }

            let mut grads: Vec<Grad> = match grad_eval.eval_raw(
                eval.g_tape(tape_storage),
                &xs,
                &ys,
                &zs,
                None,
                ShapeBulkEval::<F::GradSliceEval>::var_value(vars),
            ) {
                Ok(v) => v.to_vec(),
                Err(
                    ShapeBulkEvalError::MissingVar(..)
                    | ShapeBulkEvalError::MismatchedVarSlices { .. },
                ) => unreachable!(),
            };

            // Recover gradients at exact min/max ties (where forward-mode AD
            // yields zero derivative on axis-aligned faces landing on grid
            // planes) by nudging slightly along an irrational direction while
            // preserving the exact corner value.
            let is_zero_grad = |g: &Grad| {
                !g.v.is_nan() && g.dx == 0.0 && g.dy == 0.0 && g.dz == 0.0
            };
            if grads.iter().any(is_zero_grad) {
                let dir_raw = [1.0f64, 2.0f64.sqrt(), 3.0f64.sqrt()];
                let dir_len = (dir_raw[0] * dir_raw[0]
                    + dir_raw[1] * dir_raw[1]
                    + dir_raw[2] * dir_raw[2])
                    .sqrt();
                let dir = [
                    dir_raw[0] / dir_len,
                    dir_raw[1] / dir_len,
                    dir_raw[2] / dir_len,
                ];
                let base_nudge = frame.min_cell_extent * 1e-3;
                let max_nudge = frame.min_cell_extent * 0.1;
                let f32_eps_factor = f64::from(f32::EPSILON) * 64.0;

                let mut n_xs = Vec::new();
                let mut n_ys = Vec::new();
                let mut n_zs = Vec::new();
                let mut todo = Vec::new();

                for sign in [1.0f64, -1.0] {
                    todo.clear();
                    for (i, g) in grads.iter().enumerate() {
                        if is_zero_grad(g) {
                            todo.push(i);
                        }
                    }
                    if todo.is_empty() {
                        break;
                    }
                    n_xs.clear();
                    n_ys.clear();
                    n_zs.clear();
                    for &i in &todo {
                        let p = model_pts[i];
                        let coord_scale =
                            p[0].abs().max(p[1].abs()).max(p[2].abs());
                        let step = base_nudge
                            .max(coord_scale * f32_eps_factor)
                            .min(max_nudge);
                        let q = [
                            p[0] + dir[0] * (sign * step),
                            p[1] + dir[1] * (sign * step),
                            p[2] + dir[2] * (sign * step),
                        ];
                        n_xs.push(Grad::new(q[0] as f32, 1.0, 0.0, 0.0));
                        n_ys.push(Grad::new(q[1] as f32, 0.0, 1.0, 0.0));
                        n_zs.push(Grad::new(q[2] as f32, 0.0, 0.0, 1.0));
                    }
                    let nudged = match grad_eval.eval_raw(
                        eval.g_tape(tape_storage),
                        &n_xs,
                        &n_ys,
                        &n_zs,
                        None,
                        ShapeBulkEval::<F::GradSliceEval>::var_value(vars),
                    ) {
                        Ok(v) => v,
                        Err(
                            ShapeBulkEvalError::MissingVar(..)
                            | ShapeBulkEvalError::MismatchedVarSlices { .. },
                        ) => unreachable!(),
                    };
                    for (&i, &g) in todo.iter().zip(nudged.iter()) {
                        if !is_zero_grad(&g) && !g.v.is_nan() {
                            grads[i] = Grad::new(grads[i].v, g.dx, g.dy, g.dz);
                        }
                    }
                }
            }

            let out = canonical_pts
                .into_iter()
                .zip(grads.into_iter())
                .map(|(canonical_pos, g)| CornerSample {
                    canonical_pos,
                    grad: [f64::from(g.dx), f64::from(g.dy), f64::from(g.dz)],
                    value: f64::from(g.v),
                })
                .collect();
            Some(out)
        };

    let chunks: Vec<Vec<CornerSample>> = if let Some(threads) = threads {
        threads.run(|| {
            corner_keys
                .par_chunks(EVAL_CHUNK_SIZE)
                .map_init(
                    || {
                        (
                            base_rh.clone(),
                            Shape::<F>::new_grad_slice_eval(),
                            Vec::<F::TapeStorage>::new(),
                        )
                    },
                    |(eval, grad_eval, tape_storage), chunk| {
                        eval_chunk(eval, grad_eval, tape_storage, chunk)
                    },
                )
                .collect::<Option<Vec<_>>>()
        })?
    } else {
        let mut eval = base_rh.clone();
        let mut grad_eval = Shape::<F>::new_grad_slice_eval();
        let mut tape_storage = Vec::<F::TapeStorage>::new();
        corner_keys
            .chunks(EVAL_CHUNK_SIZE)
            .map(|chunk| {
                eval_chunk(&mut eval, &mut grad_eval, &mut tape_storage, chunk)
            })
            .collect::<Option<Vec<_>>>()?
    };

    let mut out = Vec::with_capacity(corner_keys.len());
    for c in chunks {
        out.extend(c);
    }
    Some(out)
}

#[derive(Copy, Clone, Debug)]
struct EdgeCrossing {
    canonical_pos: [f64; 3],
    grad: [f64; 3],
}

#[inline]
fn lerp3(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
fn to_f32_3(p: [f64; 3]) -> [f32; 3] {
    [p[0] as f32, p[1] as f32, p[2] as f32]
}

/// Bisects every unique sign-changing grid edge `(i0, i1)` to exact `f = 0` in
/// parallel via bulk `FloatSliceEval` and evaluates `grad_f(p_cross)` directly
/// on the zero isosurface via bulk `GradSliceEval` (with zero-gradient tie
/// recovery matching `eval_corners_grad`).
fn eval_edge_crossings<F: Function + RenderHints + Clone>(
    base_rh: &RenderHandle<F>,
    vars: &ShapeVars<f32>,
    endpoints: &[(usize, usize)],
    corner_data: &[CornerSample],
    frame: &TransformFrame,
    threads: Option<&ThreadPool>,
    cancel: &CancelToken,
) -> Option<Vec<EdgeCrossing>> {
    if endpoints.is_empty() {
        return Some(vec![]);
    }

    const CROSSING_CHUNK_SIZE: usize = 2048;
    const MAX_BISECT_ITERS: usize = 32;
    const ROOT_T_TOL: f64 = 1e-12;

    let eval_chunk =
        |eval: &mut RenderHandle<F>,
         float_eval: &mut ShapeBulkEval<F::FloatSliceEval>,
         grad_eval: &mut ShapeBulkEval<F::GradSliceEval>,
         tape_storage: &mut Vec<F::TapeStorage>,
         chunk: &[(usize, usize)]|
         -> Option<Vec<EdgeCrossing>> {
            if cancel.is_cancelled() {
                return None;
            }
            let n = chunk.len();
            let mut u_a = Vec::with_capacity(n);
            let mut u_b = Vec::with_capacity(n);
            let mut p_a = Vec::with_capacity(n);
            let mut p_b = Vec::with_capacity(n);
            let mut t_lo = vec![0.0f64; n];
            let mut t_hi = vec![1.0f64; n];
            let mut f_lo = Vec::with_capacity(n);
            let mut f_hi = Vec::with_capacity(n);
            let mut p_lo_f32 = Vec::with_capacity(n);
            let mut p_hi_f32 = Vec::with_capacity(n);
            let mut inside_a = Vec::with_capacity(n);
            let mut active = Vec::with_capacity(n);

            for (i, &(i0, i1)) in chunk.iter().enumerate() {
                let c0 = corner_data[i0];
                let c1 = corner_data[i1];
                let pa = frame.canonical_to_model(c0.canonical_pos);
                let pb = frame.canonical_to_model(c1.canonical_pos);
                let v0 = c0.value as f32;
                let v1 = c1.value as f32;
                u_a.push(c0.canonical_pos);
                u_b.push(c1.canonical_pos);
                p_a.push(pa);
                p_b.push(pb);
                f_lo.push(v0);
                f_hi.push(v1);
                p_lo_f32.push(to_f32_3(pa));
                p_hi_f32.push(to_f32_3(pb));
                inside_a.push(c0.value < 0.0);

                if v0 == 0.0 {
                    t_hi[i] = 0.0;
                    f_hi[i] = 0.0;
                } else if v1 == 0.0 {
                    t_lo[i] = 1.0;
                    f_lo[i] = 0.0;
                } else {
                    active.push(i);
                }
            }

            let mut next_eval = Vec::with_capacity(n);
            let mut xs = Vec::with_capacity(n);
            let mut ys = Vec::with_capacity(n);
            let mut zs = Vec::with_capacity(n);

            for _ in 0..MAX_BISECT_ITERS {
                if cancel.is_cancelled() {
                    return None;
                }
                if active.is_empty() {
                    break;
                }
                next_eval.clear();
                xs.clear();
                ys.clear();
                zs.clear();

                for &i in &active {
                    let t_mid = 0.5 * (t_lo[i] + t_hi[i]);
                    let pm = lerp3(p_a[i], p_b[i], t_mid);
                    let pm_f32 = to_f32_3(pm);
                    let stalled = (pm_f32 == p_lo_f32[i]
                        || pm_f32 == p_hi_f32[i])
                        && f_lo[i].is_finite()
                        && f_hi[i].is_finite()
                        && (f_lo[i] < 0.0) != (f_hi[i] < 0.0);
                    if !stalled {
                        next_eval.push(i);
                        xs.push(pm_f32[0]);
                        ys.push(pm_f32[1]);
                        zs.push(pm_f32[2]);
                    }
                }
                if next_eval.is_empty() {
                    break;
                }

                let vals = match float_eval.eval_raw(
                    eval.f_tape(tape_storage),
                    &xs,
                    &ys,
                    &zs,
                    None,
                    ShapeBulkEval::<F::FloatSliceEval>::var_value(vars),
                ) {
                    Ok(v) => v,
                    Err(
                        ShapeBulkEvalError::MissingVar(..)
                        | ShapeBulkEvalError::MismatchedVarSlices { .. },
                    ) => unreachable!(),
                };

                active.clear();
                for (k, &i) in next_eval.iter().enumerate() {
                    let f_mid = vals[k];
                    let t_mid = 0.5 * (t_lo[i] + t_hi[i]);
                    let pm_f32 = [xs[k], ys[k], zs[k]];

                    if f_mid == 0.0 {
                        t_lo[i] = t_mid;
                        t_hi[i] = t_mid;
                        f_lo[i] = 0.0;
                        f_hi[i] = 0.0;
                    } else if (f_mid < 0.0) == inside_a[i] {
                        t_lo[i] = t_mid;
                        f_lo[i] = f_mid;
                        p_lo_f32[i] = pm_f32;
                        if t_hi[i] - t_lo[i] > ROOT_T_TOL {
                            active.push(i);
                        }
                    } else {
                        t_hi[i] = t_mid;
                        f_hi[i] = f_mid;
                        p_hi_f32[i] = pm_f32;
                        if t_hi[i] - t_lo[i] > ROOT_T_TOL {
                            active.push(i);
                        }
                    }
                }
            }

            let mut u_crosses = Vec::with_capacity(n);
            let mut model_pts = Vec::with_capacity(n);
            let mut g_xs = Vec::with_capacity(n);
            let mut g_ys = Vec::with_capacity(n);
            let mut g_zs = Vec::with_capacity(n);
            for i in 0..n {
                let t = if t_lo[i] == t_hi[i] {
                    t_lo[i]
                } else if f_lo[i].is_finite()
                    && f_hi[i].is_finite()
                    && (f_lo[i] < 0.0) != (f_hi[i] < 0.0)
                {
                    let a_abs = f64::from(f_lo[i]).abs();
                    let b_abs = f64::from(f_hi[i]).abs();
                    let denom = a_abs + b_abs;
                    let frac = if denom > 0.0 {
                        (a_abs / denom).clamp(0.0, 1.0)
                    } else {
                        0.5
                    };
                    t_lo[i] + (t_hi[i] - t_lo[i]) * frac
                } else {
                    0.5 * (t_lo[i] + t_hi[i])
                };
                let uc = lerp3(u_a[i], u_b[i], t);
                let pc = frame.canonical_to_model(uc);
                u_crosses.push(uc);
                model_pts.push(pc);
                g_xs.push(Grad::new(pc[0] as f32, 1.0, 0.0, 0.0));
                g_ys.push(Grad::new(pc[1] as f32, 0.0, 1.0, 0.0));
                g_zs.push(Grad::new(pc[2] as f32, 0.0, 0.0, 1.0));
            }

            let mut grads: Vec<Grad> = match grad_eval.eval_raw(
                eval.g_tape(tape_storage),
                &g_xs,
                &g_ys,
                &g_zs,
                None,
                ShapeBulkEval::<F::GradSliceEval>::var_value(vars),
            ) {
                Ok(v) => v.to_vec(),
                Err(
                    ShapeBulkEvalError::MissingVar(..)
                    | ShapeBulkEvalError::MismatchedVarSlices { .. },
                ) => unreachable!(),
            };

            let is_zero_grad = |g: &Grad| {
                !g.v.is_nan() && g.dx == 0.0 && g.dy == 0.0 && g.dz == 0.0
            };
            if grads.iter().any(is_zero_grad) {
                let dir_raw = [1.0f64, 2.0f64.sqrt(), 3.0f64.sqrt()];
                let dir_len = (dir_raw[0] * dir_raw[0]
                    + dir_raw[1] * dir_raw[1]
                    + dir_raw[2] * dir_raw[2])
                    .sqrt();
                let dir = [
                    dir_raw[0] / dir_len,
                    dir_raw[1] / dir_len,
                    dir_raw[2] / dir_len,
                ];
                let base_nudge = frame.min_cell_extent * 1e-3;
                let max_nudge = frame.min_cell_extent * 0.1;
                let f32_eps_factor = f64::from(f32::EPSILON) * 64.0;

                let mut n_xs = Vec::new();
                let mut n_ys = Vec::new();
                let mut n_zs = Vec::new();
                let mut todo = Vec::new();

                for sign in [1.0f64, -1.0] {
                    todo.clear();
                    for (i, g) in grads.iter().enumerate() {
                        if is_zero_grad(g) {
                            todo.push(i);
                        }
                    }
                    if todo.is_empty() {
                        break;
                    }
                    n_xs.clear();
                    n_ys.clear();
                    n_zs.clear();
                    for &i in &todo {
                        let p = model_pts[i];
                        let coord_scale =
                            p[0].abs().max(p[1].abs()).max(p[2].abs());
                        let step = base_nudge
                            .max(coord_scale * f32_eps_factor)
                            .min(max_nudge);
                        let q = [
                            p[0] + dir[0] * (sign * step),
                            p[1] + dir[1] * (sign * step),
                            p[2] + dir[2] * (sign * step),
                        ];
                        n_xs.push(Grad::new(q[0] as f32, 1.0, 0.0, 0.0));
                        n_ys.push(Grad::new(q[1] as f32, 0.0, 1.0, 0.0));
                        n_zs.push(Grad::new(q[2] as f32, 0.0, 0.0, 1.0));
                    }
                    let nudged = match grad_eval.eval_raw(
                        eval.g_tape(tape_storage),
                        &n_xs,
                        &n_ys,
                        &n_zs,
                        None,
                        ShapeBulkEval::<F::GradSliceEval>::var_value(vars),
                    ) {
                        Ok(v) => v,
                        Err(
                            ShapeBulkEvalError::MissingVar(..)
                            | ShapeBulkEvalError::MismatchedVarSlices { .. },
                        ) => unreachable!(),
                    };
                    for (&i, &g) in todo.iter().zip(nudged.iter()) {
                        if !is_zero_grad(&g) && !g.v.is_nan() {
                            grads[i] = Grad::new(grads[i].v, g.dx, g.dy, g.dz);
                        }
                    }
                }
            }

            let out = u_crosses
                .into_iter()
                .zip(grads.into_iter())
                .map(|(canonical_pos, g)| EdgeCrossing {
                    canonical_pos,
                    grad: [f64::from(g.dx), f64::from(g.dy), f64::from(g.dz)],
                })
                .collect();
            Some(out)
        };

    let chunks: Vec<Vec<EdgeCrossing>> = if let Some(threads) = threads {
        threads.run(|| {
            endpoints
                .par_chunks(CROSSING_CHUNK_SIZE)
                .map_init(
                    || {
                        (
                            base_rh.clone(),
                            Shape::<F>::new_float_slice_eval(),
                            Shape::<F>::new_grad_slice_eval(),
                            Vec::<F::TapeStorage>::new(),
                        )
                    },
                    |(eval, float_eval, grad_eval, tape_storage), chunk| {
                        eval_chunk(
                            eval,
                            float_eval,
                            grad_eval,
                            tape_storage,
                            chunk,
                        )
                    },
                )
                .collect::<Option<Vec<_>>>()
        })?
    } else {
        let mut eval = base_rh.clone();
        let mut float_eval = Shape::<F>::new_float_slice_eval();
        let mut grad_eval = Shape::<F>::new_grad_slice_eval();
        let mut tape_storage = Vec::<F::TapeStorage>::new();
        endpoints
            .chunks(CROSSING_CHUNK_SIZE)
            .map(|chunk| {
                eval_chunk(
                    &mut eval,
                    &mut float_eval,
                    &mut grad_eval,
                    &mut tape_storage,
                    chunk,
                )
            })
            .collect::<Option<Vec<_>>>()?
    };

    let mut out = Vec::with_capacity(endpoints.len());
    for c in chunks {
        out.extend(c);
    }
    Some(out)
}

fn eval_float_bulk<F: Function + RenderHints + Clone>(
    base_rh: &RenderHandle<F>,
    vars: &ShapeVars<f32>,
    pts: &[[f64; 3]],
    threads: Option<&ThreadPool>,
    cancel: &CancelToken,
) -> Option<Vec<f32>> {
    if pts.is_empty() {
        return Some(vec![]);
    }

    let eval_chunk =
        |eval: &mut RenderHandle<F>,
         float_eval: &mut ShapeBulkEval<F::FloatSliceEval>,
         tape_storage: &mut Vec<F::TapeStorage>,
         chunk: &[[f64; 3]]|
         -> Option<Vec<f32>> {
            if cancel.is_cancelled() {
                return None;
            }
            let n = chunk.len();
            let mut xs = Vec::with_capacity(n);
            let mut ys = Vec::with_capacity(n);
            let mut zs = Vec::with_capacity(n);
            for p in chunk {
                xs.push(p[0] as f32);
                ys.push(p[1] as f32);
                zs.push(p[2] as f32);
            }
            let vals = match float_eval.eval_raw(
                eval.f_tape(tape_storage),
                &xs,
                &ys,
                &zs,
                None,
                ShapeBulkEval::<F::FloatSliceEval>::var_value(vars),
            ) {
                Ok(v) => v.to_vec(),
                Err(
                    ShapeBulkEvalError::MissingVar(..)
                    | ShapeBulkEvalError::MismatchedVarSlices { .. },
                ) => unreachable!(),
            };
            Some(vals)
        };

    let chunks: Vec<Vec<f32>> = if let Some(threads) = threads {
        threads.run(|| {
            pts.par_chunks(EVAL_CHUNK_SIZE)
                .map_init(
                    || {
                        (
                            base_rh.clone(),
                            Shape::<F>::new_float_slice_eval(),
                            Vec::<F::TapeStorage>::new(),
                        )
                    },
                    |(eval, float_eval, tape_storage), chunk| {
                        eval_chunk(eval, float_eval, tape_storage, chunk)
                    },
                )
                .collect::<Option<Vec<_>>>()
        })?
    } else {
        let mut eval = base_rh.clone();
        let mut float_eval = Shape::<F>::new_float_slice_eval();
        let mut tape_storage = Vec::<F::TapeStorage>::new();
        pts.chunks(EVAL_CHUNK_SIZE)
            .map(|chunk| {
                eval_chunk(&mut eval, &mut float_eval, &mut tape_storage, chunk)
            })
            .collect::<Option<Vec<_>>>()?
    };

    let mut out = Vec::with_capacity(pts.len());
    for c in chunks {
        out.extend(c);
    }
    Some(out)
}

fn sort_and_dedup(v: &mut Vec<u64>, threads: Option<&ThreadPool>) {
    if let Some(threads) = threads {
        threads.run(|| v.par_sort_unstable());
    } else {
        v.sort_unstable();
    }
    v.dedup();
}

fn sort_by_key_pair<T: Send>(
    v: &mut [(u64, T)],
    threads: Option<&ThreadPool>,
) {
    if let Some(threads) = threads {
        threads.run(|| v.par_sort_unstable_by_key(|&(k, _)| k));
    } else {
        v.sort_unstable_by_key(|&(k, _)| k);
    }
}


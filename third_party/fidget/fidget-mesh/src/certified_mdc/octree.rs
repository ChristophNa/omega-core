//! Adaptive, isotropic cubic, 2:1 balanced octree for Certified Manifold Dual
//! Contouring (Stage 1).
//!
//! Key properties:
//! - **Isotropic cubic cells**: Any input `world_to_model` bounding region is
//!   padded to a 1:1:1 cube around its center so every octree leaf is cubic.
//! - **Global integer corner & edge keys**: All corners, grid edges, and
//!   saddle-face centers across every depth share exact integer keys at
//!   resolution `d_grid`, guaranteeing bit-identical sign and edge-crossing
//!   agreement between neighboring cells (even across 2:1 depth transitions).
//! - **Parallel top-down subdivision with interval pruning & tape
//!   simplification**: Subdivides `AMBIGUOUS` cells to `d_base` in parallel,
//!   pruning strictly `Empty` (`f > 0`) and `Full` (`f < 0`) subtrees at
//!   shallow depths.
//! - **Sub-cell hidden-surface refinement**: Detects `AMBIGUOUS` cells whose
//!   8 corners share the same sign (such as sub-cell thin plates, slots,
//!   cross ribs, or needles) and refines them locally so thin features never
//!   vanish.
//! - **Targeted adaptive refinement + strict 2:1 balance**: Refines only
//!   cells with high QEF residual, multiple disconnected sheets, saddle faces,
//!   or Stage 2 crossing flags up to `d_max = d_base + max_extra_depth`, while
//!   enforcing 2:1 face/edge balance and coarse-to-fine sign compatibility.

use super::qef::SharpQef;
use crate::ProgressSink;
use arrayvec::ArrayVec;
use fidget_core::{
    eval::Function,
    render::{CancelToken, RenderHandle, RenderHints, ThreadPool},
    shape::{
        BoundShape, Shape, ShapeBulkEval, ShapeBulkEvalError, ShapeTracingEval,
        ShapeTracingEvalError, ShapeVars,
    },
    types::{Grad, Interval},
};
use nalgebra::{Matrix3, Matrix4, Vector3};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};

/// Maximum supported base depth (`d_max = d_base + 2` plus sub-cell guard fits
/// cleanly in 21 bits per packed global integer coordinate).
pub const MAX_CERTIFIED_MDC_DEPTH: u8 = 16;

/// Default extra octree levels allowed for targeted local refinement above
/// `d_base` (`d_max = d_base + 2`).
pub const DEFAULT_MAX_EXTRA_DEPTH: u8 = 2;

/// Default RMS plane-distance residual threshold (fraction of cell edge length)
/// that triggers targeted local refinement above `d_base`.
pub const DEFAULT_QEF_REFINE_THRESHOLD: f64 = 0.055;

/// Default gradient-normalized surface error threshold (`|f(v)| / (|∇f| * h)`)
/// that triggers targeted local refinement up to `d_max` on curved rounds and
/// fillets (sharp creases have `|f(p_qef)| ≈ 0` and are not over-refined).
pub const DEFAULT_SURF_ERR_REFINE_THRESHOLD: f64 = 0.055;

/// Default clamping margin for edge crossings along grid edges (in `[0, 1]`
/// edge-local units) so crossings stay strictly interior to their edge.
pub const EDGE_CROSSING_EPS: f64 = 1e-4;

/// Interior wall margin in cell-local `[0, 1]^3` units applied to smooth/curved
/// (non-crease) cells on faces crossed by the sheet, preventing adjacent
/// smooth-surface vertices from crowding within `1e-4` of a shared cell face
/// while keeping `qef_eps = 1e-4` untouched for genuine sharp creases/corners.
pub(crate) const SMOOTH_WALL_MARGIN: f64 = 0.02;

/// Number of bisection steps for edge-crossing root finding in `f64`.
const EDGE_BISECT_ITERS: usize = 16;

/// Packed global corner coordinate at `d_grid` (`21` bits per axis).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub(crate) struct CornerKey(pub(crate) u64);

impl CornerKey {
    #[inline]
    pub(crate) fn pack(gx: u32, gy: u32, gz: u32) -> Self {
        debug_assert!(gx < (1 << 21) && gy < (1 << 21) && gz < (1 << 21));
        Self(((gz as u64) << 42) | ((gy as u64) << 21) | (gx as u64))
    }

    #[inline]
    pub(crate) fn unpack(self) -> [u32; 3] {
        const MASK: u64 = (1 << 21) - 1;
        [
            (self.0 & MASK) as u32,
            ((self.0 >> 21) & MASK) as u32,
            ((self.0 >> 42) & MASK) as u32,
        ]
    }
}

/// Unique key for a grid edge connecting two corners at a specific depth.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub(crate) struct EdgeKey {
    /// Axis along which the edge runs (`0 = X`, `1 = Y`, `2 = Z`).
    pub(crate) axis: u8,
    /// Octree depth of this edge.
    pub(crate) depth: u8,
    /// Global `d_grid` coordinate of the low endpoint (`c0`).
    pub(crate) start: CornerKey,
}

/// Unique key for a grid face center (used to cache consistent saddle
/// disambiguation between adjacent cells).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) struct FaceCenterKey {
    /// Normal axis of the face (`0 = X`, `1 = Y`, `2 = Z`).
    pub(crate) axis: u8,
    /// Octree depth of this face.
    pub(crate) depth: u8,
    /// Global `d_grid` coordinate of the face's low-low corner.
    pub(crate) origin: CornerKey,
}

/// Exact edge crossing along a sign-changing grid edge.
#[derive(Copy, Clone, Debug)]
pub(crate) struct EdgeCrossing {
    /// Parameter `t in [EDGE_CROSSING_EPS, 1 - EDGE_CROSSING_EPS]` from low
    /// corner (`c0`) to high corner (`c1`).
    pub(crate) t: f64,
    /// Quantized `f32` crossing position (guaranteed strictly interior to edge
    /// endpoints when distinct `f32` values exist).
    pub(crate) pos_f32: [f32; 3],
    /// Unit surface normal in world space (`[0, 0, 0]` if gradient vanished).
    pub(crate) normal: [f64; 3],
}

/// Isotropic cubic world-to-model mapping constructed by padding the input
/// bounding transform to a 1:1:1 cube around its center.
#[derive(Copy, Clone, Debug)]
pub(crate) struct IsotropicTransform {
    /// Canonical `[-1, 1]^3` -> model space matrix (`f32` for fidget-core).
    pub(crate) mat_f32: Matrix4<f32>,
    /// Canonical `[-1, 1]^3` -> model space matrix (`f64` for exact coords).
    pub(crate) mat_f64: Matrix4<f64>,
    /// Conformal 3×3 linear part (`M^T M = half_extent^2 * I`).
    pub(crate) linear_f64: Matrix3<f64>,
    /// World-space cube center (translation column of `mat_f64`).
    pub(crate) center_f64: Vector3<f64>,
    /// Uniform cube half-extent in world units (`cube_size = 2 * half_extent`).
    pub(crate) half_extent: f64,
    /// `true` iff `det(linear_f64) < 0` (orientation-reversing transform).
    pub(crate) reflected: bool,
    /// `true` iff the 3×3 linear part is axis-aligned (diagonal).
    pub(crate) axis_aligned: bool,
}

impl IsotropicTransform {
    /// Pads `world_to_model` to an isotropic 1:1:1 cube around its center.
    pub(crate) fn from_world_to_model(m: &Matrix4<f32>) -> Self {
        let mut mf = Matrix4::<f64>::zeros();
        for r in 0..4 {
            for c in 0..4 {
                mf[(r, c)] = m[(r, c)] as f64;
            }
        }
        let c0 = Vector3::new(mf[(0, 0)], mf[(1, 0)], mf[(2, 0)]);
        let c1 = Vector3::new(mf[(0, 1)], mf[(1, 1)], mf[(2, 1)]);
        let c2 = Vector3::new(mf[(0, 2)], mf[(1, 2)], mf[(2, 2)]);
        let s0 = c0.norm();
        let s1 = c1.norm();
        let s2 = c2.norm();
        let max_s = s0.max(s1).max(s2).max(f64::from(f32::EPSILON));

        let scale_col = |v: Vector3<f64>, s: f64, fallback: Vector3<f64>| {
            if s > 1e-12 {
                v * (max_s / s)
            } else {
                fallback * max_s
            }
        };
        let n0 = scale_col(c0, s0, Vector3::x());
        let n1 = scale_col(c1, s1, Vector3::y());
        let n2 = scale_col(c2, s2, Vector3::z());

        let mut iso_f64 = Matrix4::<f64>::identity();
        for r in 0..3 {
            iso_f64[(r, 0)] = n0[r];
            iso_f64[(r, 1)] = n1[r];
            iso_f64[(r, 2)] = n2[r];
            iso_f64[(r, 3)] = mf[(r, 3)];
        }
        let mut iso_f32 = Matrix4::<f32>::identity();
        for r in 0..4 {
            for c in 0..4 {
                iso_f32[(r, c)] = iso_f64[(r, c)] as f32;
            }
        }

        let linear_f64 = Matrix3::from_columns(&[n0, n1, n2]);
        let center_f64 = Vector3::new(mf[(0, 3)], mf[(1, 3)], mf[(2, 3)]);
        let det = linear_f64.determinant();
        let reflected = det < 0.0;
        let off_diag_tol = 1e-12 * max_s;
        let axis_aligned = linear_f64[(0, 1)].abs() <= off_diag_tol
            && linear_f64[(0, 2)].abs() <= off_diag_tol
            && linear_f64[(1, 0)].abs() <= off_diag_tol
            && linear_f64[(1, 2)].abs() <= off_diag_tol
            && linear_f64[(2, 0)].abs() <= off_diag_tol
            && linear_f64[(2, 1)].abs() <= off_diag_tol;

        Self {
            mat_f32: iso_f32,
            mat_f64: iso_f64,
            linear_f64,
            center_f64,
            half_extent: max_s,
            reflected,
            axis_aligned,
        }
    }

    /// Maps normalized `[0, 1]^3` coordinates to canonical `[-1, 1]^3`.
    #[inline]
    pub(crate) fn norm_to_canon(u: [f64; 3]) -> [f64; 3] {
        [2.0 * u[0] - 1.0, 2.0 * u[1] - 1.0, 2.0 * u[2] - 1.0]
    }

    /// Maps normalized `[0, 1]^3` coordinates to world/model space (`f64`).
    #[inline]
    pub(crate) fn norm_to_world(&self, u: [f64; 3]) -> [f64; 3] {
        let c = Self::norm_to_canon(u);
        let p = self.mat_f64.transform_point(&nalgebra::Point3::new(
            c[0], c[1], c[2],
        ));
        [p.x, p.y, p.z]
    }

    /// Maps a global `d_grid` integer corner coordinate to normalized `[0, 1]^3`.
    #[inline]
    pub(crate) fn grid_to_norm(g: [u32; 3], d_grid: u8) -> [f64; 3] {
        let inv = 1.0 / ((1u64 << d_grid) as f64);
        [g[0] as f64 * inv, g[1] as f64 * inv, g[2] as f64 * inv]
    }

    /// Maps a global `d_grid` integer corner coordinate to canonical `[-1, 1]^3`.
    #[inline]
    pub(crate) fn grid_to_canon(g: [u32; 3], d_grid: u8) -> [f32; 3] {
        let u = Self::grid_to_norm(g, d_grid);
        let c = Self::norm_to_canon(u);
        [c[0] as f32, c[1] as f32, c[2] as f32]
    }

    /// Maps a cell's `(depth, coord)` and local `[0, 1]^3` offset to world space.
    #[inline]
    pub(crate) fn cell_local_to_world(
        &self,
        depth: u8,
        coord: [u32; 3],
        local: [f64; 3],
    ) -> [f64; 3] {
        let inv = 1.0 / ((1u64 << depth) as f64);
        let u = [
            (coord[0] as f64 + local[0]) * inv,
            (coord[1] as f64 + local[1]) * inv,
            (coord[2] as f64 + local[2]) * inv,
        ];
        self.norm_to_world(u)
    }

    /// Maps a cell's `(depth, coord)` and local `[0, 1]^3` offset to quantized
    /// `f32` world coordinates.
    ///
    /// For axis-aligned cells, guarantees the quantized `f32` coordinate lies
    /// strictly inside `(lo_f32, hi_f32)` on all 3 axes whenever representable.
    /// For rotated transforms, quantizes directly from the strictly interior
    /// cell-local point without invalid component-wise world-axis clamping.
    #[inline]
    pub(crate) fn cell_local_to_world_f32(
        &self,
        depth: u8,
        coord: [u32; 3],
        local: [f64; 3],
    ) -> [f32; 3] {
        let w = self.cell_local_to_world(depth, coord, local);
        if self.axis_aligned {
            let cell_lo = self.cell_local_to_world(depth, coord, [0.0; 3]);
            let cell_hi = self.cell_local_to_world(depth, coord, [1.0; 3]);
            ensure_strictly_between_f32(w, cell_lo, cell_hi)
        } else {
            crate::predicates::normalize_zero_f32([
                w[0] as f32,
                w[1] as f32,
                w[2] as f32,
            ])
        }
    }

    /// Maps a cell's `(depth, coord)` to canonical `[-1, 1]^3` intervals.
    #[inline]
    pub(crate) fn cell_canon_intervals(
        depth: u8,
        coord: [u32; 3],
    ) -> [Interval; 3] {
        let inv = 2.0 / ((1u64 << depth) as f64);
        let mut out = [Interval::new(-1.0, 1.0); 3];
        for k in 0..3 {
            let lo = -1.0 + (coord[k] as f64) * inv;
            let hi = -1.0 + ((coord[k] + 1) as f64) * inv;
            out[k] = Interval::new(lo as f32, hi as f32);
        }
        out
    }

    /// Maps a world-space point `p` back to canonical `[-1, 1]^3` coordinates.
    #[inline]
    pub(crate) fn world_to_canon(&self, p: [f64; 3]) -> [f32; 3] {
        let d = Vector3::new(p[0], p[1], p[2]) - self.center_f64;
        let inv_s2 = 1.0 / (self.half_extent * self.half_extent);
        let c = self.linear_f64.transpose() * d * inv_s2;
        [c.x as f32, c.y as f32, c.z as f32]
    }

    /// Maps a canonical gradient `∇_canon f` to the true world-space gradient
    /// `∇_world f = M^{-T} ∇_canon f = (1 / half_extent^2) * M * ∇_canon f`.
    #[inline]
    pub(crate) fn canon_grad_to_world(&self, g: [f32; 3]) -> [f64; 3] {
        let gv = Vector3::new(g[0] as f64, g[1] as f64, g[2] as f64);
        let inv_s2 = 1.0 / (self.half_extent * self.half_extent);
        let w = self.linear_f64 * gv * inv_s2;
        [w.x, w.y, w.z]
    }

    /// Maps a cell's `(depth, coord)` and local `[0, 1]^3` offset to canonical
    /// `[-1, 1]^3` coordinates.
    #[inline]
    pub(crate) fn cell_local_to_canon(
        depth: u8,
        coord: [u32; 3],
        local: [f64; 3],
    ) -> [f32; 3] {
        let inv = 2.0 / ((1u64 << depth) as f64);
        [
            (-1.0 + (coord[0] as f64 + local[0]) * inv) as f32,
            (-1.0 + (coord[1] as f64 + local[1]) * inv) as f32,
            (-1.0 + (coord[2] as f64 + local[2]) * inv) as f32,
        ]
    }

    /// Uniform cell edge length at `depth` in world units.
    #[inline]
    pub(crate) fn cell_size(&self, depth: u8) -> f64 {
        (2.0 * self.half_extent) / ((1u64 << depth) as f64)
    }
}

/// The 6 faces of a cube in order `-X, +X, -Y, +Y, -Z, +Z`, each listing its
/// 4 corners in CCW order when viewed from OUTSIDE the cube.
pub(crate) const FACE_CORNERS_CCW: [[u8; 4]; 6] = [
    [0, 4, 6, 2], // 0: -X
    [1, 3, 7, 5], // 1: +X
    [0, 1, 5, 4], // 2: -Y
    [2, 6, 7, 3], // 3: +Y
    [0, 2, 3, 1], // 4: -Z
    [4, 5, 7, 6], // 5: +Z
];

/// Returns `(axis, hi_side)` for face index `0..6`.
#[inline]
pub(crate) const fn face_axis_side(face: usize) -> (u8, bool) {
    ((face / 2) as u8, (face % 2) == 1)
}

/// Converts a pair of adjacent cube corners `(a, b)` into canonical local edge
/// index `0..12`: `axis * 4 + u_bit + 2 * v_bit` where `(axis, u, v)` is
/// right-handed (`(0,1,2)`, `(1,2,0)`, `(2,0,1)`).
#[inline]
pub(crate) const fn corners_to_local_edge(a: u8, b: u8) -> u8 {
    let diff = a ^ b;
    let axis = diff.trailing_zeros() as u8;
    let u = (axis + 1) % 3;
    let v = (axis + 2) % 3;
    let ub = ((a >> u) & 1) as u8;
    let vb = ((a >> v) & 1) as u8;
    axis * 4 + ub + 2 * vb
}

/// Returns the `(c0, c1)` corner pair (with `c0` having the axis bit 0 and
/// `c1` having it 1) for local edge `0..12`.
#[inline]
pub(crate) const fn local_edge_corners(edge: u8) -> (u8, u8) {
    let axis = edge / 4;
    let rem = edge % 4;
    let ub = rem & 1;
    let vb = (rem >> 1) & 1;
    let u = (axis + 1) % 3;
    let v = (axis + 2) % 3;
    let c0 = (ub << u) | (vb << v);
    let c1 = c0 | (1 << axis);
    (c0, c1)
}

/// One topological sheet (connected boundary loop) inside a leaf cell.
#[derive(Clone, Debug)]
pub(crate) struct SheetComponent {
    /// Ordered local edge indices (`0..12`) forming a closed oriented loop
    /// around `∂C`. For each consecutive pair `(e_a, e_b)` (wrapping around),
    /// the outward-facing cell-contained triangle is `[p(e_a), v_sheet, p(e_b)]`.
    pub(crate) loop_edges: ArrayVec<u8, 12>,
    /// Vertex position in cell-local `[0, 1]^3` coordinates (after sharp QEF
    /// solve and optional damped cell-clamped Newton projection).
    pub(crate) local_pos: [f64; 3],
    /// Unconstrained QEF intersection in cell-local coordinates (may lie
    /// outside `[0, 1]^3` when `qef_clamped` is `true`).
    pub(crate) unconstrained_local: [f64; 3],
    /// Quantized `f32` world-space position (strictly inside cell in `f32`).
    pub(crate) world_pos_f32: [f32; 3],
    /// Numerical rank (`0..=3`) of the QEF normal matrix.
    pub(crate) qef_rank: u8,
    /// `true` iff the unconstrained QEF optimum fell outside `[eps, 1 - eps]^3`.
    pub(crate) qef_clamped: bool,
    /// Dimensionless RMS plane residual from the sharp QEF solver.
    pub(crate) qef_rms: f64,
    /// Minimum pairwise dot product among valid unit edge-crossing normals on
    /// this sheet (`1.0` if fewer than 2 valid normals). Used to distinguish
    /// smooth/curved regions from genuine sharp CAD creases.
    pub(crate) min_normal_dot: f64,
    /// Per-axis feasible interior bounds `[smooth_box_lo, smooth_box_hi]` in
    /// cell-local `[0, 1]^3` coordinates for smooth/curved QEF clamping and
    /// Newton projection (applies [`SMOOTH_WALL_MARGIN`] only on cell faces
    /// actually crossed by this sheet and scaled down on tiny corner clips).
    pub(crate) smooth_box_lo: [f64; 3],
    pub(crate) smooth_box_hi: [f64; 3],
}

/// Per-leaf geometry and topology data.
#[derive(Clone, Debug)]
pub(crate) struct LeafData {
    /// 8-bit corner occupancy mask (`bit i = 1` iff `f(corner_i) < 0`).
    pub(crate) mask: u8,
    /// Oriented topological sheet components inside this cell (`1..=4`).
    pub(crate) sheets: ArrayVec<SheetComponent, 4>,
    /// Map from local edge `0..12` to owning sheet index (`u8::MAX` if inactive).
    pub(crate) edge_to_sheet: [u8; 12],
    /// `true` iff any of the 6 faces is a saddle face (4 sign-changing edges).
    pub(crate) has_saddle_face: bool,
    /// Max RMS QEF residual across all sheets in this cell.
    pub(crate) max_rms_residual: f64,
    /// Max pre-Newton gradient-normalized surface error `|f(p_qef)| / (|∇f| * h)`
    /// across all sheets in this cell (in dimensionless cell units).
    pub(crate) max_surf_err: f64,
    /// `true` iff any sheet's unconstrained QEF was clamped to `[eps, 1 - eps]^3`.
    pub(crate) any_clamped: bool,
    /// `true` iff any sheet's unconstrained QEF extrapolated far outside.
    pub(crate) any_extrapolated_far: bool,
}

/// Classification of an octree node.
#[derive(Clone, Debug)]
pub(crate) enum NodeKind {
    /// Strictly outside (`pruned_by_interval` records if interval arithmetic
    /// proved `f > 0` across the entire closed box).
    Empty { pruned_by_interval: bool },
    /// Strictly inside (`pruned_by_interval` records if interval arithmetic
    /// proved `f < 0` across the entire closed box).
    Full { pruned_by_interval: bool },
    /// Internal node with 8 child indices into [`AdaptiveOctree::nodes`].
    Branch([usize; 8]),
    /// Surface leaf cell with sign changes (`mask != 0 && mask != 255`).
    Leaf(Box<LeafData>),
}

/// A single node in the adaptive 2:1 balanced octree.
#[derive(Clone, Debug)]
pub(crate) struct OctreeNode {
    pub(crate) depth: u8,
    pub(crate) coord: [u32; 3],
    pub(crate) kind: NodeKind,
}

/// Adaptive isotropic 2:1 balanced octree for Certified MDC.
pub(crate) struct AdaptiveOctree {
    pub(crate) transform: IsotropicTransform,
    pub(crate) d_max: u8,
    pub(crate) d_grid: u8,
    pub(crate) qef_eps: f64,
    pub(crate) qef_refine_threshold: f64,
    pub(crate) nodes: Vec<OctreeNode>,
    /// Cached corner sign (`true` = inside, `f < 0.0`) by global `CornerKey`.
    pub(crate) corners: HashMap<CornerKey, bool>,
    /// Cached edge crossings by canonical `EdgeKey`.
    pub(crate) edges: HashMap<EdgeKey, EdgeCrossing>,
    /// Cached saddle-face center signs (`true` = inside) by `FaceCenterKey`.
    pub(crate) face_centers: HashMap<FaceCenterKey, bool>,
}

/// Helper evaluator holding thread-local fidget-core scratch buffers.
pub(crate) struct FieldEval<'a, F: Function + RenderHints> {
    handle: RenderHandle<F>,
    vars: &'a ShapeVars<f32>,
    mat: Matrix4<f32>,
    eval_float: ShapeBulkEval<F::FloatSliceEval>,
    eval_grad: ShapeBulkEval<F::GradSliceEval>,
    eval_interval: ShapeTracingEval<F::IntervalEval>,
    tape_storage: Vec<F::TapeStorage>,
}

impl<'a, F: Function + RenderHints + Clone> FieldEval<'a, F> {
    pub(crate) fn new(
        bound: &'a BoundShape<F, f32>,
        mat: Matrix4<f32>,
    ) -> Self {
        Self {
            handle: RenderHandle::new(bound.shape().clone()),
            vars: bound.vars(),
            mat,
            eval_float: Shape::<F>::new_float_slice_eval(),
            eval_grad: Shape::<F>::new_grad_slice_eval(),
            eval_interval: Shape::<F>::new_interval_eval(),
            tape_storage: Vec::new(),
        }
    }

    #[inline]
    pub(crate) fn eval_interval_box(
        &mut self,
        intervals: [Interval; 3],
    ) -> Interval {
        match self.eval_interval.eval_raw(
            self.handle.i_tape(&mut self.tape_storage),
            intervals[0],
            intervals[1],
            intervals[2],
            Some(&self.mat),
            self.vars,
        ) {
            Ok((i, _)) => i,
            Err(ShapeTracingEvalError::MissingVar(..)) => unreachable!(),
        }
    }

    pub(crate) fn eval_floats(
        &mut self,
        xs: &[f32],
        ys: &[f32],
        zs: &[f32],
    ) -> Vec<f32> {
        if xs.is_empty() {
            return Vec::new();
        }
        match self.eval_float.eval_raw(
            self.handle.f_tape(&mut self.tape_storage),
            xs,
            ys,
            zs,
            Some(&self.mat),
            ShapeBulkEval::<F::FloatSliceEval>::var_value(self.vars),
        ) {
            Ok(v) => v.to_vec(),
            Err(
                ShapeBulkEvalError::MissingVar(..)
                | ShapeBulkEvalError::MismatchedVarSlices { .. },
            ) => unreachable!(),
        }
    }

    pub(crate) fn eval_grads(
        &mut self,
        xs: &[f32],
        ys: &[f32],
        zs: &[f32],
    ) -> Vec<Grad> {
        if xs.is_empty() {
            return Vec::new();
        }
        let gx: Vec<Grad> =
            xs.iter().map(|&x| Grad::new(x, 1.0, 0.0, 0.0)).collect();
        let gy: Vec<Grad> =
            ys.iter().map(|&y| Grad::new(y, 0.0, 1.0, 0.0)).collect();
        let gz: Vec<Grad> =
            zs.iter().map(|&z| Grad::new(z, 0.0, 0.0, 1.0)).collect();
        match self.eval_grad.eval_raw(
            self.handle.g_tape(&mut self.tape_storage),
            &gx,
            &gy,
            &gz,
            Some(&self.mat),
            ShapeBulkEval::<F::GradSliceEval>::var_value(self.vars),
        ) {
            Ok(v) => v.to_vec(),
            Err(
                ShapeBulkEvalError::MissingVar(..)
                | ShapeBulkEvalError::MismatchedVarSlices { .. },
            ) => unreachable!(),
        }
    }

    /// Evaluates `(f, ∇f)` directly at world-space `f32` points (without a
    /// canonical `mat` transform roundtrip) so triangle-centroid SDF normal
    /// checks match external world-space field audits bit-for-bit.
    pub(crate) fn eval_grads_world(
        &mut self,
        xs: &[f32],
        ys: &[f32],
        zs: &[f32],
    ) -> Vec<Grad> {
        if xs.is_empty() {
            return Vec::new();
        }
        let gx: Vec<Grad> =
            xs.iter().map(|&x| Grad::new(x, 1.0, 0.0, 0.0)).collect();
        let gy: Vec<Grad> =
            ys.iter().map(|&y| Grad::new(y, 0.0, 1.0, 0.0)).collect();
        let gz: Vec<Grad> =
            zs.iter().map(|&z| Grad::new(z, 0.0, 0.0, 1.0)).collect();
        match self.eval_grad.eval_raw(
            self.handle.g_tape(&mut self.tape_storage),
            &gx,
            &gy,
            &gz,
            None,
            ShapeBulkEval::<F::GradSliceEval>::var_value(self.vars),
        ) {
            Ok(v) => v.to_vec(),
            Err(
                ShapeBulkEvalError::MissingVar(..)
                | ShapeBulkEvalError::MismatchedVarSlices { .. },
            ) => unreachable!(),
        }
    }
}

/// Result of a parallel top-down subtree interval classification down to
/// `d_base`.
#[derive(Clone, Debug)]
enum RawSubtree {
    Empty,
    Full,
    AmbiguousLeaf,
    Branch(Box<[RawSubtree; 8]>),
}

fn build_raw_subtree<F: Function + RenderHints + Clone>(
    eval: &mut RenderHandle<F>,
    eval_interval: &mut ShapeTracingEval<F::IntervalEval>,
    tape_storage: &mut Vec<F::TapeStorage>,
    shape_storage: &mut Vec<F::Storage>,
    workspace: &mut F::Workspace,
    mat: &Matrix4<f32>,
    vars: &ShapeVars<f32>,
    cancel: &CancelToken,
    depth: u8,
    coord: [u32; 3],
    target_depth: u8,
) -> Option<RawSubtree> {
    if cancel.is_cancelled() {
        return None;
    }
    let iv = IsotropicTransform::cell_canon_intervals(depth, coord);
    let (i, trace) = match eval_interval.eval_raw(
        eval.i_tape(tape_storage),
        iv[0],
        iv[1],
        iv[2],
        Some(mat),
        vars,
    ) {
        Ok(v) => v,
        Err(ShapeTracingEvalError::MissingVar(..)) => unreachable!(),
    };
    if i.lower() > 0.0 {
        return Some(RawSubtree::Empty);
    }
    if i.upper() < 0.0 {
        return Some(RawSubtree::Full);
    }
    if depth >= target_depth {
        return Some(RawSubtree::AmbiguousLeaf);
    }

    let sub_eval = if F::simplify_tree_during_meshing(depth as usize) {
        if let Some(tr) = trace.as_ref() {
            eval.simplify(tr, workspace, shape_storage, tape_storage)
        } else {
            eval
        }
    } else {
        eval
    };

    let mut children: [RawSubtree; 8] =
        std::array::from_fn(|_| RawSubtree::Empty);
    for c in 0..8u32 {
        let child_coord = [
            (coord[0] << 1) | (c & 1),
            (coord[1] << 1) | ((c >> 1) & 1),
            (coord[2] << 1) | ((c >> 2) & 1),
        ];
        children[c as usize] = build_raw_subtree(
            sub_eval,
            eval_interval,
            tape_storage,
            shape_storage,
            workspace,
            mat,
            vars,
            cancel,
            depth + 1,
            child_coord,
            target_depth,
        )?;
    }

    if children.iter().all(|ch| matches!(ch, RawSubtree::Empty)) {
        return Some(RawSubtree::Empty);
    }
    if children.iter().all(|ch| matches!(ch, RawSubtree::Full)) {
        return Some(RawSubtree::Full);
    }
    Some(RawSubtree::Branch(Box::new(children)))
}

impl AdaptiveOctree {
    /// Builds the initial adaptive isotropic 2:1 balanced octree for Stage 1.
    pub(crate) fn build<F: Function + RenderHints + Clone>(
        bound: &BoundShape<F, f32>,
        d_base: u8,
        max_extra_depth: u8,
        world_to_model: &Matrix4<f32>,
        qef_eps: f64,
        qef_refine_threshold: f64,
        threads: Option<&ThreadPool>,
        cancel: &CancelToken,
        progress: Option<&ProgressSink>,
    ) -> Option<Self> {
        let d_base = d_base.min(MAX_CERTIFIED_MDC_DEPTH);
        let d_max = (d_base.saturating_add(max_extra_depth)).min(18);
        // Reserve extra levels above d_max for sub-cell hidden-surface
        // detection (e.g., 0.2 mm needle at depth 5).
        let d_sub_limit = (d_max.saturating_add(2)).min(19);
        // Strictly greater than d_sub_limit so saddle-face center keys at
        // depth == d_sub_limit never underflow `(d_grid - depth - 1)`.
        // Since d_sub_limit <= 19, d_grid <= 20 and `1 << 20` fits in 21 bits.
        let d_grid = d_sub_limit + 1;

        let transform = IsotropicTransform::from_world_to_model(world_to_model);

        // 1. Parallel top-down interval subdivision to `d_base`.
        let raw_root = Self::build_raw_tree(
            bound,
            &transform.mat_f32,
            d_base,
            threads,
            cancel,
            progress,
        )?;

        let mut tree = Self {
            transform,
            d_max,
            d_grid,
            qef_eps,
            qef_refine_threshold,
            nodes: Vec::new(),
            corners: HashMap::new(),
            edges: HashMap::new(),
            face_centers: HashMap::new(),
        };

        // Materialize raw tree into `tree.nodes`.
        let mut ambiguous_leaves: Vec<usize> = Vec::new();
        tree.materialize_raw(&raw_root, 0, [0, 0, 0], &mut ambiguous_leaves);

        if cancel.is_cancelled() {
            return None;
        }

        // 2. Evaluate all base ambiguous leaves (corners, sub-cell probes,
        //    edges, QEFs), and adaptively refine high-residual / multi-sheet /
        //    saddle / hidden-surface cells.
        let mut feval = FieldEval::new(bound, tree.transform.mat_f32);

        // First classify all base ambiguous leaves and detect sub-cell hidden
        // surfaces (where all 8 corners have the same sign yet interval eval
        // was ambiguous).
        tree.classify_and_refine_initial(
            &mut feval,
            ambiguous_leaves,
            d_sub_limit,
            cancel,
        )?;

        // 3. Enforce 2:1 balance (faces + edges) and coarse-to-fine sign &
        //    single-sheet compatibility.
        tree.enforce_balance_and_compat(&mut feval, cancel)?;

        Some(tree)
    }

    fn build_raw_tree<F: Function + RenderHints + Clone>(
        bound: &BoundShape<F, f32>,
        mat: &Matrix4<f32>,
        d_base: u8,
        threads: Option<&ThreadPool>,
        cancel: &CancelToken,
        progress: Option<&ProgressSink>,
    ) -> Option<RawSubtree> {
        let shape = bound.shape();
        let vars = bound.vars();

        let split_depth = if threads.is_some() && d_base >= 2 {
            d_base.min(3)
        } else {
            0
        };

        if split_depth == 0 {
            if let Some(p) = progress {
                p(0, 1);
            }
            let mut rh = RenderHandle::new(shape.clone());
            let mut eval_iv = Shape::<F>::new_interval_eval();
            let mut tape_s = Vec::new();
            let mut shape_s = Vec::new();
            let mut ws = Default::default();
            let res = build_raw_subtree(
                &mut rh,
                &mut eval_iv,
                &mut tape_s,
                &mut shape_s,
                &mut ws,
                mat,
                vars,
                cancel,
                0,
                [0, 0, 0],
                d_base,
            )?;
            if let Some(p) = progress {
                p(1, 1);
            }
            return Some(res);
        }

        // First prune down to `split_depth` on a single thread (tiny: <= 512
        // cells) so we only enqueue ambiguous subtrees for rayon workers.
        let mut rh_top = RenderHandle::new(shape.clone());
        let mut eval_iv_top = Shape::<F>::new_interval_eval();
        let mut tape_top = Vec::new();
        let mut shape_top = Vec::new();
        let mut ws_top = Default::default();
        let mut top = build_raw_subtree(
            &mut rh_top,
            &mut eval_iv_top,
            &mut tape_top,
            &mut shape_top,
            &mut ws_top,
            mat,
            vars,
            cancel,
            0,
            [0, 0, 0],
            split_depth,
        )?;

        let mut tasks: Vec<(u8, [u32; 3])> = Vec::new();
        fn collect_tasks(
            node: &RawSubtree,
            depth: u8,
            coord: [u32; 3],
            out: &mut Vec<(u8, [u32; 3])>,
        ) {
            match node {
                RawSubtree::AmbiguousLeaf => out.push((depth, coord)),
                RawSubtree::Branch(ch) => {
                    for c in 0..8u32 {
                        let cc = [
                            (coord[0] << 1) | (c & 1),
                            (coord[1] << 1) | ((c >> 1) & 1),
                            (coord[2] << 1) | ((c >> 2) & 1),
                        ];
                        collect_tasks(&ch[c as usize], depth + 1, cc, out);
                    }
                }
                RawSubtree::Empty | RawSubtree::Full => {}
            }
        }
        collect_tasks(&top, 0, [0, 0, 0], &mut tasks);

        if tasks.is_empty() {
            if let Some(p) = progress {
                p(1, 1);
            }
            return Some(top);
        }

        let total_tasks = tasks.len() as u32;
        let done_tasks = AtomicU32::new(0);
        if let Some(p) = progress {
            p(0, total_tasks);
        }

        let mut rh_proto = RenderHandle::new(shape.clone());
        let _ = rh_proto.i_tape(&mut Vec::new());

        let pool = threads.unwrap();
        let results: Option<Vec<RawSubtree>> = pool.run(|| {
            tasks
                .par_iter()
                .map_init(
                    || {
                        (
                            rh_proto.clone(),
                            Shape::<F>::new_interval_eval(),
                            Vec::<F::TapeStorage>::new(),
                            Vec::<F::Storage>::new(),
                            F::Workspace::default(),
                        )
                    },
                    |(rh, eval_iv, tape_s, shape_s, ws), &(d, coord)| {
                        let sub = build_raw_subtree(
                            rh, eval_iv, tape_s, shape_s, ws, mat, vars, cancel,
                            d, coord, d_base,
                        )?;
                        if let Some(p) = progress {
                            let done =
                                done_tasks.fetch_add(1, Ordering::Relaxed) + 1;
                            p(done, total_tasks);
                        }
                        Some(sub)
                    },
                )
                .collect()
        });
        let results = results?;

        // Splice worker results back into `top`.
        let mut cursor = 0usize;
        fn splice(
            node: &mut RawSubtree,
            results: &[RawSubtree],
            cursor: &mut usize,
        ) {
            match node {
                RawSubtree::AmbiguousLeaf => {
                    *node = results[*cursor].clone();
                    *cursor += 1;
                }
                RawSubtree::Branch(ch) => {
                    for child in ch.iter_mut() {
                        splice(child, results, cursor);
                    }
                    if ch.iter().all(|c| matches!(c, RawSubtree::Empty)) {
                        *node = RawSubtree::Empty;
                    } else if ch.iter().all(|c| matches!(c, RawSubtree::Full)) {
                        *node = RawSubtree::Full;
                    }
                }
                RawSubtree::Empty | RawSubtree::Full => {}
            }
        }
        splice(&mut top, &results, &mut cursor);
        debug_assert_eq!(cursor, results.len());
        Some(top)
    }

    fn materialize_raw(
        &mut self,
        raw: &RawSubtree,
        depth: u8,
        coord: [u32; 3],
        ambiguous_leaves: &mut Vec<usize>,
    ) -> usize {
        let idx = self.nodes.len();
        match raw {
            RawSubtree::Empty => {
                self.nodes.push(OctreeNode {
                    depth,
                    coord,
                    kind: NodeKind::Empty {
                        pruned_by_interval: true,
                    },
                });
            }
            RawSubtree::Full => {
                self.nodes.push(OctreeNode {
                    depth,
                    coord,
                    kind: NodeKind::Full {
                        pruned_by_interval: true,
                    },
                });
            }
            RawSubtree::AmbiguousLeaf => {
                self.nodes.push(OctreeNode {
                    depth,
                    coord,
                    kind: NodeKind::Empty {
                        pruned_by_interval: false,
                    },
                });
                ambiguous_leaves.push(idx);
            }
            RawSubtree::Branch(children) => {
                self.nodes.push(OctreeNode {
                    depth,
                    coord,
                    kind: NodeKind::Branch([0; 8]),
                });
                let mut child_ids = [0usize; 8];
                for c in 0..8u32 {
                    let cc = [
                        (coord[0] << 1) | (c & 1),
                        (coord[1] << 1) | ((c >> 1) & 1),
                        (coord[2] << 1) | ((c >> 2) & 1),
                    ];
                    child_ids[c as usize] = self.materialize_raw(
                        &children[c as usize],
                        depth + 1,
                        cc,
                        ambiguous_leaves,
                    );
                }
                self.nodes[idx].kind = NodeKind::Branch(child_ids);
            }
        }
        idx
    }

    /// Global `CornerKey` of corner `c in 0..8` of node `(depth, coord)`.
    #[inline]
    pub(crate) fn corner_key(
        &self,
        depth: u8,
        coord: [u32; 3],
        c: u8,
    ) -> CornerKey {
        let shift = self.d_grid - depth;
        let gx = (coord[0] + ((c & 1) as u32)) << shift;
        let gy = (coord[1] + (((c >> 1) & 1) as u32)) << shift;
        let gz = (coord[2] + (((c >> 2) & 1) as u32)) << shift;
        CornerKey::pack(gx, gy, gz)
    }

    /// Global `EdgeKey` for local edge `e in 0..12` of node `(depth, coord)`.
    #[inline]
    pub(crate) fn edge_key(
        &self,
        depth: u8,
        coord: [u32; 3],
        local_edge: u8,
    ) -> EdgeKey {
        let (c0, _c1) = local_edge_corners(local_edge);
        EdgeKey {
            axis: local_edge / 4,
            depth,
            start: self.corner_key(depth, coord, c0),
        }
    }

    /// Global `FaceCenterKey` for face `face in 0..6` of node `(depth, coord)`.
    #[inline]
    pub(crate) fn face_center_key(
        &self,
        depth: u8,
        coord: [u32; 3],
        face: usize,
    ) -> FaceCenterKey {
        let (axis, hi) = face_axis_side(face);
        let origin_corner = if hi { 1u8 << axis } else { 0u8 };
        FaceCenterKey {
            axis,
            depth,
            origin: self.corner_key(depth, coord, origin_corner),
        }
    }

    /// Batch-evaluates any uncached corners in `keys`.
    pub(crate) fn ensure_corners<F: Function + RenderHints + Clone>(
        &mut self,
        feval: &mut FieldEval<'_, F>,
        keys: &[CornerKey],
    ) {
        let mut missing: Vec<CornerKey> = Vec::new();
        let mut seen: HashSet<CornerKey> = HashSet::new();
        for &k in keys {
            if !self.corners.contains_key(&k) && seen.insert(k) {
                missing.push(k);
            }
        }
        if missing.is_empty() {
            return;
        }
        const CHUNK: usize = 4096;
        let mut xs = Vec::with_capacity(CHUNK);
        let mut ys = Vec::with_capacity(CHUNK);
        let mut zs = Vec::with_capacity(CHUNK);
        for chunk in missing.chunks(CHUNK) {
            xs.clear();
            ys.clear();
            zs.clear();
            for &k in chunk {
                let g = k.unpack();
                let c = IsotropicTransform::grid_to_canon(g, self.d_grid);
                xs.push(c[0]);
                ys.push(c[1]);
                zs.push(c[2]);
            }
            let vals = feval.eval_floats(&xs, &ys, &zs);
            for (&k, &v) in chunk.iter().zip(vals.iter()) {
                self.corners.insert(k, v < 0.0);
            }
        }
    }

    /// Evaluates corner occupancy mask for node `node_idx` (assuming corners
    /// have been ensured).
    #[inline]
    fn corner_mask_of(&self, depth: u8, coord: [u32; 3]) -> u8 {
        let mut mask = 0u8;
        for c in 0..8u8 {
            if *self.corners.get(&self.corner_key(depth, coord, c)).unwrap() {
                mask |= 1 << c;
            }
        }
        mask
    }

    /// Batch-evaluates any uncached edge crossings (bisection + gradient +
    /// zero-gradient tie nudge).
    pub(crate) fn ensure_edges<F: Function + RenderHints + Clone>(
        &mut self,
        feval: &mut FieldEval<'_, F>,
        keys: &[EdgeKey],
    ) {
        let mut missing: Vec<EdgeKey> = Vec::new();
        let mut seen: HashSet<EdgeKey> = HashSet::new();
        for &k in keys {
            if !self.edges.contains_key(&k) && seen.insert(k) {
                missing.push(k);
            }
        }
        if missing.is_empty() {
            return;
        }

        // Gather endpoint normalized coordinates and signs for each edge.
        let n = missing.len();
        let mut p0s: Vec<[f64; 3]> = Vec::with_capacity(n);
        let mut p1s: Vec<[f64; 3]> = Vec::with_capacity(n);
        let mut lo_in: Vec<bool> = Vec::with_capacity(n);
        let mut t_lo: Vec<f64> = vec![0.0; n];
        let mut t_hi: Vec<f64> = vec![1.0; n];

        let mut needed_corners = Vec::with_capacity(2 * n);
        for &ek in &missing {
            let g0 = ek.start.unpack();
            let step = 1u32 << (self.d_grid - ek.depth);
            let mut g1 = g0;
            g1[ek.axis as usize] += step;
            needed_corners.push(ek.start);
            needed_corners.push(CornerKey::pack(g1[0], g1[1], g1[2]));
        }
        self.ensure_corners(feval, &needed_corners);

        for &ek in &missing {
            let g0 = ek.start.unpack();
            let step = 1u32 << (self.d_grid - ek.depth);
            let mut g1 = g0;
            g1[ek.axis as usize] += step;
            let u0 = IsotropicTransform::grid_to_norm(g0, self.d_grid);
            let u1 = IsotropicTransform::grid_to_norm(g1, self.d_grid);
            p0s.push(u0);
            p1s.push(u1);
            lo_in.push(*self.corners.get(&ek.start).unwrap());
        }

        // Vectorized bisection across all missing edges in parallel chunks.
        let mut xs = vec![0.0f32; n];
        let mut ys = vec![0.0f32; n];
        let mut zs = vec![0.0f32; n];
        for _ in 0..EDGE_BISECT_ITERS {
            for i in 0..n {
                let tm = 0.5 * (t_lo[i] + t_hi[i]);
                let u = [
                    p0s[i][0] + tm * (p1s[i][0] - p0s[i][0]),
                    p0s[i][1] + tm * (p1s[i][1] - p0s[i][1]),
                    p0s[i][2] + tm * (p1s[i][2] - p0s[i][2]),
                ];
                let c = IsotropicTransform::norm_to_canon(u);
                xs[i] = c[0] as f32;
                ys[i] = c[1] as f32;
                zs[i] = c[2] as f32;
            }
            let vals = feval.eval_floats(&xs, &ys, &zs);
            for i in 0..n {
                let tm = 0.5 * (t_lo[i] + t_hi[i]);
                let mid_in = vals[i] < 0.0;
                if mid_in == lo_in[i] {
                    t_lo[i] = tm;
                } else {
                    t_hi[i] = tm;
                }
            }
        }

        // Compute final clamped crossing points and evaluate gradients.
        let mut ts = Vec::with_capacity(n);
        let mut canon_pts = Vec::with_capacity(n);
        let mut world_pts_f32 = Vec::with_capacity(n);

        for i in 0..n {
            let t_raw = 0.5 * (t_lo[i] + t_hi[i]);
            let t = t_raw.clamp(EDGE_CROSSING_EPS, 1.0 - EDGE_CROSSING_EPS);
            ts.push(t);
            let u = [
                p0s[i][0] + t * (p1s[i][0] - p0s[i][0]),
                p0s[i][1] + t * (p1s[i][1] - p0s[i][1]),
                p0s[i][2] + t * (p1s[i][2] - p0s[i][2]),
            ];
            let c = IsotropicTransform::norm_to_canon(u);
            canon_pts.push([c[0] as f32, c[1] as f32, c[2] as f32]);
            xs[i] = c[0] as f32;
            ys[i] = c[1] as f32;
            zs[i] = c[2] as f32;

            let w0 = self.transform.norm_to_world(p0s[i]);
            let w1 = self.transform.norm_to_world(p1s[i]);
            let w = self.transform.norm_to_world(u);
            let wf = if self.transform.axis_aligned {
                ensure_strictly_between_f32(w, w0, w1)
            } else {
                ensure_edge_distinct_from_endpoints_f32(
                    &self.transform,
                    p0s[i],
                    p1s[i],
                    t,
                    w,
                    w0,
                    w1,
                )
            };
            world_pts_f32.push(wf);
        }

        let mut grads = feval.eval_grads(&xs, &ys, &zs);

        // Zero-gradient tie nudge (matching fidget octree.rs): an exact min/max
        // tie on a grid-aligned plane can produce a zero gradient; nudge slightly
        // along a generic direction to recover the true surface normal.
        let is_bad = |g: &Grad| {
            g.dx.is_nan()
                || g.dy.is_nan()
                || g.dz.is_nan()
                || (g.dx == 0.0 && g.dy == 0.0 && g.dz == 0.0)
        };
        if grads.iter().any(is_bad) {
            const NUDGE: f32 = 1e-5;
            let dir =
                Vector3::new(1.0f32, 2.0f32.sqrt(), 3.0f32.sqrt()).normalize();
            for sign in [1.0f32, -1.0] {
                let todo: Vec<usize> = (0..n)
                    .filter(|&i| is_bad(&grads[i]))
                    .collect();
                if todo.is_empty() {
                    break;
                }
                let mut nx = Vec::with_capacity(todo.len());
                let mut ny = Vec::with_capacity(todo.len());
                let mut nz = Vec::with_capacity(todo.len());
                for &i in &todo {
                    nx.push(canon_pts[i][0] + dir.x * sign * NUDGE);
                    ny.push(canon_pts[i][1] + dir.y * sign * NUDGE);
                    nz.push(canon_pts[i][2] + dir.z * sign * NUDGE);
                }
                let nudged = feval.eval_grads(&nx, &ny, &nz);
                for (&i, &g) in todo.iter().zip(nudged.iter()) {
                    if !is_bad(&g) {
                        grads[i] = g;
                    }
                }
            }
        }

        for i in 0..n {
            let g = grads[i];
            let normal = if !g.dx.is_nan() && !g.dy.is_nan() && !g.dz.is_nan() {
                // `eval_grads` differentiates w.r.t. canonical `[-1, 1]^3`
                // coordinates when `mat` is applied inside fidget-core.
                // Map canonical gradient back to unit local/world normal.
                let gc = Vector3::new(g.dx as f64, g.dy as f64, g.dz as f64);
                let len = gc.norm();
                if len > 1e-12 && len.is_finite() {
                    let gn = gc / len;
                    [gn.x, gn.y, gn.z]
                } else {
                    [0.0, 0.0, 0.0]
                }
            } else {
                [0.0, 0.0, 0.0]
            };

            self.edges.insert(
                missing[i],
                EdgeCrossing {
                    t: ts[i],
                    pos_f32: world_pts_f32[i],
                    normal,
                },
            );
        }
    }

    /// Evaluates any uncached saddle-face center signs.
    pub(crate) fn ensure_face_centers<F: Function + RenderHints + Clone>(
        &mut self,
        feval: &mut FieldEval<'_, F>,
        keys: &[FaceCenterKey],
    ) {
        let mut missing: Vec<FaceCenterKey> = Vec::new();
        let mut seen: HashSet<FaceCenterKey> = HashSet::new();
        for &k in keys {
            if !self.face_centers.contains_key(&k) && seen.insert(k) {
                missing.push(k);
            }
        }
        if missing.is_empty() {
            return;
        }
        let mut xs = Vec::with_capacity(missing.len());
        let mut ys = Vec::with_capacity(missing.len());
        let mut zs = Vec::with_capacity(missing.len());
        for &k in &missing {
            let g0 = k.origin.unpack();
            let half = 1u32 << (self.d_grid - k.depth - 1);
            let u = ((k.axis + 1) % 3) as usize;
            let v = ((k.axis + 2) % 3) as usize;
            let mut gm = g0;
            gm[u] += half;
            gm[v] += half;
            let c = IsotropicTransform::grid_to_canon(gm, self.d_grid);
            xs.push(c[0]);
            ys.push(c[1]);
            zs.push(c[2]);
        }
        let vals = feval.eval_floats(&xs, &ys, &zs);
        for (&k, &v) in missing.iter().zip(vals.iter()) {
            self.face_centers.insert(k, v < 0.0);
        }
    }

    /// Builds `LeafData` for a batch of leaf node indices (evaluating their
    /// corners, saddle face centers, sign-changing edges, loops, and sharp QEFs).
    pub(crate) fn populate_leaves<F: Function + RenderHints + Clone>(
        &mut self,
        feval: &mut FieldEval<'_, F>,
        leaf_ids: &[usize],
    ) {
        if leaf_ids.is_empty() {
            return;
        }
        let mut corner_keys = Vec::with_capacity(leaf_ids.len() * 8);
        for &id in leaf_ids {
            let n = &self.nodes[id];
            for c in 0..8u8 {
                corner_keys.push(self.corner_key(n.depth, n.coord, c));
            }
        }
        self.ensure_corners(feval, &corner_keys);

        let mut edge_keys = Vec::new();
        let mut face_keys = Vec::new();
        let mut masks = Vec::with_capacity(leaf_ids.len());

        for &id in leaf_ids {
            let n = &self.nodes[id];
            let mask = self.corner_mask_of(n.depth, n.coord);
            masks.push(mask);
            if mask == 0 || mask == 255 {
                continue;
            }
            for e in 0..12u8 {
                let (c0, c1) = local_edge_corners(e);
                if ((mask >> c0) & 1) != ((mask >> c1) & 1) {
                    edge_keys.push(self.edge_key(n.depth, n.coord, e));
                }
            }
            for f in 0..6usize {
                let fc = FACE_CORNERS_CCW[f];
                let s0 = (mask >> fc[0]) & 1;
                let s1 = (mask >> fc[1]) & 1;
                let s2 = (mask >> fc[2]) & 1;
                let s3 = (mask >> fc[3]) & 1;
                if s0 != s1 && s1 != s2 && s2 != s3 && s3 != s0 {
                    face_keys.push(self.face_center_key(n.depth, n.coord, f));
                }
            }
        }
        self.ensure_edges(feval, &edge_keys);
        self.ensure_face_centers(feval, &face_keys);

        let mut populated_leaf_ids = Vec::with_capacity(leaf_ids.len());
        for (&id, &mask) in leaf_ids.iter().zip(masks.iter()) {
            let depth = self.nodes[id].depth;
            let coord = self.nodes[id].coord;
            if mask == 0 {
                self.nodes[id].kind = NodeKind::Empty {
                    pruned_by_interval: false,
                };
                continue;
            }
            if mask == 255 {
                self.nodes[id].kind = NodeKind::Full {
                    pruned_by_interval: false,
                };
                continue;
            }
            let leaf_data = self.build_leaf_data(depth, coord, mask);
            self.nodes[id].kind = NodeKind::Leaf(Box::new(leaf_data));
            populated_leaf_ids.push(id);
        }

        // Batch-measure pre-Newton surface error |f(p_qef)| / (|∇f| * h) on all
        // newly populated leaves (used by Stage 1 surface-error refinement) and
        // apply damped cell-clamped Newton projection onto f = 0 for vertices
        // drifting off curved rounds/fillets without smearing sharp creases.
        self.measure_and_project_leaves(feval, &populated_leaf_ids);
    }

    /// Measures gradient-normalized surface error at each sheet's QEF vertex
    /// and applies up to 3 damped, cell-clamped Newton steps onto `f = 0` for
    /// off-surface curved/clamped vertices while leaving sharp `f(p_qef) ≈ 0`
    /// creases untouched.
    fn measure_and_project_leaves<F: Function + RenderHints + Clone>(
        &mut self,
        feval: &mut FieldEval<'_, F>,
        leaf_ids: &[usize],
    ) {
        if leaf_ids.is_empty() {
            return;
        }
        struct Entry {
            node_id: usize,
            sheet_idx: usize,
            depth: u8,
            coord: [u32; 3],
            pos: [f64; 3],
            lo: [f64; 3],
            hi: [f64; 3],
            cur_f: f64,
            cur_grad: [f64; 3],
            cur_gnorm: f64,
            active: bool,
            damp: f64,
        }

        let eps = self.qef_eps.clamp(1e-7, 0.49);
        let default_lo = [eps; 3];
        let default_hi = [1.0 - eps; 3];

        let mut entries = Vec::with_capacity(leaf_ids.len());
        let mut xs = Vec::with_capacity(leaf_ids.len());
        let mut ys = Vec::with_capacity(leaf_ids.len());
        let mut zs = Vec::with_capacity(leaf_ids.len());

        for &id in leaf_ids {
            let depth = self.nodes[id].depth;
            let coord = self.nodes[id].coord;
            let NodeKind::Leaf(leaf) = &self.nodes[id].kind else {
                continue;
            };
            for (si, sheet) in leaf.sheets.iter().enumerate() {
                let c = IsotropicTransform::cell_local_to_canon(
                    depth,
                    coord,
                    sheet.local_pos,
                );
                xs.push(c[0]);
                ys.push(c[1]);
                zs.push(c[2]);
                entries.push(Entry {
                    node_id: id,
                    sheet_idx: si,
                    depth,
                    coord,
                    pos: sheet.local_pos,
                    lo: default_lo,
                    hi: default_hi,
                    cur_f: 0.0,
                    cur_grad: [0.0; 3],
                    cur_gnorm: 0.0,
                    active: false,
                    damp: 1.0,
                });
            }
        }
        if entries.is_empty() {
            return;
        }

        // Initial batched evaluation at QEF vertices.
        const CHUNK: usize = 4096;
        let mut init_grads = Vec::with_capacity(entries.len());
        for start in (0..entries.len()).step_by(CHUNK) {
            let end = (start + CHUNK).min(entries.len());
            init_grads.extend(feval.eval_grads(
                &xs[start..end],
                &ys[start..end],
                &zs[start..end],
            ));
        }

        let mut any_active = false;
        let mut pre_clamped_indices: Vec<usize> = Vec::new();
        for (ei, (entry, g)) in entries.iter_mut().zip(init_grads.iter()).enumerate() {
            let gn = ((g.dx as f64).powi(2)
                + (g.dy as f64).powi(2)
                + (g.dz as f64).powi(2))
            .sqrt();
            let canon_h = 2.0 / ((1u64 << entry.depth) as f64);
            if !g.v.is_finite() || !gn.is_finite() || !(gn > 1e-12) {
                continue;
            }
            let surf_err_cells = (g.v as f64).abs() / (gn * canon_h);
            entry.cur_f = g.v as f64;
            entry.cur_grad = [g.dx as f64, g.dy as f64, g.dz as f64];
            entry.cur_gnorm = gn;

            if let NodeKind::Leaf(leaf) = &mut self.nodes[entry.node_id].kind {
                if surf_err_cells > leaf.max_surf_err {
                    leaf.max_surf_err = surf_err_cells;
                }
                let sh = &leaf.sheets[entry.sheet_idx];
                // Preserve sharp unclamped QEF creases/corners that already sit
                // tightly on f = 0, AND avoid running 1-plane Newton projection
                // on clamped acute-wedge sheets (min_normal_dot < -0.25) where
                // single-plane projection slams a shared tip vertex sideways
                // onto one of the two acute faces and triggers crossings.
                let is_tight_sharp_crease = sh.qef_rank >= 2
                    && sh.min_normal_dot <= 0.906_307_787 // genuine crease (>= 25°)
                    && !sh.qef_clamped
                    && sh.qef_rms < 0.005
                    && surf_err_cells < 0.01;
                let is_clamped_acute_wedge = sh.qef_rank >= 2
                    && sh.qef_clamped
                    && sh.min_normal_dot < -0.25;
                // Apply smooth interior wall margins on smooth/curved cells
                // (rank <= 1, gentle normal spread < 25°, or smooth curved
                // rounds with normal spread < 48° whose QEF clamped or
                // overshot f = 0). Genuine sharp creases keep [eps, 1-eps]^3.
                let use_smooth_box = (sh.qef_rank <= 1
                    && sh.min_normal_dot > 0.707_106_781) // not antiparallel sliver/wedge
                    || sh.min_normal_dot > 0.906_307_787 // cos(25°)
                    || (sh.min_normal_dot > 0.669_130_606 // cos(48°)
                        && (sh.qef_clamped || surf_err_cells > 0.01));
                if use_smooth_box {
                    entry.lo = sh.smooth_box_lo;
                    entry.hi = sh.smooth_box_hi;
                }

                let clamped_pos = [
                    entry.pos[0].clamp(entry.lo[0], entry.hi[0]),
                    entry.pos[1].clamp(entry.lo[1], entry.hi[1]),
                    entry.pos[2].clamp(entry.lo[2], entry.hi[2]),
                ];
                let moved_to_box = clamped_pos != entry.pos;
                if moved_to_box {
                    entry.pos = clamped_pos;
                    pre_clamped_indices.push(ei);
                }

                if (!is_tight_sharp_crease
                    && !is_clamped_acute_wedge
                    && surf_err_cells > 0.002)
                    || moved_to_box
                {
                    entry.active = true;
                    any_active = true;
                }
            }
        }

        // Refresh f and ∇f for any smooth-round vertices pulled inward from a
        // shared cell wall before running damped Newton projection onto f = 0.
        if !pre_clamped_indices.is_empty() {
            let mut pxs = Vec::with_capacity(pre_clamped_indices.len());
            let mut pys = Vec::with_capacity(pre_clamped_indices.len());
            let mut pzs = Vec::with_capacity(pre_clamped_indices.len());
            for &ei in &pre_clamped_indices {
                let entry = &entries[ei];
                let c = IsotropicTransform::cell_local_to_canon(
                    entry.depth,
                    entry.coord,
                    entry.pos,
                );
                pxs.push(c[0]);
                pys.push(c[1]);
                pzs.push(c[2]);
            }
            let mut pgrads = Vec::with_capacity(pre_clamped_indices.len());
            for start in (0..pre_clamped_indices.len()).step_by(CHUNK) {
                let end = (start + CHUNK).min(pre_clamped_indices.len());
                pgrads.extend(feval.eval_grads(
                    &pxs[start..end],
                    &pys[start..end],
                    &pzs[start..end],
                ));
            }
            for (&ei, g) in pre_clamped_indices.iter().zip(pgrads.iter()) {
                let gn = ((g.dx as f64).powi(2)
                    + (g.dy as f64).powi(2)
                    + (g.dz as f64).powi(2))
                .sqrt();
                if g.v.is_finite() && gn.is_finite() && gn > 1e-12 {
                    let entry = &mut entries[ei];
                    entry.cur_f = g.v as f64;
                    entry.cur_grad = [g.dx as f64, g.dy as f64, g.dz as f64];
                    entry.cur_gnorm = gn;
                }
            }
        }

        // Up to 4 vectorized damped cell-clamped Newton iterations onto f = 0.
        if any_active {
            let mut active_indices: Vec<usize> = Vec::new();
            let mut cand_pos: Vec<[f64; 3]> = Vec::new();
            let mut cxs: Vec<f32> = Vec::new();
            let mut cys: Vec<f32> = Vec::new();
            let mut czs: Vec<f32> = Vec::new();

            for _iter in 0..4 {
                active_indices.clear();
                cand_pos.clear();
                cxs.clear();
                cys.clear();
                czs.clear();

                for (ei, entry) in entries.iter().enumerate() {
                    if !entry.active {
                        continue;
                    }
                    let canon_h = 2.0 / ((1u64 << entry.depth) as f64);
                    // Project gradient onto the feasible tangent cone when
                    // sitting on a box wall so Newton slides cleanly along the
                    // margin face onto f = 0 instead of stalling into the wall.
                    let mut pg = entry.cur_grad;
                    for k in 0..3 {
                        let step_sign = -entry.cur_f * pg[k];
                        if (entry.pos[k] <= entry.lo[k] + 1e-12
                            && step_sign < 0.0)
                            || (entry.pos[k] >= entry.hi[k] - 1e-12
                                && step_sign > 0.0)
                        {
                            pg[k] = 0.0;
                        }
                    }
                    let gn2 = pg[0] * pg[0] + pg[1] * pg[1] + pg[2] * pg[2];
                    if !(gn2 > 1e-24) {
                        continue;
                    }
                    // Step in cell-local [0, 1]^3 units:
                    // delta_canon = -(f / |∇_proj f|^2) * ∇_proj f
                    // delta_local = delta_canon / canon_h
                    let scale = -entry.damp * entry.cur_f / (gn2 * canon_h);
                    let mut dl = [
                        pg[0] * scale,
                        pg[1] * scale,
                        pg[2] * scale,
                    ];
                    let dl_norm =
                        (dl[0] * dl[0] + dl[1] * dl[1] + dl[2] * dl[2]).sqrt();
                    if !(dl_norm > 1e-7) || !dl_norm.is_finite() {
                        continue;
                    }
                    if dl_norm > 0.35 {
                        let s = 0.35 / dl_norm;
                        dl[0] *= s;
                        dl[1] *= s;
                        dl[2] *= s;
                    }
                    let np = [
                        (entry.pos[0] + dl[0]).clamp(entry.lo[0], entry.hi[0]),
                        (entry.pos[1] + dl[1]).clamp(entry.lo[1], entry.hi[1]),
                        (entry.pos[2] + dl[2]).clamp(entry.lo[2], entry.hi[2]),
                    ];
                    let moved = ((np[0] - entry.pos[0]).powi(2)
                        + (np[1] - entry.pos[1]).powi(2)
                        + (np[2] - entry.pos[2]).powi(2))
                    .sqrt();
                    if moved <= 1e-7 {
                        continue;
                    }
                    let c = IsotropicTransform::cell_local_to_canon(
                        entry.depth,
                        entry.coord,
                        np,
                    );
                    active_indices.push(ei);
                    cand_pos.push(np);
                    cxs.push(c[0]);
                    cys.push(c[1]);
                    czs.push(c[2]);
                }

                if active_indices.is_empty() {
                    break;
                }

                let mut next_grads = Vec::with_capacity(active_indices.len());
                for start in (0..active_indices.len()).step_by(CHUNK) {
                    let end = (start + CHUNK).min(active_indices.len());
                    next_grads.extend(feval.eval_grads(
                        &cxs[start..end],
                        &cys[start..end],
                        &czs[start..end],
                    ));
                }

                for ((&ei, &np), g) in active_indices
                    .iter()
                    .zip(cand_pos.iter())
                    .zip(next_grads.iter())
                {
                    let entry = &mut entries[ei];
                    let new_f = g.v as f64;
                    let new_gn = ((g.dx as f64).powi(2)
                        + (g.dy as f64).powi(2)
                        + (g.dz as f64).powi(2))
                    .sqrt();
                    if new_f.is_finite()
                        && new_f.abs() < entry.cur_f.abs()
                    {
                        entry.pos = np;
                        entry.cur_f = new_f;
                        if new_gn.is_finite() && new_gn > 1e-12 {
                            entry.cur_grad =
                                [g.dx as f64, g.dy as f64, g.dz as f64];
                            entry.cur_gnorm = new_gn;
                            let canon_h = 2.0 / ((1u64 << entry.depth) as f64);
                            if new_f.abs() / (new_gn * canon_h) <= 0.001 {
                                entry.active = false;
                            }
                        } else {
                            entry.active = false;
                        }
                    } else {
                        // Overshot a curved crest/ridge: damp step and retry.
                        entry.damp *= 0.5;
                    }
                }
            }

            // Write back projected positions and refresh f32 coordinates.
            let mut touched_multi: HashSet<usize> = HashSet::new();
            for entry in &entries {
                let NodeKind::Leaf(leaf) =
                    &mut self.nodes[entry.node_id].kind
                else {
                    continue;
                };
                let sh = &mut leaf.sheets[entry.sheet_idx];
                if sh.local_pos != entry.pos {
                    sh.local_pos = entry.pos;
                    sh.world_pos_f32 = self.transform.cell_local_to_world_f32(
                        entry.depth,
                        entry.coord,
                        entry.pos,
                    );
                    if leaf.sheets.len() > 1 {
                        touched_multi.insert(entry.node_id);
                    }
                }
            }
            for id in touched_multi {
                let depth = self.nodes[id].depth;
                let coord = self.nodes[id].coord;
                if let NodeKind::Leaf(leaf) = &mut self.nodes[id].kind {
                    ensure_distinct_sheet_f32(
                        &self.transform,
                        depth,
                        coord,
                        &mut leaf.sheets,
                    );
                }
            }
        }
    }

    /// Constructs the exact topological sheet loops and sharp QEF vertices for
    /// a single sign-changing leaf cell.
    fn build_leaf_data(
        &self,
        depth: u8,
        coord: [u32; 3],
        mask: u8,
    ) -> LeafData {
        // Compute oriented face segments `next_edge[e_exit] = e_enter`.
        let mut next_edge = [u8::MAX; 12];
        let mut has_saddle_face = false;

        for f in 0..6usize {
            let fc = FACE_CORNERS_CCW[f];
            let s = [
                ((mask >> fc[0]) & 1) != 0,
                ((mask >> fc[1]) & 1) != 0,
                ((mask >> fc[2]) & 1) != 0,
                ((mask >> fc[3]) & 1) != 0,
            ];
            let fe = [
                corners_to_local_edge(fc[0], fc[1]),
                corners_to_local_edge(fc[1], fc[2]),
                corners_to_local_edge(fc[2], fc[3]),
                corners_to_local_edge(fc[3], fc[0]),
            ];
            let mut exits = ArrayVec::<usize, 2>::new();
            let mut enters = ArrayVec::<usize, 2>::new();
            for k in 0..4usize {
                let k_next = (k + 1) & 3;
                if s[k] && !s[k_next] {
                    exits.push(k);
                } else if !s[k] && s[k_next] {
                    enters.push(k);
                }
            }
            match exits.len() {
                0 => {}
                1 => {
                    next_edge[fe[exits[0]] as usize] = fe[enters[0]];
                }
                2 => {
                    has_saddle_face = true;
                    let fkey = self.face_center_key(depth, coord, f);
                    let center_in = *self.face_centers.get(&fkey).unwrap();
                    for &ek in &exits {
                        let target = if center_in {
                            (ek + 1) & 3
                        } else {
                            (ek + 3) & 3
                        };
                        next_edge[fe[ek] as usize] = fe[target];
                    }
                }
                _ => unreachable!("square face cannot have >2 exits"),
            }
        }

        // Trace disjoint directed loops.
        let mut visited = [false; 12];
        let mut edge_to_sheet = [u8::MAX; 12];
        let mut sheets = ArrayVec::<SheetComponent, 4>::new();
        let mut max_rms_residual = 0.0f64;
        let mut any_clamped = false;
        let mut any_extrapolated_far = false;

        for start_e in 0..12u8 {
            if next_edge[start_e as usize] == u8::MAX
                || visited[start_e as usize]
            {
                continue;
            }
            let sheet_idx = sheets.len() as u8;
            let mut loop_edges = ArrayVec::<u8, 12>::new();
            let mut cur = start_e;
            while !visited[cur as usize] {
                visited[cur as usize] = true;
                edge_to_sheet[cur as usize] = sheet_idx;
                loop_edges.push(cur);
                cur = next_edge[cur as usize];
            }
            debug_assert_eq!(cur, start_e);

            // Accumulate sharp QEF in cell-local [0, 1]^3 coordinates, plus
            // normal spread and face-crossing span for smooth-wall margins.
            let mut qef = SharpQef::new();
            let mut unit_norms = ArrayVec::<[f64; 3], 12>::new();
            let mut cross_min = [1.0f64; 3];
            let mut cross_max = [0.0f64; 3];
            let mut touches_lo = [false; 3];
            let mut touches_hi = [false; 3];
            for &e in &loop_edges {
                let ek = self.edge_key(depth, coord, e);
                let ec = self.edges.get(&ek).unwrap();
                let local_p = local_edge_point(e, ec.t);
                // Because the cell is isotropic cubic, canonical gradients
                // have the exact same direction as cell-local normals!
                qef.add_plane(local_p, ec.normal);

                let ax = (e / 4) as usize;
                for k in 0..3 {
                    cross_min[k] = cross_min[k].min(local_p[k]);
                    cross_max[k] = cross_max[k].max(local_p[k]);
                    if k != ax {
                        if local_p[k] <= 0.5 {
                            touches_lo[k] = true;
                        } else {
                            touches_hi[k] = true;
                        }
                    }
                }
                let nl = (ec.normal[0] * ec.normal[0]
                    + ec.normal[1] * ec.normal[1]
                    + ec.normal[2] * ec.normal[2])
                    .sqrt();
                if nl > 1e-12 && nl.is_finite() {
                    unit_norms.push([
                        ec.normal[0] / nl,
                        ec.normal[1] / nl,
                        ec.normal[2] / nl,
                    ]);
                }
            }

            let mut min_normal_dot = 1.0f64;
            for i in 0..unit_norms.len() {
                for j in (i + 1)..unit_norms.len() {
                    let d = unit_norms[i][0] * unit_norms[j][0]
                        + unit_norms[i][1] * unit_norms[j][1]
                        + unit_norms[i][2] * unit_norms[j][2];
                    if d < min_normal_dot {
                        min_normal_dot = d;
                    }
                }
            }

            let eps = self.qef_eps.clamp(1e-7, 0.49);
            let mut smooth_box_lo = [eps; 3];
            let mut smooth_box_hi = [1.0 - eps; 3];
            for k in 0..3 {
                if touches_lo[k] {
                    let m = SMOOTH_WALL_MARGIN.min(0.25 * cross_max[k]).max(eps);
                    smooth_box_lo[k] = m;
                }
                if touches_hi[k] {
                    let m = SMOOTH_WALL_MARGIN
                        .min(0.25 * (1.0 - cross_min[k]))
                        .max(eps);
                    smooth_box_hi[k] = 1.0 - m;
                }
                if smooth_box_lo[k] >= smooth_box_hi[k] - 1e-6 {
                    smooth_box_lo[k] = eps;
                    smooth_box_hi[k] = 1.0 - eps;
                }
            }

            // For acute wedges / obtuse-normal creases (normal angle > 120°,
            // i.e. wedge < 60°), the QEF eigenvalue ratio scales as tan²(θ/2)
            // (~0.0019 at 5°, lower with unbalanced crossing counts). Lower
            // the cutoff to 1e-5 so acute knife-edges retain rank >= 2 instead
            // of collapsing to off-plane mass points.
            let eigen_cutoff = if min_normal_dot < -0.5 {
                1e-5
            } else {
                super::qef::DEFAULT_EIGEN_CUTOFF
            };
            let sol_raw = qef.solve_with_cutoff(self.qef_eps, eigen_cutoff);
            // Smooth/curved non-crease cells use the smooth interior box so
            // QEF clamping cannot slam adjacent smooth vertices to 1e-4 of a
            // shared cell wall. Genuine sharp creases (rank >= 2 with sharp
            // normal angle) keep qef_eps = 1e-4 untouched.
            let is_smooth_qef = (sol_raw.rank <= 1
                && min_normal_dot > 0.707_106_781) // not antiparallel sliver/wedge
                || min_normal_dot > 0.906_307_787 // cos(25°)
                || (sol_raw.clamped
                    && (min_normal_dot > 0.707_106_781
                        || min_normal_dot < -0.5)); // smooth or clamped acute-wedge truncation
            let sol = if is_smooth_qef {
                qef.solve_in_box_with_cutoff(
                    smooth_box_lo,
                    smooth_box_hi,
                    eigen_cutoff,
                )
            } else {
                sol_raw
            };
            let world_pos_f32 =
                self.transform.cell_local_to_world_f32(depth, coord, sol.pos);

            max_rms_residual = max_rms_residual.max(sol.rms_residual);
            any_clamped |= sol.clamped;
            any_extrapolated_far |= sol.extrapolated_far;

            sheets.push(SheetComponent {
                loop_edges,
                local_pos: sol.pos,
                unconstrained_local: sol.unconstrained_pos,
                world_pos_f32,
                qef_rank: sol.rank,
                qef_clamped: sol.clamped,
                qef_rms: sol.rms_residual,
                min_normal_dot,
                smooth_box_lo,
                smooth_box_hi,
            });
        }

        // Ensure multi-sheet vertices inside the same cell have distinct f32 keys.
        if sheets.len() > 1 {
            ensure_distinct_sheet_f32(&self.transform, depth, coord, &mut sheets);
        }

        LeafData {
            mask,
            sheets,
            edge_to_sheet,
            has_saddle_face,
            max_rms_residual,
            max_surf_err: 0.0,
            any_clamped,
            any_extrapolated_far,
        }
    }

    /// Evaluates initial base ambiguous leaves and performs targeted adaptive
    /// refinement (sub-cell hidden surfaces, multi-sheet cells, saddle faces,
    /// and high QEF residual cells up to `d_max`).
    fn classify_and_refine_initial<F: Function + RenderHints + Clone>(
        &mut self,
        feval: &mut FieldEval<'_, F>,
        initial_leaves: Vec<usize>,
        d_sub_limit: u8,
        cancel: &CancelToken,
    ) -> Option<()> {
        // Track `(node_id, from_same_sign)` so sub-cell curvature refinement
        // above `d_max` runs strictly on leaves discovered from same-sign
        // hidden-surface subdivision (never exceeding `d_max` on ordinary
        // surface leaves).
        let mut queue: Vec<(usize, bool)> =
            initial_leaves.into_iter().map(|id| (id, false)).collect();
        while !queue.is_empty() {
            if cancel.is_cancelled() {
                return None;
            }
            let ids: Vec<usize> = queue.iter().map(|&(id, _)| id).collect();
            self.populate_leaves(feval, &ids);

            let mut to_subdivide: Vec<(usize, bool)> = Vec::new();
            let mut to_subdivide_seen: HashSet<usize> = HashSet::new();
            let mut same_sign_candidates: Vec<(usize, bool)> = Vec::new();
            let mut clamped_sharp_targets: Vec<usize> = Vec::new();

            for &(id, from_same_sign) in &queue {
                let depth = self.nodes[id].depth;
                let coord = self.nodes[id].coord;
                match &self.nodes[id].kind {
                    NodeKind::Leaf(leaf) => {
                        if depth < self.d_max {
                            let is_extrap_sharp = |s: &SheetComponent| -> bool {
                                s.qef_rank >= 2
                                    && s.qef_clamped
                                    && s.min_normal_dot <= 0.906_307_787
                                    && s.unconstrained_local
                                        .iter()
                                        .any(|&c| c < -0.01 || c > 1.01)
                            };
                            let has_clamped_sharp =
                                leaf.sheets.iter().any(is_extrap_sharp);
                            let needs_refine = leaf.sheets.len() > 1
                                || leaf.has_saddle_face
                                || leaf.max_rms_residual
                                    > self.qef_refine_threshold
                                || leaf.max_surf_err
                                    > DEFAULT_SURF_ERR_REFINE_THRESHOLD
                                || has_clamped_sharp
                                || (leaf.any_clamped
                                    && leaf.max_surf_err > 0.015)
                                || (leaf.any_extrapolated_far
                                    && leaf.max_rms_residual > 0.015);
                            if needs_refine && to_subdivide_seen.insert(id) {
                                to_subdivide.push((id, from_same_sign));
                            }
                            // If a sharp edge/corner QEF extrapolated into an
                            // adjacent ambiguous Empty/Full cell (e.g., a
                            // tilted 3-plane corner or acute knife-edge tip
                            // poking into an empty cell with mask == 0), refine
                            // that neighboring cell as well so the corner/tip
                            // is not chamfered or blunted at d_base.
                            if has_clamped_sharp {
                                let step = 1i64 << (self.d_grid - depth);
                                for sh in &leaf.sheets {
                                    if !is_extrap_sharp(sh) {
                                        continue;
                                    }
                                    let u = sh.unconstrained_local;
                                    if !u[0].is_finite()
                                        || !u[1].is_finite()
                                        || !u[2].is_finite()
                                    {
                                        continue;
                                    }
                                    // Step 1 cell toward `u` (and also probe `u`
                                    // directly when within 1.5 cells).
                                    let dir_off = [
                                        if u[0] < 0.0 {
                                            -1i64
                                        } else if u[0] > 1.0 {
                                            1
                                        } else {
                                            0
                                        },
                                        if u[1] < 0.0 {
                                            -1i64
                                        } else if u[1] > 1.0 {
                                            1
                                        } else {
                                            0
                                        },
                                        if u[2] < 0.0 {
                                            -1i64
                                        } else if u[2] > 1.0 {
                                            1
                                        } else {
                                            0
                                        },
                                    ];
                                    let g_adj = [
                                        (coord[0] as i64 + dir_off[0]) * step
                                            + step / 2,
                                        (coord[1] as i64 + dir_off[1]) * step
                                            + step / 2,
                                        (coord[2] as i64 + dir_off[2]) * step
                                            + step / 2,
                                    ];
                                    if let Some(tid) =
                                        self.find_leaf_at_grid(g_adj)
                                    {
                                        clamped_sharp_targets.push(tid);
                                    }
                                    if u[0] >= -1.5
                                        && u[0] <= 2.5
                                        && u[1] >= -1.5
                                        && u[1] <= 2.5
                                        && u[2] >= -1.5
                                        && u[2] <= 2.5
                                    {
                                        let g_u = [
                                            ((coord[0] as f64 + u[0])
                                                * (step as f64))
                                                .floor()
                                                as i64,
                                            ((coord[1] as f64 + u[1])
                                                * (step as f64))
                                                .floor()
                                                as i64,
                                            ((coord[2] as f64 + u[2])
                                                * (step as f64))
                                                .floor()
                                                as i64,
                                        ];
                                        if let Some(tid) =
                                            self.find_leaf_at_grid(g_u)
                                        {
                                            clamped_sharp_targets.push(tid);
                                        }
                                    }
                                }
                            }
                        } else if from_same_sign
                            && depth < d_sub_limit
                            && leaf.max_surf_err > 0.15
                        {
                            // Newly discovered sub-cell curved features (e.g.,
                            // a 0.2 mm needle first hit at d_max + 1) whose
                            // pre-Newton QEF vertex sat far off f(x) = 0
                            // (`|f(p_qef)| / (|∇f| * h) > 0.15`).
                            if to_subdivide_seen.insert(id) {
                                to_subdivide.push((id, true));
                            }
                        }
                    }
                    NodeKind::Empty {
                        pruned_by_interval: false,
                    } => {
                        if depth < d_sub_limit {
                            same_sign_candidates.push((id, false));
                        }
                    }
                    NodeKind::Full {
                        pruned_by_interval: false,
                    } => {
                        if depth < d_sub_limit {
                            same_sign_candidates.push((id, true));
                        }
                    }
                    _ => {}
                }
            }

            // Enqueue ambiguous Empty/Full cells targeted by clamped sharp QEFs
            // (up to d_max) so tilted 3-plane corners and acute knife-edges are
            // captured cleanly instead of dropped at d_base.
            for tid in clamped_sharp_targets {
                let tdepth = self.nodes[tid].depth;
                if tdepth < self.d_max
                    && matches!(
                        self.nodes[tid].kind,
                        NodeKind::Empty {
                            pruned_by_interval: false
                        } | NodeKind::Full {
                            pruned_by_interval: false
                        }
                    )
                    && to_subdivide_seen.insert(tid)
                {
                    to_subdivide.push((tid, false));
                }
            }

            // Probe same-sign ambiguous cells (catches sub-cell thin walls,
            // slots, cross ribs, and 0.2 mm needles without exploding on
            // interval-overestimated empty air).
            if !same_sign_candidates.is_empty() {
                // Evaluate center + 6 face centers of each candidate cell.
                let n = same_sign_candidates.len();
                let mut xs = Vec::with_capacity(n * 7);
                let mut ys = Vec::with_capacity(n * 7);
                let mut zs = Vec::with_capacity(n * 7);
                for &(id, _) in &same_sign_candidates {
                    let depth = self.nodes[id].depth;
                    let coord = self.nodes[id].coord;
                    let inv = 2.0 / ((1u64 << depth) as f64);
                    let cx = -1.0 + (coord[0] as f64 + 0.5) * inv;
                    let cy = -1.0 + (coord[1] as f64 + 0.5) * inv;
                    let cz = -1.0 + (coord[2] as f64 + 0.5) * inv;
                    let h = 0.5 * inv;
                    let pts = [
                        [cx, cy, cz],
                        [cx - h, cy, cz],
                        [cx + h, cy, cz],
                        [cx, cy - h, cz],
                        [cx, cy + h, cz],
                        [cx, cy, cz - h],
                        [cx, cy, cz + h],
                    ];
                    for p in pts {
                        xs.push(p[0] as f32);
                        ys.push(p[1] as f32);
                        zs.push(p[2] as f32);
                    }
                }
                let vals = feval.eval_floats(&xs, &ys, &zs);
                for (idx, &(id, cell_is_full)) in
                    same_sign_candidates.iter().enumerate()
                {
                    let depth = self.nodes[id].depth;
                    let slice = &vals[idx * 7..idx * 7 + 7];
                    let has_opposite =
                        slice.iter().any(|&v| (v < 0.0) != cell_is_full);
                    // Also refine once if center is very close to 0 (within
                    // half the cell diagonal) AND depth < d_max, to catch
                    // off-center sub-cell needles like needle02.gsl.
                    let cell_h = self.transform.cell_size(depth) as f32;
                    let near_zero = depth < self.d_max
                        && slice[0].abs() < 0.6 * cell_h;
                    // Also refine ambiguous Empty/Full cells below d_max that
                    // border >= 2 sharp-crease leaves (e.g. a tilted 3-plane
                    // corner or sharp edge poking into an empty cell whose 8
                    // corners and 7 probes all stay outside).
                    let near_sharp_corner = if !has_opposite
                        && !near_zero
                        && depth < self.d_max
                    {
                        let coord = self.nodes[id].coord;
                        let step = 1i64 << (self.d_grid - depth);
                        let base = [
                            (coord[0] as i64) * step,
                            (coord[1] as i64) * step,
                            (coord[2] as i64) * step,
                        ];
                        const FACE6: [[i64; 3]; 6] = [
                            [-1, 0, 0],
                            [1, 0, 0],
                            [0, -1, 0],
                            [0, 1, 0],
                            [0, 0, -1],
                            [0, 0, 1],
                        ];
                        let mut sharp_nbs = 0usize;
                        for off in FACE6 {
                            let s = [
                                base[0]
                                    + if off[0] < 0 {
                                        -1
                                    } else if off[0] > 0 {
                                        step
                                    } else {
                                        step / 2
                                    },
                                base[1]
                                    + if off[1] < 0 {
                                        -1
                                    } else if off[1] > 0 {
                                        step
                                    } else {
                                        step / 2
                                    },
                                base[2]
                                    + if off[2] < 0 {
                                        -1
                                    } else if off[2] > 0 {
                                        step
                                    } else {
                                        step / 2
                                    },
                            ];
                            if let Some(nb) = self.find_leaf_at_grid(s) {
                                if let NodeKind::Leaf(nl) = &self.nodes[nb].kind
                                {
                                    if nl.sheets.iter().any(|sh| {
                                        sh.qef_rank >= 2
                                            && sh.min_normal_dot <= 0.906_307_787
                                    }) {
                                        sharp_nbs += 1;
                                        if sharp_nbs >= 2 {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        sharp_nbs >= 2
                    } else {
                        false
                    };
                    if (has_opposite || near_zero || near_sharp_corner)
                        && to_subdivide_seen.insert(id)
                    {
                        to_subdivide.push((id, !near_sharp_corner));
                    }
                }
            }

            if to_subdivide.is_empty() {
                break;
            }
            let mut next_queue: Vec<(usize, bool)> =
                Vec::with_capacity(to_subdivide.len() * 8);
            let mut scratch = Vec::with_capacity(8);
            for (id, child_from_same_sign) in to_subdivide {
                scratch.clear();
                self.subdivide_node(id, feval, &mut scratch);
                for &cid in &scratch {
                    next_queue.push((cid, child_from_same_sign));
                }
            }
            queue = next_queue;
        }
        Some(())
    }

    /// Subdivides node `id` into 8 children using interval pruning, appending
    /// any ambiguous child indices to `ambiguous_out`.
    pub(crate) fn subdivide_node<F: Function + RenderHints + Clone>(
        &mut self,
        id: usize,
        feval: &mut FieldEval<'_, F>,
        ambiguous_out: &mut Vec<usize>,
    ) {
        if matches!(self.nodes[id].kind, NodeKind::Branch(_)) {
            return;
        }
        let depth = self.nodes[id].depth;
        let coord = self.nodes[id].coord;
        let pruned_kind = match self.nodes[id].kind {
            NodeKind::Empty {
                pruned_by_interval: true,
            } => Some(true),
            NodeKind::Full {
                pruned_by_interval: true,
            } => Some(false),
            _ => None,
        };

        let mut child_ids = [0usize; 8];
        for c in 0..8u32 {
            let cc = [
                (coord[0] << 1) | (c & 1),
                (coord[1] << 1) | ((c >> 1) & 1),
                (coord[2] << 1) | ((c >> 2) & 1),
            ];
            let child_idx = self.nodes.len();
            child_ids[c as usize] = child_idx;

            if let Some(is_empty) = pruned_kind {
                // Interval arithmetic already proved the parent strictly empty
                // or strictly full, so children inherit without evaluation.
                self.nodes.push(OctreeNode {
                    depth: depth + 1,
                    coord: cc,
                    kind: if is_empty {
                        NodeKind::Empty {
                            pruned_by_interval: true,
                        }
                    } else {
                        NodeKind::Full {
                            pruned_by_interval: true,
                        }
                    },
                });
                continue;
            }

            let iv = IsotropicTransform::cell_canon_intervals(depth + 1, cc);
            let i = feval.eval_interval_box(iv);
            if i.lower() > 0.0 {
                self.nodes.push(OctreeNode {
                    depth: depth + 1,
                    coord: cc,
                    kind: NodeKind::Empty {
                        pruned_by_interval: true,
                    },
                });
            } else if i.upper() < 0.0 {
                self.nodes.push(OctreeNode {
                    depth: depth + 1,
                    coord: cc,
                    kind: NodeKind::Full {
                        pruned_by_interval: true,
                    },
                });
            } else {
                self.nodes.push(OctreeNode {
                    depth: depth + 1,
                    coord: cc,
                    kind: NodeKind::Empty {
                        pruned_by_interval: false,
                    },
                });
                ambiguous_out.push(child_idx);
            }
        }
        self.nodes[id].kind = NodeKind::Branch(child_ids);
    }

    /// Looks up the leaf node containing global `d_grid` cell coordinate
    /// `[gx, gy, gz]` (each in `0..(1 << d_grid)`). Returns `None` if out of
    /// bounds.
    #[inline]
    pub(crate) fn find_leaf_at_grid(&self, g: [i64; 3]) -> Option<usize> {
        let limit = 1i64 << self.d_grid;
        if g[0] < 0
            || g[1] < 0
            || g[2] < 0
            || g[0] >= limit
            || g[1] >= limit
            || g[2] >= limit
        {
            return None;
        }
        let gx = g[0] as u32;
        let gy = g[1] as u32;
        let gz = g[2] as u32;

        let mut cur = 0usize;
        loop {
            match self.nodes[cur].kind {
                NodeKind::Branch(children) => {
                    let bit = self.d_grid - 1 - self.nodes[cur].depth;
                    let cx = (gx >> bit) & 1;
                    let cy = (gy >> bit) & 1;
                    let cz = (gz >> bit) & 1;
                    cur = children[(cx | (cy << 1) | (cz << 2)) as usize];
                }
                _ => return Some(cur),
            }
        }
    }

    /// Enforces:
    /// 1. 2:1 balance across faces and edges (18-neighbors) around all surface
    ///    leaves.
    /// 2. Coarse-to-fine compatibility: any coarse leaf cell touching a finer
    ///    neighbor must be a single-sheet non-saddle leaf whose corners agree
    ///    with every fine corner lying on its shared boundary (and not Empty/Full
    ///    next to a sign-changing fine neighbor).
    pub(crate) fn enforce_balance_and_compat<F: Function + RenderHints + Clone>(
        &mut self,
        feval: &mut FieldEval<'_, F>,
        cancel: &CancelToken,
    ) -> Option<()> {
        // 18-neighbor offsets (6 face + 12 edge neighbors).
        const OFFSETS_18: [[i64; 3]; 18] = [
            [-1, 0, 0],
            [1, 0, 0],
            [0, -1, 0],
            [0, 1, 0],
            [0, 0, -1],
            [0, 0, 1],
            [-1, -1, 0],
            [-1, 1, 0],
            [1, -1, 0],
            [1, 1, 0],
            [-1, 0, -1],
            [-1, 0, 1],
            [1, 0, -1],
            [1, 0, 1],
            [0, -1, -1],
            [0, -1, 1],
            [0, 1, -1],
            [0, 1, 1],
        ];

        loop {
            if cancel.is_cancelled() {
                return None;
            }
            let mut to_split: Vec<usize> = Vec::new();
            let mut queued: HashSet<usize> = HashSet::new();

            let n_nodes = self.nodes.len();
            for id in 0..n_nodes {
                let (depth, coord) = match &self.nodes[id].kind {
                    NodeKind::Leaf(_) => {
                        (self.nodes[id].depth, self.nodes[id].coord)
                    }
                    _ => continue,
                };
                if depth == 0 {
                    continue;
                }
                let step = 1i64 << (self.d_grid - depth);
                let base = [
                    (coord[0] as i64) * step,
                    (coord[1] as i64) * step,
                    (coord[2] as i64) * step,
                ];

                // Check all 18 neighbors (faces + edges) of this surface leaf.
                for off in OFFSETS_18 {
                    let sample = [
                        base[0] + if off[0] < 0 { -1 } else if off[0] > 0 { step } else { step / 2 },
                        base[1] + if off[1] < 0 { -1 } else if off[1] > 0 { step } else { step / 2 },
                        base[2] + if off[2] < 0 { -1 } else if off[2] > 0 { step } else { step / 2 },
                    ];
                    let Some(nb_id) = self.find_leaf_at_grid(sample) else {
                        continue;
                    };
                    let nb_depth = self.nodes[nb_id].depth;
                    if nb_depth + 1 < depth {
                        // Violates 2:1 balance!
                        if queued.insert(nb_id) {
                            to_split.push(nb_id);
                        }
                    } else if nb_depth + 1 == depth {
                        // 2:1 neighbor: check coarse-to-fine compatibility.
                        let nb_needs_split = match &self.nodes[nb_id].kind {
                            NodeKind::Leaf(nb_leaf) => {
                                nb_leaf.sheets.len() > 1
                                    || nb_leaf.has_saddle_face
                                    || self.coarse_has_fine_sign_mismatch(
                                        nb_id, id,
                                    )
                            }
                            NodeKind::Empty {
                                pruned_by_interval: true,
                            }
                            | NodeKind::Full {
                                pruned_by_interval: true,
                            } => {
                                // Truly empty/full cannot have opposite-sign
                                // corners on its boundary unless numerical
                                // grazing occurred; check shared corners.
                                self.coarse_empty_full_mismatch(nb_id, id)
                            }
                            NodeKind::Empty {
                                pruned_by_interval: false,
                            }
                            | NodeKind::Full {
                                pruned_by_interval: false,
                            } => self.coarse_empty_full_mismatch(nb_id, id),
                            NodeKind::Branch(_) => unreachable!(),
                        };
                        if nb_needs_split && queued.insert(nb_id) {
                            to_split.push(nb_id);
                        }
                        // Also if the fine leaf itself has >1 sheet or a saddle
                        // face touching a coarse neighbor, refine the coarse
                        // neighbor so transitions stay single-sheet.
                        if let NodeKind::Leaf(fine_leaf) = &self.nodes[id].kind
                        {
                            if (fine_leaf.sheets.len() > 1
                                || fine_leaf.has_saddle_face)
                                && queued.insert(nb_id)
                            {
                                to_split.push(nb_id);
                            }
                        }
                    }
                }
            }

            if to_split.is_empty() {
                break;
            }
            let mut new_ambiguous = Vec::with_capacity(to_split.len() * 8);
            for id in to_split {
                self.subdivide_node(id, feval, &mut new_ambiguous);
            }
            self.populate_leaves(feval, &new_ambiguous);
        }
        Some(())
    }

    /// Returns `true` if coarse `Empty`/`Full` node `coarse_id` disagrees with
    /// any corner of fine leaf `fine_id` that lies on `coarse_id`'s closed box.
    fn coarse_empty_full_mismatch(
        &self,
        coarse_id: usize,
        fine_id: usize,
    ) -> bool {
        let coarse_in = match self.nodes[coarse_id].kind {
            NodeKind::Empty { .. } => false,
            NodeKind::Full { .. } => true,
            _ => return false,
        };
        let cd = self.nodes[coarse_id].depth;
        let cc = self.nodes[coarse_id].coord;
        let cstep = 1u32 << (self.d_grid - cd);
        let clo = [cc[0] * cstep, cc[1] * cstep, cc[2] * cstep];
        let chi = [clo[0] + cstep, clo[1] + cstep, clo[2] + cstep];

        let fd = self.nodes[fine_id].depth;
        let fc = self.nodes[fine_id].coord;
        let fine_mask = match &self.nodes[fine_id].kind {
            NodeKind::Leaf(l) => l.mask,
            _ => return false,
        };
        for corner in 0..8u8 {
            let ck = self.corner_key(fd, fc, corner);
            let g = ck.unpack();
            if g[0] >= clo[0]
                && g[0] <= chi[0]
                && g[1] >= clo[1]
                && g[1] <= chi[1]
                && g[2] >= clo[2]
                && g[2] <= chi[2]
            {
                let cin = ((fine_mask >> corner) & 1) != 0;
                if cin != coarse_in {
                    return true;
                }
            }
        }
        false
    }

    /// Returns `true` if a fine corner of `fine_id` lying on a coarse edge or
    /// coarse face of `coarse_id` violates Ju et al.'s sign-compatibility rule
    /// (i.e. a fine midpoint disagrees with all corners of the coarse edge/face
    /// it lies on).
    fn coarse_has_fine_sign_mismatch(
        &self,
        coarse_id: usize,
        fine_id: usize,
    ) -> bool {
        let coarse_mask = match &self.nodes[coarse_id].kind {
            NodeKind::Leaf(l) => l.mask,
            _ => return false,
        };
        let fine_mask = match &self.nodes[fine_id].kind {
            NodeKind::Leaf(l) => l.mask,
            _ => return false,
        };
        let cd = self.nodes[coarse_id].depth;
        let cc = self.nodes[coarse_id].coord;
        let cstep = 1u32 << (self.d_grid - cd);
        let half = cstep >> 1;
        let clo = [cc[0] * cstep, cc[1] * cstep, cc[2] * cstep];
        let chi = [clo[0] + cstep, clo[1] + cstep, clo[2] + cstep];

        let fd = self.nodes[fine_id].depth;
        let fc = self.nodes[fine_id].coord;

        for corner in 0..8u8 {
            let ck = self.corner_key(fd, fc, corner);
            let g = ck.unpack();
            if g[0] < clo[0]
                || g[0] > chi[0]
                || g[1] < clo[1]
                || g[1] > chi[1]
                || g[2] < clo[2]
                || g[2] > chi[2]
            {
                continue;
            }
            let fin = ((fine_mask >> corner) & 1) != 0;
            // Classify where `g` sits relative to `coarse_id`:
            // count how many axes are at midpoint `clo[k] + half`.
            let mut mid_axes = [false; 3];
            let mut hi_axes = [false; 3];
            let mut n_mid = 0usize;
            for k in 0..3 {
                if g[k] == clo[k] + half {
                    mid_axes[k] = true;
                    n_mid += 1;
                } else if g[k] == chi[k] {
                    hi_axes[k] = true;
                }
            }
            if n_mid == 1 {
                // Midpoint of a coarse edge: must agree with at least one
                // endpoint of that coarse edge.
                let mut base_c = 0u8;
                let mut mid_axis = 0u8;
                for k in 0..3u8 {
                    if mid_axes[k as usize] {
                        mid_axis = k;
                    } else if hi_axes[k as usize] {
                        base_c |= 1 << k;
                    }
                }
                let s0 = ((coarse_mask >> base_c) & 1) != 0;
                let s1 = ((coarse_mask >> (base_c | (1 << mid_axis))) & 1) != 0;
                if fin != s0 && fin != s1 {
                    return true;
                }
            } else if n_mid == 2 {
                // Center of a coarse face: must agree with at least one of the
                // 4 corners of that coarse face, AND if the 4 corners have
                // only 1 sign (all in or all out), it must match them.
                let mut fixed_axis = 0u8;
                let mut fixed_hi = false;
                for k in 0..3u8 {
                    if !mid_axes[k as usize] {
                        fixed_axis = k;
                        fixed_hi = hi_axes[k as usize];
                    }
                }
                let face_idx = (fixed_axis as usize) * 2 + usize::from(fixed_hi);
                let fc4 = FACE_CORNERS_CCW[face_idx];
                let any_match = fc4
                    .iter()
                    .any(|&c| (((coarse_mask >> c) & 1) != 0) == fin);
                if !any_match {
                    return true;
                }
            }
        }
        false
    }

    /// Refines a set of leaf cell IDs (those below `d_max`) by one level and
    /// re-enforces 2:1 balance & compatibility. Returns the number of cells
    /// actually refined.
    pub(crate) fn refine_cells<F: Function + RenderHints + Clone>(
        &mut self,
        feval: &mut FieldEval<'_, F>,
        cell_ids: &[usize],
        cancel: &CancelToken,
    ) -> Option<usize> {
        let mut to_split: Vec<usize> = Vec::new();
        let mut seen = HashSet::new();
        for &id in cell_ids {
            if id < self.nodes.len()
                && !matches!(self.nodes[id].kind, NodeKind::Branch(_))
                && self.nodes[id].depth < self.d_max
                && seen.insert(id)
            {
                to_split.push(id);
            }
        }
        if to_split.is_empty() {
            return Some(0);
        }
        let refined = to_split.len();
        let mut new_ambiguous = Vec::with_capacity(refined * 8);
        for id in to_split {
            self.subdivide_node(id, feval, &mut new_ambiguous);
        }
        self.populate_leaves(feval, &new_ambiguous);
        self.enforce_balance_and_compat(feval, cancel)?;
        Some(refined)
    }

    /// Ensures that every flagged Stage 2 cell `C` and all 18 (face + edge)
    /// neighbors of `C` share the exact same octree depth, so Ju & Udeshi
    /// cell-contained splitting and its clean-DC boundary transitions operate
    /// on 100% uniform-depth faces and edges.
    ///
    /// Also updates `flagged_coords` (storing `(depth, coord)` -> leaf IDs
    /// after any subdivision).
    pub(crate) fn equalize_flagged_neighborhood<
        F: Function + RenderHints + Clone,
    >(
        &mut self,
        feval: &mut FieldEval<'_, F>,
        flagged_cells: &mut HashSet<usize>,
        cancel: &CancelToken,
    ) -> Option<()> {
        const OFFSETS_18: [[i64; 3]; 18] = [
            [-1, 0, 0],
            [1, 0, 0],
            [0, -1, 0],
            [0, 1, 0],
            [0, 0, -1],
            [0, 0, 1],
            [-1, -1, 0],
            [-1, 1, 0],
            [1, -1, 0],
            [1, 1, 0],
            [-1, 0, -1],
            [-1, 0, 1],
            [1, 0, -1],
            [1, 0, 1],
            [0, -1, -1],
            [0, -1, 1],
            [0, 1, -1],
            [0, 1, 1],
        ];

        loop {
            if cancel.is_cancelled() {
                return None;
            }
            // Replace any flagged IDs that became branches with their leaf
            // descendants.
            let mut expanded = HashSet::with_capacity(flagged_cells.len());
            let mut work: VecDeque<usize> =
                flagged_cells.iter().copied().collect();
            while let Some(id) = work.pop_front() {
                match self.nodes[id].kind {
                    NodeKind::Branch(ch) => {
                        for c in ch {
                            work.push_back(c);
                        }
                    }
                    NodeKind::Leaf(_) => {
                        expanded.insert(id);
                    }
                    _ => {}
                }
            }
            *flagged_cells = expanded;

            let mut to_split = Vec::new();
            let mut queued = HashSet::new();
            for &id in flagged_cells.iter() {
                let depth = self.nodes[id].depth;
                let coord = self.nodes[id].coord;
                let step = 1i64 << (self.d_grid - depth);
                let base = [
                    (coord[0] as i64) * step,
                    (coord[1] as i64) * step,
                    (coord[2] as i64) * step,
                ];
                for off in OFFSETS_18 {
                    // Check both endpoints along shared edges/faces in case
                    // the neighbor is finer than `id`.
                    let sample = [
                        base[0] + if off[0] < 0 { -1 } else if off[0] > 0 { step } else { 0 },
                        base[1] + if off[1] < 0 { -1 } else if off[1] > 0 { step } else { 0 },
                        base[2] + if off[2] < 0 { -1 } else if off[2] > 0 { step } else { 0 },
                    ];
                    if let Some(nb_id) = self.find_leaf_at_grid(sample) {
                        let nb_depth = self.nodes[nb_id].depth;
                        if nb_depth < depth {
                            if queued.insert(nb_id) {
                                to_split.push(nb_id);
                            }
                        } else if nb_depth > depth {
                            if queued.insert(id) {
                                to_split.push(id);
                            }
                        }
                    }
                    let sample2 = [
                        base[0] + if off[0] < 0 { -1 } else if off[0] > 0 { step } else { step - 1 },
                        base[1] + if off[1] < 0 { -1 } else if off[1] > 0 { step } else { step - 1 },
                        base[2] + if off[2] < 0 { -1 } else if off[2] > 0 { step } else { step - 1 },
                    ];
                    if let Some(nb_id) = self.find_leaf_at_grid(sample2) {
                        let nb_depth = self.nodes[nb_id].depth;
                        if nb_depth < depth {
                            if queued.insert(nb_id) {
                                to_split.push(nb_id);
                            }
                        } else if nb_depth > depth {
                            if queued.insert(id) {
                                to_split.push(id);
                            }
                        }
                    }
                }
            }

            if to_split.is_empty() {
                break;
            }
            let mut new_ambiguous = Vec::with_capacity(to_split.len() * 8);
            for id in to_split {
                self.subdivide_node(id, feval, &mut new_ambiguous);
            }
            self.populate_leaves(feval, &new_ambiguous);
            self.enforce_balance_and_compat(feval, cancel)?;
        }
        Some(())
    }
}

/// Converts local edge index `0..12` and parameter `t in [0, 1]` into cell-local
/// `[0, 1]^3` coordinates.
#[inline]
pub(crate) fn local_edge_point(edge: u8, t: f64) -> [f64; 3] {
    let (c0, _c1) = local_edge_corners(edge);
    let axis = (edge / 4) as usize;
    let mut p = [
        ((c0 & 1) as f64),
        (((c0 >> 1) & 1) as f64),
        (((c0 >> 2) & 1) as f64),
    ];
    p[axis] = t;
    p
}

/// Quantizes `w` to `f32`, nudging by 1 ULP if needed so it stays strictly
/// between endpoints `w0` and `w1` along any axis where `w0_f32 != w1_f32`.
pub(crate) fn ensure_strictly_between_f32(
    w: [f64; 3],
    w0: [f64; 3],
    w1: [f64; 3],
) -> [f32; 3] {
    let mut out = [w[0] as f32, w[1] as f32, w[2] as f32];
    for k in 0..3 {
        let a = (w0[k] as f32).min(w1[k] as f32);
        let b = (w0[k] as f32).max(w1[k] as f32);
        if a < b {
            if out[k] <= a {
                let next = a.next_up();
                if next < b {
                    out[k] = next;
                }
            } else if out[k] >= b {
                let prev = b.next_down();
                if prev > a {
                    out[k] = prev;
                }
            }
        }
        if out[k] == 0.0 {
            out[k] = 0.0;
        }
    }
    out
}

/// Quantizes a rotated edge crossing `w` to `f32`, pulling `t` slightly toward
/// `0.5` along the edge segment only if it rounded onto either endpoint's `f32`
/// bit key.
fn ensure_edge_distinct_from_endpoints_f32(
    transform: &IsotropicTransform,
    p0: [f64; 3],
    p1: [f64; 3],
    t: f64,
    w: [f64; 3],
    w0: [f64; 3],
    w1: [f64; 3],
) -> [f32; 3] {
    use crate::predicates::{norm_f32_key, normalize_zero_f32};
    let k0 = norm_f32_key([w0[0] as f32, w0[1] as f32, w0[2] as f32]);
    let k1 = norm_f32_key([w1[0] as f32, w1[1] as f32, w1[2] as f32]);
    let mut wf = normalize_zero_f32([w[0] as f32, w[1] as f32, w[2] as f32]);
    let mut cur_t = t;
    for _ in 0..8 {
        let kf = norm_f32_key(wf);
        if kf != k0 && kf != k1 {
            return wf;
        }
        cur_t = 0.5 * (cur_t + 0.5);
        let u = [
            p0[0] + cur_t * (p1[0] - p0[0]),
            p0[1] + cur_t * (p1[1] - p0[1]),
            p0[2] + cur_t * (p1[2] - p0[2]),
        ];
        let wn = transform.norm_to_world(u);
        wf = normalize_zero_f32([wn[0] as f32, wn[1] as f32, wn[2] as f32]);
    }
    wf
}

/// Ensures multiple sheets inside one cell never quantize to identical `f32`
/// coordinates (which would weld them into a pinched vertex on STL export).
///
/// Works for both axis-aligned and arbitrarily rotated transforms by nudging
/// strictly in cell-local `[0, 1]^3` coordinates when the transform is rotated.
pub(crate) fn ensure_distinct_sheet_f32(
    transform: &IsotropicTransform,
    depth: u8,
    coord: [u32; 3],
    sheets: &mut [SheetComponent],
) {
    use crate::predicates::norm_f32_key;
    if transform.axis_aligned {
        let cell_lo = transform.cell_local_to_world(depth, coord, [0.0; 3]);
        let cell_hi = transform.cell_local_to_world(depth, coord, [1.0; 3]);
        for i in 1..sheets.len() {
            let mut attempts = 0;
            while attempts < 8
                && sheets[..i].iter().any(|s| {
                    norm_f32_key(s.world_pos_f32)
                        == norm_f32_key(sheets[i].world_pos_f32)
                })
            {
                let axis = (i + attempts) % 3;
                let a = (cell_lo[axis] as f32).min(cell_hi[axis] as f32);
                let b = (cell_lo[axis] as f32).max(cell_hi[axis] as f32);
                let cur = sheets[i].world_pos_f32[axis];
                let cand = if cur.next_up() < b {
                    cur.next_up()
                } else if cur.next_down() > a {
                    cur.next_down()
                } else {
                    cur
                };
                sheets[i].world_pos_f32[axis] =
                    if cand == 0.0 { 0.0 } else { cand };
                attempts += 1;
            }
        }
    } else {
        for i in 1..sheets.len() {
            let mut attempts = 0;
            let mut step = 1e-4f64;
            while attempts < 8
                && sheets[..i].iter().any(|s| {
                    norm_f32_key(s.world_pos_f32)
                        == norm_f32_key(sheets[i].world_pos_f32)
                })
            {
                let axis = (i + attempts) % 3;
                let mut lp = sheets[i].local_pos;
                let dir = if lp[axis] <= 0.5 { 1.0 } else { -1.0 };
                lp[axis] = (lp[axis] + dir * step).clamp(1e-4, 1.0 - 1e-4);
                sheets[i].local_pos = lp;
                sheets[i].world_pos_f32 =
                    transform.cell_local_to_world_f32(depth, coord, lp);
                step *= 2.0;
                attempts += 1;
            }
        }
    }
}

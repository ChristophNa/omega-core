//! Topology-preserving, normal-preserving, exact-crossing-guarded QEM
//! edge-collapse decimation for [`Mesh`].
//!
//! The Quality-Guarded Simplex Mesher intentionally disables octree cell
//! merging to avoid rim folds, leaving flat and gently curved regions with
//! ~10–20× more raw triangles than merged Dual Contouring. This pass collapses
//! redundant edges directly on the extracted [`Mesh`] in two stages:
//!
//! - **Stage 1 (Exact Zero-Sweep Planar & Crease Collapse)**: collapses
//!   half-edges `v -> u` (without moving `u`) where `pos[u]` lies *exactly* in
//!   the plane of every triangle in `star(v)` (`orient3d == 0` in exact
//!   Shewchuk arithmetic) and every surviving triangle keeps its exact plane
//!   orientation (`dot(n_old, n_new) > 0.999`). Because every swept
//!   tetrahedron has exact zero volume and no triangle folds over, the
//!   collapsed star covers the exact same 3D surface footprint without needing
//!   a BVH query—collapsing flat faces and straight creases in milliseconds
//!   before the BVH is even allocated.
//! - **Stage 2 (Curved QEM Collapse with Dynamic BVH + Exact Crossing Guard)**:
//!   compacts the surviving mesh, builds a balanced dynamic AABB BVH with
//!   per-axis tight fattening, and collapses remaining edges up to `max_error`
//!   using Garland-Heckbert area-weighted `f64` quadrics while enforcing:
//!   1. **Exact 2-manifold topology (link condition + no 4-vert tet collapse)**.
//!   2. **Normal & triangle quality preservation** (`dot >= min_normal_cos`
//!      and no degradation below `min_triangle_quality`).
//!   3. **Float32 non-degeneracy** (distinct `f32` corners and strictly
//!      positive finite `f32` cross-product norm squared).
//!   4. **Exact 3D non-intersection** via the dynamic AABB BVH and exact
//!      Shewchuk `orient3d` predicates on quantized `f32` coordinates.
//!
//! ## References
//!
//! - Michael Garland and Paul S. Heckbert, *"Surface Simplification Using
//!   Quadric Error Metrics"*, Proceedings of SIGGRAPH 1997, pp. 209–216, 1997.
//! - Jonathan Richard Shewchuk, *"Adaptive Precision Floating-Point Arithmetic
//!   and Fast Robust Geometric Predicates"*, Discrete & Computational
//!   Geometry, 18(3):305–363, 1997.

use crate::Mesh;
use nalgebra::{Matrix3, SymmetricEigen, Vector3};
use ordered_float::OrderedFloat;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Default decimation tolerance as a fraction of the characteristic octree
/// cell size ([`SimplexGrid::mean_cell_extent`](super::SimplexGrid::mean_cell_extent)).
///
/// At `0.01 * cell_h`, planar faces collapse completely (exact zero QEM
/// error), cylindrical/extruded surfaces collapse along their zero-curvature
/// rulings, and curved fillets stay within 1% of a cell of the raw simplex
/// surface while reducing triangle counts to or below merged MDC.
pub const DEFAULT_DECIMATE_TOLERANCE_FRAC: f64 = 0.01;

/// Default minimum cosine of normal rotation allowed on a surviving triangle
/// during an edge collapse (`cos(60°) = 0.5`).
pub const DEFAULT_MIN_NORMAL_COS: f64 = 0.5;

/// Default minimum normalized triangle quality `4*sqrt(3)*Area / (l0^2+l1^2+l2^2)`
/// protected from degradation during decimation (`0.05` corresponds to ~1.7°
/// minimum angle / ~35:1 aspect ratio). Collapses that *improve* triangles
/// already below this threshold are still allowed.
pub const DEFAULT_MIN_TRIANGLE_QUALITY: f64 = 0.05;

/// Settings controlling post-meshing QEM edge-collapse decimation.
#[derive(Copy, Clone, Debug)]
pub struct DecimateSettings {
    /// Maximum allowed geometric error (RMS plane distance in world units).
    /// Setting `max_error <= 0.0` disables decimation completely.
    pub max_error: f64,

    /// Minimum allowed `dot(n_old, n_new)` on every surviving incident
    /// triangle (default [`DEFAULT_MIN_NORMAL_COS`] = `0.5`).
    pub min_normal_cos: f64,

    /// Minimum normalized triangle quality (`4*sqrt(3)*Area / sum(l_i^2)`)
    /// below which collapses that worsen quality are rejected
    /// (default [`DEFAULT_MIN_TRIANGLE_QUALITY`] = `0.05`).
    pub min_triangle_quality: f64,
}

impl Default for DecimateSettings {
    fn default() -> Self {
        Self {
            max_error: 0.0,
            min_normal_cos: DEFAULT_MIN_NORMAL_COS,
            min_triangle_quality: DEFAULT_MIN_TRIANGLE_QUALITY,
        }
    }
}

/// Summary statistics from [`decimate_mesh`].
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct DecimateStats {
    /// Triangle count before decimation.
    pub tris_before: usize,
    /// Triangle count after decimation.
    pub tris_after: usize,
    /// Number of accepted edge collapses.
    pub collapses: usize,
}

const NONE: u32 = u32::MAX;

/// Symmetric 4×4 plane quadric stored in coordinates relative to the mesh
/// center, paired with the accumulated triangle-area weight.
#[derive(Copy, Clone, Debug, Default)]
struct Quadric {
    a00: f64,
    a01: f64,
    a02: f64,
    a03: f64,
    a11: f64,
    a12: f64,
    a13: f64,
    a22: f64,
    a23: f64,
    a33: f64,
    weight: f64,
}

impl Quadric {
    #[inline]
    fn from_plane(n: [f64; 3], d: f64, w: f64) -> Self {
        let (a, b, c) = (n[0], n[1], n[2]);
        Self {
            a00: w * a * a,
            a01: w * a * b,
            a02: w * a * c,
            a03: w * a * d,
            a11: w * b * b,
            a12: w * b * c,
            a13: w * b * d,
            a22: w * c * c,
            a23: w * c * d,
            a33: w * d * d,
            weight: w,
        }
    }

    #[inline]
    fn add_assign(&mut self, rhs: &Self) {
        self.a00 += rhs.a00;
        self.a01 += rhs.a01;
        self.a02 += rhs.a02;
        self.a03 += rhs.a03;
        self.a11 += rhs.a11;
        self.a12 += rhs.a12;
        self.a13 += rhs.a13;
        self.a22 += rhs.a22;
        self.a23 += rhs.a23;
        self.a33 += rhs.a33;
        self.weight += rhs.weight;
    }

    #[inline]
    fn add(&self, rhs: &Self) -> Self {
        let mut out = *self;
        out.add_assign(rhs);
        out
    }

    #[inline]
    fn eval(&self, p: [f64; 3]) -> f64 {
        let (x, y, z) = (p[0], p[1], p[2]);
        let v = self.a00 * x * x
            + 2.0 * self.a01 * x * y
            + 2.0 * self.a02 * x * z
            + 2.0 * self.a03 * x
            + self.a11 * y * y
            + 2.0 * self.a12 * y * z
            + 2.0 * self.a13 * y
            + self.a22 * z * z
            + 2.0 * self.a23 * z
            + self.a33;
        if v > 0.0 { v } else { 0.0 }
    }

    /// Cheap O(1) minimum along segment `ru -> rv` (no eigendecomposition).
    #[inline]
    fn min_on_segment(&self, ru: [f64; 3], rv: [f64; 3]) -> f64 {
        let eu = self.eval(ru);
        let ev = self.eval(rv);
        let d = [rv[0] - ru[0], rv[1] - ru[1], rv[2] - ru[2]];
        let ad = [
            self.a00 * d[0] + self.a01 * d[1] + self.a02 * d[2],
            self.a01 * d[0] + self.a11 * d[1] + self.a12 * d[2],
            self.a02 * d[0] + self.a12 * d[1] + self.a22 * d[2],
        ];
        let alpha = d[0] * ad[0] + d[1] * ad[1] + d[2] * ad[2];
        let mut best = eu.min(ev);
        if alpha > 1e-30 {
            let aru_b = [
                self.a00 * ru[0] + self.a01 * ru[1] + self.a02 * ru[2] + self.a03,
                self.a01 * ru[0] + self.a11 * ru[1] + self.a12 * ru[2] + self.a13,
                self.a02 * ru[0] + self.a12 * ru[1] + self.a22 * ru[2] + self.a23,
            ];
            let beta = d[0] * aru_b[0] + d[1] * aru_b[1] + d[2] * aru_b[2];
            let t = (-beta / alpha).clamp(0.0, 1.0);
            let pm = [ru[0] + t * d[0], ru[1] + t * d[1], ru[2] + t * d[2]];
            best = best.min(self.eval(pm));
        }
        best
    }

    /// Minimum-norm pseudoinverse step from `anchor` (midpoint) using 3×3
    /// symmetric eigendecomposition. Handles rank 1 (plane), rank 2 (crease /
    /// cylinder), and rank 3 (corner / sphere) uniformly without singular
    /// blow-up.
    fn solve_near(&self, anchor: [f64; 3], max_step: f64) -> Option<[f64; 3]> {
        if self.weight <= 0.0 {
            return None;
        }
        let a = Matrix3::new(
            self.a00, self.a01, self.a02,
            self.a01, self.a11, self.a12,
            self.a02, self.a12, self.a22,
        );
        let b = Vector3::new(self.a03, self.a13, self.a23);
        let m = Vector3::new(anchor[0], anchor[1], anchor[2]);
        let r = a * m + b;

        let eig = SymmetricEigen::new(a);
        let evals = eig.eigenvalues;
        let max_eval = evals[0].max(evals[1]).max(evals[2]);
        if !(max_eval > 0.0) || !max_eval.is_finite() {
            return None;
        }
        let thresh = max_eval * 1e-4;
        let mut step = Vector3::zeros();
        for i in 0..3 {
            let lam = evals[i];
            if lam > thresh {
                let v = eig.eigenvectors.column(i);
                let proj = v.dot(&r);
                step -= (proj / lam) * v;
            }
        }
        let step_norm2 = step.norm_squared();
        if !step_norm2.is_finite() || step_norm2 > max_step * max_step {
            return None;
        }
        let opt = m + step;
        Some([opt.x, opt.y, opt.z])
    }
}

#[derive(Copy, Clone, Eq, PartialEq)]
struct HeapEntry {
    cost: OrderedFloat<f64>,
    u: u32,
    v: u32,
    ver_u: u32,
    ver_v: u32,
}

impl Ord for HeapEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.cost
            .cmp(&other.cost)
            .then_with(|| self.u.cmp(&other.u))
            .then_with(|| self.v.cmp(&other.v))
    }
}

impl PartialOrd for HeapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

// ============================================================================
// Exact Shewchuk orient3d and triangle-triangle crossing test (matches
// internal/meshcheck/crossings.go bit-for-bit on stored f32 coordinates).
// ============================================================================

#[inline]
fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let sum = a + b;
    let bv = sum - a;
    let av = sum - bv;
    (sum, (a - av) + (b - bv))
}

struct Expansion {
    parts: [f64; 48],
    n: usize,
}

impl Expansion {
    #[inline]
    fn new() -> Self {
        Self {
            parts: [0.0; 48],
            n: 0,
        }
    }

    #[inline]
    fn add(&mut self, x: f64) {
        let mut q = x;
        let mut m = 0usize;
        for i in 0..self.n {
            let (sum, err) = two_sum(q, self.parts[i]);
            if err != 0.0 {
                self.parts[m] = err;
                m += 1;
            }
            q = sum;
        }
        if q != 0.0 {
            self.parts[m] = q;
            m += 1;
        }
        self.n = m;
    }

    #[inline]
    fn sign(&self) -> i8 {
        if self.n == 0 {
            0
        } else if self.parts[self.n - 1] > 0.0 {
            1
        } else {
            -1
        }
    }
}

fn exact_orient3d(
    a: [f32; 3],
    b: [f32; 3],
    c: [f32; 3],
    d: [f32; 3],
) -> i8 {
    for p in [a, b, c, d] {
        if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
            return 0;
        }
    }
    let mut e = Expansion::new();
    let mut triple = |x: f32, y: f32, z: f32, sign: f64| {
        let xy = (x as f64) * (y as f64);
        let z64 = z as f64;
        let hi = xy * z64;
        let lo = xy.mul_add(z64, -hi);
        e.add(sign * hi);
        e.add(sign * lo);
    };
    let mut det3 = |p: [f32; 3], q: [f32; 3], r: [f32; 3], sign: f64| {
        triple(p[0], q[1], r[2], sign);
        triple(p[0], q[2], r[1], -sign);
        triple(p[1], q[2], r[0], sign);
        triple(p[1], q[0], r[2], -sign);
        triple(p[2], q[0], r[1], sign);
        triple(p[2], q[1], r[0], -sign);
    };
    det3(b, c, d, -1.0);
    det3(a, c, d, 1.0);
    det3(a, b, d, -1.0);
    det3(a, b, c, 1.0);
    e.sign()
}

/// Exact sign of `det([a-d, b-d, c-d])` for `f32` points, using a fast `f64`
/// Shewchuk error filter with exact expansion fallback.
#[inline]
fn orient3d(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> i8 {
    let adx = (a[0] as f64) - (d[0] as f64);
    let ady = (a[1] as f64) - (d[1] as f64);
    let adz = (a[2] as f64) - (d[2] as f64);
    let bdx = (b[0] as f64) - (d[0] as f64);
    let bdy = (b[1] as f64) - (d[1] as f64);
    let bdz = (b[2] as f64) - (d[2] as f64);
    let cdx = (c[0] as f64) - (d[0] as f64);
    let cdy = (c[1] as f64) - (d[1] as f64);
    let cdz = (c[2] as f64) - (d[2] as f64);

    let bdxcdy = bdx * cdy;
    let cdxbdy = cdx * bdy;
    let cdxady = cdx * ady;
    let adxcdy = adx * cdy;
    let adxbdy = adx * bdy;
    let bdxady = bdx * ady;

    let det = adz * (bdxcdy - cdxbdy)
        + bdz * (cdxady - adxcdy)
        + cdz * (adxbdy - bdxady);
    let permanent = (bdxcdy.abs() + cdxbdy.abs()) * adz.abs()
        + (cdxady.abs() + adxcdy.abs()) * bdz.abs()
        + (adxbdy.abs() + bdxady.abs()) * cdz.abs();

    const EPS: f64 = 1.0 / ((1u64 << 53) as f64);
    const ERR_BOUND: f64 = (7.0 + 56.0 * EPS) * EPS;
    let bound = ERR_BOUND * permanent;
    if det > bound {
        return 1;
    }
    if -det > bound {
        return -1;
    }
    exact_orient3d(a, b, c, d)
}

#[inline]
fn edge_crosses_tri(s: [[f32; 3]; 3], t: [[f32; 3]; 3]) -> bool {
    let side = [
        orient3d(t[0], t[1], t[2], s[0]),
        orient3d(t[0], t[1], t[2], s[1]),
        orient3d(t[0], t[1], t[2], s[2]),
    ];
    for i in 0..3 {
        let j = (i + 1) % 3;
        let sp = side[i];
        let sq = side[j];
        if sp == 0 || sq == 0 || sp == sq {
            continue;
        }
        let p = s[i];
        let q = s[j];
        let w = orient3d(p, q, t[0], t[1]);
        if w != 0
            && orient3d(p, q, t[1], t[2]) == w
            && orient3d(p, q, t[2], t[0]) == w
        {
            return true;
        }
    }
    false
}

/// Exact triangle-triangle crossing predicate on `f32` vertex coordinates.
/// Matches `internal/meshcheck.Crossings` exactly.
#[inline]
fn tris_cross(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> bool {
    edge_crosses_tri(a, b) || edge_crosses_tri(b, a)
}

// ============================================================================
// Dynamic AABB BVH (Box2D-style balanced binary tree with per-axis tight fat boxes)
// ============================================================================

#[derive(Copy, Clone)]
struct BvhNode {
    lo: [f32; 3],
    hi: [f32; 3],
    parent: u32,
    left: u32,  // leaf: tri_id
    right: u32, // leaf: NONE
    height: i32,
}

impl BvhNode {
    #[inline]
    fn is_leaf(&self) -> bool {
        self.right == NONE
    }
}

#[inline]
fn aabb_of_tri(t: [[f32; 3]; 3]) -> ([f32; 3], [f32; 3]) {
    let lo = [
        t[0][0].min(t[1][0]).min(t[2][0]),
        t[0][1].min(t[1][1]).min(t[2][1]),
        t[0][2].min(t[1][2]).min(t[2][2]),
    ];
    let hi = [
        t[0][0].max(t[1][0]).max(t[2][0]),
        t[0][1].max(t[1][1]).max(t[2][1]),
        t[0][2].max(t[1][2]).max(t[2][2]),
    ];
    (lo, hi)
}

/// Per-axis fattening: keeps flat triangles razor-thin along their normal axis
/// so coplanar faces do not spuriously overlap unrelated volume triangles,
/// while giving 20% headroom along in-plane axes to minimize BVH churn.
#[inline]
fn aabb_fatten(lo: [f32; 3], hi: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let px = (hi[0] - lo[0]) * 0.20 + 1e-6;
    let py = (hi[1] - lo[1]) * 0.20 + 1e-6;
    let pz = (hi[2] - lo[2]) * 0.20 + 1e-6;
    (
        [lo[0] - px, lo[1] - py, lo[2] - pz],
        [hi[0] + px, hi[1] + py, hi[2] + pz],
    )
}

#[inline]
fn aabb_union(
    lo0: [f32; 3],
    hi0: [f32; 3],
    lo1: [f32; 3],
    hi1: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    (
        [lo0[0].min(lo1[0]), lo0[1].min(lo1[1]), lo0[2].min(lo1[2])],
        [hi0[0].max(hi1[0]), hi0[1].max(hi1[1]), hi0[2].max(hi1[2])],
    )
}

#[inline]
fn aabb_overlaps(
    lo0: [f32; 3],
    hi0: [f32; 3],
    lo1: [f32; 3],
    hi1: [f32; 3],
) -> bool {
    lo0[0] <= hi1[0]
        && hi0[0] >= lo1[0]
        && lo0[1] <= hi1[1]
        && hi0[1] >= lo1[1]
        && lo0[2] <= hi1[2]
        && hi0[2] >= lo1[2]
}

#[inline]
fn aabb_contains(
    outer_lo: [f32; 3],
    outer_hi: [f32; 3],
    inner_lo: [f32; 3],
    inner_hi: [f32; 3],
) -> bool {
    outer_lo[0] <= inner_lo[0]
        && outer_lo[1] <= inner_lo[1]
        && outer_lo[2] <= inner_lo[2]
        && outer_hi[0] >= inner_hi[0]
        && outer_hi[1] >= inner_hi[1]
        && outer_hi[2] >= inner_hi[2]
}

#[inline]
fn aabb_surface_area(lo: [f32; 3], hi: [f32; 3]) -> f32 {
    let dx = hi[0] - lo[0];
    let dy = hi[1] - lo[1];
    let dz = hi[2] - lo[2];
    2.0 * (dx * dy + dy * dz + dz * dx)
}

struct DynamicBvh {
    nodes: Vec<BvhNode>,
    free_list: Vec<u32>,
    tri_to_leaf: Vec<u32>,
    root: u32,
}

impl DynamicBvh {
    fn empty() -> Self {
        Self {
            nodes: Vec::new(),
            free_list: Vec::new(),
            tri_to_leaf: Vec::new(),
            root: NONE,
        }
    }

    fn build(verts: &[[f32; 3]], tris: &[[u32; 3]], tri_alive: &[bool]) -> Self {
        let mut items: Vec<(u32, [f32; 3], [f32; 3], [f32; 3])> =
            Vec::with_capacity(tris.len());
        for (i, t) in tris.iter().enumerate() {
            if !tri_alive[i] {
                continue;
            }
            let tri = [
                verts[t[0] as usize],
                verts[t[1] as usize],
                verts[t[2] as usize],
            ];
            let (lo, hi) = aabb_of_tri(tri);
            let (flo, fhi) = aabb_fatten(lo, hi);
            let c = [
                0.5 * (lo[0] + hi[0]),
                0.5 * (lo[1] + hi[1]),
                0.5 * (lo[2] + hi[2]),
            ];
            items.push((i as u32, flo, fhi, c));
        }
        if items.is_empty() {
            return Self::empty();
        }
        let mut bvh = Self {
            nodes: Vec::with_capacity(2 * items.len()),
            free_list: Vec::new(),
            tri_to_leaf: vec![NONE; tris.len()],
            root: NONE,
        };
        let root = bvh.build_recursive(&mut items, NONE);
        bvh.root = root;
        bvh
    }

    fn build_recursive(
        &mut self,
        items: &mut [(u32, [f32; 3], [f32; 3], [f32; 3])],
        parent: u32,
    ) -> u32 {
        if items.len() == 1 {
            let (tri_id, lo, hi, _) = items[0];
            let idx = self.nodes.len() as u32;
            self.nodes.push(BvhNode {
                lo,
                hi,
                parent,
                left: tri_id,
                right: NONE,
                height: 0,
            });
            self.tri_to_leaf[tri_id as usize] = idx;
            return idx;
        }
        let mut clo = [f32::INFINITY; 3];
        let mut chi = [f32::NEG_INFINITY; 3];
        for &(_, _, _, c) in items.iter() {
            for k in 0..3 {
                clo[k] = clo[k].min(c[k]);
                chi[k] = chi[k].max(c[k]);
            }
        }
        let ext = [chi[0] - clo[0], chi[1] - clo[1], chi[2] - clo[2]];
        let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] {
            0
        } else if ext[1] >= ext[2] {
            1
        } else {
            2
        };
        let mid = items.len() / 2;
        items.select_nth_unstable_by(mid, |a, b| a.3[axis].total_cmp(&b.3[axis]));

        let node_idx = self.nodes.len() as u32;
        self.nodes.push(BvhNode {
            lo: [0.0; 3],
            hi: [0.0; 3],
            parent,
            left: NONE,
            right: NONE,
            height: 0,
        });
        let (left_slice, right_slice) = items.split_at_mut(mid);
        let left = self.build_recursive(left_slice, node_idx);
        let right = self.build_recursive(right_slice, node_idx);
        let (lo, hi) = aabb_union(
            self.nodes[left as usize].lo,
            self.nodes[left as usize].hi,
            self.nodes[right as usize].lo,
            self.nodes[right as usize].hi,
        );
        let height = 1 + self.nodes[left as usize]
            .height
            .max(self.nodes[right as usize].height);
        let n = &mut self.nodes[node_idx as usize];
        n.lo = lo;
        n.hi = hi;
        n.left = left;
        n.right = right;
        n.height = height;
        node_idx
    }

    #[inline]
    fn alloc_node(&mut self, node: BvhNode) -> u32 {
        if let Some(idx) = self.free_list.pop() {
            self.nodes[idx as usize] = node;
            idx
        } else {
            let idx = self.nodes.len() as u32;
            self.nodes.push(node);
            idx
        }
    }

    fn remove_tri(&mut self, tri_id: u32) {
        if self.tri_to_leaf.is_empty() {
            return;
        }
        let leaf = self.tri_to_leaf[tri_id as usize];
        if leaf == NONE {
            return;
        }
        self.tri_to_leaf[tri_id as usize] = NONE;
        self.remove_leaf(leaf);
        self.free_list.push(leaf);
    }

    fn update_tri(&mut self, tri_id: u32, lo: [f32; 3], hi: [f32; 3]) {
        if self.tri_to_leaf.is_empty() {
            return;
        }
        let leaf = self.tri_to_leaf[tri_id as usize];
        if leaf == NONE {
            return;
        }
        let n = self.nodes[leaf as usize];
        if aabb_contains(n.lo, n.hi, lo, hi) {
            return;
        }
        let (flo, fhi) = aabb_fatten(lo, hi);
        let old_area = aabb_surface_area(n.lo, n.hi);
        let new_area = aabb_surface_area(flo, fhi);
        // Fast path: if the triangle expanded modestly in-place, expand the
        // leaf box and walk up ancestors until an ancestor already encloses it
        // (avoids full remove_leaf + insert_leaf + AVL rebalancing).
        if new_area <= 4.0 * old_area + 1e-4 {
            let (ulo, uhi) = aabb_union(n.lo, n.hi, flo, fhi);
            self.nodes[leaf as usize].lo = ulo;
            self.nodes[leaf as usize].hi = uhi;
            let mut cur = self.nodes[leaf as usize].parent;
            while cur != NONE {
                let p = self.nodes[cur as usize];
                if aabb_contains(p.lo, p.hi, ulo, uhi) {
                    break;
                }
                let (plo, phi) = aabb_union(p.lo, p.hi, ulo, uhi);
                self.nodes[cur as usize].lo = plo;
                self.nodes[cur as usize].hi = phi;
                cur = p.parent;
            }
            return;
        }
        self.remove_leaf(leaf);
        self.nodes[leaf as usize].lo = flo;
        self.nodes[leaf as usize].hi = fhi;
        self.nodes[leaf as usize].parent = NONE;
        self.nodes[leaf as usize].height = 0;
        self.insert_leaf(leaf);
    }

    fn insert_leaf(&mut self, leaf: u32) {
        if self.root == NONE {
            self.root = leaf;
            self.nodes[leaf as usize].parent = NONE;
            return;
        }
        let leaf_lo = self.nodes[leaf as usize].lo;
        let leaf_hi = self.nodes[leaf as usize].hi;
        let mut index = self.root;
        while !self.nodes[index as usize].is_leaf() {
            let n = self.nodes[index as usize];
            let area = aabb_surface_area(n.lo, n.hi);
            let (comb_lo, comb_hi) = aabb_union(n.lo, n.hi, leaf_lo, leaf_hi);
            let combined_area = aabb_surface_area(comb_lo, comb_hi);
            let cost = 2.0 * combined_area;
            let inherit_cost = 2.0 * (combined_area - area);

            let child_cost = |child: u32| -> f32 {
                let c = self.nodes[child as usize];
                let (ulo, uhi) = aabb_union(leaf_lo, leaf_hi, c.lo, c.hi);
                if c.is_leaf() {
                    aabb_surface_area(ulo, uhi) + inherit_cost
                } else {
                    (aabb_surface_area(ulo, uhi) - aabb_surface_area(c.lo, c.hi))
                        + inherit_cost
                }
            };
            let cost_left = child_cost(n.left);
            let cost_right = child_cost(n.right);
            if cost < cost_left && cost < cost_right {
                break;
            }
            index = if cost_left < cost_right {
                n.left
            } else {
                n.right
            };
        }

        let sibling = index;
        let old_parent = self.nodes[sibling as usize].parent;
        let (new_lo, new_hi) = aabb_union(
            leaf_lo,
            leaf_hi,
            self.nodes[sibling as usize].lo,
            self.nodes[sibling as usize].hi,
        );
        let new_parent = self.alloc_node(BvhNode {
            lo: new_lo,
            hi: new_hi,
            parent: old_parent,
            left: sibling,
            right: leaf,
            height: self.nodes[sibling as usize].height + 1,
        });
        if old_parent != NONE {
            if self.nodes[old_parent as usize].left == sibling {
                self.nodes[old_parent as usize].left = new_parent;
            } else {
                self.nodes[old_parent as usize].right = new_parent;
            }
        } else {
            self.root = new_parent;
        }
        self.nodes[sibling as usize].parent = new_parent;
        self.nodes[leaf as usize].parent = new_parent;

        self.fix_upwards(self.nodes[leaf as usize].parent);
    }

    fn remove_leaf(&mut self, leaf: u32) {
        if leaf == self.root {
            self.root = NONE;
            return;
        }
        let parent = self.nodes[leaf as usize].parent;
        let grand_parent = self.nodes[parent as usize].parent;
        let sibling = if self.nodes[parent as usize].left == leaf {
            self.nodes[parent as usize].right
        } else {
            self.nodes[parent as usize].left
        };

        if grand_parent != NONE {
            if self.nodes[grand_parent as usize].left == parent {
                self.nodes[grand_parent as usize].left = sibling;
            } else {
                self.nodes[grand_parent as usize].right = sibling;
            }
            self.nodes[sibling as usize].parent = grand_parent;
            self.free_list.push(parent);
            self.fix_upwards(grand_parent);
        } else {
            self.root = sibling;
            self.nodes[sibling as usize].parent = NONE;
            self.free_list.push(parent);
        }
    }

    fn fix_upwards(&mut self, mut index: u32) {
        while index != NONE {
            index = self.balance(index);
            let left = self.nodes[index as usize].left;
            let right = self.nodes[index as usize].right;
            let (lo, hi) = aabb_union(
                self.nodes[left as usize].lo,
                self.nodes[left as usize].hi,
                self.nodes[right as usize].lo,
                self.nodes[right as usize].hi,
            );
            let height = 1 + self.nodes[left as usize]
                .height
                .max(self.nodes[right as usize].height);
            let n = &mut self.nodes[index as usize];
            n.lo = lo;
            n.hi = hi;
            n.height = height;
            index = n.parent;
        }
    }

    fn balance(&mut self, i_a: u32) -> u32 {
        let a = self.nodes[i_a as usize];
        if a.is_leaf() || a.height < 2 {
            return i_a;
        }
        let i_b = a.left;
        let i_c = a.right;
        let balance = self.nodes[i_c as usize].height - self.nodes[i_b as usize].height;

        if balance > 1 {
            let i_f = self.nodes[i_c as usize].left;
            let i_g = self.nodes[i_c as usize].right;
            self.nodes[i_c as usize].left = i_a;
            self.nodes[i_c as usize].parent = a.parent;
            self.nodes[i_a as usize].parent = i_c;
            if a.parent != NONE {
                if self.nodes[a.parent as usize].left == i_a {
                    self.nodes[a.parent as usize].left = i_c;
                } else {
                    self.nodes[a.parent as usize].right = i_c;
                }
            } else {
                self.root = i_c;
            }
            if self.nodes[i_f as usize].height > self.nodes[i_g as usize].height {
                self.nodes[i_c as usize].right = i_f;
                self.nodes[i_a as usize].right = i_g;
                self.nodes[i_g as usize].parent = i_a;
                self.refit(i_a, i_b, i_g);
                self.refit(i_c, i_a, i_f);
            } else {
                self.nodes[i_c as usize].right = i_g;
                self.nodes[i_a as usize].right = i_f;
                self.nodes[i_f as usize].parent = i_a;
                self.refit(i_a, i_b, i_f);
                self.refit(i_c, i_a, i_g);
            }
            return i_c;
        }

        if balance < -1 {
            let i_d = self.nodes[i_b as usize].left;
            let i_e = self.nodes[i_b as usize].right;
            self.nodes[i_b as usize].left = i_a;
            self.nodes[i_b as usize].parent = a.parent;
            self.nodes[i_a as usize].parent = i_b;
            if a.parent != NONE {
                if self.nodes[a.parent as usize].left == i_a {
                    self.nodes[a.parent as usize].left = i_b;
                } else {
                    self.nodes[a.parent as usize].right = i_b;
                }
            } else {
                self.root = i_b;
            }
            if self.nodes[i_d as usize].height > self.nodes[i_e as usize].height {
                self.nodes[i_b as usize].right = i_d;
                self.nodes[i_a as usize].left = i_e;
                self.nodes[i_e as usize].parent = i_a;
                self.refit(i_a, i_c, i_e);
                self.refit(i_b, i_a, i_d);
            } else {
                self.nodes[i_b as usize].right = i_e;
                self.nodes[i_a as usize].left = i_d;
                self.nodes[i_d as usize].parent = i_a;
                self.refit(i_a, i_c, i_d);
                self.refit(i_b, i_a, i_e);
            }
            return i_b;
        }
        i_a
    }

    #[inline]
    fn refit(&mut self, parent: u32, child0: u32, child1: u32) {
        let (lo, hi) = aabb_union(
            self.nodes[child0 as usize].lo,
            self.nodes[child0 as usize].hi,
            self.nodes[child1 as usize].lo,
            self.nodes[child1 as usize].hi,
        );
        let h = 1 + self.nodes[child0 as usize]
            .height
            .max(self.nodes[child1 as usize].height);
        let n = &mut self.nodes[parent as usize];
        n.lo = lo;
        n.hi = hi;
        n.height = h;
    }

    fn query_any<F: FnMut(u32) -> bool>(
        &self,
        lo: [f32; 3],
        hi: [f32; 3],
        stack: &mut Vec<u32>,
        mut visitor: F,
    ) -> bool {
        if self.root == NONE {
            return false;
        }
        stack.clear();
        stack.push(self.root);
        while let Some(idx) = stack.pop() {
            let n = &self.nodes[idx as usize];
            if !aabb_overlaps(n.lo, n.hi, lo, hi) {
                continue;
            }
            if n.is_leaf() {
                if visitor(n.left) {
                    return true;
                }
            } else {
                stack.push(n.left);
                stack.push(n.right);
            }
        }
        false
    }
}

// ============================================================================
// Geometry helpers
// ============================================================================

#[inline]
fn is_valid_f32_tri(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> bool {
    if a == b || b == c || a == c {
        return false;
    }
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let cx = ab[1] * ac[2] - ab[2] * ac[1];
    let cy = ab[2] * ac[0] - ab[0] * ac[2];
    let cz = ab[0] * ac[1] - ab[1] * ac[0];
    let n2 = cx * cx + cy * cy + cz * cz;
    n2 > 0.0 && n2.is_finite()
}

#[inline]
fn tri_normal_area_quality(
    a: [f32; 3],
    b: [f32; 3],
    c: [f32; 3],
) -> Option<([f64; 3], f64, f64)> {
    let ab = [
        (b[0] as f64) - (a[0] as f64),
        (b[1] as f64) - (a[1] as f64),
        (b[2] as f64) - (a[2] as f64),
    ];
    let ac = [
        (c[0] as f64) - (a[0] as f64),
        (c[1] as f64) - (a[1] as f64),
        (c[2] as f64) - (a[2] as f64),
    ];
    let bc = [
        (c[0] as f64) - (b[0] as f64),
        (c[1] as f64) - (b[1] as f64),
        (c[2] as f64) - (b[2] as f64),
    ];
    let cx = ab[1] * ac[2] - ab[2] * ac[1];
    let cy = ab[2] * ac[0] - ab[0] * ac[2];
    let cz = ab[0] * ac[1] - ab[1] * ac[0];
    let norm = (cx * cx + cy * cy + cz * cz).sqrt();
    if !(norm > 0.0) || !norm.is_finite() {
        return None;
    }
    let area = 0.5 * norm;
    let sum_l2 = (ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2])
        + (ac[0] * ac[0] + ac[1] * ac[1] + ac[2] * ac[2])
        + (bc[0] * bc[0] + bc[1] * bc[1] + bc[2] * bc[2]);
    const TWO_SQRT3: f64 = 3.464_101_615_137_754_4;
    let q = if sum_l2 > 0.0 {
        (TWO_SQRT3 * norm / sum_l2).min(1.0)
    } else {
        0.0
    };
    Some(([cx / norm, cy / norm, cz / norm], area, q))
}

#[inline]
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn dist_sq_f64(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

// ============================================================================
// Decimator state with O(1) vertex-star doubly-linked corner lists
// ============================================================================

struct Decimator {
    verts: Vec<[f32; 3]>,
    tris: Vec<[u32; 3]>,
    tri_alive: Vec<bool>,
    vert_alive: Vec<bool>,
    vert_boundary: Vec<bool>,
    vert_version: Vec<u32>,
    quadrics: Vec<Quadric>,
    origin: [f64; 3],

    // Doubly-linked corner lists per vertex. Corner index `c = 3 * tri + k`.
    vert_head: Vec<u32>,
    corner_next: Vec<u32>,
    corner_prev: Vec<u32>,

    bvh: DynamicBvh,

    // Scratch buffers reused across candidate evaluations.
    star_u: Vec<u32>,
    star_v: Vec<u32>,
    star_planes: Vec<([f64; 3], [f32; 3])>,
    star_u_old: Vec<(u32, [f64; 3])>,
    star_v_old: Vec<(u32, [f64; 3])>,
    nbrs_u: Vec<u32>,
    nbrs_v: Vec<u32>,
    new_tris: Vec<([u32; 3], [f32; 3], [f32; 3], [f32; 3], [f32; 3], [f32; 3])>,
    bvh_stack: Vec<u32>,
    incident_verts: Vec<u32>,
}

impl Decimator {
    fn new(mesh: &Mesh, build_bvh: bool) -> Self {
        let nv = mesh.vertices.len();
        let nt = mesh.triangles.len();

        let mut verts: Vec<[f32; 3]> = Vec::with_capacity(nv);
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for v in &mesh.vertices {
            let p = [v.x, v.y, v.z];
            verts.push(p);
            for k in 0..3 {
                lo[k] = lo[k].min(p[k] as f64);
                hi[k] = hi[k].max(p[k] as f64);
            }
        }
        let origin = if nv > 0 {
            [
                0.5 * (lo[0] + hi[0]),
                0.5 * (lo[1] + hi[1]),
                0.5 * (lo[2] + hi[2]),
            ]
        } else {
            [0.0; 3]
        };

        let mut tris: Vec<[u32; 3]> = Vec::with_capacity(nt);
        for t in &mesh.triangles {
            tris.push([t.x as u32, t.y as u32, t.z as u32]);
        }

        let mut vert_head = vec![NONE; nv];
        let mut corner_next = vec![NONE; 3 * nt];
        let mut corner_prev = vec![NONE; 3 * nt];
        let mut quadrics = vec![Quadric::default(); nv];

        for (ti, t) in tris.iter().enumerate() {
            let ti_u32 = ti as u32;
            for k in 0..3 {
                let v = t[k] as usize;
                let c = 3 * ti_u32 + (k as u32);
                let head = vert_head[v];
                corner_next[c as usize] = head;
                corner_prev[c as usize] = NONE;
                if head != NONE {
                    corner_prev[head as usize] = c;
                }
                vert_head[v] = c;
            }
            let pa = verts[t[0] as usize];
            let pb = verts[t[1] as usize];
            let pc = verts[t[2] as usize];
            if let Some((n, area, _)) = tri_normal_area_quality(pa, pb, pc) {
                let a_rel = [
                    (pa[0] as f64) - origin[0],
                    (pa[1] as f64) - origin[1],
                    (pa[2] as f64) - origin[2],
                ];
                let d = -dot3(n, a_rel);
                let q = Quadric::from_plane(n, d, area);
                quadrics[t[0] as usize].add_assign(&q);
                quadrics[t[1] as usize].add_assign(&q);
                quadrics[t[2] as usize].add_assign(&q);
            }
        }

        let tri_alive = vec![true; nt];
        let bvh = if build_bvh {
            DynamicBvh::build(&verts, &tris, &tri_alive)
        } else {
            DynamicBvh::empty()
        };

        let mut dec = Self {
            bvh,
            verts,
            tris,
            tri_alive,
            vert_alive: vec![true; nv],
            vert_boundary: vec![false; nv],
            vert_version: vec![0; nv],
            quadrics,
            origin,
            vert_head,
            corner_next,
            corner_prev,
            star_u: Vec::with_capacity(32),
            star_v: Vec::with_capacity(32),
            star_planes: Vec::with_capacity(64),
            star_u_old: Vec::with_capacity(32),
            star_v_old: Vec::with_capacity(32),
            nbrs_u: Vec::with_capacity(32),
            nbrs_v: Vec::with_capacity(32),
            new_tris: Vec::with_capacity(32),
            bvh_stack: Vec::with_capacity(128),
            incident_verts: Vec::with_capacity(32),
        };

        let mut boundary_flags = vec![false; nv];
        for ti in 0..nt {
            let t = dec.tris[ti];
            for k in 0..3 {
                let a = t[k];
                let b = t[(k + 1) % 3];
                if !dec.has_directed_halfedge(b, a) {
                    boundary_flags[a as usize] = true;
                    boundary_flags[b as usize] = true;
                }
            }
        }
        dec.vert_boundary = boundary_flags;
        dec
    }

    #[inline]
    fn has_directed_halfedge(&self, a: u32, b: u32) -> bool {
        let mut c = self.vert_head[a as usize];
        while c != NONE {
            let ti = (c / 3) as usize;
            let k = (c % 3) as usize;
            if self.tris[ti][(k + 1) % 3] == b {
                return true;
            }
            c = self.corner_next[c as usize];
        }
        false
    }

    #[inline]
    fn unlink_corner(&mut self, v: u32, c: u32) {
        let prev = self.corner_prev[c as usize];
        let next = self.corner_next[c as usize];
        if prev != NONE {
            self.corner_next[prev as usize] = next;
        } else {
            self.vert_head[v as usize] = next;
        }
        if next != NONE {
            self.corner_prev[next as usize] = prev;
        }
        self.corner_prev[c as usize] = NONE;
        self.corner_next[c as usize] = NONE;
    }

    #[inline]
    fn link_corner(&mut self, v: u32, c: u32) {
        let head = self.vert_head[v as usize];
        self.corner_next[c as usize] = head;
        self.corner_prev[c as usize] = NONE;
        if head != NONE {
            self.corner_prev[head as usize] = c;
        }
        self.vert_head[v as usize] = c;
    }

    fn kill_tri(&mut self, ti: u32) {
        debug_assert!(self.tri_alive[ti as usize]);
        self.tri_alive[ti as usize] = false;
        let t = self.tris[ti as usize];
        for k in 0..3 {
            self.unlink_corner(t[k], 3 * ti + (k as u32));
        }
        self.bvh.remove_tri(ti);
    }

    #[inline]
    fn to_rel(&self, p: [f32; 3]) -> [f64; 3] {
        [
            (p[0] as f64) - self.origin[0],
            (p[1] as f64) - self.origin[1],
            (p[2] as f64) - self.origin[2],
        ]
    }

    #[inline]
    fn from_rel_f32(&self, p: [f64; 3]) -> [f32; 3] {
        [
            (p[0] + self.origin[0]) as f32,
            (p[1] + self.origin[1]) as f32,
            (p[2] + self.origin[2]) as f32,
        ]
    }

    /// Populates `star_u`, `star_v` and checks the exact 2-manifold link
    /// condition + no 4-vertex tetrahedron collapse for interior edge `(u, v)`.
    /// Returns `Some((t0, t1))` (the two shared triangles) if topologically valid.
    fn check_link_condition(&mut self, u: u32, v: u32) -> Option<(u32, u32)> {
        self.star_u.clear();
        let mut c = self.vert_head[u as usize];
        while c != NONE {
            self.star_u.push(c / 3);
            c = self.corner_next[c as usize];
        }
        self.star_v.clear();
        let mut c = self.vert_head[v as usize];
        while c != NONE {
            self.star_v.push(c / 3);
            c = self.corner_next[c as usize];
        }

        let mut shared_tris = [NONE; 2];
        let mut shared_count = 0usize;
        let mut opp_verts = [NONE; 2];
        for &ti in &self.star_u {
            let t = self.tris[ti as usize];
            if t[0] == v || t[1] == v || t[2] == v {
                if shared_count >= 2 {
                    return None;
                }
                let opp = if t[0] != u && t[0] != v {
                    t[0]
                } else if t[1] != u && t[1] != v {
                    t[1]
                } else {
                    t[2]
                };
                shared_tris[shared_count] = ti;
                opp_verts[shared_count] = opp;
                shared_count += 1;
            }
        }
        if shared_count != 2 || opp_verts[0] == opp_verts[1] {
            return None;
        }
        let t0 = shared_tris[0];
        let t1 = shared_tris[1];
        let w0 = opp_verts[0];
        let w1 = opp_verts[1];

        self.nbrs_u.clear();
        for &ti in &self.star_u {
            let t = self.tris[ti as usize];
            for &x in &t {
                if x != u && x != v && !self.nbrs_u.contains(&x) {
                    self.nbrs_u.push(x);
                }
            }
        }
        self.nbrs_v.clear();
        for &ti in &self.star_v {
            let t = self.tris[ti as usize];
            for &x in &t {
                if x != u && x != v && !self.nbrs_v.contains(&x) {
                    self.nbrs_v.push(x);
                }
            }
        }
        let mut common = 0usize;
        for &x in &self.nbrs_u {
            if self.nbrs_v.contains(&x) {
                if x != w0 && x != w1 {
                    return None;
                }
                common += 1;
            }
        }
        if common != 2 {
            return None;
        }

        // Prevent collapsing a 4-vertex tetrahedron into 2 back-to-back faces.
        let u_has_w0w1 = self.star_u.iter().any(|&ti| {
            ti != t0
                && ti != t1
                && self.tris[ti as usize].contains(&w0)
                && self.tris[ti as usize].contains(&w1)
        });
        let v_has_w0w1 = self.star_v.iter().any(|&ti| {
            ti != t0
                && ti != t1
                && self.tris[ti as usize].contains(&w0)
                && self.tris[ti as usize].contains(&w1)
        });
        if u_has_w0w1 && v_has_w0w1 {
            return None;
        }

        Some((t0, t1))
    }

    /// Commits collapsing `v` into `u` at `p_new` with merged quadric `q_merged`.
    /// `mode`: `0` = `p_new == pos[u]` (only `star(v)` moved), `1` = `p_new == pos[v]`
    /// (only `star(u)` moved), `2` = both stars moved.
    fn commit_collapse(
        &mut self,
        u: u32,
        v: u32,
        t0: u32,
        t1: u32,
        p_new: [f32; 3],
        q_merged: Quadric,
        update_bvh: bool,
        mode: u8,
    ) {
        self.kill_tri(t0);
        self.kill_tri(t1);

        self.verts[u as usize] = p_new;
        self.quadrics[u as usize] = q_merged;
        self.vert_boundary[u as usize] |= self.vert_boundary[v as usize];
        self.vert_alive[v as usize] = false;
        self.vert_version[u as usize] = self.vert_version[u as usize].wrapping_add(1);
        self.vert_version[v as usize] = self.vert_version[v as usize].wrapping_add(1);

        if update_bvh && mode == 1 {
            // Only star(u) moved (p_new == old pos[v]). Update star(u) before
            // splicing star(v) into u.
            let mut c = self.vert_head[u as usize];
            while c != NONE {
                let ti = c / 3;
                let t = self.tris[ti as usize];
                let (lo, hi) = aabb_of_tri([
                    self.verts[t[0] as usize],
                    self.verts[t[1] as usize],
                    self.verts[t[2] as usize],
                ]);
                self.bvh.update_tri(ti, lo, hi);
                c = self.corner_next[c as usize];
            }
        }

        while self.vert_head[v as usize] != NONE {
            let c = self.vert_head[v as usize];
            let ti = (c / 3) as usize;
            let k = (c % 3) as usize;
            self.unlink_corner(v, c);
            self.tris[ti][k] = u;
            self.link_corner(u, c);
            if update_bvh && mode == 0 {
                // Only star(v) moved (p_new == old pos[u]).
                let t = self.tris[ti];
                let (lo, hi) = aabb_of_tri([
                    self.verts[t[0] as usize],
                    self.verts[t[1] as usize],
                    self.verts[t[2] as usize],
                ]);
                self.bvh.update_tri(ti as u32, lo, hi);
            }
        }

        if update_bvh && mode == 2 {
            let mut c = self.vert_head[u as usize];
            while c != NONE {
                let ti = c / 3;
                let t = self.tris[ti as usize];
                let (lo, hi) = aabb_of_tri([
                    self.verts[t[0] as usize],
                    self.verts[t[1] as usize],
                    self.verts[t[2] as usize],
                ]);
                self.bvh.update_tri(ti, lo, hi);
                c = self.corner_next[c as usize];
            }
        }
    }

    // ------------------------------------------------------------------------
    // Stage 1: Exact zero-sweep planar & straight-crease half-edge collapse
    // ------------------------------------------------------------------------

    /// Attempts a zero-sweep half-edge collapse `dead -> keep` (without moving
    /// `keep`). Succeeds iff `pos[keep]` lies *exactly* in the plane of every
    /// triangle in `star(dead)` (`orient3d == 0`), every surviving triangle of
    /// `star(dead)` keeps exact orientation (`dot > 0.999`), passes `f32`
    /// non-degeneracy and triangle quality checks, and satisfies the link
    /// condition.
    fn try_exact_planar_half_collapse(
        &mut self,
        keep: u32,
        dead: u32,
        settings: &DecimateSettings,
    ) -> bool {
        if !self.vert_alive[keep as usize] || !self.vert_alive[dead as usize] {
            return false;
        }
        if self.vert_boundary[dead as usize] {
            return false;
        }
        let Some((t0, t1)) = self.check_link_condition(keep, dead) else {
            return false;
        };

        let p_keep = self.verts[keep as usize];
        // Verify exact zero sweep: `p_keep` lies strictly on the plane of
        // every triangle in `star(dead)`.
        for &ti in &self.star_v {
            let t = self.tris[ti as usize];
            let a = self.verts[t[0] as usize];
            let b = self.verts[t[1] as usize];
            let c = self.verts[t[2] as usize];
            if orient3d(a, b, c, p_keep) != 0 {
                return false;
            }
        }

        // Check surviving triangles of `star(dead) \ {t0, t1}`: non-degenerate
        // in f32, exact same plane orientation (no 2D foldover), and quality.
        let mut min_q_before = 1.0f64;
        let mut min_q_after = 1.0f64;
        for &ti in &self.star_v {
            if ti == t0 || ti == t1 {
                continue;
            }
            let t = self.tris[ti as usize];
            let old_a = self.verts[t[0] as usize];
            let old_b = self.verts[t[1] as usize];
            let old_c = self.verts[t[2] as usize];
            let new_a = if t[0] == dead { p_keep } else { old_a };
            let new_b = if t[1] == dead { p_keep } else { old_b };
            let new_c = if t[2] == dead { p_keep } else { old_c };

            if !is_valid_f32_tri(new_a, new_b, new_c) {
                return false;
            }
            let Some((n_old, _, q_old)) = tri_normal_area_quality(old_a, old_b, old_c) else {
                return false;
            };
            let Some((n_new, _, q_new)) = tri_normal_area_quality(new_a, new_b, new_c) else {
                return false;
            };
            if dot3(n_old, n_new) < 0.999 {
                return false;
            }
            min_q_before = min_q_before.min(q_old);
            min_q_after = min_q_after.min(q_new);
        }
        if min_q_after < settings.min_triangle_quality && min_q_after < min_q_before {
            return false;
        }

        let q_merged = self.quadrics[keep as usize].add(&self.quadrics[dead as usize]);
        self.commit_collapse(keep, dead, t0, t1, p_keep, q_merged, false, 0);
        true
    }

    #[inline]
    fn is_stage1_candidate(&self, a: u32, b: u32) -> bool {
        let q = self.quadrics[a as usize].add(&self.quadrics[b as usize]);
        if !(q.weight > 0.0) {
            return false;
        }
        let ea = q.eval(self.to_rel(self.verts[a as usize])) / q.weight;
        let eb = q.eval(self.to_rel(self.verts[b as usize])) / q.weight;
        ea.min(eb) <= 1e-12
    }

    fn run_stage1_exact_planar(&mut self, settings: &DecimateSettings) -> usize {
        // Order candidate zero-sweep edges by shortest edge length first so
        // planar faces coarsen uniformly without creating premature long fans.
        let mut heap: BinaryHeap<Reverse<HeapEntry>> = BinaryHeap::new();
        for ti in 0..self.tris.len() {
            let t = self.tris[ti];
            for k in 0..3 {
                let a = t[k];
                let b = t[(k + 1) % 3];
                if a < b && self.is_stage1_candidate(a, b) {
                    let len2 = dist_sq_f64(
                        self.to_rel(self.verts[a as usize]),
                        self.to_rel(self.verts[b as usize]),
                    );
                    heap.push(Reverse(HeapEntry {
                        cost: OrderedFloat(len2),
                        u: a,
                        v: b,
                        ver_u: self.vert_version[a as usize],
                        ver_v: self.vert_version[b as usize],
                    }));
                }
            }
        }

        let mut collapses = 0usize;
        while let Some(Reverse(entry)) = heap.pop() {
            let (u, v) = (entry.u, entry.v);
            if !self.vert_alive[u as usize]
                || !self.vert_alive[v as usize]
                || self.vert_version[u as usize] != entry.ver_u
                || self.vert_version[v as usize] != entry.ver_v
            {
                continue;
            }
            let survivor = if self.try_exact_planar_half_collapse(u, v, settings) {
                u
            } else if self.try_exact_planar_half_collapse(v, u, settings) {
                v
            } else {
                continue;
            };
            collapses += 1;

            self.incident_verts.clear();
            let mut c = self.vert_head[survivor as usize];
            while c != NONE {
                let t = self.tris[(c / 3) as usize];
                for &x in &t {
                    if x != survivor && !self.incident_verts.contains(&x) {
                        self.incident_verts.push(x);
                    }
                }
                c = self.corner_next[c as usize];
            }
            for i in 0..self.incident_verts.len() {
                let w = self.incident_verts[i];
                let (a, b) = if survivor < w { (survivor, w) } else { (w, survivor) };
                if self.is_stage1_candidate(a, b) {
                    let len2 = dist_sq_f64(
                        self.to_rel(self.verts[a as usize]),
                        self.to_rel(self.verts[b as usize]),
                    );
                    heap.push(Reverse(HeapEntry {
                        cost: OrderedFloat(len2),
                        u: a,
                        v: b,
                        ver_u: self.vert_version[a as usize],
                        ver_v: self.vert_version[b as usize],
                    }));
                }
            }
        }
        collapses
    }

    // ------------------------------------------------------------------------
    // Stage 2: Curved QEM collapse with dynamic BVH + exact crossing guard
    // ------------------------------------------------------------------------

    fn score_edge(&self, u: u32, v: u32, max_err_sq: f64) -> Option<f64> {
        if !self.vert_alive[u as usize] || !self.vert_alive[v as usize] {
            return None;
        }
        let bu = self.vert_boundary[u as usize];
        let bv = self.vert_boundary[v as usize];
        if bu && bv {
            return None;
        }
        let q = self.quadrics[u as usize].add(&self.quadrics[v as usize]);
        let w = q.weight;
        if !(w > 0.0) {
            return None;
        }
        let ru = self.to_rel(self.verts[u as usize]);
        let rv = self.to_rel(self.verts[v as usize]);
        let err = if bu {
            q.eval(ru) / w
        } else if bv {
            q.eval(rv) / w
        } else {
            // Fast upper bound via 1D segment minimum; allow slight slack
            // (2×) because the 3D pseudoinverse in `try_collapse` can find an
            // even lower error than the chord on curved surfaces.
            q.min_on_segment(ru, rv) / w
        };
        if err > 2.0 * max_err_sq {
            return None;
        }
        let len2 = dist_sq_f64(ru, rv);
        let tie = 1e-12 * max_err_sq * (len2 / (1.0 + len2));
        Some(err + tie)
    }

    fn candidate_targets(
        &self,
        u: u32,
        v: u32,
    ) -> (Quadric, [Option<([f32; 3], f64, u8)>; 3]) {
        // Tag: 0 = moved to pu (only star(v) moves), 1 = moved to pv (only star(u) moves), 2 = moved to new point (both stars move).
        let q = self.quadrics[u as usize].add(&self.quadrics[v as usize]);
        let w = q.weight;
        if !(w > 0.0) {
            return (q, [None, None, None]);
        }
        let bu = self.vert_boundary[u as usize];
        let bv = self.vert_boundary[v as usize];
        if bu && bv {
            return (q, [None, None, None]);
        }

        let pu = self.verts[u as usize];
        let pv = self.verts[v as usize];
        let ru = self.to_rel(pu);
        let rv = self.to_rel(pv);

        if bu {
            return (q, [Some((pu, q.eval(ru) / w, 0)), None, None]);
        }
        if bv {
            return (q, [Some((pv, q.eval(rv) / w, 1)), None, None]);
        }

        let eu = q.eval(ru) / w;
        let ev = q.eval(rv) / w;

        // Only run 3×3 eigendecomposition when neither endpoint is already
        // exact (avoids eigendecomposition on planar/crease collapses).
        let opt_cand = if eu > 1e-18 && ev > 1e-18 {
            let mid = [
                0.5 * (ru[0] + rv[0]),
                0.5 * (ru[1] + rv[1]),
                0.5 * (ru[2] + rv[2]),
            ];
            let edge_len = dist_sq_f64(ru, rv).sqrt();
            q.solve_near(mid, 0.5 * edge_len).map(|ro| {
                let po = self.from_rel_f32(ro);
                let eo = q.eval(self.to_rel(po)) / w;
                (po, eo, 2u8)
            })
        } else {
            None
        };

        let mut cands = [Some((pu, eu, 0u8)), Some((pv, ev, 1u8)), opt_cand];
        cands.sort_by(|a, b| match (a, b) {
            (Some((_, ea, _)), Some((_, eb, _))) => ea.total_cmp(eb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        });
        (q, cands)
    }

    fn try_collapse_qem(
        &mut self,
        u: u32,
        v: u32,
        settings: &DecimateSettings,
        max_err_sq: f64,
    ) -> bool {
        if !self.vert_alive[u as usize] || !self.vert_alive[v as usize] {
            return false;
        }
        if self.vert_boundary[u as usize] && self.vert_boundary[v as usize] {
            return false;
        }
        let Some((t0, t1)) = self.check_link_condition(u, v) else {
            return false;
        };

        // Precompute incident plane normals and per-star pre-collapse minimum
        // quality once (avoids 3× redundant normal/sqrt computations across
        // candidates and ensures single-sided collapses compare quality only
        // against the star that actually moves).
        self.star_planes.clear();
        self.star_u_old.clear();
        self.star_v_old.clear();
        let mut min_q_before_u = 1.0f64;
        let mut min_q_before_v = 1.0f64;
        for &ti in &self.star_u {
            let t = self.tris[ti as usize];
            let pa = self.verts[t[0] as usize];
            if let Some((n, _, q)) = tri_normal_area_quality(
                pa,
                self.verts[t[1] as usize],
                self.verts[t[2] as usize],
            ) {
                self.star_planes.push((n, pa));
                if ti != t0 && ti != t1 {
                    min_q_before_u = min_q_before_u.min(q);
                    self.star_u_old.push((ti, n));
                }
            } else if ti != t0 && ti != t1 {
                return false;
            }
        }
        for &ti in &self.star_v {
            if ti == t0 || ti == t1 {
                continue;
            }
            let t = self.tris[ti as usize];
            let pa = self.verts[t[0] as usize];
            if let Some((n, _, q)) = tri_normal_area_quality(
                pa,
                self.verts[t[1] as usize],
                self.verts[t[2] as usize],
            ) {
                self.star_planes.push((n, pa));
                min_q_before_v = min_q_before_v.min(q);
                self.star_v_old.push((ti, n));
            } else {
                return false;
            }
        }

        let (q_merged, cands) = self.candidate_targets(u, v);
        let direct_plane_limit = 1.5 * settings.max_error;

        for cand in cands.into_iter().flatten() {
            let (p_new, err, mode) = cand;
            if err > max_err_sq {
                continue;
            }

            // Direct per-incident-triangle plane distance check.
            let mut plane_ok = true;
            for &(n, pa) in &self.star_planes {
                let diff = [
                    (p_new[0] as f64) - (pa[0] as f64),
                    (p_new[1] as f64) - (pa[1] as f64),
                    (p_new[2] as f64) - (pa[2] as f64),
                ];
                if dot3(n, diff).abs() > direct_plane_limit {
                    plane_ok = false;
                    break;
                }
            }
            if !plane_ok {
                continue;
            }

            // Only the triangles that actually move need geometric and BVH
            // validation! (mode 0: p_new == pos[u], only star_v moves;
            // mode 1: p_new == pos[v], only star_u moves; mode 2: both move.)
            self.new_tris.clear();
            let mut geom_ok = true;
            let mut min_q_after = 1.0f64;

            let check_u = mode != 0;
            let check_v = mode != 1;
            let mut validate_star = |old_list: &[(u32, [f64; 3])],
                                     verts: &[[f32; 3]],
                                     tris: &[[u32; 3]],
                                     new_tris: &mut Vec<(
                [u32; 3],
                [f32; 3],
                [f32; 3],
                [f32; 3],
                [f32; 3],
                [f32; 3],
            )>|
             -> bool {
                for &(ti, n_old) in old_list {
                    let t = tris[ti as usize];
                    let nv0 = if t[0] == v { u } else { t[0] };
                    let nv1 = if t[1] == v { u } else { t[1] };
                    let nv2 = if t[2] == v { u } else { t[2] };
                    let new_a = if t[0] == u || t[0] == v { p_new } else { verts[t[0] as usize] };
                    let new_b = if t[1] == u || t[1] == v { p_new } else { verts[t[1] as usize] };
                    let new_c = if t[2] == u || t[2] == v { p_new } else { verts[t[2] as usize] };

                    if !is_valid_f32_tri(new_a, new_b, new_c) {
                        return false;
                    }
                    let Some((n_new, _, q_new)) = tri_normal_area_quality(new_a, new_b, new_c) else {
                        return false;
                    };
                    if dot3(n_old, n_new) < settings.min_normal_cos {
                        return false;
                    }
                    min_q_after = min_q_after.min(q_new);
                    let (lo, hi) = aabb_of_tri([new_a, new_b, new_c]);
                    new_tris.push(([nv0, nv1, nv2], new_a, new_b, new_c, lo, hi));
                }
                true
            };

            if check_u {
                geom_ok &= validate_star(&self.star_u_old, &self.verts, &self.tris, &mut self.new_tris);
            }
            if geom_ok && check_v {
                geom_ok &= validate_star(&self.star_v_old, &self.verts, &self.tris, &mut self.new_tris);
            }
            if !geom_ok {
                continue;
            }
            let min_q_before = match (check_u, check_v) {
                (true, true) => min_q_before_u.min(min_q_before_v),
                (true, false) => min_q_before_u,
                (false, true) => min_q_before_v,
                (false, false) => 1.0,
            };
            if min_q_after < settings.min_triangle_quality && min_q_after < min_q_before {
                continue;
            }

            // Guard 4a: Pairwise exact crossing check among moved star triangles.
            // Triangles sharing an edge cannot cross in exact arithmetic.
            let mut crosses = false;
            for i in 0..self.new_tris.len() {
                let (iv, a0, a1, a2, lo_a, hi_a) = self.new_tris[i];
                for j in (i + 1)..self.new_tris.len() {
                    let (jv, b0, b1, b2, lo_b, hi_b) = self.new_tris[j];
                    let shared = (iv[0] == jv[0] || iv[0] == jv[1] || iv[0] == jv[2]) as u8
                        + (iv[1] == jv[0] || iv[1] == jv[1] || iv[1] == jv[2]) as u8
                        + (iv[2] == jv[0] || iv[2] == jv[1] || iv[2] == jv[2]) as u8;
                    if shared >= 2 {
                        continue;
                    }
                    if aabb_overlaps(lo_a, hi_a, lo_b, hi_b)
                        && tris_cross([a0, a1, a2], [b0, b1, b2])
                    {
                        crosses = true;
                        break;
                    }
                }
                if crosses {
                    break;
                }
            }
            if crosses {
                continue;
            }

            // Guard 4b: Exact crossing check of every moved star triangle
            // against all spatially overlapping alive triangles outside the
            // moved/killed set (including unmoved triangles of the other star!).
            let star_u_slice = &self.star_u;
            let star_v_slice = &self.star_v;
            let verts_slice = &self.verts;
            let tris_slice = &self.tris;
            let tri_alive_slice = &self.tri_alive;
            for &(iv, a0, a1, a2, lo_a, hi_a) in &self.new_tris {
                let hit = self.bvh.query_any(lo_a, hi_a, &mut self.bvh_stack, |other| {
                    if !tri_alive_slice[other as usize] || other == t0 || other == t1 {
                        return false;
                    }
                    if check_u && star_u_slice.contains(&other) {
                        return false;
                    }
                    if check_v && star_v_slice.contains(&other) {
                        return false;
                    }
                    let ot = tris_slice[other as usize];
                    // Skip edge-sharing neighbors (impossible to cross).
                    let o0 = if ot[0] == v { u } else { ot[0] };
                    let o1 = if ot[1] == v { u } else { ot[1] };
                    let o2 = if ot[2] == v { u } else { ot[2] };
                    let shared = (iv[0] == o0 || iv[0] == o1 || iv[0] == o2) as u8
                        + (iv[1] == o0 || iv[1] == o1 || iv[1] == o2) as u8
                        + (iv[2] == o0 || iv[2] == o1 || iv[2] == o2) as u8;
                    if shared >= 2 {
                        return false;
                    }
                    let b0 = verts_slice[ot[0] as usize];
                    let b1 = verts_slice[ot[1] as usize];
                    let b2 = verts_slice[ot[2] as usize];
                    let (lo_b, hi_b) = aabb_of_tri([b0, b1, b2]);
                    if !aabb_overlaps(lo_a, hi_a, lo_b, hi_b) {
                        return false;
                    }
                    tris_cross([a0, a1, a2], [b0, b1, b2])
                });
                if hit {
                    crosses = true;
                    break;
                }
            }
            if crosses {
                continue;
            }

            // First valid candidate in QEM-error order wins!
            self.commit_collapse(u, v, t0, t1, p_new, q_merged, true, mode);
            return true;
        }

        false
    }

    fn run_stage2_qem(&mut self, settings: &DecimateSettings) -> usize {
        let max_err_sq = settings.max_error * settings.max_error;
        let mut heap: BinaryHeap<Reverse<HeapEntry>> = BinaryHeap::new();

        for ti in 0..self.tris.len() {
            if !self.tri_alive[ti] {
                continue;
            }
            let t = self.tris[ti];
            for k in 0..3 {
                let a = t[k];
                let b = t[(k + 1) % 3];
                if a < b {
                    if let Some(cost) = self.score_edge(a, b, max_err_sq) {
                        heap.push(Reverse(HeapEntry {
                            cost: OrderedFloat(cost),
                            u: a,
                            v: b,
                            ver_u: self.vert_version[a as usize],
                            ver_v: self.vert_version[b as usize],
                        }));
                    }
                }
            }
        }

        let mut collapses = 0usize;
        while let Some(Reverse(entry)) = heap.pop() {
            let (u, v) = (entry.u, entry.v);
            if !self.vert_alive[u as usize]
                || !self.vert_alive[v as usize]
                || self.vert_version[u as usize] != entry.ver_u
                || self.vert_version[v as usize] != entry.ver_v
            {
                continue;
            }
            if !self.try_collapse_qem(u, v, settings, max_err_sq) {
                continue;
            }
            collapses += 1;

            self.incident_verts.clear();
            let mut c = self.vert_head[u as usize];
            while c != NONE {
                let t = self.tris[(c / 3) as usize];
                for &x in &t {
                    if x != u && !self.incident_verts.contains(&x) {
                        self.incident_verts.push(x);
                    }
                }
                c = self.corner_next[c as usize];
            }
            for i in 0..self.incident_verts.len() {
                let w = self.incident_verts[i];
                let (a, b) = if u < w { (u, w) } else { (w, u) };
                if let Some(cost) = self.score_edge(a, b, max_err_sq) {
                    heap.push(Reverse(HeapEntry {
                        cost: OrderedFloat(cost),
                        u: a,
                        v: b,
                        ver_u: self.vert_version[a as usize],
                        ver_v: self.vert_version[b as usize],
                    }));
                }
            }
        }
        collapses
    }

    fn into_mesh(self) -> Mesh {
        let mut remap = vec![NONE; self.verts.len()];
        let mut vertices = Vec::new();
        let mut triangles = Vec::new();

        for (ti, &alive) in self.tri_alive.iter().enumerate() {
            if !alive {
                continue;
            }
            let t = self.tris[ti];
            let mut out = [0usize; 3];
            for k in 0..3 {
                let old_v = t[k] as usize;
                let new_v = if remap[old_v] == NONE {
                    let idx = vertices.len() as u32;
                    remap[old_v] = idx;
                    let p = self.verts[old_v];
                    vertices.push(Vector3::new(p[0], p[1], p[2]));
                    idx
                } else {
                    remap[old_v]
                };
                out[k] = new_v as usize;
            }
            triangles.push(Vector3::new(out[0], out[1], out[2]));
        }

        Mesh {
            triangles,
            vertices,
        }
    }
}

/// Decimates `mesh` in-place using two-stage topology-preserving,
/// normal-preserving, exact-crossing-guarded QEM edge collapses.
///
/// When `settings.max_error <= 0.0` (or `!settings.max_error.is_finite()`),
/// returns immediately leaving `mesh` untouched.
pub fn decimate_mesh(mesh: &mut Mesh, settings: &DecimateSettings) -> DecimateStats {
    let tris_before = mesh.triangles.len();
    if tris_before == 0 || !(settings.max_error > 0.0) || !settings.max_error.is_finite() {
        return DecimateStats {
            tris_before,
            tris_after: tris_before,
            collapses: 0,
        };
    }

    // Stage 1: Exact zero-sweep planar & straight-crease collapse (no BVH).
    let mut dec1 = Decimator::new(mesh, false);
    let c1 = dec1.run_stage1_exact_planar(settings);
    *mesh = dec1.into_mesh();

    // Stage 2: Curved QEM collapse with dynamic BVH + exact crossing guard
    // on the compacted post-Stage-1 mesh.
    let mut dec2 = Decimator::new(mesh, true);
    let c2 = dec2.run_stage2_qem(settings);
    *mesh = dec2.into_mesh();

    let tris_after = mesh.triangles.len();
    DecimateStats {
        tris_before,
        tris_after,
        collapses: c1 + c2,
    }
}

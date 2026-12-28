//! Exact Shewchuk geometric predicates and fast exact triangle-triangle
//! self-intersection detection on quantized `f32` coordinates.
//!
//! All sign decisions match `internal/meshcheck.Crossings` bit-for-bit on
//! stored `f32` STL coordinates: an `f64` Shewchuk error filter resolves the
//! fast path and falls back to exact adaptive-precision floating-point
//! expansion arithmetic whenever the determinant lies within the rounding
//! error bound.
//!
//! ## References
//!
//! - Jonathan Richard Shewchuk, *"Adaptive Precision Floating-Point Arithmetic
//!   and Fast Robust Geometric Predicates"*, Discrete & Computational
//!   Geometry, 18(3):305–363, 1997.

use nalgebra::Vector3;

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

/// Exact sign of `det([a - d, b - d, c - d])` for `f32` points, using a fast
/// `f64` Shewchuk error filter with exact expansion fallback.
#[inline]
pub fn orient3d(
    a: [f32; 3],
    b: [f32; 3],
    c: [f32; 3],
    d: [f32; 3],
) -> i8 {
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
///
/// Returns `true` iff an edge of one triangle passes strictly through the
/// interior of the other triangle, matching `internal/meshcheck.Crossings`
/// bit-for-bit.
#[inline]
pub fn tris_cross(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> bool {
    edge_crosses_tri(a, b) || edge_crosses_tri(b, a)
}

/// Normalizes an `f32` coordinate triple to canonical IEEE-754 bit keys
/// (mapping `-0.0` to `+0.0`).
#[inline]
pub fn norm_f32_key(v: [f32; 3]) -> [u32; 3] {
    let norm = |x: f32| if x == 0.0 { 0.0f32.to_bits() } else { x.to_bits() };
    [norm(v[0]), norm(v[1]), norm(v[2])]
}

/// Normalizes `-0.0` components to `+0.0`.
#[inline]
pub fn normalize_zero_f32(v: [f32; 3]) -> [f32; 3] {
    let norm = |x: f32| if x == 0.0 { 0.0f32 } else { x };
    [norm(v[0]), norm(v[1]), norm(v[2])]
}

/// Returns `true` iff the three stored `f32` corners form a non-degenerate
/// triangle (all 3 bit keys distinct and strictly positive finite `f32`
/// cross-product norm squared), matching `tool/meshreview` and
/// `cmd/compile/mesh_crossings_test.go`.
#[inline]
pub fn is_nondegenerate_f32(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> bool {
    let ka = norm_f32_key(a);
    let kb = norm_f32_key(b);
    let kc = norm_f32_key(c);
    if ka == kb || kb == kc || ka == kc {
        return false;
    }
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let cx = ab[1] * ac[2] - ab[2] * ac[1];
    let cy = ab[2] * ac[0] - ab[0] * ac[2];
    let cz = ab[0] * ac[1] - ab[1] * ac[0];
    let norm2 = cx * cx + cy * cy + cz * cz;
    norm2 > 0.0 && norm2.is_finite()
}

/// Tight axis-aligned bounding box of an `f32` triangle.
#[inline]
pub fn aabb_of_tri(t: [[f32; 3]; 3]) -> ([f32; 3], [f32; 3]) {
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

/// Returns `true` iff two closed AABBs overlap.
#[inline]
pub fn aabb_overlaps(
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

// ============================================================================
// Static AABB BVH for exact all-pairs crossing audits on adaptive meshes
// ============================================================================

struct StaticBvhNode {
    lo: [f32; 3],
    hi: [f32; 3],
    /// For internal nodes: index of left child (`right = left + 1` or stored).
    /// For leaves: start offset into `tri_indices`.
    first: u32,
    /// `0` for internal nodes (children are `first` and `second`);
    /// `> 0` for leaf nodes (number of triangles starting at `first`).
    count: u32,
    /// Right child index for internal nodes.
    right: u32,
}

const BVH_LEAF_SIZE: usize = 8;

/// Static median-split AABB BVH over a triangle soup for exact self-intersection
/// queries, resilient to large triangle size ratios on adaptive octree meshes.
pub(crate) struct TriBvh {
    nodes: Vec<StaticBvhNode>,
    tri_indices: Vec<usize>,
    tri_boxes: Vec<([f32; 3], [f32; 3])>,
}

impl TriBvh {
    pub(crate) fn build(
        verts: &[Vector3<f32>],
        tris: &[Vector3<usize>],
    ) -> Self {
        let n = tris.len();
        let mut tri_boxes = Vec::with_capacity(n);
        let mut items: Vec<(usize, [f32; 3])> = Vec::with_capacity(n);
        for (i, t) in tris.iter().enumerate() {
            let a = [verts[t.x].x, verts[t.x].y, verts[t.x].z];
            let b = [verts[t.y].x, verts[t.y].y, verts[t.y].z];
            let c = [verts[t.z].x, verts[t.z].y, verts[t.z].z];
            let (lo, hi) = aabb_of_tri([a, b, c]);
            tri_boxes.push((lo, hi));
            let center = [
                0.5 * (lo[0] + hi[0]),
                0.5 * (lo[1] + hi[1]),
                0.5 * (lo[2] + hi[2]),
            ];
            items.push((i, center));
        }

        let mut bvh = Self {
            nodes: Vec::with_capacity((n / 4).max(1) * 2),
            tri_indices: Vec::with_capacity(n),
            tri_boxes,
        };
        if !items.is_empty() {
            bvh.build_node(&mut items);
        }
        bvh
    }

    fn build_node(&mut self, items: &mut [(usize, [f32; 3])]) -> u32 {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        let mut clo = [f32::INFINITY; 3];
        let mut chi = [f32::NEG_INFINITY; 3];
        for &(idx, c) in items.iter() {
            let (tlo, thi) = self.tri_boxes[idx];
            for k in 0..3 {
                lo[k] = lo[k].min(tlo[k]);
                hi[k] = hi[k].max(thi[k]);
                clo[k] = clo[k].min(c[k]);
                chi[k] = chi[k].max(c[k]);
            }
        }

        let node_idx = self.nodes.len() as u32;
        if items.len() <= BVH_LEAF_SIZE {
            let first = self.tri_indices.len() as u32;
            for &(idx, _) in items.iter() {
                self.tri_indices.push(idx);
            }
            self.nodes.push(StaticBvhNode {
                lo,
                hi,
                first,
                count: items.len() as u32,
                right: 0,
            });
            return node_idx;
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
        items.select_nth_unstable_by(mid, |a, b| {
            a.1[axis]
                .total_cmp(&b.1[axis])
                .then_with(|| a.0.cmp(&b.0))
        });

        // Reserve slot before recursing.
        self.nodes.push(StaticBvhNode {
            lo,
            hi,
            first: 0,
            count: 0,
            right: 0,
        });
        let (left_slice, right_slice) = items.split_at_mut(mid);
        let left = self.build_node(left_slice);
        let right = self.build_node(right_slice);
        self.nodes[node_idx as usize].first = left;
        self.nodes[node_idx as usize].right = right;
        node_idx
    }

    /// Visits every triangle index whose AABB overlaps `(qlo, qhi)`.
    #[inline]
    pub(crate) fn query<F: FnMut(usize)>(
        &self,
        qlo: [f32; 3],
        qhi: [f32; 3],
        mut f: F,
    ) {
        if self.nodes.is_empty() {
            return;
        }
        let mut stack = [0u32; 64];
        let mut sp = 0usize;
        stack[sp] = 0;
        sp += 1;

        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if !aabb_overlaps(node.lo, node.hi, qlo, qhi) {
                continue;
            }
            if node.count > 0 {
                let start = node.first as usize;
                let end = start + node.count as usize;
                for &tri_idx in &self.tri_indices[start..end] {
                    let (tlo, thi) = self.tri_boxes[tri_idx];
                    if aabb_overlaps(tlo, thi, qlo, qhi) {
                        f(tri_idx);
                    }
                }
            } else {
                stack[sp] = node.right;
                sp += 1;
                stack[sp] = node.first;
                sp += 1;
            }
        }
    }
}

/// Finds all unordered pairs `(i, j)` (`i < j`) of triangles in `(verts, tris)`
/// that strictly cross each other in exact Shewchuk `orient3d` arithmetic.
pub fn find_crossing_pairs(
    verts: &[Vector3<f32>],
    tris: &[Vector3<usize>],
) -> Vec<(usize, usize)> {
    if tris.len() < 2 {
        return Vec::new();
    }
    let bvh = TriBvh::build(verts, tris);
    let mut pairs = Vec::new();
    for (i, ti) in tris.iter().enumerate() {
        let a = [
            [verts[ti.x].x, verts[ti.x].y, verts[ti.x].z],
            [verts[ti.y].x, verts[ti.y].y, verts[ti.y].z],
            [verts[ti.z].x, verts[ti.z].y, verts[ti.z].z],
        ];
        let (qlo, qhi) = bvh.tri_boxes[i];
        bvh.query(qlo, qhi, |j| {
            if j <= i {
                return;
            }
            let tj = tris[j];
            let b = [
                [verts[tj.x].x, verts[tj.x].y, verts[tj.x].z],
                [verts[tj.y].x, verts[tj.y].y, verts[tj.y].z],
                [verts[tj.z].x, verts[tj.z].y, verts[tj.z].z],
            ];
            if tris_cross(a, b) {
                pairs.push((i, j));
            }
        });
    }
    pairs.sort_unstable();
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_triangles_detected() {
        let verts = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(2.0, 0.0, 0.0),
            Vector3::new(0.0, 2.0, 0.0),
            Vector3::new(0.5, 0.5, -1.0),
            Vector3::new(0.5, 0.5, 1.0),
            Vector3::new(2.0, 2.0, 0.0),
        ];
        let tris = vec![Vector3::new(0, 1, 2), Vector3::new(3, 4, 5)];
        assert_eq!(find_crossing_pairs(&verts, &tris), vec![(0, 1)]);
    }

    #[test]
    fn edge_sharing_triangles_do_not_cross() {
        let verts = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 1.0, 0.0),
            Vector3::new(1.0, 1.0, 0.5),
        ];
        let tris = vec![Vector3::new(0, 1, 2), Vector3::new(1, 3, 2)];
        assert!(find_crossing_pairs(&verts, &tris).is_empty());
    }

    #[test]
    fn nondegenerate_f32_check() {
        assert!(is_nondegenerate_f32(
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0]
        ));
        assert!(!is_nondegenerate_f32(
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0]
        ));
        assert!(!is_nondegenerate_f32(
            [-0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0]
        ));
    }
}

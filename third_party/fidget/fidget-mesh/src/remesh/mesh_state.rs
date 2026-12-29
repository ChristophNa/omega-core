//! Dynamic 2-manifold triangle mesh state with O(1) vertex-star linked lists,
//! crease feature tagging, curvature-adaptive sizing, and exact Shewchuk
//! `orient3d` + `DynamicBvh` crossing guards.

use super::field::{
    ImplicitOracle, add3, cross3, dist3, dot3, norm3, normalize3, scale3, sub3,
};
use crate::Mesh;
use crate::bvh::DynamicBvh;
use crate::predicates::{
    aabb_of_tri, aabb_overlaps, is_nondegenerate_f32, norm_f32_key,
    normalize_zero_f32, tris_cross,
};
use fidget_core::{eval::Function, render::RenderHints};
use nalgebra::Vector3;
use std::collections::HashSet;

pub(crate) const NONE: u32 = u32::MAX;

/// Canonical undirected edge key `(min, max)`.
#[inline]
pub(crate) fn edge_key(a: u32, b: u32) -> (u32, u32) {
    if a < b { (a, b) } else { (b, a) }
}

/// Topological feature classification of a mesh vertex.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum VertFeature {
    /// Smooth interior surface vertex (0 incident crease edges).
    Interior,
    /// Smoothly continuing 1D sharp-crease vertex (2 incident crease edges
    /// whose turning angle is below the corner threshold).
    Crease,
    /// Pinned corner vertex (`>= 3` incident crease edges, `1` crease endpoint,
    /// or `2` crease edges meeting at a sharp corner turn).
    Corner,
    /// Vertex on an open boundary edge (never occurs on watertight meshes).
    Boundary,
}

/// Computes unit normal, area, normalized triangle quality
/// `4*sqrt(3)*Area / (l0^2 + l1^2 + l2^2) in [0, 1]`, and minimum interior
/// angle (in radians) for a triangle.
#[inline]
pub(crate) fn tri_metrics(
    a: [f32; 3],
    b: [f32; 3],
    c: [f32; 3],
) -> Option<([f64; 3], f64, f64, f64)> {
    let a64 = [a[0] as f64, a[1] as f64, a[2] as f64];
    let b64 = [b[0] as f64, b[1] as f64, b[2] as f64];
    let c64 = [c[0] as f64, c[1] as f64, c[2] as f64];
    let ab = sub3(b64, a64);
    let ac = sub3(c64, a64);
    let bc = sub3(c64, b64);
    let n = cross3(ab, ac);
    let norm = norm3(n);
    if !(norm > 0.0) || !norm.is_finite() {
        return None;
    }
    let area = 0.5 * norm;
    let l_ab2 = dot3(ab, ab);
    let l_ac2 = dot3(ac, ac);
    let l_bc2 = dot3(bc, bc);
    let sum_l2 = l_ab2 + l_ac2 + l_bc2;
    const TWO_SQRT3: f64 = 3.464_101_615_137_754_4;
    let quality = if sum_l2 > 0.0 {
        (TWO_SQRT3 * norm / sum_l2).min(1.0)
    } else {
        0.0
    };
    let l_ab = l_ab2.sqrt();
    let l_ac = l_ac2.sqrt();
    let l_bc = l_bc2.sqrt();
    if !(l_ab > 0.0 && l_ac > 0.0 && l_bc > 0.0) {
        return None;
    }
    let cos_a = (dot3(ab, ac) / (l_ab * l_ac)).clamp(-1.0, 1.0);
    let cos_b = (-dot3(ab, bc) / (l_ab * l_bc)).clamp(-1.0, 1.0);
    let cos_c = (dot3(ac, bc) / (l_ac * l_bc)).clamp(-1.0, 1.0);
    // Larger cosine = smaller angle.
    let max_cos = cos_a.max(cos_b).max(cos_c);
    let min_angle = max_cos.acos();
    Some(([n[0] / norm, n[1] / norm, n[2] / norm], area, quality, min_angle))
}

/// Quantizes an `f64` coordinate triple to canonical `f32` (`-0.0 -> +0.0`).
#[inline]
pub(crate) fn to_f32_point(p: [f64; 3]) -> [f32; 3] {
    normalize_zero_f32([p[0] as f32, p[1] as f32, p[2] as f32])
}

/// Converts an `f32` point to `f64`.
#[inline]
pub(crate) fn to_f64_point(p: [f32; 3]) -> [f64; 3] {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}

/// Candidate modified/new triangle for exact crossing & non-degeneracy checks.
#[derive(Copy, Clone)]
pub(crate) struct CandidateTri {
    pub(crate) verts: [u32; 3],
    pub(crate) pts: [[f32; 3]; 3],
    pub(crate) lo: [f32; 3],
    pub(crate) hi: [f32; 3],
}

impl CandidateTri {
    #[inline]
    pub(crate) fn new(verts: [u32; 3], pts: [[f32; 3]; 3]) -> Self {
        let (lo, hi) = aabb_of_tri(pts);
        Self { verts, pts, lo, hi }
    }
}

/// Dynamic remeshing state wrapping indexed vertices, triangles, O(1)
/// vertex-star linked lists, crease-edge set, sizing field, and `DynamicBvh`.
pub(crate) struct RemeshState {
    pub(crate) verts: Vec<[f32; 3]>,
    pub(crate) tris: Vec<[u32; 3]>,
    pub(crate) vert_alive: Vec<bool>,
    pub(crate) tri_alive: Vec<bool>,
    pub(crate) vert_boundary: Vec<bool>,
    pub(crate) vert_version: Vec<u32>,
    pub(crate) vert_target_len: Vec<f64>,
    pub(crate) alive_tris: usize,

    // Doubly-linked corner lists per vertex. Corner index `c = 3 * tri + k`.
    pub(crate) vert_head: Vec<u32>,
    pub(crate) corner_next: Vec<u32>,
    pub(crate) corner_prev: Vec<u32>,

    /// Canonical `(min(u,v), max(u,v))` sharp crease edges.
    pub(crate) crease_edges: HashSet<(u32, u32)>,

    /// Cosine threshold for pinning a degree-2 crease vertex as a corner.
    /// If `dot(dir_a, dir_b) > corner_turn_cos`, the crease bends sharply
    /// (turn angle `> corner_turn_deg`) and the vertex is pinned.
    pub(crate) corner_turn_cos: f64,

    /// Cosine threshold below which two non-crease faces form an isolated fold
    /// (`cos(95°) ≈ -0.087`).
    pub(crate) fold_cos: f64,

    pub(crate) bvh: DynamicBvh,

    // Reusable scratch buffers.
    pub(crate) star_u: Vec<u32>,
    pub(crate) star_v: Vec<u32>,
    pub(crate) nbrs_u: Vec<u32>,
    pub(crate) nbrs_v: Vec<u32>,
    pub(crate) bvh_stack: Vec<u32>,
}

impl RemeshState {
    /// Constructs a dynamic remeshing state from an input [`Mesh`] and detects
    /// sharp crease edges using face dihedral angles verified against the
    /// analytical SDF gradient jump.
    pub(crate) fn new<F: Function + RenderHints + Clone>(
        mesh: &Mesh,
        oracle: &mut ImplicitOracle<'_, F>,
        crease_angle_deg: f64,
    ) -> Self {
        let nv = mesh.vertices.len();
        let nt = mesh.triangles.len();

        let verts: Vec<[f32; 3]> = mesh
            .vertices
            .iter()
            .map(|v| normalize_zero_f32([v.x, v.y, v.z]))
            .collect();
        let tris: Vec<[u32; 3]> = mesh
            .triangles
            .iter()
            .map(|t| [t.x as u32, t.y as u32, t.z as u32])
            .collect();

        let mut vert_head = vec![NONE; nv];
        let mut corner_next = vec![NONE; 3 * nt];
        let mut corner_prev = vec![NONE; 3 * nt];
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
        }

        let tri_alive = vec![true; nt];
        let bvh = DynamicBvh::build(&verts, &tris, &tri_alive);

        // Degree-2 crease turning angle threshold: pin sharp corners (>= 50 deg
        // turn, or crease_angle_deg if larger) while allowing smooth curved rims
        // (such as R=2 mm rounded pocket corners) to remain slideable Crease.
        let corner_turn_deg = crease_angle_deg.max(50.0).min(85.0);
        // dot(e1, e2) = -cos(turn_angle); turn > corner_turn_deg iff
        // dot(e1, e2) > -cos(corner_turn_deg).
        let corner_turn_cos = -corner_turn_deg.to_radians().cos();

        let mut state = Self {
            verts,
            tris,
            vert_alive: vec![true; nv],
            tri_alive,
            vert_boundary: vec![false; nv],
            vert_version: vec![0; nv],
            vert_target_len: vec![1.0; nv],
            alive_tris: nt,
            vert_head,
            corner_next,
            corner_prev,
            crease_edges: HashSet::new(),
            corner_turn_cos,
            fold_cos: 95.0_f64.to_radians().cos(),
            bvh,
            star_u: Vec::with_capacity(32),
            star_v: Vec::with_capacity(32),
            nbrs_u: Vec::with_capacity(32),
            nbrs_v: Vec::with_capacity(32),
            bvh_stack: Vec::with_capacity(128),
        };

        // Detect boundary vertices (for watertight meshes this is all false).
        let mut boundary_flags = vec![false; nv];
        for ti in 0..nt {
            let t = state.tris[ti];
            for k in 0..3 {
                let a = t[k];
                let b = t[(k + 1) % 3];
                if !state.has_directed_halfedge(b, a) {
                    boundary_flags[a as usize] = true;
                    boundary_flags[b as usize] = true;
                }
            }
        }
        state.vert_boundary = boundary_flags;

        // Tag sharp CAD crease edges (dihedral >= crease_angle_deg AND verified
        // against analytical SDF gradient jump so coarse smooth fillets are not
        // falsely locked as sharp creases).
        state.detect_initial_creases(oracle, crease_angle_deg);

        state
    }

    /// Detects (or refreshes) sharp crease edges where the mesh face dihedral
    /// meets `crease_angle_deg` AND the analytical SDF gradient confirms a
    /// genuine sharp feature between two on-surface CAD faces (excluding both
    /// coarse smooth fillets and off-plane bevel/sawtooth artifacts).
    pub(crate) fn detect_initial_creases<F: Function + RenderHints + Clone>(
        &mut self,
        oracle: &mut ImplicitOracle<'_, F>,
        crease_angle_deg: f64,
    ) {
        self.crease_edges.clear();
        if !(crease_angle_deg > 0.0 && crease_angle_deg < 180.0) {
            return;
        }
        let cos_crease = crease_angle_deg.to_radians().cos();
        let cos_grad_verify = (0.65 * crease_angle_deg).to_radians().cos();
        // Both faces meeting at a genuine CAD crease must align reasonably with
        // their own analytical SDF gradient (within ~35 deg), preventing
        // off-plane bevel notches / chamfered corners / sawtooth facets from
        // being locked as genuine creases and pinned as degree >= 3 corners.
        let cos_face_align = 35.0_f64.to_radians().cos();
        let min_probe_step = 0.02 * self.median_edge_length();

        let nt = self.tris.len();
        let mut tri_normals: Vec<Option<[f64; 3]>> = Vec::with_capacity(nt);
        let mut tri_centroids: Vec<[f64; 3]> = Vec::with_capacity(nt);
        for (ti, t) in self.tris.iter().enumerate() {
            if !self.tri_alive[ti] {
                tri_normals.push(None);
                tri_centroids.push([0.0; 3]);
                continue;
            }
            let pa = self.verts[t[0] as usize];
            let pb = self.verts[t[1] as usize];
            let pc = self.verts[t[2] as usize];
            tri_normals.push(tri_metrics(pa, pb, pc).map(|m| m.0));
            let a64 = to_f64_point(pa);
            let b64 = to_f64_point(pb);
            let c64 = to_f64_point(pc);
            tri_centroids.push([
                (a64[0] + b64[0] + c64[0]) / 3.0,
                (a64[1] + b64[1] + c64[1]) / 3.0,
                (a64[2] + b64[2] + c64[2]) / 3.0,
            ]);
        }

        // Collect candidate crease edges (mesh dihedral >= crease_angle_deg)
        // and verify each against the analytical SDF gradient jump across the
        // edge so neither coarse smooth fillets nor off-plane bevel notches
        // are falsely locked as sharp creases.
        let mut candidates: Vec<((u32, u32), f64, [f64; 3], [f64; 3])> =
            Vec::new();
        let mut probe_pts: Vec<[f64; 3]> = Vec::new();
        let mut crease_cos: std::collections::HashMap<(u32, u32), f64> =
            std::collections::HashMap::new();
        let mut seen: HashSet<(u32, u32)> = HashSet::new();

        for ti in 0..nt {
            if !self.tri_alive[ti] {
                continue;
            }
            let Some(n0) = tri_normals[ti] else {
                continue;
            };
            let t = self.tris[ti];
            for k in 0..3 {
                let a = t[k];
                let b = t[(k + 1) % 3];
                let ek = edge_key(a, b);
                if !seen.insert(ek) {
                    continue;
                }
                let Some(tj) = self.find_opposite_tri(b, a) else {
                    continue;
                };
                if !self.tri_alive[tj as usize] {
                    continue;
                }
                let Some(n1) = tri_normals[tj as usize] else {
                    continue;
                };
                let cos_d = dot3(n0, n1).clamp(-1.0, 1.0);
                if cos_d <= cos_crease {
                    let pa = to_f64_point(self.verts[a as usize]);
                    let pb = to_f64_point(self.verts[b as usize]);
                    let mid = scale3(add3(pa, pb), 0.5);
                    let probe_from = |c: [f64; 3]| -> [f64; 3] {
                        let d = sub3(c, mid);
                        let len = norm3(d);
                        if len > 1e-12 {
                            let step = (0.35 * len).max(min_probe_step);
                            add3(mid, scale3(d, step / len))
                        } else {
                            c
                        }
                    };
                    candidates.push((ek, cos_d, n0, n1));
                    probe_pts.push(probe_from(tri_centroids[ti]));
                    probe_pts.push(probe_from(tri_centroids[tj as usize]));
                }
            }
        }

        if !candidates.is_empty() {
            let grads = oracle.eval_grads_batch(&probe_pts);
            let mut deferred_gap: Vec<((u32, u32), f64)> = Vec::new();
            for (i, &(ek, cos_d, n0, n1)) in candidates.iter().enumerate() {
                let g0 = grads[2 * i].and_then(|(_, g)| normalize3(g));
                let g1 = grads[2 * i + 1].and_then(|(_, g)| normalize3(g));
                let (grad_jump_ok, face_align_ok) = match (g0, g1) {
                    (Some(u0), Some(u1)) => (
                        dot3(u0, u1).clamp(-1.0, 1.0) <= cos_grad_verify,
                        dot3(n0, u0) >= cos_face_align
                            && dot3(n1, u1) >= cos_face_align,
                    ),
                    _ => (true, true),
                };
                if grad_jump_ok && face_align_ok {
                    self.crease_edges.insert(ek);
                    crease_cos.insert(ek, cos_d);
                } else if grad_jump_ok {
                    deferred_gap.push((ek, cos_d));
                }
            }

            // Re-bridge any single-edge gap connecting open crease endpoints
            // (`cdeg == 1`) along a continuous sharp rim (either `1 <-> 1`, or
            // `1 -> junction` where the incoming crease tangent continues
            // smoothly forward) so a slightly-tilted sliver triangle never
            // fractures a continuous rim into a pinned `cdeg == 1` Corner.
            let mut cdeg_tmp = vec![0u32; self.verts.len()];
            let mut cnb_tmp = vec![NONE; self.verts.len()];
            for &(a, b) in &self.crease_edges {
                cdeg_tmp[a as usize] += 1;
                cdeg_tmp[b as usize] += 1;
                cnb_tmp[a as usize] = b;
                cnb_tmp[b as usize] = a;
            }
            for &(ek, cos_d) in &deferred_gap {
                if cdeg_tmp[ek.0 as usize] == 1
                    && cdeg_tmp[ek.1 as usize] == 1
                {
                    self.crease_edges.insert(ek);
                    crease_cos.insert(ek, cos_d);
                    cdeg_tmp[ek.0 as usize] += 1;
                    cdeg_tmp[ek.1 as usize] += 1;
                }
            }
            for &(ek, cos_d) in &deferred_gap {
                if self.crease_edges.contains(&ek) {
                    continue;
                }
                let (open_v, dst_v) = if cdeg_tmp[ek.0 as usize] == 1
                    && cdeg_tmp[ek.1 as usize] >= 1
                {
                    (ek.0, ek.1)
                } else if cdeg_tmp[ek.1 as usize] == 1
                    && cdeg_tmp[ek.0 as usize] >= 1
                {
                    (ek.1, ek.0)
                } else {
                    continue;
                };
                let nb_in = cnb_tmp[open_v as usize];
                if nb_in == NONE || nb_in == dst_v {
                    continue;
                }
                let po = to_f64_point(self.verts[open_v as usize]);
                let pd = to_f64_point(self.verts[dst_v as usize]);
                let pn = to_f64_point(self.verts[nb_in as usize]);
                let (Some(d_in), Some(d_mid)) =
                    (normalize3(sub3(po, pn)), normalize3(sub3(pd, po)))
                else {
                    continue;
                };
                if dot3(d_in, d_mid) > 0.25 {
                    self.crease_edges.insert(ek);
                    crease_cos.insert(ek, cos_d);
                    cdeg_tmp[ek.0 as usize] += 1;
                    cdeg_tmp[ek.1 as usize] += 1;
                }
            }
            // Also check alive mesh edges directly connecting two remaining
            // `cdeg == 1` endpoints whose incoming crease tangents continue
            // smoothly across the gap edge (e.g., a rim edge whose opposite
            // triangles dipped just below `crease_angle_deg`).
            let median_l = self.median_edge_length();
            let gap_max_len = 1.25 * median_l;
            let cos_gap_dih = (0.5 * crease_angle_deg).to_radians().cos();
            let mut bridge_edges: Vec<((u32, u32), f64)> = Vec::new();
            for (vi, &deg) in cdeg_tmp.iter().enumerate() {
                if deg != 1 || !self.vert_alive[vi] {
                    continue;
                }
                let u = vi as u32;
                let nu = cnb_tmp[vi];
                if nu == NONE {
                    continue;
                }
                let pu = to_f64_point(self.verts[vi]);
                let Some(dir_in) =
                    normalize3(sub3(pu, to_f64_point(self.verts[nu as usize])))
                else {
                    continue;
                };
                let mut c = self.vert_head[vi];
                while c != NONE {
                    let ti = (c / 3) as usize;
                    let k = (c % 3) as usize;
                    let v = self.tris[ti][(k + 1) % 3];
                    c = self.corner_next[c as usize];
                    if u >= v || cdeg_tmp[v as usize] != 1 {
                        continue;
                    }
                    let ek = edge_key(u, v);
                    if self.crease_edges.contains(&ek) {
                        continue;
                    }
                    let nv_nb = cnb_tmp[v as usize];
                    if nv_nb == NONE || nv_nb == u || nu == v {
                        continue;
                    }
                    let pv = to_f64_point(self.verts[v as usize]);
                    let len = dist3(pu, pv);
                    if !(len > 0.0 && len <= gap_max_len) {
                        continue;
                    }
                    let Some(dir_mid) = normalize3(sub3(pv, pu)) else {
                        continue;
                    };
                    let Some(dir_out) = normalize3(sub3(
                        to_f64_point(self.verts[nv_nb as usize]),
                        pv,
                    )) else {
                        continue;
                    };
                    if dot3(dir_in, dir_mid) < 0.25
                        || dot3(dir_mid, dir_out) < 0.25
                    {
                        continue;
                    }
                    let Some((t0, t1, _, _)) = self.edge_triangles(u, v) else {
                        continue;
                    };
                    let (Some(n0), Some(n1)) =
                        (tri_normals[t0 as usize], tri_normals[t1 as usize])
                    else {
                        continue;
                    };
                    let cos_d = dot3(n0, n1).clamp(-1.0, 1.0);
                    if cos_d <= cos_gap_dih || len <= 0.12 * self.median_edge_length() {
                        bridge_edges.push((ek, cos_d));
                    }
                }
            }
            for (ek, cos_d) in bridge_edges {
                if cdeg_tmp[ek.0 as usize] == 1
                    && cdeg_tmp[ek.1 as usize] == 1
                {
                    self.crease_edges.insert(ek);
                    crease_cos.insert(ek, cos_d);
                    cdeg_tmp[ek.0 as usize] += 1;
                    cdeg_tmp[ek.1 as usize] += 1;
                }
            }
        }

        // Prune isolated 1-edge crease spurs (both endpoints crease_deg == 1)
        // with dihedral < 60 deg, and hairpin 1-edge crease spurs (one endpoint
        // cdeg == 1 folding back at < 25 deg onto another crease edge at the
        // shared endpoint), which are triangulation sliver artifacts rather
        // than macroscopic CAD creases.
        let cos_60 = 60.0_f64.to_radians().cos();
        let cos_hairpin = 25.0_f64.to_radians().cos();
        let mut cdeg = vec![0u32; self.verts.len()];
        let mut cadj: Vec<Vec<u32>> = vec![Vec::new(); self.verts.len()];
        for &(a, b) in &self.crease_edges {
            cdeg[a as usize] += 1;
            cdeg[b as usize] += 1;
            cadj[a as usize].push(b);
            cadj[b as usize].push(a);
        }
        let is_hairpin_spur = |tip: u32, root: u32| -> bool {
            if cdeg[tip as usize] != 1 || cdeg[root as usize] < 2 {
                return false;
            }
            let pr = to_f64_point(self.verts[root as usize]);
            let Some(d_tip) =
                normalize3(sub3(to_f64_point(self.verts[tip as usize]), pr))
            else {
                return true;
            };
            cadj[root as usize].iter().any(|&other| {
                other != tip
                    && normalize3(sub3(
                        to_f64_point(self.verts[other as usize]),
                        pr,
                    ))
                    .is_some_and(|d_oth| dot3(d_tip, d_oth) > cos_hairpin)
            })
        };
        self.crease_edges.retain(|&(a, b)| {
            if cdeg[a as usize] == 1 && cdeg[b as usize] == 1 {
                crease_cos.get(&(a, b)).copied().unwrap_or(-1.0) <= cos_60
            } else if is_hairpin_spur(a, b) || is_hairpin_spur(b, a) {
                false
            } else {
                true
            }
        });
    }

    /// Computes the auto-sizing edge length of all alive edges in the current
    /// mesh as `max(unweighted_median, 0.35 * area_weighted_median)`.
    ///
    /// On uniform meshes and normal adaptive engineering parts (`d_base..d_max`
    /// with 2:1..4:1 local refinement on fillets/teeth), `unweighted_median`
    /// dominates and preserves full feature resolution. On extreme sub-cell
    /// acute knife-edges (`d_max + 2` split clusters with 16:1 edge ratios
    /// covering <5% of the surface), the `0.35 * area_weighted_median` floor
    /// prevents tiny micro-edges from collapsing global `L` and causing a
    /// 50x uniform-remesh triangle explosion.
    pub(crate) fn median_edge_length(&self) -> f64 {
        let mut edges: Vec<(f64, f64)> =
            Vec::with_capacity(self.alive_tris * 3 / 2);
        let mut total_w = 0.0_f64;
        for (ti, t) in self.tris.iter().enumerate() {
            if !self.tri_alive[ti] {
                continue;
            }
            for k in 0..3 {
                let a = t[k];
                let b = t[(k + 1) % 3];
                if a < b {
                    let len = dist3(
                        to_f64_point(self.verts[a as usize]),
                        to_f64_point(self.verts[b as usize]),
                    );
                    let w = len * len;
                    if w > 0.0 && w.is_finite() {
                        edges.push((len, w));
                        total_w += w;
                    }
                }
            }
        }
        if edges.is_empty() || !(total_w > 0.0) {
            return 1.0;
        }
        edges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let unweighted_med = edges[edges.len() / 2].0;
        let half = 0.5 * total_w;
        let mut acc = 0.0_f64;
        let mut area_med = edges.last().unwrap().0;
        for &(len, w) in &edges {
            acc += w;
            if acc >= half {
                area_med = len;
                break;
            }
        }
        unweighted_med.max(0.35 * area_med).max(1e-6)
    }

    #[inline]
    pub(crate) fn is_crease(&self, a: u32, b: u32) -> bool {
        self.crease_edges.contains(&edge_key(a, b))
    }

    #[inline]
    pub(crate) fn has_directed_halfedge(&self, a: u32, b: u32) -> bool {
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

    /// Finds the alive triangle containing directed half-edge `a -> b`.
    #[inline]
    pub(crate) fn find_opposite_tri(&self, a: u32, b: u32) -> Option<u32> {
        let Some(&head) = self.vert_head.get(a as usize) else {
            return None;
        };
        let mut c = head;
        while c != NONE {
            let ti = c / 3;
            let k = (c % 3) as usize;
            if self.tris[ti as usize][(k + 1) % 3] == b {
                return Some(ti);
            }
            c = self.corner_next[c as usize];
        }
        None
    }

    /// Finds the two triangles sharing undirected edge `(u, v)` and their
    /// opposite vertices `(w0, w1)` such that `t0 = (u, v, w0)` (up to cyclic
    /// rotation) and `t1 = (v, u, w1)`.
    pub(crate) fn edge_triangles(&self, u: u32, v: u32) -> Option<(u32, u32, u32, u32)> {
        let t0 = self.find_opposite_tri(u, v)?;
        let t1 = self.find_opposite_tri(v, u)?;
        if t0 == t1 {
            return None;
        }
        let tri0 = self.tris[t0 as usize];
        let w0 = if tri0[0] != u && tri0[0] != v {
            tri0[0]
        } else if tri0[1] != u && tri0[1] != v {
            tri0[1]
        } else {
            tri0[2]
        };
        let tri1 = self.tris[t1 as usize];
        let w1 = if tri1[0] != u && tri1[0] != v {
            tri1[0]
        } else if tri1[1] != u && tri1[1] != v {
            tri1[1]
        } else {
            tri1[2]
        };
        if w0 == w1 {
            return None;
        }
        Some((t0, t1, w0, w1))
    }

    #[inline]
    pub(crate) fn unlink_corner(&mut self, v: u32, c: u32) {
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
    pub(crate) fn link_corner(&mut self, v: u32, c: u32) {
        let head = self.vert_head[v as usize];
        self.corner_next[c as usize] = head;
        self.corner_prev[c as usize] = NONE;
        if head != NONE {
            self.corner_prev[head as usize] = c;
        }
        self.vert_head[v as usize] = c;
    }

    /// Allocates a new alive vertex and returns its index.
    pub(crate) fn alloc_vertex(&mut self, pos: [f32; 3], target_len: f64) -> u32 {
        let id = self.verts.len() as u32;
        self.verts.push(normalize_zero_f32(pos));
        self.vert_alive.push(true);
        self.vert_boundary.push(false);
        self.vert_version.push(0);
        self.vert_target_len.push(target_len);
        self.vert_head.push(NONE);
        id
    }

    /// Allocates a new alive triangle, links its 3 corners, and inserts it
    /// into the dynamic BVH.
    pub(crate) fn alloc_tri(&mut self, verts: [u32; 3]) -> u32 {
        let ti = self.tris.len() as u32;
        self.tris.push(verts);
        self.tri_alive.push(true);
        self.alive_tris += 1;
        self.corner_next.extend_from_slice(&[NONE, NONE, NONE]);
        self.corner_prev.extend_from_slice(&[NONE, NONE, NONE]);
        for k in 0..3 {
            self.link_corner(verts[k], 3 * ti + (k as u32));
        }
        let (lo, hi) = aabb_of_tri([
            self.verts[verts[0] as usize],
            self.verts[verts[1] as usize],
            self.verts[verts[2] as usize],
        ]);
        self.bvh.insert_tri(ti, lo, hi);
        ti
    }

    /// Updates an existing alive triangle's vertex indices, relinks corners,
    /// and updates its BVH leaf.
    pub(crate) fn replace_tri(&mut self, ti: u32, new_verts: [u32; 3]) {
        debug_assert!(self.tri_alive[ti as usize]);
        let old = self.tris[ti as usize];
        for k in 0..3 {
            self.unlink_corner(old[k], 3 * ti + (k as u32));
        }
        self.tris[ti as usize] = new_verts;
        for k in 0..3 {
            self.link_corner(new_verts[k], 3 * ti + (k as u32));
        }
        let (lo, hi) = aabb_of_tri([
            self.verts[new_verts[0] as usize],
            self.verts[new_verts[1] as usize],
            self.verts[new_verts[2] as usize],
        ]);
        self.bvh.update_tri(ti, lo, hi);
    }

    /// Kills an alive triangle, unlinks its corners, and removes it from BVH.
    pub(crate) fn kill_tri(&mut self, ti: u32) {
        debug_assert!(self.tri_alive[ti as usize]);
        self.tri_alive[ti as usize] = false;
        self.alive_tris -= 1;
        let t = self.tris[ti as usize];
        for k in 0..3 {
            self.unlink_corner(t[k], 3 * ti + (k as u32));
        }
        self.bvh.remove_tri(ti);
    }

    /// Returns the vertex degree (number of incident triangles on a closed
    /// 2-manifold vertex, equal to the number of 1-ring neighbors).
    #[inline]
    pub(crate) fn vert_degree(&self, v: u32) -> usize {
        let mut deg = 0usize;
        let mut c = self.vert_head[v as usize];
        while c != NONE {
            deg += 1;
            c = self.corner_next[c as usize];
        }
        deg
    }

    /// Collects all unique 1-ring neighbor vertices of `v`.
    pub(crate) fn collect_neighbors(&self, v: u32, out: &mut Vec<u32>) {
        out.clear();
        let mut c = self.vert_head[v as usize];
        while c != NONE {
            let t = self.tris[(c / 3) as usize];
            for &x in &t {
                if x != v && !out.contains(&x) {
                    out.push(x);
                }
            }
            c = self.corner_next[c as usize];
        }
    }

    /// Classifies vertex `v` (`Interior`, `Crease`, `Corner`, or `Boundary`)
    /// and, when `Crease`, returns its two incident crease neighbor vertices.
    pub(crate) fn classify_vertex(&self, v: u32) -> (VertFeature, Option<(u32, u32)>) {
        if self.vert_boundary[v as usize] {
            return (VertFeature::Boundary, None);
        }
        let mut crease_nbs = [NONE; 3];
        let mut count = 0usize;
        let mut c = self.vert_head[v as usize];
        while c != NONE {
            let ti = (c / 3) as usize;
            let k = (c % 3) as usize;
            // On a closed manifold each incident edge appears once as outgoing
            // half-edge `v -> next`.
            let nb = self.tris[ti][(k + 1) % 3];
            if self.is_crease(v, nb) {
                if count < 3 {
                    crease_nbs[count] = nb;
                }
                count += 1;
                if count >= 3 {
                    return (VertFeature::Corner, None);
                }
            }
            c = self.corner_next[c as usize];
        }
        match count {
            0 => (VertFeature::Interior, None),
            1 => (VertFeature::Corner, None),
            2 => {
                let pv = to_f64_point(self.verts[v as usize]);
                let pa = to_f64_point(self.verts[crease_nbs[0] as usize]);
                let pb = to_f64_point(self.verts[crease_nbs[1] as usize]);
                let (Some(da), Some(db)) =
                    (normalize3(sub3(pa, pv)), normalize3(sub3(pb, pv)))
                else {
                    return (VertFeature::Corner, None);
                };
                // Straight crease has dot(da, db) == -1; sharp corner has
                // dot(da, db) > corner_turn_cos.
                if dot3(da, db) > self.corner_turn_cos {
                    (VertFeature::Corner, None)
                } else {
                    (VertFeature::Crease, Some((crease_nbs[0], crease_nbs[1])))
                }
            }
            _ => (VertFeature::Corner, None),
        }
    }

    /// For a `Crease` vertex `v` with its two incident crease neighbors `(a, b)`,
    /// partitions `star(v)` along the two crease edges into Side A and Side B
    /// and returns `(n_a, s_a, n_b, s_b)` for 2-plane sharp-edge projection.
    pub(crate) fn crease_side_planes(
        &self,
        v: u32,
        a: u32,
        b: u32,
    ) -> Option<([f64; 3], [f64; 3], [f64; 3], [f64; 3])> {
        let pv = to_f64_point(self.verts[v as usize]);
        let mut side_a_tris: Vec<u32> = Vec::with_capacity(8);
        let mut side_b_tris: Vec<u32> = Vec::with_capacity(8);

        // Walk CCW fan around `v` starting at outgoing edge `v -> a` until
        // reaching `v -> b` (Side A), then continue to `v -> a` (Side B).
        let mut cur = a;
        let mut on_side_a = true;
        let max_steps = self.vert_degree(v) + 2;
        for _ in 0..max_steps {
            let ti = self.find_opposite_tri(v, cur)?;
            if on_side_a {
                side_a_tris.push(ti);
            } else {
                side_b_tris.push(ti);
            }
            let t = self.tris[ti as usize];
            // Triangle is `(v, cur, next)` up to cyclic shift.
            let next = if t[0] == v && t[1] == cur {
                t[2]
            } else if t[1] == v && t[2] == cur {
                t[0]
            } else if t[2] == v && t[0] == cur {
                t[1]
            } else {
                return None;
            };
            cur = next;
            if cur == b {
                if !on_side_a {
                    return None;
                }
                on_side_a = false;
            } else if cur == a {
                break;
            }
        }
        if side_a_tris.is_empty() || side_b_tris.is_empty() || cur != a {
            return None;
        }

        let summarize_side = |tris: &[u32]| -> Option<([f64; 3], [f64; 3])> {
            let mut n_sum = [0.0; 3];
            let mut c_sum = [0.0; 3];
            let mut a_sum = 0.0;
            for &ti in tris {
                let t = self.tris[ti as usize];
                let pa = self.verts[t[0] as usize];
                let pb = self.verts[t[1] as usize];
                let pc = self.verts[t[2] as usize];
                let (n, area, _, _) = tri_metrics(pa, pb, pc)?;
                n_sum = add3(n_sum, scale3(n, area));
                let c = scale3(
                    add3(
                        add3(to_f64_point(pa), to_f64_point(pb)),
                        to_f64_point(pc),
                    ),
                    1.0 / 3.0,
                );
                c_sum = add3(c_sum, scale3(c, area));
                a_sum += area;
            }
            if !(a_sum > 0.0) {
                return None;
            }
            let n_unit = normalize3(n_sum)?;
            let centroid = scale3(c_sum, 1.0 / a_sum);
            let dir = sub3(centroid, pv);
            // Project dir into the side's tangent plane.
            let dir_tan = sub3(dir, scale3(n_unit, dot3(dir, n_unit)));
            let s_unit = normalize3(dir_tan)?;
            Some((n_unit, s_unit))
        };

        let (n_a, s_a) = summarize_side(&side_a_tris)?;
        let (n_b, s_b) = summarize_side(&side_b_tris)?;
        Some((n_a, s_a, n_b, s_b))
    }

    /// Populates `self.star_u` and `self.star_v` and verifies the exact
    /// 2-manifold link condition (plus no 4-vertex tetrahedron collapse) for
    /// interior edge `(u, v)`. Returns `Some((t0, t1, w0, w1))` if valid.
    pub(crate) fn check_link_condition(
        &mut self,
        u: u32,
        v: u32,
    ) -> Option<(u32, u32, u32, u32)> {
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

        Some((t0, t1, w0, w1))
    }

    /// Exact crossing + `f32` non-degeneracy + non-adjacent vertex collision
    /// check for a batch of candidate replacement triangles `cands`.
    ///
    /// - `ignore_tris`: triangles being replaced or killed by this edit.
    /// - `remap_v_to_u`: optional `(dead_v, keep_u)` vertex remap for collapses
    ///   so edge-sharing detection against unmoved triangles of the other star
    ///   uses post-collapse vertex IDs.
    /// - `moved_vert_pos`: optional `(vid, new_pos)` to guard against colliding
    ///   in `f32` coordinates with any unrelated vertex in overlapping BVH
    ///   triangles.
    pub(crate) fn check_candidates_crossing_free(
        &mut self,
        cands: &[CandidateTri],
        ignore_tris: &[u32],
        remap_v_to_u: Option<(u32, u32)>,
        moved_vert_pos: Option<(u32, [f32; 3])>,
    ) -> bool {
        // 1. Verify every candidate triangle is f32 non-degenerate.
        for c in cands {
            if !is_nondegenerate_f32(c.pts[0], c.pts[1], c.pts[2]) {
                return false;
            }
        }

        // 2. Pairwise exact crossing check among candidates (edge-sharing pairs
        //    cannot cross in exact arithmetic).
        for i in 0..cands.len() {
            let ci = &cands[i];
            for j in (i + 1)..cands.len() {
                let cj = &cands[j];
                let shared = (ci.verts[0] == cj.verts[0]
                    || ci.verts[0] == cj.verts[1]
                    || ci.verts[0] == cj.verts[2]) as u8
                    + (ci.verts[1] == cj.verts[0]
                        || ci.verts[1] == cj.verts[1]
                        || ci.verts[1] == cj.verts[2]) as u8
                    + (ci.verts[2] == cj.verts[0]
                        || ci.verts[2] == cj.verts[1]
                        || ci.verts[2] == cj.verts[2]) as u8;
                if shared >= 2 {
                    continue;
                }
                if aabb_overlaps(ci.lo, ci.hi, cj.lo, cj.hi)
                    && tris_cross(ci.pts, cj.pts)
                {
                    return false;
                }
            }
        }

        // 3. Exact crossing check against all overlapping alive triangles in
        //    the dynamic BVH outside `ignore_tris`.
        let moved_key = moved_vert_pos.map(|(vid, p)| (vid, norm_f32_key(p)));
        let verts_slice = &self.verts;
        let tris_slice = &self.tris;
        let tri_alive_slice = &self.tri_alive;
        for c in cands {
            let hit = self.bvh.query_any(
                c.lo,
                c.hi,
                &mut self.bvh_stack,
                |other| {
                    if !tri_alive_slice[other as usize]
                        || ignore_tris.contains(&other)
                    {
                        return false;
                    }
                    let ot = tris_slice[other as usize];
                    let map_v = |x: u32| -> u32 {
                        match remap_v_to_u {
                            Some((dv, ku)) if x == dv => ku,
                            _ => x,
                        }
                    };
                    let o0 = map_v(ot[0]);
                    let o1 = map_v(ot[1]);
                    let o2 = map_v(ot[2]);

                    // Guard against moving a vertex onto the exact f32 bit
                    // coordinates of a distinct surviving vertex.
                    if let Some((mv_id, mv_key)) = moved_key {
                        for &(ov, raw_v) in
                            &[(o0, ot[0]), (o1, ot[1]), (o2, ot[2])]
                        {
                            if ov != mv_id
                                && norm_f32_key(verts_slice[raw_v as usize])
                                    == mv_key
                            {
                                return true;
                            }
                        }
                    }

                    let shared = (c.verts[0] == o0
                        || c.verts[0] == o1
                        || c.verts[0] == o2) as u8
                        + (c.verts[1] == o0
                            || c.verts[1] == o1
                            || c.verts[1] == o2) as u8
                        + (c.verts[2] == o0
                            || c.verts[2] == o1
                            || c.verts[2] == o2) as u8;
                    if shared >= 2 {
                        return false;
                    }
                    let b0 = verts_slice[ot[0] as usize];
                    let b1 = verts_slice[ot[1] as usize];
                    let b2 = verts_slice[ot[2] as usize];
                    let (lo_b, hi_b) = aabb_of_tri([b0, b1, b2]);
                    if !aabb_overlaps(c.lo, c.hi, lo_b, hi_b) {
                        return false;
                    }
                    tris_cross(c.pts, [b0, b1, b2])
                },
            );
            if hit {
                return false;
            }
        }
        true
    }

    /// Commits collapsing `v` into `u` at `p_new`, updating topology, crease
    /// edge tags, versions, and `DynamicBvh`.
    ///
    /// `mode`:
    /// - `0`: `p_new == old pos[u]` (only `star(v)` moved)
    /// - `1`: `p_new == old pos[v]` (only `star(u)` moved)
    /// - `2`: both stars moved
    pub(crate) fn commit_collapse(
        &mut self,
        u: u32,
        v: u32,
        t0: u32,
        t1: u32,
        p_new: [f32; 3],
        mode: u8,
    ) {
        let p_new = normalize_zero_f32(p_new);

        // Update crease edge tags before topology mutation: remove `(u, v)` and
        // transfer any remaining crease edges incident to `v` onto `u`.
        self.crease_edges.remove(&edge_key(u, v));
        let mut v_nbs: Vec<u32> = Vec::with_capacity(16);
        self.collect_neighbors(v, &mut v_nbs);
        for nb in v_nbs {
            if nb != u && self.crease_edges.remove(&edge_key(v, nb)) {
                self.crease_edges.insert(edge_key(u, nb));
            }
        }

        self.kill_tri(t0);
        self.kill_tri(t1);

        self.verts[u as usize] = p_new;
        self.vert_boundary[u as usize] |= self.vert_boundary[v as usize];
        self.vert_alive[v as usize] = false;
        self.vert_target_len[u as usize] =
            0.5 * (self.vert_target_len[u as usize] + self.vert_target_len[v as usize]);
        self.vert_version[u as usize] =
            self.vert_version[u as usize].wrapping_add(1);
        self.vert_version[v as usize] =
            self.vert_version[v as usize].wrapping_add(1);

        if mode == 1 {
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
            if mode == 0 {
                let t = self.tris[ti];
                let (lo, hi) = aabb_of_tri([
                    self.verts[t[0] as usize],
                    self.verts[t[1] as usize],
                    self.verts[t[2] as usize],
                ]);
                self.bvh.update_tri(ti as u32, lo, hi);
            }
        }

        if mode == 2 {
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

    /// Checks whether a candidate set of triangles would create either:
    /// - an acute fold (`dihedral > 95°`) across any smooth (non-crease) edge, or
    /// - an isolated fold (any candidate triangle having `>= 2` neighbors at
    ///   `dihedral > 95°`, even across sharp creases).
    pub(crate) fn creates_smooth_fold(
        &self,
        cands: &[(CandidateTri, [f64; 3])],
        ignore_tris: &[u32],
        remap_v_to_u: Option<(u32, u32)>,
        extra_creases: &[(u32, u32)],
    ) -> bool {
        let is_crease_edge = |a: u32, b: u32| -> bool {
            let ek = edge_key(a, b);
            if self.crease_edges.contains(&ek) || extra_creases.contains(&ek) {
                return true;
            }
            if let Some((dv, ku)) = remap_v_to_u {
                if a == ku && self.crease_edges.contains(&edge_key(dv, b)) {
                    return true;
                }
                if b == ku && self.crease_edges.contains(&edge_key(a, dv)) {
                    return true;
                }
            }
            false
        };
        let mut stack_buf = [0u8; 64];
        let mut heap_buf = Vec::new();
        let acute_deg: &mut [u8] = if cands.len() <= stack_buf.len() {
            &mut stack_buf[..cands.len()]
        } else {
            heap_buf.resize(cands.len(), 0);
            &mut heap_buf[..]
        };

        // 1. Pairwise check among candidates sharing an edge.
        for i in 0..cands.len() {
            let (ci, ni) = &cands[i];
            for j in (i + 1)..cands.len() {
                let (cj, nj) = &cands[j];
                let mut shared_verts = [NONE; 2];
                let mut sc = 0usize;
                for &va in &ci.verts {
                    if cj.verts.contains(&va) {
                        if sc < 2 {
                            shared_verts[sc] = va;
                        }
                        sc += 1;
                    }
                }
                if sc == 2 && dot3(*ni, *nj) < self.fold_cos {
                    if !is_crease_edge(shared_verts[0], shared_verts[1]) {
                        return true;
                    }
                    acute_deg[i] += 1;
                    acute_deg[j] += 1;
                    if acute_deg[i] >= 2 || acute_deg[j] >= 2 {
                        return true;
                    }
                }
            }
        }

        // 2. Check each candidate edge against its surviving opposite triangle
        //    outside `ignore_tris`.
        for (idx, (c, n_cand)) in cands.iter().enumerate() {
            for k in 0..3 {
                let a = c.verts[k];
                let b = c.verts[(k + 1) % 3];
                let crease = is_crease_edge(a, b);
                // Check opposite half-edge `b -> a` (also considering pre-remap
                // vertex `dead_v` if `a` or `b` equals `keep_u`).
                let mut opp_tri = self.find_opposite_tri(b, a);
                if opp_tri.is_none()
                    || opp_tri.is_some_and(|t| ignore_tris.contains(&t))
                {
                    if let Some((dv, ku)) = remap_v_to_u {
                        if a == ku {
                            opp_tri = self.find_opposite_tri(b, dv);
                        } else if b == ku {
                            opp_tri = self.find_opposite_tri(dv, a);
                        }
                    }
                }
                if let Some(ot) = opp_tri {
                    if ignore_tris.contains(&ot) || !self.tri_alive[ot as usize] {
                        continue;
                    }
                    let t = self.tris[ot as usize];
                    let pa = self.verts[t[0] as usize];
                    let pb = self.verts[t[1] as usize];
                    let pc = self.verts[t[2] as usize];
                    if let Some((n_opp, _, _, _)) = tri_metrics(pa, pb, pc) {
                        if dot3(*n_cand, n_opp) < self.fold_cos {
                            if !crease {
                                return true;
                            }
                            acute_deg[idx] += 1;
                            if acute_deg[idx] >= 2 {
                                return true;
                            }
                            // Also verify the surviving neighbor `ot` does not
                            // become an isolated fold (`>= 2` neighbors at
                            // `dihedral > 95 deg`), checking both surviving
                            // neighbors and other candidate triangles bordering
                            // `ot`.
                            let map_v = |x: u32| -> u32 {
                                match remap_v_to_u {
                                    Some((dv, ku)) if x == dv => ku,
                                    _ => x,
                                }
                            };
                            let mut opp_acute = 1u8;
                            for oe in 0..3 {
                                let oa = t[oe];
                                let ob = t[(oe + 1) % 3];
                                let ek_o = edge_key(map_v(oa), map_v(ob));
                                if ek_o == edge_key(a, b) {
                                    continue;
                                }
                                let mut checked_cand = false;
                                for (j_idx, (cj, nj)) in cands.iter().enumerate() {
                                    if j_idx == idx {
                                        continue;
                                    }
                                    let shares_edge = (cj.verts[0] == ek_o.0
                                        || cj.verts[1] == ek_o.0
                                        || cj.verts[2] == ek_o.0)
                                        && (cj.verts[0] == ek_o.1
                                            || cj.verts[1] == ek_o.1
                                            || cj.verts[2] == ek_o.1);
                                    if shares_edge {
                                        checked_cand = true;
                                        if dot3(n_opp, *nj) < self.fold_cos {
                                            opp_acute += 1;
                                            if opp_acute >= 2 {
                                                return true;
                                            }
                                        }
                                        break;
                                    }
                                }
                                if checked_cand {
                                    continue;
                                }
                                if let Some(nb2) =
                                    self.find_opposite_tri(ob, oa)
                                {
                                    if !ignore_tris.contains(&nb2)
                                        && self.tri_alive[nb2 as usize]
                                    {
                                        let t2 = self.tris[nb2 as usize];
                                        if let Some((n2, _, _, _)) =
                                            tri_metrics(
                                                self.verts[t2[0] as usize],
                                                self.verts[t2[1] as usize],
                                                self.verts[t2[2] as usize],
                                            )
                                        {
                                            if dot3(n_opp, n2) < self.fold_cos {
                                                opp_acute += 1;
                                                if opp_acute >= 2 {
                                                    return true;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        false
    }

    /// Verifies that every candidate triangle's outward normal aligns positively
    /// with the analytical SDF gradient at its centroid (`n_tri · ∇f(c) > min_dot`),
    /// preventing Stage 3 edits from introducing SDF-normal-inverted triangles
    /// across sharp or acute creases.
    pub(crate) fn check_candidates_sdf_aligned<
        F: Function + RenderHints + Clone,
    >(
        &self,
        oracle: &mut ImplicitOracle<'_, F>,
        cands_n: &[(CandidateTri, [f64; 3])],
        min_dot: f64,
    ) -> bool {
        if cands_n.is_empty() {
            return true;
        }
        let mut cents: Vec<[f64; 3]> = Vec::with_capacity(cands_n.len());
        for (c, _) in cands_n {
            let a = to_f64_point(c.pts[0]);
            let b = to_f64_point(c.pts[1]);
            let d = to_f64_point(c.pts[2]);
            cents.push([
                (a[0] + b[0] + d[0]) / 3.0,
                (a[1] + b[1] + d[1]) / 3.0,
                (a[2] + b[2] + d[2]) / 3.0,
            ]);
        }
        let grads = oracle.eval_grads_batch(&cents);
        for ((_, n), g_opt) in cands_n.iter().zip(grads.into_iter()) {
            let Some((_, g)) = g_opt else {
                continue;
            };
            let Some(ug) = normalize3(g) else {
                continue;
            };
            if !(dot3(*n, ug) > min_dot) {
                return false;
            }
        }
        true
    }

    /// Compacts alive vertices and triangles into a clean indexed [`Mesh`].
    pub(crate) fn compact(&self) -> Mesh {
        let mut remap = vec![NONE; self.verts.len()];
        let mut out_verts = Vec::with_capacity(self.verts.len());
        let mut out_tris = Vec::with_capacity(self.alive_tris);

        for (ti, &t) in self.tris.iter().enumerate() {
            if !self.tri_alive[ti] {
                continue;
            }
            let mut idx = [0usize; 3];
            for k in 0..3 {
                let v = t[k] as usize;
                let mut nv = remap[v];
                if nv == NONE {
                    nv = out_verts.len() as u32;
                    remap[v] = nv;
                    let p = normalize_zero_f32(self.verts[v]);
                    out_verts.push(Vector3::new(p[0], p[1], p[2]));
                }
                idx[k] = nv as usize;
            }
            out_tris.push(Vector3::new(idx[0], idx[1], idx[2]));
        }

        Mesh {
            vertices: out_verts,
            triangles: out_tris,
        }
    }
}

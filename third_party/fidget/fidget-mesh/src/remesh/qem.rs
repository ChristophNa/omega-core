//! Stage 3a: Crossing-guarded, crease-preserving Planar-Quadric QEM pre-pass.
//!
//! Cleans up ultra-short edges and redundant flat-face triangulation prior to
//! Botsch & Kobbelt isotropic remeshing (or as a standalone feature-preserving
//! decimator) while strictly enforcing:
//! - Exact 2-manifold link condition (no pinched vertices or 4-vert tets)
//! - Crease lock (`dihedral >= crease_angle_deg` slides only along creases;
//!   corners are pinned; non-crease edges between two crease/corner vertices
//!   are never collapsed)
//! - Planar-quadric priority + normalized triangle quality threshold
//! - Normal preservation & smooth non-folding guard
//! - Implicit surface distance bound (`max_surf_dist`)
//! - Exact Shewchuk `orient3d` + `DynamicBvh` zero-crossing guard

use super::RemeshSettings;
use super::field::{
    ImplicitOracle, add3, dist_sq3, dot3, normalize3, scale3, sub3,
};
use super::mesh_state::{
    CandidateTri, RemeshState, VertFeature, edge_key, to_f32_point,
    to_f64_point, tri_metrics,
};
use crate::predicates::is_nondegenerate_f32;
use fidget_core::{eval::Function, render::RenderHints};
use nalgebra::{Matrix3, SymmetricEigen, Vector3};
use ordered_float::OrderedFloat;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Symmetric 4×4 Garland-Heckbert area-weighted plane quadric stored relative
/// to the mesh center.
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

    #[inline]
    fn min_on_segment(&self, ru: [f64; 3], rv: [f64; 3]) -> f64 {
        let eu = self.eval(ru);
        let ev = self.eval(rv);
        let d = sub3(rv, ru);
        let ad = [
            self.a00 * d[0] + self.a01 * d[1] + self.a02 * d[2],
            self.a01 * d[0] + self.a11 * d[1] + self.a12 * d[2],
            self.a02 * d[0] + self.a12 * d[1] + self.a22 * d[2],
        ];
        let alpha = dot3(d, ad);
        let mut best = eu.min(ev);
        if alpha > 1e-30 {
            let aru_b = [
                self.a00 * ru[0] + self.a01 * ru[1] + self.a02 * ru[2] + self.a03,
                self.a01 * ru[0] + self.a11 * ru[1] + self.a12 * ru[2] + self.a13,
                self.a02 * ru[0] + self.a12 * ru[1] + self.a22 * ru[2] + self.a23,
            ];
            let beta = dot3(d, aru_b);
            let t = (-beta / alpha).clamp(0.0, 1.0);
            let pm = add3(ru, scale3(d, t));
            best = best.min(self.eval(pm));
        }
        best
    }

    /// Minimum-norm pseudoinverse optimum near `anchor` bounded by `max_step`.
    fn solve_near(&self, anchor: [f64; 3], max_step: f64) -> Option<[f64; 3]> {
        if !(self.weight > 0.0) {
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
                step -= (v.dot(&r) / lam) * v;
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

/// Runs Stage 3a: crossing-guarded, feature-preserving planar-quadric QEM
/// pre-pass. Returns `None` if cancelled, otherwise the number of accepted
/// collapses.
pub(crate) fn run_qem_prepass<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    max_error: f64,
    max_surf_dist: f64,
    max_edge_cap: f64,
    target_l: f64,
) -> Option<usize> {
    if !(max_error > 0.0) || state.alive_tris <= 4 {
        return Some(0);
    }

    let nv = state.verts.len();
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for (vi, p) in state.verts.iter().enumerate() {
        if !state.vert_alive[vi] {
            continue;
        }
        for k in 0..3 {
            lo[k] = lo[k].min(p[k] as f64);
            hi[k] = hi[k].max(p[k] as f64);
        }
    }
    let origin = if lo[0].is_finite() {
        [
            0.5 * (lo[0] + hi[0]),
            0.5 * (lo[1] + hi[1]),
            0.5 * (lo[2] + hi[2]),
        ]
    } else {
        [0.0; 3]
    };

    let to_rel = |p: [f32; 3]| -> [f64; 3] { sub3(to_f64_point(p), origin) };

    // Build initial area-weighted plane quadrics per vertex.
    let mut quadrics = vec![Quadric::default(); nv];
    for (ti, t) in state.tris.iter().enumerate() {
        if !state.tri_alive[ti] {
            continue;
        }
        let pa = state.verts[t[0] as usize];
        let pb = state.verts[t[1] as usize];
        let pc = state.verts[t[2] as usize];
        if let Some((n, area, _, _)) = tri_metrics(pa, pb, pc) {
            let d = -dot3(n, to_rel(pa));
            let q = Quadric::from_plane(n, d, area);
            quadrics[t[0] as usize].add_assign(&q);
            quadrics[t[1] as usize].add_assign(&q);
            quadrics[t[2] as usize].add_assign(&q);
        }
    }

    let max_err_sq = max_error * max_error;
    let planar_w = settings.qem_planar_weight.max(0.0);
    // Micro-sliver threshold: two feature vertices closer than this sub-tolerance
    // distance (e.g. a Stage 2 cell-split micro-bevel cluster at a sharp tilted
    // corner) represent the same CAD feature point and may merge cleanly under
    // strict QEM, normal, and exact crossing guards.
    let micro_tol = (0.05 * target_l).min(0.25 * max_surf_dist.max(1e-6));
    let micro_tol_sq = micro_tol * micro_tol;

    let score_edge =
        |state: &RemeshState, quadrics: &[Quadric], u: u32, v: u32| -> Option<f64> {
            if !state.vert_alive[u as usize] || !state.vert_alive[v as usize] {
                return None;
            }
            let (fu, _) = state.classify_vertex(u);
            let (fv, _) = state.classify_vertex(v);
            let is_crease_edge = state.is_crease(u, v);

            let ru = to_rel(state.verts[u as usize]);
            let rv = to_rel(state.verts[v as usize]);
            let len2 = dist_sq3(ru, rv);
            let is_micro = len2 <= micro_tol_sq
                && matches!(fu, VertFeature::Crease | VertFeature::Corner)
                && matches!(fv, VertFeature::Crease | VertFeature::Corner);

            // Enforce crease/corner/boundary locks (except sub-tolerance
            // feature-feature micro-sliver clusters).
            if !is_micro {
                if matches!(fu, VertFeature::Boundary | VertFeature::Corner)
                    && matches!(fv, VertFeature::Boundary | VertFeature::Corner)
                {
                    return None;
                }
                if !is_crease_edge
                    && fu != VertFeature::Interior
                    && fv != VertFeature::Interior
                {
                    return None;
                }
            }

            let q = quadrics[u as usize].add(&quadrics[v as usize]);
            if !(q.weight > 0.0) {
                return None;
            }
            let err = if is_micro {
                if fu == VertFeature::Corner && fv != VertFeature::Corner {
                    q.eval(ru) / q.weight
                } else if fv == VertFeature::Corner && fu != VertFeature::Corner {
                    q.eval(rv) / q.weight
                } else {
                    q.eval(ru).min(q.eval(rv)) / q.weight
                }
            } else if fu != VertFeature::Interior && !is_crease_edge {
                q.eval(ru) / q.weight
            } else if fv != VertFeature::Interior && !is_crease_edge {
                q.eval(rv) / q.weight
            } else if matches!(fu, VertFeature::Corner | VertFeature::Boundary) {
                q.eval(ru) / q.weight
            } else if matches!(fv, VertFeature::Corner | VertFeature::Boundary) {
                q.eval(rv) / q.weight
            } else {
                q.min_on_segment(ru, rv) / q.weight
            };
            if err > 2.0 * max_err_sq {
                return None;
            }

            // Planar-quadric priority: coplanar flat edges (err ≈ 0) are ranked
            // by squared edge length so ultra-short sliver edges and dense flat
            // triangles collapse before coarse flat faces.
            Some(err + planar_w * len2)
        };

    // Seed priority queue with all eligible alive edges.
    let mut heap: BinaryHeap<Reverse<HeapEntry>> = BinaryHeap::new();
    for (ti, t) in state.tris.iter().enumerate() {
        if !state.tri_alive[ti] {
            continue;
        }
        for k in 0..3 {
            let a = t[k];
            let b = t[(k + 1) % 3];
            if a < b {
                if let Some(cost) = score_edge(state, &quadrics, a, b) {
                    heap.push(Reverse(HeapEntry {
                        cost: OrderedFloat(cost),
                        u: a,
                        v: b,
                        ver_u: state.vert_version[a as usize],
                        ver_v: state.vert_version[b as usize],
                    }));
                }
            }
        }
    }

    let mut collapses = 0usize;
    let mut pops = 0usize;
    let mut nbs_buf: Vec<u32> = Vec::with_capacity(32);
    let mut star_u_old: Vec<(u32, [f64; 3])> = Vec::with_capacity(32);
    let mut star_v_old: Vec<(u32, [f64; 3])> = Vec::with_capacity(32);
    let mut star_planes: Vec<([f64; 3], [f32; 3])> = Vec::with_capacity(64);
    let mut cand_tris: Vec<CandidateTri> = Vec::with_capacity(32);
    let mut cand_with_n: Vec<(CandidateTri, [f64; 3])> = Vec::with_capacity(32);
    let mut ignore_tris: Vec<u32> = Vec::with_capacity(64);

    let direct_plane_limit = (1.5 * max_error).min(max_surf_dist.max(1.5 * max_error));
    let target_faces = settings.qem_target_faces.unwrap_or(0);

    while let Some(Reverse(entry)) = heap.pop() {
        pops += 1;
        if (pops & 255) == 0 && settings.cancel.is_cancelled() {
            return None;
        }
        if target_faces > 0 && state.alive_tris <= target_faces {
            break;
        }
        if state.alive_tris <= 4 {
            break;
        }
        let (u, v) = (entry.u, entry.v);
        if !state.vert_alive[u as usize]
            || !state.vert_alive[v as usize]
            || state.vert_version[u as usize] != entry.ver_u
            || state.vert_version[v as usize] != entry.ver_v
        {
            continue;
        }

        let (fu, crease_nbs_u) = state.classify_vertex(u);
        let (fv, crease_nbs_v) = state.classify_vertex(v);
        let is_crease_edge = state.is_crease(u, v);

        let pu_chk = to_f64_point(state.verts[u as usize]);
        let pv_chk = to_f64_point(state.verts[v as usize]);
        let is_micro = dist_sq3(pu_chk, pv_chk) <= micro_tol_sq
            && matches!(fu, VertFeature::Crease | VertFeature::Corner)
            && matches!(fv, VertFeature::Crease | VertFeature::Corner);

        if !is_micro {
            if matches!(fu, VertFeature::Boundary | VertFeature::Corner)
                && matches!(fv, VertFeature::Boundary | VertFeature::Corner)
            {
                continue;
            }
            if !is_crease_edge
                && fu != VertFeature::Interior
                && fv != VertFeature::Interior
            {
                continue;
            }
        }

        let Some((t0, t1, _w0, _w1)) = state.check_link_condition(u, v) else {
            continue;
        };

        // Precompute incident normals, planes, pre-collapse quality, and max
        // existing incident edge length.
        star_planes.clear();
        star_u_old.clear();
        star_v_old.clear();
        let mut min_q_before_u = 1.0f64;
        let mut min_q_before_v = 1.0f64;
        let mut valid_stars = true;
        for &ti in &state.star_u {
            let t = state.tris[ti as usize];
            let pa = state.verts[t[0] as usize];
            let pb = state.verts[t[1] as usize];
            let pc = state.verts[t[2] as usize];
            if let Some((n, _, q, _)) = tri_metrics(pa, pb, pc) {
                star_planes.push((n, pa));
                if ti != t0 && ti != t1 {
                    min_q_before_u = min_q_before_u.min(q);
                    star_u_old.push((ti, n));
                }
            } else if ti != t0 && ti != t1 {
                valid_stars = false;
                break;
            }
        }
        if !valid_stars {
            continue;
        }
        for &ti in &state.star_v {
            if ti == t0 || ti == t1 {
                continue;
            }
            let t = state.tris[ti as usize];
            let pa = state.verts[t[0] as usize];
            let pb = state.verts[t[1] as usize];
            let pc = state.verts[t[2] as usize];
            if let Some((n, _, q, _)) = tri_metrics(pa, pb, pc) {
                star_planes.push((n, pa));
                min_q_before_v = min_q_before_v.min(q);
                star_v_old.push((ti, n));
            } else {
                valid_stars = false;
                break;
            }
        }
        if !valid_stars {
            continue;
        }

        // Build ordered candidate collapse positions (p_new, qem_err, mode).
        let q_merged = quadrics[u as usize].add(&quadrics[v as usize]);
        if !(q_merged.weight > 0.0) {
            continue;
        }
        let pu = state.verts[u as usize];
        let pv = state.verts[v as usize];
        let pu64 = to_f64_point(pu);
        let pv64 = to_f64_point(pv);
        let edge_len = dist_sq3(pu64, pv64).sqrt();
        let ru = to_rel(pu);
        let rv = to_rel(pv);

        let mut cands: [Option<([f32; 3], f64, u8)>; 3] = [None, None, None];
        if is_micro {
            let eu = q_merged.eval(ru) / q_merged.weight;
            let ev = q_merged.eval(rv) / q_merged.weight;
            // When one endpoint is a pinned Corner and the other is Crease,
            // keep the Corner fixed.
            cands = if fu == VertFeature::Corner && fv != VertFeature::Corner {
                [Some((pu, eu, 0u8)), None, None]
            } else if fv == VertFeature::Corner && fu != VertFeature::Corner {
                [Some((pv, ev, 1u8)), None, None]
            } else if eu <= ev {
                [Some((pu, eu, 0u8)), Some((pv, ev, 1u8)), None]
            } else {
                [Some((pv, ev, 1u8)), Some((pu, eu, 0u8)), None]
            };
        } else if (!is_crease_edge && fu != VertFeature::Interior)
            || matches!(fu, VertFeature::Corner | VertFeature::Boundary)
        {
            cands[0] = Some((pu, q_merged.eval(ru) / q_merged.weight, 0));
        } else if (!is_crease_edge && fv != VertFeature::Interior)
            || matches!(fv, VertFeature::Corner | VertFeature::Boundary)
        {
            cands[0] = Some((pv, q_merged.eval(rv) / q_merged.weight, 1));
        } else {
            let eu = q_merged.eval(ru) / q_merged.weight;
            let ev = q_merged.eval(rv) / q_merged.weight;
            let mut opt_cand = None;
            if eu > 1e-18 && ev > 1e-18 {
                let mid_rel = scale3(add3(ru, rv), 0.5);
                if let Some(ro) = q_merged.solve_near(mid_rel, 0.5 * edge_len) {
                    let mut p_world = add3(ro, origin);
                    if is_crease_edge {
                        if let Some((n_a, s_a, n_b, s_b)) =
                            crease_edge_planes(state, u, v, t0, t1)
                        {
                            if let Some(proj) = oracle.project_to_crease(
                                p_world,
                                n_a,
                                s_a,
                                n_b,
                                s_b,
                                edge_len,
                                max_surf_dist,
                            ) {
                                p_world = proj;
                            }
                        }
                    } else if let Some(proj) =
                        oracle.project_to_surface(p_world, max_surf_dist)
                    {
                        p_world = proj;
                    }
                    let po = to_f32_point(p_world);
                    let eo = q_merged.eval(to_rel(po)) / q_merged.weight;
                    opt_cand = Some((po, eo, 2u8));
                }
            }
            cands = [Some((pu, eu, 0u8)), Some((pv, ev, 1u8)), opt_cand];
            cands.sort_by(|a, b| match (a, b) {
                (Some((_, ea, _)), Some((_, eb, _))) => ea.total_cmp(eb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            });
        }

        // Compute existing max incident edge length (for edge-length cap).
        let mut old_max_len = edge_len;
        if max_edge_cap > 0.0 {
            for &nb in &state.nbrs_u {
                old_max_len =
                    old_max_len.max(dist_sq3(pu64, to_f64_point(state.verts[nb as usize])).sqrt());
            }
            for &nb in &state.nbrs_v {
                old_max_len =
                    old_max_len.max(dist_sq3(pv64, to_f64_point(state.verts[nb as usize])).sqrt());
            }
        }
        let eff_edge_cap = if max_edge_cap > 0.0 {
            if edge_len < 0.25 * target_l {
                max_edge_cap.max(old_max_len * 1.05)
            } else {
                max_edge_cap
            }
        } else {
            f64::INFINITY
        };

        // Precompute existing SDF surface error at endpoints so we never
        // reject a clean collapse on a slightly off-surface input vertex.
        let old_sdf_err = oracle
            .surf_dist(pu64)
            .unwrap_or(0.0)
            .max(oracle.surf_dist(pv64).unwrap_or(0.0));

        let mut committed = false;
        for (p_new, err, mode) in cands.into_iter().flatten() {
            if err > max_err_sq {
                continue;
            }
            let p_new64 = to_f64_point(p_new);

            // Edge-length cap guard (prevents Stage 3a from over-coarsening
            // flat faces past Stage 3b's target length).
            if eff_edge_cap.is_finite() {
                let mut too_long = false;
                for &nb in state.nbrs_u.iter().chain(state.nbrs_v.iter()) {
                    if dist_sq3(p_new64, to_f64_point(state.verts[nb as usize]))
                        > eff_edge_cap * eff_edge_cap
                    {
                        too_long = true;
                        break;
                    }
                }
                if too_long {
                    continue;
                }
            }

            // Direct per-incident-triangle plane distance guard.
            let mut plane_ok = true;
            for &(n, pa) in &star_planes {
                if dot3(n, sub3(p_new64, to_f64_point(pa))).abs()
                    > direct_plane_limit
                {
                    plane_ok = false;
                    break;
                }
            }
            if !plane_ok {
                continue;
            }

            // Crease turning check when collapsing a crease edge: ensure the
            // surviving crease vertices don't invert their crease polyline.
            if is_crease_edge {
                let other_u = crease_nbs_u
                    .map(|(a, b)| if a == v { b } else { a });
                let other_v = crease_nbs_v
                    .map(|(a, b)| if a == u { b } else { a });
                if let (Some(ou), Some(ov)) = (other_u, other_v) {
                    if ou == ov {
                        continue;
                    }
                    let du = normalize3(sub3(
                        to_f64_point(state.verts[ou as usize]),
                        p_new64,
                    ));
                    let dv = normalize3(sub3(
                        to_f64_point(state.verts[ov as usize]),
                        p_new64,
                    ));
                    if du.is_none() || dv.is_none() {
                        continue;
                    }
                    // Reject folding the crease back onto itself (> 90 deg kink).
                    if dot3(du.unwrap(), dv.unwrap()) > 0.0 {
                        continue;
                    }
                }
            }

            // Implicit surface distance check when moving to a new position.
            if mode == 2 && max_surf_dist > 0.0 {
                if let Some(sd) = oracle.surf_dist(p_new64) {
                    if sd > max_surf_dist.max(old_sdf_err + 1e-5) {
                        continue;
                    }
                }
            }

            // Validate moved triangles: non-degeneracy, normal rotation,
            // normalized triangle quality threshold.
            cand_tris.clear();
            cand_with_n.clear();
            ignore_tris.clear();
            ignore_tris.push(t0);
            ignore_tris.push(t1);

            let check_u = mode != 0;
            let check_v = mode != 1;
            let mut geom_ok = true;
            let mut min_q_after = 1.0f64;
            let mut min_rot_cos = 1.0f64;

            let mut validate_list = |list: &[(u32, [f64; 3])]| -> bool {
                for &(ti, n_old) in list {
                    ignore_tris.push(ti);
                    let t = state.tris[ti as usize];
                    let nv0 = if t[0] == v { u } else { t[0] };
                    let nv1 = if t[1] == v { u } else { t[1] };
                    let nv2 = if t[2] == v { u } else { t[2] };
                    let na = if t[0] == u || t[0] == v {
                        p_new
                    } else {
                        state.verts[t[0] as usize]
                    };
                    let nb = if t[1] == u || t[1] == v {
                        p_new
                    } else {
                        state.verts[t[1] as usize]
                    };
                    let nc = if t[2] == u || t[2] == v {
                        p_new
                    } else {
                        state.verts[t[2] as usize]
                    };
                    if !is_nondegenerate_f32(na, nb, nc) {
                        return false;
                    }
                    let Some((n_new, _, q_new, _)) = tri_metrics(na, nb, nc)
                    else {
                        return false;
                    };
                    let rot_cos = dot3(n_old, n_new);
                    min_rot_cos = min_rot_cos.min(rot_cos);
                    if rot_cos < settings.min_normal_cos {
                        // For sub-tolerance micro-sliver collapses (e.g. Stage 2
                        // bevel facets snapping onto a sharp CAD face), allow
                        // larger rotation if the triangle stays non-inverted and
                        // aligns cleanly with the analytical SDF normal.
                        let micro_ok = if is_micro && rot_cos > 0.1 {
                            let c64 = scale3(
                                add3(
                                    add3(to_f64_point(na), to_f64_point(nb)),
                                    to_f64_point(nc),
                                ),
                                1.0 / 3.0,
                            );
                            oracle
                                .eval_grad(c64)
                                .and_then(|(_, g)| normalize3(g))
                                .is_some_and(|ug| dot3(n_new, ug) > 0.5)
                        } else {
                            false
                        };
                        if !micro_ok {
                            return false;
                        }
                    }
                    min_q_after = min_q_after.min(q_new);
                    let ct = CandidateTri::new([nv0, nv1, nv2], [na, nb, nc]);
                    cand_tris.push(ct);
                    cand_with_n.push((ct, n_new));
                }
                true
            };

            if check_u {
                geom_ok &= validate_list(&star_u_old);
            }
            if geom_ok && check_v {
                geom_ok &= validate_list(&star_v_old);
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
            if min_q_after < settings.qem_quality_threshold
                && min_q_after < min_q_before
            {
                continue;
            }

            if state.creates_smooth_fold(
                &cand_with_n,
                &ignore_tris,
                Some((v, u)),
                &[],
            ) {
                continue;
            }

            // Guard against SDF-normal-inverted triangles across sharp or thin
            // features (always verify before committing any QEM collapse).
            let _ = min_rot_cos;
            if !state.check_candidates_sdf_aligned(oracle, &cand_with_n, 1e-3) {
                continue;
            }

            let moved_check = if mode == 2 { Some((u, p_new)) } else { None };
            if !state.check_candidates_crossing_free(
                &cand_tris,
                &ignore_tris,
                Some((v, u)),
                moved_check,
            ) {
                continue;
            }

            // Commit collapse!
            state.commit_collapse(u, v, t0, t1, p_new, mode);
            quadrics[u as usize] = q_merged;
            collapses += 1;
            committed = true;
            break;
        }

        if committed {
            state.collect_neighbors(u, &mut nbs_buf);
            for &w in &nbs_buf {
                let (a, b) = edge_key(u, w);
                if let Some(cost) = score_edge(state, &quadrics, a, b) {
                    heap.push(Reverse(HeapEntry {
                        cost: OrderedFloat(cost),
                        u: a,
                        v: b,
                        ver_u: state.vert_version[a as usize],
                        ver_v: state.vert_version[b as usize],
                    }));
                }
            }
        }
    }

    Some(collapses)
}

/// Computes the two face planes `(n_a, s_a, n_b, s_b)` flanking crease edge
/// `(u, v)` from its two incident triangles `t0` and `t1`.
pub(crate) fn crease_edge_planes(
    state: &RemeshState,
    u: u32,
    v: u32,
    t0: u32,
    t1: u32,
) -> Option<([f64; 3], [f64; 3], [f64; 3], [f64; 3])> {
    let pu = to_f64_point(state.verts[u as usize]);
    let pv = to_f64_point(state.verts[v as usize]);
    let mid = scale3(add3(pu, pv), 0.5);

    let side = |ti: u32| -> Option<([f64; 3], [f64; 3])> {
        let t = state.tris[ti as usize];
        let pa = state.verts[t[0] as usize];
        let pb = state.verts[t[1] as usize];
        let pc = state.verts[t[2] as usize];
        let (n, _, _, _) = tri_metrics(pa, pb, pc)?;
        let opp = if t[0] != u && t[0] != v {
            t[0]
        } else if t[1] != u && t[1] != v {
            t[1]
        } else {
            t[2]
        };
        let p_opp = to_f64_point(state.verts[opp as usize]);
        let dir = sub3(p_opp, mid);
        let dir_tan = sub3(dir, scale3(n, dot3(dir, n)));
        let s = normalize3(dir_tan)?;
        Some((n, s))
    };

    let (n_a, s_a) = side(t0)?;
    let (n_b, s_b) = side(t1)?;
    Some((n_a, s_a, n_b, s_b))
}

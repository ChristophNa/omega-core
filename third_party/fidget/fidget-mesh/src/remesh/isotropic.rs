//! Stage 3b: Botsch & Kobbelt (2004) 4-Op Isotropic Explicit Remeshing with
//! crease lock, analytical `f(x) = 0` & 2-plane sharp-edge projection,
//! curvature-adaptive sizing, and exact Shewchuk `orient3d` crossing guards.
//!
//! ## Reference
//!
//! - Mario Botsch and Leif Kobbelt, *"A Remeshing Approach to Multiresolution
//!   Modeling"*, Symposium on Geometry Processing (SGP 2004), pp. 185–192.

use super::RemeshSettings;
use super::field::{
    ImplicitOracle, add3, dist3, dot3, norm3, normalize3, scale3, sub3,
};
use super::mesh_state::{
    CandidateTri, NONE, RemeshState, VertFeature, edge_key, to_f32_point,
    to_f64_point, tri_metrics,
};
use super::qem::crease_edge_planes;
use crate::predicates::{aabb_of_tri, is_nondegenerate_f32};
use fidget_core::{eval::Function, render::RenderHints};
use ordered_float::OrderedFloat;
use std::collections::{BinaryHeap, HashSet};

/// Per-iteration operation counts accumulated across Stage 3b.
#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct IsotropicCounts {
    pub(crate) splits: usize,
    pub(crate) collapses: usize,
    pub(crate) flips: usize,
    pub(crate) smoothed_verts: usize,
    pub(crate) iterations_run: usize,
}

#[derive(Copy, Clone, Eq, PartialEq)]
struct SplitEntry {
    ratio: OrderedFloat<f64>,
    u: u32,
    v: u32,
}

impl Ord for SplitEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.ratio
            .cmp(&other.ratio)
            .then_with(|| self.u.cmp(&other.u))
            .then_with(|| self.v.cmp(&other.v))
    }
}

impl PartialOrd for SplitEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Runs `settings.remesh_iterations` passes of Botsch & Kobbelt 4-op isotropic
/// remeshing (Split -> Collapse -> Flip -> Tangential Smooth).
/// Returns `None` if cancelled.
pub(crate) fn run_isotropic_remesh<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    target_l: f64,
    l_min: f64,
    l_max: f64,
    max_surf_dist: f64,
) -> Option<IsotropicCounts> {
    let mut counts = IsotropicCounts::default();
    if settings.remesh_iterations == 0 || state.alive_tris <= 4 {
        return Some(counts);
    }

    for _iter in 0..settings.remesh_iterations {
        if settings.cancel.is_cancelled() {
            return None;
        }
        update_sizing_field(state, oracle, settings.adaptive, target_l, l_min, l_max);

        counts.splits += split_long_edges(
            state,
            oracle,
            settings,
            max_surf_dist,
        )?;
        if settings.cancel.is_cancelled() {
            return None;
        }

        counts.collapses += collapse_short_edges(
            state,
            oracle,
            settings,
            max_surf_dist,
        )?;
        if settings.cancel.is_cancelled() {
            return None;
        }

        counts.flips += flip_edges(state, oracle, settings, max_surf_dist)?;
        if settings.cancel.is_cancelled() {
            return None;
        }

        counts.smoothed_verts +=
            tangential_smooth(state, oracle, settings, max_surf_dist)?;
        counts.iterations_run += 1;
    }

    // One final light flip + smooth cleanup pass to maximize angle quality on
    // any edges altered by the last smoothing sweep.
    if !settings.cancel.is_cancelled() {
        counts.flips += flip_edges(state, oracle, settings, max_surf_dist)?;
        counts.smoothed_verts +=
            tangential_smooth(state, oracle, settings, max_surf_dist)?;
    }

    Some(counts)
}

// ============================================================================
// Curvature-adaptive sizing field L(x) in [l_min, l_max] with Lipschitz grading
// ============================================================================

fn update_sizing_field<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    adaptive: bool,
    target_l: f64,
    l_min: f64,
    l_max: f64,
) {
    let nv = state.verts.len();
    if !adaptive {
        for v in 0..nv {
            state.vert_target_len[v] = target_l;
        }
        // Even in uniform sizing mode, locally grade around short pinned
        // Corner/Boundary spans (`len < 0.45 * target_l`) so triangles
        // bordering an immovable short feature edge are not stretched to
        // `target_l` into < 15° needles.
        let mut features: Option<Vec<VertFeature>> = None;
        let mut any_capped = false;
        let short_thresh = 0.45 * target_l;
        for (ti, t) in state.tris.iter().enumerate() {
            if !state.tri_alive[ti] {
                continue;
            }
            for k in 0..3 {
                let a = t[k] as usize;
                let b = t[(k + 1) % 3] as usize;
                if a >= b {
                    continue;
                }
                let len = dist3(
                    to_f64_point(state.verts[a]),
                    to_f64_point(state.verts[b]),
                );
                if len >= short_thresh {
                    continue;
                }
                let feats = features.get_or_insert_with(|| {
                    (0..nv)
                        .map(|vi| {
                            if state.vert_alive[vi] {
                                state.classify_vertex(vi as u32).0
                            } else {
                                VertFeature::Interior
                            }
                        })
                        .collect()
                });
                if matches!(feats[a], VertFeature::Corner | VertFeature::Boundary)
                    && matches!(
                        feats[b],
                        VertFeature::Corner | VertFeature::Boundary
                    )
                {
                    let cap = (1.5 * len).clamp(l_min, target_l);
                    if cap < state.vert_target_len[a] {
                        state.vert_target_len[a] = cap;
                        any_capped = true;
                    }
                    if cap < state.vert_target_len[b] {
                        state.vert_target_len[b] = cap;
                        any_capped = true;
                    }
                }
            }
        }
        if any_capped {
            let grad_slope = 0.45_f64;
            for _ in 0..3 {
                for (ti, t) in state.tris.iter().enumerate() {
                    if !state.tri_alive[ti] {
                        continue;
                    }
                    for k in 0..3 {
                        let a = t[k] as usize;
                        let b = t[(k + 1) % 3] as usize;
                        if a >= b {
                            continue;
                        }
                        let la = state.vert_target_len[a];
                        let lb = state.vert_target_len[b];
                        if la == lb {
                            continue;
                        }
                        let len = dist3(
                            to_f64_point(state.verts[a]),
                            to_f64_point(state.verts[b]),
                        );
                        let cap_b = la + grad_slope * len;
                        if cap_b < lb {
                            state.vert_target_len[b] = cap_b;
                        }
                        let cap_a = lb + grad_slope * len;
                        if cap_a < la {
                            state.vert_target_len[a] = cap_a;
                        }
                    }
                }
            }
        }
        return;
    }

    // Batch-evaluate SDF gradients at all alive vertices.
    let mut alive_ids: Vec<usize> = Vec::with_capacity(nv);
    let mut pts: Vec<[f64; 3]> = Vec::with_capacity(nv);
    for vi in 0..nv {
        if state.vert_alive[vi] {
            alive_ids.push(vi);
            pts.push(to_f64_point(state.verts[vi]));
        }
    }
    let grads = oracle.eval_grads_batch(&pts);
    let mut unit_grads: Vec<Option<[f64; 3]>> = vec![None; nv];
    for (&vi, g_opt) in alive_ids.iter().zip(grads.into_iter()) {
        unit_grads[vi] = g_opt.and_then(|(_, g)| normalize3(g));
    }

    // Classify vertices once for curvature estimation.
    let mut features = vec![VertFeature::Interior; nv];
    let mut crease_nbs: Vec<Option<(u32, u32)>> = vec![None; nv];
    for &vi in &alive_ids {
        let (f, cn) = state.classify_vertex(vi as u32);
        features[vi] = f;
        crease_nbs[vi] = cn;
    }

    // Estimate maximum normal curvature kappa per vertex.
    let mut max_kappa = vec![0.0_f64; nv];

    // 1. Smooth surface curvature from analytical gradient variation across
    //    smooth interior edges.
    for (ti, t) in state.tris.iter().enumerate() {
        if !state.tri_alive[ti] {
            continue;
        }
        for k in 0..3 {
            let a = t[k] as usize;
            let b = t[(k + 1) % 3] as usize;
            if a >= b || state.is_crease(a as u32, b as u32) {
                continue;
            }
            if features[a] != VertFeature::Interior
                || features[b] != VertFeature::Interior
            {
                continue;
            }
            let (Some(ga), Some(gb)) = (unit_grads[a], unit_grads[b]) else {
                continue;
            };
            let len = dist3(
                to_f64_point(state.verts[a]),
                to_f64_point(state.verts[b]),
            );
            if len > 1e-8 {
                let d_n = norm3(sub3(gb, ga));
                // Guard against discontinuous gradient across a hidden sharp ridge.
                if d_n < 1.2 {
                    let kappa = d_n / len;
                    if kappa > max_kappa[a] {
                        max_kappa[a] = kappa;
                    }
                    if kappa > max_kappa[b] {
                        max_kappa[b] = kappa;
                    }
                }
            }
        }
    }

    // 2. 1D curve curvature along smooth crease polylines (e.g. cylinder rims,
    //    rounded pocket corners).
    for &vi in &alive_ids {
        if features[vi] != VertFeature::Crease {
            continue;
        }
        if let Some((a, b)) = crease_nbs[vi] {
            let pv = to_f64_point(state.verts[vi]);
            let pa = to_f64_point(state.verts[a as usize]);
            let pb = to_f64_point(state.verts[b as usize]);
            let la = dist3(pv, pa);
            let lb = dist3(pv, pb);
            if la > 1e-8 && lb > 1e-8 {
                let da = scale3(sub3(pa, pv), 1.0 / la);
                let db = scale3(sub3(pb, pv), 1.0 / lb);
                let turn = (-dot3(da, db)).clamp(-1.0, 1.0).acos();
                let kappa = turn / (0.5 * (la + lb));
                if kappa > max_kappa[vi] {
                    max_kappa[vi] = kappa;
                }
            }
        }
    }

    // Target angular resolution ~20 deg per edge -> guarantees smooth fillets
    // with dihedral <= 35 deg.
    let target_angle_rad = 20.0_f64.to_radians();
    for &vi in &alive_ids {
        let k = max_kappa[vi];
        let raw_l = if k > 1e-9 {
            (target_angle_rad / k).clamp(l_min, l_max)
        } else {
            l_max
        };
        state.vert_target_len[vi] = raw_l;
    }

    // Feature-proximity sizing: when two pinned Corner/Boundary vertices are
    // separated by a short fixed edge, cap their local target length so
    // Lipschitz grading smoothly refines adjacent triangles instead of forcing
    // a high-aspect triangle against the short fixed feature span.
    for (ti, t) in state.tris.iter().enumerate() {
        if !state.tri_alive[ti] {
            continue;
        }
        for k in 0..3 {
            let a = t[k] as usize;
            let b = t[(k + 1) % 3] as usize;
            if a >= b {
                continue;
            }
            if matches!(features[a], VertFeature::Corner | VertFeature::Boundary)
                && matches!(
                    features[b],
                    VertFeature::Corner | VertFeature::Boundary
                )
            {
                let len = dist3(
                    to_f64_point(state.verts[a]),
                    to_f64_point(state.verts[b]),
                );
                let cap = (1.5 * len).clamp(l_min, l_max);
                if cap < state.vert_target_len[a] {
                    state.vert_target_len[a] = cap;
                }
                if cap < state.vert_target_len[b] {
                    state.vert_target_len[b] = cap;
                }
            }
        }
    }

    // Lipschitz grading relaxation: L(v) <= L(u) + g * ||p_v - p_u|| ensures
    // smooth size transitions with high-quality triangles everywhere.
    let grad_slope = 0.35_f64;
    for _ in 0..5 {
        for (ti, t) in state.tris.iter().enumerate() {
            if !state.tri_alive[ti] {
                continue;
            }
            for k in 0..3 {
                let a = t[k] as usize;
                let b = t[(k + 1) % 3] as usize;
                if a >= b {
                    continue;
                }
                let len = dist3(
                    to_f64_point(state.verts[a]),
                    to_f64_point(state.verts[b]),
                );
                let la = state.vert_target_len[a];
                let lb = state.vert_target_len[b];
                let cap_a = lb + grad_slope * len;
                let cap_b = la + grad_slope * len;
                if cap_a < la {
                    state.vert_target_len[a] = cap_a.max(l_min);
                }
                if cap_b < lb {
                    state.vert_target_len[b] = cap_b.max(l_min);
                }
            }
        }
    }
}

// ============================================================================
// Op 1: Split Long Edges (> (4/3) * L)
// ============================================================================

fn split_long_edges<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    max_surf_dist: f64,
) -> Option<usize> {
    const SPLIT_RATIO: f64 = 4.0 / 3.0;
    let mut heap: BinaryHeap<SplitEntry> = BinaryHeap::new();
    let mut seen: HashSet<(u32, u32)> = HashSet::new();

    for (ti, t) in state.tris.iter().enumerate() {
        if !state.tri_alive[ti] {
            continue;
        }
        for k in 0..3 {
            let ek = edge_key(t[k], t[(k + 1) % 3]);
            if !seen.insert(ek) {
                continue;
            }
            let (u, v) = ek;
            let l_edge = 0.5
                * (state.vert_target_len[u as usize]
                    + state.vert_target_len[v as usize]);
            let len = dist3(
                to_f64_point(state.verts[u as usize]),
                to_f64_point(state.verts[v as usize]),
            );
            let ratio = len / l_edge.max(1e-9);
            if ratio > SPLIT_RATIO {
                heap.push(SplitEntry {
                    ratio: OrderedFloat(ratio),
                    u,
                    v,
                });
            }
        }
    }

    let max_splits = (state.alive_tris * 4).max(20_000);
    let mut splits = 0usize;
    let mut pops = 0usize;

    while let Some(entry) = heap.pop() {
        if splits >= max_splits {
            break;
        }
        pops += 1;
        if (pops & 255) == 0 && settings.cancel.is_cancelled() {
            return None;
        }
        let (u, v) = (entry.u, entry.v);
        if !state.vert_alive[u as usize] || !state.vert_alive[v as usize] {
            continue;
        }
        let Some((t0, t1, w0, w1)) = state.edge_triangles(u, v) else {
            continue;
        };
        let pu = state.verts[u as usize];
        let pv = state.verts[v as usize];
        let pw0 = state.verts[w0 as usize];
        let pw1 = state.verts[w1 as usize];
        let pu64 = to_f64_point(pu);
        let pv64 = to_f64_point(pv);
        let len = dist3(pu64, pv64);
        let l_edge = 0.5
            * (state.vert_target_len[u as usize]
                + state.vert_target_len[v as usize]);
        if len <= SPLIT_RATIO * l_edge {
            continue;
        }

        let Some((n0_old, _, _, _)) = tri_metrics(pu, pv, pw0) else {
            continue;
        };
        let Some((n1_old, _, _, _)) = tri_metrics(pv, pu, pw1) else {
            continue;
        };

        let is_crease = state.is_crease(u, v);
        let m0 = scale3(add3(pu64, pv64), 0.5);
        let old_end_err = oracle
            .surf_dist(pu64)
            .unwrap_or(0.0)
            .max(oracle.surf_dist(pv64).unwrap_or(0.0));
        let proj_err_cap = max_surf_dist.max(old_end_err + 1e-4);
        let projected = if is_crease {
            crease_edge_planes(state, u, v, t0, t1).and_then(
                |(n_a, s_a, n_b, s_b)| {
                    let d_ab = dot3(n_a, n_b);
                    let reach = if d_ab < -0.5 {
                        let sin_half = ((1.0 + d_ab).max(0.0) * 0.5).sqrt().max(0.03);
                        (max_surf_dist / sin_half).min(1.5 * len).max(max_surf_dist)
                    } else {
                        max_surf_dist
                    };
                    oracle
                        .project_to_crease(m0, n_a, s_a, n_b, s_b, len, reach)
                        .filter(|&q| {
                            oracle
                                .surf_dist(q)
                                .is_some_and(|sd| sd <= proj_err_cap)
                        })
                },
            )
        } else {
            oracle.project_to_surface(m0, max_surf_dist).or_else(|| {
                let chord_reach = max_surf_dist.max(0.35 * len);
                if chord_reach > max_surf_dist {
                    oracle
                        .project_to_surface(m0, chord_reach)
                        .filter(|&q| {
                            oracle
                                .surf_dist(q)
                                .is_some_and(|sd| sd <= proj_err_cap)
                        })
                } else {
                    None
                }
            })
        };

        // Try projected midpoint first, falling back to exact unprojected
        // midpoint (guaranteed coplanar with t0 and t1) only when `m0` itself
        // does not introduce a large off-surface chord spike.
        let mut try_pts: [Option<([f32; 3], bool)>; 2] = [None, None];
        let mut n_try = 0usize;
        if let Some(p_proj) = projected {
            let pf = to_f32_point(p_proj);
            try_pts[n_try] = Some((pf, true));
            n_try += 1;
        }
        let m0_f32 = to_f32_point(m0);
        let m0_ok = max_surf_dist <= 0.0
            || oracle
                .surf_dist(m0)
                .is_none_or(|sd| sd <= proj_err_cap.max(1.5 * max_surf_dist));
        if m0_ok && (n_try == 0 || try_pts[0].unwrap().0 != m0_f32) {
            try_pts[n_try] = Some((m0_f32, false));
        }

        let mut accepted_pos = None;
        let new_vid = state.verts.len() as u32;
        let ignore = [t0, t1];
        for (pm, is_proj) in try_pts.into_iter().flatten() {
            let tri_specs = [
                ([u, new_vid, w0], [pu, pm, pw0], n0_old),
                ([new_vid, v, w0], [pm, pv, pw0], n0_old),
                ([v, new_vid, w1], [pv, pm, pw1], n1_old),
                ([new_vid, u, w1], [pm, pu, pw1], n1_old),
            ];
            let mut cands = Vec::with_capacity(4);
            let mut cands_n = Vec::with_capacity(4);
            let mut ok = true;
            for &(verts, pts, n_old) in &tri_specs {
                if !is_nondegenerate_f32(pts[0], pts[1], pts[2]) {
                    ok = false;
                    break;
                }
                let Some((n_new, _, _, _)) = tri_metrics(pts[0], pts[1], pts[2])
                else {
                    ok = false;
                    break;
                };
                if dot3(n_old, n_new) < settings.min_normal_cos {
                    ok = false;
                    break;
                }
                let ct = CandidateTri::new(verts, pts);
                cands.push(ct);
                cands_n.push((ct, n_new));
            }
            if !ok {
                continue;
            }
            let extra_creases_buf = [edge_key(u, new_vid), edge_key(new_vid, v)];
            let extra_creases: &[(u32, u32)] =
                if is_crease { &extra_creases_buf } else { &[] };
            if is_proj
                && state.creates_smooth_fold(
                    &cands_n,
                    &ignore,
                    None,
                    extra_creases,
                )
            {
                continue;
            }
            if !state.check_candidates_sdf_aligned(oracle, &cands_n, 1e-3) {
                continue;
            }
            if !state.check_candidates_crossing_free(
                &cands,
                &ignore,
                None,
                Some((new_vid, pm)),
            ) {
                continue;
            }
            accepted_pos = Some(pm);
            break;
        }

        let Some(pm) = accepted_pos else {
            continue;
        };

        // Commit 1-to-2 split of `(u, v)`.
        let m = state.alloc_vertex(pm, l_edge);
        state.replace_tri(t0, [u, m, w0]);
        state.alloc_tri([m, v, w0]);
        state.replace_tri(t1, [v, m, w1]);
        state.alloc_tri([m, u, w1]);

        if is_crease {
            state.crease_edges.remove(&edge_key(u, v));
            state.crease_edges.insert(edge_key(u, m));
            state.crease_edges.insert(edge_key(m, v));
        }

        splits += 1;

        // Re-queue newly created halves if still longer than (4/3) * L.
        let pm64 = to_f64_point(pm);
        for (a, b, pa64, pb64) in [(u, m, pu64, pm64), (m, v, pm64, pv64)] {
            let sub_len = dist3(pa64, pb64);
            let sub_l = 0.5
                * (state.vert_target_len[a as usize]
                    + state.vert_target_len[b as usize]);
            if sub_len < 0.95 * len && sub_len > SPLIT_RATIO * sub_l {
                let (ea, eb) = edge_key(a, b);
                heap.push(SplitEntry {
                    ratio: OrderedFloat(sub_len / sub_l.max(1e-9)),
                    u: ea,
                    v: eb,
                });
            }
        }
    }

    Some(splits)
}

// ============================================================================
// Op 2: Collapse Short Edges (< (4/5) * L)
// ============================================================================

fn collapse_short_edges<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    max_surf_dist: f64,
) -> Option<usize> {
    const COLLAPSE_RATIO: f64 = 4.0 / 5.0;
    const MAX_LEN_RATIO: f64 = 4.0 / 3.0;
    let min_protect_angle = 15.0_f64.to_radians();

    // Collect candidate short edges (< (4/5) * L, plus the shortest edge of
    // any skinny triangle < 15 deg up to 0.92 * L) sorted shortest-relative first.
    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    let mut edges: Vec<(f64, u32, u32, bool)> = Vec::new();
    for (ti, t) in state.tris.iter().enumerate() {
        if !state.tri_alive[ti] {
            continue;
        }
        let pa = state.verts[t[0] as usize];
        let pb = state.verts[t[1] as usize];
        let pc = state.verts[t[2] as usize];
        let skinny_short_k = tri_metrics(pa, pb, pc)
            .filter(|&(_, _, _, ang)| ang < min_protect_angle)
            .map(|_| {
                let l0 = dist3(to_f64_point(pa), to_f64_point(pb));
                let l1 = dist3(to_f64_point(pb), to_f64_point(pc));
                let l2 = dist3(to_f64_point(pc), to_f64_point(pa));
                if l0 <= l1 && l0 <= l2 {
                    0usize
                } else if l1 <= l2 {
                    1usize
                } else {
                    2usize
                }
            });
        for k in 0..3 {
            let ek = edge_key(t[k], t[(k + 1) % 3]);
            let is_skinny_short = skinny_short_k == Some(k);
            let thresh = if is_skinny_short { 0.92 } else { COLLAPSE_RATIO };
            let (u, v) = ek;
            let l_edge = 0.5
                * (state.vert_target_len[u as usize]
                    + state.vert_target_len[v as usize]);
            let len = dist3(
                to_f64_point(state.verts[u as usize]),
                to_f64_point(state.verts[v as usize]),
            );
            let ratio = len / l_edge.max(1e-9);
            if ratio < thresh && seen.insert(ek) {
                edges.push((ratio, u, v, is_skinny_short));
            }
        }
    }
    edges.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut collapses = 0usize;
    let mut star_u_old: Vec<(u32, [f64; 3])> = Vec::with_capacity(32);
    let mut star_v_old: Vec<(u32, [f64; 3])> = Vec::with_capacity(32);
    let mut star_planes: Vec<([f64; 3], [f32; 3])> = Vec::with_capacity(64);
    let mut cand_tris: Vec<CandidateTri> = Vec::with_capacity(32);
    let mut cand_with_n: Vec<(CandidateTri, [f64; 3])> = Vec::with_capacity(32);
    let mut ignore_tris: Vec<u32> = Vec::with_capacity(64);

    for (idx, &(_, u, v, is_skinny_short)) in edges.iter().enumerate() {
        if (idx & 255) == 0 && settings.cancel.is_cancelled() {
            return None;
        }
        if state.alive_tris <= 4 {
            break;
        }
        if !state.vert_alive[u as usize] || !state.vert_alive[v as usize] {
            continue;
        }
        let pu = state.verts[u as usize];
        let pv = state.verts[v as usize];
        let pu64 = to_f64_point(pu);
        let pv64 = to_f64_point(pv);
        let len = dist3(pu64, pv64);
        let l_edge = 0.5
            * (state.vert_target_len[u as usize]
                + state.vert_target_len[v as usize]);
        let thresh = if is_skinny_short { 0.92 } else { COLLAPSE_RATIO };
        if len >= thresh * l_edge {
            continue;
        }

        let (fu, crease_nbs_u) = state.classify_vertex(u);
        let (fv, crease_nbs_v) = state.classify_vertex(v);
        let is_crease_edge = state.is_crease(u, v);
        let is_micro = len <= (0.05 * l_edge).min(0.25 * max_surf_dist.max(1e-6))
            && matches!(fu, VertFeature::Crease | VertFeature::Corner)
            && matches!(fv, VertFeature::Crease | VertFeature::Corner);
        // Also allow collapsing a non-crease bridge between two crease/corner
        // vertices (at most one pinned Corner) when BOTH incident triangles
        // are near-collinear zero-altitude slits (`< 2°` and altitude
        // `< 0.02 * min(len, l_edge)`), eliminating duplicate collinear crease
        // hairpins without touching real narrow lands or thin flanges.
        let is_collinear_slit = if !is_micro
            && !is_crease_edge
            && matches!(fu, VertFeature::Crease | VertFeature::Corner)
            && matches!(fv, VertFeature::Crease | VertFeature::Corner)
            && !(fu == VertFeature::Corner && fv == VertFeature::Corner)
        {
            let collinear_ang = 2.0_f64.to_radians();
            state.edge_triangles(u, v).is_some_and(|(et0, et1, _, _)| {
                [et0, et1].iter().all(|&ti| {
                    let t = state.tris[ti as usize];
                    let pa = state.verts[t[0] as usize];
                    let pb = state.verts[t[1] as usize];
                    let pc = state.verts[t[2] as usize];
                    tri_metrics(pa, pb, pc).is_some_and(|(_, area, _, ang)| {
                        let max_e = dist3(to_f64_point(pa), to_f64_point(pb))
                            .max(dist3(to_f64_point(pb), to_f64_point(pc)))
                            .max(dist3(to_f64_point(pc), to_f64_point(pa)));
                        let alt = if max_e > 0.0 {
                            2.0 * area / max_e
                        } else {
                            0.0
                        };
                        ang < collinear_ang && alt < 0.02 * len.min(l_edge)
                    })
                })
            })
        } else {
            false
        };

        // Enforce corner & crease topology rules:
        // - Never collapse two pinned corners/boundaries together (except
        //   sub-tolerance micro-sliver clusters).
        // - Never collapse a non-crease edge between two non-interior vertices
        //   (protects narrow lands / thin flanges between parallel creases,
        //   except zero-altitude collinear crease slits).
        if !is_micro && !is_collinear_slit {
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

        star_u_old.clear();
        star_v_old.clear();
        star_planes.clear();
        let mut min_ang_before_u = std::f64::consts::PI;
        let mut min_ang_before_v = std::f64::consts::PI;
        let mut min_ang_removed = std::f64::consts::PI;
        let mut ok_stars = true;
        for &ti in &state.star_u {
            let t = state.tris[ti as usize];
            let pa = state.verts[t[0] as usize];
            let pb = state.verts[t[1] as usize];
            let pc = state.verts[t[2] as usize];
            if let Some((n, _, _, ang)) = tri_metrics(pa, pb, pc) {
                if ti == t0 || ti == t1 {
                    min_ang_removed = min_ang_removed.min(ang);
                    if !is_collinear_slit {
                        star_planes.push((n, pa));
                    }
                } else {
                    star_planes.push((n, pa));
                    min_ang_before_u = min_ang_before_u.min(ang);
                    star_u_old.push((ti, n));
                }
            } else if ti != t0 && ti != t1 {
                ok_stars = false;
                break;
            }
        }
        if !ok_stars {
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
            if let Some((n, _, _, ang)) = tri_metrics(pa, pb, pc) {
                star_planes.push((n, pa));
                min_ang_before_v = min_ang_before_v.min(ang);
                star_v_old.push((ti, n));
            } else {
                ok_stars = false;
                break;
            }
        }
        if !ok_stars {
            continue;
        }

        // Candidate collapse targets `(p_new, mode)`.
        let mut targets: [Option<([f32; 3], u8)>; 3] = [None, None, None];
        if is_micro || is_collinear_slit {
            // Keep pinned Corner fixed when paired with a Crease vertex,
            // falling back to the Crease endpoint only for ultra-tiny
            // sub-0.001*L micro-edges where moving by nanometers is
            // geometrically exact.
            let ultra_micro = is_micro && len <= 0.01 * l_edge;
            if fu == VertFeature::Corner && fv != VertFeature::Corner {
                targets[0] = Some((pu, 0));
                if ultra_micro {
                    targets[1] = Some((pv, 1));
                }
            } else if fv == VertFeature::Corner && fu != VertFeature::Corner {
                targets[0] = Some((pv, 1));
                if ultra_micro {
                    targets[1] = Some((pu, 0));
                }
            } else {
                targets[0] = Some((pu, 0));
                targets[1] = Some((pv, 1));
            }
        } else if (!is_crease_edge && fu != VertFeature::Interior)
            || matches!(fu, VertFeature::Corner | VertFeature::Boundary)
        {
            targets[0] = Some((pu, 0));
        } else if (!is_crease_edge && fv != VertFeature::Interior)
            || matches!(fv, VertFeature::Corner | VertFeature::Boundary)
        {
            targets[0] = Some((pv, 1));
        } else {
            let mid = scale3(add3(pu64, pv64), 0.5);
            let proj = if is_crease_edge {
                crease_edge_planes(state, u, v, t0, t1).and_then(
                    |(n_a, s_a, n_b, s_b)| {
                        oracle.project_to_crease(
                            mid,
                            n_a,
                            s_a,
                            n_b,
                            s_b,
                            len,
                            max_surf_dist,
                        )
                    },
                )
            } else {
                oracle.project_to_surface(mid, max_surf_dist)
            };
            let mut k = 0;
            if let Some(p_proj) = proj {
                targets[k] = Some((to_f32_point(p_proj), 2));
                k += 1;
            }
            targets[k] = Some((pu, 0));
            targets[k + 1] = Some((pv, 1));
        }

        let old_sdf_err = oracle
            .surf_dist(pu64)
            .unwrap_or(0.0)
            .max(oracle.surf_dist(pv64).unwrap_or(0.0));
        let is_tiny_sliver = len < 0.25 * l_edge;
        let has_skinny_incident = min_ang_before_u
            .min(min_ang_before_v)
            .min(min_ang_removed)
            < min_protect_angle;
        let mut old_max_incident = len;
        if is_tiny_sliver || has_skinny_incident {
            for &nb in &state.nbrs_u {
                old_max_incident = old_max_incident
                    .max(dist3(pu64, to_f64_point(state.verts[nb as usize])));
            }
            for &nb in &state.nbrs_v {
                old_max_incident = old_max_incident
                    .max(dist3(pv64, to_f64_point(state.verts[nb as usize])));
            }
        }

        for (p_new, mode) in targets.into_iter().flatten() {
            let p_new64 = to_f64_point(p_new);

            // Botsch & Kobbelt max-edge-length guard: reject collapses that
            // would produce an edge longer than (4/3) * L (allowing ultra-short
            // slivers or skinny-triangle rescue collapses as long as they don't
            // lengthen beyond the existing incident max edge).
            let mut creates_long_edge = false;
            let l_u_new = 0.5
                * (state.vert_target_len[u as usize]
                    + state.vert_target_len[v as usize]);
            let cap_mult = if is_tiny_sliver { 1.45 } else { MAX_LEN_RATIO };
            for &nb in state.nbrs_u.iter().chain(state.nbrs_v.iter()) {
                let l_nb = 0.5 * (l_u_new + state.vert_target_len[nb as usize]);
                let new_len =
                    dist3(p_new64, to_f64_point(state.verts[nb as usize]));
                let lim = if is_tiny_sliver || has_skinny_incident {
                    (cap_mult * l_nb).max(old_max_incident * 1.02)
                } else {
                    cap_mult * l_nb
                };
                if new_len > lim {
                    creates_long_edge = true;
                    break;
                }
            }
            if creates_long_edge {
                continue;
            }

            // Crease polyline non-folding check.
            if is_crease_edge {
                let other_u =
                    crease_nbs_u.map(|(a, b)| if a == v { b } else { a });
                let other_v =
                    crease_nbs_v.map(|(a, b)| if a == u { b } else { a });
                if let (Some(ou), Some(ov)) = (other_u, other_v) {
                    if ou == ov {
                        continue;
                    }
                    let (Some(du), Some(dv)) = (
                        normalize3(sub3(
                            to_f64_point(state.verts[ou as usize]),
                            p_new64,
                        )),
                        normalize3(sub3(
                            to_f64_point(state.verts[ov as usize]),
                            p_new64,
                        )),
                    ) else {
                        continue;
                    };
                    if dot3(du, dv) > 0.0 {
                        continue;
                    }
                }
            }

            // Surface distance guard (both incident-plane distance and
            // analytical |f(p_new)| / |∇f(p_new)|).
            if max_surf_dist > 0.0 {
                let mut plane_ok = true;
                for &(n, pa) in &star_planes {
                    if dot3(n, sub3(p_new64, to_f64_point(pa))).abs()
                        > max_surf_dist
                    {
                        plane_ok = false;
                        break;
                    }
                }
                if !plane_ok {
                    continue;
                }
                if mode == 2 {
                    if let Some(sd) = oracle.surf_dist(p_new64) {
                        if sd > max_surf_dist.max(old_sdf_err + 1e-5) {
                            continue;
                        }
                    }
                }
            }

            cand_tris.clear();
            cand_with_n.clear();
            ignore_tris.clear();
            ignore_tris.push(t0);
            ignore_tris.push(t1);

            let check_u = mode != 0;
            let check_v = mode != 1;
            let mut geom_ok = true;
            let mut min_ang_after = std::f64::consts::PI;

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
                    let Some((n_new, _, _, ang_new)) = tri_metrics(na, nb, nc)
                    else {
                        return false;
                    };
                    let rot_cos = dot3(n_old, n_new);
                    if rot_cos < settings.min_normal_cos {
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
                    min_ang_after = min_ang_after.min(ang_new);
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

            let min_ang_before = match (check_u, check_v) {
                (true, true) => min_ang_before_u.min(min_ang_before_v),
                (true, false) => min_ang_before_u,
                (false, true) => min_ang_before_v,
                (false, false) => std::f64::consts::PI,
            }
            .min(min_ang_removed);
            if min_ang_after < min_protect_angle && min_ang_after < min_ang_before
            {
                continue;
            }

            let mut verified_creases: Vec<(u32, u32)> = Vec::new();
            let mut fold_fail = state.creates_smooth_fold(
                &cand_with_n,
                &ignore_tris,
                Some((v, u)),
                &[],
            );
            if fold_fail && (is_micro || is_collinear_slit) {
                // On acute knife-edges where an adjacent sharp edge wasn't yet
                // tagged in `crease_edges`, allow the collapse only if every
                // >95° edge separates two genuinely SDF-aligned CAD faces
                // (dot(n, ∇f) >= 0.78) and creates zero isolated folds.
                let mut cents: Vec<[f64; 3]> =
                    Vec::with_capacity(cand_with_n.len());
                for (c, _) in &cand_with_n {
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
                let cand_aligns: Vec<f64> = cand_with_n
                    .iter()
                    .zip(grads.into_iter())
                    .map(|((_, n), g_opt)| {
                        g_opt
                            .and_then(|(_, g)| normalize3(g))
                            .map_or(0.0, |ug| dot3(*n, ug))
                    })
                    .collect();
                verified_creases = super::heal::collect_verified_acute_creases(
                    state,
                    oracle,
                    &cand_with_n,
                    &cand_aligns,
                    &ignore_tris,
                    Some((v, u)),
                );
                let mut extra_acute = verified_creases.clone();
                if is_micro {
                    // For sub-tolerance micro-edge collapses on acute
                    // knife-edges (e.g. 0.00001 mm slivers along a 10° wedge),
                    // also whitelist any >95° edge that ALREADY existed at
                    // >95° before the collapse (untagged knife-edge). The
                    // `acute_deg < 2` isolated-fold check inside
                    // `creates_smooth_fold` remains strictly enforced.
                    let mut add_existing_acute =
                        |list: &[(u32, [f64; 3])]| {
                            for &(ti, n_old) in list {
                                let t = state.tris[ti as usize];
                                for k in 0..3 {
                                    let a = t[k];
                                    let b = t[(k + 1) % 3];
                                    let Some(ot) = state.find_opposite_tri(b, a)
                                    else {
                                        continue;
                                    };
                                    if ot == t0
                                        || ot == t1
                                        || !state.tri_alive[ot as usize]
                                    {
                                        continue;
                                    }
                                    let ot_t = state.tris[ot as usize];
                                    if let Some((n_opp, _, _, _)) = tri_metrics(
                                        state.verts[ot_t[0] as usize],
                                        state.verts[ot_t[1] as usize],
                                        state.verts[ot_t[2] as usize],
                                    ) {
                                        if dot3(n_old, n_opp) < state.fold_cos {
                                            let ma = if a == v { u } else { a };
                                            let mb = if b == v { u } else { b };
                                            let ek = edge_key(ma, mb);
                                            if !extra_acute.contains(&ek) {
                                                extra_acute.push(ek);
                                            }
                                        }
                                    }
                                }
                            }
                        };
                    if check_u {
                        add_existing_acute(&star_u_old);
                    }
                    if check_v {
                        add_existing_acute(&star_v_old);
                    }
                    // Also check the two new seam edges `(u, w0)` and `(u, w1)`
                    // created when the micro-sliver triangles `t0, t1` vanish:
                    // if the two triangles now meeting directly across `(u, w)`
                    // were on opposite faces of an acute knife-edge (>95°),
                    // whitelist `(u, w)` so `creates_smooth_fold` only rejects
                    // isolated folds (`acute_deg >= 2`).
                    for &w in &[_w0, _w1] {
                        let ta = state.find_opposite_tri(w, u);
                        let tb = state.find_opposite_tri(v, w);
                        let (ta, tb) = if ta.is_some_and(|x| x != t0 && x != t1)
                            && tb.is_some_and(|x| x != t0 && x != t1)
                        {
                            (ta, tb)
                        } else {
                            (
                                state.find_opposite_tri(u, w),
                                state.find_opposite_tri(w, v),
                            )
                        };
                        if let (Some(a_ti), Some(b_ti)) = (ta, tb) {
                            if a_ti != t0
                                && a_ti != t1
                                && b_ti != t0
                                && b_ti != t1
                                && state.tri_alive[a_ti as usize]
                                && state.tri_alive[b_ti as usize]
                            {
                                let ta_v = state.tris[a_ti as usize];
                                let tb_v = state.tris[b_ti as usize];
                                if let (
                                    Some((na, _, _, _)),
                                    Some((nb, _, _, _)),
                                ) = (
                                    tri_metrics(
                                        state.verts[ta_v[0] as usize],
                                        state.verts[ta_v[1] as usize],
                                        state.verts[ta_v[2] as usize],
                                    ),
                                    tri_metrics(
                                        state.verts[tb_v[0] as usize],
                                        state.verts[tb_v[1] as usize],
                                        state.verts[tb_v[2] as usize],
                                    ),
                                ) {
                                    if dot3(na, nb) < state.fold_cos {
                                        let ek = edge_key(u, w);
                                        if !extra_acute.contains(&ek) {
                                            extra_acute.push(ek);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if !extra_acute.is_empty() {
                    fold_fail = state.creates_smooth_fold(
                        &cand_with_n,
                        &ignore_tris,
                        Some((v, u)),
                        &extra_acute,
                    );
                }
            }
            if fold_fail {
                continue;
            }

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

            state.commit_collapse(u, v, t0, t1, p_new, mode);
            for ek in verified_creases {
                state.crease_edges.insert(ek);
            }
            collapses += 1;
            break;
        }
    }

    Some(collapses)
}

// ============================================================================
// Op 3: Flip Non-Crease Interior Edges (Valence -> 6 & Skinny-Angle Rescue)
// ============================================================================

fn flip_edges<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    max_surf_dist: f64,
) -> Option<usize> {
    let mut total_flips = 0usize;
    // Sub-pass 0: valence equalization toward 6 (preserving min angle).
    // Sub-pass 1: Delaunay quality rescue for skinny triangles (< 25 deg).
    for mode in [0u8, 1u8] {
        let mut seen: HashSet<(u32, u32)> = HashSet::new();
        let mut edges: Vec<(u32, u32)> = Vec::new();
        for (ti, t) in state.tris.iter().enumerate() {
            if !state.tri_alive[ti] {
                continue;
            }
            for k in 0..3 {
                let ek = edge_key(t[k], t[(k + 1) % 3]);
                if seen.insert(ek) && !state.is_crease(ek.0, ek.1) {
                    edges.push(ek);
                }
            }
        }

        let cos_crease = settings.crease_angle_deg.to_radians().cos();
        let cos_25 = 25.0_f64.to_radians().cos();
        let cos_35 = 35.0_f64.to_radians().cos();
        let deg25 = 25.0_f64.to_radians();
        let deg2 = 2.0_f64.to_radians();
        let deg3 = 3.0_f64.to_radians();

        for (idx, &(u, v)) in edges.iter().enumerate() {
            if (idx & 255) == 0 && settings.cancel.is_cancelled() {
                return None;
            }
            if !state.vert_alive[u as usize]
                || !state.vert_alive[v as usize]
                || state.is_crease(u, v)
            {
                continue;
            }
            let Some((t0, t1, w0, w1)) = state.edge_triangles(u, v) else {
                continue;
            };
            // Reject if opposite edge `(w0, w1)` already exists (would create
            // a non-manifold duplicate edge).
            if state.has_directed_halfedge(w0, w1)
                || state.has_directed_halfedge(w1, w0)
            {
                continue;
            }

            let pu = state.verts[u as usize];
            let pv = state.verts[v as usize];
            let pw0 = state.verts[w0 as usize];
            let pw1 = state.verts[w1 as usize];

            let (Some((n0, _, _, ang0)), Some((n1, _, _, ang1))) =
                (tri_metrics(pu, pv, pw0), tri_metrics(pv, pu, pw1))
            else {
                continue;
            };
            let min_ang_before = ang0.min(ang1);
            let old_dih_cos = dot3(n0, n1);
            let collinear_cap = mode == 1
                && min_ang_before < 2.0_f64.to_radians()
                && ang0.max(ang1) >= 10.0_f64.to_radians();
            // Never flip across a sharp dihedral even if untagged (except when
            // rescuing a near-collinear < 2° cap triangle whose noisy normal
            // disagrees with its healthy neighbor; the flipped pair is still
            // strictly checked against the healthy normal and analytical ∇f).
            if old_dih_cos < cos_crease && !collinear_cap {
                continue;
            }

            // Proposed flipped triangles preserving CCW orientation:
            //   t0 = (u, v, w0), t1 = (v, u, w1)
            //   -> t0' = (u, w1, w0), t1' = (v, w0, w1)
            if !is_nondegenerate_f32(pu, pw1, pw0)
                || !is_nondegenerate_f32(pv, pw0, pw1)
            {
                continue;
            }
            let (Some((n0p, _, _, ang0p)), Some((n1p, _, _, ang1p))) =
                (tri_metrics(pu, pw1, pw0), tri_metrics(pv, pw0, pw1))
            else {
                continue;
            };

            let min_ang_after = ang0p.min(ang1p);

            let target_val = |vid: u32| -> i32 {
                if state.vert_boundary[vid as usize] {
                    4
                } else {
                    6
                }
            };
            let du = state.vert_degree(u) as i32;
            let dv = state.vert_degree(v) as i32;
            let dw0 = state.vert_degree(w0) as i32;
            let dw1 = state.vert_degree(w1) as i32;
            // Never reduce a vertex below degree 3.
            if du <= 3 || dv <= 3 {
                continue;
            }
            let dev_before = (du - target_val(u)).abs()
                + (dv - target_val(v)).abs()
                + (dw0 - target_val(w0)).abs()
                + (dw1 - target_val(w1)).abs();
            let dev_after = (du - 1 - target_val(u)).abs()
                + (dv - 1 - target_val(v)).abs()
                + (dw0 + 1 - target_val(w0)).abs()
                + (dw1 + 1 - target_val(w1)).abs();

            let want_flip = if mode == 0 {
                (dev_after < dev_before
                    && min_ang_after >= min_ang_before.min(deg25))
                    || (dev_after == dev_before
                        && min_ang_after > min_ang_before + deg2)
            } else {
                let severe_sliver = min_ang_before < 10.0_f64.to_radians()
                    && min_ang_after > min_ang_before + 5.0_f64.to_radians();
                let max_dev_inc = if severe_sliver { 4 } else { 2 };
                min_ang_before < deg25
                    && min_ang_after > min_ang_before + deg3
                    && dev_after <= dev_before + max_dev_inc
            };
            if !want_flip {
                continue;
            }

            // Normal deviation guard (slightly more permissive for skinny
            // triangle rescue flips when min_angle improves substantially).
            let new_dih_cos = dot3(n0p, n1p);
            if collinear_cap {
                let n_ref = if ang0 >= ang1 { n0 } else { n1 };
                if dot3(n0p, n_ref) < cos_35
                    || dot3(n1p, n_ref) < cos_35
                    || new_dih_cos < cos_crease
                {
                    continue;
                }
            } else {
                let Some(n_avg) = normalize3(add3(n0, n1)) else {
                    continue;
                };
                let avg_cos_lim =
                    if mode == 1 && min_ang_before < 15.0_f64.to_radians() {
                        35.0_f64.to_radians().cos()
                    } else {
                        cos_25
                    };
                if dot3(n0p, n_avg) < avg_cos_lim
                    || dot3(n1p, n_avg) < avg_cos_lim
                {
                    continue;
                }
                let dih_lim =
                    if mode == 1 && min_ang_before < 15.0_f64.to_radians() {
                        40.0_f64.to_radians().cos()
                    } else {
                        cos_35
                    };
                if new_dih_cos < dih_lim.min(old_dih_cos - 0.02) {
                    continue;
                }
            }

            // Implicit surface distance check at the new diagonal midpoint.
            if max_surf_dist > 0.0 {
                let new_mid = scale3(
                    add3(to_f64_point(pw0), to_f64_point(pw1)),
                    0.5,
                );
                if let Some(sd_new) = oracle.surf_dist(new_mid) {
                    if sd_new > max_surf_dist {
                        let old_mid = scale3(
                            add3(to_f64_point(pu), to_f64_point(pv)),
                            0.5,
                        );
                        let sd_old = oracle.surf_dist(old_mid).unwrap_or(0.0);
                        if sd_new > sd_old {
                            continue;
                        }
                    }
                }
            }

            let c0 = CandidateTri::new([u, w1, w0], [pu, pw1, pw0]);
            let c1 = CandidateTri::new([v, pw0_id(w0), w1], [pv, pw0, pw1]);
            let cands = [c0, c1];
            let cands_n = [(c0, n0p), (c1, n1p)];
            let ignore = [t0, t1];
            if state.creates_smooth_fold(&cands_n, &ignore, None, &[]) {
                continue;
            }
            if !state.check_candidates_sdf_aligned(oracle, &cands_n, 1e-3) {
                continue;
            }
            if !state.check_candidates_crossing_free(&cands, &ignore, None, None)
            {
                continue;
            }

            state.replace_tri(t0, [u, w1, w0]);
            state.replace_tri(t1, [v, w0, w1]);
            state.vert_version[u as usize] =
                state.vert_version[u as usize].wrapping_add(1);
            state.vert_version[v as usize] =
                state.vert_version[v as usize].wrapping_add(1);
            total_flips += 1;
        }
    }

    Some(total_flips)
}

#[inline]
fn pw0_id(w0: u32) -> u32 {
    w0
}

// ============================================================================
// Op 4: Tangential Smoothing + Analytical Surface / 2-Plane Crease Projection
// ============================================================================

fn tangential_smooth<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    max_surf_dist: f64,
) -> Option<usize> {
    let nv = state.verts.len();
    let cos_smooth_normal = settings.min_normal_cos.max(35.0_f64.to_radians().cos());
    let protect_angle = 20.0_f64.to_radians();

    let mut moved = 0usize;
    let mut star: Vec<u32> = Vec::with_capacity(32);
    let mut star_old: Vec<(u32, [f64; 3], f64)> = Vec::with_capacity(32);
    let mut cands: Vec<CandidateTri> = Vec::with_capacity(32);
    let mut cands_n: Vec<(CandidateTri, [f64; 3])> = Vec::with_capacity(32);

    for vi in 0..nv {
        if (vi & 255) == 0 && settings.cancel.is_cancelled() {
            return None;
        }
        if !state.vert_alive[vi] {
            continue;
        }
        let v = vi as u32;
        let (feat, crease_nbs) = state.classify_vertex(v);
        if matches!(feat, VertFeature::Corner | VertFeature::Boundary) {
            continue;
        }

        // Gather star(v).
        star.clear();
        let mut c = state.vert_head[vi];
        while c != NONE {
            star.push(c / 3);
            c = state.corner_next[c as usize];
        }
        if star.is_empty() {
            continue;
        }

        let pv_f32 = state.verts[vi];
        let pv = to_f64_point(pv_f32);

        star_old.clear();
        let mut min_ang_before = std::f64::consts::PI;
        let mut area_sum = 0.0_f64;
        let mut centroid_sum = [0.0; 3];
        let mut normal_sum = [0.0; 3];
        let mut star_ok = true;
        for &ti in &star {
            let t = state.tris[ti as usize];
            let pa = state.verts[t[0] as usize];
            let pb = state.verts[t[1] as usize];
            let pc = state.verts[t[2] as usize];
            let Some((n, area, _, ang)) = tri_metrics(pa, pb, pc) else {
                star_ok = false;
                break;
            };
            star_old.push((ti, n, ang));
            min_ang_before = min_ang_before.min(ang);
            let tri_c = scale3(
                add3(
                    add3(to_f64_point(pa), to_f64_point(pb)),
                    to_f64_point(pc),
                ),
                1.0 / 3.0,
            );
            centroid_sum = add3(centroid_sum, scale3(tri_c, area));
            normal_sum = add3(normal_sum, scale3(n, area));
            area_sum += area;
        }
        if !star_ok || !(area_sum > 0.0) {
            continue;
        }

        match feat {
            VertFeature::Interior => {
                let q = scale3(centroid_sum, 1.0 / area_sum);
                let Some(n_v) = normalize3(normal_sum) else {
                    continue;
                };
                let d = sub3(q, pv);
                let d_tan = sub3(d, scale3(n_v, dot3(d, n_v)));
                if norm3(d_tan) <= 1e-7 {
                    continue;
                }

                let lambdas: &[f64] = if min_ang_before < 5.0_f64.to_radians() {
                    &[0.75_f64, 0.35, 0.15, 0.08]
                } else {
                    &[0.75_f64, 0.35]
                };
                for &lambda in lambdas {
                    let p_tan = add3(pv, scale3(d_tan, lambda));
                    let Some(p_proj) =
                        oracle.project_to_surface(p_tan, max_surf_dist)
                    else {
                        continue;
                    };
                    if max_surf_dist > 0.0 && dist3(p_proj, p_tan) > max_surf_dist
                    {
                        continue;
                    }
                    let p_new = to_f32_point(p_proj);
                    if p_new == pv_f32 {
                        continue;
                    }

                    if validate_and_commit_vertex_move(
                        state,
                        oracle,
                        v,
                        p_new,
                        &star,
                        &star_old,
                        min_ang_before,
                        protect_angle,
                        cos_smooth_normal,
                        &mut cands,
                        &mut cands_n,
                    ) {
                        moved += 1;
                        break;
                    }
                }
            }
            VertFeature::Crease => {
                let Some((a, b)) = crease_nbs else {
                    continue;
                };
                let pa = to_f64_point(state.verts[a as usize]);
                let pb = to_f64_point(state.verts[b as usize]);
                let Some(t_dir) = normalize3(sub3(pb, pa)) else {
                    continue;
                };
                let la = state.vert_target_len[a as usize];
                let lb = state.vert_target_len[b as usize];
                let w_a = la / (la + lb).max(1e-12);
                let target_pt = add3(pa, scale3(sub3(pb, pa), w_a));
                let d_tan = scale3(t_dir, dot3(sub3(target_pt, pv), t_dir));
                if norm3(d_tan) <= 1e-7 {
                    continue;
                }
                let Some((n_a, s_a, n_b, s_b)) =
                    state.crease_side_planes(v, a, b)
                else {
                    continue;
                };
                let avg_len = 0.5 * (dist3(pv, pa) + dist3(pv, pb));

                let d_ab = dot3(n_a, n_b);
                let crease_reach = if d_ab < -0.5 {
                    let sin_half = ((1.0 + d_ab).max(0.0) * 0.5).sqrt().max(0.03);
                    (max_surf_dist / sin_half)
                        .min(1.5 * avg_len)
                        .max(max_surf_dist)
                } else {
                    max_surf_dist
                };
                for &lambda in &[0.5_f64, 0.25] {
                    let p_slid = add3(pv, scale3(d_tan, lambda));
                    let Some(p_proj) = oracle.project_to_crease(
                        p_slid,
                        n_a,
                        s_a,
                        n_b,
                        s_b,
                        avg_len,
                        crease_reach,
                    ) else {
                        continue;
                    };
                    if max_surf_dist > 0.0
                        && dist3(p_proj, p_slid) > crease_reach
                    {
                        continue;
                    }
                    if d_ab < -0.5
                        && max_surf_dist > 0.0
                        && !oracle
                            .surf_dist(p_proj)
                            .is_some_and(|sd| sd <= max_surf_dist)
                    {
                        continue;
                    }
                    // Ensure crease polyline stays smooth (doesn't sharpen into
                    // a kink or fold back).
                    let (Some(da_new), Some(db_new)) = (
                        normalize3(sub3(pa, p_proj)),
                        normalize3(sub3(pb, p_proj)),
                    ) else {
                        continue;
                    };
                    if dot3(da_new, db_new) > state.corner_turn_cos {
                        continue;
                    }
                    let p_new = to_f32_point(p_proj);
                    if p_new == pv_f32 {
                        continue;
                    }

                    if validate_and_commit_vertex_move(
                        state,
                        oracle,
                        v,
                        p_new,
                        &star,
                        &star_old,
                        min_ang_before,
                        protect_angle,
                        cos_smooth_normal,
                        &mut cands,
                        &mut cands_n,
                    ) {
                        moved += 1;
                        break;
                    }
                }
            }
            VertFeature::Corner | VertFeature::Boundary => {}
        }
    }

    Some(moved)
}

#[allow(clippy::too_many_arguments)]
fn validate_and_commit_vertex_move<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    v: u32,
    p_new: [f32; 3],
    star: &[u32],
    star_old: &[(u32, [f64; 3], f64)],
    min_ang_before: f64,
    protect_angle: f64,
    cos_normal_min: f64,
    cands: &mut Vec<CandidateTri>,
    cands_n: &mut Vec<(CandidateTri, [f64; 3])>,
) -> bool {
    cands.clear();
    cands_n.clear();
    let mut min_ang_after = std::f64::consts::PI;
    let mut min_sliver_rot_cos = 1.0_f64;
    let sliver_thresh = 5.0_f64.to_radians();

    for &(ti, n_old, ang_old) in star_old {
        let t = state.tris[ti as usize];
        let na = if t[0] == v {
            p_new
        } else {
            state.verts[t[0] as usize]
        };
        let nb = if t[1] == v {
            p_new
        } else {
            state.verts[t[1] as usize]
        };
        let nc = if t[2] == v {
            p_new
        } else {
            state.verts[t[2] as usize]
        };
        if !is_nondegenerate_f32(na, nb, nc) {
            return false;
        }
        let Some((n_new, _, _, ang_new)) = tri_metrics(na, nb, nc) else {
            return false;
        };
        let rot_cos = dot3(n_old, n_new);
        if rot_cos < cos_normal_min {
            // Near-collinear slivers (< 5°) have numerically noisy normals;
            // allow larger rotation back onto the true CAD face when the
            // vertex move strictly improves the worst incident angle (still
            // gated by fold, analytical SDF alignment, and crossing guards).
            if ang_old < sliver_thresh && rot_cos >= 0.25 {
                min_sliver_rot_cos = min_sliver_rot_cos.min(rot_cos);
            } else {
                return false;
            }
        }
        min_ang_after = min_ang_after.min(ang_new);
        let ct = CandidateTri::new(t, [na, nb, nc]);
        cands.push(ct);
        cands_n.push((ct, n_new));
    }

    if min_ang_after < min_ang_before.min(protect_angle) {
        return false;
    }
    if min_sliver_rot_cos < cos_normal_min
        && !(min_ang_before < sliver_thresh
            && min_ang_after > min_ang_before + 2.0_f64.to_radians())
    {
        return false;
    }

    let mut fold_fail = state.creates_smooth_fold(cands_n, star, None, &[]);
    if fold_fail && min_ang_before < sliver_thresh {
        // When rescuing a < 5° sliver vertex whose star already borders an
        // untagged > 95° sharp edge, don't freeze the vertex on that
        // pre-existing acute edge; `creates_smooth_fold` still strictly
        // enforces `acute_deg < 2` (zero isolated folds).
        let mut extra_acute: Vec<(u32, u32)> = Vec::new();
        for &(ti, n_old, _) in star_old {
            let t = state.tris[ti as usize];
            for k in 0..3 {
                let a = t[k];
                let b = t[(k + 1) % 3];
                let Some(ot) = state.find_opposite_tri(b, a) else {
                    continue;
                };
                if !state.tri_alive[ot as usize] {
                    continue;
                }
                let ot_t = state.tris[ot as usize];
                if let Some((n_opp, _, _, _)) = tri_metrics(
                    state.verts[ot_t[0] as usize],
                    state.verts[ot_t[1] as usize],
                    state.verts[ot_t[2] as usize],
                ) {
                    if dot3(n_old, n_opp) < state.fold_cos {
                        let ek = edge_key(a, b);
                        if !extra_acute.contains(&ek) {
                            extra_acute.push(ek);
                        }
                    }
                }
            }
        }
        if !extra_acute.is_empty() {
            fold_fail =
                state.creates_smooth_fold(cands_n, star, None, &extra_acute);
        }
    }
    if fold_fail {
        return false;
    }

    if !state.check_candidates_sdf_aligned(oracle, cands_n, 1e-3) {
        return false;
    }

    if !state.check_candidates_crossing_free(cands, star, None, Some((v, p_new)))
    {
        return false;
    }

    // Commit vertex relocation and update BVH for star(v).
    state.verts[v as usize] = p_new;
    state.vert_version[v as usize] =
        state.vert_version[v as usize].wrapping_add(1);
    for &ti in star {
        let t = state.tris[ti as usize];
        let (lo, hi) = aabb_of_tri([
            state.verts[t[0] as usize],
            state.verts[t[1] as usize],
            state.verts[t[2] as usize],
        ]);
        state.bvh.update_tri(ti, lo, hi);
    }
    true
}

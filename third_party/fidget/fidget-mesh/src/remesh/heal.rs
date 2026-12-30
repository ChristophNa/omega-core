//! Stage 3 sharp-feature healing pre-pass: eliminates residual diagonal
//! bevel notches, chamfered 3-plane corner artifacts, and acute knife-edge
//! sawtooth combs before crease locking and isotropic remeshing.
//!
//! Every topological and geometric edit is strictly verified against:
//! - Exact 2-manifold link condition
//! - `f32` non-degeneracy
//! - Analytical implicit surface alignment (`n_tri · ∇f(centroid) > 0`)
//! - Smooth non-folding guard (`creates_smooth_fold`)
//! - Exact Shewchuk `orient3d` + `DynamicBvh` zero-crossing guard
//!
//! Real CAD chamfers and smooth fillets satisfy `f(centroid) ≈ 0` and
//! `n_tri · ∇f(centroid) ≈ 1` and are untouched.

use super::RemeshSettings;
use super::field::{
    ImplicitOracle, add3, cross3, dist3, dot3, norm3, normalize3, scale3, sub3,
};
use super::mesh_state::{
    CandidateTri, NONE, RemeshState, edge_key, to_f32_point, to_f64_point,
    tri_metrics,
};
use crate::predicates::{aabb_of_tri, is_nondegenerate_f32};
use fidget_core::{eval::Function, render::RenderHints};
use std::collections::HashSet;

/// Per-triangle analytical field audit: `(unit_sdf_grad, centroid,
/// align = dot(tri_normal, unit_sdf_grad), surf_err = |f(c)| / |∇f(c)|)`.
#[derive(Copy, Clone)]
struct TriAudit {
    ug: [f64; 3],
    cent: [f64; 3],
    align: f64,
    err: f64,
}

/// Returns `true` when triangle `ti` is a genuine off-plane bevel/sawtooth
/// artifact rather than an on-surface triangle on a curved CAD round/fillet:
/// either severely tilted (`> 45°` off `∇f(centroid)`), or tilted `> 20°`
/// while also cutting measurably off `f = 0` (`err > 0.004 * max_e`).
#[inline]
fn is_bevel_artifact(state: &RemeshState, ti: usize, a: TriAudit) -> bool {
    let cos45 = 45.0_f64.to_radians().cos();
    if a.align < cos45 {
        return true;
    }
    let cos20 = 20.0_f64.to_radians().cos();
    if a.align < cos20 {
        let t = state.tris[ti];
        let pa = to_f64_point(state.verts[t[0] as usize]);
        let pb = to_f64_point(state.verts[t[1] as usize]);
        let pc = to_f64_point(state.verts[t[2] as usize]);
        let max_e = dist3(pa, pb).max(dist3(pb, pc)).max(dist3(pc, pa));
        if max_e > 0.0 && a.err > 0.004 * max_e {
            return true;
        }
    }
    false
}
/// Returns the minimum interior angle (radians) of triangle `(a, b, c)`.
#[inline]
fn tri_min_angle_rad(pa: [f32; 3], pb: [f32; 3], pc: [f32; 3]) -> f64 {
    let a = to_f64_point(pa);
    let b = to_f64_point(pb);
    let c = to_f64_point(pc);
    let ab = sub3(b, a);
    let ac = sub3(c, a);
    let bc = sub3(c, b);
    let lab = norm3(ab);
    let lac = norm3(ac);
    let lbc = norm3(bc);
    if !(lab > 0.0 && lac > 0.0 && lbc > 0.0) {
        return 0.0;
    }
    let ca = (dot3(ab, ac) / (lab * lac)).clamp(-1.0, 1.0);
    let cb = (-dot3(ab, bc) / (lab * lbc)).clamp(-1.0, 1.0);
    let cc = (dot3(ac, bc) / (lac * lbc)).clamp(-1.0, 1.0);
    ca.max(cb).max(cc).acos()
}

/// Evaluates analytical `(n, ug, centroid, align, surf_err)` for every alive
/// triangle in a single batched oracle call.
fn audit_tri_alignment<F: Function + RenderHints + Clone>(
    state: &RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
) -> Vec<Option<TriAudit>> {
    let nt = state.tris.len();
    let mut out: Vec<Option<TriAudit>> = vec![None; nt];
    let mut ids: Vec<usize> = Vec::with_capacity(state.alive_tris);
    let mut cents: Vec<[f64; 3]> = Vec::with_capacity(state.alive_tris);
    let mut norms: Vec<[f64; 3]> = Vec::with_capacity(state.alive_tris);

    for (ti, t) in state.tris.iter().enumerate() {
        if !state.tri_alive[ti] {
            continue;
        }
        let pa = state.verts[t[0] as usize];
        let pb = state.verts[t[1] as usize];
        let pc = state.verts[t[2] as usize];
        let Some((n, _, _, _)) = tri_metrics(pa, pb, pc) else {
            continue;
        };
        let a = to_f64_point(pa);
        let b = to_f64_point(pb);
        let c = to_f64_point(pc);
        ids.push(ti);
        cents.push([
            (a[0] + b[0] + c[0]) / 3.0,
            (a[1] + b[1] + c[1]) / 3.0,
            (a[2] + b[2] + c[2]) / 3.0,
        ]);
        norms.push(n);
    }

    let grads = oracle.eval_grads_batch(&cents);
    for (((ti, c), n), g_opt) in
        ids.into_iter().zip(cents).zip(norms).zip(grads)
    {
        if let Some((fv, g)) = g_opt {
            let gn = norm3(g);
            if gn > 1e-6 && gn.is_finite() {
                let ug = scale3(g, 1.0 / gn);
                let align = dot3(n, ug);
                let err = fv.abs() / gn;
                out[ti] = Some(TriAudit {
                    ug,
                    cent: c,
                    align,
                    err,
                });
            }
        }
    }
    out
}

/// Re-audits a small set of modified triangles in-place after a vertex snap or
/// edge collapse so subsequent vertices/triangles in the same pass never read
/// stale alignment, centroid, or normal metadata.
fn refresh_tri_audits<F: Function + RenderHints + Clone>(
    state: &RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    info: &mut [Option<TriAudit>],
    tri_ids: &[u32],
) {
    let mut ids: Vec<usize> = Vec::with_capacity(tri_ids.len());
    let mut cents: Vec<[f64; 3]> = Vec::with_capacity(tri_ids.len());
    let mut norms: Vec<[f64; 3]> = Vec::with_capacity(tri_ids.len());

    for &ti_u32 in tri_ids {
        let ti = ti_u32 as usize;
        if ti >= info.len() {
            continue;
        }
        info[ti] = None;
        if !state.tri_alive[ti] {
            continue;
        }
        let t = state.tris[ti];
        let pa = state.verts[t[0] as usize];
        let pb = state.verts[t[1] as usize];
        let pc = state.verts[t[2] as usize];
        let Some((n, _, _, _)) = tri_metrics(pa, pb, pc) else {
            continue;
        };
        let a = to_f64_point(pa);
        let b = to_f64_point(pb);
        let c = to_f64_point(pc);
        ids.push(ti);
        cents.push([
            (a[0] + b[0] + c[0]) / 3.0,
            (a[1] + b[1] + c[1]) / 3.0,
            (a[2] + b[2] + c[2]) / 3.0,
        ]);
        norms.push(n);
    }

    if ids.is_empty() {
        return;
    }
    let grads = oracle.eval_grads_batch(&cents);
    for (((ti, c), n), g_opt) in
        ids.into_iter().zip(cents).zip(norms).zip(grads)
    {
        if let Some((fv, g)) = g_opt {
            let gn = norm3(g);
            if gn > 1e-6 && gn.is_finite() {
                let ug = scale3(g, 1.0 / gn);
                let align = dot3(n, ug);
                let err = fv.abs() / gn;
                info[ti] = Some(TriAudit {
                    ug,
                    cent: c,
                    align,
                    err,
                });
            }
        }
    }
}

/// Refreshes `info[ti]` for every alive triangle incident to vertex `v`.
fn refresh_vertex_star_audits<F: Function + RenderHints + Clone>(
    state: &RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    info: &mut [Option<TriAudit>],
    v: u32,
) {
    if !state.vert_alive[v as usize] {
        return;
    }
    let mut star: Vec<u32> = Vec::with_capacity(24);
    let mut c = state.vert_head[v as usize];
    while c != NONE {
        star.push(c / 3);
        c = state.corner_next[c as usize];
    }
    refresh_tri_audits(state, oracle, info, &star);
}

/// Runs the crossing-guarded sharp-feature healing pre-pass:
/// 1. Crease-aligning diagonal flips on off-plane pairs (H1)
/// 2. Exact 3-plane chamfered-corner recovery (H2)
/// 3. Off-plane notch / acute knife-edge projection onto exact 2-plane/3-plane
///    intersections + short off-plane bevel edge collapse (H3)
///
/// Returns `None` if cancelled, otherwise total healing edits applied.
pub(crate) fn heal_sharp_features<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    target_l: f64,
    max_rounds: usize,
    redetect_creases: bool,
) -> Option<usize> {
    if state.alive_tris <= 4 {
        return Some(0);
    }

    let mut total_edits = 0usize;

    for _round in 0..max_rounds {
        if settings.cancel.is_cancelled() {
            return None;
        }
        let mut round_edits = 0usize;

        let h1 = heal_bevel_flips(state, oracle, settings)?;
        let h2 = heal_chamfered_corners(state, oracle, settings, target_l)?;
        let h3a =
            project_off_plane_feature_vertices(state, oracle, settings, target_l)?;
        let h3b =
            collapse_off_plane_bevel_edges(state, oracle, settings, target_l)?;
        round_edits += h1 + h2 + h3a + h3b;

        total_edits += round_edits;
        if round_edits == 0 {
            break;
        }
    }

    // One final crease-aligning flip pass + exact 3-plane corner vertex snap.
    if !settings.cancel.is_cancelled() {
        if total_edits > 0 {
            total_edits += heal_bevel_flips(state, oracle, settings)?;
            if redetect_creases {
                state.detect_initial_creases(oracle, settings.crease_angle_deg);
            }
        }
        if redetect_creases || total_edits > 0 {
            total_edits +=
                snap_detected_corners(state, oracle, settings, target_l)?;
        }
    }

    Some(total_edits)
}

/// Collects candidate-candidate and candidate-neighbor edges that separate two
/// genuinely SDF-aligned CAD faces meeting at dihedral `> 95°` (e.g. an acute
/// 60°/30°/10°/5° wedge crease that was not yet tagged in `state.crease_edges`
/// because it previously bordered an off-plane bevel facet). Genuine folds fail
/// the `dot(n, ∇f) >= 0.78` check and are never whitelisted; isolated-fold
/// checks (`acute_deg >= 2`) remain strictly enforced on every edge.
pub(crate) fn collect_verified_acute_creases<F: Function + RenderHints + Clone>(
    state: &RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    cands_n: &[(CandidateTri, [f64; 3])],
    cand_aligns: &[f64],
    ignore_tris: &[u32],
    remap_v_to_u: Option<(u32, u32)>,
) -> Vec<(u32, u32)> {
    const MIN_FACE_ALIGN: f64 = 0.78;
    let mut sharp_edges: Vec<(u32, u32)> = Vec::new();

    // 1. Candidate-candidate pairs meeting at > 95° where both triangles align
    //    cleanly with their analytical SDF gradients.
    for i in 0..cands_n.len() {
        if cand_aligns[i] < MIN_FACE_ALIGN {
            continue;
        }
        let (ci, ni) = &cands_n[i];
        for j in (i + 1)..cands_n.len() {
            if cand_aligns[j] < MIN_FACE_ALIGN {
                continue;
            }
            let (cj, nj) = &cands_n[j];
            if dot3(*ni, *nj) < state.fold_cos {
                let mut sh = [NONE; 2];
                let mut sc = 0;
                for &va in &ci.verts {
                    if cj.verts.contains(&va) && sc < 2 {
                        sh[sc] = va;
                        sc += 1;
                    }
                }
                if sc == 2 {
                    sharp_edges.push(edge_key(sh[0], sh[1]));
                }
            }
        }
    }

    // 2. Candidate-to-surviving-neighbor edges meeting at > 95° where BOTH the
    //    candidate and the unmoved neighbor align cleanly with ∇f(centroid).
    let mut opp_checks: Vec<((u32, u32), [f64; 3], [f64; 3])> = Vec::new();
    for (idx, (c, n_cand)) in cands_n.iter().enumerate() {
        if cand_aligns[idx] < MIN_FACE_ALIGN {
            continue;
        }
        for k in 0..3 {
            let a = c.verts[k];
            let b = c.verts[(k + 1) % 3];
            let ek = edge_key(a, b);
            if state.crease_edges.contains(&ek) || sharp_edges.contains(&ek) {
                continue;
            }
            let mut opp_tri = state.find_opposite_tri(b, a);
            if opp_tri.is_none()
                || opp_tri.is_some_and(|t| ignore_tris.contains(&t))
            {
                if let Some((dv, ku)) = remap_v_to_u {
                    if a == ku {
                        opp_tri = state.find_opposite_tri(b, dv);
                    } else if b == ku {
                        opp_tri = state.find_opposite_tri(dv, a);
                    }
                }
            }
            let Some(ot) = opp_tri else {
                continue;
            };
            if ignore_tris.contains(&ot) || !state.tri_alive[ot as usize] {
                continue;
            }
            let t = state.tris[ot as usize];
            let pa = state.verts[t[0] as usize];
            let pb = state.verts[t[1] as usize];
            let pc = state.verts[t[2] as usize];
            if let Some((n_opp, _, _, _)) = tri_metrics(pa, pb, pc) {
                if dot3(*n_cand, n_opp) < state.fold_cos {
                    let cent = [
                        (pa[0] as f64 + pb[0] as f64 + pc[0] as f64) / 3.0,
                        (pa[1] as f64 + pb[1] as f64 + pc[1] as f64) / 3.0,
                        (pa[2] as f64 + pb[2] as f64 + pc[2] as f64) / 3.0,
                    ];
                    opp_checks.push((ek, n_opp, cent));
                }
            }
        }
    }
    if !opp_checks.is_empty() {
        let cents: Vec<[f64; 3]> = opp_checks.iter().map(|x| x.2).collect();
        let grads = oracle.eval_grads_batch(&cents);
        for ((ek, n_opp, _), g_opt) in opp_checks.into_iter().zip(grads) {
            if let Some(ug) = g_opt.and_then(|(_, g)| normalize3(g)) {
                if dot3(n_opp, ug) >= MIN_FACE_ALIGN {
                    sharp_edges.push(ek);
                }
            }
        }
    }

    sharp_edges
}

/// H1: Flips interior edges `(u, v)` whose incident pair includes an off-plane
/// triangle whenever flipping to `(w0, w1)` strictly improves analytical `∇f`
/// alignment and stays non-inverted, fold-free, and crossing-free.
fn heal_bevel_flips<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
) -> Option<usize> {
    let info = audit_tri_alignment(state, oracle);
    let cos_off = 20.0_f64.to_radians().cos();
    let cos_sharp_crease = 30.0_f64.to_radians().cos();

    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    let mut candidates: Vec<(u32, u32)> = Vec::new();
    for (ti, t) in state.tris.iter().enumerate() {
        if !state.tri_alive[ti] {
            continue;
        }
        let Some(a) = info[ti] else {
            continue;
        };
        if a.align >= cos_off {
            continue;
        }
        for k in 0..3 {
            let ek = edge_key(t[k], t[(k + 1) % 3]);
            if seen.insert(ek) {
                candidates.push(ek);
            }
        }
    }
    if candidates.is_empty() {
        return Some(0);
    }

    let mut flips = 0usize;
    for (idx, &(u, v)) in candidates.iter().enumerate() {
        if (idx & 255) == 0 && settings.cancel.is_cancelled() {
            return None;
        }
        if !state.vert_alive[u as usize] || !state.vert_alive[v as usize] {
            continue;
        }
        let Some((t0, t1, w0, w1)) = state.edge_triangles(u, v) else {
            continue;
        };
        if state.has_directed_halfedge(w0, w1)
            || state.has_directed_halfedge(w1, w0)
        {
            continue;
        }

        let pu = state.verts[u as usize];
        let pv = state.verts[v as usize];
        let pw0 = state.verts[w0 as usize];
        let pw1 = state.verts[w1 as usize];

        let (Some((n0, _, _, _)), Some((n1, _, _, _))) =
            (tri_metrics(pu, pv, pw0), tri_metrics(pv, pu, pw1))
        else {
            continue;
        };
        if !is_nondegenerate_f32(pu, pw1, pw0)
            || !is_nondegenerate_f32(pv, pw0, pw1)
        {
            continue;
        }
        let (Some((n0p, _, _, _)), Some((n1p, _, _, _))) =
            (tri_metrics(pu, pw1, pw0), tri_metrics(pv, pw0, pw1))
        else {
            continue;
        };
        let old_min_ang =
            tri_min_angle_rad(pu, pv, pw0).min(tri_min_angle_rad(pv, pu, pw1));
        let new_min_ang =
            tri_min_angle_rad(pu, pw1, pw0).min(tri_min_angle_rad(pv, pw0, pw1));
        if new_min_ang < 8.0_f64.to_radians() && new_min_ang < old_min_ang {
            continue;
        }

        let cent = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| -> [f64; 3] {
            [
                (a[0] as f64 + b[0] as f64 + c[0] as f64) / 3.0,
                (a[1] as f64 + b[1] as f64 + c[1] as f64) / 3.0,
                (a[2] as f64 + b[2] as f64 + c[2] as f64) / 3.0,
            ]
        };
        let mid_old = scale3(add3(to_f64_point(pu), to_f64_point(pv)), 0.5);
        let mid_new = scale3(add3(to_f64_point(pw0), to_f64_point(pw1)), 0.5);
        let pts = [
            cent(pu, pv, pw0),
            cent(pv, pu, pw1),
            cent(pu, pw1, pw0),
            cent(pv, pw0, pw1),
            mid_old,
            mid_new,
        ];
        let grads = oracle.eval_grads_batch(&pts);
        let eval_dot = |n: [f64; 3], g_opt: Option<(f64, [f64; 3])>| -> Option<(f64, [f64; 3])> {
            let (_, g) = g_opt?;
            let ug = normalize3(g)?;
            Some((dot3(n, ug), ug))
        };
        let (Some((d0, _)), Some((d1, _)), Some((d0p, ug0p)), Some((d1p, ug1p))) = (
            eval_dot(n0, grads[0]),
            eval_dot(n1, grads[1]),
            eval_dot(n0p, grads[2]),
            eval_dot(n1p, grads[3]),
        ) else {
            continue;
        };
        let min_old = d0.min(d1);
        let min_new = d0p.min(d1p);
        if min_old >= cos_off {
            continue;
        }
        // Only flip edges that genuinely resolve a sharp-crease bevel notch
        // (new pair straddles two distinct analytical CAD planes meeting at
        // >= 30 deg) or fix an SDF-inverted triangle. Smooth curved fillets
        // stay untouched.
        if min_old > 1e-3 && dot3(ug0p, ug1p) >= cos_sharp_crease {
            continue;
        }
        // Require strict positive alignment, substantial improvement, and
        // either near-on-plane recovery or large tilt reduction (leaving
        // smooth curved fillets untouched).
        if !(min_new > 0.05
            && min_new > min_old + 0.06
            && (min_new >= 18.0_f64.to_radians().cos()
                || min_new > min_old + 0.15))
        {
            continue;
        }
        // Verify new diagonal midpoint does not pull farther off f = 0.
        let err_of = |g_opt: Option<(f64, [f64; 3])>| -> f64 {
            g_opt
                .and_then(|(fv, g)| {
                    let gn = norm3(g);
                    (gn > 1e-6).then_some(fv.abs() / gn)
                })
                .unwrap_or(0.0)
        };
        let err_old = err_of(grads[4]);
        let err_new = err_of(grads[5]);
        if err_new > err_old + 1e-3 && err_new > 0.02 * dist3(to_f64_point(pw0), to_f64_point(pw1)) {
            continue;
        }

        let c0 = CandidateTri::new([u, w1, w0], [pu, pw1, pw0]);
        let c1 = CandidateTri::new([v, w0, w1], [pv, pw0, pw1]);
        let cands = [c0, c1];
        let cands_n = [(c0, n0p), (c1, n1p)];
        let ignore = [t0, t1];
        let mut sharp_edges = collect_verified_acute_creases(
            state,
            oracle,
            &cands_n,
            &[d0p, d1p],
            &ignore,
            None,
        );
        let new_diag_crease = if dot3(n0p, n1p)
            < settings.crease_angle_deg.to_radians().cos()
            && d0p >= 0.78
            && d1p >= 0.78
        {
            let ek = edge_key(w0, w1);
            if !sharp_edges.contains(&ek) {
                sharp_edges.push(ek);
            }
            Some(ek)
        } else {
            None
        };
        // Avoid degrading a mildly tilted (`<= 45°`, non-inverted) quad below
        // the 15° FEA angle floor; severe bevel notches (`> 45°`) and
        // SDF-inverted pairs retain the 8° floor so they always heal.
        if min_old >= 45.0_f64.to_radians().cos()
            && new_min_ang < 15.0_f64.to_radians()
            && new_min_ang < old_min_ang
        {
            continue;
        }
        if state.creates_smooth_fold(&cands_n, &ignore, None, &sharp_edges) {
            continue;
        }
        if !state.check_candidates_crossing_free(&cands, &ignore, None, None) {
            continue;
        }

        state.crease_edges.remove(&edge_key(u, v));
        if let Some(ek) = new_diag_crease {
            state.crease_edges.insert(ek);
        }
        state.replace_tri(t0, [u, w1, w0]);
        state.replace_tri(t1, [v, w0, w1]);
        state.vert_version[u as usize] =
            state.vert_version[u as usize].wrapping_add(1);
        state.vert_version[v as usize] =
            state.vert_version[v as usize].wrapping_add(1);
        flips += 1;
    }

    Some(flips)
}

/// H2: Detects discretization chamfer triangles cutting across 3-plane corners
/// (off-surface / off-normal triangles bordered by 3 linearly independent
/// on-surface CAD faces) and collapses them onto the exact 3-plane `f = 0`
/// intersection.
fn heal_chamfered_corners<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    target_l: f64,
) -> Option<usize> {
    let mut info = audit_tri_alignment(state, oracle);
    let cos_chamfer = 22.0_f64.to_radians().cos();
    let cos_good_face = 15.0_f64.to_radians().cos();
    let cos_sharp_pair = 35.0_f64.to_radians().cos();

    let mut healed = 0usize;
    let nt = state.tris.len();

    for ti in 0..nt {
        if (ti & 255) == 0 && settings.cancel.is_cancelled() {
            return None;
        }
        if !state.tri_alive[ti] {
            continue;
        }
        let Some(au) = info[ti] else {
            continue;
        };
        let c_ti = au.cent;
        let t = state.tris[ti];
        let pa = to_f64_point(state.verts[t[0] as usize]);
        let pb = to_f64_point(state.verts[t[1] as usize]);
        let pc = to_f64_point(state.verts[t[2] as usize]);
        let max_e = dist3(pa, pb).max(dist3(pb, pc)).max(dist3(pc, pa));
        if !(max_e > 0.0) {
            continue;
        }
        // Real CAD chamfers lie on f = 0 with dot(n_tri, ∇f) ≈ 1.0, and smooth
        // curved fillets lie on f ≈ 0 -> require BOTH off-normal AND off-surface
        // so H2 targets genuine 3-plane discretization chamfer artifacts only.
        let is_artifact = au.align < cos_chamfer && au.err > 0.005 * max_e;
        if !is_artifact {
            continue;
        }

        // Gather the 3 edge-opposite neighbor triangles across (t[0],t[1]),
        // (t[1],t[2]), (t[2],t[0]).
        let mut planes: [([f64; 3], [f64; 3], [f64; 3]); 3] =
            [([0.0; 3], [0.0; 3], [0.0; 3]); 3];
        let mut nbs_ok = true;
        for k in 0..3 {
            let ea = t[k];
            let eb = t[(k + 1) % 3];
            let Some(nb_ti) = state.find_opposite_tri(eb, ea) else {
                nbs_ok = false;
                break;
            };
            if !state.tri_alive[nb_ti as usize] {
                nbs_ok = false;
                break;
            }
            let Some(nb_a) = info[nb_ti as usize] else {
                nbs_ok = false;
                break;
            };
            if nb_a.align < cos_good_face
                || nb_a.err > 0.04 * max_e.max(target_l)
            {
                nbs_ok = false;
                break;
            }
            // In-face direction from triangle centroid into neighbor face.
            let dir = sub3(nb_a.cent, c_ti);
            let dir_tan = sub3(dir, scale3(nb_a.ug, dot3(dir, nb_a.ug)));
            let Some(s_dir) = normalize3(dir_tan) else {
                nbs_ok = false;
                break;
            };
            planes[k] = (nb_a.ug, nb_a.cent, s_dir);
        }
        if !nbs_ok {
            continue;
        }

        // Require all 3 analytical CAD faces to meet sharply pairwise (>= 35°
        // normal separation) and span R^3 (|det| >= 0.05 covers down to 5°
        // acute wedge corners where |det| = sin(5°) = 0.087). Smooth fillets
        // never satisfy pairwise >= 35° across a single triangle.
        if dot3(planes[0].0, planes[1].0) >= cos_sharp_pair
            || dot3(planes[1].0, planes[2].0) >= cos_sharp_pair
            || dot3(planes[2].0, planes[0].0) >= cos_sharp_pair
        {
            continue;
        }
        let det = dot3(planes[0].0, cross3(planes[1].0, planes[2].0)).abs();
        if det < 0.05 {
            continue;
        }

        // Max corner recovery reach scales with 1 / |det|^(1/3) bounded tightly
        // so acute 3-plane corners recover cleanly without shooting away.
        let probe_scale = max_e.max(0.25 * target_l);
        let max_reach = (3.0 * max_e).max(1.5 * target_l).min(8.0 * max_e.max(target_l));
        let Some(corner_pt) =
            oracle.project_to_corner(c_ti, planes, probe_scale, max_reach)
        else {
            continue;
        };
        let p_corner = to_f32_point(corner_pt);

        // Collapse the chamfer triangle `(t[0], t[1], t[2])` onto `p_corner`
        // in up to two strictly guarded edge collapses:
        //   1. Collapse `(u, v) = (t[0], t[1])` -> `u` at `p_corner` (kills `ti`
        //      and its opposite across `(t[0], t[1])`).
        //   2. Collapse `(u, w) = (t[0], t[2])` -> `u` fixed at `p_corner`.
        // Try all 3 starting edges if link condition or geometry prefers one.
        let mut did_first = false;
        let mut kept_u = NONE;
        let mut third_w = NONE;
        for start_k in 0..3 {
            let u = t[start_k];
            let v = t[(start_k + 1) % 3];
            let w = t[(start_k + 2) % 3];
            if try_guarded_collapse(
                state,
                oracle,
                u,
                v,
                p_corner,
                2,
                0.0,
                true,
            ) {
                did_first = true;
                kept_u = u;
                third_w = w;
                healed += 1;
                info[ti] = None;
                refresh_vertex_star_audits(state, oracle, &mut info, kept_u);
                break;
            }
        }
        if did_first && state.vert_alive[kept_u as usize] && state.vert_alive[third_w as usize] {
            if try_guarded_collapse(
                state,
                oracle,
                kept_u,
                third_w,
                p_corner,
                0,
                0.0,
                true,
            ) {
                healed += 1;
                refresh_vertex_star_audits(state, oracle, &mut info, kept_u);
            }
        }
    }

    Some(healed)
}

/// H3a: For vertices touching off-plane bevel or acute knife-edge triangles,
/// identifies the distinct analytical CAD planes meeting around the vertex's
/// 1-ring (or 2-ring) and snaps the vertex onto their exact 2-plane or 3-plane
/// analytical intersection whenever strictly non-inverted, fold-free, and
/// crossing-free.
fn project_off_plane_feature_vertices<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    target_l: f64,
) -> Option<usize> {
    let mut info = audit_tri_alignment(state, oracle);
    let cos_off = 20.0_f64.to_radians().cos();
    let cos_good = 15.0_f64.to_radians().cos();
    let cos_same_plane = 22.0_f64.to_radians().cos();
    let cos_sharp_pair = 35.0_f64.to_radians().cos();

    // Collect vertices incident to at least one off-plane triangle.
    let mut bad_verts: Vec<u32> = Vec::new();
    let mut seen_v: Vec<bool> = vec![false; state.verts.len()];
    for (ti, t) in state.tris.iter().enumerate() {
        if !state.tri_alive[ti] {
            continue;
        }
        let Some(a) = info[ti] else {
            continue;
        };
        if !is_bevel_artifact(state, ti, a) {
            continue;
        }
        for &v in t {
            if !seen_v[v as usize] && !state.vert_boundary[v as usize] {
                seen_v[v as usize] = true;
                bad_verts.push(v);
            }
        }
    }
    if bad_verts.is_empty() {
        return Some(0);
    }

    let mut moved = 0usize;
    let mut star: Vec<u32> = Vec::with_capacity(32);
    let mut ring2_tris: Vec<u32> = Vec::with_capacity(96);
    let mut nbs: Vec<u32> = Vec::with_capacity(32);
    let mut cands: Vec<CandidateTri> = Vec::with_capacity(32);
    let mut cands_n: Vec<(CandidateTri, [f64; 3])> = Vec::with_capacity(32);

    for (idx, &v) in bad_verts.iter().enumerate() {
        if (idx & 255) == 0 && settings.cancel.is_cancelled() {
            return None;
        }
        if !state.vert_alive[v as usize] {
            continue;
        }

        // Gather star(v) and measure current min alignment & local edge scale.
        star.clear();
        let mut c = state.vert_head[v as usize];
        while c != NONE {
            star.push(c / 3);
            c = state.corner_next[c as usize];
        }
        if star.is_empty() {
            continue;
        }

        let pv_f32 = state.verts[v as usize];
        let pv = to_f64_point(pv_f32);
        let mut min_align_before = 1.0_f64;
        let mut avg_align_before = 0.0_f64;
        let mut n_valid_before = 0usize;
        let mut local_scale = 0.0_f64;
        let mut star_old_angs: Vec<f64> = Vec::with_capacity(star.len());
        for &ti in &star {
            if let Some(a) = info[ti as usize] {
                min_align_before = min_align_before.min(a.align);
                avg_align_before += a.align;
                n_valid_before += 1;
            }
            let t = state.tris[ti as usize];
            star_old_angs.push(tri_min_angle_rad(
                state.verts[t[0] as usize],
                state.verts[t[1] as usize],
                state.verts[t[2] as usize],
            ));
            for &x in &t {
                if x != v {
                    local_scale = local_scale
                        .max(dist3(pv, to_f64_point(state.verts[x as usize])));
                }
            }
        }
        if n_valid_before == 0 || min_align_before >= cos_off {
            continue;
        }
        avg_align_before /= n_valid_before as f64;
        let probe_scale = local_scale.max(0.2 * target_l);

        // Cluster good on-surface CAD planes in star(v) (falling back to 2-ring
        // if star(v) is completely embedded in a serrated knife-edge band)
        // using analytical SDF unit gradients `ug`.
        ring2_tris.clear();
        ring2_tris.extend_from_slice(&star);
        let collect_clusters = |tris_list: &[u32]| -> Vec<([f64; 3], [f64; 3], [f64; 3], usize)> {
            // (unit_sdf_normal, mean_centroid, mean_s_dir, count)
            let mut clusters: Vec<([f64; 3], [f64; 3], usize)> = Vec::new();
            for &ti in tris_list {
                let Some(a) = info[ti as usize] else {
                    continue;
                };
                if a.align < cos_good {
                    continue;
                }
                let mut merged = false;
                for cl in &mut clusters {
                    if dot3(cl.0, a.ug) >= cos_same_plane {
                        let w = cl.2 as f64;
                        if let Some(nn) =
                            normalize3(add3(scale3(cl.0, w), a.ug))
                        {
                            cl.0 = nn;
                        }
                        cl.1 = scale3(add3(scale3(cl.1, w), a.cent), 1.0 / (w + 1.0));
                        cl.2 += 1;
                        merged = true;
                        break;
                    }
                }
                if !merged && clusters.len() < 4 {
                    clusters.push((a.ug, a.cent, 1));
                }
            }
            clusters.sort_by(|a, b| b.2.cmp(&a.2));
            clusters
                .into_iter()
                .filter_map(|(n, cent, cnt)| {
                    let dir = sub3(cent, pv);
                    let dtan = sub3(dir, scale3(n, dot3(dir, n)));
                    let s = normalize3(dtan)?;
                    Some((n, cent, s, cnt))
                })
                .collect()
        };

        let mut clusters = collect_clusters(&ring2_tris);
        let star_cluster_count = clusters.len();
        let off_in_star = star
            .iter()
            .filter(|&&ti| {
                info[ti as usize]
                    .is_some_and(|a| is_bevel_artifact(state, ti as usize, a))
            })
            .count();
        // Expand to 2-ring whenever < 3 distinct planes are visible in star(v)
        // (so multi-triangle corner chamfers still discover all 3 CAD planes),
        // and up to 3-ring when embedded in a multi-triangle off-plane band
        // (e.g. an acute knife-edge comb).
        let mut expanded_for_corner = false;
        if (clusters.len() < 3 && off_in_star >= 1)
            || (clusters.len() < 2 && off_in_star >= 2)
        {
            expanded_for_corner = star_cluster_count == 2;
            let max_extra_rings = if clusters.len() < 2 && off_in_star >= 2 {
                2
            } else {
                1
            };
            let mut frontier: Vec<u32> = vec![v];
            let mut visited_v: HashSet<u32> = HashSet::new();
            visited_v.insert(v);
            for _ring in 0..max_extra_rings {
                let mut next_frontier: Vec<u32> = Vec::new();
                for &fv in &frontier {
                    state.collect_neighbors(fv, &mut nbs);
                    for &nb in &nbs {
                        if !visited_v.insert(nb) {
                            continue;
                        }
                        next_frontier.push(nb);
                        let mut cn = state.vert_head[nb as usize];
                        while cn != NONE {
                            let ti = cn / 3;
                            if !ring2_tris.contains(&ti) {
                                ring2_tris.push(ti);
                            }
                            cn = state.corner_next[cn as usize];
                        }
                    }
                }
                clusters = collect_clusters(&ring2_tris);
                if clusters.len() >= 3 || next_frontier.is_empty() {
                    break;
                }
                frontier = next_frontier;
            }
        }
        if clusters.len() < 2 {
            continue;
        }

        // Compute target analytical intersection: 3-plane corner if 3 pairwise
        // sharp, linearly independent planes meet here; otherwise 2-plane
        // sharp crease (>= 35° separation, skipping smooth fillets).
        let mut target_pt: Option<[f64; 3]> = None;
        let mut used_expanded_corner = false;
        if clusters.len() >= 3 {
            // When the 3rd plane was only found via 2-ring expansion, require
            // a stricter pairwise separation (>= 50 deg) so curved fillets
            // bordering a 2-plane rim are not mistaken for a 3-plane corner.
            let cos_pair3 = if expanded_for_corner {
                50.0_f64.to_radians().cos()
            } else {
                cos_sharp_pair
            };
            let sharp3 = dot3(clusters[0].0, clusters[1].0) < cos_pair3
                && dot3(clusters[1].0, clusters[2].0) < cos_pair3
                && dot3(clusters[2].0, clusters[0].0) < cos_pair3;
            let det = dot3(
                clusters[0].0,
                cross3(clusters[1].0, clusters[2].0),
            )
            .abs();
            if sharp3 && det >= 0.05 {
                let planes = [
                    (clusters[0].0, clusters[0].1, clusters[0].2),
                    (clusters[1].0, clusters[1].1, clusters[1].2),
                    (clusters[2].0, clusters[2].1, clusters[2].2),
                ];
                let reach = (2.5 * probe_scale).max(1.5 * target_l);
                target_pt =
                    oracle.project_to_corner(pv, planes, probe_scale, reach);
                if target_pt.is_some() && expanded_for_corner {
                    used_expanded_corner = true;
                }
            }
        }
        if target_pt.is_none() {
            let (na, ca, sa, _) = clusters[0];
            let (nb, cb, sb, _) = clusters[1];
            let sin_ang = norm3(cross3(na, nb));
            // Only snap onto genuine sharp creases (>= 35° normal turn), never
            // across smooth curved fillets.
            if dot3(na, nb) >= cos_sharp_pair {
                continue;
            }
            // For acute knife-edges (dot < 0), perpendicular distance `d` maps
            // to bisector displacement `d / sin(theta/2)`. Allow reaching the
            // true knife-edge directly from on-surface face anchors `(ca, cb)`.
            let max_reach = if dot3(na, nb) < -0.5 {
                let sin_half = ((1.0 + dot3(na, nb)).max(0.0) * 0.5).sqrt().max(0.03);
                (0.45 * probe_scale / sin_half).min(2.0 * target_l).max(probe_scale)
            } else {
                (1.75 * probe_scale).max(target_l)
            };
            if sin_ang >= 0.03 {
                target_pt = oracle
                    .project_to_crease_from_anchors(
                        pv,
                        na,
                        ca,
                        sa,
                        nb,
                        cb,
                        sb,
                        probe_scale,
                        max_reach,
                    )
                    .or_else(|| {
                        oracle
                            .project_to_crease(
                                pv,
                                na,
                                sa,
                                nb,
                                sb,
                                probe_scale,
                                max_reach,
                            )
                            .filter(|&p_cr| {
                                oracle.surf_dist(p_cr).is_some_and(|sd| {
                                    sd <= (0.005 * probe_scale).max(1e-4)
                                })
                            })
                    });
            }
        }

        let Some(p_target) = target_pt else {
            continue;
        };
        if dist3(p_target, pv) <= 1e-6 {
            continue;
        }

        // Line search `alpha in [1.0, 0.5]` toward `p_target`, accepting the
        // first move that strictly improves alignment without pulling off
        // `f = 0` or creating collinear hairpin slivers, inversions, folds, or
        // crossings.
        let old_surf_err = oracle.surf_dist(pv).unwrap_or(0.0);
        let max_half_err = old_surf_err.max((0.02 * probe_scale).max(1e-3));
        let ang_cap = if used_expanded_corner && min_align_before > 0.0 {
            12.0_f64.to_radians()
        } else {
            3.0_f64.to_radians()
        };
        for &alpha in &[1.0_f64, 0.5] {
            let p_cand64 = add3(pv, scale3(sub3(p_target, pv), alpha));
            if alpha < 1.0
                && !oracle
                    .surf_dist(p_cand64)
                    .is_some_and(|sd| sd <= max_half_err)
            {
                continue;
            }
            let p_new = to_f32_point(p_cand64);
            if p_new == pv_f32 {
                continue;
            }
            cands.clear();
            cands_n.clear();
            let mut geom_ok = true;
            for (&ti, &ang_old) in star.iter().zip(star_old_angs.iter()) {
                let t = state.tris[ti as usize];
                let pa = if t[0] == v { p_new } else { state.verts[t[0] as usize] };
                let pb = if t[1] == v { p_new } else { state.verts[t[1] as usize] };
                let pc = if t[2] == v { p_new } else { state.verts[t[2] as usize] };
                if !is_nondegenerate_f32(pa, pb, pc) {
                    geom_ok = false;
                    break;
                }
                let Some((n_new, _, _, ang_new)) = tri_metrics(pa, pb, pc) else {
                    geom_ok = false;
                    break;
                };
                if ang_new < ang_cap.min(ang_old) {
                    geom_ok = false;
                    break;
                }
                // Never snap `v` into a hairpin/collinear triangle on top of
                // its opposite edge `(opp_a, opp_b)` (whether or not crease
                // tags have already been refreshed) or onto a near-coincident
                // neighbor vertex.
                let (opp_a, opp_b) = if t[0] == v {
                    (t[1], t[2])
                } else if t[1] == v {
                    (t[2], t[0])
                } else {
                    (t[0], t[1])
                };
                if (state.is_crease(opp_a, opp_b)
                    && ang_new < 12.0_f64.to_radians())
                    || (ang_new < 5.0_f64.to_radians() && ang_new < ang_old)
                {
                    geom_ok = false;
                    break;
                }
                let p_new64 = to_f64_point(p_new);
                let min_edge_floor = (1e-3 * target_l).max(1e-5);
                if dist3(p_new64, to_f64_point(state.verts[opp_a as usize]))
                    < min_edge_floor
                    || dist3(p_new64, to_f64_point(state.verts[opp_b as usize]))
                        < min_edge_floor
                {
                    geom_ok = false;
                    break;
                }
                let ct = CandidateTri::new(t, [pa, pb, pc]);
                cands.push(ct);
                cands_n.push((ct, n_new));
            }
            if !geom_ok {
                continue;
            }

            // Evaluate exact SDF alignment on every modified triangle in star(v).
            let mut cents: Vec<[f64; 3]> = Vec::with_capacity(cands_n.len());
            for (c, _) in &cands_n {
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
            let mut min_align_after = 1.0_f64;
            let mut avg_align_after = 0.0_f64;
            let mut cnt_after = 0usize;
            let mut sdf_ok = true;
            let mut cand_aligns: Vec<f64> = Vec::with_capacity(cands_n.len());
            for ((_, n_new), g_opt) in cands_n.iter().zip(grads.into_iter()) {
                let Some((_, g)) = g_opt else {
                    cand_aligns.push(0.0);
                    continue;
                };
                let Some(ug) = normalize3(g) else {
                    cand_aligns.push(0.0);
                    continue;
                };
                let al = dot3(*n_new, ug);
                if !(al > 1e-3) {
                    sdf_ok = false;
                    break;
                }
                cand_aligns.push(al);
                min_align_after = min_align_after.min(al);
                avg_align_after += al;
                cnt_after += 1;
            }
            if !sdf_ok || cnt_after == 0 {
                continue;
            }
            avg_align_after /= cnt_after as f64;
            let improved = (min_align_after > min_align_before + 0.02)
                || (min_align_after >= min_align_before - 0.01
                    && avg_align_after > avg_align_before + 0.02);
            if !improved {
                continue;
            }

            let sharp_edges = collect_verified_acute_creases(
                state,
                oracle,
                &cands_n,
                &cand_aligns,
                &star,
                None,
            );
            if state.creates_smooth_fold(&cands_n, &star, None, &sharp_edges) {
                continue;
            }
            if !state.check_candidates_crossing_free(
                &cands,
                &star,
                None,
                Some((v, p_new)),
            ) {
                continue;
            }

            // Commit vertex snap and refresh triangle audits in star(v) so
            // subsequent queued vertices never compare against stale metrics.
            state.verts[v as usize] = p_new;
            state.vert_version[v as usize] =
                state.vert_version[v as usize].wrapping_add(1);
            for &ti in &star {
                let t = state.tris[ti as usize];
                let (lo, hi) = aabb_of_tri([
                    state.verts[t[0] as usize],
                    state.verts[t[1] as usize],
                    state.verts[t[2] as usize],
                ]);
                state.bvh.update_tri(ti, lo, hi);
            }
            refresh_tri_audits(state, oracle, &mut info, &star);
            moved += 1;
            break;
        }
    }

    Some(moved)
}

/// H3b: Collapses short edges belonging to off-plane bevel / serrated comb
/// triangles onto whichever endpoint (or exact 2-plane crease projection)
/// eliminates the off-plane facet while strictly preserving non-inversion,
/// non-folding, and zero exact crossings.
fn collapse_off_plane_bevel_edges<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    target_l: f64,
) -> Option<usize> {
    let info = audit_tri_alignment(state, oracle);
    let cos_off = 20.0_f64.to_radians().cos();
    let cos_sharp_crease = 35.0_f64.to_radians().cos();
    let max_edge_len = 1.25 * target_l;

    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    let mut edges: Vec<(f64, u32, u32)> = Vec::new();
    for (ti, t) in state.tris.iter().enumerate() {
        if !state.tri_alive[ti] {
            continue;
        }
        let Some(a) = info[ti] else {
            continue;
        };
        if !is_bevel_artifact(state, ti, a) {
            continue;
        }
        // Only target off-plane triangles that are SDF-inverted, measurably
        // off-surface (`err > 0.015 * max_e`, e.g. multi-ring acute knife-edge
        // comb teeth), or border a sharp analytical crease (neighbor SDF
        // normals differ by >= 35 deg), leaving smooth curved fillets untouched.
        let tri_max_e = {
            let pa = to_f64_point(state.verts[t[0] as usize]);
            let pb = to_f64_point(state.verts[t[1] as usize]);
            let pc = to_f64_point(state.verts[t[2] as usize]);
            dist3(pa, pb).max(dist3(pb, pc)).max(dist3(pc, pa))
        };
        let off_surface_comb = tri_max_e > 0.0 && a.err > 0.015 * tri_max_e;
        if a.align > 1e-3 && !off_surface_comb {
            let mut nb_ugs: [[f64; 3]; 4] = [[0.0; 3]; 4];
            let mut n_ugs = 0usize;
            nb_ugs[n_ugs] = a.ug;
            n_ugs += 1;
            for k in 0..3 {
                if let Some(nb) = state.find_opposite_tri(t[(k + 1) % 3], t[k]) {
                    if let Some(na) = info[nb as usize] {
                        nb_ugs[n_ugs] = na.ug;
                        n_ugs += 1;
                    }
                }
            }
            let mut has_sharp_jump = false;
            for i in 0..n_ugs {
                for j in (i + 1)..n_ugs {
                    if dot3(nb_ugs[i], nb_ugs[j]) < cos_sharp_crease {
                        has_sharp_jump = true;
                        break;
                    }
                }
                if has_sharp_jump {
                    break;
                }
            }
            if !has_sharp_jump {
                continue;
            }
        }
        for k in 0..3 {
            let ek = edge_key(t[k], t[(k + 1) % 3]);
            if !seen.insert(ek) {
                continue;
            }
            let len = dist3(
                to_f64_point(state.verts[ek.0 as usize]),
                to_f64_point(state.verts[ek.1 as usize]),
            );
            if len <= max_edge_len {
                edges.push((len, ek.0, ek.1));
            }
        }
    }
    if edges.is_empty() {
        return Some(0);
    }
    edges.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut collapses = 0usize;
    for (idx, &(_, u, v)) in edges.iter().enumerate() {
        if (idx & 255) == 0 && settings.cancel.is_cancelled() {
            return None;
        }
        if state.alive_tris <= 4 {
            break;
        }
        if !state.vert_alive[u as usize] || !state.vert_alive[v as usize] {
            continue;
        }
        if state.vert_boundary[u as usize] || state.vert_boundary[v as usize] {
            continue;
        }
        let Some((t0, t1, _, _)) = state.edge_triangles(u, v) else {
            continue;
        };
        // Do not collapse verified on-plane CAD crease edges unless one of
        // the two incident triangles is actually SDF-inverted.
        let is_locked_crease = state.is_crease(u, v);
        // Re-verify at least one of the two incident triangles is still off-plane.
        let mut any_inverted = false;
        let is_still_off = [t0, t1].iter().any(|&ti| {
            let t = state.tris[ti as usize];
            let pa = state.verts[t[0] as usize];
            let pb = state.verts[t[1] as usize];
            let pc = state.verts[t[2] as usize];
            let Some((n, _, _, _)) = tri_metrics(pa, pb, pc) else {
                return false;
            };
            let cent = [
                (pa[0] as f64 + pb[0] as f64 + pc[0] as f64) / 3.0,
                (pa[1] as f64 + pb[1] as f64 + pc[1] as f64) / 3.0,
                (pa[2] as f64 + pb[2] as f64 + pc[2] as f64) / 3.0,
            ];
            oracle
                .eval_grad(cent)
                .and_then(|(_, g)| normalize3(g))
                .is_some_and(|ug| {
                    let al = dot3(n, ug);
                    if al <= 1e-3 {
                        any_inverted = true;
                    }
                    al < cos_off
                })
        });
        if !is_still_off || (is_locked_crease && !any_inverted) {
            continue;
        }

        // Respect verified CAD creases and corners unless repairing an
        // SDF-inverted triangle: never drag a verified crease/corner vertex
        // onto an interior vertex or collapse across two distinct creases.
        let fu = state.classify_vertex(u).0;
        let fv = state.classify_vertex(v).0;
        let u_feat = fu != super::mesh_state::VertFeature::Interior;
        let v_feat = fv != super::mesh_state::VertFeature::Interior;
        let pu = state.verts[u as usize];
        let pv = state.verts[v as usize];
        let mut attempts: [Option<([f32; 3], u8)>; 4] = [None; 4];
        if !any_inverted {
            match (u_feat, v_feat) {
                (true, true) => continue,
                (true, false) => attempts[0] = Some((pu, 0u8)),
                (false, true) => attempts[0] = Some((pv, 1u8)),
                (false, false) => {
                    let eu =
                        oracle.surf_dist(to_f64_point(pu)).unwrap_or(f64::INFINITY);
                    let ev =
                        oracle.surf_dist(to_f64_point(pv)).unwrap_or(f64::INFINITY);
                    if eu <= ev {
                        attempts[0] = Some((pu, 0u8));
                        attempts[1] = Some((pv, 1u8));
                    } else {
                        attempts[0] = Some((pv, 1u8));
                        attempts[1] = Some((pu, 0u8));
                    }
                }
            }
        } else {
            let pu64 = to_f64_point(pu);
            let pv64 = to_f64_point(pv);
            let eu = oracle.surf_dist(pu64).unwrap_or(f64::INFINITY);
            let ev = oracle.surf_dist(pv64).unwrap_or(f64::INFINITY);
            if eu <= ev {
                attempts[0] = Some((pu, 0u8));
                attempts[1] = Some((pv, 1u8));
            } else {
                attempts[0] = Some((pv, 1u8));
                attempts[1] = Some((pu, 0u8));
            }
            let mid = scale3(add3(pu64, pv64), 0.5);
            if let Some(pm) = oracle.project_to_surface(mid, 0.5 * target_l) {
                attempts[2] = Some((to_f32_point(pm), 2u8));
            }
            attempts[3] = Some((to_f32_point(mid), 2u8));
        }

        for (p_new, mode) in attempts.into_iter().flatten() {
            if try_guarded_collapse(
                state,
                oracle,
                u,
                v,
                p_new,
                mode,
                1.5 * target_l,
                any_inverted,
            ) {
                collapses += 1;
                break;
            }
        }
    }

    Some(collapses)
}

/// Validates and commits collapsing edge `(u, v)` onto `p_new` (with collapse
/// `mode` in `{0, 1, 2}`), strictly enforcing:
/// - Exact 2-manifold link condition
/// - Optional max incident edge-length cap (`max_edge > 0`)
/// - `f32` non-degeneracy
/// - Positive analytical SDF alignment on every surviving moved triangle
///   (and strict alignment improvement when `!allow_corner_snap`)
/// - Fold-free (`!creates_smooth_fold`, allowing genuine sharp creases)
/// - Exact Shewchuk `orient3d` + `DynamicBvh` zero-crossing guard
#[allow(clippy::too_many_arguments)]
fn try_guarded_collapse<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    u: u32,
    v: u32,
    p_new: [f32; 3],
    mode: u8,
    max_edge: f64,
    allow_corner_snap: bool,
) -> bool {
    if !state.vert_alive[u as usize] || !state.vert_alive[v as usize] {
        return false;
    }
    let Some((t0, t1, _, _)) = state.check_link_condition(u, v) else {
        return false;
    };

    let p_new64 = to_f64_point(p_new);
    if max_edge > 0.0 {
        for &nb in state.nbrs_u.iter().chain(state.nbrs_v.iter()) {
            if dist3(p_new64, to_f64_point(state.verts[nb as usize])) > max_edge
            {
                return false;
            }
        }
    }

    let check_u = mode != 0;
    let check_v = mode != 1;
    let mut ignore_tris: Vec<u32> = Vec::with_capacity(32);
    ignore_tris.push(t0);
    ignore_tris.push(t1);
    let mut cand_tris: Vec<CandidateTri> = Vec::with_capacity(32);
    let mut cand_with_n: Vec<(CandidateTri, [f64; 3])> = Vec::with_capacity(32);
    let mut old_cents: Vec<[f64; 3]> = Vec::with_capacity(32);
    let mut old_norms: Vec<[f64; 3]> = Vec::with_capacity(32);
    let ang_cap = 5.0_f64.to_radians();

    let mut gather = |star: &[u32]| -> bool {
        for &ti in star {
            if ti == t0 || ti == t1 {
                continue;
            }
            ignore_tris.push(ti);
            let t = state.tris[ti as usize];
            let oa = state.verts[t[0] as usize];
            let ob = state.verts[t[1] as usize];
            let oc = state.verts[t[2] as usize];
            let ang_old = tri_min_angle_rad(oa, ob, oc);
            if let Some((n_old, _, _, _)) = tri_metrics(oa, ob, oc) {
                old_norms.push(n_old);
                old_cents.push([
                    (oa[0] as f64 + ob[0] as f64 + oc[0] as f64) / 3.0,
                    (oa[1] as f64 + ob[1] as f64 + oc[1] as f64) / 3.0,
                    (oa[2] as f64 + ob[2] as f64 + oc[2] as f64) / 3.0,
                ]);
            }
            let nv0 = if t[0] == v { u } else { t[0] };
            let nv1 = if t[1] == v { u } else { t[1] };
            let nv2 = if t[2] == v { u } else { t[2] };
            let na = if t[0] == u || t[0] == v { p_new } else { oa };
            let nb = if t[1] == u || t[1] == v { p_new } else { ob };
            let nc = if t[2] == u || t[2] == v { p_new } else { oc };
            if !is_nondegenerate_f32(na, nb, nc) {
                return false;
            }
            let Some((n_new, _, _, ang_new)) = tri_metrics(na, nb, nc) else {
                return false;
            };
            // Always enforce a strict minimum-angle / non-collinearity floor
            // so even corner/inversion collapses cannot produce 0° needles.
            let min_ang_floor = if allow_corner_snap {
                3.0_f64.to_radians()
            } else {
                ang_cap
            };
            if ang_new < min_ang_floor.min(ang_old) {
                return false;
            }
            let ct = CandidateTri::new([nv0, nv1, nv2], [na, nb, nc]);
            cand_tris.push(ct);
            cand_with_n.push((ct, n_new));
        }
        true
    };

    if check_u && !gather(&state.star_u) {
        return false;
    }
    if check_v && !gather(&state.star_v) {
        return false;
    }
    if cand_with_n.is_empty() {
        return false;
    }

    // Verify every surviving modified triangle aligns positively with ∇f(centroid).
    let mut new_cents: Vec<[f64; 3]> = Vec::with_capacity(cand_with_n.len());
    for (c, _) in &cand_with_n {
        let a = to_f64_point(c.pts[0]);
        let b = to_f64_point(c.pts[1]);
        let d = to_f64_point(c.pts[2]);
        new_cents.push([
            (a[0] + b[0] + d[0]) / 3.0,
            (a[1] + b[1] + d[1]) / 3.0,
            (a[2] + b[2] + d[2]) / 3.0,
        ]);
    }
    let new_grads = oracle.eval_grads_batch(&new_cents);
    let mut min_new_align = 1.0_f64;
    let mut cand_aligns: Vec<f64> = Vec::with_capacity(cand_with_n.len());
    for ((_, n_new), g_opt) in cand_with_n.iter().zip(new_grads.into_iter()) {
        let Some((_, g)) = g_opt else {
            cand_aligns.push(0.0);
            continue;
        };
        let Some(ug) = normalize3(g) else {
            cand_aligns.push(0.0);
            continue;
        };
        let al = dot3(*n_new, ug);
        if !(al > 1e-3) {
            return false;
        }
        cand_aligns.push(al);
        min_new_align = min_new_align.min(al);
    }

    if !allow_corner_snap {
        // Ensure we don't degrade an already well-aligned triangle into a
        // severely off-plane bevel facet.
        let old_grads = oracle.eval_grads_batch(&old_cents);
        let mut min_old_align = 1.0_f64;
        for (n_old, g_opt) in old_norms.iter().zip(old_grads.into_iter()) {
            if let Some(ug) = g_opt.and_then(|(_, g)| normalize3(g)) {
                min_old_align = min_old_align.min(dot3(*n_old, ug));
            }
        }
        if min_new_align < min_old_align.min(0.94) - 0.03 {
            return false;
        }
    }

    let sharp_edges = collect_verified_acute_creases(
        state,
        oracle,
        &cand_with_n,
        &cand_aligns,
        &ignore_tris,
        Some((v, u)),
    );
    if state.creates_smooth_fold(
        &cand_with_n,
        &ignore_tris,
        Some((v, u)),
        &sharp_edges,
    ) {
        return false;
    }

    let moved_check = if mode == 2 { Some((u, p_new)) } else { None };
    if !state.check_candidates_crossing_free(
        &cand_tris,
        &ignore_tris,
        Some((v, u)),
        moved_check,
    ) {
        return false;
    }

    state.commit_collapse(u, v, t0, t1, p_new, mode);
    true
}

/// Snaps degree-`>= 3` sharp corner vertices whose incident on-surface faces
/// cluster into 3 linearly independent CAD planes onto their exact analytical
/// 3-plane intersection (`0.0000 mm` corner fidelity), guarded by exact
/// SDF alignment, non-folding, and Shewchuk `orient3d` crossings.
fn snap_detected_corners<F: Function + RenderHints + Clone>(
    state: &mut RemeshState,
    oracle: &mut ImplicitOracle<'_, F>,
    settings: &RemeshSettings,
    target_l: f64,
) -> Option<usize> {
    let mut info = audit_tri_alignment(state, oracle);
    let cos_good = 15.0_f64.to_radians().cos();
    let cos_same_plane = 22.0_f64.to_radians().cos();
    let cos_sharp_pair = 35.0_f64.to_radians().cos();

    let nv = state.verts.len();
    let mut moved = 0usize;
    let mut star: Vec<u32> = Vec::with_capacity(32);
    let mut cands: Vec<CandidateTri> = Vec::with_capacity(32);
    let mut cands_n: Vec<(CandidateTri, [f64; 3])> = Vec::with_capacity(32);

    for vi in 0..nv {
        if (vi & 255) == 0 && settings.cancel.is_cancelled() {
            return None;
        }
        if !state.vert_alive[vi] || state.vert_boundary[vi] {
            continue;
        }
        let v = vi as u32;
        if state.classify_vertex(v).0 != super::mesh_state::VertFeature::Corner {
            continue;
        }

        star.clear();
        let mut c = state.vert_head[vi];
        while c != NONE {
            star.push(c / 3);
            c = state.corner_next[c as usize];
        }
        if star.len() < 3 {
            continue;
        }

        let pv_f32 = state.verts[vi];
        let pv = to_f64_point(pv_f32);
        let mut local_scale = 0.0_f64;
        let mut star_old_angs: Vec<f64> = Vec::with_capacity(star.len());
        let mut clusters: Vec<([f64; 3], [f64; 3], usize)> = Vec::new();
        for &ti in &star {
            let t = state.tris[ti as usize];
            star_old_angs.push(tri_min_angle_rad(
                state.verts[t[0] as usize],
                state.verts[t[1] as usize],
                state.verts[t[2] as usize],
            ));
            for &x in &t {
                if x != v {
                    local_scale = local_scale
                        .max(dist3(pv, to_f64_point(state.verts[x as usize])));
                }
            }
            let Some(a) = info[ti as usize] else {
                continue;
            };
            if a.align < cos_good {
                continue;
            }
            let mut merged = false;
            for cl in &mut clusters {
                if dot3(cl.0, a.ug) >= cos_same_plane {
                    let w = cl.2 as f64;
                    if let Some(nn) = normalize3(add3(scale3(cl.0, w), a.ug)) {
                        cl.0 = nn;
                    }
                    cl.1 = scale3(add3(scale3(cl.1, w), a.cent), 1.0 / (w + 1.0));
                    cl.2 += 1;
                    merged = true;
                    break;
                }
            }
            if !merged && clusters.len() < 4 {
                clusters.push((a.ug, a.cent, 1));
            }
        }
        if clusters.len() < 3 {
            continue;
        }
        clusters.sort_by(|a, b| b.2.cmp(&a.2));
        if dot3(clusters[0].0, clusters[1].0) >= cos_sharp_pair
            || dot3(clusters[1].0, clusters[2].0) >= cos_sharp_pair
            || dot3(clusters[2].0, clusters[0].0) >= cos_sharp_pair
        {
            continue;
        }
        let det = dot3(clusters[0].0, cross3(clusters[1].0, clusters[2].0)).abs();
        if det < 0.05 {
            continue;
        }

        let mut planes = [([0.0; 3], [0.0; 3], [0.0; 3]); 3];
        let mut s_ok = true;
        for k in 0..3 {
            let (n, cent, _) = clusters[k];
            let dir = sub3(cent, pv);
            let dtan = sub3(dir, scale3(n, dot3(dir, n)));
            let Some(s) = normalize3(dtan) else {
                s_ok = false;
                break;
            };
            planes[k] = (n, cent, s);
        }
        if !s_ok {
            continue;
        }

        let probe_scale = local_scale.max(0.25 * target_l);
        let max_reach = (1.5 * probe_scale).max(0.75 * target_l);
        let Some(p_corner) =
            oracle.project_to_corner(pv, planes, probe_scale, max_reach)
        else {
            continue;
        };
        if dist3(p_corner, pv) <= 1e-5 {
            continue;
        }
        let p_new = to_f32_point(p_corner);
        if p_new == pv_f32 {
            continue;
        }

        let ang_cap = 3.0_f64.to_radians();
        cands.clear();
        cands_n.clear();
        let mut geom_ok = true;
        for (&ti, &ang_old) in star.iter().zip(star_old_angs.iter()) {
            let t = state.tris[ti as usize];
            let pa = if t[0] == v { p_new } else { state.verts[t[0] as usize] };
            let pb = if t[1] == v { p_new } else { state.verts[t[1] as usize] };
            let pc = if t[2] == v { p_new } else { state.verts[t[2] as usize] };
            if !is_nondegenerate_f32(pa, pb, pc) {
                geom_ok = false;
                break;
            }
            let Some((n_new, _, _, ang_new)) = tri_metrics(pa, pb, pc) else {
                geom_ok = false;
                break;
            };
            if ang_new < ang_cap.min(ang_old) {
                geom_ok = false;
                break;
            }
            let ct = CandidateTri::new(t, [pa, pb, pc]);
            cands.push(ct);
            cands_n.push((ct, n_new));
        }
        if !geom_ok {
            continue;
        }
        let mut cents: Vec<[f64; 3]> = Vec::with_capacity(cands_n.len());
        for (c, _) in &cands_n {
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
        let mut sdf_ok = true;
        let mut cand_aligns: Vec<f64> = Vec::with_capacity(cands_n.len());
        for ((_, n_new), g_opt) in cands_n.iter().zip(grads.into_iter()) {
            let Some(ug) = g_opt.and_then(|(_, g)| normalize3(g)) else {
                cand_aligns.push(0.0);
                continue;
            };
            let al = dot3(*n_new, ug);
            if !(al > 1e-3) {
                sdf_ok = false;
                break;
            }
            cand_aligns.push(al);
        }
        if !sdf_ok {
            continue;
        }
        let sharp_edges = collect_verified_acute_creases(
            state,
            oracle,
            &cands_n,
            &cand_aligns,
            &star,
            None,
        );
        if state.creates_smooth_fold(&cands_n, &star, None, &sharp_edges) {
            continue;
        }
        if !state.check_candidates_crossing_free(
            &cands,
            &star,
            None,
            Some((v, p_new)),
        ) {
            continue;
        }

        state.verts[vi] = p_new;
        state.vert_version[vi] = state.vert_version[vi].wrapping_add(1);
        for &ti in &star {
            let t = state.tris[ti as usize];
            let (lo, hi) = aabb_of_tri([
                state.verts[t[0] as usize],
                state.verts[t[1] as usize],
                state.verts[t[2] as usize],
            ]);
            state.bvh.update_tri(ti, lo, hi);
        }
        refresh_tri_audits(state, oracle, &mut info, &star);
        moved += 1;
    }

    Some(moved)
}

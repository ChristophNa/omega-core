//! Hybrid Dual Contouring + Ju & Udeshi (2006) cell-contained extraction and
//! exact-predicate intra-cell visibility-kernel vertex placement (Stage 2).
//!
//! ## Hybrid Topology Theorem
//!
//! Let `S` be the set of flagged octree leaves requiring strict cell
//! containment (equalized in depth across their 18-neighborhood), `F_split` be
//! the set of all grid faces incident to any cell in `S`, and `E_split` be the
//! set of all grid edges incident to any face in `F_split`:
//!
//! 1. **Clean edges (`e ∉ E_split`)** emit standard 2-triangle Dual Contouring
//!    quads `[v_0, v_1, v_2, v_3]` (or 1 triangle across 2:1 transitions).
//! 2. **Split edges (`e ∈ E_split`)** emit transition triangles
//!    `[p_e, v_i, v_{i+1}]` ONLY across incident faces `F_{i, i+1} ∉ F_split`.
//! 3. **Split faces (`F ∈ F_split`)** emit cell-contained triangles
//!    `[p(e_exit), v_C, p(e_enter)]` strictly inside each incident cell `C`
//!    (with consistent face-center disambiguation on saddle faces).
//!
//! Because flipping a face quad `[p_1, v_0, p_2, v_1]` from diagonal
//! `(v_0, v_1)` to `(p_1, p_2)` preserves all four outer boundary half-edges
//! identically, clean DC and cell-contained cells stitch together with **0
//! open edges, 0 non-manifold edges, and 0 flipped edges** by construction.
//! Every triangle owned by a cell `C ∈ S` lies 100% inside convex cell `C`,
//! making inter-cell crossings mathematically impossible.

use super::octree::{
    AdaptiveOctree, EdgeKey, FACE_CORNERS_CCW, FaceCenterKey, FieldEval,
    IsotropicTransform, LeafData, NodeKind, corners_to_local_edge,
    local_edge_corners, local_edge_point,
};
use crate::{
    Mesh,
    predicates::{
        find_crossing_pairs, is_nondegenerate_f32, norm_f32_key,
        normalize_zero_f32, tris_cross,
    },
};
use arrayvec::ArrayVec;
use fidget_core::{eval::Function, render::RenderHints};
use nalgebra::Vector3;
use std::collections::{HashMap, HashSet};

/// Cosine threshold for the isolated-fold dihedral check (`cos(95°)`).
const FOLD_DIHEDRAL_COS: f64 = -0.087_155_742_747_658_17;

/// Cosine threshold for smooth-region triangle normal tilt off `∇f(centroid)`
/// (`cos(60°) = 0.5`).
const SMOOTH_TILT_COS: f64 = 0.5;

/// Cosine threshold for surrounding gradient consistency (`cos(40°)`). A
/// triangle with `n_tri · unit_grad(centroid) < 0.5` is only flagged as a
/// smooth-region dent when its 3 vertex gradients and edge-adjacent neighbor
/// centroid gradients all agree with `∇f(centroid)` within `40°` (excluding
/// genuine sharp CAD creases such as 90° rims or 45° chamfers).
const SMOOTH_GRAD_CONSIST_COS: f64 = 0.766_044_443_118_978;

/// Cosine threshold for classifying a sheet/cell as smooth (`cos(48°)`),
/// shared across smooth-tilt detection (`find_sdf_normal_defects`) and both
/// Stage 2 resolvers (`solve_cell_visibility_vertices` and
/// `optimize_flagged_cells_for_folds`), matching `octree.rs`'s curved-round
/// threshold so every smooth-tilted cell is consistently optimized as smooth.
const SMOOTH_SHEET_NORMAL_COS: f64 = 0.669_130_606_228_894_8;

/// Maximum boundary vertices per sheet loop inside a cell (up to 12 edge
/// crossings plus up to 6 demand-split 2D face vertices).
pub(crate) type CellLoopPts = ArrayVec<[f32; 3], 24>;

/// Result of one hybrid extraction pass, carrying per-triangle cell provenance
/// and exact audit diagnostics.
pub(crate) struct ExtractionPass {
    pub(crate) mesh: Mesh,
    /// Octree leaf node IDs owning each triangle (1 for cell-contained, 2 for
    /// transition, up to 4 for clean DC quads).
    pub(crate) tri_owners: Vec<ArrayVec<usize, 4>>,
    /// For cell-contained Rule 3 triangles, the `FaceCenterKey` of the split
    /// face `F` that generated the triangle (`None` for Rule 1/2 triangles).
    pub(crate) tri_face_key: Vec<Option<FaceCenterKey>>,
    /// Exact crossing triangle index pairs `(a, b)` from Shewchuk `orient3d`.
    pub(crate) crossings: Vec<(usize, usize)>,
    /// Indices of triangles that are degenerate/collapsed in `f32`.
    pub(crate) collapsed_tris: Vec<usize>,
    /// Indices of triangles touching any non-manifold, open, or flipped edge.
    pub(crate) bad_topo_tris: Vec<usize>,
    /// Indices of folded or SDF-normal-inverted triangles (non-convex clean
    /// quads, isolated `>95°` folds vs `>=2` edge neighbors, or
    /// `n_tri · ∇f(centroid) <= 0`).
    pub(crate) folded_tris: Vec<usize>,
}

/// Computes oriented face segments `(e_exit, e_enter)` on face `f in 0..6` of
/// a leaf cell, matching [`AdaptiveOctree::build_leaf_data`] identically.
pub(crate) fn face_segments(
    octree: &AdaptiveOctree,
    depth: u8,
    coord: [u32; 3],
    mask: u8,
    face: usize,
) -> ArrayVec<(u8, u8), 2> {
    let mut out = ArrayVec::new();
    let fc = FACE_CORNERS_CCW[face];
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
        let kn = (k + 1) & 3;
        if s[k] && !s[kn] {
            exits.push(k);
        } else if !s[k] && s[kn] {
            enters.push(k);
        }
    }
    match exits.len() {
        0 => {}
        1 => {
            out.push((fe[exits[0]], fe[enters[0]]));
        }
        2 => {
            let fkey = octree.face_center_key(depth, coord, face);
            let center_in = *octree.face_centers.get(&fkey).unwrap();
            for &ek in &exits {
                let target = if center_in { (ek + 1) & 3 } else { (ek + 3) & 3 };
                out.push((fe[ek], fe[target]));
            }
        }
        _ => unreachable!(),
    }
    out
}

/// Computes a canonical 2D on-surface vertex `p_F` strictly inside a non-saddle
/// split face `F ∈ split_faces_2d` (invoked only on demand when a flagged cell
/// still has an unresolved fold or SDF-inversion on face `F`).
///
/// First tries the exact 2D sharp-crease intersection of the two edge crossing
/// tangent lines on `F`; if that falls outside `[2e-3, 1-2e-3]^2` or off `f=0`,
/// falls back to 2D damped Newton projection of the chord midpoint onto `f = 0`
/// restricted to face `F`. Canonical edge ordering guarantees both cells sharing
/// face `F` receive the bit-for-bit identical `f32` vertex.
fn compute_demand_face_vertex<F: Function + RenderHints + Clone>(
    octree: &AdaptiveOctree,
    fkey: FaceCenterKey,
    ek_a: EdgeKey,
    ek_b: EdgeKey,
    allow_midpoint_fallback: bool,
    feval: &mut FieldEval<'_, F>,
) -> Option<[f32; 3]> {
    let (e0, e1) = if ek_a <= ek_b {
        (ek_a, ek_b)
    } else {
        (ek_b, ek_a)
    };
    let ec0 = octree.edges.get(&e0)?;
    let ec1 = octree.edges.get(&e1)?;

    let axis = fkey.axis as usize;
    let u = (axis + 1) % 3;
    let v = (axis + 2) % 3;
    let origin = fkey.origin.unpack();
    let step = (1u64 << (octree.d_grid - fkey.depth)) as f64;
    let shift = octree.d_grid - fkey.depth;
    let inv = 1.0 / ((1u64 << fkey.depth) as f64);
    let canon_h = 2.0 / ((1u64 << fkey.depth) as f64);

    let edge_uv = |ek: EdgeKey, t: f64| -> [f64; 2] {
        let g = ek.start.unpack();
        let mut p = [
            (g[0] as f64 - origin[0] as f64) / step,
            (g[1] as f64 - origin[1] as f64) / step,
            (g[2] as f64 - origin[2] as f64) / step,
        ];
        p[ek.axis as usize] += t;
        [p[u], p[v]]
    };

    let uv_to_norm = |us: f64, vs: f64| -> [f64; 3] {
        let mut np = [
            (origin[0] >> shift) as f64 * inv,
            (origin[1] >> shift) as f64 * inv,
            (origin[2] >> shift) as f64 * inv,
        ];
        np[u] += us * inv;
        np[v] += vs * inv;
        np
    };

    let p0 = edge_uv(e0, ec0.t);
    let p1 = edge_uv(e1, ec1.t);
    let n0 = [ec0.normal[u], ec0.normal[v]];
    let n1 = [ec1.normal[u], ec1.normal[v]];
    let l0 = (n0[0] * n0[0] + n0[1] * n0[1]).sqrt();
    let l1 = (n1[0] * n1[0] + n1[1] * n1[1]).sqrt();

    let mut chosen: Option<[f64; 2]> = None;

    // 1. Exact 2D tangent intersection on face F (sharp crease).
    if l0 > 1e-6 && l1 > 1e-6 {
        let det = n0[0] * n1[1] - n0[1] * n1[0];
        if det.abs() > 1e-3 * l0 * l1 {
            let rhs0 = n0[0] * p0[0] + n0[1] * p0[1];
            let rhs1 = n1[0] * p1[0] + n1[1] * p1[1];
            let us = (rhs0 * n1[1] - n0[1] * rhs1) / det;
            let vs = (n0[0] * rhs1 - rhs0 * n1[0]) / det;
            if us.is_finite()
                && vs.is_finite()
                && us > 1e-4
                && us < 1.0 - 1e-4
                && vs > 1e-4
                && vs < 1.0 - 1e-4
            {
                let np = uv_to_norm(us, vs);
                let c = IsotropicTransform::norm_to_canon(np);
                let g = feval.eval_grads(
                    &[c[0] as f32],
                    &[c[1] as f32],
                    &[c[2] as f32],
                )[0];
                let gn = ((g.dx as f64).powi(2)
                    + (g.dy as f64).powi(2)
                    + (g.dz as f64).powi(2))
                .sqrt();
                let max_err = if allow_midpoint_fallback { 0.05 } else { 0.002 };
                if g.v.is_finite()
                    && gn.is_finite()
                    && gn > 1e-12
                    && (g.v as f64).abs() / (gn * canon_h) < max_err
                {
                    chosen = Some([us, vs]);
                }
            }
        }
    }

    // 2. Fallback: 2D damped Newton projection of chord midpoint onto f = 0.
    if chosen.is_none() && allow_midpoint_fallback {
        let mut cur = [
            (0.5 * (p0[0] + p1[0])).clamp(1e-4, 1.0 - 1e-4),
            (0.5 * (p0[1] + p1[1])).clamp(1e-4, 1.0 - 1e-4),
        ];
        let np0 = uv_to_norm(cur[0], cur[1]);
        let c0 = IsotropicTransform::norm_to_canon(np0);
        let g0 = feval.eval_grads(
            &[c0[0] as f32],
            &[c0[1] as f32],
            &[c0[2] as f32],
        )[0];
        let mut cur_f = g0.v as f64;
        let mut cur_g = [g0.dx as f64, g0.dy as f64, g0.dz as f64];
        let mut damp = 1.0;
        for _ in 0..4 {
            let gu = cur_g[u];
            let gv = cur_g[v];
            let gn2 = gu * gu + gv * gv;
            if !cur_f.is_finite() || !(gn2 > 1e-24) {
                break;
            }
            let scale = -damp * cur_f / (gn2 * canon_h);
            let mut du = gu * scale;
            let mut dv = gv * scale;
            let dn = (du * du + dv * dv).sqrt();
            if !(dn > 1e-6) {
                break;
            }
            if dn > 0.35 {
                du *= 0.35 / dn;
                dv *= 0.35 / dn;
            }
            let cand = [
                (cur[0] + du).clamp(1e-4, 1.0 - 1e-4),
                (cur[1] + dv).clamp(1e-4, 1.0 - 1e-4),
            ];
            let np = uv_to_norm(cand[0], cand[1]);
            let cc = IsotropicTransform::norm_to_canon(np);
            let cg = feval.eval_grads(
                &[cc[0] as f32],
                &[cc[1] as f32],
                &[cc[2] as f32],
            )[0];
            if cg.v.is_finite() && (cg.v as f64).abs() < cur_f.abs() {
                cur = cand;
                cur_f = cg.v as f64;
                cur_g = [cg.dx as f64, cg.dy as f64, cg.dz as f64];
            } else {
                damp *= 0.5;
            }
        }
        chosen = Some(cur);
    }

    let [us, vs] = chosen?;
    let d0 = ((us - p0[0]).powi(2) + (vs - p0[1]).powi(2)).sqrt();
    let d1 = ((us - p1[0]).powi(2) + (vs - p1[1]).powi(2)).sqrt();
    if d0 < 1e-4 || d1 < 1e-4 {
        return None;
    }

    let np = uv_to_norm(us, vs);
    let w = octree.transform.norm_to_world(np);
    let wf = normalize_zero_f32([w[0] as f32, w[1] as f32, w[2] as f32]);
    let kw = norm_f32_key(wf);
    if kw == norm_f32_key(ec0.pos_f32) || kw == norm_f32_key(ec1.pos_f32) {
        return None;
    }
    Some(wf)
}

/// Builds per-sheet closed boundary loops (inserting any demand-split 2D face
/// vertices from `face_verts_2d` between consecutive edge crossings).
fn build_cell_loops_f32(
    octree: &AdaptiveOctree,
    depth: u8,
    coord: [u32; 3],
    leaf: &LeafData,
    face_verts_2d: Option<&HashMap<FaceCenterKey, [f32; 3]>>,
) -> ArrayVec<CellLoopPts, 4> {
    let mut seg_mid: [Option<[f32; 3]>; 12] = [None; 12];
    if let Some(fv2d) = face_verts_2d {
        for f in 0..6usize {
            let fkey = octree.face_center_key(depth, coord, f);
            let Some(&pf) = fv2d.get(&fkey) else {
                continue;
            };
            let segs = face_segments(octree, depth, coord, leaf.mask, f);
            if segs.len() == 1 {
                seg_mid[segs[0].0 as usize] = Some(pf);
            }
        }
    }

    let mut loops = ArrayVec::<CellLoopPts, 4>::new();
    for sheet in &leaf.sheets {
        let mut lf = CellLoopPts::new();
        for &e in &sheet.loop_edges {
            let ek = octree.edge_key(depth, coord, e);
            let ec = octree.edges.get(&ek).unwrap();
            lf.push(ec.pos_f32);
            if let Some(pf) = seg_mid[e as usize] {
                lf.push(pf);
            }
        }
        loops.push(lf);
    }
    loops
}

/// Tests whether a set of per-sheet interior vertices `vs_f32` produces a
/// strictly non-crossing, `f32`-non-degenerate set of intra-cell cone triangles
/// for all loops in `loops_pts`.
pub(crate) fn cell_cones_valid(
    loops_pts: &[CellLoopPts],
    vs_f32: &[[f32; 3]],
) -> bool {
    debug_assert_eq!(loops_pts.len(), vs_f32.len());
    // All sheet vertices in the cell must have distinct f32 bit keys.
    for i in 0..vs_f32.len() {
        let ki = norm_f32_key(vs_f32[i]);
        for j in (i + 1)..vs_f32.len() {
            if ki == norm_f32_key(vs_f32[j]) {
                return false;
            }
        }
    }

    let mut tris = ArrayVec::<[[f32; 3]; 3], 32>::new();
    for (sheet_idx, loop_pts) in loops_pts.iter().enumerate() {
        let v = vs_f32[sheet_idx];
        let m = loop_pts.len();
        for i in 0..m {
            let p0 = loop_pts[i];
            let p1 = loop_pts[(i + 1) % m];
            if !is_nondegenerate_f32(p0, v, p1) {
                return false;
            }
            tris.push([p0, v, p1]);
        }
    }

    for i in 0..tris.len() {
        for j in (i + 1)..tris.len() {
            if tris_cross(tris[i], tris[j]) {
                return false;
            }
        }
    }
    true
}

/// Strictness tier for intra-cell cone validation in
/// [`solve_cell_visibility_vertices`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum ConeValidityTier {
    /// Non-crossing, non-degenerate, `dot_unit(n_tri, ∇f) > 0.20`, and no
    /// intra-cell fold (`>95°` between a cone triangle and both spoke neighbors).
    StrictNoFold,
    /// Non-crossing, non-degenerate, and `dot_unit(n_tri, ∇f) > 0.05`.
    PositiveMargin,
    /// Non-crossing, non-degenerate, and `dot(n_tri, ∇f) > 0.0`.
    OutwardOnly,
    /// Non-crossing and `f32`-non-degenerate only (fallback when no field is
    /// provided or on degenerate zero-thickness knife-edge tips).
    GeometricOnly,
}

/// Tests whether `vs_f32` satisfies [`cell_cones_valid`] plus the requested
/// orientation & intra-cell fold strictness tier.
fn cell_cones_valid_tier<F: Function + RenderHints + Clone>(
    loops_pts: &[CellLoopPts],
    vs_f32: &[[f32; 3]],
    smooth_sheets: &[bool],
    tier: ConeValidityTier,
    feval: Option<&mut FieldEval<'_, F>>,
    transform: &IsotropicTransform,
) -> bool {
    if !cell_cones_valid(loops_pts, vs_f32) {
        return false;
    }
    if tier == ConeValidityTier::GeometricOnly {
        return true;
    }
    let Some(feval) = feval else {
        return true;
    };

    let mut xs = ArrayVec::<f32, 32>::new();
    let mut ys = ArrayVec::<f32, 32>::new();
    let mut zs = ArrayVec::<f32, 32>::new();
    let mut unit_normals = ArrayVec::<[f64; 3], 32>::new();
    let mut tri_is_smooth = ArrayVec::<bool, 32>::new();
    let mut loop_ranges = ArrayVec::<(usize, usize), 4>::new();

    for (sheet_idx, loop_pts) in loops_pts.iter().enumerate() {
        let v = vs_f32[sheet_idx];
        let is_sm = smooth_sheets.get(sheet_idx).copied().unwrap_or(false);
        let m = loop_pts.len();
        let start = unit_normals.len();
        for i in 0..m {
            let p0 = loop_pts[i];
            let p1 = loop_pts[(i + 1) % m];
            // Emitted triangle is `[p0, v, p1]` (or `[p0, p1, v]` when reflected).
            let (a, b, c) = if transform.reflected {
                (p0, p1, v)
            } else {
                (p0, v, p1)
            };
            let cent = [
                (a[0] as f64 + b[0] as f64 + c[0] as f64) / 3.0,
                (a[1] as f64 + b[1] as f64 + c[1] as f64) / 3.0,
                (a[2] as f64 + b[2] as f64 + c[2] as f64) / 3.0,
            ];
            let cc = transform.world_to_canon(cent);
            xs.push(cc[0]);
            ys.push(cc[1]);
            zs.push(cc[2]);

            let ab = [
                b[0] as f64 - a[0] as f64,
                b[1] as f64 - a[1] as f64,
                b[2] as f64 - a[2] as f64,
            ];
            let ac = [
                c[0] as f64 - a[0] as f64,
                c[1] as f64 - a[1] as f64,
                c[2] as f64 - a[2] as f64,
            ];
            let nx = ab[1] * ac[2] - ab[2] * ac[1];
            let ny = ab[2] * ac[0] - ab[0] * ac[2];
            let nz = ab[0] * ac[1] - ab[1] * ac[0];
            let nlen = (nx * nx + ny * ny + nz * nz).sqrt();
            if !(nlen > 0.0) || !nlen.is_finite() {
                return false;
            }
            unit_normals.push([nx / nlen, ny / nlen, nz / nlen]);
            tri_is_smooth.push(is_sm);
        }
        loop_ranges.push((start, m));
    }

    if tier == ConeValidityTier::StrictNoFold {
        // Reject any cone triangle whose normal folds >95° against BOTH of its
        // spoke neighbors in the same loop (or >135° against either spoke
        // neighbor on a smooth loop).
        for &(start, m) in &loop_ranges {
            if m < 3 {
                continue;
            }
            for i in 0..m {
                let n = unit_normals[start + i];
                let n_prev = unit_normals[start + (i + m - 1) % m];
                let n_next = unit_normals[start + (i + 1) % m];
                let d_prev =
                    n[0] * n_prev[0] + n[1] * n_prev[1] + n[2] * n_prev[2];
                let d_next =
                    n[0] * n_next[0] + n[1] * n_next[1] + n[2] * n_next[2];
                if d_prev < FOLD_DIHEDRAL_COS && d_next < FOLD_DIHEDRAL_COS {
                    return false;
                }
            }
        }
    }

    let grads = feval.eval_grads(&xs, &ys, &zs);
    for ((n, &is_sm), g) in
        unit_normals.iter().zip(tri_is_smooth.iter()).zip(grads.iter())
    {
        if !g.dx.is_finite() || !g.dy.is_finite() || !g.dz.is_finite() {
            continue;
        }
        let gw = transform.canon_grad_to_world([g.dx, g.dy, g.dz]);
        let gnorm = (gw[0] * gw[0] + gw[1] * gw[1] + gw[2] * gw[2]).sqrt();
        if !(gnorm > 1e-6) || !gnorm.is_finite() {
            continue;
        }
        let min_cos = match tier {
            ConeValidityTier::StrictNoFold => {
                if is_sm {
                    SMOOTH_TILT_COS
                } else {
                    0.20
                }
            }
            ConeValidityTier::PositiveMargin => 0.05,
            ConeValidityTier::OutwardOnly => 0.0,
            ConeValidityTier::GeometricOnly => unreachable!(),
        };
        let dot_unit =
            (n[0] * gw[0] + n[1] * gw[1] + n[2] * gw[2]) / gnorm;
        if !(dot_unit > min_cos) {
            return false;
        }
    }
    true
}

/// Runs 2 damped cell-clamped Newton steps from `start_local` toward `f = 0`
/// inside `[margin, 1 - margin]^3` to place a smooth safe anchor right on the
/// implicit surface.
fn newton_project_local<F: Function + RenderHints + Clone>(
    depth: u8,
    coord: [u32; 3],
    start_local: [f64; 3],
    margin: f64,
    feval: &mut FieldEval<'_, F>,
) -> [f64; 3] {
    let lo = margin;
    let hi = 1.0 - margin;
    let mut p = [
        start_local[0].clamp(lo, hi),
        start_local[1].clamp(lo, hi),
        start_local[2].clamp(lo, hi),
    ];
    let canon_h = 2.0 / ((1u64 << depth) as f64);
    let c0 = IsotropicTransform::cell_local_to_canon(depth, coord, p);
    let g0 = feval.eval_grads(&[c0[0]], &[c0[1]], &[c0[2]])[0];
    let mut cur_f = g0.v as f64;
    let mut cur_g = [g0.dx as f64, g0.dy as f64, g0.dz as f64];
    if !cur_f.is_finite() {
        return p;
    }

    let mut damp = 1.0;
    for _ in 0..3 {
        let gn2 =
            cur_g[0] * cur_g[0] + cur_g[1] * cur_g[1] + cur_g[2] * cur_g[2];
        if !(gn2 > 1e-24) || !gn2.is_finite() {
            break;
        }
        let scale = -damp * cur_f / (gn2 * canon_h);
        let mut dl = [cur_g[0] * scale, cur_g[1] * scale, cur_g[2] * scale];
        let dl_norm = (dl[0] * dl[0] + dl[1] * dl[1] + dl[2] * dl[2]).sqrt();
        if !(dl_norm > 1e-6) || !dl_norm.is_finite() {
            break;
        }
        if dl_norm > 0.35 {
            let s = 0.35 / dl_norm;
            dl[0] *= s;
            dl[1] *= s;
            dl[2] *= s;
        }
        let cand = [
            (p[0] + dl[0]).clamp(lo, hi),
            (p[1] + dl[1]).clamp(lo, hi),
            (p[2] + dl[2]).clamp(lo, hi),
        ];
        let cc = IsotropicTransform::cell_local_to_canon(depth, coord, cand);
        let cg = feval.eval_grads(&[cc[0]], &[cc[1]], &[cc[2]])[0];
        let cf = cg.v as f64;
        if cf.is_finite() && cf.abs() < cur_f.abs() {
            p = cand;
            cur_f = cf;
            cur_g = [cg.dx as f64, cg.dy as f64, cg.dz as f64];
        } else {
            damp *= 0.5;
        }
    }
    p
}

/// Computes strictly non-crossing, `f32`-non-degenerate interior vertex
/// positions for every sheet inside a cell-contained cell `C`, pulling each
/// vertex along `v(t) = (1 - t) * v_safe + t * v_qef` via binary search to
/// preserve sharp QEF placement as closely as possible.
///
/// When `feval` is supplied, also enforces outward normal alignment
/// (`n_tri · ∇f(centroid) > 0`) on every cone triangle whenever a feasible
/// interior point exists.
pub(crate) fn solve_cell_visibility_vertices<F: Function + RenderHints + Clone>(
    octree: &AdaptiveOctree,
    depth: u8,
    coord: [u32; 3],
    leaf: &LeafData,
    face_verts_2d: Option<&HashMap<FaceCenterKey, [f32; 3]>>,
    mut feval: Option<&mut FieldEval<'_, F>>,
) -> ArrayVec<[f32; 3], 4> {
    let k = leaf.sheets.len();

    let local_to_f32 = |local: [f64; 3]| -> [f32; 3] {
        octree.transform.cell_local_to_world_f32(depth, coord, local)
    };

    // Gather boundary loop f32 coordinates, local centroids, and average loop normals.
    let loops_f32 =
        build_cell_loops_f32(octree, depth, coord, leaf, face_verts_2d);
    let mut qef_locals = ArrayVec::<[f64; 3], 4>::new();
    let mut qef_f32s = ArrayVec::<[f32; 3], 4>::new();
    let mut centroids_local = ArrayVec::<[f64; 3], 4>::new();
    let mut avg_normals = ArrayVec::<[f64; 3], 4>::new();
    let mut smooth_sheets = ArrayVec::<bool, 4>::new();

    for sheet in &leaf.sheets {
        smooth_sheets.push(sheet.min_normal_dot >= SMOOTH_SHEET_NORMAL_COS);
        let mut sum = [0.0f64; 3];
        let mut nsum = [0.0f64; 3];
        for &e in &sheet.loop_edges {
            let ek = octree.edge_key(depth, coord, e);
            let ec = octree.edges.get(&ek).unwrap();
            let lp = local_edge_point(e, ec.t);
            sum[0] += lp[0];
            sum[1] += lp[1];
            sum[2] += lp[2];
            nsum[0] += ec.normal[0];
            nsum[1] += ec.normal[1];
            nsum[2] += ec.normal[2];
        }
        let inv_m = 1.0 / (sheet.loop_edges.len() as f64);
        centroids_local.push([sum[0] * inv_m, sum[1] * inv_m, sum[2] * inv_m]);
        let nlen =
            (nsum[0] * nsum[0] + nsum[1] * nsum[1] + nsum[2] * nsum[2]).sqrt();
        if nlen > 1e-9 {
            avg_normals.push([nsum[0] / nlen, nsum[1] / nlen, nsum[2] / nlen]);
        } else {
            avg_normals.push([0.0, 0.0, 0.0]);
        }
        qef_locals.push(sheet.local_pos);
        qef_f32s.push(sheet.world_pos_f32);
    }

    let check_valid = |vs: &[[f32; 3]],
                       tier: ConeValidityTier,
                       feval: &mut Option<&mut FieldEval<'_, F>>|
     -> bool {
        cell_cones_valid_tier(
            &loops_f32,
            vs,
            &smooth_sheets,
            tier,
            feval.as_deref_mut(),
            &octree.transform,
        )
    };

    // Fast path: if the sharp QEF positions already satisfy the strictest tier
    // (non-crossing, non-degenerate, outward-aligned with margin, and fold-free),
    // keep them verbatim!
    let top_tier = if feval.is_some() {
        ConeValidityTier::StrictNoFold
    } else {
        ConeValidityTier::GeometricOnly
    };
    if check_valid(&qef_f32s, top_tier, &mut feval) {
        return qef_f32s;
    }

    // Compute enclosed cube-corner centroid per loop (for half-space
    // separation on multi-sheet cells).
    let mut corner_targets = ArrayVec::<[f64; 3], 4>::new();
    for sheet in &leaf.sheets {
        let mut in_corners = [false; 8];
        let mut out_corners = [false; 8];
        for &e in &sheet.loop_edges {
            let (c0, c1) = local_edge_corners(e);
            if ((leaf.mask >> c0) & 1) != 0 {
                in_corners[c0 as usize] = true;
                out_corners[c1 as usize] = true;
            } else {
                in_corners[c1 as usize] = true;
                out_corners[c0 as usize] = true;
            }
        }
        let in_cnt = in_corners.iter().filter(|&&b| b).count();
        let out_cnt = out_corners.iter().filter(|&&b| b).count();
        let use_in = in_cnt <= out_cnt;
        let mut csum = [0.0f64; 3];
        let mut cnt = 0.0f64;
        for c in 0..8usize {
            let pick = if use_in { in_corners[c] } else { out_corners[c] };
            if pick {
                csum[0] += (c & 1) as f64;
                csum[1] += ((c >> 1) & 1) as f64;
                csum[2] += ((c >> 2) & 1) as f64;
                cnt += 1.0;
            }
        }
        if cnt > 0.0 {
            corner_targets.push([csum[0] / cnt, csum[1] / cnt, csum[2] / cnt]);
        } else {
            corner_targets.push([0.5, 0.5, 0.5]);
        }
    }

    let clamp_safe = |p: [f64; 3]| -> [f64; 3] {
        [
            p[0].clamp(1e-3, 1.0 - 1e-3),
            p[1].clamp(1e-3, 1.0 - 1e-3),
            p[2].clamp(1e-3, 1.0 - 1e-3),
        ]
    };
    let lerp3 = |a: [f64; 3], b: [f64; 3], t: f64| -> [f64; 3] {
        [
            a[0] + t * (b[0] - a[0]),
            a[1] + t * (b[1] - a[1]),
            a[2] + t * (b[2] - a[2]),
        ]
    };

    // Precompute Newton-projected loop centroids when field evaluator is present.
    let mut projected_centroids = ArrayVec::<[f64; 3], 4>::new();
    for r in 0..k {
        let base = clamp_safe(centroids_local[r]);
        if let Some(ev) = feval.as_deref_mut() {
            projected_centroids.push(newton_project_local(
                depth, coord, base, 1e-3, ev,
            ));
        } else {
            projected_centroids.push(base);
        }
    }

    // Search for a safe anchor through progressively relaxed strictness tiers.
    let mut safe_locals: Option<ArrayVec<[f64; 3], 4>> = None;
    let mut active_tier = ConeValidityTier::GeometricOnly;

    let tiers: &[ConeValidityTier] = if feval.is_some() {
        &[
            ConeValidityTier::StrictNoFold,
            ConeValidityTier::PositiveMargin,
            ConeValidityTier::OutwardOnly,
            ConeValidityTier::GeometricOnly,
        ]
    } else {
        &[ConeValidityTier::GeometricOnly]
    };

    'outer: for &tier in tiers {
        if k == 1 {
            let center = [0.5, 0.5, 0.5];
            // 1. Newton-projected centroid & slight normal-line offsets.
            let n = avg_normals[0];
            for &delta in &[0.0, 0.04, -0.04, 0.10, -0.10, 0.20, -0.20] {
                let cand = clamp_safe([
                    projected_centroids[0][0] + delta * n[0],
                    projected_centroids[0][1] + delta * n[1],
                    projected_centroids[0][2] + delta * n[2],
                ]);
                let cf = [local_to_f32(cand)];
                if check_valid(&cf, tier, &mut feval) {
                    let mut arr = ArrayVec::new();
                    arr.push(cand);
                    safe_locals = Some(arr);
                    active_tier = tier;
                    break 'outer;
                }
            }
            // 2. Blends from loop centroid toward cube center.
            for &alpha in &[0.0, 0.05, 0.15, 0.35, 0.65, 1.0] {
                let cand = clamp_safe(lerp3(centroids_local[0], center, alpha));
                let cf = [local_to_f32(cand)];
                if check_valid(&cf, tier, &mut feval) {
                    let mut arr = ArrayVec::new();
                    arr.push(cand);
                    safe_locals = Some(arr);
                    active_tier = tier;
                    break 'outer;
                }
            }
            // 3. Slight jitters around cube center.
            const OFFSETS: [[f64; 3]; 8] = [
                [0.01, 0.007, 0.003],
                [-0.01, 0.007, -0.003],
                [0.007, -0.01, 0.005],
                [-0.007, -0.01, -0.005],
                [0.003, 0.005, -0.01],
                [-0.003, -0.005, 0.01],
                [0.02, -0.013, 0.011],
                [-0.02, 0.013, -0.011],
            ];
            for off in OFFSETS {
                let cand = [0.5 + off[0], 0.5 + off[1], 0.5 + off[2]];
                let cf = [local_to_f32(cand)];
                if check_valid(&cf, tier, &mut feval) {
                    let mut arr = ArrayVec::new();
                    arr.push(cand);
                    safe_locals = Some(arr);
                    active_tier = tier;
                    break 'outer;
                }
            }
        } else {
            let center = [0.5, 0.5, 0.5];
            // 1. Newton-projected centroids directly.
            {
                let mut cf = ArrayVec::<[f32; 3], 4>::new();
                for r in 0..k {
                    cf.push(local_to_f32(projected_centroids[r]));
                }
                if check_valid(&cf, tier, &mut feval) {
                    safe_locals = Some(projected_centroids.clone());
                    active_tier = tier;
                    break 'outer;
                }
            }
            // 2. Half-space blends toward enclosed corners or cell center.
            for &(toward_corner, alpha) in &[
                (false, 0.0),
                (true, 0.05),
                (true, 0.15),
                (true, 0.30),
                (true, 0.50),
                (true, 0.70),
                (false, 0.05),
                (false, 0.15),
                (false, 0.30),
                (false, 0.50),
                (false, 0.75),
                (false, 0.90),
            ] {
                let mut cands = ArrayVec::<[f64; 3], 4>::new();
                let mut cf = ArrayVec::<[f32; 3], 4>::new();
                for r in 0..k {
                    let target = if toward_corner {
                        corner_targets[r]
                    } else {
                        center
                    };
                    let c = clamp_safe(lerp3(centroids_local[r], target, alpha));
                    cands.push(c);
                    cf.push(local_to_f32(c));
                }
                if check_valid(&cf, tier, &mut feval) {
                    safe_locals = Some(cands);
                    active_tier = tier;
                    break 'outer;
                }
            }
            // 3. Radial separation around cell center.
            for &rad in &[0.02, 0.05, 0.10, 0.20] {
                let mut cands = ArrayVec::<[f64; 3], 4>::new();
                let mut cf = ArrayVec::<[f32; 3], 4>::new();
                for r in 0..k {
                    let d = Vector3::new(
                        centroids_local[r][0] - 0.5,
                        centroids_local[r][1] - 0.5,
                        centroids_local[r][2] - 0.5,
                    );
                    let dir = if d.norm() > 1e-9 {
                        d.normalize()
                    } else {
                        Vector3::new(
                            ((r & 1) as f64) * 2.0 - 1.0,
                            (((r >> 1) & 1) as f64) * 2.0 - 1.0,
                            1.0,
                        )
                        .normalize()
                    };
                    let c = clamp_safe([
                        0.5 + rad * dir.x,
                        0.5 + rad * dir.y,
                        0.5 + rad * dir.z,
                    ]);
                    cands.push(c);
                    cf.push(local_to_f32(c));
                }
                if check_valid(&cf, tier, &mut feval) {
                    safe_locals = Some(cands);
                    active_tier = tier;
                    break 'outer;
                }
            }
        }
    }

    let Some(mut cur_locals) = safe_locals else {
        let mut out = ArrayVec::new();
        for r in 0..k {
            out.push(local_to_f32(clamp_safe(centroids_local[r])));
        }
        return out;
    };

    let mut cur_f32s = ArrayVec::<[f32; 3], 4>::new();
    for r in 0..k {
        cur_f32s.push(local_to_f32(cur_locals[r]));
    }

    // Binary search t in [0, 1] per sheet toward its sharp QEF optimum while
    // maintaining `active_tier` (non-crossing, non-degenerate, outward margin,
    // and fold-free).
    const BISECT_STEPS: usize = 16;
    for r in 0..k {
        let base = cur_locals[r];
        let target = qef_locals[r];

        let orig_f32 = cur_f32s[r];
        cur_f32s[r] = qef_f32s[r];
        if check_valid(&cur_f32s, active_tier, &mut feval) {
            cur_locals[r] = target;
            continue;
        }
        cur_f32s[r] = orig_f32;

        let mut lo = 0.0f64;
        let mut hi = 1.0f64;
        let mut best_local = base;
        let mut best_f32 = orig_f32;
        for _ in 0..BISECT_STEPS {
            let mid = 0.5 * (lo + hi);
            let cand_local = lerp3(base, target, mid);
            let cand_f32 = local_to_f32(cand_local);
            cur_f32s[r] = cand_f32;
            if check_valid(&cur_f32s, active_tier, &mut feval) {
                lo = mid;
                best_local = cand_local;
                best_f32 = cand_f32;
            } else {
                hi = mid;
            }
        }
        // Back off slightly from the validity cliff (`lo < 1.0`) so centroids
        // stay cleanly inside the valid half-space rather than sitting 1 ULP
        // from a `max`/`min` gradient discontinuity.
        if lo > 0.0 && active_tier != ConeValidityTier::GeometricOnly {
            let safe_t = 0.92 * lo;
            let safe_local = lerp3(base, target, safe_t);
            let safe_f32 = local_to_f32(safe_local);
            cur_f32s[r] = safe_f32;
            if check_valid(&cur_f32s, active_tier, &mut feval) {
                best_local = safe_local;
                best_f32 = safe_f32;
            }
        }
        // Keep pulled-back Stage 2 vertices on smooth sheets tightly on f = 0
        // inside the visibility kernel so Stage 2 does not indent smooth
        // surfaces into boxy dimples. Leave sharp/acute-wedge sheets at their
        // `0.92 * lo` safety backoff off the `max`/`min` gradient seam.
        if smooth_sheets[r] {
            if let Some(ev) = feval.as_deref_mut() {
                let proj =
                    newton_project_local(depth, coord, best_local, 1e-3, ev);
                for &blend in &[1.0, 0.75, 0.5, 0.25] {
                    let cand_local = lerp3(best_local, proj, blend);
                    let cand_f32 = local_to_f32(cand_local);
                    cur_f32s[r] = cand_f32;
                    if check_valid(&cur_f32s, active_tier, &mut feval) {
                        best_local = cand_local;
                        best_f32 = cand_f32;
                        break;
                    }
                }
            }
        }
        cur_locals[r] = best_local;
        cur_f32s[r] = best_f32;
    }

    cur_f32s
}

/// Extracts the hybrid mesh for the current octree and flagged cell set `S`,
/// then runs an exact BVH crossing audit, `f32` degeneracy check, 2-manifold
/// edge audit, and fold / SDF-normal-inversion audit.
pub(crate) fn extract_and_audit<F: Function + RenderHints + Clone>(
    octree: &AdaptiveOctree,
    flagged_cells: &HashSet<usize>,
    split_faces_2d: &HashSet<FaceCenterKey>,
    feval: &mut FieldEval<'_, F>,
) -> ExtractionPass {
    // Build F_split, E_split, and on-demand 2D face vertices from flagged cells `S`.
    let mut f_split: HashSet<FaceCenterKey> =
        HashSet::with_capacity(flagged_cells.len() * 6);
    let mut e_split: HashSet<EdgeKey> =
        HashSet::with_capacity(flagged_cells.len() * 12);
    let mut face_verts_2d: HashMap<FaceCenterKey, [f32; 3]> = HashMap::new();

    for &id in flagged_cells {
        let node = &octree.nodes[id];
        let NodeKind::Leaf(leaf) = &node.kind else {
            continue;
        };
        for f in 0..6usize {
            let fkey = octree.face_center_key(node.depth, node.coord, f);
            f_split.insert(fkey);
            if !face_verts_2d.contains_key(&fkey) {
                let is_demand = split_faces_2d.contains(&fkey);
                let segs = face_segments(
                    octree,
                    node.depth,
                    node.coord,
                    leaf.mask,
                    f,
                );
                if segs.len() == 1 {
                    let ek_a =
                        octree.edge_key(node.depth, node.coord, segs[0].0);
                    let ek_b =
                        octree.edge_key(node.depth, node.coord, segs[0].1);
                    // On any split face crossed by a non-acute sharp crease
                    // (edge normals differing by 25°..120°), insert the exact
                    // 2D tangent-line crease vertex `p_F` automatically so
                    // cell-contained triangles lie cleanly on each plane
                    // instead of bridging across the crease as bevel notches.
                    // Acute < 60° knife-edges (`dot <= -0.5`) are excluded so
                    // ill-conditioned 2D near-antiparallel intersections do not
                    // invert tiny face triangles.
                    let is_sharp_face = if is_demand {
                        true
                    } else if let (Some(ec_a), Some(ec_b)) =
                        (octree.edges.get(&ek_a), octree.edges.get(&ek_b))
                    {
                        let na = ec_a.normal;
                        let nb = ec_b.normal;
                        let la = (na[0] * na[0] + na[1] * na[1] + na[2] * na[2])
                            .sqrt();
                        let lb = (nb[0] * nb[0] + nb[1] * nb[1] + nb[2] * nb[2])
                            .sqrt();
                        if la > 1e-6 && lb > 1e-6 {
                            let d = (na[0] * nb[0]
                                + na[1] * nb[1]
                                + na[2] * nb[2])
                                / (la * lb);
                            d > -0.5 && d < 0.906_307_787
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if is_sharp_face {
                        if let Some(pf) = compute_demand_face_vertex(
                            octree, fkey, ek_a, ek_b, is_demand, feval,
                        ) {
                            face_verts_2d.insert(fkey, pf);
                        }
                    }
                }
            }
        }
        for e in 0..12u8 {
            let (c0, c1) = local_edge_corners(e);
            if ((leaf.mask >> c0) & 1) != ((leaf.mask >> c1) & 1) {
                e_split.insert(octree.edge_key(node.depth, node.coord, e));
            }
        }
    }

    // Precompute visibility-kernel vertex overrides for all cells in `S`.
    let mut cell_vert_overrides: HashMap<usize, ArrayVec<[f32; 3], 4>> =
        HashMap::with_capacity(flagged_cells.len());

    for &id in flagged_cells {
        let node = &octree.nodes[id];
        let NodeKind::Leaf(leaf) = &node.kind else {
            continue;
        };
        let solved = solve_cell_visibility_vertices(
            octree,
            node.depth,
            node.coord,
            leaf,
            Some(&face_verts_2d),
            Some(feval),
        );
        cell_vert_overrides.insert(id, solved);
    }

    let mut mesh = Mesh::new();
    let mut tri_owners: Vec<ArrayVec<usize, 4>> = Vec::new();
    let mut tri_face_key: Vec<Option<FaceCenterKey>> = Vec::new();
    let mut nonconvex_quad_tris: Vec<usize> = Vec::new();
    let mut sheet_vid: HashMap<(usize, u8), usize> = HashMap::new();
    let mut edge_vid: HashMap<EdgeKey, usize> = HashMap::new();
    let mut face_vid: HashMap<FaceCenterKey, usize> = HashMap::new();

    let mut get_sheet_vid =
        |node_id: usize, sheet_idx: u8, mesh: &mut Mesh| -> usize {
            *sheet_vid.entry((node_id, sheet_idx)).or_insert_with(|| {
                let p = if let Some(ov) = cell_vert_overrides.get(&node_id) {
                    ov[sheet_idx as usize]
                } else {
                    match &octree.nodes[node_id].kind {
                        NodeKind::Leaf(leaf) => {
                            leaf.sheets[sheet_idx as usize].world_pos_f32
                        }
                        _ => unreachable!(),
                    }
                };
                let p = normalize_zero_f32(p);
                let idx = mesh.vertices.len();
                mesh.vertices.push(Vector3::new(p[0], p[1], p[2]));
                idx
            })
        };

    let mut get_edge_vid = |ek: EdgeKey, mesh: &mut Mesh| -> usize {
        *edge_vid.entry(ek).or_insert_with(|| {
            let ec = octree.edges.get(&ek).unwrap();
            let p = normalize_zero_f32(ec.pos_f32);
            let idx = mesh.vertices.len();
            mesh.vertices.push(Vector3::new(p[0], p[1], p[2]));
            idx
        })
    };

    let reflected = octree.transform.reflected;
    let push_tri = |a: usize,
                    b: usize,
                    c: usize,
                    owners: ArrayVec<usize, 4>,
                    fkey: Option<FaceCenterKey>,
                    mesh: &mut Mesh,
                    tri_owners: &mut Vec<ArrayVec<usize, 4>>,
                    tri_face_key: &mut Vec<Option<FaceCenterKey>>| {
        if a == b || b == c || a == c {
            return;
        }
        if reflected {
            mesh.triangles.push(Vector3::new(a, c, b));
        } else {
            mesh.triangles.push(Vector3::new(a, b, c));
        }
        tri_owners.push(owners);
        tri_face_key.push(fkey);
    };

    // ------------------------------------------------------------------------
    // Rules 1 & 2: Enumerate every minimal sign-changing grid edge once.
    // ------------------------------------------------------------------------
    let mut visited_edges: HashSet<EdgeKey> = HashSet::new();
    for id in 0..octree.nodes.len() {
        let (depth, coord, mask) = match &octree.nodes[id].kind {
            NodeKind::Leaf(leaf) => {
                (octree.nodes[id].depth, octree.nodes[id].coord, leaf.mask)
            }
            _ => continue,
        };

        for le in 0..12u8 {
            let (c0, c1) = local_edge_corners(le);
            let s0 = ((mask >> c0) & 1) != 0;
            let s1 = ((mask >> c1) & 1) != 0;
            if s0 == s1 {
                continue;
            }
            let ek = octree.edge_key(depth, coord, le);
            if !visited_edges.insert(ek) {
                continue;
            }

            let t = (ek.axis) as usize;
            let u = (t + 1) % 3;
            let v = (t + 2) % 3;
            let g0 = ek.start.unpack();

            // Sample the 4 quadrants around the edge at `g0[t]` in right-handed
            // CCW order around `+t`: (-u,-v), (+u,-v), (+u,+v), (-u,+v).
            let quad_offs: [(i64, i64); 4] =
                [(-1, -1), (0, -1), (0, 0), (-1, 0)];
            let mut quads = [0usize; 4];
            let mut all_valid = true;
            let mut is_minimal = true;
            for q in 0..4 {
                let mut sample = [g0[0] as i64, g0[1] as i64, g0[2] as i64];
                sample[u] += quad_offs[q].0;
                sample[v] += quad_offs[q].1;
                let Some(qid) = octree.find_leaf_at_grid(sample) else {
                    all_valid = false;
                    break;
                };
                if octree.nodes[qid].depth > depth {
                    is_minimal = false;
                    break;
                }
                if !matches!(octree.nodes[qid].kind, NodeKind::Leaf(_)) {
                    all_valid = false;
                    break;
                }
                quads[q] = qid;
            }
            if !all_valid || !is_minimal {
                continue;
            }

            // Local edge index of `ek` within each same-depth quadrant.
            let quad_local_edges = [
                (t as u8) * 4 + 3,
                (t as u8) * 4 + 2,
                (t as u8) * 4 + 0,
                (t as u8) * 4 + 1,
            ];
            let mut verts = [0usize; 4];
            for q in 0..4 {
                let qid = quads[q];
                let NodeKind::Leaf(qleaf) = &octree.nodes[qid].kind else {
                    unreachable!()
                };
                let sheet_idx = if octree.nodes[qid].depth == depth {
                    let sidx = qleaf.edge_to_sheet[quad_local_edges[q] as usize];
                    debug_assert_ne!(sidx, u8::MAX);
                    sidx
                } else {
                    // Coarser 2:1 neighbor is guaranteed single-sheet.
                    debug_assert_eq!(qleaf.sheets.len(), 1);
                    0
                };
                verts[q] = get_sheet_vid(qid, sheet_idx, &mut mesh);
            }

            // Orientation: `s0` inside -> outward normal `+T` -> `[0,1,2,3]`;
            // `s0` outside -> outward normal `-T` -> `[0,3,2,1]`.
            let ord: [usize; 4] = if s0 { [0, 1, 2, 3] } else { [0, 3, 2, 1] };

            if !e_split.contains(&ek) {
                // Rule 1: Clean DC quad (or triangle across 2:1 transition).
                let vs = [
                    verts[ord[0]],
                    verts[ord[1]],
                    verts[ord[2]],
                    verts[ord[3]],
                ];
                let mut owners = ArrayVec::<usize, 4>::new();
                for &qid in &quads {
                    if !owners.contains(&qid) {
                        owners.push(qid);
                    }
                }
                emit_clean_quad(
                    vs,
                    owners,
                    &octree.transform,
                    feval,
                    &mut mesh,
                    &mut tri_owners,
                    &mut tri_face_key,
                    &mut nonconvex_quad_tris,
                    reflected,
                );
            } else {
                // Rule 2: Split edge — emit transition triangle `[p_e, v_i, v_j]`
                // ONLY for incident faces NOT in `F_split`.
                let pe_vid = get_edge_vid(ek, &mut mesh);
                for k in 0..4 {
                    let qa = ord[k];
                    let qb = ord[(k + 1) & 3];
                    let face_key = shared_quad_face_key(
                        octree, depth, &quads, t, u, v, qa, qb,
                    );
                    if !f_split.contains(&face_key) {
                        let mut owners = ArrayVec::<usize, 4>::new();
                        owners.push(quads[qa]);
                        if quads[qb] != quads[qa] {
                            owners.push(quads[qb]);
                        }
                        push_tri(
                            pe_vid,
                            verts[qa],
                            verts[qb],
                            owners,
                            None,
                            &mut mesh,
                            &mut tri_owners,
                            &mut tri_face_key,
                        );
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------------
    // Rule 3: For every leaf cell touching any face in `F_split`, emit
    // cell-contained triangles `[p(e_exit), v_C, p(e_enter)]` on those faces.
    // ------------------------------------------------------------------------
    if !f_split.is_empty() {
        for id in 0..octree.nodes.len() {
            let (depth, coord, leaf) = match &octree.nodes[id].kind {
                NodeKind::Leaf(leaf) => (
                    octree.nodes[id].depth,
                    octree.nodes[id].coord,
                    leaf.as_ref(),
                ),
                _ => continue,
            };
            for f in 0..6usize {
                let fkey = octree.face_center_key(depth, coord, f);
                if !f_split.contains(&fkey) {
                    continue;
                }
                let segs = face_segments(octree, depth, coord, leaf.mask, f);
                let demand_pf = if segs.len() == 1 {
                    face_verts_2d.get(&fkey).copied()
                } else {
                    None
                };
                for (e_exit, e_enter) in segs {
                    let sidx = leaf.edge_to_sheet[e_exit as usize];
                    debug_assert_eq!(sidx, leaf.edge_to_sheet[e_enter as usize]);
                    let v_cell = get_sheet_vid(id, sidx, &mut mesh);
                    let ek_exit = octree.edge_key(depth, coord, e_exit);
                    let ek_enter = octree.edge_key(depth, coord, e_enter);
                    let p_exit = get_edge_vid(ek_exit, &mut mesh);
                    let p_enter = get_edge_vid(ek_enter, &mut mesh);
                    if let Some(pf) = demand_pf {
                        let p_face = *face_vid.entry(fkey).or_insert_with(|| {
                            let idx = mesh.vertices.len();
                            mesh.vertices
                                .push(Vector3::new(pf[0], pf[1], pf[2]));
                            idx
                        });
                        let mut o1 = ArrayVec::<usize, 4>::new();
                        o1.push(id);
                        push_tri(
                            p_exit,
                            v_cell,
                            p_face,
                            o1,
                            Some(fkey),
                            &mut mesh,
                            &mut tri_owners,
                            &mut tri_face_key,
                        );
                        let mut o2 = ArrayVec::<usize, 4>::new();
                        o2.push(id);
                        push_tri(
                            p_face,
                            v_cell,
                            p_enter,
                            o2,
                            Some(fkey),
                            &mut mesh,
                            &mut tri_owners,
                            &mut tri_face_key,
                        );
                    } else {
                        let mut owners = ArrayVec::<usize, 4>::new();
                        owners.push(id);
                        push_tri(
                            p_exit,
                            v_cell,
                            p_enter,
                            owners,
                            Some(fkey),
                            &mut mesh,
                            &mut tri_owners,
                            &mut tri_face_key,
                        );
                    }
                }
            }
        }
    }

    let (mut bad_topo_tris, mut isolated_fold_tris) =
        find_bad_topo_and_fold_tris(&mesh.vertices, &mesh.triangles);
    let (mut inverted_tris, mut smooth_tilted_tris) = find_sdf_normal_defects(
        octree,
        &tri_owners,
        &mesh.vertices,
        &mesh.triangles,
        feval,
    );

    if !flagged_cells.is_empty()
        && (!isolated_fold_tris.is_empty()
            || !inverted_tris.is_empty()
            || !smooth_tilted_tris.is_empty())
    {
        let moved = optimize_flagged_cells_for_folds(
            octree,
            flagged_cells,
            &mut face_verts_2d,
            &sheet_vid,
            &face_vid,
            &tri_owners,
            &mut mesh,
            &isolated_fold_tris,
            &inverted_tris,
            &smooth_tilted_tris,
            feval,
        );
        if moved > 0 {
            let (bt, isf) =
                find_bad_topo_and_fold_tris(&mesh.vertices, &mesh.triangles);
            bad_topo_tris = bt;
            isolated_fold_tris = isf;
            let (inv, smt) = find_sdf_normal_defects(
                octree,
                &tri_owners,
                &mesh.vertices,
                &mesh.triangles,
                feval,
            );
            inverted_tris = inv;
            smooth_tilted_tris = smt;
        }
    }

    // ------------------------------------------------------------------------
    // Exact Audit: crossings + f32 non-degeneracy + 2-manifold edge check +
    // isolated folds (>95° vs >=2 edge neighbors) + SDF normal inversion +
    // smooth-region >60° tilts off ∇f(centroid).
    // ------------------------------------------------------------------------
    let crossings = find_crossing_pairs(&mesh.vertices, &mesh.triangles);
    let mut collapsed_tris = Vec::new();
    for (ti, tri) in mesh.triangles.iter().enumerate() {
        let a = [
            mesh.vertices[tri.x].x,
            mesh.vertices[tri.x].y,
            mesh.vertices[tri.x].z,
        ];
        let b = [
            mesh.vertices[tri.y].x,
            mesh.vertices[tri.y].y,
            mesh.vertices[tri.y].z,
        ];
        let c = [
            mesh.vertices[tri.z].x,
            mesh.vertices[tri.z].y,
            mesh.vertices[tri.z].z,
        ];
        if !is_nondegenerate_f32(a, b, c) {
            collapsed_tris.push(ti);
        }
    }

    let mut folded_set: HashSet<usize> = HashSet::with_capacity(
        nonconvex_quad_tris.len()
            + isolated_fold_tris.len()
            + inverted_tris.len()
            + smooth_tilted_tris.len(),
    );
    folded_set.extend(nonconvex_quad_tris);
    folded_set.extend(isolated_fold_tris);
    folded_set.extend(inverted_tris);
    folded_set.extend(smooth_tilted_tris);
    let mut folded_tris: Vec<usize> = folded_set.into_iter().collect();
    folded_tris.sort_unstable();

    ExtractionPass {
        mesh,
        tri_owners,
        tri_face_key,
        crossings,
        collapsed_tris,
        bad_topo_tris,
        folded_tris,
    }
}

/// Computes the canonical `FaceCenterKey` shared by adjacent quadrants `qa` and
/// `qb` around a uniform-depth edge along axis `t` (with `(t, u, v)` right-handed).
#[inline]
fn shared_quad_face_key(
    octree: &AdaptiveOctree,
    depth: u8,
    quads: &[usize; 4],
    _t: usize,
    u: usize,
    v: usize,
    qa: usize,
    qb: usize,
) -> FaceCenterKey {
    let pair = if qa < qb { (qa, qb) } else { (qb, qa) };
    match pair {
        // q0 (-u,-v) <-> q1 (+u,-v): +u face of q0
        (0, 1) => {
            octree.face_center_key(depth, octree.nodes[quads[0]].coord, u * 2 + 1)
        }
        // q1 (+u,-v) <-> q2 (+u,+v): +v face of q1
        (1, 2) => {
            octree.face_center_key(depth, octree.nodes[quads[1]].coord, v * 2 + 1)
        }
        // q2 (+u,+v) <-> q3 (-u,+v): -u face of q2
        (2, 3) => {
            octree.face_center_key(depth, octree.nodes[quads[2]].coord, u * 2)
        }
        // q0 (-u,-v) <-> q3 (-u,+v): +v face of q0
        (0, 3) => {
            octree.face_center_key(depth, octree.nodes[quads[0]].coord, v * 2 + 1)
        }
        _ => unreachable!("non-adjacent quadrants {qa}, {qb}"),
    }
}

/// Emits a clean DC quad `[v0, v1, v2, v3]` (or a single triangle when two
/// adjacent corners collapse across a 2:1 transition), choosing the diagonal
/// that is non-degenerate in `f32`, non-folded, aligns with the analytical
/// implicit surface across sharp creases (avoiding bevel chord shortcuts), and
/// minimizes total area on flat/smooth quads.
#[allow(clippy::too_many_arguments)]
fn emit_clean_quad<F: Function + RenderHints + Clone>(
    vs: [usize; 4],
    owners: ArrayVec<usize, 4>,
    transform: &IsotropicTransform,
    feval: &mut FieldEval<'_, F>,
    mesh: &mut Mesh,
    tri_owners: &mut Vec<ArrayVec<usize, 4>>,
    tri_face_key: &mut Vec<Option<FaceCenterKey>>,
    nonconvex_quad_tris: &mut Vec<usize>,
    reflected: bool,
) {
    let mut emit = |a: usize, b: usize, c: usize, flag_nonconvex: bool| {
        if a == b || b == c || a == c {
            return;
        }
        let tid = mesh.triangles.len();
        if reflected {
            mesh.triangles.push(Vector3::new(a, c, b));
        } else {
            mesh.triangles.push(Vector3::new(a, b, c));
        }
        tri_owners.push(owners.clone());
        tri_face_key.push(None);
        if flag_nonconvex {
            nonconvex_quad_tris.push(tid);
        }
    };

    // Deduplicate consecutive identical vertices (2:1 coarse neighbor).
    let mut poly = ArrayVec::<usize, 4>::new();
    for &v in &vs {
        if poly.last().copied() != Some(v) {
            poly.push(v);
        }
    }
    if poly.len() > 1 && poly.first() == poly.last() {
        poly.pop();
    }
    if poly.len() < 3 {
        return;
    }
    if poly.len() == 3 {
        emit(poly[0], poly[1], poly[2], false);
        return;
    }

    let p = [0, 1, 2, 3].map(|i| {
        let v = mesh.vertices[poly[i]];
        [v.x, v.y, v.z]
    });
    let pv = [0, 1, 2, 3].map(|i| mesh.vertices[poly[i]]);

    let diag0_ok = is_nondegenerate_f32(p[0], p[1], p[2])
        && is_nondegenerate_f32(p[0], p[2], p[3]);
    let diag1_ok = is_nondegenerate_f32(p[0], p[1], p[3])
        && is_nondegenerate_f32(p[1], p[2], p[3]);

    let n0a = (pv[1] - pv[0]).cross(&(pv[2] - pv[0]));
    let n0b = (pv[2] - pv[0]).cross(&(pv[3] - pv[0]));
    let n1a = (pv[1] - pv[0]).cross(&(pv[3] - pv[0]));
    let n1b = (pv[2] - pv[1]).cross(&(pv[3] - pv[1]));
    let avg = n0a + n0b;

    let fold0_ok = n0a.dot(&avg) >= 0.0 && n0b.dot(&avg) >= 0.0;
    let fold1_ok = n1a.dot(&avg) >= 0.0 && n1b.dot(&avg) >= 0.0;
    let neither_fold_free = !(fold0_ok || fold1_ok);
    let area0 = n0a.norm() + n0b.norm();
    let area1 = n1a.norm() + n1b.norm();

    // Prevent picking a curved-quad chord diagonal that creates a severely
    // tilted (>60°) bowed sliver when the opposite diagonal aligns cleanly
    // with the quad normal (genuine 90° sharp creases have cos(45°) ≈ 0.707
    // >= 0.5 and keep minimum-area selection untouched).
    let avg_len = avg.norm();
    let min_cos = |na: Vector3<f32>, nb: Vector3<f32>| -> f32 {
        let la = na.norm();
        let lb = nb.norm();
        if !(avg_len > 0.0 && la > 0.0 && lb > 0.0) {
            return -1.0;
        }
        let ca = na.dot(&avg) / (la * avg_len);
        let cb = nb.dot(&avg) / (lb * avg_len);
        ca.min(cb)
    };
    let cos0 = min_cos(n0a, n0b);
    let cos1 = min_cos(n1a, n1b);

    // On folded quads (either candidate diagonal has dihedral >= 18°), check
    // both candidate triangulations against the exact implicit field `(f, ∇f)`
    // at their diagonal midpoints and triangle centroids so sharp creases pick
    // the on-crease diagonal instead of a smaller-area bevel chord shortcut.
    let unit_dot = |a: Vector3<f32>, b: Vector3<f32>| -> f32 {
        let la = a.norm();
        let lb = b.norm();
        if la > 0.0 && lb > 0.0 {
            a.dot(&b) / (la * lb)
        } else {
            -1.0
        }
    };
    let field_diag1 = if diag0_ok
        && diag1_ok
        && fold0_ok
        && fold1_ok
        && (unit_dot(n0a, n0b) < 0.95 || unit_dot(n1a, n1b) < 0.95)
    {
        let p64 = p.map(|q| [q[0] as f64, q[1] as f64, q[2] as f64]);
        let mid = |a: [f64; 3], b: [f64; 3]| {
            [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])]
        };
        let cent = |a: [f64; 3], b: [f64; 3], c: [f64; 3]| {
            [
                (a[0] + b[0] + c[0]) / 3.0,
                (a[1] + b[1] + c[1]) / 3.0,
                (a[2] + b[2] + c[2]) / 3.0,
            ]
        };
        let pts = [
            mid(p64[0], p64[2]),
            cent(p64[0], p64[1], p64[2]),
            cent(p64[0], p64[2], p64[3]),
            mid(p64[1], p64[3]),
            cent(p64[0], p64[1], p64[3]),
            cent(p64[1], p64[2], p64[3]),
        ];
        let mut xs = [0.0f32; 6];
        let mut ys = [0.0f32; 6];
        let mut zs = [0.0f32; 6];
        for i in 0..6 {
            let cc = transform.world_to_canon(pts[i]);
            xs[i] = cc[0];
            ys[i] = cc[1];
            zs[i] = cc[2];
        }
        let grads = feval.eval_grads(&xs, &ys, &zs);
        let sign = if reflected { -1.0f64 } else { 1.0f64 };
        let eval_tri = |nv: Vector3<f32>, g: fidget_core::types::Grad| -> Option<f64> {
            let nl = (nv.x as f64).hypot(nv.y as f64).hypot(nv.z as f64);
            if !(nl > 0.0) || !g.dx.is_finite() || !g.dy.is_finite() || !g.dz.is_finite() {
                return None;
            }
            let gw = transform.canon_grad_to_world([g.dx, g.dy, g.dz]);
            let gn = (gw[0] * gw[0] + gw[1] * gw[1] + gw[2] * gw[2]).sqrt();
            if !(gn > 1e-6) || !gn.is_finite() {
                return None;
            }
            Some(
                sign * ((nv.x as f64) * gw[0]
                    + (nv.y as f64) * gw[1]
                    + (nv.z as f64) * gw[2])
                    / (nl * gn),
            )
        };
        let eval_mid_err = |g: fidget_core::types::Grad| -> f64 {
            if !g.v.is_finite() || !g.dx.is_finite() || !g.dy.is_finite() || !g.dz.is_finite() {
                return 0.0;
            }
            let gw = transform.canon_grad_to_world([g.dx, g.dy, g.dz]);
            let gn = (gw[0] * gw[0] + gw[1] * gw[1] + gw[2] * gw[2]).sqrt();
            if gn > 1e-6 && gn.is_finite() {
                (g.v as f64).abs() / gn
            } else {
                0.0
            }
        };
        if let (Some(d0a), Some(d0b), Some(d1a), Some(d1b)) = (
            eval_tri(n0a, grads[1]),
            eval_tri(n0b, grads[2]),
            eval_tri(n1a, grads[4]),
            eval_tri(n1b, grads[5]),
        ) {
            let inv0 = usize::from(d0a <= 1e-3) + usize::from(d0b <= 1e-3);
            let inv1 = usize::from(d1a <= 1e-3) + usize::from(d1b <= 1e-3);
            let min0 = d0a.min(d0b);
            let min1 = d1a.min(d1b);
            let err0 = eval_mid_err(grads[0]);
            let err1 = eval_mid_err(grads[3]);
            if inv1 != inv0 {
                Some(inv1 < inv0)
            } else if min1 > min0 + 0.05 {
                Some(true)
            } else if min0 > min1 + 0.05 {
                Some(false)
            } else if err1 + 1e-4 < err0 * 0.5 {
                Some(true)
            } else if err0 + 1e-4 < err1 * 0.5 {
                Some(false)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let use_diag1 = if diag1_ok && !diag0_ok {
        true
    } else if diag0_ok && !diag1_ok {
        false
    } else if fold1_ok && !fold0_ok {
        true
    } else if fold0_ok && !fold1_ok {
        false
    } else if let Some(choice) = field_diag1 {
        choice
    } else if cos0 < 0.5 && cos1 > cos0 + 0.15 {
        true
    } else if cos1 < 0.5 && cos0 > cos1 + 0.15 {
        false
    } else {
        area1 < area0
    };

    if use_diag1 {
        emit(poly[0], poly[1], poly[3], neither_fold_free);
        emit(poly[1], poly[2], poly[3], neither_fold_free);
    } else {
        emit(poly[0], poly[1], poly[2], neither_fold_free);
        emit(poly[0], poly[2], poly[3], neither_fold_free);
    }
}

/// Checks welded `f32` edge topology (matching `tool/meshreview` / `inspectSTL`)
/// and detects isolated folded triangles (normal disagreeing by `>95°` with
/// `>=2` of its 3 welded 2-manifold edge neighbors).
fn find_bad_topo_and_fold_tris(
    verts: &[Vector3<f32>],
    tris: &[Vector3<usize>],
) -> (Vec<usize>, Vec<usize>) {
    type Key = [u32; 3];
    let mut edges: HashMap<(Key, Key), (u32, i32, ArrayVec<usize, 4>)> =
        HashMap::with_capacity(tris.len() * 3 / 2);

    let mut unit_normals: Vec<Option<[f64; 3]>> = Vec::with_capacity(tris.len());
    for (ti, tri) in tris.iter().enumerate() {
        let va = verts[tri.x];
        let vb = verts[tri.y];
        let vc = verts[tri.z];
        let a = [va.x as f64, va.y as f64, va.z as f64];
        let b = [vb.x as f64, vb.y as f64, vb.z as f64];
        let c = [vc.x as f64, vc.y as f64, vc.z as f64];
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let nx = ab[1] * ac[2] - ab[2] * ac[1];
        let ny = ab[2] * ac[0] - ab[0] * ac[2];
        let nz = ab[0] * ac[1] - ab[1] * ac[0];
        let nlen = (nx * nx + ny * ny + nz * nz).sqrt();
        unit_normals.push(if nlen > 0.0 && nlen.is_finite() {
            Some([nx / nlen, ny / nlen, nz / nlen])
        } else {
            None
        });

        let ks = [
            norm_f32_key([va.x, va.y, va.z]),
            norm_f32_key([vb.x, vb.y, vb.z]),
            norm_f32_key([vc.x, vc.y, vc.z]),
        ];
        for e in 0..3 {
            let mut u = ks[e];
            let mut w = ks[(e + 1) % 3];
            if u == w {
                continue;
            }
            let dir = if u < w {
                1
            } else {
                std::mem::swap(&mut u, &mut w);
                -1
            };
            let entry =
                edges.entry((u, w)).or_insert_with(|| (0, 0, ArrayVec::new()));
            entry.0 += 1;
            entry.1 += dir;
            if entry.2.len() < 4 {
                entry.2.push(ti);
            }
        }
    }

    let mut bad_topo = HashSet::new();
    let mut bad_nb_count = vec![0u8; tris.len()];
    for (_k, (uses, net, inc)) in edges {
        if uses != 2 || net != 0 {
            for ti in inc {
                bad_topo.insert(ti);
            }
        } else if inc.len() == 2 {
            let (t0, t1) = (inc[0], inc[1]);
            if let (Some(n0), Some(n1)) = (unit_normals[t0], unit_normals[t1]) {
                let dot = n0[0] * n1[0] + n0[1] * n1[1] + n0[2] * n1[2];
                if dot < FOLD_DIHEDRAL_COS {
                    bad_nb_count[t0] = bad_nb_count[t0].saturating_add(1);
                    bad_nb_count[t1] = bad_nb_count[t1].saturating_add(1);
                }
            }
        }
    }

    let mut out_topo: Vec<usize> = bad_topo.into_iter().collect();
    out_topo.sort_unstable();
    let out_folds: Vec<usize> = bad_nb_count
        .into_iter()
        .enumerate()
        .filter_map(|(ti, cnt)| if cnt >= 2 { Some(ti) } else { None })
        .collect();
    (out_topo, out_folds)
}

/// Evaluates `∇f` at every triangle centroid in batches and returns:
/// 1. `inverted`: triangles with `n_tri · unit_grad(centroid) <= 1e-3`
///    (always flagged regardless of sharpness).
/// 2. `smooth_tilted`: triangles tilted `> 60°` off `∇f(centroid)`
///    (`1e-3 < dot_unit < 0.5`) whose surrounding 3 vertex gradients AND
///    edge-adjacent neighbor centroid gradients are smoothly consistent with
///    `∇f(centroid)` (within `40°`), excluding genuine sharp CAD creases such
///    as 90° counterbore rims or 45° chamfers.
fn find_sdf_normal_defects<F: Function + RenderHints + Clone>(
    octree: &AdaptiveOctree,
    tri_owners: &[ArrayVec<usize, 4>],
    verts: &[Vector3<f32>],
    tris: &[Vector3<usize>],
    feval: &mut FieldEval<'_, F>,
) -> (Vec<usize>, Vec<usize>) {
    let transform = &octree.transform;
    if tris.is_empty() {
        return (Vec::new(), Vec::new());
    }
    const CHUNK: usize = 4096;
    let mut inverted = Vec::new();
    let mut steep_cands: Vec<(usize, [f64; 3])> = Vec::new();
    let mut xs = Vec::with_capacity(CHUNK);
    let mut ys = Vec::with_capacity(CHUNK);
    let mut zs = Vec::with_capacity(CHUNK);
    let mut xs32 = Vec::with_capacity(CHUNK);
    let mut ys32 = Vec::with_capacity(CHUNK);
    let mut zs32 = Vec::with_capacity(CHUNK);
    let mut diff32 = Vec::with_capacity(CHUNK);
    let mut normals = Vec::with_capacity(CHUNK);

    for start in (0..tris.len()).step_by(CHUNK) {
        let end = (start + CHUNK).min(tris.len());
        xs.clear();
        ys.clear();
        zs.clear();
        xs32.clear();
        ys32.clear();
        zs32.clear();
        diff32.clear();
        normals.clear();
        for (off, tri) in tris[start..end].iter().enumerate() {
            let va = verts[tri.x];
            let vb = verts[tri.y];
            let vc = verts[tri.z];
            let a = [va.x as f64, va.y as f64, va.z as f64];
            let b = [vb.x as f64, vb.y as f64, vb.z as f64];
            let c = [vc.x as f64, vc.y as f64, vc.z as f64];
            let cx64 = ((a[0] + b[0] + c[0]) / 3.0) as f32;
            let cy64 = ((a[1] + b[1] + c[1]) / 3.0) as f32;
            let cz64 = ((a[2] + b[2] + c[2]) / 3.0) as f32;
            xs.push(cx64);
            ys.push(cy64);
            zs.push(cz64);
            let cx32 = (va.x + vb.x + vc.x) / 3.0;
            let cy32 = (va.y + vb.y + vc.y) / 3.0;
            let cz32 = (va.z + vb.z + vc.z) / 3.0;
            if cx32.to_bits() != cx64.to_bits()
                || cy32.to_bits() != cy64.to_bits()
                || cz32.to_bits() != cz64.to_bits()
            {
                xs32.push(cx32);
                ys32.push(cy32);
                zs32.push(cz32);
                diff32.push(off);
            }
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            normals.push([
                ab[1] * ac[2] - ab[2] * ac[1],
                ab[2] * ac[0] - ab[0] * ac[2],
                ab[0] * ac[1] - ab[1] * ac[0],
            ]);
        }

        let grads = feval.eval_grads_world(&xs, &ys, &zs);
        let mut is_inv_chunk = vec![false; end - start];
        for (off, (n, g)) in normals.iter().zip(grads.iter()).enumerate() {
            if !g.dx.is_finite() || !g.dy.is_finite() || !g.dz.is_finite() {
                continue;
            }
            let gw = [g.dx as f64, g.dy as f64, g.dz as f64];
            let gnorm = (gw[0] * gw[0] + gw[1] * gw[1] + gw[2] * gw[2]).sqrt();
            if !(gnorm > 1e-6) || !gnorm.is_finite() {
                continue;
            }
            let gu = [gw[0] / gnorm, gw[1] / gnorm, gw[2] / gnorm];
            let dot = n[0] * gu[0] + n[1] * gu[1] + n[2] * gu[2];
            let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let dot_unit = if nl > 0.0 && nl.is_finite() {
                dot / nl
            } else {
                0.0
            };
            if !(dot_unit > 1e-3) {
                is_inv_chunk[off] = true;
                inverted.push(start + off);
            } else if dot_unit < SMOOTH_TILT_COS {
                let ti = start + off;
                // Exclude triangles owned by any cell containing a genuine
                // sharp crease or acute wedge (`min_normal_dot < SMOOTH_SHEET_NORMAL_COS`).
                let owners_smooth = tri_owners[ti].iter().all(|&cid| {
                    match &octree.nodes[cid].kind {
                        NodeKind::Leaf(leaf) => leaf
                            .sheets
                            .iter()
                            .all(|s| s.min_normal_dot >= SMOOTH_SHEET_NORMAL_COS),
                        _ => true,
                    }
                });
                if owners_smooth {
                    steep_cands.push((ti, gu));
                }
            }
        }
        // Also check f32-rounded centroids when they differ by 1 ULP from f64
        // centroids so razor-thin acute knife-edge triangles never straddle
        // the medial axis across f32 vs f64 downstream evaluators.
        if !diff32.is_empty() {
            let grads32 = feval.eval_grads_world(&xs32, &ys32, &zs32);
            for (&off, g) in diff32.iter().zip(grads32.iter()) {
                if is_inv_chunk[off]
                    || !g.dx.is_finite()
                    || !g.dy.is_finite()
                    || !g.dz.is_finite()
                {
                    continue;
                }
                let gw = [g.dx as f64, g.dy as f64, g.dz as f64];
                let gnorm =
                    (gw[0] * gw[0] + gw[1] * gw[1] + gw[2] * gw[2]).sqrt();
                if !(gnorm > 1e-6) || !gnorm.is_finite() {
                    continue;
                }
                let n = normals[off];
                let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                let dot_unit = if nl > 0.0 && nl.is_finite() {
                    (n[0] * gw[0] + n[1] * gw[1] + n[2] * gw[2]) / (nl * gnorm)
                } else {
                    0.0
                };
                if !(dot_unit > 1e-3) {
                    is_inv_chunk[off] = true;
                    inverted.push(start + off);
                }
            }
        }
    }

    if steep_cands.is_empty() {
        return (inverted, Vec::new());
    }

    // For the tiny handful of `60°..90°` candidates, look up their welded
    // edge-adjacent neighbor triangles and batch-evaluate `∇f` at each
    // candidate's 3 vertices and edge-neighbor centroids to distinguish true
    // smooth-region dents from genuine sharp CAD creases.
    type Key = [u32; 3];
    let mut cand_edges: HashMap<(Key, Key), ArrayVec<usize, 4>> =
        HashMap::with_capacity(steep_cands.len() * 3);
    for &(ti, _) in &steep_cands {
        let tri = tris[ti];
        let ks = [
            norm_f32_key([verts[tri.x].x, verts[tri.x].y, verts[tri.x].z]),
            norm_f32_key([verts[tri.y].x, verts[tri.y].y, verts[tri.y].z]),
            norm_f32_key([verts[tri.z].x, verts[tri.z].y, verts[tri.z].z]),
        ];
        for e in 0..3 {
            let mut u = ks[e];
            let mut w = ks[(e + 1) % 3];
            if u == w {
                continue;
            }
            if w < u {
                std::mem::swap(&mut u, &mut w);
            }
            cand_edges.entry((u, w)).or_default();
        }
    }
    for (ti, tri) in tris.iter().enumerate() {
        let ks = [
            norm_f32_key([verts[tri.x].x, verts[tri.x].y, verts[tri.x].z]),
            norm_f32_key([verts[tri.y].x, verts[tri.y].y, verts[tri.y].z]),
            norm_f32_key([verts[tri.z].x, verts[tri.z].y, verts[tri.z].z]),
        ];
        for e in 0..3 {
            let mut u = ks[e];
            let mut w = ks[(e + 1) % 3];
            if u == w {
                continue;
            }
            if w < u {
                std::mem::swap(&mut u, &mut w);
            }
            if let Some(inc) = cand_edges.get_mut(&(u, w)) {
                if inc.len() < 4 {
                    inc.push(ti);
                }
            }
        }
    }

    let mut qx: Vec<f32> = Vec::with_capacity(steep_cands.len() * 6);
    let mut qy: Vec<f32> = Vec::with_capacity(steep_cands.len() * 6);
    let mut qz: Vec<f32> = Vec::with_capacity(steep_cands.len() * 6);
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(steep_cands.len());

    for &(ti, _) in &steep_cands {
        let start_idx = qx.len();
        let tri = tris[ti];
        let v_ids = [tri.x, tri.y, tri.z];
        for &vid in &v_ids {
            let v = verts[vid];
            let cc = transform.world_to_canon([v.x as f64, v.y as f64, v.z as f64]);
            qx.push(cc[0]);
            qy.push(cc[1]);
            qz.push(cc[2]);
        }
        let ks = v_ids.map(|vid| {
            let v = verts[vid];
            norm_f32_key([v.x, v.y, v.z])
        });
        for e in 0..3 {
            let mut u = ks[e];
            let mut w = ks[(e + 1) % 3];
            if u == w {
                continue;
            }
            if w < u {
                std::mem::swap(&mut u, &mut w);
            }
            if let Some(inc) = cand_edges.get(&(u, w)) {
                if inc.len() == 2 {
                    let nb = if inc[0] == ti { inc[1] } else { inc[0] };
                    let nt = tris[nb];
                    let va = verts[nt.x];
                    let vb = verts[nt.y];
                    let vc = verts[nt.z];
                    let cent = [
                        (va.x as f64 + vb.x as f64 + vc.x as f64) / 3.0,
                        (va.y as f64 + vb.y as f64 + vc.y as f64) / 3.0,
                        (va.z as f64 + vb.z as f64 + vc.z as f64) / 3.0,
                    ];
                    let cc = transform.world_to_canon(cent);
                    qx.push(cc[0]);
                    qy.push(cc[1]);
                    qz.push(cc[2]);
                }
            }
        }
        spans.push((start_idx, qx.len()));
    }

    let mut qgrads = Vec::with_capacity(qx.len());
    for start in (0..qx.len()).step_by(CHUNK) {
        let end = (start + CHUNK).min(qx.len());
        qgrads.extend(feval.eval_grads(
            &qx[start..end],
            &qy[start..end],
            &qz[start..end],
        ));
    }

    let mut smooth_tilted = Vec::new();
    for (&(ti, gc), &(s0, s1)) in steep_cands.iter().zip(spans.iter()) {
        // First 3 samples are the 3 vertices; remaining are edge-neighbor centroids.
        let mut all_smooth = true;
        let mut v_grads = [[0.0f64; 3]; 3];
        for k in 0..3 {
            let g = qgrads[s0 + k];
            if !g.dx.is_finite() || !g.dy.is_finite() || !g.dz.is_finite() {
                all_smooth = false;
                break;
            }
            let gw = transform.canon_grad_to_world([g.dx, g.dy, g.dz]);
            let gn = (gw[0] * gw[0] + gw[1] * gw[1] + gw[2] * gw[2]).sqrt();
            if !(gn > 1e-6) || !gn.is_finite() {
                all_smooth = false;
                break;
            }
            let gu = [gw[0] / gn, gw[1] / gn, gw[2] / gn];
            v_grads[k] = gu;
            let dot = gc[0] * gu[0] + gc[1] * gu[1] + gc[2] * gu[2];
            if dot < SMOOTH_GRAD_CONSIST_COS {
                all_smooth = false;
                break;
            }
        }
        if all_smooth {
            for a in 0..3 {
                for b in (a + 1)..3 {
                    let dot = v_grads[a][0] * v_grads[b][0]
                        + v_grads[a][1] * v_grads[b][1]
                        + v_grads[a][2] * v_grads[b][2];
                    if dot < SMOOTH_GRAD_CONSIST_COS {
                        all_smooth = false;
                        break;
                    }
                }
            }
        }
        if all_smooth {
            for g in &qgrads[(s0 + 3)..s1] {
                if !g.dx.is_finite() || !g.dy.is_finite() || !g.dz.is_finite() {
                    continue;
                }
                let gw = transform.canon_grad_to_world([g.dx, g.dy, g.dz]);
                let gn = (gw[0] * gw[0] + gw[1] * gw[1] + gw[2] * gw[2]).sqrt();
                if !(gn > 1e-6) || !gn.is_finite() {
                    continue;
                }
                let gu = [gw[0] / gn, gw[1] / gn, gw[2] / gn];
                let dot = gc[0] * gu[0] + gc[1] * gu[1] + gc[2] * gu[2];
                if dot < SMOOTH_GRAD_CONSIST_COS {
                    all_smooth = false;
                    break;
                }
            }
        }
        if all_smooth {
            smooth_tilted.push(ti);
        }
    }

    (inverted, smooth_tilted)
}

/// Computes unit normal of a triangle given 3 `f32` vertex positions.
#[inline]
fn tri_unit_normal_f32(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> Option<[f64; 3]> {
    let ab = [
        b[0] as f64 - a[0] as f64,
        b[1] as f64 - a[1] as f64,
        b[2] as f64 - a[2] as f64,
    ];
    let ac = [
        c[0] as f64 - a[0] as f64,
        c[1] as f64 - a[1] as f64,
        c[2] as f64 - a[2] as f64,
    ];
    let nx = ab[1] * ac[2] - ab[2] * ac[1];
    let ny = ab[2] * ac[0] - ab[0] * ac[2];
    let nz = ab[0] * ac[1] - ab[1] * ac[0];
    let len = (nx * nx + ny * ny + nz * nz).sqrt();
    if len > 0.0 && len.is_finite() {
        Some([nx / len, ny / len, nz / len])
    } else {
        None
    }
}

/// Neighbor-aware cell-contained vertex optimization for flagged cells (`C ∈ S`)
/// implicated in any isolated fold (`>95°` vs `>=2` edge neighbors) or
/// SDF-normal inversion (`n_tri · ∇f(centroid) <= 0`).
///
/// Because every vertex `v_C` of a flagged cell `C ∈ S` is referenced ONLY by
/// cell-contained cone triangles strictly inside convex cell `C`, any candidate
/// interior position passing [`cell_cones_valid`] is mathematically guaranteed
/// to introduce zero inter-cell crossings, zero intra-cell crossings, zero
/// collapsed triangles, and zero topology regressions, while directly accounting
/// for actual mesh neighbor normals across all 6 faces of `C`.
fn optimize_flagged_cells_for_folds<F: Function + RenderHints + Clone>(
    octree: &AdaptiveOctree,
    flagged_cells: &HashSet<usize>,
    face_verts_2d: &mut HashMap<FaceCenterKey, [f32; 3]>,
    sheet_vid: &HashMap<(usize, u8), usize>,
    face_vid: &HashMap<FaceCenterKey, usize>,
    tri_owners: &[ArrayVec<usize, 4>],
    mesh: &mut Mesh,
    isolated_fold_tris: &[usize],
    inverted_tris: &[usize],
    smooth_tilted_tris: &[usize],
    feval: &mut FieldEval<'_, F>,
) -> usize {
    type Key = [u32; 3];
    let n_tris = mesh.triangles.len();

    // Map each mesh vertex index belonging to a flagged cell back to `(node_id, sheet_idx)`.
    let mut vid_to_flagged: HashMap<usize, (usize, u8)> = HashMap::new();
    for (&(node_id, sheet_idx), &vid) in sheet_vid {
        if flagged_cells.contains(&node_id) {
            vid_to_flagged.insert(vid, (node_id, sheet_idx));
        }
    }
    if vid_to_flagged.is_empty() {
        return 0;
    }

    // Build welded 2-manifold edge adjacency, unit normals, and per-vid incident tris.
    let mut tri_normals: Vec<Option<[f64; 3]>> = Vec::with_capacity(n_tris);
    let mut edges: HashMap<(Key, Key), ArrayVec<usize, 4>> =
        HashMap::with_capacity(n_tris * 3 / 2);
    let mut vid_tris: HashMap<usize, ArrayVec<usize, 32>> = HashMap::new();

    for (ti, tri) in mesh.triangles.iter().enumerate() {
        let va = mesh.vertices[tri.x];
        let vb = mesh.vertices[tri.y];
        let vc = mesh.vertices[tri.z];
        tri_normals.push(tri_unit_normal_f32(
            [va.x, va.y, va.z],
            [vb.x, vb.y, vb.z],
            [vc.x, vc.y, vc.z],
        ));
        for v in [tri.x, tri.y, tri.z] {
            if vid_to_flagged.contains_key(&v) {
                let list = vid_tris.entry(v).or_default();
                if list.len() < 32 {
                    list.push(ti);
                }
            }
        }
        let ks = [
            norm_f32_key([va.x, va.y, va.z]),
            norm_f32_key([vb.x, vb.y, vb.z]),
            norm_f32_key([vc.x, vc.y, vc.z]),
        ];
        for e in 0..3 {
            let mut u = ks[e];
            let mut w = ks[(e + 1) % 3];
            if u == w {
                continue;
            }
            if w < u {
                std::mem::swap(&mut u, &mut w);
            }
            let inc = edges.entry((u, w)).or_default();
            if inc.len() < 4 {
                inc.push(ti);
            }
        }
    }

    // Per-triangle 3 edge neighbors `[nb_of_edge_01, nb_of_edge_12, nb_of_edge_20]`.
    let mut tri_edge_nbs: Vec<[Option<usize>; 3]> = vec![[None; 3]; n_tris];
    for (ti, tri) in mesh.triangles.iter().enumerate() {
        let vs = [mesh.vertices[tri.x], mesh.vertices[tri.y], mesh.vertices[tri.z]];
        let ks = vs.map(|v| norm_f32_key([v.x, v.y, v.z]));
        for e in 0..3 {
            let mut u = ks[e];
            let mut w = ks[(e + 1) % 3];
            if u == w {
                continue;
            }
            if w < u {
                std::mem::swap(&mut u, &mut w);
            }
            if let Some(inc) = edges.get(&(u, w)) {
                if inc.len() == 2 {
                    tri_edge_nbs[ti][e] =
                        Some(if inc[0] == ti { inc[1] } else { inc[0] });
                }
            }
        }
    }

    let clamp_local = |p: [f64; 3]| -> [f64; 3] {
        [
            p[0].clamp(1e-4, 1.0 - 1e-4),
            p[1].clamp(1e-4, 1.0 - 1e-4),
            p[2].clamp(1e-4, 1.0 - 1e-4),
        ]
    };

    let mut total_moved = 0usize;
    let mut cur_folds: Vec<usize> = isolated_fold_tris.to_vec();
    let mut cur_invs: Vec<usize> = inverted_tris.to_vec();
    let mut cur_smooth_tilts: Vec<usize> = smooth_tilted_tris.to_vec();

    for sweep in 0..6 {
        if sweep > 0 {
            let (_, isf) =
                find_bad_topo_and_fold_tris(&mesh.vertices, &mesh.triangles);
            let (inv, smt) = find_sdf_normal_defects(
                octree,
                tri_owners,
                &mesh.vertices,
                &mesh.triangles,
                feval,
            );
            if isf.is_empty() && inv.is_empty() && smt.is_empty() {
                break;
            }
            cur_folds = isf;
            cur_invs = inv;
            cur_smooth_tilts = smt;
        }

        let mut targets_set: HashSet<(usize, u8)> = HashSet::new();
        let mut consider_tri = |ti: usize| {
            let tri = mesh.triangles[ti];
            for v in [tri.x, tri.y, tri.z] {
                if let Some(&pair) = vid_to_flagged.get(&v) {
                    targets_set.insert(pair);
                }
            }
        };
        for &ti in cur_folds
            .iter()
            .chain(cur_invs.iter())
            .chain(cur_smooth_tilts.iter())
        {
            consider_tri(ti);
            for nb in tri_edge_nbs[ti].into_iter().flatten() {
                consider_tri(nb);
            }
        }
        if targets_set.is_empty() {
            break;
        }
        let mut targets: Vec<(usize, u8)> = targets_set.into_iter().collect();
        targets.sort_unstable();

        let mut sweep_moved = 0usize;

        for &(node_id, sheet_idx) in &targets {
            let Some(&vid) = sheet_vid.get(&(node_id, sheet_idx)) else {
                continue;
            };
            let Some(cone_tris) = vid_tris.get(&vid) else {
                continue;
            };
            if cone_tris.is_empty() {
                continue;
            }
            let node = &octree.nodes[node_id];
            let NodeKind::Leaf(leaf) = &node.kind else {
                continue;
            };
            let depth = node.depth;
            let coord = node.coord;
            let k = leaf.sheets.len();
            let sidx = sheet_idx as usize;
            let is_smooth_sheet =
                leaf.sheets[sidx].min_normal_dot >= SMOOTH_SHEET_NORMAL_COS;
            let world_h = octree.transform.cell_size(depth);

            // Gather boundary loops & current sheet positions for exact
            // intra-cell non-crossing certification (`cell_cones_valid`).
            let loops_f32 = build_cell_loops_f32(
                octree,
                depth,
                coord,
                leaf,
                Some(&*face_verts_2d),
            );
            let mut cur_vs_f32 = ArrayVec::<[f32; 3], 4>::new();
            let mut loop_locals = ArrayVec::<[f64; 3], 12>::new();
            for (r, sh) in leaf.sheets.iter().enumerate() {
                if r == sidx {
                    for &e in &sh.loop_edges {
                        let ek = octree.edge_key(depth, coord, e);
                        let ec = octree.edges.get(&ek).unwrap();
                        loop_locals.push(local_edge_point(e, ec.t));
                    }
                }
                let rv = match sheet_vid.get(&(node_id, r as u8)) {
                    Some(&rvid) => {
                        let v = mesh.vertices[rvid];
                        [v.x, v.y, v.z]
                    }
                    None => sh.world_pos_f32,
                };
                cur_vs_f32.push(rv);
            }

            // Map each cone triangle's local structure: which vertex slot holds
            // `vid`, its fixed opposite edge endpoints, its spoke neighbors
            // inside `cone_tris`, and its external neighbor across the face.
            struct ConeTriInfo {
                ti: usize,
                v_slot: u8,
                other_a: [f32; 3],
                other_b: [f32; 3],
                spoke_nbs: ArrayVec<usize, 2>,
                ext_nb: Option<([f64; 3], u8)>, // (ext_normal, ext_other_bad_edges)
            }

            let mut cone_infos = ArrayVec::<ConeTriInfo, 32>::new();
            for &ti in cone_tris {
                let tri = mesh.triangles[ti];
                let (v_slot, ea, eb, ext_edge_idx) = if tri.x == vid {
                    (0u8, tri.y, tri.z, 1usize)
                } else if tri.y == vid {
                    (1u8, tri.z, tri.x, 2usize)
                } else {
                    (2u8, tri.x, tri.y, 0usize)
                };
                let pa = mesh.vertices[ea];
                let pb = mesh.vertices[eb];

                let mut spoke_nbs = ArrayVec::<usize, 2>::new();
                for e in 0..3 {
                    if e == ext_edge_idx {
                        continue;
                    }
                    if let Some(nb_ti) = tri_edge_nbs[ti][e] {
                        if let Some(pos) =
                            cone_tris.iter().position(|&x| x == nb_ti)
                        {
                            if spoke_nbs.len() < 2 {
                                spoke_nbs.push(pos);
                            }
                        }
                    }
                }

                let ext_nb = tri_edge_nbs[ti][ext_edge_idx].and_then(|ext_ti| {
                    let en = tri_normals[ext_ti]?;
                    // Count how many of `ext_ti`'s OTHER 2 edges are >95°.
                    let mut other_bad = 0u8;
                    for e in 0..3 {
                        if let Some(nb2) = tri_edge_nbs[ext_ti][e] {
                            if nb2 == ti {
                                continue;
                            }
                            if let Some(n2) = tri_normals[nb2] {
                                let d = en[0] * n2[0]
                                    + en[1] * n2[1]
                                    + en[2] * n2[2];
                                if d < FOLD_DIHEDRAL_COS {
                                    other_bad = other_bad.saturating_add(1);
                                }
                            }
                        }
                    }
                    Some((en, other_bad))
                });

                cone_infos.push(ConeTriInfo {
                    ti,
                    v_slot,
                    other_a: [pa.x, pa.y, pa.z],
                    other_b: [pb.x, pb.y, pb.z],
                    spoke_nbs,
                    ext_nb,
                });
            }

            let qef_local = leaf.sheets[sidx].local_pos;
            let cur_world = cur_vs_f32[sidx];
            let cur_canon = octree.transform.world_to_canon([
                cur_world[0] as f64,
                cur_world[1] as f64,
                cur_world[2] as f64,
            ]);
            let cell_scale = (1u64 << depth) as f64 * 0.5;
            let cur_local = clamp_local([
                (cur_canon[0] as f64 + 1.0) * cell_scale - coord[0] as f64,
                (cur_canon[1] as f64 + 1.0) * cell_scale - coord[1] as f64,
                (cur_canon[2] as f64 + 1.0) * cell_scale - coord[2] as f64,
            ]);

            #[derive(Copy, Clone)]
            struct Score {
                n_inv: usize,
                n_smooth_tilt: usize,
                n_fold: usize,
                penalty: f64,
                min_sdf_cos: f64,
                min_edge_cos: f64,
                surf_err_v: f64,
            }
            let is_better = |a: Score, b: Score| -> bool {
                if a.n_inv != b.n_inv {
                    return a.n_inv < b.n_inv;
                }
                if a.n_smooth_tilt != b.n_smooth_tilt {
                    return a.n_smooth_tilt < b.n_smooth_tilt;
                }
                if a.n_fold != b.n_fold {
                    return a.n_fold < b.n_fold;
                }
                a.penalty + 1e-6 < b.penalty
            };

            let eval_cand =
                |local: [f64; 3],
                 p_f32_override: Option<[f32; 3]>,
                 feval: &mut FieldEval<'_, F>|
                 -> Option<([f32; 3], Score, ArrayVec<[f64; 3], 32>)> {
                    let p_f32 = p_f32_override.unwrap_or_else(|| {
                        octree
                            .transform
                            .cell_local_to_world_f32(depth, coord, local)
                    });
                    let mut cand_vs = cur_vs_f32.clone();
                    cand_vs[sidx] = p_f32;
                    if !cell_cones_valid(&loops_f32, &cand_vs) {
                        return None;
                    }

                    let mut cand_norms = ArrayVec::<[f64; 3], 32>::new();
                    let mut xs = ArrayVec::<f32, 65>::new();
                    let mut ys = ArrayVec::<f32, 65>::new();
                    let mut zs = ArrayVec::<f32, 65>::new();

                    for info in &cone_infos {
                        let (a, b, c) = match info.v_slot {
                            0 => (p_f32, info.other_a, info.other_b),
                            1 => (info.other_b, p_f32, info.other_a),
                            _ => (info.other_a, info.other_b, p_f32),
                        };
                        let n = tri_unit_normal_f32(a, b, c)?;
                        cand_norms.push(n);
                        xs.push(((a[0] as f64 + b[0] as f64 + c[0] as f64) / 3.0) as f32);
                        ys.push(((a[1] as f64 + b[1] as f64 + c[1] as f64) / 3.0) as f32);
                        zs.push(((a[2] as f64 + b[2] as f64 + c[2] as f64) / 3.0) as f32);
                    }
                    // Also evaluate f32-rounded centroids in the same batch so
                    // acute knife-edge triangles stay aligned under both f64
                    // and f32 centroid evaluators.
                    for info in &cone_infos {
                        let (a, b, c) = match info.v_slot {
                            0 => (p_f32, info.other_a, info.other_b),
                            1 => (info.other_b, p_f32, info.other_a),
                            _ => (info.other_a, info.other_b, p_f32),
                        };
                        xs.push((a[0] + b[0] + c[0]) / 3.0);
                        ys.push((a[1] + b[1] + c[1]) / 3.0);
                        zs.push((a[2] + b[2] + c[2]) / 3.0);
                    }
                    // Append the candidate vertex itself so we measure |f(v)|
                    // in the exact same batched world-space gradient call.
                    xs.push(p_f32[0]);
                    ys.push(p_f32[1]);
                    zs.push(p_f32[2]);

                    let grads = feval.eval_grads_world(&xs, &ys, &zs);
                    let m = cand_norms.len();
                    let gv = grads[2 * m];
                    let gv_norm = ((gv.dx as f64).powi(2)
                        + (gv.dy as f64).powi(2)
                        + (gv.dz as f64).powi(2))
                    .sqrt();
                    let surf_err_v = if gv.v.is_finite()
                        && gv_norm.is_finite()
                        && gv_norm > 1e-12
                    {
                        (gv.v as f64).abs() / (gv_norm * world_h)
                    } else {
                        0.0
                    };

                    let mut n_inv = 0usize;
                    let mut n_smooth_tilt = 0usize;
                    let mut min_sdf_cos = 1.0f64;
                    for (idx, n) in cand_norms.iter().enumerate() {
                        let mut worst_dot = 2.0f64;
                        for &g in &[grads[idx], grads[m + idx]] {
                            if !g.dx.is_finite()
                                || !g.dy.is_finite()
                                || !g.dz.is_finite()
                            {
                                continue;
                            }
                            let gw = [g.dx as f64, g.dy as f64, g.dz as f64];
                            let gnorm = (gw[0] * gw[0]
                                + gw[1] * gw[1]
                                + gw[2] * gw[2])
                                .sqrt();
                            if !(gnorm > 1e-6) || !gnorm.is_finite() {
                                continue;
                            }
                            let dot_u = (n[0] * gw[0]
                                + n[1] * gw[1]
                                + n[2] * gw[2])
                                / gnorm;
                            worst_dot = worst_dot.min(dot_u);
                        }
                        if worst_dot > 1.5 {
                            continue;
                        }
                        if !(worst_dot > 1e-3) {
                            n_inv += 1;
                        } else if is_smooth_sheet && worst_dot < SMOOTH_TILT_COS {
                            n_smooth_tilt += 1;
                        }
                        if worst_dot < min_sdf_cos {
                            min_sdf_cos = worst_dot;
                        }
                    }

                    let mut n_fold = 0usize;
                    let mut min_edge_cos = 1.0f64;
                    let mut edge_jump_sum = 0.0f64;
                    let mut edge_jump_cnt = 0usize;
                    for (i, info) in cone_infos.iter().enumerate() {
                        let ni = cand_norms[i];
                        let mut bad_i = 0u8;
                        for &j in &info.spoke_nbs {
                            let nj = cand_norms[j];
                            let d =
                                ni[0] * nj[0] + ni[1] * nj[1] + ni[2] * nj[2];
                            if d < FOLD_DIHEDRAL_COS {
                                bad_i = bad_i.saturating_add(1);
                            }
                            if d < min_edge_cos {
                                min_edge_cos = d;
                            }
                            edge_jump_sum += (1.0 - d).max(0.0);
                            edge_jump_cnt += 1;
                        }
                        if let Some((en, ext_other_bad)) = info.ext_nb {
                            let d =
                                ni[0] * en[0] + ni[1] * en[1] + ni[2] * en[2];
                            if d < FOLD_DIHEDRAL_COS {
                                bad_i = bad_i.saturating_add(1);
                                if ext_other_bad >= 1 {
                                    n_fold += 1;
                                }
                            } else if ext_other_bad >= 2 {
                                n_fold += 1;
                            }
                            if d < min_edge_cos {
                                min_edge_cos = d;
                            }
                            edge_jump_sum += (1.0 - d).max(0.0);
                            edge_jump_cnt += 1;
                        }
                        if bad_i >= 2 {
                            n_fold += 1;
                        }
                    }

                    let dq = (local[0] - qef_local[0]).powi(2)
                        + (local[1] - qef_local[1]).powi(2)
                        + (local[2] - qef_local[2]).powi(2);
                    let mean_edge_jump = if edge_jump_cnt > 0 {
                        edge_jump_sum / (edge_jump_cnt as f64)
                    } else {
                        0.0
                    };
                    let penalty = if is_smooth_sheet {
                        let sdf_def = (0.60 - min_sdf_cos).max(0.0);
                        let edge_def = (0.94 - min_edge_cos).max(0.0);
                        4.0 * sdf_def
                            + 2.5 * edge_def
                            + 1.5 * mean_edge_jump
                            + 12.0 * surf_err_v
                            + 0.02 * dq
                    } else {
                        let sdf_def = (0.25 - min_sdf_cos).max(0.0);
                        let edge_def = (0.05 - min_edge_cos).max(0.0);
                        4.0 * sdf_def
                            + 2.0 * edge_def
                            + 0.25 * surf_err_v
                            + 0.02 * dq
                    };

                    Some((
                        p_f32,
                        Score {
                            n_inv,
                            n_smooth_tilt,
                            n_fold,
                            penalty,
                            min_sdf_cos,
                            min_edge_cos,
                            surf_err_v,
                        },
                        cand_norms,
                    ))
                };

            let Some((cur_p, cur_score, cur_norms)) =
                eval_cand(cur_local, Some(cur_world), feval)
            else {
                continue;
            };
            if cur_score.n_inv == 0
                && cur_score.n_smooth_tilt == 0
                && cur_score.n_fold == 0
                && (!is_smooth_sheet || cur_score.surf_err_v <= 0.002)
            {
                continue;
            }

            let mut best_local = cur_local;
            let mut best_p = cur_p;
            let mut best_score = cur_score;
            let mut best_norms = cur_norms;

            let try_point =
                |cand: [f64; 3],
                 best_local: &mut [f64; 3],
                 best_p: &mut [f32; 3],
                 best_score: &mut Score,
                 best_norms: &mut ArrayVec<[f64; 3], 32>,
                 feval: &mut FieldEval<'_, F>| {
                    let c = clamp_local(cand);
                    if let Some((pf, sc, nms)) = eval_cand(c, None, feval) {
                        if is_better(sc, *best_score) {
                            *best_local = c;
                            *best_p = pf;
                            *best_score = sc;
                            *best_norms = nms;
                        }
                    }
                };

            // Phase A: Structured probes (loop centroid, QEF axis-unclamping,
            // cell center, loop midpoints, and 3x3x3 interior lattice).
            let mut csum = [0.0f64; 3];
            for &lp in &loop_locals {
                csum[0] += lp[0];
                csum[1] += lp[1];
                csum[2] += lp[2];
            }
            let inv_m = 1.0 / (loop_locals.len().max(1) as f64);
            let centroid = [csum[0] * inv_m, csum[1] * inv_m, csum[2] * inv_m];

            let proj_qef =
                newton_project_local(depth, coord, qef_local, 1e-3, feval);
            let proj_cent =
                newton_project_local(depth, coord, centroid, 1e-3, feval);
            let proj_cur =
                newton_project_local(depth, coord, cur_local, 1e-3, feval);

            let seeds = [
                proj_qef,
                proj_cent,
                proj_cur,
                qef_local,
                centroid,
                [0.5, 0.5, 0.5],
                [0.5, qef_local[1], qef_local[2]],
                [qef_local[0], 0.5, qef_local[2]],
                [qef_local[0], qef_local[1], 0.5],
                [0.5, 0.5, qef_local[2]],
                [0.5, qef_local[1], 0.5],
                [qef_local[0], 0.5, 0.5],
                [0.5, centroid[1], centroid[2]],
                [centroid[0], 0.5, centroid[2]],
                [centroid[0], centroid[1], 0.5],
            ];
            for s in seeds {
                try_point(
                    s,
                    &mut best_local,
                    &mut best_p,
                    &mut best_score,
                    &mut best_norms,
                    feval,
                );
            }

            // Blends from loop crossings toward cell center (targets thin wedges).
            let m = loop_locals.len();
            for i in 0..m {
                let p0 = loop_locals[i];
                let p1 = loop_locals[(i + m / 2) % m];
                let mid = [
                    0.5 * (p0[0] + p1[0]),
                    0.5 * (p0[1] + p1[1]),
                    0.5 * (p0[2] + p1[2]),
                ];
                let nudged = [
                    0.85 * mid[0] + 0.15 * 0.5,
                    0.85 * mid[1] + 0.15 * 0.5,
                    0.85 * mid[2] + 0.15 * 0.5,
                ];
                try_point(
                    nudged,
                    &mut best_local,
                    &mut best_p,
                    &mut best_score,
                    &mut best_norms,
                    feval,
                );
            }

            // 3x3x3 interior lattice.
            const GRID: [f64; 3] = [0.15, 0.5, 0.85];
            for &gx in &GRID {
                for &gy in &GRID {
                    for &gz in &GRID {
                        try_point(
                            [gx, gy, gz],
                            &mut best_local,
                            &mut best_p,
                            &mut best_score,
                            &mut best_norms,
                            feval,
                        );
                    }
                }
            }

            // Phase B: Local pattern-search refinement around best candidate.
            const DIRS: [[f64; 3]; 18] = [
                [1.0, 0.0, 0.0],
                [-1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, -1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, -1.0],
                [1.0, 1.0, 0.0],
                [1.0, -1.0, 0.0],
                [-1.0, 1.0, 0.0],
                [-1.0, -1.0, 0.0],
                [1.0, 0.0, 1.0],
                [1.0, 0.0, -1.0],
                [-1.0, 0.0, 1.0],
                [-1.0, 0.0, -1.0],
                [0.0, 1.0, 1.0],
                [0.0, 1.0, -1.0],
                [0.0, -1.0, 1.0],
                [0.0, -1.0, -1.0],
            ];
            for &step in &[0.18, 0.09, 0.045, 0.02, 0.008, 0.002, 0.0005] {
                if best_score.n_inv == 0
                    && best_score.n_smooth_tilt == 0
                    && best_score.n_fold == 0
                    && (!is_smooth_sheet || best_score.surf_err_v <= 0.002)
                    && best_score.min_sdf_cos
                        > if is_smooth_sheet { 0.60 } else { 0.25 }
                    && best_score.min_edge_cos
                        > if is_smooth_sheet { 0.94 } else { 0.05 }
                {
                    break;
                }
                let origin = best_local;
                for d in DIRS {
                    try_point(
                        [
                            origin[0] + step * d[0],
                            origin[1] + step * d[1],
                            origin[2] + step * d[2],
                        ],
                        &mut best_local,
                        &mut best_p,
                        &mut best_score,
                        &mut best_norms,
                        feval,
                    );
                }
            }

            // Final on-surface Newton snap within the visibility kernel for
            // smooth sheets.
            if is_smooth_sheet {
                let proj_best =
                    newton_project_local(depth, coord, best_local, 1e-3, feval);
                for &blend in &[1.0, 0.5] {
                    try_point(
                        [
                            best_local[0]
                                + blend * (proj_best[0] - best_local[0]),
                            best_local[1]
                                + blend * (proj_best[1] - best_local[1]),
                            best_local[2]
                                + blend * (proj_best[2] - best_local[2]),
                        ],
                        &mut best_local,
                        &mut best_p,
                        &mut best_score,
                        &mut best_norms,
                        feval,
                    );
                }
            }

            if best_p != cur_p {
                mesh.vertices[vid] = Vector3::new(best_p[0], best_p[1], best_p[2]);
                for (info, &n) in cone_infos.iter().zip(best_norms.iter()) {
                    tri_normals[info.ti] = Some(n);
                }
                sweep_moved += 1;
                total_moved += 1;
            }
            let _ = k;
        }

        // Optimize any demand-split 2D face vertices touching defective tris.
        if !face_vid.is_empty() {
            let mut defect_set: HashSet<usize> = HashSet::with_capacity(
                cur_folds.len() + cur_invs.len() + cur_smooth_tilts.len(),
            );
            defect_set.extend(cur_folds.iter().copied());
            defect_set.extend(cur_invs.iter().copied());
            defect_set.extend(cur_smooth_tilts.iter().copied());

            let mut face_targets: Vec<(usize, FaceCenterKey)> = face_vid
                .iter()
                .map(|(&fkey, &fvid)| (fvid, fkey))
                .collect();
            face_targets.sort_unstable_by_key(|&(fvid, _)| fvid);

            for (fvid, fkey) in face_targets {
                let mut f_tris = ArrayVec::<usize, 8>::new();
                for (ti, tri) in mesh.triangles.iter().enumerate() {
                    if tri.x == fvid || tri.y == fvid || tri.z == fvid {
                        if f_tris.len() < 8 {
                            f_tris.push(ti);
                        }
                    }
                }
                if f_tris.is_empty() {
                    continue;
                }
                let touches_defect = f_tris.iter().any(|&ti| {
                    defect_set.contains(&ti)
                        || tri_edge_nbs[ti]
                            .into_iter()
                            .flatten()
                            .any(|nb| defect_set.contains(&nb))
                });
                if !touches_defect {
                    continue;
                }

                // Collect the (up to 2) owning cells sharing this split face.
                let mut owners = ArrayVec::<usize, 2>::new();
                for &ti in &f_tris {
                    for &cid in &tri_owners[ti] {
                        if !owners.contains(&cid) && owners.len() < 2 {
                            owners.push(cid);
                        }
                    }
                }
                let cur_pf = {
                    let v = mesh.vertices[fvid];
                    [v.x, v.y, v.z]
                };
                let cur_pf_key = norm_f32_key(cur_pf);

                struct OwnerCheck {
                    loops: ArrayVec<CellLoopPts, 4>,
                    vs: ArrayVec<[f32; 3], 4>,
                    pf_slots: ArrayVec<(usize, usize), 2>,
                }
                let mut owner_checks = ArrayVec::<OwnerCheck, 2>::new();
                for &cid in &owners {
                    let node = &octree.nodes[cid];
                    let NodeKind::Leaf(leaf) = &node.kind else {
                        continue;
                    };
                    let loops = build_cell_loops_f32(
                        octree,
                        node.depth,
                        node.coord,
                        leaf,
                        Some(&*face_verts_2d),
                    );
                    let mut vs = ArrayVec::<[f32; 3], 4>::new();
                    for r in 0..leaf.sheets.len() {
                        let rv = match sheet_vid.get(&(cid, r as u8)) {
                            Some(&rvid) => {
                                let v = mesh.vertices[rvid];
                                [v.x, v.y, v.z]
                            }
                            None => leaf.sheets[r].world_pos_f32,
                        };
                        vs.push(rv);
                    }
                    let mut pf_slots = ArrayVec::<(usize, usize), 2>::new();
                    for (si, lp) in loops.iter().enumerate() {
                        for (pi, &pt) in lp.iter().enumerate() {
                            if norm_f32_key(pt) == cur_pf_key
                                && pf_slots.len() < 2
                            {
                                pf_slots.push((si, pi));
                            }
                        }
                    }
                    owner_checks.push(OwnerCheck {
                        loops,
                        vs,
                        pf_slots,
                    });
                }

                struct FaceTriInfo {
                    ti: usize,
                    v_slot: u8,
                    other_a: [f32; 3],
                    other_b: [f32; 3],
                    inner_nbs: ArrayVec<usize, 3>,
                    ext_nbs: ArrayVec<([f64; 3], u8), 3>,
                }
                let mut ft_infos = ArrayVec::<FaceTriInfo, 8>::new();
                for &ti in &f_tris {
                    let tri = mesh.triangles[ti];
                    let (v_slot, ea, eb) = if tri.x == fvid {
                        (0u8, tri.y, tri.z)
                    } else if tri.y == fvid {
                        (1u8, tri.z, tri.x)
                    } else {
                        (2u8, tri.x, tri.y)
                    };
                    let pa = mesh.vertices[ea];
                    let pb = mesh.vertices[eb];
                    let mut inner_nbs = ArrayVec::<usize, 3>::new();
                    let mut ext_nbs = ArrayVec::<([f64; 3], u8), 3>::new();
                    for e in 0..3 {
                        let Some(nb_ti) = tri_edge_nbs[ti][e] else {
                            continue;
                        };
                        if let Some(pos) =
                            f_tris.iter().position(|&x| x == nb_ti)
                        {
                            inner_nbs.push(pos);
                        } else if let Some(en) = tri_normals[nb_ti] {
                            let mut other_bad = 0u8;
                            for e2 in 0..3 {
                                if let Some(nb2) = tri_edge_nbs[nb_ti][e2] {
                                    if nb2 == ti {
                                        continue;
                                    }
                                    if let Some(n2) = tri_normals[nb2] {
                                        let d = en[0] * n2[0]
                                            + en[1] * n2[1]
                                            + en[2] * n2[2];
                                        if d < FOLD_DIHEDRAL_COS {
                                            other_bad =
                                                other_bad.saturating_add(1);
                                        }
                                    }
                                }
                            }
                            ext_nbs.push((en, other_bad));
                        }
                    }
                    ft_infos.push(FaceTriInfo {
                        ti,
                        v_slot,
                        other_a: [pa.x, pa.y, pa.z],
                        other_b: [pb.x, pb.y, pb.z],
                        inner_nbs,
                        ext_nbs,
                    });
                }

                let axis = fkey.axis as usize;
                let u_ax = (axis + 1) % 3;
                let v_ax = (axis + 2) % 3;
                let origin = fkey.origin.unpack();
                let shift = octree.d_grid - fkey.depth;
                let inv = 1.0 / ((1u64 << fkey.depth) as f64);

                let uv_to_f32 = |us: f64, vs: f64| -> [f32; 3] {
                    let mut np = [
                        (origin[0] >> shift) as f64 * inv,
                        (origin[1] >> shift) as f64 * inv,
                        (origin[2] >> shift) as f64 * inv,
                    ];
                    np[u_ax] += us * inv;
                    np[v_ax] += vs * inv;
                    let w = octree.transform.norm_to_world(np);
                    normalize_zero_f32([w[0] as f32, w[1] as f32, w[2] as f32])
                };

                // Recover current `(u, v)` on face `fkey`.
                let cur_canon = octree.transform.world_to_canon([
                    cur_pf[0] as f64,
                    cur_pf[1] as f64,
                    cur_pf[2] as f64,
                ]);
                let cell_scale = (1u64 << fkey.depth) as f64 * 0.5;
                let cur_uv = [
                    ((cur_canon[u_ax] as f64 + 1.0) * cell_scale
                        - (origin[u_ax] >> shift) as f64)
                        .clamp(1e-4, 1.0 - 1e-4),
                    ((cur_canon[v_ax] as f64 + 1.0) * cell_scale
                        - (origin[v_ax] >> shift) as f64)
                        .clamp(1e-4, 1.0 - 1e-4),
                ];

                #[derive(Copy, Clone)]
                struct FScore {
                    n_inv: usize,
                    n_smooth_tilt: usize,
                    n_fold: usize,
                    penalty: f64,
                }
                let f_better = |a: FScore, b: FScore| -> bool {
                    if a.n_inv != b.n_inv {
                        return a.n_inv < b.n_inv;
                    }
                    if a.n_smooth_tilt != b.n_smooth_tilt {
                        return a.n_smooth_tilt < b.n_smooth_tilt;
                    }
                    if a.n_fold != b.n_fold {
                        return a.n_fold < b.n_fold;
                    }
                    a.penalty + 1e-6 < b.penalty
                };

                let face_owners_smooth = owners.iter().all(|&cid| {
                    match &octree.nodes[cid].kind {
                        NodeKind::Leaf(leaf) => leaf
                            .sheets
                            .iter()
                            .all(|s| s.min_normal_dot >= SMOOTH_SHEET_NORMAL_COS),
                        _ => true,
                    }
                });
                let eval_face_cand = |us: f64,
                                      vs: f64,
                                      pf_override: Option<[f32; 3]>,
                                      feval: &mut FieldEval<'_, F>|
                 -> Option<([f32; 3], FScore, ArrayVec<[f64; 3], 8>)> {
                    let pf = pf_override.unwrap_or_else(|| uv_to_f32(us, vs));
                    let kpf = norm_f32_key(pf);
                    for oc in &owner_checks {
                        let mut loops = oc.loops.clone();
                        for &(si, pi) in &oc.pf_slots {
                            let lp = &mut loops[si];
                            // Must stay distinct from adjacent loop vertices.
                            let m = lp.len();
                            if norm_f32_key(lp[(pi + m - 1) % m]) == kpf
                                || norm_f32_key(lp[(pi + 1) % m]) == kpf
                            {
                                return None;
                            }
                            lp[pi] = pf;
                        }
                        if !cell_cones_valid(&loops, &oc.vs) {
                            return None;
                        }
                    }

                    let mut cand_norms = ArrayVec::<[f64; 3], 8>::new();
                    let mut xs = ArrayVec::<f32, 17>::new();
                    let mut ys = ArrayVec::<f32, 17>::new();
                    let mut zs = ArrayVec::<f32, 17>::new();
                    for info in &ft_infos {
                        let (a, b, c) = match info.v_slot {
                            0 => (pf, info.other_a, info.other_b),
                            1 => (info.other_b, pf, info.other_a),
                            _ => (info.other_a, info.other_b, pf),
                        };
                        let n = tri_unit_normal_f32(a, b, c)?;
                        cand_norms.push(n);
                        xs.push(((a[0] as f64 + b[0] as f64 + c[0] as f64) / 3.0) as f32);
                        ys.push(((a[1] as f64 + b[1] as f64 + c[1] as f64) / 3.0) as f32);
                        zs.push(((a[2] as f64 + b[2] as f64 + c[2] as f64) / 3.0) as f32);
                    }
                    for info in &ft_infos {
                        let (a, b, c) = match info.v_slot {
                            0 => (pf, info.other_a, info.other_b),
                            1 => (info.other_b, pf, info.other_a),
                            _ => (info.other_a, info.other_b, pf),
                        };
                        xs.push((a[0] + b[0] + c[0]) / 3.0);
                        ys.push((a[1] + b[1] + c[1]) / 3.0);
                        zs.push((a[2] + b[2] + c[2]) / 3.0);
                    }
                    xs.push(pf[0]);
                    ys.push(pf[1]);
                    zs.push(pf[2]);

                    let grads = feval.eval_grads_world(&xs, &ys, &zs);
                    let m = cand_norms.len();
                    let gpf = grads[2 * m];
                    let gpf_norm = ((gpf.dx as f64).powi(2)
                        + (gpf.dy as f64).powi(2)
                        + (gpf.dz as f64).powi(2))
                    .sqrt();
                    let face_world_h = octree.transform.cell_size(fkey.depth);
                    let surf_err_pf = if gpf.v.is_finite()
                        && gpf_norm.is_finite()
                        && gpf_norm > 1e-12
                    {
                        (gpf.v as f64).abs() / (gpf_norm * face_world_h)
                    } else {
                        0.0
                    };
                    let mut n_inv = 0usize;
                    let mut n_smooth_tilt = 0usize;
                    let mut min_sdf_cos = 1.0f64;
                    for (idx, n) in cand_norms.iter().enumerate() {
                        let mut worst_dot = 2.0f64;
                        for &g in &[grads[idx], grads[m + idx]] {
                            if !g.dx.is_finite()
                                || !g.dy.is_finite()
                                || !g.dz.is_finite()
                            {
                                continue;
                            }
                            let gw = [g.dx as f64, g.dy as f64, g.dz as f64];
                            let gn = (gw[0] * gw[0]
                                + gw[1] * gw[1]
                                + gw[2] * gw[2])
                                .sqrt();
                            if !(gn > 1e-6) || !gn.is_finite() {
                                continue;
                            }
                            let du = (n[0] * gw[0]
                                + n[1] * gw[1]
                                + n[2] * gw[2])
                                / gn;
                            worst_dot = worst_dot.min(du);
                        }
                        if worst_dot > 1.5 {
                            continue;
                        }
                        if !(worst_dot > 1e-3) {
                            n_inv += 1;
                        } else if face_owners_smooth
                            && worst_dot < SMOOTH_TILT_COS
                        {
                            n_smooth_tilt += 1;
                        }
                        if worst_dot < min_sdf_cos {
                            min_sdf_cos = worst_dot;
                        }
                    }

                    let mut n_fold = 0usize;
                    let mut min_edge_cos = 1.0f64;
                    let mut edge_jump_sum = 0.0f64;
                    let mut edge_jump_cnt = 0usize;
                    for (i, info) in ft_infos.iter().enumerate() {
                        let ni = cand_norms[i];
                        let mut bad_i = 0u8;
                        for &j in &info.inner_nbs {
                            let nj = cand_norms[j];
                            let d =
                                ni[0] * nj[0] + ni[1] * nj[1] + ni[2] * nj[2];
                            if d < FOLD_DIHEDRAL_COS {
                                bad_i = bad_i.saturating_add(1);
                            }
                            if d < min_edge_cos {
                                min_edge_cos = d;
                            }
                            edge_jump_sum += (1.0 - d).max(0.0);
                            edge_jump_cnt += 1;
                        }
                        for &(en, ext_other_bad) in &info.ext_nbs {
                            let d =
                                ni[0] * en[0] + ni[1] * en[1] + ni[2] * en[2];
                            if d < FOLD_DIHEDRAL_COS {
                                bad_i = bad_i.saturating_add(1);
                                if ext_other_bad >= 1 {
                                    n_fold += 1;
                                }
                            } else if ext_other_bad >= 2 {
                                n_fold += 1;
                            }
                            if d < min_edge_cos {
                                min_edge_cos = d;
                            }
                            edge_jump_sum += (1.0 - d).max(0.0);
                            edge_jump_cnt += 1;
                        }
                        if bad_i >= 2 {
                            n_fold += 1;
                        }
                    }
                    let mean_edge_jump = if edge_jump_cnt > 0 {
                        edge_jump_sum / (edge_jump_cnt as f64)
                    } else {
                        0.0
                    };
                    let penalty = if face_owners_smooth {
                        4.0 * (0.60 - min_sdf_cos).max(0.0)
                            + 2.5 * (0.94 - min_edge_cos).max(0.0)
                            + 1.5 * mean_edge_jump
                            + 12.0 * surf_err_pf
                    } else {
                        4.0 * (0.25 - min_sdf_cos).max(0.0)
                            + 2.0 * (0.05 - min_edge_cos).max(0.0)
                            + 0.25 * surf_err_pf
                    };
                    Some((
                        pf,
                        FScore {
                            n_inv,
                            n_smooth_tilt,
                            n_fold,
                            penalty,
                        },
                        cand_norms,
                    ))
                };

                let Some((mut best_pf, mut best_sc, mut best_nms)) =
                    eval_face_cand(cur_uv[0], cur_uv[1], Some(cur_pf), feval)
                else {
                    continue;
                };
                let mut best_uv = cur_uv;

                const FGRID: [f64; 5] = [0.08, 0.28, 0.50, 0.72, 0.92];
                for &gu in &FGRID {
                    for &gv in &FGRID {
                        if let Some((pf, sc, nms)) =
                            eval_face_cand(gu, gv, None, feval)
                        {
                            if f_better(sc, best_sc) {
                                best_uv = [gu, gv];
                                best_pf = pf;
                                best_sc = sc;
                                best_nms = nms;
                            }
                        }
                    }
                }
                const DIRS2: [[f64; 2]; 8] = [
                    [1.0, 0.0],
                    [-1.0, 0.0],
                    [0.0, 1.0],
                    [0.0, -1.0],
                    [1.0, 1.0],
                    [1.0, -1.0],
                    [-1.0, 1.0],
                    [-1.0, -1.0],
                ];
                for &step in &[0.12, 0.05, 0.02, 0.006, 0.0015, 0.0004] {
                    let orig = best_uv;
                    for d in DIRS2 {
                        let cu = (orig[0] + step * d[0]).clamp(1e-4, 1.0 - 1e-4);
                        let cv = (orig[1] + step * d[1]).clamp(1e-4, 1.0 - 1e-4);
                        if let Some((pf, sc, nms)) =
                            eval_face_cand(cu, cv, None, feval)
                        {
                            if f_better(sc, best_sc) {
                                best_uv = [cu, cv];
                                best_pf = pf;
                                best_sc = sc;
                                best_nms = nms;
                            }
                        }
                    }
                }

                if best_pf != cur_pf {
                    mesh.vertices[fvid] =
                        Vector3::new(best_pf[0], best_pf[1], best_pf[2]);
                    face_verts_2d.insert(fkey, best_pf);
                    for (info, &n) in ft_infos.iter().zip(best_nms.iter()) {
                        tri_normals[info.ti] = Some(n);
                    }
                    sweep_moved += 1;
                    total_moved += 1;
                }
            }
        }

        if sweep_moved == 0 {
            break;
        }
    }

    total_moved
}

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
    AdaptiveOctree, EdgeKey, FACE_CORNERS_CCW, FaceCenterKey, LeafData,
    NodeKind, corners_to_local_edge, ensure_strictly_inside_cell_f32,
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
use nalgebra::Vector3;
use std::collections::{HashMap, HashSet};

/// Result of one hybrid extraction pass, carrying per-triangle cell provenance
/// and exact audit diagnostics.
pub(crate) struct ExtractionPass {
    pub(crate) mesh: Mesh,
    /// Octree leaf node IDs owning each triangle (1 for cell-contained, 2 for
    /// transition, up to 4 for clean DC quads).
    pub(crate) tri_owners: Vec<ArrayVec<usize, 4>>,
    /// Exact crossing triangle index pairs `(a, b)` from Shewchuk `orient3d`.
    pub(crate) crossings: Vec<(usize, usize)>,
    /// Indices of triangles that are degenerate/collapsed in `f32`.
    pub(crate) collapsed_tris: Vec<usize>,
    /// Indices of triangles touching any non-manifold, open, or flipped edge.
    pub(crate) bad_topo_tris: Vec<usize>,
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

/// Tests whether a set of per-sheet interior vertices `vs_f32` produces a
/// strictly non-crossing, `f32`-non-degenerate set of intra-cell cone triangles
/// for all loops in `loops_pts`.
pub(crate) fn cell_cones_valid(
    loops_pts: &[ArrayVec<[f32; 3], 12>],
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

    let mut tris = ArrayVec::<[[f32; 3]; 3], 24>::new();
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

/// Computes strictly non-crossing, `f32`-non-degenerate interior vertex
/// positions for every sheet inside a cell-contained cell `C`, pulling each
/// vertex along `v(t) = (1 - t) * v_safe + t * v_qef` via binary search to
/// preserve sharp QEF placement as closely as possible.
pub(crate) fn solve_cell_visibility_vertices(
    octree: &AdaptiveOctree,
    depth: u8,
    coord: [u32; 3],
    leaf: &LeafData,
) -> ArrayVec<[f32; 3], 4> {
    let k = leaf.sheets.len();
    let cell_lo = octree.transform.cell_local_to_world(depth, coord, [0.0; 3]);
    let cell_hi = octree.transform.cell_local_to_world(depth, coord, [1.0; 3]);

    let local_to_f32 = |local: [f64; 3]| -> [f32; 3] {
        let w = octree.transform.cell_local_to_world(depth, coord, local);
        ensure_strictly_inside_cell_f32(w, cell_lo, cell_hi)
    };

    // Gather boundary loop f32 coordinates and local [0, 1]^3 coordinates.
    let mut loops_f32 = ArrayVec::<ArrayVec<[f32; 3], 12>, 4>::new();
    let mut loops_local = ArrayVec::<ArrayVec<[f64; 3], 12>, 4>::new();
    let mut qef_locals = ArrayVec::<[f64; 3], 4>::new();
    let mut qef_f32s = ArrayVec::<[f32; 3], 4>::new();
    let mut centroids_local = ArrayVec::<[f64; 3], 4>::new();

    for sheet in &leaf.sheets {
        let mut lf = ArrayVec::<[f32; 3], 12>::new();
        let mut ll = ArrayVec::<[f64; 3], 12>::new();
        let mut sum = [0.0f64; 3];
        for &e in &sheet.loop_edges {
            let ek = octree.edge_key(depth, coord, e);
            let ec = octree.edges.get(&ek).unwrap();
            lf.push(ec.pos_f32);
            let lp = local_edge_point(e, ec.t);
            ll.push(lp);
            sum[0] += lp[0];
            sum[1] += lp[1];
            sum[2] += lp[2];
        }
        let inv_m = 1.0 / (sheet.loop_edges.len() as f64);
        centroids_local.push([sum[0] * inv_m, sum[1] * inv_m, sum[2] * inv_m]);
        loops_f32.push(lf);
        loops_local.push(ll);
        qef_locals.push(sheet.local_pos);
        qef_f32s.push(sheet.world_pos_f32);
    }

    // Fast path: if the unblunted sharp QEF positions are ALREADY strictly
    // inside the local visibility kernel, keep them verbatim!
    if cell_cones_valid(&loops_f32, &qef_f32s) {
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

    // Find a strictly valid safe anchor `v_safe[0..k]` in local [0, 1]^3.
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

    let mut safe_locals: Option<ArrayVec<[f64; 3], 4>> = None;

    if k == 1 {
        // Single loop: try loop centroid first (closer to surface), then blends
        // toward cube center [0.5, 0.5, 0.5] (guaranteed star-shaped kernel).
        let center = [0.5, 0.5, 0.5];
        for &alpha in &[0.0, 0.05, 0.15, 0.35, 0.65, 1.0] {
            let cand = clamp_safe(lerp3(centroids_local[0], center, alpha));
            let cf = [local_to_f32(cand)];
            if cell_cones_valid(&loops_f32, &cf) {
                let mut arr = ArrayVec::new();
                arr.push(cand);
                safe_locals = Some(arr);
                break;
            }
        }
        // Final jitter around cube center in case of exact f32 collinearity.
        if safe_locals.is_none() {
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
                if cell_cones_valid(&loops_f32, &cf) {
                    let mut arr = ArrayVec::new();
                    arr.push(cand);
                    safe_locals = Some(arr);
                    break;
                }
            }
        }
    } else {
        // Multi-sheet cell: try loop centroids first (provably inside pairwise
        // disjoint convex hulls conv(L_r)), then blends toward each loop's own
        // enclosed corner centroid, then slight inward pulls toward cell center.
        let center = [0.5, 0.5, 0.5];
        let mut try_blend = |toward_corner: bool, alpha: f64| -> bool {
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
            if cell_cones_valid(&loops_f32, &cf) {
                safe_locals = Some(cands);
                true
            } else {
                false
            }
        };

        'search: for &(toward_corner, alpha) in &[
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
            if try_blend(toward_corner, alpha) {
                break 'search;
            }
        }

        // Last-resort separated offsets near cell center along each loop's
        // radial direction.
        if safe_locals.is_none() {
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
                if cell_cones_valid(&loops_f32, &cf) {
                    safe_locals = Some(cands);
                    break;
                }
            }
        }
    }

    let Some(mut cur_locals) = safe_locals else {
        // Fallback (should never happen for any valid cube configuration):
        // return clamped loop centroids.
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
    // maintaining exact f32 non-crossing and non-degeneracy across all sheets.
    const BISECT_STEPS: usize = 16;
    for r in 0..k {
        let base = cur_locals[r];
        let target = qef_locals[r];

        // First test t = 1.0 (full sharp QEF for this sheet).
        let orig_f32 = cur_f32s[r];
        cur_f32s[r] = qef_f32s[r];
        if cell_cones_valid(&loops_f32, &cur_f32s) {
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
            if cell_cones_valid(&loops_f32, &cur_f32s) {
                lo = mid;
                best_local = cand_local;
                best_f32 = cand_f32;
            } else {
                hi = mid;
            }
        }
        cur_locals[r] = best_local;
        cur_f32s[r] = best_f32;
    }

    cur_f32s
}

/// Extracts the hybrid mesh for the current octree and flagged cell set `S`,
/// then runs an exact BVH crossing audit, `f32` degeneracy check, and
/// 2-manifold edge audit.
pub(crate) fn extract_and_audit(
    octree: &AdaptiveOctree,
    flagged_cells: &HashSet<usize>,
) -> ExtractionPass {
    // Build F_split and E_split from flagged cells `S`.
    let mut f_split: HashSet<FaceCenterKey> =
        HashSet::with_capacity(flagged_cells.len() * 6);
    let mut e_split: HashSet<EdgeKey> =
        HashSet::with_capacity(flagged_cells.len() * 12);

    // Precompute visibility-kernel vertex overrides for all cells in `S`.
    let mut cell_vert_overrides: HashMap<usize, ArrayVec<[f32; 3], 4>> =
        HashMap::with_capacity(flagged_cells.len());

    for &id in flagged_cells {
        let node = &octree.nodes[id];
        let NodeKind::Leaf(leaf) = &node.kind else {
            continue;
        };
        for f in 0..6usize {
            f_split.insert(octree.face_center_key(node.depth, node.coord, f));
        }
        for e in 0..12u8 {
            let (c0, c1) = local_edge_corners(e);
            if ((leaf.mask >> c0) & 1) != ((leaf.mask >> c1) & 1) {
                e_split.insert(octree.edge_key(node.depth, node.coord, e));
            }
        }
        let solved =
            solve_cell_visibility_vertices(octree, node.depth, node.coord, leaf);
        cell_vert_overrides.insert(id, solved);
    }

    let mut mesh = Mesh::new();
    let mut tri_owners: Vec<ArrayVec<usize, 4>> = Vec::new();
    let mut sheet_vid: HashMap<(usize, u8), usize> = HashMap::new();
    let mut edge_vid: HashMap<EdgeKey, usize> = HashMap::new();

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
                    mesh: &mut Mesh,
                    tri_owners: &mut Vec<ArrayVec<usize, 4>>| {
        if a == b || b == c || a == c {
            return;
        }
        if reflected {
            mesh.triangles.push(Vector3::new(a, c, b));
        } else {
            mesh.triangles.push(Vector3::new(a, b, c));
        }
        tri_owners.push(owners);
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
                    &mut mesh,
                    &mut tri_owners,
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
                            &mut mesh,
                            &mut tri_owners,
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
                for (e_exit, e_enter) in segs {
                    let sidx = leaf.edge_to_sheet[e_exit as usize];
                    debug_assert_eq!(sidx, leaf.edge_to_sheet[e_enter as usize]);
                    let v_cell = get_sheet_vid(id, sidx, &mut mesh);
                    let ek_exit = octree.edge_key(depth, coord, e_exit);
                    let ek_enter = octree.edge_key(depth, coord, e_enter);
                    let p_exit = get_edge_vid(ek_exit, &mut mesh);
                    let p_enter = get_edge_vid(ek_enter, &mut mesh);
                    let mut owners = ArrayVec::<usize, 4>::new();
                    owners.push(id);
                    push_tri(
                        p_exit,
                        v_cell,
                        p_enter,
                        owners,
                        &mut mesh,
                        &mut tri_owners,
                    );
                }
            }
        }
    }

    // ------------------------------------------------------------------------
    // Exact Audit: crossings + f32 non-degeneracy + 2-manifold edge check.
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
    let bad_topo_tris = find_bad_topo_tris(&mesh.vertices, &mesh.triangles);

    ExtractionPass {
        mesh,
        tri_owners,
        crossings,
        collapsed_tris,
        bad_topo_tris,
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
/// that is non-degenerate in `f32`, non-folded, and minimizes total area
/// (preferring shorter/better-conditioned diagonals).
fn emit_clean_quad(
    vs: [usize; 4],
    owners: ArrayVec<usize, 4>,
    mesh: &mut Mesh,
    tri_owners: &mut Vec<ArrayVec<usize, 4>>,
    reflected: bool,
) {
    let mut emit = |a: usize, b: usize, c: usize| {
        if a == b || b == c || a == c {
            return;
        }
        if reflected {
            mesh.triangles.push(Vector3::new(a, c, b));
        } else {
            mesh.triangles.push(Vector3::new(a, b, c));
        }
        tri_owners.push(owners.clone());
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
        emit(poly[0], poly[1], poly[2]);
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
    let area0 = n0a.norm() + n0b.norm();
    let area1 = n1a.norm() + n1b.norm();

    let use_diag1 = if diag1_ok && !diag0_ok {
        true
    } else if diag0_ok && !diag1_ok {
        false
    } else if fold1_ok && (!fold0_ok || area1 < area0) {
        true
    } else {
        false
    };

    if use_diag1 {
        emit(poly[0], poly[1], poly[3]);
        emit(poly[1], poly[2], poly[3]);
    } else {
        emit(poly[0], poly[1], poly[2]);
        emit(poly[0], poly[2], poly[3]);
    }
}

/// Checks welded `f32` edge topology (matching `tool/meshreview` / `inspectSTL`)
/// and returns indices of triangles incident to any open, non-manifold, or
/// flipped edge.
fn find_bad_topo_tris(
    verts: &[Vector3<f32>],
    tris: &[Vector3<usize>],
) -> Vec<usize> {
    type Key = [u32; 3];
    let mut edges: HashMap<(Key, Key), (u32, i32, ArrayVec<usize, 4>)> =
        HashMap::with_capacity(tris.len() * 3 / 2);

    for (ti, tri) in tris.iter().enumerate() {
        let ks = [
            norm_f32_key([verts[tri.x].x, verts[tri.x].y, verts[tri.x].z]),
            norm_f32_key([verts[tri.y].x, verts[tri.y].y, verts[tri.y].z]),
            norm_f32_key([verts[tri.z].x, verts[tri.z].y, verts[tri.z].z]),
        ];
        for e in 0..3 {
            let mut a = ks[e];
            let mut b = ks[(e + 1) % 3];
            if a == b {
                continue;
            }
            let dir = if a < b {
                1
            } else {
                std::mem::swap(&mut a, &mut b);
                -1
            };
            let entry = edges.entry((a, b)).or_insert_with(|| (0, 0, ArrayVec::new()));
            entry.0 += 1;
            entry.1 += dir;
            if entry.2.len() < 4 {
                entry.2.push(ti);
            }
        }
    }

    let mut bad = HashSet::new();
    for (_k, (uses, net, inc)) in edges {
        if uses != 2 || net != 0 {
            for ti in inc {
                bad.insert(ti);
            }
        }
    }
    let mut out: Vec<usize> = bad.into_iter().collect();
    out.sort_unstable();
    out
}

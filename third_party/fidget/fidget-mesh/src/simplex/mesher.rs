//! 48-tetrahedron Marching Tetrahedra extraction and unified `ON ≡ IN`
//! Shewchuk near-vertex surface snapping (Invariant 2).
//!
//! Combines the 48-tetrahedron per-cell decomposition and Marching Tetrahedra
//! extraction from Matt Keeter's `libfive` simplex mesher and SIGGRAPH 2020
//! paper (*Massively Parallel Rendering of Complex Closed-Form Implicit
//! Surfaces*, ACM Trans. Graph. 39(4), 2020) with the near-vertex
//! `alpha`-snapping technique of Labelle & Shewchuk (*Isosurface Stuffing:
//! Fast Tetrahedral Meshes with Good Dihedral Angles*, SIGGRAPH 2007, ACM
//! Trans. Graph. 26(3), Article 57), guarded by strict tet non-inversion and
//! exact local 2-manifoldness.

use super::tree::{SimplexGrid, SimplexVertex};
use crate::Mesh;
use fidget_core::{
    eval::Function,
    render::{CancelToken, RenderHandle, RenderHints, ThreadPool},
    shape::{BoundShape, Shape, ShapeBulkEval, ShapeBulkEvalError},
};
use rayon::prelude::*;

/// Chunk size for parallel bulk `FloatSliceEval` root-finding.
const ROOT_CHUNK_SIZE: usize = 2048;

/// Maximum bisection iterations along a sign-changing tet edge (`2^-42 < 1e-12`).
const MAX_BISECT_ITERS: usize = 42;

/// Target parametric bracket tolerance along an edge (`< 1e-12` edge length).
const ROOT_T_TOL: f64 = 1e-12;

/// Minimum fraction of original tet signed volume preserved by Invariant 2
/// near-vertex snapping.
const MIN_SNAP_VOLUME_RATIO: f64 = 0.25;

/// The 6 local edges of a tetrahedron `[v0, v1, v2, v3]`.
///
/// Indexing:
/// - `0`: `(0, 1)`
/// - `1`: `(0, 2)`
/// - `2`: `(0, 3)`
/// - `3`: `(1, 2)`
/// - `4`: `(1, 3)`
/// - `5`: `(2, 3)`
const TET_EDGES: [[usize; 2]; 6] = [
    [0, 1],
    [0, 2],
    [0, 3],
    [1, 2],
    [1, 3],
    [2, 3],
];

/// Standard 16-entry Marching Tetrahedra table for a positively-oriented
/// tetrahedron `[v0, v1, v2, v3]` (`det[p1-p0, p2-p0, p3-p0] > 0`).
///
/// Indexed by `mask = (in0 << 0) | (in1 << 1) | (in2 << 2) | (in3 << 3)`.
/// Each triangle lists 3 local edge indices into [`TET_EDGES`] wound so that
/// `(b - a) × (c - a)` points outward (from `inside` toward `outside`),
/// matching `Octree::walk_dual()`'s positive-signed-volume convention.
const MT_TABLE: [&[[u8; 3]]; 16] = [
    // 0b0000: none inside
    &[],
    // 0b0001: v0 inside
    &[[0, 1, 2]],
    // 0b0010: v1 inside
    &[[0, 4, 3]],
    // 0b0011: v0, v1 inside
    &[[1, 2, 4], [1, 4, 3]],
    // 0b0100: v2 inside
    &[[1, 3, 5]],
    // 0b0101: v0, v2 inside
    &[[0, 3, 5], [0, 5, 2]],
    // 0b0110: v1, v2 inside
    &[[0, 5, 1], [0, 4, 5]],
    // 0b0111: v0, v1, v2 inside (v3 outside)
    &[[2, 4, 5]],
    // 0b1000: v3 inside
    &[[2, 5, 4]],
    // 0b1001: v0, v3 inside
    &[[0, 1, 5], [0, 5, 4]],
    // 0b1010: v1, v3 inside
    &[[0, 5, 3], [0, 2, 5]],
    // 0b1011: v0, v1, v3 inside (v2 outside)
    &[[1, 5, 3]],
    // 0b1100: v2, v3 inside
    &[[1, 4, 2], [1, 3, 4]],
    // 0b1101: v0, v2, v3 inside (v1 outside)
    &[[0, 3, 4]],
    // 0b1110: v1, v2, v3 inside (v0 outside)
    &[[0, 2, 1]],
    // 0b1111: all inside
    &[],
];

/// Canonical mesh vertex identifier used during the local 2-manifold snap guard.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum MeshNode {
    /// A scaffold vertex that has been snapped onto the surface (`on_surface`).
    Vertex(u32),
    /// An unsnapped crossing on undirected tet edge `(a, b)` with `a < b`.
    Edge(u32, u32),
}

impl MeshNode {
    #[inline]
    fn touches_vertex(self, u: u32) -> bool {
        match self {
            MeshNode::Vertex(v) => v == u,
            MeshNode::Edge(a, b) => a == u || b == u,
        }
    }
}

/// Reusable scratch buffers for the exact local 2-manifold guard so checking
/// each snap candidate performs zero heap allocations in the hot loop.
#[derive(Default)]
struct ManifoldScratch {
    before_raw: Vec<(MeshNode, MeshNode, i8)>,
    before_agg: Vec<(MeshNode, MeshNode, u32, i32)>,
    after_boundary_raw: Vec<(MeshNode, MeshNode, i8)>,
    after_boundary_agg: Vec<(MeshNode, MeshNode, u32, i32)>,
    after_u_raw: Vec<(MeshNode, MeshNode, i8)>,
    after_u_agg: Vec<(MeshNode, MeshNode, u32, i32)>,
    link_edges: Vec<(MeshNode, MeshNode)>,
}

impl SimplexGrid {
    /// Extracts a watertight, 2-manifold, outward-wound [`Mesh`] from this
    /// simplex grid using 48-tetrahedron Marching Tetrahedra and unified
    /// `ON ≡ IN` near-vertex surface snapping (Invariant 2).
    ///
    /// `b` must be the same [`BoundShape`] used to construct `self`. Pass
    /// `threads = None` for single-threaded execution or
    /// `Some(&ThreadPool::Global)` for parallel root-finding; both produce
    /// identical topology and vertex coordinates.
    ///
    /// ```
    /// use fidget_core::{context::Tree, vm::VmShape};
    /// use fidget_mesh::simplex::{SimplexGrid, SimplexSettings};
    ///
    /// let r = (Tree::x().square() + Tree::y().square() + Tree::z().square()).sqrt();
    /// let shape = VmShape::from(r - 0.6);
    /// let bound = shape.try_into().expect("no extra vars");
    /// let settings = SimplexSettings {
    ///     depth: 4,
    ///     ..Default::default()
    /// };
    /// let grid = SimplexGrid::build(&bound, &settings).unwrap();
    /// let mesh = grid.extract_mesh(&bound, settings.threads);
    /// assert!(!mesh.triangles.is_empty());
    /// ```
    pub fn extract_mesh<F: Function + RenderHints + Clone>(
        &self,
        b: &BoundShape<F, f32>,
        threads: Option<&ThreadPool>,
    ) -> Mesh {
        self.extract_mesh_cancellable(b, threads, &CancelToken::new())
            .expect("uncancellable extraction cannot be cancelled")
    }

    /// Cancellable variant of [`Self::extract_mesh`].
    ///
    /// Returns `None` if `cancel` is triggered during parallel edge
    /// root-finding.
    pub fn extract_mesh_cancellable<F: Function + RenderHints + Clone>(
        &self,
        b: &BoundShape<F, f32>,
        threads: Option<&ThreadPool>,
        cancel: &CancelToken,
    ) -> Option<Mesh> {
        if self.cells().is_empty() || self.vertices().is_empty() {
            return Some(Mesh::new());
        }
        if cancel.is_cancelled() {
            return None;
        }

        let verts = self.vertices();
        let num_verts = verts.len();
        assert!(
            num_verts <= u32::MAX as usize,
            "simplex grid vertex count {num_verts} exceeds u32::MAX"
        );

        // Stage 1: Emit all 48 tetrahedra per active cell (AMBIGUOUS + EmptyHalo)
        // and collect unique undirected sign-changing tet edges + shortest
        // incident tet edge length `min_inc[u]`.
        let num_tets = self.cells().len() * 48;
        let mut tets: Vec<[u32; 4]> = Vec::with_capacity(num_tets);
        let mut min_inc_sq: Vec<f64> = vec![f64::INFINITY; num_verts];
        let mut sign_edges_packed: Vec<u64> = Vec::with_capacity(num_tets / 2);

        for [v0, v1, v2, v3] in self.all_tets() {
            let t = [v0 as u32, v1 as u32, v2 as u32, v3 as u32];
            tets.push(t);
            for [ea, eb] in TET_EDGES {
                let a = t[ea] as usize;
                let b_idx = t[eb] as usize;
                let d2 = dist_sq(verts[a].pos, verts[b_idx].pos);
                if d2 < min_inc_sq[a] {
                    min_inc_sq[a] = d2;
                }
                if d2 < min_inc_sq[b_idx] {
                    min_inc_sq[b_idx] = d2;
                }
                if verts[a].inside != verts[b_idx].inside {
                    sign_edges_packed.push(pack_edge(t[ea], t[eb]));
                }
            }
        }

        if sign_edges_packed.is_empty() {
            return Some(Mesh::new());
        }

        sort_and_dedup_u64(&mut sign_edges_packed, threads);

        let min_inc: Vec<f64> = min_inc_sq.into_iter().map(f64::sqrt).collect();

        // Stage 1b: Parallel exact edge root-finding in `f64` via bulk
        // `FloatSliceEval` (bisection to < 1e-12 edge + linear interpolation).
        let (edge_cuts, edge_ts) = find_edge_crossings(
            b,
            verts,
            &sign_edges_packed,
            threads,
            cancel,
        )?;

        if cancel.is_cancelled() {
            return None;
        }

        // Mutable working state for Invariant 2 snapping.
        let mut cur_pos: Vec<[f64; 3]> = verts.iter().map(|v| v.pos).collect();
        let mut inside: Vec<bool> = verts.iter().map(|v| v.inside).collect();
        let mut on_surface: Vec<bool> = vec![false; num_verts];

        // Stage 2: Invariant 2 — Unified ON == IN near-vertex surface snapping.
        let alpha = self.snap_alpha();
        if alpha.is_finite() && alpha > 0.0 {
            apply_shewchuk_snapping(
                verts,
                &tets,
                &sign_edges_packed,
                &edge_cuts,
                &min_inc,
                alpha,
                &mut cur_pos,
                &mut inside,
                &mut on_surface,
            );
        }

        // Stage 3: Marching Tetrahedra emission using updated `inside` /
        // `on_surface` states and snapped vertex positions.
        let mesh = emit_marching_tetrahedra(
            &tets,
            &cur_pos,
            &inside,
            &on_surface,
            &sign_edges_packed,
            &edge_cuts,
            &edge_ts,
            if alpha.is_finite() && alpha > 0.0 {
                alpha
            } else {
                0.0
            },
        );

        Some(mesh)
    }
}

////////////////////////////////////////////////////////////////////////////////
// Stage 1b: Parallel exact edge root-finding via bulk FloatSliceEval

fn find_edge_crossings<F: Function + RenderHints + Clone>(
    b: &BoundShape<F, f32>,
    verts: &[SimplexVertex],
    sign_edges: &[u64],
    threads: Option<&ThreadPool>,
    cancel: &CancelToken,
) -> Option<(Vec<[f64; 3]>, Vec<f64>)> {
    if sign_edges.is_empty() {
        return Some((vec![], vec![]));
    }

    let mut base_rh = RenderHandle::new(b.shape().clone());
    let mut scratch_tapes = vec![];
    let _ = base_rh.f_tape(&mut scratch_tapes);
    let vars = b.vars();

    let eval_chunk =
        |eval: &mut RenderHandle<F>,
         float_eval: &mut ShapeBulkEval<F::FloatSliceEval>,
         tape_storage: &mut Vec<F::TapeStorage>,
         chunk: &[u64]|
         -> Option<(Vec<[f64; 3]>, Vec<f64>)> {
            if cancel.is_cancelled() {
                return None;
            }
            let n = chunk.len();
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

            for (i, &packed) in chunk.iter().enumerate() {
                let (a, b_idx) = unpack_edge(packed);
                let va = &verts[a as usize];
                let vb = &verts[b_idx as usize];
                p_a.push(va.pos);
                p_b.push(vb.pos);
                f_lo.push(va.value);
                f_hi.push(vb.value);
                p_lo_f32.push(to_f32_3(va.pos));
                p_hi_f32.push(to_f32_3(vb.pos));
                inside_a.push(va.inside);

                if va.value == 0.0 {
                    t_hi[i] = 0.0;
                    f_hi[i] = 0.0;
                } else if vb.value == 0.0 {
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

                    // If FloatSliceEval's f32 input quantization can no longer
                    // distinguish the midpoint from either bracket endpoint,
                    // stop bisecting and let the final linear interpolation
                    // resolve the sub-ULP root in f64.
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

            let mut cuts = Vec::with_capacity(n);
            let mut ts = Vec::with_capacity(n);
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
                cuts.push(lerp3(p_a[i], p_b[i], t));
                ts.push(t);
            }
            Some((cuts, ts))
        };

    let chunks: Vec<(Vec<[f64; 3]>, Vec<f64>)> = if let Some(threads) = threads {
        threads.run(|| {
            sign_edges
                .par_chunks(ROOT_CHUNK_SIZE)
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
        sign_edges
            .chunks(ROOT_CHUNK_SIZE)
            .map(|chunk| {
                eval_chunk(&mut eval, &mut float_eval, &mut tape_storage, chunk)
            })
            .collect::<Option<Vec<_>>>()?
    };

    let mut out_cuts = Vec::with_capacity(sign_edges.len());
    let mut out_ts = Vec::with_capacity(sign_edges.len());
    for (c, t) in chunks {
        out_cuts.extend(c);
        out_ts.extend(t);
    }
    Some((out_cuts, out_ts))
}

////////////////////////////////////////////////////////////////////////////////
// Stage 2: Invariant 2 — Unified ON == IN Shewchuk Near-Vertex Snapping

#[allow(clippy::too_many_arguments)]
fn apply_shewchuk_snapping(
    verts: &[SimplexVertex],
    tets: &[[u32; 4]],
    sign_edges: &[u64],
    edge_cuts: &[[f64; 3]],
    min_inc: &[f64],
    alpha: f64,
    cur_pos: &mut [[f64; 3]],
    inside: &mut [bool],
    on_surface: &mut [bool],
) {
    let num_verts = verts.len();

    // Gather closest valid snap candidate per scaffold vertex.
    // Because `sign_edges` is sorted deterministically, strict `<` keeps the
    // smallest distance with deterministic tie-breaking by lowest edge key.
    let mut best_dist = vec![f64::INFINITY; num_verts];
    let mut best_cut = vec![[0.0f64; 3]; num_verts];
    let mut has_cand = vec![false; num_verts];

    for (&packed, &cut) in sign_edges.iter().zip(edge_cuts.iter()) {
        let (a_u32, b_u32) = unpack_edge(packed);
        let a = a_u32 as usize;
        let b = b_u32 as usize;
        let pa = verts[a].pos;
        let pb = verts[b].pos;
        let len = dist(pa, pb);
        if !(len > 0.0) {
            continue;
        }
        let edge_thresh = alpha * len;

        let da = dist(pa, cut);
        if da < edge_thresh && da <= alpha * min_inc[a] && da < best_dist[a] {
            best_dist[a] = da;
            best_cut[a] = cut;
            has_cand[a] = true;
        }

        let db = dist(pb, cut);
        if db < edge_thresh && db <= alpha * min_inc[b] && db < best_dist[b] {
            best_dist[b] = db;
            best_cut[b] = cut;
            has_cand[b] = true;
        }
    }

    // Collect candidates and sort deterministically by `(snap_dist, vert_id)`.
    let mut candidates: Vec<(f64, u32, [f64; 3])> = Vec::new();
    for u in 0..num_verts {
        if has_cand[u] {
            candidates.push((best_dist[u], u as u32, best_cut[u]));
        }
    }
    if candidates.is_empty() {
        return;
    }
    candidates.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));

    // Build compact CSR incident-tet lists strictly for candidate vertices.
    let mut vert_to_cand = vec![u32::MAX; num_verts];
    for (ci, &(_, u, _)) in candidates.iter().enumerate() {
        vert_to_cand[u as usize] = ci as u32;
    }

    let num_cands = candidates.len();
    let mut counts = vec![0u32; num_cands];
    for tet in tets {
        for &v in tet {
            let ci = vert_to_cand[v as usize];
            if ci != u32::MAX {
                counts[ci as usize] += 1;
            }
        }
    }

    let mut offsets = vec![0usize; num_cands + 1];
    for ci in 0..num_cands {
        offsets[ci + 1] = offsets[ci] + counts[ci] as usize;
    }
    let mut inc_tets = vec![0u32; offsets[num_cands]];
    let mut write_pos = offsets[..num_cands].to_vec();
    for (ti, tet) in tets.iter().enumerate() {
        for &v in tet {
            let ci = vert_to_cand[v as usize];
            if ci != u32::MAX {
                let idx = write_pos[ci as usize];
                inc_tets[idx] = ti as u32;
                write_pos[ci as usize] = idx + 1;
            }
        }
    }

    // Process snap candidates in deterministic order.
    let mut scratch = ManifoldScratch::default();
    for (ci, &(_, u, cut)) in candidates.iter().enumerate() {
        let star = &inc_tets[offsets[ci]..offsets[ci + 1]];
        if star.is_empty() {
            continue;
        }

        // Guard 1: Tet non-inversion across u's entire tet star.
        // Every recorded tet incident to u must preserve its positive signed
        // volume and retain at least 25% of its original volume.
        let mut vol_ok = true;
        for &ti in star {
            let tet = tets[ti as usize];
            let v_orig = tet_signed_volume(
                verts[tet[0] as usize].pos,
                verts[tet[1] as usize].pos,
                verts[tet[2] as usize].pos,
                verts[tet[3] as usize].pos,
            );
            if !(v_orig > 0.0) {
                vol_ok = false;
                break;
            }
            let p = tet.map(|v| {
                if v == u {
                    cut
                } else {
                    cur_pos[v as usize]
                }
            });
            let v_new = tet_signed_volume(p[0], p[1], p[2], p[3]);
            if !(v_new > 0.0 && v_new >= MIN_SNAP_VOLUME_RATIO * v_orig) {
                vol_ok = false;
                break;
            }
        }
        if !vol_ok {
            continue;
        }

        // Guard 2: Exact local 2-manifold guard across u's tet star.
        if !local_manifold_guard(
            u,
            star,
            tets,
            inside,
            on_surface,
            &mut scratch,
        ) {
            continue;
        }

        // Accept snap: unified ON == IN.
        cur_pos[u as usize] = cut;
        inside[u as usize] = true;
        on_surface[u as usize] = true;
    }
}

/// Checks the exact local 2-manifold invariant for tentatively snapping `u`
/// to `ON ≡ IN` (`inside = true`, `on_surface = true`) across `u`'s tet star:
///
/// 1. Every emitted mesh edge touching `u` after snapping has `uses == 2` with
///    opposite winding (`net == 0`).
/// 2. Every emitted mesh edge not touching `u` preserves its exact `(uses, net)`
///    count across `u`'s tet star.
/// 3. The vertex link around `Vertex(u)` after snapping is either empty or a
///    single simple cycle (preventing non-manifold pinch vertices).
fn local_manifold_guard(
    u: u32,
    star: &[u32],
    tets: &[[u32; 4]],
    inside: &[bool],
    on_surface: &[bool],
    scratch: &mut ManifoldScratch,
) -> bool {
    scratch.before_raw.clear();
    scratch.after_boundary_raw.clear();
    scratch.after_u_raw.clear();
    scratch.link_edges.clear();

    let u_node = MeshNode::Vertex(u);

    // Collect boundary edges (not touching u) BEFORE snapping u.
    for &ti in star {
        let tet = tets[ti as usize];
        emit_tet_nodes(
            tet,
            |v| inside[v as usize],
            |v| on_surface[v as usize],
            |tri| {
                for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])]
                {
                    if !a.touches_vertex(u) && !b.touches_vertex(u) {
                        push_oriented_edge(&mut scratch.before_raw, a, b);
                    }
                }
            },
        );
    }

    // Collect boundary edges, edges touching u, and link of u AFTER snapping u.
    for &ti in star {
        let tet = tets[ti as usize];
        emit_tet_nodes(
            tet,
            |v| v == u || inside[v as usize],
            |v| v == u || on_surface[v as usize],
            |tri| {
                for (a, b) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])]
                {
                    if a == u_node || b == u_node {
                        push_oriented_edge(&mut scratch.after_u_raw, a, b);
                    } else {
                        debug_assert!(
                            !a.touches_vertex(u) && !b.touches_vertex(u),
                            "snapped vertex u cannot emit Edge(u, *)"
                        );
                        push_oriented_edge(
                            &mut scratch.after_boundary_raw,
                            a,
                            b,
                        );
                    }
                }

                // Record opposite directed link edge for triangles touching u.
                if tri[0] == u_node {
                    scratch.link_edges.push((tri[1], tri[2]));
                } else if tri[1] == u_node {
                    scratch.link_edges.push((tri[2], tri[0]));
                } else if tri[2] == u_node {
                    scratch.link_edges.push((tri[0], tri[1]));
                }
            },
        );
    }

    // Condition 1: Every mesh edge touching u after snapping has uses == 2,
    // net == 0.
    aggregate_edges(&mut scratch.after_u_raw, &mut scratch.after_u_agg);
    for &(_, _, uses, net) in &scratch.after_u_agg {
        if uses != 2 || net != 0 {
            return false;
        }
    }

    // Condition 2: Every boundary edge not touching u preserves exact
    // (uses, net) across u's tet star.
    aggregate_edges(&mut scratch.before_raw, &mut scratch.before_agg);
    aggregate_edges(
        &mut scratch.after_boundary_raw,
        &mut scratch.after_boundary_agg,
    );
    if scratch.before_agg != scratch.after_boundary_agg {
        return false;
    }

    // Condition 3: Link of Vertex(u) after snapping must be a single simple
    // cycle (or empty if snapping closed a degenerate 1-vertex pocket).
    if !scratch.link_edges.is_empty() {
        scratch.link_edges.sort_unstable();
        // Because every edge (u, w) has uses == 2 and net == 0, every link
        // vertex has out-degree 1 and in-degree 1, so `link_edges` is a
        // bijection `w -> next(w)`. Walk from the first vertex and require the
        // cycle to visit every link edge.
        let total = scratch.link_edges.len();
        let start = scratch.link_edges[0].0;
        let mut cur = start;
        let mut steps = 0usize;
        loop {
            let Ok(idx) =
                scratch.link_edges.binary_search_by_key(&cur, |&(a, _)| a)
            else {
                return false;
            };
            cur = scratch.link_edges[idx].1;
            steps += 1;
            if cur == start {
                break;
            }
            if steps >= total {
                return false;
            }
        }
        if steps != total {
            return false;
        }
    }

    true
}

#[inline]
fn push_oriented_edge(
    out: &mut Vec<(MeshNode, MeshNode, i8)>,
    a: MeshNode,
    b: MeshNode,
) {
    if a < b {
        out.push((a, b, 1));
    } else {
        out.push((b, a, -1));
    }
}

fn aggregate_edges(
    raw: &mut [(MeshNode, MeshNode, i8)],
    agg: &mut Vec<(MeshNode, MeshNode, u32, i32)>,
) {
    agg.clear();
    if raw.is_empty() {
        return;
    }
    raw.sort_unstable_by(|x, y| x.0.cmp(&y.0).then(x.1.cmp(&y.1)));

    let mut cur_a = raw[0].0;
    let mut cur_b = raw[0].1;
    let mut uses = 1u32;
    let mut net = i32::from(raw[0].2);
    for &(a, b, dir) in &raw[1..] {
        if a == cur_a && b == cur_b {
            uses += 1;
            net += i32::from(dir);
        } else {
            agg.push((cur_a, cur_b, uses, net));
            cur_a = a;
            cur_b = b;
            uses = 1;
            net = i32::from(dir);
        }
    }
    agg.push((cur_a, cur_b, uses, net));
}

/// Evaluates the 16-entry Marching Tetrahedra table on a single tet using
/// custom `inside` / `on_surface` predicates, dropping degenerate cap triangles
/// with repeated mesh nodes.
#[inline]
fn emit_tet_nodes(
    tet: [u32; 4],
    is_inside: impl Fn(u32) -> bool,
    is_on_surface: impl Fn(u32) -> bool,
    mut emit: impl FnMut([MeshNode; 3]),
) {
    let mut mask = 0usize;
    if is_inside(tet[0]) {
        mask |= 1;
    }
    if is_inside(tet[1]) {
        mask |= 2;
    }
    if is_inside(tet[2]) {
        mask |= 4;
    }
    if is_inside(tet[3]) {
        mask |= 8;
    }
    let tris = MT_TABLE[mask];
    if tris.is_empty() {
        return;
    }

    let resolve_edge = |edge_idx: u8| -> MeshNode {
        let [ea, eb] = TET_EDGES[edge_idx as usize];
        let va = tet[ea];
        let vb = tet[eb];
        if is_on_surface(va) {
            MeshNode::Vertex(va)
        } else if is_on_surface(vb) {
            MeshNode::Vertex(vb)
        } else if va < vb {
            MeshNode::Edge(va, vb)
        } else {
            MeshNode::Edge(vb, va)
        }
    };

    for &[e0, e1, e2] in tris {
        let n0 = resolve_edge(e0);
        let n1 = resolve_edge(e1);
        let n2 = resolve_edge(e2);
        if n0 != n1 && n1 != n2 && n0 != n2 {
            emit([n0, n1, n2]);
        }
    }
}

////////////////////////////////////////////////////////////////////////////////
// Stage 3: Final Marching Tetrahedra Emission

#[allow(clippy::too_many_arguments)]
fn emit_marching_tetrahedra(
    tets: &[[u32; 4]],
    cur_pos: &[[f64; 3]],
    inside: &[bool],
    on_surface: &[bool],
    sign_edges: &[u64],
    edge_cuts: &[[f64; 3]],
    edge_ts: &[f64],
    alpha: f64,
) -> Mesh {
    let mut vert_mesh_id = vec![u32::MAX; cur_pos.len()];
    let mut edge_mesh_id = vec![u32::MAX; sign_edges.len()];
    let mut out = Mesh::new();

    let mut resolve_mesh_id = |va: u32, vb: u32| -> usize {
        if on_surface[va as usize] {
            let id = &mut vert_mesh_id[va as usize];
            if *id == u32::MAX {
                let next = out.vertices.len();
                let p = cur_pos[va as usize];
                out.vertices
                    .push(nalgebra::Vector3::new(p[0] as f32, p[1] as f32, p[2] as f32));
                *id = next as u32;
            }
            *id as usize
        } else if on_surface[vb as usize] {
            let id = &mut vert_mesh_id[vb as usize];
            if *id == u32::MAX {
                let next = out.vertices.len();
                let p = cur_pos[vb as usize];
                out.vertices
                    .push(nalgebra::Vector3::new(p[0] as f32, p[1] as f32, p[2] as f32));
                *id = next as u32;
            }
            *id as usize
        } else {
            let key = pack_edge(va, vb);
            let e_idx = sign_edges
                .binary_search(&key)
                .expect("unsnapped sign-changing edge must exist in initial sign_edges");
            let id = &mut edge_mesh_id[e_idx];
            if *id == u32::MAX {
                let next = out.vertices.len();
                let mut p = edge_cuts[e_idx];
                if alpha > 0.0 {
                    // If a near-vertex snap was rejected (e.g. at a geometric
                    // tangency/pinch or sharp knife edge), keeping the crossing
                    // strictly away from both unsnapped endpoints prevents
                    // distinct incident edges from collapsing or ULP-inverting
                    // under float32 STL quantization.
                    let (a, b) = if va < vb { (va, vb) } else { (vb, va) };
                    let pa = cur_pos[a as usize];
                    let pb = cur_pos[b as usize];
                    let edge_len = dist(pa, pb);
                    if edge_len > 0.0 {
                        let max_coord = pa[0]
                            .abs()
                            .max(pa[1].abs())
                            .max(pa[2].abs())
                            .max(pb[0].abs())
                            .max(pb[1].abs())
                            .max(pb[2].abs());
                        let ulp_f32 = (f64::from(f32::EPSILON) * max_coord)
                            .max(f64::from(f32::MIN_POSITIVE));
                        let t_min = (2e-4_f64.max(16.0 * ulp_f32 / edge_len))
                            .min(alpha)
                            .min(0.05);
                        let t = edge_ts[e_idx];
                        if t < t_min || t > 1.0 - t_min {
                            p = lerp3(pa, pb, t.clamp(t_min, 1.0 - t_min));
                        }
                    }
                }
                out.vertices
                    .push(nalgebra::Vector3::new(p[0] as f32, p[1] as f32, p[2] as f32));
                *id = next as u32;
            }
            *id as usize
        }
    };

    for &tet in tets {
        let mut mask = 0usize;
        if inside[tet[0] as usize] {
            mask |= 1;
        }
        if inside[tet[1] as usize] {
            mask |= 2;
        }
        if inside[tet[2] as usize] {
            mask |= 4;
        }
        if inside[tet[3] as usize] {
            mask |= 8;
        }
        let tris = MT_TABLE[mask];
        if tris.is_empty() {
            continue;
        }

        for &[e0, e1, e2] in tris {
            let [a0, b0] = TET_EDGES[e0 as usize];
            let [a1, b1] = TET_EDGES[e1 as usize];
            let [a2, b2] = TET_EDGES[e2 as usize];

            // Pre-check distinctness before allocating output vertices so
            // dropped degenerate cap triangles never leave orphan vertices.
            let n0 = tet_edge_node(tet[a0], tet[b0], on_surface);
            let n1 = tet_edge_node(tet[a1], tet[b1], on_surface);
            let n2 = tet_edge_node(tet[a2], tet[b2], on_surface);
            if n0 == n1 || n1 == n2 || n0 == n2 {
                continue;
            }

            let i0 = resolve_mesh_id(tet[a0], tet[b0]);
            let i1 = resolve_mesh_id(tet[a1], tet[b1]);
            let i2 = resolve_mesh_id(tet[a2], tet[b2]);
            out.triangles.push(nalgebra::Vector3::new(i0, i1, i2));
        }
    }

    out
}

#[inline]
fn tet_edge_node(va: u32, vb: u32, on_surface: &[bool]) -> MeshNode {
    if on_surface[va as usize] {
        MeshNode::Vertex(va)
    } else if on_surface[vb as usize] {
        MeshNode::Vertex(vb)
    } else if va < vb {
        MeshNode::Edge(va, vb)
    } else {
        MeshNode::Edge(vb, va)
    }
}

////////////////////////////////////////////////////////////////////////////////
// Geometry & packing helpers

#[inline]
const fn pack_edge(a: u32, b: u32) -> u64 {
    if a < b {
        ((a as u64) << 32) | (b as u64)
    } else {
        ((b as u64) << 32) | (a as u64)
    }
}

#[inline]
const fn unpack_edge(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, (packed & 0xFFFF_FFFF) as u32)
}

#[inline]
fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

#[inline]
fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    dist_sq(a, b).sqrt()
}

#[inline]
fn lerp3(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    let s = 1.0 - t;
    [
        s * a[0] + t * b[0],
        s * a[1] + t * b[1],
        s * a[2] + t * b[2],
    ]
}

#[inline]
fn to_f32_3(p: [f64; 3]) -> [f32; 3] {
    [p[0] as f32, p[1] as f32, p[2] as f32]
}

#[inline]
fn tet_signed_volume(
    a: [f64; 3],
    b: [f64; 3],
    c: [f64; 3],
    d: [f64; 3],
) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let ad = [d[0] - a[0], d[1] - a[1], d[2] - a[2]];
    let cr = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    (cr[0] * ad[0] + cr[1] * ad[1] + cr[2] * ad[2]) / 6.0
}

fn sort_and_dedup_u64(v: &mut Vec<u64>, threads: Option<&ThreadPool>) {
    if let Some(threads) = threads {
        threads.run(|| v.par_sort_unstable());
    } else {
        v.sort_unstable();
    }
    v.dedup();
}

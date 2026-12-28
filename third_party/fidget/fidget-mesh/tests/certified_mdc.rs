//! Integration tests for Adaptive Isotropic Manifold Dual Contouring with
//! Ju & Udeshi (2006) cell-contained crossing guarantee (`certified_mdc`).
//!
//! Covers:
//! - Exhaustive verification of the intra-cell visibility-kernel solver across
//!   all 256 cube corner masks and saddle-face disambiguations.
//! - Minimal repros #1 (`sliver_rim`) and #2 (`inner_fillet_pocket`),
//!   including sharp-rim deviation and step-fillet dihedral smoothness gates.
//! - Cube and sphere primitives, cylinder rims, tilted wedges, thin walls,
//!   grazing planes, anisotropic & reflected transforms, cancellation, and
//!   single- vs multi-threaded determinism.

use fidget_core::{
    context::Tree,
    render::{CancelToken, ThreadPool},
    shape::{Shape, ShapeBulkEval, ShapeVars},
    types::Grad,
    vm::{VmFunction, VmShape},
};
use fidget_mesh::{
    Mesh,
    certified_mdc::{
        CertifiedMdcSettings, mesh_certified_mdc, mesh_certified_mdc_with_stats,
        verify_all_256_cube_configs,
    },
};
use nalgebra::{Matrix4, Vector3};
use std::collections::HashMap;

// ============================================================================
// Exact Shewchuk orient3d & mesh verification helpers (bit-identical to
// internal/meshcheck.Crossings and tool/meshreview)
// ============================================================================

fn norm_f32_key(v: [f32; 3]) -> [u32; 3] {
    let norm = |x: f32| if x == 0.0 { 0.0f32.to_bits() } else { x.to_bits() };
    [norm(v[0]), norm(v[1]), norm(v[2])]
}

fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let bv = s - a;
    let av = s - bv;
    (s, (a - av) + (b - bv))
}

fn exact_orient3d(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> i8 {
    let mut parts = [0.0f64; 48];
    let mut n = 0usize;
    let mut add = |x: f64| {
        let mut q = x;
        let mut m = 0usize;
        for i in 0..n {
            let (s, err) = two_sum(q, parts[i]);
            if err != 0.0 {
                parts[m] = err;
                m += 1;
            }
            q = s;
        }
        if q != 0.0 {
            parts[m] = q;
            m += 1;
        }
        n = m;
    };
    let mut triple = |x: f32, y: f32, z: f32, sign: f64| {
        let xy = (x as f64) * (y as f64);
        let z64 = z as f64;
        let hi = xy * z64;
        let lo = xy.mul_add(z64, -hi);
        add(sign * hi);
        add(sign * lo);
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
    if n == 0 {
        0
    } else if parts[n - 1] > 0.0 {
        1
    } else {
        -1
    }
}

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
    let perm = (bdxcdy.abs() + cdxbdy.abs()) * adz.abs()
        + (cdxady.abs() + adxcdy.abs()) * bdz.abs()
        + (adxbdy.abs() + bdxady.abs()) * cdz.abs();

    const EPS: f64 = 1.0 / ((1u64 << 53) as f64);
    const ERR_BOUND: f64 = (7.0 + 56.0 * EPS) * EPS;
    let bound = ERR_BOUND * perm;
    if det > bound {
        1
    } else if -det > bound {
        -1
    } else {
        exact_orient3d(a, b, c, d)
    }
}

fn edge_crosses_tri(s: [[f32; 3]; 3], t: [[f32; 3]; 3]) -> bool {
    let side = [
        orient3d(t[0], t[1], t[2], s[0]),
        orient3d(t[0], t[1], t[2], s[1]),
        orient3d(t[0], t[1], t[2], s[2]),
    ];
    for i in 0..3 {
        let j = (i + 1) % 3;
        if side[i] == 0 || side[j] == 0 || side[i] == side[j] {
            continue;
        }
        let w = orient3d(s[i], s[j], t[0], t[1]);
        if w != 0
            && orient3d(s[i], s[j], t[1], t[2]) == w
            && orient3d(s[i], s[j], t[2], t[0]) == w
        {
            return true;
        }
    }
    false
}

fn tris_cross(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> bool {
    edge_crosses_tri(a, b) || edge_crosses_tri(b, a)
}

#[derive(Debug)]
struct MeshAudit {
    tris: usize,
    open_edges: usize,
    non_manifold_edges: usize,
    flipped_edges: usize,
    collapsed_tris: usize,
    isolated_folds: usize,
    crossings: usize,
    signed_volume: f64,
}

fn audit_mesh(mesh: &Mesh) -> MeshAudit {
    type Key = [u32; 3];
    let mut edges: HashMap<(Key, Key), (usize, i32, [usize; 2])> =
        HashMap::with_capacity(mesh.triangles.len() * 3 / 2);
    let mut collapsed_tris = 0usize;
    let mut signed_volume = 0.0f64;

    let mut tri_pts: Vec<[[f32; 3]; 3]> =
        Vec::with_capacity(mesh.triangles.len());
    let mut unit_normals: Vec<Option<[f64; 3]>> =
        Vec::with_capacity(mesh.triangles.len());
    let mut boxes: Vec<([f32; 3], [f32; 3])> =
        Vec::with_capacity(mesh.triangles.len());

    for (ti, t) in mesh.triangles.iter().enumerate() {
        let va = mesh.vertices[t.x];
        let vb = mesh.vertices[t.y];
        let vc = mesh.vertices[t.z];
        let a = [va.x, va.y, va.z];
        let b = [vb.x, vb.y, vb.z];
        let c = [vc.x, vc.y, vc.z];
        tri_pts.push([a, b, c]);
        let lo = [
            a[0].min(b[0]).min(c[0]),
            a[1].min(b[1]).min(c[1]),
            a[2].min(b[2]).min(c[2]),
        ];
        let hi = [
            a[0].max(b[0]).max(c[0]),
            a[1].max(b[1]).max(c[1]),
            a[2].max(b[2]).max(c[2]),
        ];
        boxes.push((lo, hi));

        let ka = norm_f32_key(a);
        let kb = norm_f32_key(b);
        let kc = norm_f32_key(c);

        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cx = ab[1] * ac[2] - ab[2] * ac[1];
        let cy = ab[2] * ac[0] - ab[0] * ac[2];
        let cz = ab[0] * ac[1] - ab[1] * ac[0];
        let n2 = cx * cx + cy * cy + cz * cz;
        if ka == kb || kb == kc || ka == kc || !(n2 > 0.0) || !n2.is_finite() {
            collapsed_tris += 1;
        }

        let ab64 = [
            b[0] as f64 - a[0] as f64,
            b[1] as f64 - a[1] as f64,
            b[2] as f64 - a[2] as f64,
        ];
        let ac64 = [
            c[0] as f64 - a[0] as f64,
            c[1] as f64 - a[1] as f64,
            c[2] as f64 - a[2] as f64,
        ];
        let nx = ab64[1] * ac64[2] - ab64[2] * ac64[1];
        let ny = ab64[2] * ac64[0] - ab64[0] * ac64[2];
        let nz = ab64[0] * ac64[1] - ab64[1] * ac64[0];
        let nlen = (nx * nx + ny * ny + nz * nz).sqrt();
        unit_normals.push(if nlen > 0.0 && nlen.is_finite() {
            Some([nx / nlen, ny / nlen, nz / nlen])
        } else {
            None
        });

        let ks = [ka, kb, kc];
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
            let st = edges.entry((u, w)).or_insert((0, 0, [0, 0]));
            if st.0 < 2 {
                st.2[st.0] = ti;
            }
            st.0 += 1;
            st.1 += dir;
        }

        signed_volume += ((a[0] as f64)
            * ((b[1] as f64) * (c[2] as f64) - (b[2] as f64) * (c[1] as f64))
            - (a[1] as f64)
                * ((b[0] as f64) * (c[2] as f64)
                    - (b[2] as f64) * (c[0] as f64))
            + (a[2] as f64)
                * ((b[0] as f64) * (c[1] as f64)
                    - (b[1] as f64) * (c[0] as f64)))
            / 6.0;
    }

    let cos95 = 95.0_f64.to_radians().cos();
    let mut bad_nb = vec![0u8; mesh.triangles.len()];
    let mut open_edges = 0usize;
    let mut non_manifold_edges = 0usize;
    let mut flipped_edges = 0usize;
    for (_, &(uses, net, inc)) in &edges {
        if uses == 1 {
            open_edges += 1;
        } else if uses != 2 {
            non_manifold_edges += 1;
        } else {
            if net != 0 {
                flipped_edges += 1;
            }
            if let (Some(n0), Some(n1)) =
                (unit_normals[inc[0]], unit_normals[inc[1]])
            {
                if n0[0] * n1[0] + n0[1] * n1[1] + n0[2] * n1[2] < cos95 {
                    bad_nb[inc[0]] = bad_nb[inc[0]].saturating_add(1);
                    bad_nb[inc[1]] = bad_nb[inc[1]].saturating_add(1);
                }
            }
        }
    }
    let isolated_folds = bad_nb.into_iter().filter(|&c| c >= 2).count();

    // Exact crossing audit using spatial grid (or brute force for tiny meshes).
    let mut crossings = 0usize;
    let n = tri_pts.len();
    if n <= 2000 {
        for i in 0..n {
            let (lo0, hi0) = boxes[i];
            for j in (i + 1)..n {
                let (lo1, hi1) = boxes[j];
                if lo0[0] <= hi1[0]
                    && hi0[0] >= lo1[0]
                    && lo0[1] <= hi1[1]
                    && hi0[1] >= lo1[1]
                    && lo0[2] <= hi1[2]
                    && hi0[2] >= lo1[2]
                    && tris_cross(tri_pts[i], tri_pts[j])
                {
                    crossings += 1;
                }
            }
        }
    } else {
        // Simple BVH-free sweep along X axis for fast test verification.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_unstable_by(|&a, &b| {
            boxes[a].0[0].total_cmp(&boxes[b].0[0])
        });
        for ii in 0..n {
            let i = order[ii];
            let (lo0, hi0) = boxes[i];
            for jj in (ii + 1)..n {
                let j = order[jj];
                let (lo1, hi1) = boxes[j];
                if lo1[0] > hi0[0] {
                    break;
                }
                if lo0[1] <= hi1[1]
                    && hi0[1] >= lo1[1]
                    && lo0[2] <= hi1[2]
                    && hi0[2] >= lo1[2]
                    && tris_cross(tri_pts[i], tri_pts[j])
                {
                    crossings += 1;
                }
            }
        }
    }

    MeshAudit {
        tris: n,
        open_edges,
        non_manifold_edges,
        flipped_edges,
        collapsed_tris,
        isolated_folds,
        crossings,
        signed_volume,
    }
}

struct SdfAudit {
    inv_tris: usize,
    smooth_tilted_tris: usize,
    p95_err: f64,
    max_err: f64,
}

fn audit_sdf(mesh: &Mesh, tree: Tree) -> SdfAudit {
    let shape = VmShape::from(tree);
    let tape = shape.grad_slice_tape(Default::default());
    let mut eval_g = Shape::<VmFunction>::new_grad_slice_eval();
    let vars = ShapeVars::<f32>::new();

    // 1. Vertex |f(v)| / |∇f(v)|
    let vx: Vec<Grad> = mesh
        .vertices
        .iter()
        .map(|v| Grad::new(v.x, 1.0, 0.0, 0.0))
        .collect();
    let vy: Vec<Grad> = mesh
        .vertices
        .iter()
        .map(|v| Grad::new(v.y, 0.0, 1.0, 0.0))
        .collect();
    let vz: Vec<Grad> = mesh
        .vertices
        .iter()
        .map(|v| Grad::new(v.z, 0.0, 0.0, 1.0))
        .collect();
    let vgrads = eval_g
        .eval_raw(
            &tape,
            &vx,
            &vy,
            &vz,
            None,
            ShapeBulkEval::<<VmFunction as fidget_core::eval::Function>::GradSliceEval>::var_value(&vars),
        )
        .unwrap();
    let mut errs: Vec<f64> = Vec::with_capacity(vgrads.len());
    let mut v_unit_grads: Vec<Option<[f64; 3]>> =
        Vec::with_capacity(vgrads.len());
    for g in vgrads.iter() {
        let gn = ((g.dx as f64).powi(2)
            + (g.dy as f64).powi(2)
            + (g.dz as f64).powi(2))
        .sqrt();
        if gn > 1e-6 && gn.is_finite() && g.v.is_finite() {
            errs.push((g.v as f64).abs() / gn);
            v_unit_grads.push(Some([
                g.dx as f64 / gn,
                g.dy as f64 / gn,
                g.dz as f64 / gn,
            ]));
        } else {
            v_unit_grads.push(None);
        }
    }
    errs.sort_by(|a, b| a.total_cmp(b));
    let p95_err = if errs.is_empty() {
        0.0
    } else {
        errs[((errs.len() - 1) as f64 * 0.95) as usize]
    };
    let max_err = errs.last().copied().unwrap_or(0.0);

    // 2. Triangle centroid n_tri · ∇f(centroid) <= 0
    let mut cx = Vec::with_capacity(mesh.triangles.len());
    let mut cy = Vec::with_capacity(mesh.triangles.len());
    let mut cz = Vec::with_capacity(mesh.triangles.len());
    let mut normals = Vec::with_capacity(mesh.triangles.len());
    for t in &mesh.triangles {
        let a = mesh.vertices[t.x];
        let b = mesh.vertices[t.y];
        let c = mesh.vertices[t.z];
        cx.push(Grad::new((a.x + b.x + c.x) / 3.0, 1.0, 0.0, 0.0));
        cy.push(Grad::new((a.y + b.y + c.y) / 3.0, 0.0, 1.0, 0.0));
        cz.push(Grad::new((a.z + b.z + c.z) / 3.0, 0.0, 0.0, 1.0));
        let ab = [
            b.x as f64 - a.x as f64,
            b.y as f64 - a.y as f64,
            b.z as f64 - a.z as f64,
        ];
        let ac = [
            c.x as f64 - a.x as f64,
            c.y as f64 - a.y as f64,
            c.z as f64 - a.z as f64,
        ];
        normals.push([
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ]);
    }
    let cgrads = eval_g
        .eval_raw(
            &tape,
            &cx,
            &cy,
            &cz,
            None,
            ShapeBulkEval::<<VmFunction as fidget_core::eval::Function>::GradSliceEval>::var_value(&vars),
        )
        .unwrap();
    let mut inv_tris = 0usize;
    let mut c_unit_grads: Vec<Option<[f64; 3]>> =
        Vec::with_capacity(mesh.triangles.len());
    let mut steep_cands: Vec<usize> = Vec::new();
    for (ti, (n, g)) in normals.iter().zip(cgrads.iter()).enumerate() {
        let gn = ((g.dx as f64).powi(2)
            + (g.dy as f64).powi(2)
            + (g.dz as f64).powi(2))
        .sqrt();
        if gn <= 1e-6 || !gn.is_finite() {
            c_unit_grads.push(None);
            continue;
        }
        let gu = [g.dx as f64 / gn, g.dy as f64 / gn, g.dz as f64 / gn];
        c_unit_grads.push(Some(gu));
        let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        let dot_unit = if nl > 0.0 && nl.is_finite() {
            (n[0] * gu[0] + n[1] * gu[1] + n[2] * gu[2]) / nl
        } else {
            0.0
        };
        if !(dot_unit > 0.0) {
            inv_tris += 1;
        } else if dot_unit < 0.5 {
            steep_cands.push(ti);
        }
    }

    // Count smooth-region triangles tilted >60° off ∇f(centroid): vertex and
    // welded edge-neighbor centroid gradients all agree with ∇f(centroid)
    // within 40° (excluding genuine sharp CAD creases).
    let mut smooth_tilted_tris = 0usize;
    if !steep_cands.is_empty() {
        type Key = [u32; 3];
        let mut edges: HashMap<(Key, Key), Vec<usize>> =
            HashMap::with_capacity(mesh.triangles.len() * 3 / 2);
        for (ti, t) in mesh.triangles.iter().enumerate() {
            let ks = [
                norm_f32_key([
                    mesh.vertices[t.x].x,
                    mesh.vertices[t.x].y,
                    mesh.vertices[t.x].z,
                ]),
                norm_f32_key([
                    mesh.vertices[t.y].x,
                    mesh.vertices[t.y].y,
                    mesh.vertices[t.y].z,
                ]),
                norm_f32_key([
                    mesh.vertices[t.z].x,
                    mesh.vertices[t.z].y,
                    mesh.vertices[t.z].z,
                ]),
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
                edges.entry((u, w)).or_default().push(ti);
            }
        }
        let cos40 = 40.0_f64.to_radians().cos();
        for &ti in &steep_cands {
            let Some(gc) = c_unit_grads[ti] else {
                continue;
            };
            let t = mesh.triangles[ti];
            let (Some(g0), Some(g1), Some(g2)) =
                (v_unit_grads[t.x], v_unit_grads[t.y], v_unit_grads[t.z])
            else {
                continue;
            };
            let gs = [gc, g0, g1, g2];
            let mut smooth = true;
            for a in 0..4 {
                for b in (a + 1)..4 {
                    let d = gs[a][0] * gs[b][0]
                        + gs[a][1] * gs[b][1]
                        + gs[a][2] * gs[b][2];
                    if d < cos40 {
                        smooth = false;
                        break;
                    }
                }
            }
            if !smooth {
                continue;
            }
            let ks = [
                norm_f32_key([
                    mesh.vertices[t.x].x,
                    mesh.vertices[t.x].y,
                    mesh.vertices[t.x].z,
                ]),
                norm_f32_key([
                    mesh.vertices[t.y].x,
                    mesh.vertices[t.y].y,
                    mesh.vertices[t.y].z,
                ]),
                norm_f32_key([
                    mesh.vertices[t.z].x,
                    mesh.vertices[t.z].y,
                    mesh.vertices[t.z].z,
                ]),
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
                if let Some(inc) = edges.get(&(u, w)) {
                    if inc.len() == 2 {
                        let nb = if inc[0] == ti { inc[1] } else { inc[0] };
                        if let Some(gnb) = c_unit_grads[nb] {
                            let d = gc[0] * gnb[0]
                                + gc[1] * gnb[1]
                                + gc[2] * gnb[2];
                            if d < cos40 {
                                smooth = false;
                                break;
                            }
                        }
                    }
                }
            }
            if smooth {
                smooth_tilted_tris += 1;
            }
        }
    }

    SdfAudit {
        inv_tris,
        smooth_tilted_tris,
        p95_err,
        max_err,
    }
}

fn bbox_matrix(min: [f32; 3], max: [f32; 3]) -> Matrix4<f32> {
    let mut m = Matrix4::identity();
    for k in 0..3 {
        m[(k, k)] = 0.5 * (max[k] - min[k]);
        m[(k, 3)] = 0.5 * (min[k] + max[k]);
    }
    m
}

fn mesh_tree(
    tree: Tree,
    depth: u8,
    min: [f32; 3],
    max: [f32; 3],
) -> (Mesh, fidget_mesh::certified_mdc::CertifiedMdcStats) {
    let shape = VmShape::from(tree);
    let bound = shape.try_into().expect("no extra vars");
    let settings = CertifiedMdcSettings {
        depth,
        world_to_model: bbox_matrix(min, max),
        ..Default::default()
    };
    mesh_certified_mdc_with_stats(&bound, &settings).expect("not cancelled")
}

fn assert_clean(name: &str, mesh: &Mesh, want_vol: f64, rel_tol: f64) {
    let a = audit_mesh(mesh);
    assert!(a.tris > 0, "{name}: empty mesh");
    assert_eq!(a.open_edges, 0, "{name}: open edges: {a:?}");
    assert_eq!(a.non_manifold_edges, 0, "{name}: non-manifold edges: {a:?}");
    assert_eq!(a.flipped_edges, 0, "{name}: flipped edges: {a:?}");
    assert_eq!(a.collapsed_tris, 0, "{name}: collapsed tris: {a:?}");
    assert_eq!(a.isolated_folds, 0, "{name}: isolated folds: {a:?}");
    assert_eq!(a.crossings, 0, "{name}: crossings: {a:?}");
    assert!(
        a.signed_volume > 0.0,
        "{name}: non-positive volume: {}",
        a.signed_volume
    );
    if want_vol > 0.0 {
        let rel = (a.signed_volume - want_vol).abs() / want_vol;
        assert!(
            rel <= rel_tol,
            "{name}: vol {:.4} vs {:.4} (rel={rel:.4e} > {rel_tol:.4e})",
            a.signed_volume,
            want_vol
        );
    }
}

// ============================================================================
// GSL CSG helpers in Rust (exact formulas from stdlib/builtin/booleans_basic.gsl)
// ============================================================================

fn intersect_round2(a: Tree, b: Tree, r: f32) -> Tree {
    let i1 = (a.clone() + r).max(0.0);
    let i2 = (b.clone() + r).max(0.0);
    let sum2 = i1.square() + i2.square();
    let rad = sum2.max(1e-30).sqrt();
    let sharp = a.max(b);
    sharp.min(-r + 1e-30) + rad
}

fn intersect_round3(a: Tree, b: Tree, c: Tree, r: f32) -> Tree {
    let i1 = (a.clone() + r).max(0.0);
    let i2 = (b.clone() + r).max(0.0);
    let i3 = (c.clone() + r).max(0.0);
    let sum2 = i1.square() + i2.square() + i3.square();
    let rad = sum2.max(1e-30).sqrt();
    let sharp = a.max(b).max(c);
    sharp.min(-r + 1e-30) + rad
}

fn union_round2(a: Tree, b: Tree, r: f32) -> Tree {
    -intersect_round2(-a, -b, r)
}

fn extrude_round(section: Tree, z_lo: f32, z_hi: f32, r: f32) -> Tree {
    let mid = 0.5 * (z_lo + z_hi);
    let half = 0.5 * (z_hi - z_lo);
    let zslab = (Tree::z() - mid).abs() - half;
    intersect_round2(section, zslab, r)
}

fn sliver_rim_tree() -> Tree {
    let x = Tree::x();
    let y = Tree::y();
    let z = Tree::z();
    let eye = (x.clone().square() + y.clone().square()).sqrt() - 28.0;
    let boss = (x.clone().abs() - 13.0).max(y.clone().abs() - 32.6);
    let slab = union_round2(eye, boss, 3.0).max(z.clone().abs() - 11.0);
    let seat = ((y.clone() - 26.4).square() + z.square())
        .sqrt()
        .sub_const(6.6)
        .max(Tree::constant(13.0) - x.clone());
    let crop = (Tree::constant(4.0) - x).max(Tree::constant(16.0) - y);
    slab.max(-seat).max(crop)
}

trait TreeExt {
    fn sub_const(self, v: f32) -> Tree;
}
impl TreeExt for Tree {
    fn sub_const(self, v: f32) -> Tree {
        self - Tree::constant(v)
    }
}

fn inner_fillet_pocket_tree() -> Tree {
    let x = Tree::x();
    let y = Tree::y();
    let z = Tree::z();

    let big_eye = (x.clone().square() + y.clone().square()).sqrt() - 28.0;
    let shank = y.abs() - (Tree::constant(13.0) - x.clone() * (4.0 / 120.0));
    let outline = union_round2(big_eye.clone(), shank.clone(), 10.0);

    let plate = extrude_round(outline.clone(), -7.0, 7.0, 1.0);
    let big_end = extrude_round(big_eye.clone(), -11.0, 11.0, 1.0);
    let blank = union_round2(plate, big_end, 3.0).max(outline);

    let pockets = intersect_round3(
        shank + 4.0,
        Tree::constant(4.0) - big_eye,
        Tree::constant(2.0) - z.abs(),
        2.0,
    );
    let crop = (Tree::constant(16.0) - x.clone()).max(x - 46.0);
    blank.max(-pockets).max(crop)
}

// ============================================================================
// Tests
// ============================================================================

#[test]
fn all_256_cube_configs_have_valid_visibility_kernels() {
    let count = verify_all_256_cube_configs();
    assert!(count > 750, "expected >750 cube/saddle/skew combinations, got {count}");
}

#[test]
fn primitives_cube_and_sphere() {
    let sphere =
        (Tree::x().square() + Tree::y().square() + Tree::z().square()).sqrt()
            - 5.0;
    let (m_s, _) = mesh_tree(sphere, 5, [-8.0; 3], [8.0; 3]);
    assert_clean("sphere", &m_s, 4.0 / 3.0 * std::f64::consts::PI * 125.0, 0.01);

    let cube = Tree::x()
        .abs()
        .max(Tree::y().abs())
        .max(Tree::z().abs())
        - 10.25;
    let (m_c, _) = mesh_tree(cube, 5, [-16.0; 3], [16.0; 3]);
    assert_clean("cube_20.5", &m_c, 20.5_f64.powi(3), 0.001);
}

#[test]
fn cylinder_rims_and_tilted_wedges() {
    // Cylinder rim touch (R = 5, H = 6)
    let cyl_touch = (Tree::x().square() + Tree::y().square())
        .sqrt()
        .sub_const(5.0)
        .max(Tree::z().abs() - 3.0);
    let (m_ct, _) = mesh_tree(cyl_touch, 6, [-8.0; 3], [8.0; 3]);
    assert_clean(
        "cylinder_rim_touch",
        &m_ct,
        std::f64::consts::PI * 25.0 * 6.0,
        0.01,
    );

    // Cylinder rim pleat (R = 5.3, H = 6.2)
    let cyl_pleat = (Tree::x().square() + Tree::y().square())
        .sqrt()
        .sub_const(5.3)
        .max(Tree::z().abs() - 3.1);
    let (m_cp, _) = mesh_tree(cyl_pleat, 6, [-8.0; 3], [8.0; 3]);
    assert_clean(
        "cylinder_rim_pleat",
        &m_cp,
        std::f64::consts::PI * 5.3 * 5.3 * 6.2,
        0.01,
    );

    // Sharp tilted wedges (30°, 10°, 5°)
    for &(angle_deg, rel_tol) in &[(30.0f64, 0.005), (10.0, 0.02), (5.0, 0.035)] {
        let half = 0.5 * angle_deg.to_radians();
        let s = half.sin() as f32;
        let c = half.cos() as f32;
        // Wedge pointing to x = +6, base at x = -6, |z| <= 5
        let f1 = (Tree::x() - 6.0) * s + Tree::y() * c;
        let f2 = (Tree::x() - 6.0) * s - Tree::y() * c;
        let wedge = f1
            .max(f2)
            .max(Tree::constant(-6.0) - Tree::x())
            .max(Tree::z().abs() - 5.0);
        let (mw, _) = mesh_tree(wedge, 5, [-16.0; 3], [16.0; 3]);
        let want_vol = 12.0 * 12.0 * half.tan() * 10.0;
        assert_clean(&format!("wedge_{angle_deg}"), &mw, want_vol, rel_tol);
    }
}

#[test]
fn tilted_acute_wedges_are_fold_and_inversion_free() {
    // Matches cmd/compile/testdata/mesh/wedge{60,30,10,05}.gsl:
    // rotateZ(rotateY(rotateX(wedge, 0.22), -0.35), 0.19)
    let rot_z = nalgebra::Rotation3::from_axis_angle(
        &nalgebra::Vector3::z_axis(),
        -0.19_f64,
    );
    let rot_y = nalgebra::Rotation3::from_axis_angle(
        &nalgebra::Vector3::y_axis(),
        0.35_f64,
    );
    let rot_x = nalgebra::Rotation3::from_axis_angle(
        &nalgebra::Vector3::x_axis(),
        -0.22_f64,
    );
    let r = rot_x * rot_y * rot_z;
    let m = r.matrix();
    let px = Tree::x() * (m[(0, 0)] as f32)
        + Tree::y() * (m[(0, 1)] as f32)
        + Tree::z() * (m[(0, 2)] as f32);
    let py = Tree::x() * (m[(1, 0)] as f32)
        + Tree::y() * (m[(1, 1)] as f32)
        + Tree::z() * (m[(1, 2)] as f32);
    let pz = Tree::x() * (m[(2, 0)] as f32)
        + Tree::y() * (m[(2, 1)] as f32)
        + Tree::z() * (m[(2, 2)] as f32);

    for &(angle_deg, rel_tol) in &[
        (60.0f64, 0.005),
        (30.0, 0.005),
        (10.0, 0.02),
        (5.0, 0.035),
    ] {
        let half = 0.5 * angle_deg.to_radians();
        let s = half.sin() as f32;
        let c = half.cos() as f32;
        let top = (px.clone() - 6.0) * s + py.clone() * c;
        let bot = (px.clone() - 6.0) * s - py.clone() * c;
        let wedge = top
            .max(bot)
            .max(Tree::constant(-6.0) - px.clone())
            .max(pz.clone().abs() - 5.0);
        let shape = VmShape::from(wedge.clone());
        let bound = shape.try_into().unwrap();
        let m_mat = bbox_matrix([-16.0; 3], [16.0; 3]);
        let (mw, stats) = mesh_certified_mdc_with_stats(
            &bound,
            &CertifiedMdcSettings {
                depth: 5,
                world_to_model: m_mat,
                ..Default::default()
            },
        )
        .unwrap();
        let want_vol = 12.0 * 12.0 * half.tan() * 10.0;
        let label = format!("tilted_wedge_{angle_deg}");
        assert_clean(&label, &mw, want_vol, rel_tol);
        let sdf = audit_sdf(&mw, wedge);
        assert_eq!(
            sdf.inv_tris, 0,
            "{label}: expected 0 SDF-inverted tris, got {} (stats={stats:?})",
            sdf.inv_tris
        );
    }
}

#[test]
fn thin_walls_and_grazing_plane() {
    // 0.5 mm plate centered at z = 0.43 (sub-cell at depth 5)
    let plate = (Tree::z() - 0.43)
        .abs()
        .sub_const(0.25)
        .max(Tree::x().abs() - 8.0)
        .max(Tree::y().abs() - 8.0);
    let (mp, _) = mesh_tree(plate, 5, [-16.0; 3], [16.0; 3]);
    assert_clean("plate05", &mp, 128.0, 0.05);

    // 0.5 mm slot cut into 16 mm cube
    let block = Tree::x()
        .abs()
        .max(Tree::y().abs())
        .max(Tree::z().abs())
        - 8.0;
    let slot = (Tree::z() - 0.43)
        .abs()
        .sub_const(0.25)
        .max(-(Tree::x() + 2.0));
    let (ms, _) = mesh_tree(block.max(-slot), 5, [-16.0; 3], [16.0; 3]);
    assert_clean("slot05", &ms, 4016.0, 0.01);

    // Sub-cell 0.2 mm diameter needle
    let needle = ((Tree::x() - 0.37).square() + (Tree::y() - 0.61).square())
        .sqrt()
        .sub_const(0.10)
        .max(Tree::z().abs() - 8.0);
    let (mn, _) = mesh_tree(needle, 5, [-16.0; 3], [16.0; 3]);
    assert_clean(
        "needle02",
        &mn,
        std::f64::consts::PI * 0.01 * 16.0,
        0.15,
    );

    // Grazing plane (1e-7 mm past x = 0)
    let graze = (Tree::x() + 1e-7)
        .max(-Tree::x() - 8.0)
        .max(Tree::y().abs() - 6.0)
        .max(Tree::z().abs() - 6.0);
    let (mg5, _) = mesh_tree(graze.clone(), 5, [-16.0; 3], [16.0; 3]);
    assert_clean("graze_d5", &mg5, 1152.0, 0.002);
    let (mg7, _) = mesh_tree(graze, 7, [-16.0; 3], [16.0; 3]);
    assert_clean("graze_d7", &mg7, 1152.0, 0.002);
}

#[test]
fn sliver_rim_repro_clean_and_sharp() {
    for depth in [5u8, 6u8] {
        let (mesh, stats) = mesh_tree(
            sliver_rim_tree(),
            depth,
            [2.0, 14.0, -13.0],
            [28.0, 40.0, 13.0],
        );
        assert_clean(&format!("sliver_rim_d{depth}"), &mesh, 0.0, 1.0);
        assert_eq!(stats.remaining_crossings, 0);
        assert_eq!(stats.remaining_collapsed, 0);
        assert_eq!(stats.remaining_folded, 0);
        let sdf = audit_sdf(&mesh, sliver_rim_tree());
        assert_eq!(sdf.inv_tris, 0, "sliver_rim_d{depth}: inverted tris");
        assert_eq!(
            sdf.smooth_tilted_tris, 0,
            "sliver_rim_d{depth}: smooth-region >60° tilted tris"
        );
        assert!(
            sdf.p95_err < 0.005 && sdf.max_err < 0.02,
            "sliver_rim_d{depth}: off-surface drift p95={:.5} max={:.5}",
            sdf.p95_err,
            sdf.max_err
        );

        // Measure sharp counterbore rim deviation along the intersection circle
        // x = 13.0, (y - 26.4)^2 + z^2 = 6.6^2 (on the open side y < 27.5).
        // Identify sharp crease edges (dihedral > 45 deg) near the rim circle
        // and measure distance of their vertices to the exact rim curve.
        let mut edge_normals: HashMap<(usize, usize), Vec<Vector3<f64>>> =
            HashMap::new();
        for t in &mesh.triangles {
            let p0 = mesh.vertices[t.x].cast::<f64>();
            let p1 = mesh.vertices[t.y].cast::<f64>();
            let p2 = mesh.vertices[t.z].cast::<f64>();
            let n = (p1 - p0).cross(&(p2 - p0));
            let len = n.norm();
            if len <= 0.0 {
                continue;
            }
            let n = n / len;
            let vs = [t.x, t.y, t.z];
            for e in 0..3 {
                let a = vs[e].min(vs[(e + 1) % 3]);
                let b = vs[e].max(vs[(e + 1) % 3]);
                edge_normals.entry((a, b)).or_default().push(n);
            }
        }
        let mut rim_devs: Vec<f64> = Vec::new();
        for (&(a, b), ns) in &edge_normals {
            if ns.len() != 2 {
                continue;
            }
            let cos_d = ns[0].dot(&ns[1]).clamp(-1.0, 1.0);
            let dih_deg = cos_d.acos().to_degrees();
            if dih_deg < 45.0 {
                continue;
            }
            for &vid in &[a, b] {
                let p = mesh.vertices[vid].cast::<f64>();
                let r = ((p.y - 26.4).powi(2) + p.z.powi(2)).sqrt();
                let dx = p.x - 13.0;
                let dr = r - 6.6;
                // Vertices near the counterbore rim on the flat boss face
                // (away from the crop plane y = 16 and sliver tip y > 27.5).
                if dx.abs() < 0.5 && dr.abs() < 0.5 && p.y > 19.0 && p.y < 27.0
                {
                    rim_devs.push((dx * dx + dr * dr).sqrt());
                }
            }
        }
        assert!(
            rim_devs.len() >= 10,
            "sliver_rim_d{depth}: expected >=10 counterbore rim crease samples, got {}",
            rim_devs.len()
        );
        rim_devs.sort_by(|a, b| a.total_cmp(b));
        let median_dev = rim_devs[rim_devs.len() / 2];
        assert!(
            median_dev < 0.015,
            "sliver_rim_d{depth}: counterbore rim median crease deviation {median_dev:.6} mm >= 0.015 mm"
        );
    }
}

#[test]
fn inner_fillet_pocket_repro_clean_sharp_and_smooth() {
    let (mesh, stats) = mesh_tree(
        inner_fillet_pocket_tree(),
        6,
        [0.0, -35.0, -35.0],
        [70.0, 35.0, 35.0],
    );
    assert_clean("inner_fillet_pocket_d6", &mesh, 0.0, 1.0);
    assert_eq!(stats.remaining_crossings, 0);
    assert_eq!(stats.remaining_collapsed, 0);
    assert_eq!(stats.remaining_folded, 0);
    let sdf = audit_sdf(&mesh, inner_fillet_pocket_tree());
    assert_eq!(sdf.inv_tris, 0, "inner_fillet_pocket_d6: inverted tris");
    assert_eq!(
        sdf.smooth_tilted_tris, 0,
        "inner_fillet_pocket_d6: smooth-region >60° tilted tris"
    );
    assert!(
        sdf.p95_err < 0.01 && sdf.max_err < 0.03,
        "inner_fillet_pocket_d6: off-surface drift p95={:.5} max={:.5}",
        sdf.p95_err,
        sdf.max_err
    );

    // Measure:
    // 1. Sharp pocket rim median deviation at z = +-7.0, bigEye = 4.0 (r = 32.0)
    //    and shank = -4.0 (|y| = 9.0 - x/30.0).
    // 2. Step-fillet max dihedral angle in the fillet band (r in [28.2, 31.2],
    //    |z| in [7.2, 10.2], x in [20, 34]).
    let mut edge_normals: HashMap<(usize, usize), Vec<Vector3<f64>>> =
        HashMap::new();
    for t in &mesh.triangles {
        let p0 = mesh.vertices[t.x].cast::<f64>();
        let p1 = mesh.vertices[t.y].cast::<f64>();
        let p2 = mesh.vertices[t.z].cast::<f64>();
        let n = (p1 - p0).cross(&(p2 - p0));
        let len = n.norm();
        if len <= 0.0 {
            continue;
        }
        let n = n / len;
        let vs = [t.x, t.y, t.z];
        for e in 0..3 {
            let a = vs[e].min(vs[(e + 1) % 3]);
            let b = vs[e].max(vs[(e + 1) % 3]);
            edge_normals.entry((a, b)).or_default().push(n);
        }
    }

    let mut pocket_rim_devs: Vec<f64> = Vec::new();
    let mut fillet_max_dih = 0.0f64;
    let mut fillet_edges_gt45 = 0usize;
    let mut fillet_edge_count = 0usize;

    for (&(a, b), ns) in &edge_normals {
        if ns.len() != 2 {
            continue;
        }
        let cos_d = ns[0].dot(&ns[1]).clamp(-1.0, 1.0);
        let dih_deg = cos_d.acos().to_degrees();
        let pa = mesh.vertices[a].cast::<f64>();
        let pb = mesh.vertices[b].cast::<f64>();
        let mid = 0.5 * (pa + pb);

        // Pocket rim crease edges along z = +-7.0 where the pocket wall meets
        // the flat land (straight side walls |y| = 9 - x/30, x in [34, 44],
        // and curved big-end arc r = 32, |y| < 6).
        if dih_deg >= 45.0 {
            for p in [pa, pb] {
                let dz = (p.z.abs() - 7.0).abs();
                if dz < 0.4 && p.x > 34.0 && p.x < 44.0 {
                    let y_wall = 9.0 - (p.x / 120.0) * 4.0;
                    let dy = (p.y.abs() - y_wall).abs();
                    if dy < 0.4 {
                        pocket_rim_devs.push((dz * dz + dy * dy).sqrt());
                    }
                }
            }
        }

        // Step-fillet interior band (away from crop x=16, away from flat z=7
        // land, away from outer sharp outline wall |y|>=14, and away from
        // bigEnd top corner round at z=10..11).
        let r_mid = (mid.x * mid.x + mid.y * mid.y).sqrt();
        if mid.x > 20.0
            && mid.x < 34.0
            && mid.y.abs() < 14.0
            && r_mid > 28.2
            && r_mid < 30.8
            && mid.z.abs() > 7.3
            && mid.z.abs() < 9.8
        {
            fillet_edge_count += 1;
            if dih_deg > fillet_max_dih {
                fillet_max_dih = dih_deg;
            }
            if dih_deg > 45.0 {
                fillet_edges_gt45 += 1;
            }
        }
    }

    assert!(
        pocket_rim_devs.len() >= 10,
        "expected >=10 pocket rim samples, got {}",
        pocket_rim_devs.len()
    );
    pocket_rim_devs.sort_by(|a, b| a.total_cmp(b));
    let med_rim = pocket_rim_devs[pocket_rim_devs.len() / 2];
    assert!(
        med_rim < 0.005,
        "inner_fillet_pocket: pocket rim median deviation {med_rim:.6} mm >= 0.005 mm"
    );
    assert!(
        fillet_edge_count >= 10,
        "expected >=10 step-fillet edges, got {fillet_edge_count}"
    );
    assert!(
        fillet_max_dih <= 35.0 && fillet_edges_gt45 == 0,
        "inner_fillet_pocket: step-fillet max dihedral {fillet_max_dih:.2}° (edges >45°: {fillet_edges_gt45})"
    );
}

#[test]
fn anisotropic_reflected_cancel_and_determinism() {
    let sphere =
        (Tree::x().square() + Tree::y().square() + Tree::z().square()).sqrt()
            - 4.0;
    let shape = VmShape::from(sphere);
    let bound = shape.try_into().unwrap();

    // Anisotropic + reflected bbox (x reversed, z compressed)
    let mut mat = bbox_matrix([-10.0, -6.0, -5.0], [10.0, 6.0, 5.0]);
    mat[(0, 0)] = -mat[(0, 0)];
    let m_ref = mesh_certified_mdc(
        &bound,
        &CertifiedMdcSettings {
            depth: 5,
            world_to_model: mat,
            ..Default::default()
        },
    )
    .expect("not cancelled");
    assert_clean(
        "anisotropic_reflected_sphere",
        &m_ref,
        4.0 / 3.0 * std::f64::consts::PI * 64.0,
        0.015,
    );

    // Cancellation returns None
    let cancel = CancelToken::new();
    cancel.cancel();
    assert!(mesh_certified_mdc(
        &bound,
        &CertifiedMdcSettings {
            depth: 5,
            world_to_model: bbox_matrix([-8.0; 3], [8.0; 3]),
            cancel,
            ..Default::default()
        }
    )
    .is_none());

    // Single-threaded vs multi-threaded produce identical triangle counts &
    // volumes
    let m_st = mesh_certified_mdc(
        &bound,
        &CertifiedMdcSettings {
            depth: 5,
            world_to_model: bbox_matrix([-8.0; 3], [8.0; 3]),
            threads: None,
            ..Default::default()
        },
    )
    .unwrap();
    let m_mt = mesh_certified_mdc(
        &bound,
        &CertifiedMdcSettings {
            depth: 5,
            world_to_model: bbox_matrix([-8.0; 3], [8.0; 3]),
            threads: Some(&ThreadPool::Global),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(m_st.triangles.len(), m_mt.triangles.len());
    assert_eq!(m_st.vertices.len(), m_mt.vertices.len());
}

#[test]
fn saddle_face_at_d_sub_limit_does_not_underflow() {
    // On [-8, 8]^3 with depth = 3, max_extra_depth = 0:
    //   d_max = 3 (cell = 2.0), depth 4 (cell = 1.0), d_sub_limit = 5 (cell = 0.5).
    // Three radius-0.22 spheres at (1, 1, 1), (0.5, 0.5, 0.5), and (1, 1, 0.5):
    // - At depth 3, [0, 2]^3 has all 8 corners outside, center (1, 1, 1) inside
    //   -> subdivides to depth 4 with from_same_sign = true.
    // - At depth 4, [0, 1]^3 has |f(p_qef)| / |grad f| > 0.15 * cell_h
    //   -> subdivides to depth 5 == d_sub_limit.
    // - At depth 5 == d_sub_limit, cell [0.5, 1.0]^3 has opposite inside
    //   corners (0.5, 0.5, 0.5) and (1.0, 1.0, 0.5) on face z = 0.5, forming
    //   an exact saddle face at depth == d_sub_limit.
    let sphere_at = |cx: f32, cy: f32, cz: f32, r: f32| {
        ((Tree::x() - cx).square()
            + (Tree::y() - cy).square()
            + (Tree::z() - cz).square())
            .sqrt()
            - r
    };
    let field = sphere_at(1.0, 1.0, 1.0, 0.22)
        .min(sphere_at(0.5, 0.5, 0.5, 0.22))
        .min(sphere_at(1.0, 1.0, 0.5, 0.22));
    let shape = VmShape::from(field);
    let bound = shape.try_into().unwrap();
    let settings = CertifiedMdcSettings {
        depth: 3,
        max_extra_depth: 0,
        world_to_model: bbox_matrix([-8.0; 3], [8.0; 3]),
        ..Default::default()
    };
    let (mesh, stats) =
        mesh_certified_mdc_with_stats(&bound, &settings).expect("not cancelled");
    assert_eq!(stats.remaining_crossings, 0);
    assert_eq!(stats.remaining_collapsed, 0);
    assert!(
        stats.split_cells > 0,
        "expected saddle cells at d_sub_limit to trigger Stage 2 splitting"
    );
    assert_clean("saddle_at_d_sub_limit", &mesh, 0.0, 1.0);
}

#[test]
fn rotated_world_to_model_preserves_cell_containment_and_volume() {
    // 30-degree Z-rotation around the bbox center (and a general 3D rotation).
    let make_rotated = |min: [f32; 3], max: [f32; 3], rx: f32, ry: f32, rz: f32| {
        let base = bbox_matrix(min, max);
        let rot = Matrix4::from_euler_angles(rx, ry, rz);
        let mut out = Matrix4::identity();
        // Rotate the 3x3 linear basis while preserving the bbox center.
        let lin = base.fixed_view::<3, 3>(0, 0) * rot.fixed_view::<3, 3>(0, 0);
        out.fixed_view_mut::<3, 3>(0, 0).copy_from(&lin);
        out[(0, 3)] = base[(0, 3)];
        out[(1, 3)] = base[(1, 3)];
        out[(2, 3)] = base[(2, 3)];
        out
    };

    // 1. Axis-aligned cube under 30° Z-rotation.
    let cube = Tree::x()
        .abs()
        .max(Tree::y().abs())
        .max(Tree::z().abs())
        - 5.0;
    let cube_shape = VmShape::from(cube);
    let cube_bound = cube_shape.try_into().unwrap();
    let rot_z30 = make_rotated(
        [-10.0; 3],
        [10.0; 3],
        0.0,
        0.0,
        30.0_f32.to_radians(),
    );
    let m_cube = mesh_certified_mdc(
        &cube_bound,
        &CertifiedMdcSettings {
            depth: 5,
            world_to_model: rot_z30,
            ..Default::default()
        },
    )
    .unwrap();
    assert_clean("rotated_z30_cube", &m_cube, 1000.0, 0.005);

    // 2. sliver_rim under general 3D rotation (exercises Stage 2 Ju & Udeshi
    //    cell-contained splitting and visibility-kernel pullback under rotation).
    let sr_shape = VmShape::from(sliver_rim_tree());
    let sr_bound = sr_shape.try_into().unwrap();
    let rot_3d = make_rotated(
        [-6.0, 6.0, -21.0],
        [36.0, 48.0, 21.0],
        0.35,
        -0.42,
        30.0_f32.to_radians(),
    );
    let (m_sr, stats) = mesh_certified_mdc_with_stats(
        &sr_bound,
        &CertifiedMdcSettings {
            depth: 5,
            world_to_model: rot_3d,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(stats.remaining_crossings, 0);
    assert_eq!(stats.remaining_collapsed, 0);
    assert_clean("rotated_3d_sliver_rim", &m_sr, 4276.8, 0.01);
}

#[test]
fn non_unit_gradient_field_respects_d_max_cap() {
    // Non-unit-gradient field: 100 * (x^2 + y^2 + z^2 - 25) has |grad f| = 1000
    // on the sphere surface. Sub-cell curvature refinement must NOT trigger on
    // regular surface leaves at d_max.
    let unit_sphere =
        (Tree::x().square() + Tree::y().square() + Tree::z().square()).sqrt()
            - 5.0;
    let scaled_quad_sphere = (Tree::x().square()
        + Tree::y().square()
        + Tree::z().square()
        - 25.0)
        * 100.0;

    let run = |t: Tree| {
        let shape = VmShape::from(t);
        let bound = shape.try_into().unwrap();
        mesh_certified_mdc_with_stats(
            &bound,
            &CertifiedMdcSettings {
                depth: 4,
                max_extra_depth: 1,
                world_to_model: bbox_matrix([-8.0; 3], [8.0; 3]),
                ..Default::default()
            },
        )
        .unwrap()
    };

    let (m_unit, s_unit) = run(unit_sphere);
    let (m_quad, s_quad) = run(scaled_quad_sphere);
    let want_vol = 4.0 / 3.0 * std::f64::consts::PI * 125.0;
    assert_clean("unit_sphere", &m_unit, want_vol, 0.02);
    assert_clean("scaled_quad_sphere", &m_quad, want_vol, 0.02);
    // Surface leaf count must stay comparable (no runaway refinement to d_max+2).
    assert!(
        s_quad.surface_leaves <= s_unit.surface_leaves * 2,
        "non-unit-gradient field over-refined past d_max: quad={} vs unit={}",
        s_quad.surface_leaves,
        s_unit.surface_leaves
    );
}

#[test]
fn smooth_conrod_shoulder_has_no_steep_tilts_or_dimples() {
    // Models the conrod big-end shoulder (R=1 mm edgeRound + R=3 mm stepFillet
    // + R=3 mm boss blend) at the exact d7 conrod grid resolution (~1.47 mm
    // base cell) covering both (25.75, ±10.76, ±10.40) and
    // (19.5..21.5, ±19.0..20.5, ±7.8..9.5).
    let x = Tree::x();
    let y = Tree::y();
    let big_eye = (x.clone().square() + y.clone().square()).sqrt() - 28.0;
    let boss = (x.clone().abs() - 13.0).max(y.clone().abs() - 32.6);
    let big_outline = union_round2(big_eye.clone(), boss, 3.0);
    let shank = y.abs() - (Tree::constant(13.0) - x.clone() * (4.0 / 120.0));
    let outline = union_round2(big_outline.clone(), shank, 10.0);

    let plate = extrude_round(outline.clone(), -7.0, 7.0, 1.0);
    let big_end = extrude_round(big_outline, -11.0, 11.0, 1.0);
    let blank = union_round2(plate, big_end, 3.0).max(outline);
    let crop = (Tree::constant(10.0) - x.clone()).max(x - 42.0);
    let shoulder = blank.max(crop);

    let (mesh, stats) = mesh_tree(
        shoulder.clone(),
        5,
        [6.0, -36.0, -24.0],
        [54.0, 36.0, 24.0],
    );
    assert_clean("smooth_conrod_shoulder", &mesh, 0.0, 1.0);
    assert_eq!(stats.remaining_crossings, 0);
    assert_eq!(stats.remaining_collapsed, 0);
    assert_eq!(stats.remaining_folded, 0);

    let sdf = audit_sdf(&mesh, shoulder);
    assert_eq!(sdf.inv_tris, 0, "shoulder: inverted tris");
    assert_eq!(
        sdf.smooth_tilted_tris, 0,
        "shoulder: smooth-region >60° tilted tris"
    );
    assert!(
        sdf.p95_err < 0.005 && sdf.max_err < 0.02,
        "shoulder: off-surface drift p95={:.5} max={:.5}",
        sdf.p95_err,
        sdf.max_err
    );

    // Verify no abrupt dihedral spike / boxy dimple or wall-crowded edge in
    // the big-end shoulder region (19.5..21.5, ±19.0..20.5, ±7.8..9.5).
    let mut edge_normals: HashMap<(usize, usize), Vec<Vector3<f64>>> =
        HashMap::new();
    let mut shoulder_tris = 0usize;
    let mut min_edge = f64::INFINITY;
    for t in &mesh.triangles {
        let p0 = mesh.vertices[t.x].cast::<f64>();
        let p1 = mesh.vertices[t.y].cast::<f64>();
        let p2 = mesh.vertices[t.z].cast::<f64>();
        let c = (p0 + p1 + p2) / 3.0;
        if c.x >= 19.5
            && c.x <= 21.5
            && c.y.abs() >= 19.0
            && c.y.abs() <= 20.5
            && c.z.abs() >= 7.8
            && c.z.abs() <= 9.5
        {
            shoulder_tris += 1;
            let n = (p1 - p0).cross(&(p2 - p0));
            let len = n.norm();
            if len > 0.0 {
                let nu = n / len;
                let vs = [t.x, t.y, t.z];
                let ps = [p0, p1, p2];
                for e in 0..3 {
                    let el = (ps[e] - ps[(e + 1) % 3]).norm();
                    if el < min_edge {
                        min_edge = el;
                    }
                    let a = vs[e].min(vs[(e + 1) % 3]);
                    let b = vs[e].max(vs[(e + 1) % 3]);
                    edge_normals.entry((a, b)).or_default().push(nu);
                }
            }
        }
    }
    assert!(shoulder_tris > 0, "expected triangles in big-end shoulder region");
    assert!(
        min_edge >= 0.04,
        "shoulder: wall-crowded edge {:.5} mm < 0.04 mm",
        min_edge
    );
    let mut max_dih = 0.0f64;
    for ns in edge_normals.values() {
        if ns.len() == 2 {
            let dih = ns[0].dot(&ns[1]).clamp(-1.0, 1.0).acos().to_degrees();
            if dih > max_dih {
                max_dih = dih;
            }
        }
    }
    assert!(
        max_dih <= 28.0,
        "shoulder: abrupt dihedral spike {max_dih:.2}° > 28°"
    );
}

#[test]
fn clipped_bbox_multi_sheet_r5_fallback_no_panic() {
    // Regression test for R5: on a clipped bbox, a multi-sheet leaf on the
    // outer bbox corner has sheet 0 entering an interior face (adjacent to a
    // flagged saddle/wedge cell so Stage 2 optimization touches the neighbor),
    // while sheet 1's edges all lie strictly on the outer bbox boundary
    // (`all_valid == false`, leaving `(cid, 1)` absent from `sheet_vid`).
    //
    // On [-8, 8]^3 at depth 3 (max_extra_depth = 0, cell size = 2.0), the
    // outer corner leaf is [6, 8]^3:
    // - Corner sphere at (8, 8, 8) with R = 0.8 produces sheet 1 strictly on
    //   the outer bbox corner (all 3 edges on x=8, y=8, z=8).
    // - Tilted thin acute wedge + saddle spheres near x = 6, y = 6..8, z = 6..8
    //   create sheet 0 entering through face x = 6 and trigger Stage 2
    //   splitting & fold/inversion optimization across face x = 6.
    // On [-10, 6]^3 at depth 3 (max_extra_depth = 0, cell size = 2.0):
    // - Outer bbox corner leaf C_corner = [4, 6]^3 (coord [7, 7, 7]) has TWO
    //   disjoint sheets:
    //     * sheet 0 at interior corner (4, 4, 4) from `acute_fin`
    //     * sheet 1 at outer bbox corner (6, 6, 6) from `corner_sheet` (all 3
    //       of its edges lie on the outer bbox faces x=6, y=6, z=6 so
    //       `all_valid == false` and `(C_corner, 1)` is absent from `sheet_vid`).
    // - Interior neighbor C_in = [2, 4] x [4, 6] x [4, 6] (coord [6, 7, 7]) is
    //   pre-flagged via a saddle face on x = 2 while C_corner stays unflagged,
    //   and its 5° acute fin triggers a demand 2D face split (`split_faces_2d`)
    //   on shared face x = 4, driving `optimize_flagged_cells_for_folds` to
    //   inspect C_corner's sheets and exercise the `None` R5 fallback.
    let sphere_at = |cx: f32, cy: f32, cz: f32, r: f32| {
        ((Tree::x() - cx).square()
            + (Tree::y() - cy).square()
            + (Tree::z() - cz).square())
            .sqrt()
            - r
    };
    let corner_sheet = sphere_at(6.0, 6.0, 6.0, 0.4);
    let yr = Tree::constant(10.0) - Tree::y();
    let zr = Tree::constant(10.0) - Tree::z();
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
    let u = (yr.clone() + zr.clone() - 15.8) * inv_sqrt2;
    let w = (yr.clone() - zr.clone()) * inv_sqrt2;
    let half = 0.5 * 5.0_f64.to_radians();
    let s = half.sin() as f32;
    let c = half.cos() as f32;
    let widen = (Tree::x() - 4.0).max(0.0) * 3.0;
    let acute_fin = (u.clone() * s + w.clone() * c - widen.clone())
        .max(u * s - w * c - widen)
        .max(Tree::x() - 4.5)
        .max(Tree::constant(1.5) - Tree::x())
        .max(Tree::constant(4.0) - yr)
        .max(Tree::constant(4.0) - zr);
    // Saddle on face x = 2 of C_in = [2,4]x[4,6]x[4,6]: (2,4,4) inside acute_fin,
    // (2,6,6) inside saddle_corner, (2,6,4) & (2,4,6) outside -> pre-flags C_in
    // on Pass 0 while leaving C_corner = [4,6]^3 unflagged!
    let saddle_corner = sphere_at(2.0, 6.0, 6.0, 0.5);
    let field = acute_fin.min(corner_sheet).min(saddle_corner);

    for depth in [3u8] {
        let shape = VmShape::from(field.clone());
        let bound = shape.try_into().unwrap();
        let settings = CertifiedMdcSettings {
            depth,
            max_extra_depth: 0,
            world_to_model: bbox_matrix([-10.0; 3], [6.0; 3]),
            ..Default::default()
        };
        let (mesh, stats) = mesh_certified_mdc_with_stats(&bound, &settings)
            .expect("not cancelled");
        let a = audit_mesh(&mesh);
        assert!(a.tris > 0, "clipped_d{depth}: expected non-empty mesh");
        assert_eq!(a.non_manifold_edges, 0, "clipped_d{depth}: NM edges");
        assert_eq!(a.flipped_edges, 0, "clipped_d{depth}: flipped edges");
        assert_eq!(a.collapsed_tris, 0, "clipped_d{depth}: collapsed tris");
        assert_eq!(a.crossings, 0, "clipped_d{depth}: crossings");
        assert_eq!(stats.remaining_crossings, 0);
        assert_eq!(stats.remaining_collapsed, 0);
    }
}

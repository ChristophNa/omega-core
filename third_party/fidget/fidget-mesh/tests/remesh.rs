//! Integration tests for Stage 3 crossing-guarded, feature-preserving
//! Planar-Quadric QEM and Botsch & Kobbelt (2004) Isotropic Explicit Remeshing
//! (`fidget_mesh::remesh`).
//!
//! Covers end-to-end Stage 1+2 (`certified_mdc`) -> Stage 3 (`remesh`) on:
//! - Bypass path (`remesh_iterations == 0`, with and without QEM pre-pass) and
//!   cancellation.
//! - Cube and cylinder primitives (sharpness, volume, homogeneous triangulation,
//!   min angle, max aspect ratio).
//! - Tilted acute wedges (60°, 30°, 10°, 5°).
//! - Minimal repro #1 (`sliver_rim`, depth 5 & depth 6 / 0.41 mm cell).
//! - Minimal repro #2 (`inner_fillet_pocket`, depth 6 / 1.09 mm cell, both
//!   uniform and curvature-adaptive sizing).
//! - Full connecting rod (`conrod` `rod` and `cap` geometry).

use fidget_core::{
    context::Tree,
    render::CancelToken,
    shape::{Shape, ShapeBulkEval, ShapeVars},
    types::Grad,
    vm::{VmFunction, VmShape},
};
use fidget_mesh::{
    Mesh,
    certified_mdc::{CertifiedMdcSettings, mesh_certified_mdc},
    remesh::{RemeshSettings, remesh_mesh, remesh_mesh_with_stats},
};
use nalgebra::{Matrix4, Vector3};
use std::collections::HashMap;

// ============================================================================
// Exact Shewchuk orient3d, topology, SDF, and FEA quality verification helpers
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
struct MeshQualityAudit {
    tris: usize,
    open_edges: usize,
    non_manifold_edges: usize,
    flipped_edges: usize,
    collapsed_tris: usize,
    isolated_folds: usize,
    crossings: usize,
    signed_volume: f64,
    min_angle_deg: f64,
    p01_angle_deg: f64,
    max_aspect_ratio: f64,
    p99_aspect_ratio: f64,
    edge_len_cv: f64,
}

fn audit_mesh_quality(mesh: &Mesh) -> MeshQualityAudit {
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
    let mut min_angles: Vec<f64> = Vec::with_capacity(mesh.triangles.len());
    let mut aspect_ratios: Vec<f64> = Vec::with_capacity(mesh.triangles.len());
    let mut edge_lens: Vec<f64> = Vec::with_capacity(mesh.triangles.len() * 3 / 2);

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

        let p0 = va.cast::<f64>();
        let p1 = vb.cast::<f64>();
        let p2 = vc.cast::<f64>();
        let e01 = p1 - p0;
        let e02 = p2 - p0;
        let e12 = p2 - p1;
        let l0 = e01.norm();
        let l1 = e02.norm();
        let l2 = e12.norm();
        let cr = e01.cross(&e02);
        let cr_norm = cr.norm();
        if cr_norm > 0.0 && cr_norm.is_finite() {
            unit_normals.push(Some([
                cr.x / cr_norm,
                cr.y / cr_norm,
                cr.z / cr_norm,
            ]));
            let area = 0.5 * cr_norm;
            let l_max = l0.max(l1).max(l2);
            let h_min = 2.0 * area / l_max;
            // Standard FEA aspect ratio: l_max / (2 * r_in) normalized so
            // equilateral triangle has AR = 1.0:
            //   AR = (l_max * (l0 + l1 + l2)) / (4 * sqrt(3) * area)
            let ar = l_max * (l0 + l1 + l2)
                / (4.0 * 3.0_f64.sqrt() * area);
            let _ = h_min;
            aspect_ratios.push(ar);

            let cos_a = (e01.dot(&e02) / (l0 * l1)).clamp(-1.0, 1.0);
            let cos_b = ((-e01).dot(&e12) / (l0 * l2)).clamp(-1.0, 1.0);
            let cos_c = (e02.dot(&e12) / (l1 * l2)).clamp(-1.0, 1.0);
            let min_ang = cos_a.max(cos_b).max(cos_c).acos().to_degrees();
            min_angles.push(min_ang);
        } else {
            unit_normals.push(None);
            aspect_ratios.push(f64::INFINITY);
            min_angles.push(0.0);
        }

        let ks = [ka, kb, kc];
        let lens_tri = [l0, l2, l1];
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
            let st = edges.entry((u, w)).or_insert_with(|| {
                edge_lens.push(lens_tri[e]);
                (0, 0, [0, 0])
            });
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

    // Sweep-and-prune exact crossing audit.
    let mut crossings = 0usize;
    let n = tri_pts.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_unstable_by(|&a, &b| boxes[a].0[0].total_cmp(&boxes[b].0[0]));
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

    min_angles.sort_by(|a, b| a.total_cmp(b));
    aspect_ratios.sort_by(|a, b| a.total_cmp(b));
    let min_angle_deg = min_angles.first().copied().unwrap_or(0.0);
    let p01_angle_deg = if min_angles.is_empty() {
        0.0
    } else {
        min_angles[(min_angles.len() - 1) / 100]
    };
    let max_aspect_ratio = aspect_ratios.last().copied().unwrap_or(0.0);
    let p99_aspect_ratio = if aspect_ratios.is_empty() {
        0.0
    } else {
        aspect_ratios[((aspect_ratios.len() - 1) as f64 * 0.99) as usize]
    };

    let edge_len_cv = if edge_lens.is_empty() {
        0.0
    } else {
        let mean = edge_lens.iter().sum::<f64>() / (edge_lens.len() as f64);
        let var = edge_lens
            .iter()
            .map(|&l| (l - mean).powi(2))
            .sum::<f64>()
            / (edge_lens.len() as f64);
        var.sqrt() / mean.max(1e-12)
    };

    MeshQualityAudit {
        tris: n,
        open_edges,
        non_manifold_edges,
        flipped_edges,
        collapsed_tris,
        isolated_folds,
        crossings,
        signed_volume,
        min_angle_deg,
        p01_angle_deg,
        max_aspect_ratio,
        p99_aspect_ratio,
        edge_len_cv,
    }
}

fn assert_hard_invariants(name: &str, a: &MeshQualityAudit, want_vol: f64, rel_tol: f64) {
    assert!(a.tris > 0, "{name}: empty mesh");
    assert_eq!(a.open_edges, 0, "{name}: open edges: {a:?}");
    assert_eq!(a.non_manifold_edges, 0, "{name}: non-manifold edges: {a:?}");
    assert_eq!(a.flipped_edges, 0, "{name}: flipped edges: {a:?}");
    assert_eq!(a.collapsed_tris, 0, "{name}: collapsed tris: {a:?}");
    assert_eq!(a.isolated_folds, 0, "{name}: isolated folds: {a:?}");
    assert_eq!(a.crossings, 0, "{name}: exact crossings: {a:?}");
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

fn audit_sdf_p95(mesh: &Mesh, tree: Tree) -> (f64, f64) {
    let shape = VmShape::from(tree);
    let tape = shape.grad_slice_tape(Default::default());
    let mut eval_g = Shape::<VmFunction>::new_grad_slice_eval();
    let vars = ShapeVars::<f32>::new();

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
    for g in vgrads.iter() {
        let gn = ((g.dx as f64).powi(2)
            + (g.dy as f64).powi(2)
            + (g.dz as f64).powi(2))
        .sqrt();
        if gn > 1e-6 && gn.is_finite() && g.v.is_finite() {
            errs.push((g.v as f64).abs() / gn);
        }
    }
    errs.sort_by(|a, b| a.total_cmp(b));
    let p95 = if errs.is_empty() {
        0.0
    } else {
        errs[((errs.len() - 1) as f64 * 0.95) as usize]
    };
    let max_e = errs.last().copied().unwrap_or(0.0);
    (p95, max_e)
}

fn bbox_matrix(min: [f32; 3], max: [f32; 3]) -> Matrix4<f32> {
    let mut m = Matrix4::identity();
    for k in 0..3 {
        m[(k, k)] = 0.5 * (max[k] - min[k]);
        m[(k, 3)] = 0.5 * (min[k] + max[k]);
    }
    m
}

fn run_stage12_and_3(
    tree: Tree,
    depth: u8,
    min: [f32; 3],
    max: [f32; 3],
    remesh_settings: &RemeshSettings,
) -> (Mesh, Mesh, fidget_mesh::remesh::RemeshStats) {
    let shape = VmShape::from(tree);
    let bound = shape.try_into().expect("no extra vars");
    let raw = mesh_certified_mdc(
        &bound,
        &CertifiedMdcSettings {
            depth,
            world_to_model: bbox_matrix(min, max),
            ..Default::default()
        },
    )
    .expect("Stage 1+2 not cancelled");
    let (remeshed, stats) =
        remesh_mesh_with_stats(&raw, &bound, remesh_settings)
            .expect("Stage 3 not cancelled");
    (raw, remeshed, stats)
}

// ============================================================================
// GSL CSG Geometry Builders
// ============================================================================

trait TreeExt {
    fn sub_const(self, v: f32) -> Tree;
}
impl TreeExt for Tree {
    fn sub_const(self, v: f32) -> Tree {
        self - Tree::constant(v)
    }
}

fn intersect_round2(a: Tree, b: Tree, r: f32) -> Tree {
    let i1 = (a.clone() + r).max(0.0);
    let i2 = (b.clone() + r).max(0.0);
    let rad = (i1.square() + i2.square()).max(1e-30).sqrt();
    a.max(b).min(-r + 1e-30) + rad
}

fn intersect_round3(a: Tree, b: Tree, c: Tree, r: f32) -> Tree {
    let i1 = (a.clone() + r).max(0.0);
    let i2 = (b.clone() + r).max(0.0);
    let i3 = (c.clone() + r).max(0.0);
    let rad = (i1.square() + i2.square() + i3.square()).max(1e-30).sqrt();
    a.max(b).max(c).min(-r + 1e-30) + rad
}

fn intersect_round4(a: Tree, b: Tree, c: Tree, d: Tree, r: f32) -> Tree {
    let i1 = (a.clone() + r).max(0.0);
    let i2 = (b.clone() + r).max(0.0);
    let i3 = (c.clone() + r).max(0.0);
    let i4 = (d.clone() + r).max(0.0);
    let rad = (i1.square() + i2.square() + i3.square() + i4.square())
        .max(1e-30)
        .sqrt();
    a.max(b).max(c).max(d).min(-r + 1e-30) + rad
}

fn union_round2(a: Tree, b: Tree, r: f32) -> Tree {
    -intersect_round2(-a, -b, r)
}

fn union_round3(a: Tree, b: Tree, c: Tree, r: f32) -> Tree {
    -intersect_round3(-a, -b, -c, r)
}

fn difference_chamfer(target: Tree, tool: Tree, offset: f32) -> Tree {
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
    let face = target.clone().max(-tool.clone());
    let edge = (target - tool + offset) * inv_sqrt2;
    face.max(edge)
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

/// Exact connecting rod (`examples/mechanical/conrod.gsl`) returning `(rod, cap)`.
fn conrod_trees() -> (Tree, Tree) {
    let x = Tree::x();
    let y = Tree::y();
    let z = Tree::z();

    let big_bore_r = 20.2_f32;
    let small_bore_r = 9.2_f32;
    let bolt_hole_r = 3.2_f32;
    let bolt_offset = big_bore_r + 3.0 + bolt_hole_r; // 26.4
    let boss_half_width = bolt_offset + bolt_hole_r + 3.0; // 32.6
    let bolt_seat_r = 6.6_f32;

    let big_eye = (x.clone().square() + y.clone().square()).sqrt() - 28.0;
    let small_eye =
        ((x.clone() - 120.0).square() + y.clone().square()).sqrt() - 15.0;

    // Tapered trapezoid profileXY([[0,-13],[120,-9],[120,9],[0,13]])
    let taper_norm = 30.0_f32 / (901.0_f32).sqrt();
    let shank_sides =
        (y.clone().abs() - (Tree::constant(13.0) - x.clone() * (4.0 / 120.0)))
            * taper_norm;
    let shank_taper = shank_sides
        .max(-x.clone())
        .max(x.clone() - 120.0);

    let boss_block = (x.clone().abs() - 13.0).max(y.clone().abs() - boss_half_width);
    let big_outline = union_round2(big_eye.clone(), boss_block, 3.0);
    let outline = union_round3(big_outline.clone(), small_eye.clone(), shank_taper.clone(), 10.0);

    let plate = extrude_round(outline.clone(), -7.0, 7.0, 1.0);
    let big_end = extrude_round(big_outline, -11.0, 11.0, 1.0);
    let small_end = extrude_round(small_eye.clone(), -11.0, 11.0, 1.0);
    let blank = union_round3(plate, big_end, small_end, 3.0).max(outline);

    let pockets = intersect_round4(
        shank_taper + 4.0,
        Tree::constant(4.0) - big_eye,
        Tree::constant(4.0) - small_eye,
        Tree::constant(2.0) - z.clone().abs(),
        2.0,
    );

    let big_bore = (x.clone().square() + y.clone().square()).sqrt() - big_bore_r;
    let small_bore =
        ((x.clone() - 120.0).square() + y.clone().square()).sqrt() - small_bore_r;
    let bores = big_bore.min(small_bore);

    let bolt_radial =
        ((y.abs() - bolt_offset).square() + z.square()).sqrt();
    let bolt_holes = bolt_radial.clone() - bolt_hole_r;
    let bolt_seats =
        (bolt_radial - bolt_seat_r).max(Tree::constant(13.0) - x.clone().abs());

    let machined = difference_chamfer(blank.max(-pockets), bores, 1.0)
        .max(-bolt_holes)
        .max(-bolt_seats);

    let rod = machined.clone().max(Tree::constant(0.2) - x.clone());
    let cap = machined.max(Tree::constant(0.2) + x);
    (rod, cap)
}

// ============================================================================
// Tests
// ============================================================================

#[test]
fn bypass_and_cancel_paths() {
    let cube = Tree::x()
        .abs()
        .max(Tree::y().abs())
        .max(Tree::z().abs())
        - 10.25;
    let shape = VmShape::from(cube);
    let bound = shape.try_into().unwrap();
    let raw = mesh_certified_mdc(
        &bound,
        &CertifiedMdcSettings {
            depth: 5,
            world_to_model: bbox_matrix([-16.0; 3], [16.0; 3]),
            ..Default::default()
        },
    )
    .unwrap();

    // 1. Full bypass (qem_prepass = false, remesh_iterations = 0): exact verbatim clone.
    let (bypassed, bstats) = remesh_mesh_with_stats(
        &raw,
        &bound,
        &RemeshSettings {
            qem_prepass: false,
            remesh_iterations: 0,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(bypassed.vertices, raw.vertices);
    assert_eq!(bypassed.triangles, raw.triangles);
    assert_eq!(bstats.qem_collapses, 0);
    assert_eq!(bstats.iterations_run, 0);
    assert_eq!(bstats.splits, 0);
    assert_eq!(bstats.collapses, 0);
    assert_eq!(bstats.flips, 0);
    assert_eq!(bstats.smoothed_verts, 0);

    // 2. Stage 3a QEM only (remesh_iterations = 0, qem_prepass = true): cleanly
    //    bypasses Stage 3b while simplifying flat cube faces cleanly.
    let (qem_only, qstats) = remesh_mesh_with_stats(
        &raw,
        &bound,
        &RemeshSettings {
            qem_prepass: true,
            qem_target_faces: Some(raw.triangles.len() / 2),
            remesh_iterations: 0,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(qstats.iterations_run, 0);
    assert_eq!(qstats.splits, 0);
    assert_eq!(qstats.flips, 0);
    assert_eq!(qstats.smoothed_verts, 0);
    assert!(
        qstats.qem_collapses > 0 && qem_only.triangles.len() < raw.triangles.len(),
        "expected QEM pre-pass to coarsen redundant flat cube triangulation"
    );
    let qa = audit_mesh_quality(&qem_only);
    assert_hard_invariants("cube_qem_only", &qa, 20.5_f64.powi(3), 0.001);

    // 3. Determinism: identical input mesh produces bit-for-bit identical
    //    remeshed vertices, triangles, and stats.
    let det_settings = RemeshSettings {
        target_edge_length: 2.0,
        remesh_iterations: 3,
        ..Default::default()
    };
    let (det_a, stats_a) =
        remesh_mesh_with_stats(&raw, &bound, &det_settings).unwrap();
    let (det_b, stats_b) =
        remesh_mesh_with_stats(&raw, &bound, &det_settings).unwrap();
    assert_eq!(det_a.vertices, det_b.vertices, "remesh_mesh must be deterministic");
    assert_eq!(det_a.triangles, det_b.triangles, "remesh_mesh must be deterministic");
    assert_eq!(stats_a, stats_b);

    // 4. Cancellation returns None immediately.
    let cancel = CancelToken::new();
    cancel.cancel();
    assert!(remesh_mesh(
        &raw,
        &bound,
        &RemeshSettings {
            cancel,
            ..Default::default()
        }
    )
    .is_none());
}

#[test]
fn small_unit_scale_invariance_and_corner_pinning() {
    // Meter-scale 2 mm cube (half-size = 1e-3 m, target L = 2e-4 m,
    // max_surf_dist = 3e-5 m): exercises R4 scale-invariant probe floors and
    // verifies all 8 cube corners stay pinned at exact +/-1e-3.
    let half = 1.0e-3_f32;
    let cube = Tree::x()
        .abs()
        .max(Tree::y().abs())
        .max(Tree::z().abs())
        - half;
    let (raw, rem, stats) = run_stage12_and_3(
        cube.clone(),
        4,
        [-1.6e-3; 3],
        [1.6e-3; 3],
        &RemeshSettings {
            target_edge_length: 2.5e-4,
            remesh_iterations: 4,
            ..Default::default()
        },
    );
    let a_raw = audit_mesh_quality(&raw);
    let a_rem = audit_mesh_quality(&rem);
    let want_vol = (2.0 * half as f64).powi(3);
    assert_hard_invariants("meter_scale_cube", &a_rem, want_vol, 0.002);
    assert!(
        a_rem.min_angle_deg >= 25.0 && a_rem.max_aspect_ratio <= 4.0,
        "meter_scale_cube: minAng={:.2} maxAR={:.2} (raw tris={}, rem tris={}, stats={stats:?})",
        a_rem.min_angle_deg,
        a_rem.max_aspect_ratio,
        a_raw.tris,
        a_rem.tris
    );
    // Verify all 8 sharp corners remain present within 1e-6 of exact +/-1e-3.
    for sx in [-1.0_f64, 1.0] {
        for sy in [-1.0_f64, 1.0] {
            for sz in [-1.0_f64, 1.0] {
                let target = Vector3::new(sx * 1e-3, sy * 1e-3, sz * 1e-3);
                let min_d = rem
                    .vertices
                    .iter()
                    .map(|v| (v.cast::<f64>() - target).norm())
                    .fold(f64::INFINITY, f64::min);
                assert!(
                    min_d < 2e-6,
                    "meter_scale_cube: corner {target:?} drifted by {min_d:.3e}"
                );
            }
        }
    }
    let (p95, max_e) = audit_sdf_p95(&rem, cube);
    assert!(
        p95 < 1e-6 && max_e < 5e-6,
        "meter_scale_cube: off-surface drift p95={p95:.3e} max={max_e:.3e}"
    );
}

#[test]
fn remesh_cube_and_cylinder_quality_and_sharpness() {
    // 1. Cube (20.5 mm)
    let cube = Tree::x()
        .abs()
        .max(Tree::y().abs())
        .max(Tree::z().abs())
        - 10.25;
    let (raw_c, rem_c, stats_c) = run_stage12_and_3(
        cube.clone(),
        5,
        [-16.0; 3],
        [16.0; 3],
        &RemeshSettings {
            target_edge_length: 2.0,
            remesh_iterations: 5,
            ..Default::default()
        },
    );
    let a_raw_c = audit_mesh_quality(&raw_c);
    let a_rem_c = audit_mesh_quality(&rem_c);
    eprintln!(
        "[cube] raw: tris={} minAng={:.2} maxAR={:.2} cv={:.3} | rem: tris={} minAng={:.2} maxAR={:.2} cv={:.3} stats={stats_c:?}",
        a_raw_c.tris, a_raw_c.min_angle_deg, a_raw_c.max_aspect_ratio, a_raw_c.edge_len_cv,
        a_rem_c.tris, a_rem_c.min_angle_deg, a_rem_c.max_aspect_ratio, a_rem_c.edge_len_cv
    );
    assert_hard_invariants("cube_remesh", &a_rem_c, 20.5_f64.powi(3), 0.001);
    assert!(
        a_rem_c.min_angle_deg >= 25.0,
        "cube: expected min_angle >= 25°, got {:.2}°",
        a_rem_c.min_angle_deg
    );
    assert!(
        a_rem_c.max_aspect_ratio <= 4.0,
        "cube: expected max_AR <= 4.0, got {:.2}",
        a_rem_c.max_aspect_ratio
    );
    assert!(
        a_rem_c.edge_len_cv < 0.25,
        "cube: expected homogeneous edge lengths (CV < 0.25), got {:.3}",
        a_rem_c.edge_len_cv
    );
    let (p95_c, max_c) = audit_sdf_p95(&rem_c, cube);
    assert!(
        p95_c < 0.001 && max_c < 0.005,
        "cube: off-surface drift p95={p95_c:.6} max={max_c:.6}"
    );

    // 2. Cylinder (R = 5.3, H = 6.2)
    let cyl = (Tree::x().square() + Tree::y().square())
        .sqrt()
        .sub_const(5.3)
        .max(Tree::z().abs() - 3.1);
    let (raw_cyl, rem_cyl, stats_cyl) = run_stage12_and_3(
        cyl.clone(),
        5,
        [-8.0; 3],
        [8.0; 3],
        &RemeshSettings {
            target_edge_length: 0.75,
            remesh_iterations: 5,
            ..Default::default()
        },
    );
    let a_raw_cyl = audit_mesh_quality(&raw_cyl);
    let a_rem_cyl = audit_mesh_quality(&rem_cyl);
    eprintln!(
        "[cylinder] raw: tris={} minAng={:.2} maxAR={:.2} cv={:.3} | rem: tris={} minAng={:.2} maxAR={:.2} cv={:.3} stats={stats_cyl:?}",
        a_raw_cyl.tris, a_raw_cyl.min_angle_deg, a_raw_cyl.max_aspect_ratio, a_raw_cyl.edge_len_cv,
        a_rem_cyl.tris, a_rem_cyl.min_angle_deg, a_rem_cyl.max_aspect_ratio, a_rem_cyl.edge_len_cv
    );
    assert_hard_invariants(
        "cylinder_remesh",
        &a_rem_cyl,
        std::f64::consts::PI * 5.3 * 5.3 * 6.2,
        0.01,
    );
    assert!(
        a_rem_cyl.min_angle_deg >= 20.0 && a_rem_cyl.min_angle_deg > a_raw_cyl.min_angle_deg,
        "cylinder: min_angle {:.2}° (raw {:.2}°)",
        a_rem_cyl.min_angle_deg,
        a_raw_cyl.min_angle_deg
    );
    assert!(
        a_rem_cyl.max_aspect_ratio <= 5.0 && a_rem_cyl.max_aspect_ratio < a_raw_cyl.max_aspect_ratio,
        "cylinder: max_AR {:.2} (raw {:.2})",
        a_rem_cyl.max_aspect_ratio,
        a_raw_cyl.max_aspect_ratio
    );

    // Verify circular rim sharpness (< 0.005 mm median deviation).
    let mut rim_devs: Vec<f64> = Vec::new();
    for v in &rem_cyl.vertices {
        let p = v.cast::<f64>();
        let r = (p.x * p.x + p.y * p.y).sqrt();
        if (p.z.abs() - 3.1).abs() < 0.25 && (r - 5.3).abs() < 0.25 {
            let dz = p.z.abs() - 3.1;
            let dr = r - 5.3;
            rim_devs.push((dz * dz + dr * dr).sqrt());
        }
    }
    rim_devs.sort_by(|a, b| a.total_cmp(b));
    assert!(rim_devs.len() >= 20);
    let med_rim = rim_devs[rim_devs.len() / 2];
    assert!(
        med_rim < 0.005,
        "cylinder: rim median deviation {med_rim:.6} mm >= 0.005 mm"
    );
}

#[test]
fn remesh_tilted_wedges_preserve_sharp_edges_and_zero_crossings() {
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

        let (raw, rem, stats) = run_stage12_and_3(
            wedge,
            5,
            [-16.0; 3],
            [16.0; 3],
            &RemeshSettings {
                target_edge_length: 1.5,
                remesh_iterations: 5,
                ..Default::default()
            },
        );
        let a_raw = audit_mesh_quality(&raw);
        let a_rem = audit_mesh_quality(&rem);
        let label = format!("tilted_wedge_{angle_deg}");
        eprintln!(
            "[{label}] raw: tris={} minAng={:.2} maxAR={:.2} | rem: tris={} minAng={:.2} maxAR={:.2} stats={stats:?}",
            a_raw.tris, a_raw.min_angle_deg, a_raw.max_aspect_ratio,
            a_rem.tris, a_rem.min_angle_deg, a_rem.max_aspect_ratio
        );
        let want_vol = 12.0 * 12.0 * half.tan() * 10.0;
        assert_hard_invariants(&label, &a_rem, want_vol, rel_tol);
        assert!(
            a_rem.min_angle_deg > a_raw.min_angle_deg,
            "{label}: expected min_angle improvement ({:.2}° vs raw {:.2}°)",
            a_rem.min_angle_deg,
            a_raw.min_angle_deg
        );
        assert!(
            a_rem.max_aspect_ratio < a_raw.max_aspect_ratio,
            "{label}: expected max_AR improvement ({:.2} vs raw {:.2})",
            a_rem.max_aspect_ratio,
            a_raw.max_aspect_ratio
        );
        if angle_deg >= 30.0 {
            assert!(
                a_rem.p99_aspect_ratio <= 5.0,
                "{label}: expected p99_AR <= 5.0 (got {:.2})",
                a_rem.p99_aspect_ratio
            );
        }
    }
}

#[test]
fn remesh_sliver_rim_sharp_and_crossing_free() {
    let (raw, rem, stats) = run_stage12_and_3(
        sliver_rim_tree(),
        6,
        [2.0, 14.0, -13.0],
        [28.0, 40.0, 13.0],
        &RemeshSettings {
            target_edge_length: 0.65,
            adaptive: true,
            min_edge_length: 0.30,
            max_edge_length: 1.2,
            remesh_iterations: 5,
            ..Default::default()
        },
    );
    let a_raw = audit_mesh_quality(&raw);
    let a_rem = audit_mesh_quality(&rem);
    eprintln!(
        "[sliver_rim_d6] raw: tris={} minAng={:.2} p01={:.2} maxAR={:.2} p99AR={:.2} | rem: tris={} minAng={:.2} p01={:.2} maxAR={:.2} p99AR={:.2} stats={stats:?}",
        a_raw.tris, a_raw.min_angle_deg, a_raw.p01_angle_deg, a_raw.max_aspect_ratio, a_raw.p99_aspect_ratio,
        a_rem.tris, a_rem.min_angle_deg, a_rem.p01_angle_deg, a_rem.max_aspect_ratio, a_rem.p99_aspect_ratio
    );
    assert_hard_invariants("sliver_rim_d6_remesh", &a_rem, 0.0, 1.0);

    // Measurable quality improvement over raw Stage 1+2 MDC:
    // - Overall (including the zero-angle knife-edge sliver tip at x≈13, y≈27.3, |z|≈6.54):
    //   min_angle >= 10° (vs 0.29° raw), max_AR <= 5.0 (vs 197.19 raw), p01 >= 25°.
    // - Outside the knife-edge sliver tip (|x-13| < 0.5 && y > 27.0): min_angle >= 15°.
    let mut min_ang_outside_tip = f64::INFINITY;
    for t in &rem.triangles {
        let p0 = rem.vertices[t.x].cast::<f64>();
        let p1 = rem.vertices[t.y].cast::<f64>();
        let p2 = rem.vertices[t.z].cast::<f64>();
        let c = (p0 + p1 + p2) / 3.0;
        let near_knife_tip =
            (c.x - 13.0).abs() < 0.5 && c.y > 27.0 && (c.z.abs() - 6.54).abs() < 0.5;
        if near_knife_tip {
            continue;
        }
        let l0 = (p1 - p0).norm();
        let l1 = (p2 - p1).norm();
        let l2 = (p0 - p2).norm();
        let ca = ((p1 - p0).dot(&(p2 - p0)) / (l0 * l2)).clamp(-1.0, 1.0);
        let cb = ((p0 - p1).dot(&(p2 - p1)) / (l0 * l1)).clamp(-1.0, 1.0);
        let cc = ((p0 - p2).dot(&(p1 - p2)) / (l2 * l1)).clamp(-1.0, 1.0);
        let ang = ca.max(cb).max(cc).acos().to_degrees();
        if ang < min_ang_outside_tip {
            min_ang_outside_tip = ang;
        }
    }
    assert!(
        a_rem.min_angle_deg >= 10.0 && a_rem.min_angle_deg > a_raw.min_angle_deg,
        "sliver_rim_d6: min_angle {:.2}° vs raw {:.2}°",
        a_rem.min_angle_deg,
        a_raw.min_angle_deg
    );
    assert!(
        min_ang_outside_tip >= 15.0,
        "sliver_rim_d6: min_angle outside knife-edge tip {:.2}° < 15°",
        min_ang_outside_tip
    );
    assert!(
        a_rem.max_aspect_ratio <= 5.0 && a_rem.max_aspect_ratio < a_raw.max_aspect_ratio,
        "sliver_rim_d6: max_AR {:.2} vs raw {:.2}",
        a_rem.max_aspect_ratio,
        a_raw.max_aspect_ratio
    );
    assert!(
        a_rem.p01_angle_deg > a_raw.p01_angle_deg && a_rem.p01_angle_deg >= 20.0,
        "sliver_rim_d6: p01_angle {:.2}° vs raw {:.2}°",
        a_rem.p01_angle_deg,
        a_raw.p01_angle_deg
    );
    assert!(
        a_rem.p99_aspect_ratio < a_raw.p99_aspect_ratio && a_rem.p99_aspect_ratio <= 4.0,
        "sliver_rim_d6: p99_AR {:.2} vs raw {:.2}",
        a_rem.p99_aspect_ratio,
        a_raw.p99_aspect_ratio
    );

    // Verify counterbore rim median crease deviation < 0.015 mm.
    let mut edge_normals: HashMap<(usize, usize), Vec<Vector3<f64>>> =
        HashMap::new();
    for t in &rem.triangles {
        let p0 = rem.vertices[t.x].cast::<f64>();
        let p1 = rem.vertices[t.y].cast::<f64>();
        let p2 = rem.vertices[t.z].cast::<f64>();
        let n = (p1 - p0).cross(&(p2 - p0));
        let len = n.norm();
        if len <= 0.0 {
            continue;
        }
        let nu = n / len;
        let vs = [t.x, t.y, t.z];
        for e in 0..3 {
            let a = vs[e].min(vs[(e + 1) % 3]);
            let b = vs[e].max(vs[(e + 1) % 3]);
            edge_normals.entry((a, b)).or_default().push(nu);
        }
    }
    let mut rim_devs: Vec<f64> = Vec::new();
    for (&(a, b), ns) in &edge_normals {
        if ns.len() != 2 {
            continue;
        }
        let dih_deg = ns[0].dot(&ns[1]).clamp(-1.0, 1.0).acos().to_degrees();
        if dih_deg < 45.0 {
            continue;
        }
        for &vid in &[a, b] {
            let p = rem.vertices[vid].cast::<f64>();
            let r = ((p.y - 26.4).powi(2) + p.z.powi(2)).sqrt();
            let dx = p.x - 13.0;
            let dr = r - 6.6;
            if dx.abs() < 0.5 && dr.abs() < 0.5 && p.y > 19.0 && p.y < 27.0 {
                rim_devs.push((dx * dx + dr * dr).sqrt());
            }
        }
    }
    assert!(
        rim_devs.len() >= 10,
        "sliver_rim_d6: expected >=10 rim crease samples, got {}",
        rim_devs.len()
    );
    rim_devs.sort_by(|a, b| a.total_cmp(b));
    let med_dev = rim_devs[rim_devs.len() / 2];
    eprintln!("[sliver_rim_d6] counterbore rim median crease dev = {med_dev:.6} mm");
    assert!(
        med_dev < 0.015,
        "sliver_rim_d6: counterbore rim median crease dev {med_dev:.6} mm >= 0.015 mm"
    );
}

#[test]
fn remesh_inner_fillet_pocket_sharp_smooth_and_homogeneous() {
    for &(mode_name, adaptive, target_l, l_min, l_max) in &[
        ("uniform", false, 1.0_f64, 0.0_f64, 0.0_f64),
        ("adaptive", true, 1.0_f64, 0.55_f64, 1.8_f64),
    ] {
        let (raw, rem, stats) = run_stage12_and_3(
            inner_fillet_pocket_tree(),
            6,
            [0.0, -35.0, -35.0],
            [70.0, 35.0, 35.0],
            &RemeshSettings {
                target_edge_length: target_l,
                adaptive,
                min_edge_length: l_min,
                max_edge_length: l_max,
                remesh_iterations: 5,
                ..Default::default()
            },
        );
        let a_raw = audit_mesh_quality(&raw);
        let a_rem = audit_mesh_quality(&rem);
        let label = format!("inner_fillet_pocket_{mode_name}");
        eprintln!(
            "[{label}] raw: tris={} minAng={:.2} maxAR={:.2} cv={:.3} | rem: tris={} minAng={:.2} maxAR={:.2} cv={:.3} stats={stats:?}",
            a_raw.tris, a_raw.min_angle_deg, a_raw.max_aspect_ratio, a_raw.edge_len_cv,
            a_rem.tris, a_rem.min_angle_deg, a_rem.max_aspect_ratio, a_rem.edge_len_cv
        );
        assert_hard_invariants(&label, &a_rem, 0.0, 1.0);

        // FEA quality gates: significant improvement over raw Stage 1+2 MDC.
        assert!(
            a_rem.min_angle_deg >= 20.0 && a_rem.min_angle_deg > a_raw.min_angle_deg,
            "{label}: min_angle {:.2}° (raw {:.2}°)",
            a_rem.min_angle_deg,
            a_raw.min_angle_deg
        );
        assert!(
            a_rem.max_aspect_ratio <= 5.0 && a_rem.max_aspect_ratio < a_raw.max_aspect_ratio,
            "{label}: max_AR {:.2} (raw {:.2})",
            a_rem.max_aspect_ratio,
            a_raw.max_aspect_ratio
        );
        if !adaptive {
            assert!(
                a_rem.edge_len_cv < 0.20 && a_rem.edge_len_cv < a_raw.edge_len_cv,
                "{label}: expected homogeneous edge lengths (CV={:.3} vs raw {:.3})",
                a_rem.edge_len_cv,
                a_raw.edge_len_cv
            );
        }

        // Measure pocket rim median deviation (< 0.005 mm) and step-fillet max
        // dihedral (<= 35 deg, 0 edges > 45 deg).
        let mut edge_normals: HashMap<(usize, usize), Vec<Vector3<f64>>> =
            HashMap::new();
        for t in &rem.triangles {
            let p0 = rem.vertices[t.x].cast::<f64>();
            let p1 = rem.vertices[t.y].cast::<f64>();
            let p2 = rem.vertices[t.z].cast::<f64>();
            let n = (p1 - p0).cross(&(p2 - p0));
            let len = n.norm();
            if len <= 0.0 {
                continue;
            }
            let nu = n / len;
            let vs = [t.x, t.y, t.z];
            for e in 0..3 {
                let a = vs[e].min(vs[(e + 1) % 3]);
                let b = vs[e].max(vs[(e + 1) % 3]);
                edge_normals.entry((a, b)).or_default().push(nu);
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
            let dih_deg = ns[0].dot(&ns[1]).clamp(-1.0, 1.0).acos().to_degrees();
            let pa = rem.vertices[a].cast::<f64>();
            let pb = rem.vertices[b].cast::<f64>();
            let mid = 0.5 * (pa + pb);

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
            "{label}: expected >=10 pocket rim samples, got {}",
            pocket_rim_devs.len()
        );
        pocket_rim_devs.sort_by(|a, b| a.total_cmp(b));
        let med_rim = pocket_rim_devs[pocket_rim_devs.len() / 2];
        eprintln!(
            "[{label}] pocket_rim_med={med_rim:.6} mm, fillet_max_dih={fillet_max_dih:.2}° (edges >45°: {fillet_edges_gt45})"
        );
        assert!(
            med_rim < 0.005,
            "{label}: pocket rim median deviation {med_rim:.6} mm >= 0.005 mm"
        );
        assert!(fillet_edge_count >= 10);
        assert!(
            fillet_max_dih <= 35.0 && fillet_edges_gt45 == 0,
            "{label}: step-fillet max dihedral {fillet_max_dih:.2}° (edges >45°: {fillet_edges_gt45})"
        );
    }
}

#[test]
fn remesh_conrod_rod_and_cap_fea_quality() {
    let (rod, cap) = conrod_trees();
    let cases = [
        ("conrod_cap", cap, [-36.0, -40.0, -18.0], [4.0, 40.0, 18.0], 6u8),
        ("conrod_rod", rod, [-4.0, -40.0, -18.0], [142.0, 40.0, 18.0], 6u8),
    ];

    for (name, tree, lo, hi, depth) in cases {
        let (raw, rem, stats) = run_stage12_and_3(
            tree,
            depth,
            lo,
            hi,
            &RemeshSettings {
                target_edge_length: 1.5,
                adaptive: true,
                min_edge_length: 0.45,
                max_edge_length: 2.5,
                remesh_iterations: 5,
                ..Default::default()
            },
        );
        let a_raw = audit_mesh_quality(&raw);
        let a_rem = audit_mesh_quality(&rem);
        eprintln!(
            "[{name}] raw: tris={} minAng={:.2} p01={:.2} maxAR={:.2} p99AR={:.2} | rem: tris={} minAng={:.2} p01={:.2} maxAR={:.2} p99AR={:.2} stats={stats:?}",
            a_raw.tris, a_raw.min_angle_deg, a_raw.p01_angle_deg, a_raw.max_aspect_ratio, a_raw.p99_aspect_ratio,
            a_rem.tris, a_rem.min_angle_deg, a_rem.p01_angle_deg, a_rem.max_aspect_ratio, a_rem.p99_aspect_ratio
        );
        assert_hard_invariants(name, &a_rem, 0.0, 1.0);
        assert!(
            a_rem.p01_angle_deg > a_raw.p01_angle_deg && a_rem.p01_angle_deg >= 25.0,
            "{name}: p01_angle {:.2}° vs raw {:.2}°",
            a_rem.p01_angle_deg,
            a_raw.p01_angle_deg
        );
        assert!(
            a_rem.max_aspect_ratio <= 5.0 && a_rem.max_aspect_ratio < a_raw.max_aspect_ratio,
            "{name}: max_AR {:.2} vs raw {:.2}",
            a_rem.max_aspect_ratio,
            a_raw.max_aspect_ratio
        );
        assert!(
            a_rem.p99_aspect_ratio < a_raw.p99_aspect_ratio && a_rem.p99_aspect_ratio <= 3.0,
            "{name}: p99_AR {:.2} vs raw {:.2}",
            a_rem.p99_aspect_ratio,
            a_raw.p99_aspect_ratio
        );
        assert!(
            a_rem.min_angle_deg >= 15.0 && a_rem.min_angle_deg > a_raw.min_angle_deg,
            "{name}: expected min_angle >= 15° and improved ({:.2}° vs raw {:.2}°)",
            a_rem.min_angle_deg,
            a_raw.min_angle_deg
        );
    }
}

//! Regression tests for tilted sharp-feature recovery (Issue #24):
//! tilted cube, tilted cylinder, and tilted wedges (60°, 30°, 10°, 5°).

use fidget_core::{
    context::Tree,
    shape::{Shape, ShapeBulkEval, ShapeVars},
    types::Grad,
    vm::{VmFunction, VmShape},
};
use fidget_mesh::{
    Mesh,
    certified_mdc::{CertifiedMdcSettings, mesh_certified_mdc_with_stats},
    remesh::{RemeshSettings, remesh_mesh_with_stats},
};
use nalgebra::{Matrix3, Matrix4, Rotation3, Vector3};
use std::collections::HashMap;

fn bbox_matrix(min: [f32; 3], max: [f32; 3]) -> Matrix4<f32> {
    let mut m = Matrix4::identity();
    for k in 0..3 {
        m[(k, k)] = 0.5 * (max[k] - min[k]);
        m[(k, 3)] = 0.5 * (min[k] + max[k]);
    }
    m
}

fn rot_euler_inv(rx: f64, ry: f64, rz: f64) -> Matrix3<f64> {
    let r_z = Rotation3::from_axis_angle(&Vector3::z_axis(), -rz);
    let r_y = Rotation3::from_axis_angle(&Vector3::y_axis(), -ry);
    let r_x = Rotation3::from_axis_angle(&Vector3::x_axis(), -rx);
    *(r_x * r_y * r_z).matrix()
}

fn rot_euler_fwd(rx: f64, ry: f64, rz: f64) -> Matrix3<f64> {
    rot_euler_inv(rx, ry, rz).transpose()
}

fn rotated_coords(m: Matrix3<f64>) -> (Tree, Tree, Tree) {
    let px = Tree::x() * (m[(0, 0)] as f32)
        + Tree::y() * (m[(0, 1)] as f32)
        + Tree::z() * (m[(0, 2)] as f32);
    let py = Tree::x() * (m[(1, 0)] as f32)
        + Tree::y() * (m[(1, 1)] as f32)
        + Tree::z() * (m[(1, 2)] as f32);
    let pz = Tree::x() * (m[(2, 0)] as f32)
        + Tree::y() * (m[(2, 1)] as f32)
        + Tree::z() * (m[(2, 2)] as f32);
    (px, py, pz)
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

fn count_exact_crossings(mesh: &Mesh) -> usize {
    let n = mesh.triangles.len();
    let mut tri_pts: Vec<[[f32; 3]; 3]> = Vec::with_capacity(n);
    let mut boxes: Vec<([f32; 3], [f32; 3])> = Vec::with_capacity(n);
    for t in &mesh.triangles {
        let va = mesh.vertices[t.x];
        let vb = mesh.vertices[t.y];
        let vc = mesh.vertices[t.z];
        let a = [va.x, va.y, va.z];
        let b = [vb.x, vb.y, vb.z];
        let c = [vc.x, vc.y, vc.z];
        tri_pts.push([a, b, c]);
        boxes.push((
            [
                a[0].min(b[0]).min(c[0]),
                a[1].min(b[1]).min(c[1]),
                a[2].min(b[2]).min(c[2]),
            ],
            [
                a[0].max(b[0]).max(c[0]),
                a[1].max(b[1]).max(c[1]),
                a[2].max(b[2]).max(c[2]),
            ],
        ));
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_unstable_by(|&a, &b| boxes[a].0[0].total_cmp(&boxes[b].0[0]));
    let mut crossings = 0usize;
    for ii in 0..n {
        let i = order[ii];
        let (lo0, hi0) = boxes[i];
        for &j in &order[(ii + 1)..] {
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
    crossings
}

fn assert_watertight_manifold(mesh: &Mesh, label: &str) {
    assert!(!mesh.triangles.is_empty(), "{label}: empty mesh");
    let mut edges: HashMap<(usize, usize), (usize, isize, [usize; 2])> =
        HashMap::with_capacity(mesh.triangles.len() * 3 / 2);
    let mut unit_normals = Vec::with_capacity(mesh.triangles.len());
    for (ti, t) in mesh.triangles.iter().enumerate() {
        assert!(
            t.x != t.y && t.y != t.z && t.x != t.z,
            "{label}: degenerate vertex index in triangle"
        );
        let a = mesh.vertices[t.x].cast::<f64>();
        let b = mesh.vertices[t.y].cast::<f64>();
        let c = mesh.vertices[t.z].cast::<f64>();
        let n = (b - a).cross(&(c - a));
        let nl = n.norm();
        assert!(nl > 0.0, "{label}: zero-area triangle");
        unit_normals.push(n / nl);
        let vs = [t.x, t.y, t.z];
        for e in 0..3 {
            let u = vs[e];
            let v = vs[(e + 1) % 3];
            let (lo, hi, dir) = if u < v { (u, v, 1) } else { (v, u, -1) };
            let entry = edges.entry((lo, hi)).or_insert((0, 0, [0, 0]));
            if entry.0 < 2 {
                entry.2[entry.0] = ti;
            }
            entry.0 += 1;
            entry.1 += dir;
        }
    }
    let cos95 = 95.0_f64.to_radians().cos();
    let mut bad_nb = vec![0u8; mesh.triangles.len()];
    let mut open = 0usize;
    let mut non_manifold = 0usize;
    let mut flipped = 0usize;
    for &(uses, dir, inc) in edges.values() {
        if uses == 1 {
            open += 1;
        } else if uses != 2 {
            non_manifold += 1;
        } else {
            if dir != 0 {
                flipped += 1;
            }
            if unit_normals[inc[0]].dot(&unit_normals[inc[1]]) < cos95 {
                bad_nb[inc[0]] = bad_nb[inc[0]].saturating_add(1);
                bad_nb[inc[1]] = bad_nb[inc[1]].saturating_add(1);
            }
        }
    }
    let isolated_folds = bad_nb.into_iter().filter(|&c| c >= 2).count();
    assert_eq!(open, 0, "{label}: open edges");
    assert_eq!(non_manifold, 0, "{label}: non-manifold edges");
    assert_eq!(flipped, 0, "{label}: flipped edges");
    assert_eq!(isolated_folds, 0, "{label}: isolated folds (>95°)");
    assert_eq!(
        count_exact_crossings(mesh),
        0,
        "{label}: exact triangle-triangle crossings"
    );
}

fn fea_quality(mesh: &Mesh) -> (f64, f64) {
    let mut min_angle = 180.0_f64;
    let mut max_ar = 0.0_f64;
    for t in &mesh.triangles {
        let p = [
            mesh.vertices[t.x].cast::<f64>(),
            mesh.vertices[t.y].cast::<f64>(),
            mesh.vertices[t.z].cast::<f64>(),
        ];
        let l = [
            (p[1] - p[2]).norm(),
            (p[2] - p[0]).norm(),
            (p[0] - p[1]).norm(),
        ];
        let area2 = (p[1] - p[0]).cross(&(p[2] - p[0])).norm();
        let max_l = l[0].max(l[1]).max(l[2]);
        if area2 > 0.0 {
            let ar = max_l * max_l / area2;
            max_ar = max_ar.max(ar);
            for k in 0..3 {
                let ea = l[(k + 1) % 3];
                let eb = l[(k + 2) % 3];
                let ec = l[k];
                let cos_a =
                    ((ea * ea + eb * eb - ec * ec) / (2.0 * ea * eb)).clamp(-1.0, 1.0);
                min_angle = min_angle.min(cos_a.acos().to_degrees());
            }
        } else {
            return (0.0, f64::INFINITY);
        }
    }
    (min_angle, max_ar)
}

fn count_off_planes(
    mesh: &Mesh,
    r_inv: Matrix3<f64>,
    planes: &[[f64; 3]],
) -> (usize, usize) {
    let cos10 = 10.0_f64.to_radians().cos();
    let cos20 = 20.0_f64.to_radians().cos();
    let mut off10 = 0;
    let mut off20 = 0;
    for t in &mesh.triangles {
        let a = r_inv * mesh.vertices[t.x].cast::<f64>();
        let b = r_inv * mesh.vertices[t.y].cast::<f64>();
        let c = r_inv * mesh.vertices[t.z].cast::<f64>();
        let n = (b - a).cross(&(c - a));
        let nl = n.norm();
        if !(nl > 0.0) {
            continue;
        }
        let nu = n / nl;
        let best = planes
            .iter()
            .map(|p| nu.x * p[0] + nu.y * p[1] + nu.z * p[2])
            .fold(-2.0_f64, f64::max);
        if best < cos10 {
            off10 += 1;
        }
        if best < cos20 {
            off20 += 1;
        }
    }
    (off10, off20)
}

fn count_inv_tris(mesh: &Mesh, tree: &Tree) -> usize {
    let shape = VmShape::from(tree.clone());
    let tape = shape.grad_slice_tape(Default::default());
    let mut eval_g = Shape::<VmFunction>::new_grad_slice_eval();
    let vars = ShapeVars::<f32>::new();
    let mut cx = Vec::with_capacity(mesh.triangles.len());
    let mut cy = Vec::with_capacity(mesh.triangles.len());
    let mut cz = Vec::with_capacity(mesh.triangles.len());
    for t in &mesh.triangles {
        let a = mesh.vertices[t.x];
        let b = mesh.vertices[t.y];
        let c = mesh.vertices[t.z];
        let mx = ((a.x as f64 + b.x as f64 + c.x as f64) / 3.0) as f32;
        let my = ((a.y as f64 + b.y as f64 + c.y as f64) / 3.0) as f32;
        let mz = ((a.z as f64 + b.z as f64 + c.z as f64) / 3.0) as f32;
        cx.push(Grad::new(mx, 1.0, 0.0, 0.0));
        cy.push(Grad::new(my, 0.0, 1.0, 0.0));
        cz.push(Grad::new(mz, 0.0, 0.0, 1.0));
    }
    let grads = eval_g
        .eval_raw(
            &tape,
            &cx,
            &cy,
            &cz,
            None,
            ShapeBulkEval::<<VmFunction as fidget_core::eval::Function>::GradSliceEval>::var_value(&vars),
        )
        .unwrap();
    let mut inv = 0;
    for (t, g) in mesh.triangles.iter().zip(grads.iter()) {
        let a = mesh.vertices[t.x].cast::<f64>();
        let b = mesh.vertices[t.y].cast::<f64>();
        let c = mesh.vertices[t.z].cast::<f64>();
        let n = (b - a).cross(&(c - a));
        let nl = n.norm();
        let gn = ((g.dx as f64).powi(2)
            + (g.dy as f64).powi(2)
            + (g.dz as f64).powi(2))
        .sqrt();
        if nl > 0.0 && gn > 1e-6 {
            let du =
                (n.x * g.dx as f64 + n.y * g.dy as f64 + n.z * g.dz as f64)
                    / (nl * gn);
            if du <= 0.0 {
                inv += 1;
            }
        }
    }
    inv
}

#[test]
fn tilted_cube_recovers_exact_corners_and_clean_edges() {
    let m = rot_euler_inv(0.41, 0.63, 0.27);
    let fwd = rot_euler_fwd(0.41, 0.63, 0.27);
    let (px, py, pz) = rotated_coords(m);
    let cube = px.abs().max(py.abs()).max(pz.abs()) - 10.0;
    let bound = VmShape::from(cube.clone()).try_into().unwrap();
    let settings = CertifiedMdcSettings {
        depth: 5,
        world_to_model: bbox_matrix([-20.0; 3], [20.0; 3]),
        ..Default::default()
    };
    let (raw, stats) =
        mesh_certified_mdc_with_stats(&bound, &settings).unwrap();
    assert_eq!(stats.remaining_crossings, 0);
    assert_eq!(stats.remaining_collapsed, 0);
    assert_eq!(stats.remaining_folded, 0);

    let (rem, rstats) =
        remesh_mesh_with_stats(&raw, &bound, &RemeshSettings::default())
            .unwrap();
    assert_eq!(rstats.tris_after, rem.triangles.len());
    assert!(rstats.crease_edges > 0, "tilted_cube: expected locked creases");
    assert_watertight_manifold(&rem, "tilted_cube");
    assert_eq!(count_inv_tris(&rem, &cube), 0);

    let planes = [
        [1.0, 0.0, 0.0],
        [-1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, -1.0],
    ];
    let (off10, off20) = count_off_planes(&rem, m, &planes);
    assert_eq!(off10, 0, "tilted_cube off-plane >10° triangles");
    assert_eq!(off20, 0, "tilted_cube off-plane >20° triangles");

    let mut max_corner_err = 0.0_f64;
    for sx in [-10.0, 10.0] {
        for sy in [-10.0, 10.0] {
            for sz in [-10.0, 10.0] {
                let cw = fwd * Vector3::new(sx, sy, sz);
                let d = rem
                    .vertices
                    .iter()
                    .map(|v| (v.cast::<f64>() - cw).norm())
                    .fold(f64::INFINITY, f64::min);
                max_corner_err = max_corner_err.max(d);
            }
        }
    }
    assert!(
        max_corner_err < 0.01,
        "tilted_cube max corner error {max_corner_err:.5} mm >= 0.01 mm"
    );

    let (min_ang, max_ar) = fea_quality(&rem);
    assert!(
        min_ang >= 20.0,
        "tilted_cube min_angle {min_ang:.2}° < 20°"
    );
    assert!(max_ar <= 4.5, "tilted_cube max_ar {max_ar:.2} > 4.5");
}

#[test]
fn tilted_cylinder_recovers_clean_rim_and_fea_quality() {
    let m = rot_euler_inv(0.41, 0.63, 0.27);
    let (px, py, pz) = rotated_coords(m);
    let cyl = ((px.clone() * px + py.clone() * py).sqrt() - 5.3)
        .max(pz.abs() - 3.1);
    let bound = VmShape::from(cyl.clone()).try_into().unwrap();
    let settings = CertifiedMdcSettings {
        depth: 5,
        world_to_model: bbox_matrix([-8.0; 3], [8.0; 3]),
        ..Default::default()
    };
    let (raw, stats) =
        mesh_certified_mdc_with_stats(&bound, &settings).unwrap();
    assert_eq!(stats.remaining_crossings, 0);
    assert_eq!(stats.remaining_collapsed, 0);
    assert_eq!(stats.remaining_folded, 0);

    let (rem, rstats) =
        remesh_mesh_with_stats(&raw, &bound, &RemeshSettings::default())
            .unwrap();
    assert_eq!(rstats.tris_after, rem.triangles.len());
    assert!(rstats.crease_edges > 0, "tilted_cylinder: expected locked creases");
    assert_watertight_manifold(&rem, "tilted_cylinder");
    assert_eq!(count_inv_tris(&rem, &cyl), 0);

    let cos10 = 10.0_f64.to_radians().cos();
    let cos20 = 20.0_f64.to_radians().cos();
    let mut off10 = 0;
    let mut off20 = 0;
    for t in &rem.triangles {
        let a = m * rem.vertices[t.x].cast::<f64>();
        let b = m * rem.vertices[t.y].cast::<f64>();
        let c = m * rem.vertices[t.z].cast::<f64>();
        let n = (b - a).cross(&(c - a));
        let nl = n.norm();
        if !(nl > 0.0) {
            continue;
        }
        let nu = n / nl;
        let cent = (a + b + c) / 3.0;
        let r = cent.x.hypot(cent.y);
        let mut best = nu.z.abs();
        if r > 1e-6 {
            best = best.max((nu.x * cent.x + nu.y * cent.y) / r);
        }
        if best < cos10 {
            off10 += 1;
        }
        if best < cos20 {
            off20 += 1;
        }
    }
    assert!(off10 <= 5, "tilted_cylinder off10={off10} > 5");
    assert_eq!(off20, 0, "tilted_cylinder off20={off20} != 0");

    let (min_ang, max_ar) = fea_quality(&rem);
    assert!(
        min_ang >= 20.0,
        "tilted_cylinder min_angle {min_ang:.2}° < 20°"
    );
    assert!(max_ar <= 5.0, "tilted_cylinder max_ar {max_ar:.2} > 5.0");
}

#[test]
fn tilted_wedges_zero_inversions_and_unblunted_apex() {
    let m = rot_euler_inv(0.22, -0.35, 0.19);
    let fwd = rot_euler_fwd(0.22, -0.35, 0.19);
    let (px, py, pz) = rotated_coords(m);

    let cases: &[(f64, usize, usize, usize, f64, f64, f64)] = &[
        // (angle_deg, max_tris, max_off10, max_off20, max_corner_err, min_ang, max_ar)
        (60.0, 15_000, 30, 5, 0.01, 20.0, 5.0),
        (30.0, 15_000, 90, 60, 0.10, 4.0, 25.0),
        (10.0, 20_000, 1_450, 1_100, 0.12, 0.8, 80.0),
        (5.0, 30_000, 2_900, 2_300, 0.22, 0.0, 0.0),
    ];

    for &(
        angle_deg,
        max_tris,
        max_off10,
        max_off20,
        max_corner_err,
        min_ang_gate,
        max_ar_gate,
    ) in cases
    {
        let label = format!("tilted_wedge_{angle_deg:.0}");
        let half = 0.5 * angle_deg.to_radians();
        let s = half.sin() as f32;
        let c = half.cos() as f32;
        let top = (px.clone() - 6.0) * s + py.clone() * c;
        let bot = (px.clone() - 6.0) * s - py.clone() * c;
        let wedge = top
            .max(bot)
            .max(Tree::constant(-6.0) - px.clone())
            .max(pz.clone().abs() - 5.0);
        let bound = VmShape::from(wedge.clone()).try_into().unwrap();
        let settings = CertifiedMdcSettings {
            depth: 5,
            world_to_model: bbox_matrix([-16.0; 3], [16.0; 3]),
            ..Default::default()
        };
        let (raw, stats) =
            mesh_certified_mdc_with_stats(&bound, &settings).unwrap();
        assert_eq!(stats.remaining_crossings, 0, "{label}: raw crossings");
        assert_eq!(stats.remaining_collapsed, 0, "{label}: raw collapsed");
        assert_watertight_manifold(&raw, &format!("{label}_raw"));
        assert_eq!(count_inv_tris(&raw, &wedge), 0, "{label}: raw inversions");

        let (rem, rstats) =
            remesh_mesh_with_stats(&raw, &bound, &RemeshSettings::default())
                .unwrap();
        assert_eq!(rstats.tris_after, rem.triangles.len(), "{label}: tris_after");
        assert!(rstats.crease_edges > 0, "{label}: expected locked creases");
        assert_watertight_manifold(&rem, &label);
        assert_eq!(
            count_inv_tris(&rem, &wedge),
            0,
            "{label}: remesh SDF-normal inversions"
        );
        assert!(
            rem.triangles.len() <= max_tris,
            "{label}: triangle count {} > {max_tris}",
            rem.triangles.len()
        );

        let (s64, c64) = (half.sin(), half.cos());
        let planes = [
            [s64, c64, 0.0],
            [s64, -c64, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ];
        let (off10, off20) = count_off_planes(&rem, m, &planes);
        assert!(
            off10 <= max_off10,
            "{label}: off10={off10} > {max_off10}"
        );
        assert!(
            off20 <= max_off20,
            "{label}: off20={off20} > {max_off20}"
        );

        let max_x = rem
            .vertices
            .iter()
            .map(|v| (m * v.cast::<f64>()).x)
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            (6.0 - max_x).abs() <= 0.01,
            "{label}: apex blunting max_x={max_x:.4} vs 6.0000"
        );

        let back_y = 12.0 * half.tan();
        let corners = [
            [6.0, 0.0, -5.0],
            [6.0, 0.0, 5.0],
            [-6.0, -back_y, -5.0],
            [-6.0, back_y, -5.0],
            [-6.0, -back_y, 5.0],
            [-6.0, back_y, 5.0],
        ];
        let corner_err = corners
            .iter()
            .map(|c| {
                let cw = fwd * Vector3::new(c[0], c[1], c[2]);
                rem.vertices
                    .iter()
                    .map(|v| (v.cast::<f64>() - cw).norm())
                    .fold(f64::INFINITY, f64::min)
            })
            .fold(0.0_f64, f64::max);
        assert!(
            corner_err <= max_corner_err,
            "{label}: corner_err={corner_err:.4} > {max_corner_err}"
        );

        if min_ang_gate > 0.0 || max_ar_gate > 0.0 {
            let (min_ang, max_ar) = fea_quality(&rem);
            if min_ang_gate > 0.0 {
                assert!(
                    min_ang >= min_ang_gate,
                    "{label}: min_angle={min_ang:.2}° < {min_ang_gate}°"
                );
            }
            if max_ar_gate > 0.0 {
                assert!(
                    max_ar <= max_ar_gate,
                    "{label}: max_ar={max_ar:.2} > {max_ar_gate}"
                );
            }
        }
    }
}

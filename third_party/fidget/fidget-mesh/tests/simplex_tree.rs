use fidget_core::{
    context::Tree,
    render::{CancelToken, ThreadPool},
    shape::{BoundShape, ShapeVars},
    var::Var,
    vm::{VmFunction, VmShape},
};
use fidget_mesh::simplex::{
    CellKind, DEFAULT_MARGIN_MU, SimplexGrid, SimplexQef, SimplexSettings,
    VertexKey,
};
use nalgebra::{Matrix4, Rotation3};
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

////////////////////////////////////////////////////////////////////////////////
// Geometry & quality helpers

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

/// Signed volume of tetrahedron `(a, b, c, d)` = `det[b-a, c-a, d-a] / 6`.
fn tet_signed_volume(
    a: [f64; 3],
    b: [f64; 3],
    c: [f64; 3],
    d: [f64; 3],
) -> f64 {
    dot(cross(sub(b, a), sub(c, a)), sub(d, a)) / 6.0
}

/// Minimum altitude across all 4 vertex-to-opposite-face heights of a tet.
fn tet_min_altitude(
    a: [f64; 3],
    b: [f64; 3],
    c: [f64; 3],
    d: [f64; 3],
) -> f64 {
    let vol6 = dot(cross(sub(b, a), sub(c, a)), sub(d, a)).abs();
    let faces = [(b, c, d), (a, c, d), (a, b, d), (a, b, c)];
    let mut min_alt = f64::INFINITY;
    for (p, q, r) in faces {
        let area2 = norm(cross(sub(q, p), sub(r, p)));
        if area2 == 0.0 {
            return 0.0;
        }
        // height = 3 * V / A = (6 * V) / (2 * A)
        min_alt = min_alt.min(vol6 / area2);
    }
    min_alt
}

fn world_to_model_from_bbox(lo: [f32; 3], hi: [f32; 3]) -> Matrix4<f32> {
    let cx = 0.5 * (lo[0] + hi[0]);
    let cy = 0.5 * (lo[1] + hi[1]);
    let cz = 0.5 * (lo[2] + hi[2]);
    let hx = 0.5 * (hi[0] - lo[0]);
    let hy = 0.5 * (hi[1] - lo[1]);
    let hz = 0.5 * (hi[2] - lo[2]);
    let mut m = Matrix4::identity();
    m[(0, 0)] = hx;
    m[(1, 1)] = hy;
    m[(2, 2)] = hz;
    m[(0, 3)] = cx;
    m[(1, 3)] = cy;
    m[(2, 3)] = cz;
    m
}

fn bind_tree(tree: Tree) -> BoundShape<'static, VmFunction, f32> {
    let shape = VmShape::from(tree);
    shape.try_into().expect("shape has no extra vars")
}

/// Evaluates all 8 corners of `[lo, hi]` for a closure `f(p) -> (grad, value)`
/// and adds them into a `SimplexQef`.
fn qef_from_box_corners(
    lo: [f64; 3],
    hi: [f64; 3],
    f: impl Fn([f64; 3]) -> ([f64; 3], f64),
) -> SimplexQef {
    let mut qef = SimplexQef::new();
    for iz in 0..2 {
        for iy in 0..2 {
            for ix in 0..2 {
                let p = [
                    if ix == 0 { lo[0] } else { hi[0] },
                    if iy == 0 { lo[1] } else { hi[1] },
                    if iz == 0 { lo[2] } else { hi[2] },
                ];
                let (g, v) = f(p);
                qef.add_sample(p, g, v);
            }
        }
    }
    qef
}

/// Rotated coordinates `(rx, ry, rz)` for a `Tree` using an orthogonal matrix.
fn rotate_tree_xyz(rot: &Rotation3<f32>) -> (Tree, Tree, Tree) {
    let m = rot.matrix();
    let x = Tree::x();
    let y = Tree::y();
    let z = Tree::z();
    let rx = x.clone() * m[(0, 0)] + y.clone() * m[(0, 1)] + z.clone() * m[(0, 2)];
    let ry = x.clone() * m[(1, 0)] + y.clone() * m[(1, 1)] + z.clone() * m[(1, 2)];
    let rz = x * m[(2, 0)] + y * m[(2, 1)] + z * m[(2, 2)];
    (rx, ry, rz)
}

/// Verifies all Part 1 structural & geometric invariants on a `SimplexGrid`.
fn assert_grid_invariants(name: &str, grid: &SimplexGrid) {
    let res = grid.resolution();
    let h_canon = 2.0 / f64::from(res);
    let mu = grid.margin_mu();
    let eps = 1e-11;

    assert!(
        !grid.cells().is_empty(),
        "{name}: expected non-empty active cells"
    );
    assert!(
        grid.ambiguous_cells().count() > 0,
        "{name}: expected at least one AMBIGUOUS cell"
    );

    // 1. Every scaffold vertex lies strictly inside its subspace's [mu, 1-mu]^d
    //    canonical box on free axes, and exact on fixed axes, with finite coords.
    let m64 = grid.world_to_model().cast::<f64>();
    let model_to_canon = m64
        .try_inverse()
        .expect("world_to_model must be invertible");
    for (vid, v) in grid.vertices().iter().enumerate() {
        assert!(
            v.pos.iter().all(|c| c.is_finite()),
            "{name}: vertex {vid} has non-finite model pos {:?}",
            v.pos
        );
        let cp = model_to_canon
            .transform_point(&nalgebra::Point3::new(v.pos[0], v.pos[1], v.pos[2]));
        let canonical_pos = [cp.x, cp.y, cp.z];
        assert!(
            canonical_pos.iter().all(|c| c.is_finite()),
            "{name}: vertex {vid} has non-finite canonical pos {:?}",
            canonical_pos
        );
        assert_eq!(
            grid.vertex_id(v.key),
            Some(vid),
            "{name}: vertex_id lookup mismatch for {:?}",
            v.key
        );

        let coords = [v.key.x, v.key.y, v.key.z];
        let free = v.key.free_axes();
        for a in 0..3 {
            if free[a] {
                let cell_i = (coords[a] - 1) / 2;
                let lo = -1.0 + f64::from(cell_i) * h_canon;
                let hi = -1.0 + f64::from(cell_i + 1) * h_canon;
                let s_lo = lo + mu * h_canon;
                let s_hi = hi - mu * h_canon;
                assert!(
                    canonical_pos[a] >= s_lo - eps
                        && canonical_pos[a] <= s_hi + eps,
                    "{name}: vertex {vid} ({:?}) axis {a} canonical coord {} outside [{s_lo}, {s_hi}]",
                    v.key,
                    canonical_pos[a],
                );
            } else {
                let grid_i = coords[a] / 2;
                let exact = -1.0 + f64::from(grid_i) * h_canon;
                assert!(
                    (canonical_pos[a] - exact).abs() <= 1e-11,
                    "{name}: vertex {vid} ({:?}) fixed axis {a} coord {} != {exact}",
                    v.key,
                    canonical_pos[a],
                );
            }
        }
    }

    // 2. Compute physical cell edge lengths and physical cell volume from
    //    world_to_model so tet quality bounds apply to anisotropic boxes too.
    let a_mat = nalgebra::Matrix3::new(
        m64[(0, 0)],
        m64[(0, 1)],
        m64[(0, 2)],
        m64[(1, 0)],
        m64[(1, 1)],
        m64[(1, 2)],
        m64[(2, 0)],
        m64[(2, 1)],
        m64[(2, 2)],
    );
    let phys_cell_vol = a_mat.determinant().abs() * h_canon.powi(3);
    let h_min = (0..3)
        .map(|k| a_mat.column(k).norm() * h_canon)
        .fold(f64::INFINITY, f64::min);
    let h_max = (0..3)
        .map(|k| a_mat.column(k).norm() * h_canon)
        .fold(0.0f64, f64::max);

    // Exact lower bound for any tet with vertices in [mu, 1-mu]^d:
    //   V >= (mu^3 / 6) * phys_cell_vol
    //   altitude = 3*V / A >= (mu^3 / (sqrt(3) * h_max^2)) * (phys_cell_vol / h_max)
    let min_vol_bound = (mu.powi(3) / 6.0) * phys_cell_vol * (1.0 - 1e-6);
    let alt_c = (mu * mu / (2.0 * 3.0f64.sqrt())) * (h_min / h_max).powi(2);
    let min_alt_bound = alt_c * mu * h_min;

    let verts = grid.vertices();
    let mut tet_count = 0usize;
    let mut observed_min_vol = f64::INFINITY;
    let mut observed_min_alt = f64::INFINITY;

    for cell in grid.cells() {
        let cell_tets = grid.cell_tets(cell);
        assert_eq!(cell_tets.len(), 48, "{name}: cell must emit 48 tets");
        for [i0, i1, i2, i3] in cell_tets {
            let p0 = verts[i0].pos;
            let p1 = verts[i1].pos;
            let p2 = verts[i2].pos;
            let p3 = verts[i3].pos;
            let vol = tet_signed_volume(p0, p1, p2, p3);
            let alt = tet_min_altitude(p0, p1, p2, p3);
            observed_min_vol = observed_min_vol.min(vol);
            observed_min_alt = observed_min_alt.min(alt);
            assert!(
                vol > 0.0 && vol >= min_vol_bound,
                "{name}: cell {:?} tet [{i0},{i1},{i2},{i3}] volume {vol:e} < bound {min_vol_bound:e}",
                cell.coord,
            );
            assert!(
                alt >= min_alt_bound,
                "{name}: cell {:?} tet [{i0},{i1},{i2},{i3}] min altitude {alt:e} < bound {min_alt_bound:e}",
                cell.coord,
            );
            tet_count += 1;
        }
    }
    assert_eq!(tet_count, grid.cells().len() * 48);
    assert!(observed_min_vol > 0.0);
    assert!(observed_min_alt > 0.0);

    // 3. Every AMBIGUOUS cell's 26 in-bounds neighbors exist in the grid at
    //    matching depth (AMBIGUOUS, EMPTY halo, or FILLED).
    let cell_by_coord: HashMap<[u32; 3], usize> = grid
        .cells()
        .iter()
        .enumerate()
        .map(|(i, c)| (c.coord, i))
        .collect();

    for cell in grid.ambiguous_cells() {
        let [ix, iy, iz] = cell.coord;
        for dz in -1i32..=1 {
            let nz = iz as i32 + dz;
            if nz < 0 || nz >= res as i32 {
                continue;
            }
            for dy in -1i32..=1 {
                let ny = iy as i32 + dy;
                if ny < 0 || ny >= res as i32 {
                    continue;
                }
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    let nx = ix as i32 + dx;
                    if nx < 0 || nx >= res as i32 {
                        continue;
                    }
                    let n_coord = [nx as u32, ny as u32, nz as u32];
                    let kind = grid.cell_kind(n_coord);
                    assert!(
                        matches!(
                            kind,
                            Some(
                                CellKind::Ambiguous
                                    | CellKind::EmptyHalo
                                    | CellKind::Filled
                            )
                        ),
                        "{name}: AMBIGUOUS cell {:?} missing 26-neighbor {:?}",
                        cell.coord,
                        n_coord,
                    );
                    if matches!(
                        kind,
                        Some(CellKind::Ambiguous | CellKind::EmptyHalo)
                    ) {
                        assert!(
                            cell_by_coord.contains_key(&n_coord),
                            "{name}: active neighbor {:?} not in cells()",
                            n_coord,
                        );
                    }
                }
            }
        }
    }

    // 4. Shared corner, edge, and face vertices have identical vertex IDs and
    //    positions across all adjacent active cells.
    for cell in grid.cells() {
        let [ix, iy, iz] = cell.coord;
        for dz in 0..=2usize {
            for dy in 0..=2usize {
                for dx in 0..=2usize {
                    let vid = cell.vertex(dx, dy, dz);
                    let expected_key = VertexKey::new(
                        2 * ix + dx as u32,
                        2 * iy + dy as u32,
                        2 * iz + dz as u32,
                    );
                    assert_eq!(
                        verts[vid].key, expected_key,
                        "{name}: cell {:?} local ({dx},{dy},{dz}) has wrong key",
                        cell.coord,
                    );
                }
            }
        }

        // Cross-check face, edge, and corner sharing with +X, +Y, +Z neighbors.
        for (ox, oy, oz) in [
            (1i32, 0, 0),
            (0, 1, 0),
            (0, 0, 1),
            (1, 1, 0),
            (1, 0, 1),
            (0, 1, 1),
            (1, 1, 1),
        ] {
            let n_coord = [
                (ix as i32 + ox) as u32,
                (iy as i32 + oy) as u32,
                (iz as i32 + oz) as u32,
            ];
            let Some(&n_idx) = cell_by_coord.get(&n_coord) else {
                continue;
            };
            let neighbor = &grid.cells()[n_idx];
            for dz in 0..=2usize {
                if oz == 1 && dz != 2 {
                    continue;
                }
                let ndz = if oz == 1 { 0 } else { dz };
                for dy in 0..=2usize {
                    if oy == 1 && dy != 2 {
                        continue;
                    }
                    let ndy = if oy == 1 { 0 } else { dy };
                    for dx in 0..=2usize {
                        if ox == 1 && dx != 2 {
                            continue;
                        }
                        let ndx = if ox == 1 { 0 } else { dx };
                        let id_a = cell.vertex(dx, dy, dz);
                        let id_b = neighbor.vertex(ndx, ndy, ndz);
                        assert_eq!(
                            id_a, id_b,
                            "{name}: shared vertex ID mismatch between {:?} and {:?}",
                            cell.coord, n_coord,
                        );
                        assert_eq!(verts[id_a].pos, verts[id_b].pos);
                    }
                }
            }
        }
    }
}

////////////////////////////////////////////////////////////////////////////////
// QEF Unit Tests

#[test]
fn qef_exact_flat_plane() {
    let lo = [0.0, 0.0, 0.0];
    let hi = [1.0, 1.0, 1.0];
    // Tilted plane passing through (0.35, 0.5, 0.5) with unit normal.
    let n_raw = [0.6, 0.8, 0.0];
    let x0 = [0.35, 0.5, 0.5];
    let qef = qef_from_box_corners(lo, hi, |p| {
        let v = dot(n_raw, sub(p, x0));
        (n_raw, v)
    });

    // 3D cell solve: lands directly on the plane, closest to center (0.5, 0.5, 0.5).
    let sol = qef.solve_bounded(lo, hi, [true, true, true], 0.10);
    let plane_dist = dot(n_raw, sub(sol.pos, x0)).abs();
    assert!(
        plane_dist < 1e-11,
        "expected point on plane, got dist={plane_dist}, pos={:?}",
        sol.pos
    );
    assert!(sol.value.abs() < 1e-11);
    assert!(sol.error < 1e-12);
    // Unconstrained axis Z stays at center 0.5.
    assert!((sol.pos[2] - 0.5).abs() < 1e-11);

    // 1D edge solve along X (y=0.5, z=0.5 fixed): plane crosses at x = 0.35.
    let mut edge_qef = SimplexQef::new();
    for x in [0.0, 1.0] {
        let p = [x, 0.5, 0.5];
        edge_qef.add_sample(p, n_raw, dot(n_raw, sub(p, x0)));
    }
    let edge_sol = edge_qef.solve_bounded(
        [0.0, 0.5, 0.5],
        [1.0, 0.5, 0.5],
        [true, false, false],
        0.10,
    );
    assert!((edge_sol.pos[0] - 0.35).abs() < 1e-11);
    assert_eq!(edge_sol.pos[1], 0.5);
    assert_eq!(edge_sol.pos[2], 0.5);
}

#[test]
fn qef_exact_90_degree_edge() {
    let lo = [0.0, 0.0, 0.0];
    let hi = [1.0, 1.0, 1.0];
    // 90-degree sharp edge at (x = 0.3, y = 0.4), running along Z.
    let qef = qef_from_box_corners(lo, hi, |p| {
        let fx = p[0] - 0.3;
        let fy = p[1] - 0.4;
        if fx >= fy {
            ([1.0, 0.0, 0.0], fx)
        } else {
            ([0.0, 1.0, 0.0], fy)
        }
    });

    let sol = qef.solve_bounded(lo, hi, [true, true, true], 0.10);
    assert!(
        (sol.pos[0] - 0.3).abs() < 1e-11 && (sol.pos[1] - 0.4).abs() < 1e-11,
        "expected sharp edge (0.3, 0.4, 0.5), got {:?}",
        sol.pos
    );
    assert!((sol.pos[2] - 0.5).abs() < 1e-11);
    assert!(sol.value.abs() < 1e-11);
    assert!(sol.error < 1e-12);
}

#[test]
fn qef_exact_3_plane_corner() {
    let lo = [0.0, 0.0, 0.0];
    let hi = [1.0, 1.0, 1.0];
    // 3-plane corner at (0.3, 0.4, 0.25).
    let qef = qef_from_box_corners(lo, hi, |p| {
        let fx = p[0] - 0.3;
        let fy = p[1] - 0.4;
        let fz = p[2] - 0.25;
        if fx >= fy && fx >= fz {
            ([1.0, 0.0, 0.0], fx)
        } else if fy >= fz {
            ([0.0, 1.0, 0.0], fy)
        } else {
            ([0.0, 0.0, 1.0], fz)
        }
    });

    let sol = qef.solve_bounded(lo, hi, [true, true, true], 0.10);
    assert!(
        (sol.pos[0] - 0.3).abs() < 1e-11
            && (sol.pos[1] - 0.4).abs() < 1e-11
            && (sol.pos[2] - 0.25).abs() < 1e-11,
        "expected corner (0.3, 0.4, 0.25), got {:?}",
        sol.pos
    );
    assert!(sol.value.abs() < 1e-11);
    assert!(sol.error < 1e-12);
}

#[test]
fn qef_subcell_thin_plate_and_offcenter_needle() {
    let lo = [0.0, 0.0, 0.0];
    let hi = [1.0, 1.0, 1.0];

    // Asymmetric thin plate `|z - 0.38| - 0.10` (6 samples on + side, 2 on - side):
    // 4D QEF recovers exact centerline z = 0.38 and w = -0.10 with zero residual.
    let mut plate_qef = SimplexQef::new();
    for _ in 0..6 {
        plate_qef.add_sample([0.5, 0.5, 1.0], [0.0, 0.0, 1.0], 1.0 - 0.38 - 0.10);
    }
    for _ in 0..2 {
        plate_qef.add_sample([0.5, 0.5, 0.0], [0.0, 0.0, -1.0], 0.38 - 0.10);
    }
    let plate_sol = plate_qef.solve_bounded(lo, hi, [true, true, true], 0.10);
    assert!(
        (plate_sol.pos[2] - 0.38).abs() < 1e-11,
        "expected plate z=0.38, got {:?}",
        plate_sol
    );
    assert!((plate_sol.value - (-0.10)).abs() < 1e-11);
    assert!(plate_sol.error < 1e-12);

    // Off-center 0.2 mm needle along Z at (0.35, 0.62), radius 0.10 (all corners outside).
    let needle_qef = qef_from_box_corners(lo, hi, |p| {
        let dx = p[0] - 0.35;
        let dy = p[1] - 0.62;
        let r = (dx * dx + dy * dy).sqrt();
        ([dx / r, dy / r, 0.0], r - 0.10)
    });
    let needle_sol = needle_qef.solve_bounded(lo, hi, [true, true, true], 0.10);
    assert!(
        (needle_sol.pos[0] - 0.35).abs() < 1e-11
            && (needle_sol.pos[1] - 0.62).abs() < 1e-11,
        "expected needle axis (0.35, 0.62), got {:?}",
        needle_sol
    );
    assert!((needle_sol.value - (-0.10)).abs() < 1e-11);
    assert!(needle_sol.error < 1e-12);
}

#[test]
fn qef_strict_clamping_outside_optimum_and_nearly_parallel() {
    let lo = [0.0, 0.0, 0.0];
    let hi = [1.0, 1.0, 1.0];
    let mu = 0.10;

    // 1. Tilted cube benign wall where the intersection corner lies at (0.5, 2.5)
    //    well outside the cell [0, 1]^3.
    let mut benign = SimplexQef::new();
    for p in [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
    ] {
        benign.add_sample(p, [1.0, 0.0, 0.0], p[0] - 0.5);
    }
    for p in [[0.0, 1.0, 1.0], [1.0, 1.0, 1.0]] {
        benign.add_sample(p, [0.0, 1.0, 0.0], p[1] - 2.5);
    }
    let sol = benign.solve_bounded(lo, hi, [true, true, true], mu);
    for a in 0..3 {
        assert!(
            sol.pos[a] >= mu - 1e-12 && sol.pos[a] <= 1.0 - mu + 1e-12,
            "benign wall axis {a} coord {} escaped [mu, 1-mu]",
            sol.pos[a]
        );
    }

    // 2. Nearly-parallel planes (0.5 deg wedge whose tip lies at x = 20.0, far outside).
    let half_ang = 0.25f64.to_radians();
    let n1 = [half_ang.sin(), half_ang.cos(), 0.0];
    let n2 = [half_ang.sin(), -half_ang.cos(), 0.0];
    let tip = [20.0, 0.5, 0.5];
    let parallel_qef = qef_from_box_corners(lo, hi, |p| {
        let f1 = dot(n1, sub(p, tip));
        let f2 = dot(n2, sub(p, tip));
        if f1 >= f2 { (n1, f1) } else { (n2, f2) }
    });
    let p_sol = parallel_qef.solve_bounded(lo, hi, [true, true, true], mu);
    for a in 0..3 {
        assert!(
            p_sol.pos[a] >= mu - 1e-12 && p_sol.pos[a] <= 1.0 - mu + 1e-12,
            "nearly-parallel axis {a} coord {} escaped [mu, 1-mu]",
            p_sol.pos[a]
        );
    }
    // Centerline y = 0.5 is preserved on the clamped boundary.
    assert!(
        (p_sol.pos[1] - 0.5).abs() < 1e-9,
        "expected centerline y=0.5, got {:?}",
        p_sol.pos
    );

    // 3. Flat plane sitting inside the outer mu-strip (x = 0.02 < mu = 0.10):
    //    must clamp to x = mu = 0.10 (closest shrunk face, not 1 - mu = 0.90).
    let strip_qef = qef_from_box_corners(lo, hi, |p| ([1.0, 0.0, 0.0], p[0] - 0.02));
    let s_sol = strip_qef.solve_bounded(lo, hi, [true, true, true], mu);
    assert!(
        (s_sol.pos[0] - mu).abs() < 1e-11,
        "expected clamping to mu=0.10, got {:?}",
        s_sol.pos
    );
    assert!((s_sol.pos[1] - 0.5).abs() < 1e-11);
    assert!((s_sol.pos[2] - 0.5).abs() < 1e-11);
}

#[test]
fn qef_handles_zero_nonfinite_and_large_coordinates() {
    let lo = [0.0, 0.0, 0.0];
    let hi = [1.0, 1.0, 1.0];

    // Empty QEF falls back to center without NaNs.
    let empty = SimplexQef::new();
    let e_sol = empty.solve_bounded(lo, hi, [true, true, true], 0.10);
    assert_eq!(e_sol.pos, [0.5, 0.5, 0.5]);
    assert!(e_sol.value.is_finite() && e_sol.error.is_finite());

    // Zero and non-finite gradients/values only -> no NaNs, center fallback.
    let mut bad = SimplexQef::new();
    bad.add_sample([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], 0.2);
    bad.add_sample([1.0, 0.0, 0.0], [f64::NAN, 1.0, 0.0], 0.1);
    bad.add_sample([0.0, 1.0, 0.0], [f64::INFINITY, 0.0, 0.0], 0.3);
    bad.add_sample([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], f64::NAN);
    bad.add_sample([f64::NEG_INFINITY, 0.0, 0.0], [1.0, 0.0, 0.0], 0.0);
    assert_eq!(bad.sample_count(), 0);
    let b_sol = bad.solve_bounded(lo, hi, [true, true, true], 0.10);
    assert_eq!(b_sol.pos, [0.5, 0.5, 0.5]);
    assert!((b_sol.value - 0.2).abs() < 1e-12);
    assert!(b_sol.error.is_finite());

    // Mixed bad + valid plane samples -> valid samples still solve cleanly.
    bad.add_sample([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], -0.4);
    bad.add_sample([1.0, 0.0, 0.0], [1.0, 0.0, 0.0], 0.6);
    let m_sol = bad.solve_bounded(lo, hi, [true, true, true], 0.10);
    assert!(m_sol.pos.iter().all(|c| c.is_finite()));
    assert!((m_sol.pos[0] - 0.4).abs() < 1e-11);

    // Large world coordinates (x ~ 10_000) preserve full f64 accuracy via origin shift.
    let big_lo = [10_000.0, -5_000.0, 2_000.0];
    let big_hi = [10_001.0, -4_999.0, 2_001.0];
    let corner = [10_000.3, -4_999.6, 2_000.25];
    let big_qef = qef_from_box_corners(big_lo, big_hi, |p| {
        let fx = p[0] - corner[0];
        let fy = p[1] - corner[1];
        let fz = p[2] - corner[2];
        if fx >= fy && fx >= fz {
            ([1.0, 0.0, 0.0], fx)
        } else if fy >= fz {
            ([0.0, 1.0, 0.0], fy)
        } else {
            ([0.0, 0.0, 1.0], fz)
        }
    });
    let big_sol = big_qef.solve_bounded(big_lo, big_hi, [true, true, true], 0.10);
    assert!(
        norm(sub(big_sol.pos, corner)) < 1e-10,
        "large-coord corner mismatch: got {:?}, want {:?}",
        big_sol.pos,
        corner
    );
}

#[test]
fn qef_scale_invariance_large_and_small_cells() {
    let mu = 0.10;

    // 1. Large cell [0, 1000]^3 with flat plane at x = 980 (inside the +X outer
    //    mu-strip [900, 1000]): must pick the closest shrunk face x = 900 (w = -80),
    //    NOT the opposite shrunk face x = 100 (w = -880) due to cancellation noise.
    let large_lo = [0.0, 0.0, 0.0];
    let large_hi = [1000.0, 1000.0, 1000.0];
    let large_qef = qef_from_box_corners(large_lo, large_hi, |p| {
        ([1.0, 0.0, 0.0], p[0] - 980.0)
    });
    let large_sol =
        large_qef.solve_bounded(large_lo, large_hi, [true, true, true], mu);
    assert!(
        (large_sol.pos[0] - 900.0).abs() < 1e-9
            && (large_sol.pos[1] - 500.0).abs() < 1e-9
            && (large_sol.pos[2] - 500.0).abs() < 1e-9,
        "large cell selected wrong face: got {:?}, want (900, 500, 500)",
        large_sol.pos
    );
    assert!((large_sol.value - (-80.0)).abs() < 1e-9);
    assert!(large_sol.error < 1e-18);

    // 2. Small cell [0, 1e-5]^3 with flat plane at x = 0.98e-5: must pick x = 0.9e-5.
    let h = 1e-5;
    let small_lo = [0.0, 0.0, 0.0];
    let small_hi = [h, h, h];
    let small_plane = qef_from_box_corners(small_lo, small_hi, |p| {
        ([1.0, 0.0, 0.0], p[0] - 0.98 * h)
    });
    let sp_sol =
        small_plane.solve_bounded(small_lo, small_hi, [true, true, true], mu);
    assert!(
        (sp_sol.pos[0] - 0.9 * h).abs() < 1e-15
            && (sp_sol.pos[1] - 0.5 * h).abs() < 1e-15
            && (sp_sol.pos[2] - 0.5 * h).abs() < 1e-15,
        "small cell plane selected wrong face: got {:?}, want ({}, {}, {})",
        sp_sol.pos,
        0.9 * h,
        0.5 * h,
        0.5 * h
    );

    // 3. Small cell [0, 1e-5]^3 with a tilted benign wall whose corner lies outside
    //    at (0.5*h, 1.5*h): residual differences are O(h^2) ~ 1e-12, so a hardcoded
    //    1.0 tolerance floor would treat high-error corners as ties with the true
    //    minimum-residual shrunk corner (0.1*h, 0.9*h).
    let mut small_benign = SimplexQef::new();
    for p in [
        [0.0, 0.0, 0.0],
        [h, 0.0, 0.0],
        [0.0, 0.0, h],
        [h, 0.0, h],
    ] {
        small_benign.add_sample(p, [1.0, 0.0, 0.0], p[0] - 0.5 * h);
    }
    for p in [
        [0.0, h, 0.0],
        [h, h, 0.0],
        [0.0, h, h],
        [h, h, h],
    ] {
        small_benign.add_sample(p, [0.0, 1.0, 0.0], p[1] - 1.5 * h);
    }
    let sb_sol =
        small_benign.solve_bounded(small_lo, small_hi, [true, true, true], mu);
    assert!(
        (sb_sol.pos[0] - 0.1 * h).abs() < 1e-15
            && (sb_sol.pos[1] - 0.9 * h).abs() < 1e-15
            && (sb_sol.pos[2] - 0.5 * h).abs() < 1e-15,
        "small cell benign wall picked suboptimal corner: got {:?}, want ({}, {}, {})",
        sb_sol.pos,
        0.1 * h,
        0.9 * h,
        0.5 * h
    );
}

////////////////////////////////////////////////////////////////////////////////
// Octree & 48-Tet Quality Integration Tests

#[test]
fn simplex_tree_sphere() {
    let r = (Tree::x().square() + Tree::y().square() + Tree::z().square()).sqrt();
    let shape = bind_tree(r - 0.65);
    let settings = SimplexSettings {
        depth: 4,
        ..Default::default()
    };
    let grid = SimplexGrid::build(&shape, &settings).expect("not cancelled");
    assert_grid_invariants("sphere", &grid);
    assert!(grid.halo_cells().count() > 0, "sphere must have EMPTY halo cells");
    assert!(
        grid.vertices().iter().any(|v| v.inside)
            && grid.vertices().iter().any(|v| !v.inside),
        "sphere must have both inside and outside scaffold vertices"
    );
}

#[test]
fn simplex_tree_tilted_cube() {
    // 20 mm cube rotated by non-trivial angles inside a [-16, 16]^3 bbox (cell = 1 mm at depth 5).
    let rot = Rotation3::from_euler_angles(0.41, 0.63, 0.27);
    let (rx, ry, rz) = rotate_tree_xyz(&rot);
    let cube = rx.abs().max(ry.abs()).max(rz.abs()) - 10.0;
    let shape = bind_tree(cube);

    let settings = SimplexSettings {
        depth: 5,
        world_to_model: world_to_model_from_bbox(
            [-16.0, -16.0, -16.0],
            [16.0, 16.0, 16.0],
        ),
        ..Default::default()
    };
    let grid = SimplexGrid::build(&shape, &settings).expect("not cancelled");
    assert_grid_invariants("tilted_cube", &grid);
    assert!(grid.halo_cells().count() > 0);
}

#[test]
fn simplex_tree_10_deg_wedge() {
    // Tilted 10-degree wedge inside [-16, 16]^3.
    let half = 5.0f32.to_radians();
    let rot = Rotation3::from_euler_angles(0.22, -0.35, 0.19);
    let (rx, ry, rz) = rotate_tree_xyz(&rot);
    let top_plane = rx.clone() * half.sin() + ry.clone() * half.cos() - 0.5;
    let bot_plane = rx.clone() * half.sin() - ry * half.cos() - 0.5;
    let back_plane = -rx - 10.0;
    let z_slab = rz.abs() - 6.0;
    let wedge = top_plane.max(bot_plane).max(back_plane).max(z_slab);
    let shape = bind_tree(wedge);

    let settings = SimplexSettings {
        depth: 5,
        world_to_model: world_to_model_from_bbox(
            [-16.0, -16.0, -16.0],
            [16.0, 16.0, 16.0],
        ),
        ..Default::default()
    };
    let grid = SimplexGrid::build(&shape, &settings).expect("not cancelled");
    assert_grid_invariants("wedge_10deg", &grid);
}

#[test]
fn simplex_tree_thin_plate_05mm() {
    // 0.5 mm plate centered at z = 0.43 mm (off-grid!) inside [-16, 16]^3 at depth 5
    // (cell width = 1.0 mm, so plate thickness = 0.5 cell and straddles no z-grid plane!).
    let plate = (Tree::z() - 0.43)
        .abs()
        .max(Tree::x().abs() - 8.0)
        .max(Tree::y().abs() - 8.0)
        - 0.25;
    let shape = bind_tree(plate);

    let settings = SimplexSettings {
        depth: 5,
        world_to_model: world_to_model_from_bbox(
            [-16.0, -16.0, -16.0],
            [16.0, 16.0, 16.0],
        ),
        ..Default::default()
    };
    let grid = SimplexGrid::build(&shape, &settings).expect("not cancelled");
    assert_grid_invariants("plate_05mm", &grid);

    // Sub-cell plate must be captured by interior (non-corner) QEF scaffold vertices!
    let inside_interior = grid
        .vertices()
        .iter()
        .filter(|v| v.inside && v.key.subspace_dim() > 0)
        .count();
    assert!(
        inside_interior > 0,
        "0.5 mm sub-cell plate must have inside interior QEF scaffold vertices"
    );
}

#[test]
fn simplex_tree_thin_needle_02mm() {
    // 0.2 mm diameter needle (radius = 0.1 mm) centered at (x=0.37, y=0.61) inside
    // [-16, 16]^3 at depth 5 (cell width = 1.0 mm: ALL 8 cell corners are outside!).
    let dx = Tree::x() - 0.37;
    let dy = Tree::y() - 0.61;
    let cyl = (dx.square() + dy.square()).sqrt() - 0.10;
    let needle = cyl.max(Tree::z().abs() - 8.0);
    let shape = bind_tree(needle);

    let settings = SimplexSettings {
        depth: 5,
        world_to_model: world_to_model_from_bbox(
            [-16.0, -16.0, -16.0],
            [16.0, 16.0, 16.0],
        ),
        ..Default::default()
    };
    let grid = SimplexGrid::build(&shape, &settings).expect("not cancelled");
    assert_grid_invariants("needle_02mm", &grid);

    // Every corner in the middle of the needle is outside, yet QEF must place
    // face/cell scaffold vertices directly inside the 0.2 mm needle!
    let inside_interior = grid
        .vertices()
        .iter()
        .filter(|v| v.inside && v.key.subspace_dim() >= 2)
        .count();
    assert!(
        inside_interior > 0,
        "0.2 mm sub-cell needle must have inside face/cell QEF scaffold vertices"
    );
}

#[test]
fn simplex_tree_grazing_plane_1e7mm() {
    // Test BOTH sides of the x = 0 grid plane inside [-16, 16]^3 at depth 5
    // (cell width = 1.0 mm, grid plane at x = 0.0 between ix = 15 and ix = 16):
    // 1. Face at x = +1e-7 (f(0) = -1e-7 < 0): ix = 15 is Filled, ix = 16 is
    //    Ambiguous, ix = 17 is EmptyHalo.
    let graze_pos = (Tree::x() - 1e-7)
        .max(-Tree::x() - 8.0)
        .max(Tree::y().abs() - 6.0)
        .max(Tree::z().abs() - 6.0);
    let shape_pos = bind_tree(graze_pos);

    let settings = SimplexSettings {
        depth: 5,
        world_to_model: world_to_model_from_bbox(
            [-16.0, -16.0, -16.0],
            [16.0, 16.0, 16.0],
        ),
        ..Default::default()
    };
    let grid_pos = SimplexGrid::build(&shape_pos, &settings).expect("not cancelled");
    assert_grid_invariants("graze_plane_pos_1e7", &grid_pos);
    assert_eq!(grid_pos.cell_kind([15, 16, 16]), Some(CellKind::Filled));
    assert_eq!(grid_pos.cell_kind([16, 16, 16]), Some(CellKind::Ambiguous));
    assert_eq!(grid_pos.cell_kind([17, 16, 16]), Some(CellKind::EmptyHalo));

    // 2. Face at x = -1e-7 (f(0) = +1e-7 > 0, the Part 2 ON == IN snapping
    //    hazard): ix = 15 is Ambiguous and ix = 16 MUST be materialized as
    //    EmptyHalo directly across the x = 0 grazing plane.
    let graze_neg = (Tree::x() + 1e-7)
        .max(-Tree::x() - 8.0)
        .max(Tree::y().abs() - 6.0)
        .max(Tree::z().abs() - 6.0);
    let shape_neg = bind_tree(graze_neg);
    let grid_neg = SimplexGrid::build(&shape_neg, &settings).expect("not cancelled");
    assert_grid_invariants("graze_plane_neg_1e7", &grid_neg);
    for iy in 12..20u32 {
        for iz in 12..20u32 {
            assert_eq!(
                grid_neg.cell_kind([15, iy, iz]),
                Some(CellKind::Ambiguous),
                "expected ix=15 to be Ambiguous on grazing face at ({iy},{iz})"
            );
            assert_eq!(
                grid_neg.cell_kind([16, iy, iz]),
                Some(CellKind::EmptyHalo),
                "expected ix=16 to be EmptyHalo directly across x=0 grazing plane at ({iy},{iz})"
            );
        }
    }
}

#[test]
fn simplex_tree_anisotropic_world_to_model() {
    // 1. Direct physical-angle test on a 10:1 stretched single cell [0, 10] x [0, 1] x [0, 1]
    //    (center (5.0, 0.5, 0.5)) cut by a physical 45-degree plane passing through
    //    (5.0, 0.2, 0.5) with unit normal (1/sqrt(2), 1/sqrt(2), 0).
    //    In physical space, the closest point on the plane to the cell center is
    //    (4.85, 0.35, 0.50). A squeezed-canonical solver would instead barely move Y
    //    (~0.497) and skew X (~4.70).
    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
    let plane_45 = (Tree::x() - 5.0) * inv_sqrt2 + (Tree::y() - 0.2) * inv_sqrt2;
    let plane_shape = bind_tree(plane_45);
    let stretched = world_to_model_from_bbox([0.0, 0.0, 0.0], [10.0, 1.0, 1.0]);
    let p_grid = SimplexGrid::build(
        &plane_shape,
        &SimplexSettings {
            depth: 0,
            world_to_model: stretched,
            ..Default::default()
        },
    )
    .expect("not cancelled");
    assert_grid_invariants("anisotropic_45deg_plane", &p_grid);
    let cell_vid = p_grid
        .vertex_id(VertexKey::new(1, 1, 1))
        .expect("cell center vertex exists");
    let cell_pos = p_grid.vertices()[cell_vid].pos;
    assert!(
        (cell_pos[0] - 4.85).abs() < 1e-5
            && (cell_pos[1] - 0.35).abs() < 1e-5
            && (cell_pos[2] - 0.50).abs() < 1e-5,
        "anisotropic QEF did not solve in physical space: got {cell_pos:?}, want ~(4.85, 0.35, 0.50)"
    );

    // 2. Stretched 8:3:1 conrod-like bounding box [-20, 140] x [-30, 30] x [-10, 10]
    //    with a 45-degree chamfered physical box.
    let bx = (Tree::x() - 60.0).abs() - 50.0;
    let by = Tree::y().abs() - 15.0;
    let bz = Tree::z().abs() - 5.0;
    let chamfer = ((Tree::x() - 60.0).abs() - 50.0) * inv_sqrt2
        + (Tree::z().abs() - 5.0) * inv_sqrt2
        + 1.5;
    let part = bx.max(by).max(bz).max(chamfer);
    let shape = bind_tree(part);

    let settings = SimplexSettings {
        depth: 5,
        world_to_model: world_to_model_from_bbox(
            [-20.0, -30.0, -10.0],
            [140.0, 30.0, 10.0],
        ),
        ..Default::default()
    };
    let grid = SimplexGrid::build(&shape, &settings).expect("not cancelled");
    assert_grid_invariants("anisotropic_conrod_box", &grid);

    // 3. Rotated + anisotropic world_to_model (T * R * S).
    let rot = Rotation3::from_euler_angles(0.35, -0.5, 0.25).to_homogeneous();
    let rot_aniso = rot * world_to_model_from_bbox([-4.0, -1.5, -1.0], [4.0, 1.5, 1.0]);
    let sphere = bind_tree(
        (Tree::x().square() + Tree::y().square() + Tree::z().square()).sqrt() - 0.8,
    );
    let ra_grid = SimplexGrid::build(
        &sphere,
        &SimplexSettings {
            depth: 3,
            world_to_model: rot_aniso,
            ..Default::default()
        },
    )
    .expect("not cancelled");
    assert_grid_invariants("rotated_anisotropic_sphere", &ra_grid);

    // 4. Reflected world_to_model (det < 0) also produces strictly positive
    //    signed volumes on every tetrahedron.
    let mut reflected = world_to_model_from_bbox([-2.0, -2.0, -2.0], [2.0, 2.0, 2.0]);
    reflected[(0, 0)] = -reflected[(0, 0)];
    let r_grid = SimplexGrid::build(
        &sphere,
        &SimplexSettings {
            depth: 3,
            world_to_model: reflected,
            ..Default::default()
        },
    )
    .expect("not cancelled");
    assert_grid_invariants("reflected_sphere", &r_grid);
}

#[test]
fn simplex_tree_with_bound_vars() {
    let radius = Var::new();
    let tree = (Tree::x().square() + Tree::y().square() + Tree::z().square()).sqrt()
        - Tree::from(radius);
    let shape = VmShape::from(tree);
    let mut vars = ShapeVars::new();
    vars.insert(radius.index().unwrap(), 0.6f32);
    let bound = shape.bind(&vars).expect("vars match");

    let grid = SimplexGrid::build(
        &bound,
        &SimplexSettings {
            depth: 3,
            ..Default::default()
        },
    )
    .expect("not cancelled");
    assert_grid_invariants("parametric_sphere", &grid);
}

#[test]
fn simplex_tree_deterministic_st_vs_mt() {
    let rot = Rotation3::from_euler_angles(0.3, 0.5, 0.7);
    let (rx, ry, rz) = rotate_tree_xyz(&rot);
    let shape = bind_tree(rx.abs().max(ry.abs()).max(rz.abs()) - 0.55);

    let st = SimplexGrid::build(
        &shape,
        &SimplexSettings {
            depth: 4,
            threads: None,
            ..Default::default()
        },
    )
    .expect("st build");

    let mt = SimplexGrid::build(
        &shape,
        &SimplexSettings {
            depth: 4,
            threads: Some(&ThreadPool::Global),
            ..Default::default()
        },
    )
    .expect("mt build");

    assert_eq!(st.cells().len(), mt.cells().len());
    assert_eq!(st.vertices().len(), mt.vertices().len());

    for (a, b) in st.cells().iter().zip(mt.cells().iter()) {
        assert_eq!(a.coord, b.coord);
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.verts, b.verts);
    }
    for (a, b) in st.vertices().iter().zip(mt.vertices().iter()) {
        assert_eq!(a.key, b.key);
        assert_eq!(a.pos, b.pos);
        assert_eq!(a.value, b.value);
        assert_eq!(a.inside, b.inside);
    }
}

#[test]
fn simplex_tree_empty_solid_depth0_cancel_and_progress() {
    // 1. Completely outside (empty) -> 0 cells, 0 vertices.
    let empty_shape = bind_tree(Tree::constant(1.0));
    let empty_grid =
        SimplexGrid::build(&empty_shape, &SimplexSettings::default())
            .expect("empty shape succeeds");
    assert!(empty_grid.cells().is_empty());
    assert!(empty_grid.vertices().is_empty());

    // 2. Completely inside (solid) -> 0 cells, 0 vertices.
    let solid_shape = bind_tree(Tree::constant(-1.0));
    let solid_grid =
        SimplexGrid::build(&solid_shape, &SimplexSettings::default())
            .expect("solid shape succeeds");
    assert!(solid_grid.cells().is_empty());
    assert!(solid_grid.vertices().is_empty());

    // 3. Depth 0 -> single cell, 27 vertices, 48 positive-volume tets.
    let sphere = bind_tree(
        (Tree::x().square() + Tree::y().square() + Tree::z().square()).sqrt() - 0.5,
    );
    let d0 = SimplexGrid::build(
        &sphere,
        &SimplexSettings {
            depth: 0,
            ..Default::default()
        },
    )
    .expect("depth 0 succeeds");
    assert_eq!(d0.cells().len(), 1);
    assert_eq!(d0.vertices().len(), 27);
    assert_grid_invariants("depth0_sphere", &d0);

    // 4. Pre-cancelled token returns None.
    let cancel = CancelToken::new();
    cancel.cancel();
    let cancelled = SimplexGrid::build(
        &sphere,
        &SimplexSettings {
            depth: 3,
            cancel,
            ..Default::default()
        },
    );
    assert!(cancelled.is_none());

    // 5. Progress callback fires and reaches completion.
    let last_done = Arc::new(AtomicU32::new(0));
    let last_total = Arc::new(AtomicU32::new(0));
    let ld = Arc::clone(&last_done);
    let lt = Arc::clone(&last_total);
    let progress = Arc::new(move |done: u32, total: u32| {
        ld.store(done, Ordering::Relaxed);
        lt.store(total, Ordering::Relaxed);
    });
    let _ = SimplexGrid::build(
        &sphere,
        &SimplexSettings {
            depth: 3,
            progress: Some(progress),
            ..Default::default()
        },
    )
    .expect("progress build succeeds");
    let total = last_total.load(Ordering::Relaxed);
    assert!(total > 0);
    assert_eq!(last_done.load(Ordering::Relaxed), total);

    // Verify default margin and snap constants.
    let defaults = SimplexSettings::default();
    assert_eq!(defaults.margin_mu, DEFAULT_MARGIN_MU);
    assert_eq!(defaults.snap_alpha, 0.05);
    assert_eq!(defaults.clip_canonical, None);
}

#[test]
fn qef_solve_bounded_surface_locks_concave_curved_rim() {
    // Flat plane `z = 0.7` meeting a concave circular wall of radius `R = 2.0`
    // centered at `(2.4, 0.5)` inside cell `[0, 1]^3`: fixing `w = 0` via
    // `solve_bounded_surface` keeps `z = 0.700` exact and places `(x, y)` on
    // the circular wall, whereas 4D `solve_bounded` pulls toward `(c, +R)`.
    let mut qef = SimplexQef::new();
    qef.add_sample([0.3, 0.3, 0.7], [0.0, 0.0, 1.0], 0.0);
    qef.add_sample([0.2, 0.7, 0.7], [0.0, 0.0, 1.0], 0.0);
    for &theta_deg in &[-12.0f64, 0.0, 12.0] {
        let th = theta_deg.to_radians();
        let px = 2.4 - 2.0 * th.cos();
        let py = 0.5 + 2.0 * th.sin();
        // Outward normal of concave hole points toward the center `(2.4, 0.5)`.
        qef.add_sample([px, py, 0.4], [th.cos(), -th.sin(), 0.0], 0.0);
    }
    let sol = qef.solve_bounded_surface([0.0; 3], [1.0; 3], [true; 3], 0.10);
    assert!(
        (sol.pos[2] - 0.7).abs() < 1e-11,
        "surface QEF drifted off z=0.7 plane: {:?}",
        sol.pos
    );
    let r = (sol.pos[0] - 2.4).hypot(sol.pos[1] - 0.5);
    assert!(
        (r - 2.0).abs() < 0.03,
        "surface QEF drifted off r=2.0 wall: r={r}, pos={:?}",
        sol.pos
    );
    assert_eq!(sol.value, 0.0);

    // A clean 3-plane corner in the outer `[0, mu]` strip (`x = 0.0`, `y = 0.0`,
    // `z = 0.7` in `[0, 1]^3`) has zero unconstrained 3D residual and must keep
    // its free flat-plane coordinate `z = 0.700` exact even when `x, y` clamp
    // to `mu = 0.10`.
    let corner_box = (Tree::x().abs() - 1.0)
        .max(Tree::y().abs() - 1.0)
        .max((Tree::z() - 0.35).abs() - 0.35); // z in [0.0, 0.7], x/y faces at ±1.0 (grid plane)
    let cb_shape = bind_tree(corner_box);
    let cb_grid = SimplexGrid::build(
        &cb_shape,
        &SimplexSettings {
            depth: 2, // cell_h = 0.5 on [-1, 1]^3; cell [0.5, 1.0]x[0.5, 1.0]x[0.5, 1.0] has x=1, y=1, z=0.7
            ..Default::default()
        },
    )
    .expect("corner box build");
    let corner_cell_vid = cb_grid
        .vertex_id(VertexKey::new(7, 7, 7))
        .expect("corner cell [3,3,3] interior vertex exists");
    let cp = cb_grid.vertices()[corner_cell_vid].pos;
    assert!(
        (cp[2] - 0.7).abs() < 1e-6,
        "clamped 3-plane corner drifted off flat z=0.7 plane: pos={cp:?}"
    );
}

#[test]
fn simplex_tree_clip_canonical_prunes_outside_nodes() {
    // Infinite vertical plane `x = 0` inside `[-1, 1]^3`, clipped to
    // `y in [-0.25, 0.25]`, `z in [-0.5, 0.5]` at depth 4 (`cell_h = 0.125`).
    let plane = bind_tree(Tree::x());
    let unclipped = SimplexGrid::build(
        &plane,
        &SimplexSettings {
            depth: 4,
            ..Default::default()
        },
    )
    .expect("unclipped build");

    let clip = ([-1.0f32, -0.25, -0.5], [1.0f32, 0.25, 0.5]);
    let clipped = SimplexGrid::build(
        &plane,
        &SimplexSettings {
            depth: 4,
            clip_canonical: Some(clip),
            ..Default::default()
        },
    )
    .expect("clipped build");

    assert!(!clipped.cells().is_empty());
    assert!(
        clipped.cells().len() * 4 < unclipped.cells().len(),
        "expected clip_canonical to prune >75% of cells: clipped={} unclipped={}",
        clipped.cells().len(),
        unclipped.cells().len()
    );

    // Every active cell (both Ambiguous and EmptyHalo) must overlap `clip`.
    let cell_h = 2.0 / f64::from(clipped.resolution());
    for cell in clipped.cells() {
        for a in 0..3 {
            let lo = -1.0 + f64::from(cell.coord[a]) * cell_h;
            let hi = -1.0 + f64::from(cell.coord[a] + 1) * cell_h;
            assert!(
                hi > f64::from(clip.0[a]) - 1e-9 && lo < f64::from(clip.1[a]) + 1e-9,
                "cell {:?} axis {a} [{lo}, {hi}] escaped clip [{}, {}]",
                cell.coord,
                clip.0[a],
                clip.1[a]
            );
        }
    }

    // Inverted (empty) clip box produces an empty grid cleanly.
    let empty_clip = SimplexGrid::build(
        &plane,
        &SimplexSettings {
            depth: 4,
            clip_canonical: Some(([0.5, 0.0, 0.0], [-0.5, 0.5, 0.5])),
            ..Default::default()
        },
    )
    .expect("empty clip succeeds");
    assert!(empty_clip.cells().is_empty());
}

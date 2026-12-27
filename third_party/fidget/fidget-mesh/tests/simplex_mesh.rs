use fidget_core::{
    context::Tree,
    render::{CancelToken, ThreadPool},
    shape::BoundShape,
    vm::{VmFunction, VmShape},
};
use fidget_mesh::{
    Mesh, Octree, Settings as DcSettings,
    simplex::{SimplexGrid, SimplexSettings},
};
use nalgebra::{Matrix4, Rotation3, Vector3};
use std::collections::HashMap;

////////////////////////////////////////////////////////////////////////////////
// Mesh verification & geometry helpers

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

/// Rotated coordinates `(rx, ry, rz)` for a `Tree` using an orthogonal matrix.
fn rotate_tree_xyz(rot: &Rotation3<f32>) -> (Tree, Tree, Tree) {
    let m = rot.matrix();
    let x = Tree::x();
    let y = Tree::y();
    let z = Tree::z();
    let rx =
        x.clone() * m[(0, 0)] + y.clone() * m[(0, 1)] + z.clone() * m[(0, 2)];
    let ry =
        x.clone() * m[(1, 0)] + y.clone() * m[(1, 1)] + z.clone() * m[(1, 2)];
    let rz = x * m[(2, 0)] + y * m[(2, 1)] + z * m[(2, 2)];
    (rx, ry, rz)
}

/// Normalizes `-0.0` to `+0.0` and returns exact IEEE-754 bit key for STL
/// float32 vertex welding.
fn f32_pos_key(v: Vector3<f32>) -> [u32; 3] {
    let norm = |x: f32| if x == 0.0 { 0.0f32.to_bits() } else { x.to_bits() };
    [norm(v.x), norm(v.y), norm(v.z)]
}

/// Summary statistics from verifying a [`Mesh`] on stored `f32` positions.
#[derive(Debug)]
struct MeshStats {
    signed_volume: f64,
    min_edge_len: f64,
    open_edges: usize,
    non_manifold_edges: usize,
    flipped_edges: usize,
    non_manifold_verts: usize,
    orphan_verts: usize,
    collapsed_tris: usize,
    stl_open_edges: usize,
    stl_non_manifold_edges: usize,
    stl_flipped_edges: usize,
}

fn inspect_mesh(mesh: &Mesh) -> MeshStats {
    let mut edge_counts: HashMap<(usize, usize), (u32, i32)> = HashMap::new();
    let mut stl_vert_map: HashMap<[u32; 3], usize> = HashMap::new();
    let mut stl_edge_counts: HashMap<(usize, usize), (u32, i32)> =
        HashMap::new();
    let mut vert_links: Vec<Vec<(usize, usize)>> =
        vec![Vec::new(); mesh.vertices.len()];

    for (i, v) in mesh.vertices.iter().enumerate() {
        assert!(
            v.x.is_finite() && v.y.is_finite() && v.z.is_finite(),
            "vertex {i} has non-finite coordinates: {v:?}"
        );
    }

    let mut collapsed_tris = 0usize;
    let mut vol6 = 0.0f64;
    let mut min_edge_len = f64::INFINITY;

    for t in &mesh.triangles {
        let [i0, i1, i2] = [t.x, t.y, t.z];
        assert!(
            i0 < mesh.vertices.len()
                && i1 < mesh.vertices.len()
                && i2 < mesh.vertices.len(),
            "triangle vertex index out of bounds: {t:?}"
        );
        if i0 == i1 || i1 == i2 || i0 == i2 {
            collapsed_tris += 1;
            continue;
        }

        let a = mesh.vertices[i0];
        let b = mesh.vertices[i1];
        let c = mesh.vertices[i2];

        // Check stored f32 vertex distinctness and non-zero f32 cross product.
        let ab = b - a;
        let ac = c - a;
        let cross_f32 = ab.cross(&ac);
        let area2_f32 = cross_f32.norm();
        if a == b
            || b == c
            || a == c
            || !(area2_f32 > 0.0)
            || !area2_f32.is_finite()
        {
            collapsed_tris += 1;
        }

        // Track shortest stored f32 edge length.
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let d = [
                f64::from(q.x) - f64::from(p.x),
                f64::from(q.y) - f64::from(p.y),
                f64::from(q.z) - f64::from(p.z),
            ];
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if len < min_edge_len {
                min_edge_len = len;
            }
        }

        // Accumulate exact signed volume in f64 from stored f32 vertices.
        let ad = [f64::from(a.x), f64::from(a.y), f64::from(a.z)];
        let bd = [f64::from(b.x), f64::from(b.y), f64::from(b.z)];
        let cd = [f64::from(c.x), f64::from(c.y), f64::from(c.z)];
        let bc = [
            bd[1] * cd[2] - bd[2] * cd[1],
            bd[2] * cd[0] - bd[0] * cd[2],
            bd[0] * cd[1] - bd[1] * cd[0],
        ];
        vol6 += ad[0] * bc[0] + ad[1] * bc[1] + ad[2] * bc[2];

        // Record vertex links to verify single-cycle vertex manifoldness.
        vert_links[i0].push((i1, i2));
        vert_links[i1].push((i2, i0));
        vert_links[i2].push((i0, i1));

        // Indexed topology edges.
        for (u, v) in [(i0, i1), (i1, i2), (i2, i0)] {
            let (key, dir) = if u < v { ((u, v), 1) } else { ((v, u), -1) };
            let entry = edge_counts.entry(key).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += dir;
        }

        // STL-quantized f32-welded topology edges.
        let mut get_stl_id = |p: Vector3<f32>| -> usize {
            let k = f32_pos_key(p);
            let next = stl_vert_map.len();
            *stl_vert_map.entry(k).or_insert(next)
        };
        let s0 = get_stl_id(a);
        let s1 = get_stl_id(b);
        let s2 = get_stl_id(c);
        if s0 != s1 && s1 != s2 && s0 != s2 {
            for (u, v) in [(s0, s1), (s1, s2), (s2, s0)] {
                let (key, dir) =
                    if u < v { ((u, v), 1) } else { ((v, u), -1) };
                let entry = stl_edge_counts.entry(key).or_insert((0, 0));
                entry.0 += 1;
                entry.1 += dir;
            }
        }
    }

    let mut orphan_verts = 0usize;
    let mut non_manifold_verts = 0usize;
    for links in &mut vert_links {
        if links.is_empty() {
            orphan_verts += 1;
            continue;
        }
        links.sort_unstable();
        let total = links.len();
        let start = links[0].0;
        let mut cur = start;
        let mut steps = 0usize;
        let mut ok = true;
        loop {
            let Ok(idx) = links.binary_search_by_key(&cur, |&(a, _)| a) else {
                ok = false;
                break;
            };
            cur = links[idx].1;
            steps += 1;
            if cur == start {
                break;
            }
            if steps >= total {
                ok = false;
                break;
            }
        }
        if !ok || steps != total {
            non_manifold_verts += 1;
        }
    }

    let tally = |map: &HashMap<(usize, usize), (u32, i32)>| {
        let mut open = 0;
        let mut non_manifold = 0;
        let mut flipped = 0;
        for &(uses, net) in map.values() {
            if uses == 1 {
                open += 1;
            } else if uses != 2 {
                non_manifold += 1;
            } else if net != 0 {
                flipped += 1;
            }
        }
        (open, non_manifold, flipped)
    };

    let (open_edges, non_manifold_edges, flipped_edges) = tally(&edge_counts);
    let (stl_open_edges, stl_non_manifold_edges, stl_flipped_edges) =
        tally(&stl_edge_counts);

    MeshStats {
        signed_volume: vol6 / 6.0,
        min_edge_len,
        open_edges,
        non_manifold_edges,
        flipped_edges,
        non_manifold_verts,
        orphan_verts,
        collapsed_tris,
        stl_open_edges,
        stl_non_manifold_edges,
        stl_flipped_edges,
    }
}

fn assert_clean_closed_mesh(name: &str, mesh: &Mesh) -> MeshStats {
    assert!(
        !mesh.triangles.is_empty(),
        "{name}: expected non-empty mesh"
    );
    let stats = inspect_mesh(mesh);
    assert_eq!(
        stats.open_edges, 0,
        "{name}: expected 0 open edges, got {} (stats={stats:?})",
        stats.open_edges
    );
    assert_eq!(
        stats.non_manifold_edges, 0,
        "{name}: expected 0 non-manifold edges, got {} (stats={stats:?})",
        stats.non_manifold_edges
    );
    assert_eq!(
        stats.flipped_edges, 0,
        "{name}: expected 0 inconsistently-wound edges, got {} (stats={stats:?})",
        stats.flipped_edges
    );
    assert_eq!(
        stats.non_manifold_verts, 0,
        "{name}: expected 0 non-manifold pinch vertices, got {} (stats={stats:?})",
        stats.non_manifold_verts
    );
    assert_eq!(
        stats.orphan_verts, 0,
        "{name}: expected 0 unused orphan vertices, got {} (stats={stats:?})",
        stats.orphan_verts
    );
    assert_eq!(
        stats.collapsed_tris, 0,
        "{name}: expected 0 collapsed f32 triangles, got {} (stats={stats:?})",
        stats.collapsed_tris
    );
    assert_eq!(
        stats.stl_open_edges, 0,
        "{name}: expected 0 STL-welded open edges, got {} (stats={stats:?})",
        stats.stl_open_edges
    );
    assert_eq!(
        stats.stl_non_manifold_edges, 0,
        "{name}: expected 0 STL-welded non-manifold edges, got {} (stats={stats:?})",
        stats.stl_non_manifold_edges
    );
    assert_eq!(
        stats.stl_flipped_edges, 0,
        "{name}: expected 0 STL-welded flipped edges, got {} (stats={stats:?})",
        stats.stl_flipped_edges
    );
    assert!(
        stats.signed_volume > 0.0,
        "{name}: expected positive outward-facing signed volume, got {}",
        stats.signed_volume
    );
    stats
}

fn build_and_extract(
    tree: Tree,
    depth: u8,
    world_to_model: Matrix4<f32>,
) -> Mesh {
    let shape = bind_tree(tree);
    let settings = SimplexSettings {
        depth,
        world_to_model,
        ..Default::default()
    };
    let grid = SimplexGrid::build(&shape, &settings).expect("not cancelled");
    grid.extract_mesh(&shape, settings.threads)
}

/// Computes exact Euclidean distance from point `p` to the surface of the
/// axis-aligned box `[-hx, hx] x [-hy, hy] x [-hz, hz]`.
fn box_surface_dist(p: [f64; 3], half: [f64; 3]) -> f64 {
    let qx = p[0].abs() - half[0];
    let qy = p[1].abs() - half[1];
    let qz = p[2].abs() - half[2];
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    let oz = qz.max(0.0);
    let outside = (ox * ox + oy * oy + oz * oz).sqrt();
    let inside = qx.max(qy).max(qz).min(0.0);
    (outside + inside).abs()
}

/// Computes `max_v |f_surface(v)|` across all stored `f32` mesh vertices.
fn max_vertex_surface_dist(mesh: &Mesh, dist_fn: impl Fn([f64; 3]) -> f64) -> f64 {
    mesh.vertices
        .iter()
        .map(|v| dist_fn([f64::from(v.x), f64::from(v.y), f64::from(v.z)]))
        .fold(0.0f64, f64::max)
}

/// Builds a tilted triangular-prism wedge with apex at `x = 6.0`, back face at
/// `x = -6.0`, Z slab `|z| <= 5.0`, and apex angle `angle_deg`, optionally
/// truncated at `x <= cut_x`.
fn tilted_wedge_tree(
    angle_deg: f32,
    rot: &Rotation3<f32>,
    cut_x: Option<f32>,
) -> Tree {
    let half = (0.5 * angle_deg).to_radians();
    let (rx, ry, rz) = rotate_tree_xyz(rot);
    let top = (rx.clone() - 6.0) * half.sin() + ry.clone() * half.cos();
    let bot = (rx.clone() - 6.0) * half.sin() - ry * half.cos();
    let back = -rx.clone() - 6.0;
    let z_slab = rz.abs() - 5.0;
    let mut wedge = top.max(bot).max(back).max(z_slab);
    if let Some(cx) = cut_x {
        wedge = wedge.max(rx - cx);
    }
    wedge
}

/// Shortest Euclidean distance from 2D point `p` to segment `a -> b`.
fn point_segment_dist_2d(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let ap = [p[0] - a[0], p[1] - a[1]];
    let len_sq = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if len_sq > 0.0 {
        ((ap[0] * ab[0] + ap[1] * ab[1]) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = p[0] - (a[0] + t * ab[0]);
    let dy = p[1] - (a[1] + t * ab[1]);
    dx.hypot(dy)
}

/// Exact Euclidean distance from point `p` to the surface of the tilted wedge
/// (`2D convex triangle/trapezoid cross-section` extruded over `|rz| <= 5.0`).
fn tilted_wedge_surface_dist(
    p: [f64; 3],
    angle_deg: f64,
    rot: &Rotation3<f32>,
    cut_x: Option<f64>,
) -> f64 {
    let m = rot.matrix().cast::<f64>();
    let rx = m[(0, 0)] * p[0] + m[(0, 1)] * p[1] + m[(0, 2)] * p[2];
    let ry = m[(1, 0)] * p[0] + m[(1, 1)] * p[1] + m[(1, 2)] * p[2];
    let rz = m[(2, 0)] * p[0] + m[(2, 1)] * p[1] + m[(2, 2)] * p[2];
    let half = (0.5 * angle_deg).to_radians();

    // Classify 2D containment against the exact halfspace inequalities.
    let top = (rx - 6.0) * half.sin() + ry * half.cos();
    let bot = (rx - 6.0) * half.sin() - ry * half.cos();
    let back = -rx - 6.0;
    let inside_2d = top <= 0.0
        && bot <= 0.0
        && back <= 0.0
        && cut_x.is_none_or(|cx| rx - cx <= 0.0);

    // Exact Euclidean distance to the 2D polygon boundary in (rx, ry).
    let w_back = 12.0 * half.tan();
    let q = [rx, ry];
    let min_edge_dist = if let Some(cx) = cut_x {
        let w_front = (6.0 - cx) * half.tan();
        let poly = [
            [-6.0, -w_back],
            [cx, -w_front],
            [cx, w_front],
            [-6.0, w_back],
        ];
        (0..4)
            .map(|i| point_segment_dist_2d(q, poly[i], poly[(i + 1) % 4]))
            .fold(f64::INFINITY, f64::min)
    } else {
        let poly = [[-6.0, -w_back], [6.0, 0.0], [-6.0, w_back]];
        (0..3)
            .map(|i| point_segment_dist_2d(q, poly[i], poly[(i + 1) % 3]))
            .fold(f64::INFINITY, f64::min)
    };
    let sd_2d = if inside_2d {
        -min_edge_dist
    } else {
        min_edge_dist
    };

    // Exact 3D extrusion SDF for P x [-5, 5].
    let dz = rz.abs() - 5.0;
    let outside = sd_2d.max(0.0).hypot(dz.max(0.0));
    let inside = sd_2d.max(dz).min(0.0);
    (outside + inside).abs()
}

////////////////////////////////////////////////////////////////////////////////
// Benchmark & Torture Shape Tests

#[test]
fn simplex_mesh_sphere_and_winding_parity_with_octree() {
    let radius = 0.65f32;
    let tree = (Tree::x().square() + Tree::y().square() + Tree::z().square())
        .sqrt()
        - radius;
    let shape = bind_tree(tree.clone());

    let settings = SimplexSettings {
        depth: 5,
        ..Default::default()
    };
    let grid = SimplexGrid::build(&shape, &settings).expect("not cancelled");
    let mesh = grid.extract_mesh(&shape, settings.threads);
    let stats = assert_clean_closed_mesh("sphere", &mesh);

    let expected_vol =
        (4.0 / 3.0) * std::f64::consts::PI * f64::from(radius).powi(3);
    let rel_err = (stats.signed_volume - expected_vol).abs() / expected_vol;
    assert!(
        rel_err < 1e-3,
        "sphere volume mismatch: got {}, expected {expected_vol} (rel_err={rel_err:.4e})",
        stats.signed_volume
    );

    let cell_h = 2.0 / f64::from(1u32 << settings.depth);
    let max_dist = max_vertex_surface_dist(&mesh, |p| {
        ((p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt() - f64::from(radius))
            .abs()
    });
    assert!(
        max_dist < 1e-3 * cell_h,
        "sphere max vertex surface dist {max_dist:e} >= 1e-3 * cell ({:e})",
        1e-3 * cell_h
    );

    // Verify positive outward-facing winding matches Octree::walk_dual().
    let dc_octree = Octree::build(
        &shape,
        &DcSettings {
            depth: 4,
            ..Default::default()
        },
    )
    .expect("dc octree");
    let dc_mesh = dc_octree.walk_dual();
    let dc_stats = inspect_mesh(&dc_mesh);
    assert!(
        dc_stats.signed_volume > 0.0 && stats.signed_volume > 0.0,
        "winding mismatch vs Octree::walk_dual(): simplex={}, dc={}",
        stats.signed_volume,
        dc_stats.signed_volume
    );
}

#[test]
fn simplex_mesh_tilted_20mm_cube() {
    let rot = Rotation3::from_euler_angles(0.41, 0.63, 0.27);
    let (rx, ry, rz) = rotate_tree_xyz(&rot);
    let cube = rx.abs().max(ry.abs()).max(rz.abs()) - 10.0;

    // A 20 mm cube has corner radius sqrt(300) ~= 17.32 mm, so use [-20, 20]^3
    // to keep the rotated solid strictly inside the meshing domain.
    let bbox = world_to_model_from_bbox([-20.0, -20.0, -20.0], [20.0, 20.0, 20.0]);
    let mesh = build_and_extract(cube, 5, bbox);
    let stats = assert_clean_closed_mesh("tilted_20mm_cube", &mesh);

    let expected_vol = 20.0f64.powi(3); // 8000.0 mm^3
    let rel_err = (stats.signed_volume - expected_vol).abs() / expected_vol;
    assert!(
        rel_err < 1e-3,
        "tilted_20mm_cube volume mismatch: got {}, expected {expected_vol} (rel_err={rel_err:.4e})",
        stats.signed_volume
    );

    let cell_h = 40.0 / 32.0; // 1.25 mm
    let m = rot.matrix().cast::<f64>();
    let max_dist = max_vertex_surface_dist(&mesh, |p| {
        let rp = [
            m[(0, 0)] * p[0] + m[(0, 1)] * p[1] + m[(0, 2)] * p[2],
            m[(1, 0)] * p[0] + m[(1, 1)] * p[1] + m[(1, 2)] * p[2],
            m[(2, 0)] * p[0] + m[(2, 1)] * p[1] + m[(2, 2)] * p[2],
        ];
        box_surface_dist(rp, [10.0, 10.0, 10.0])
    });
    assert!(
        max_dist < 1e-3 * cell_h,
        "tilted_20mm_cube max vertex dist {max_dist:e} >= 1e-3 * cell"
    );
}

#[test]
fn simplex_mesh_untilted_20_5mm_cube() {
    let cube = Tree::x()
        .abs()
        .max(Tree::y().abs())
        .max(Tree::z().abs())
        - 10.25;

    let bbox = world_to_model_from_bbox([-16.0, -16.0, -16.0], [16.0, 16.0, 16.0]);
    let mesh = build_and_extract(cube, 5, bbox);
    let stats = assert_clean_closed_mesh("untilted_20_5mm_cube", &mesh);

    let expected_vol = 20.5f64.powi(3); // 8615.125 mm^3
    let rel_err = (stats.signed_volume - expected_vol).abs() / expected_vol;
    assert!(
        rel_err < 1e-4,
        "untilted_20_5mm_cube volume mismatch: got {}, expected {expected_vol} (rel_err={rel_err:.4e})",
        stats.signed_volume
    );

    let cell_h = 1.0;
    let max_dist = max_vertex_surface_dist(&mesh, |p| {
        box_surface_dist(p, [10.25, 10.25, 10.25])
    });
    assert!(
        max_dist < 1e-3 * cell_h,
        "untilted_20_5mm_cube max vertex dist {max_dist:e} >= 1e-3 * cell"
    );
}

#[test]
fn simplex_mesh_tilted_wedges_60_30_10_5_and_cut() {
    let rot = Rotation3::from_euler_angles(0.22, -0.35, 0.19);
    let bbox = world_to_model_from_bbox([-16.0, -16.0, -16.0], [16.0, 16.0, 16.0]);
    let cell_h = 1.0f64;

    // Sanity-check that `tilted_wedge_surface_dist` computes exact Euclidean
    // distance even outside the 5-degree apex (where halfspace max would
    // underestimate by 1 / sin(2.5 deg) ~= 22.9x).
    let apex_out_local = Vector3::new(6.01f64, 0.0, 0.0);
    let apex_out_world = rot
        .matrix()
        .cast::<f64>()
        .try_inverse()
        .expect("rotation matrix is invertible")
        * apex_out_local;
    let apex_dist = tilted_wedge_surface_dist(
        [apex_out_world.x, apex_out_world.y, apex_out_world.z],
        5.0,
        &rot,
        None,
    );
    assert!(
        (apex_dist - 0.01).abs() < 1e-12,
        "expected exact Euclidean apex dist 0.01, got {apex_dist}"
    );

    let cases: &[(&str, f32, Option<f32>, f64)] = &[
        ("wedge60", 60.0, None, 2e-3),
        ("wedge30", 30.0, None, 3e-3),
        ("wedge10", 10.0, None, 1.5e-2),
        ("wedge05", 5.0, None, 3e-2),
        ("wedge10cut", 10.0, Some(3.0), 5e-3),
    ];

    for &(name, angle_deg, cut_x, vol_tol) in cases {
        let tree = tilted_wedge_tree(angle_deg, &rot, cut_x);
        let mesh = build_and_extract(tree, 5, bbox);
        let stats = assert_clean_closed_mesh(name, &mesh);

        let half_rad = (0.5 * f64::from(angle_deg)).to_radians();
        let l_full = 12.0f64;
        let l_cut = cut_x.map(|cx| 6.0 - f64::from(cx)).unwrap_or(0.0);
        let expected_vol =
            (l_full * l_full - l_cut * l_cut) * half_rad.tan() * 10.0;
        let rel_err = (stats.signed_volume - expected_vol).abs() / expected_vol;
        assert!(
            rel_err < vol_tol,
            "{name}: volume mismatch: got {:.4}, expected {expected_vol:.4} (rel_err={rel_err:.4e} >= {vol_tol:.4e})",
            stats.signed_volume
        );

        let max_dist = max_vertex_surface_dist(&mesh, |p| {
            tilted_wedge_surface_dist(
                p,
                f64::from(angle_deg),
                &rot,
                cut_x.map(f64::from),
            )
        });
        assert!(
            max_dist < 1e-3 * cell_h,
            "{name}: max vertex surface dist {max_dist:e} >= 1e-3 * cell"
        );
    }
}

#[test]
fn simplex_mesh_thin_plate_05mm() {
    // 0.5 mm plate centered at z = 0.43 mm (straddling NO grid plane at depth 5
    // where cell width = 1.0 mm), extents [-8, 8] x [-8, 8] x [0.18, 0.68].
    let plate = ((Tree::z() - 0.43).abs() - 0.25)
        .max(Tree::x().abs() - 8.0)
        .max(Tree::y().abs() - 8.0);
    let bbox = world_to_model_from_bbox([-16.0, -16.0, -16.0], [16.0, 16.0, 16.0]);
    let mesh = build_and_extract(plate, 5, bbox);
    let stats = assert_clean_closed_mesh("plate_05mm", &mesh);

    let expected_vol = 16.0 * 16.0 * 0.5; // 128.0 mm^3
    let rel_err = (stats.signed_volume - expected_vol).abs() / expected_vol;
    // At depth 5 (cell = 1.0 mm = 2x plate thickness), the flat faces are
    // captured to exact thickness while the 64 mm perimeter undergoes a
    // sub-cell 1-vertex rim taper (~3% volume loss vs >80% loss in MDC).
    assert!(
        rel_err < 0.04,
        "plate_05mm depth-5 volume mismatch: got {}, expected {expected_vol} (rel_err={rel_err:.4e})",
        stats.signed_volume
    );

    // At depth 6 (cell = 0.5 mm), perimeter rim error tightens further.
    let mesh_d6 = build_and_extract(
        ((Tree::z() - 0.43).abs() - 0.25)
            .max(Tree::x().abs() - 8.0)
            .max(Tree::y().abs() - 8.0),
        6,
        bbox,
    );
    let stats_d6 = assert_clean_closed_mesh("plate_05mm_d6", &mesh_d6);
    let rel_err_d6 =
        (stats_d6.signed_volume - expected_vol).abs() / expected_vol;
    assert!(
        rel_err_d6 < 1.5e-2,
        "plate_05mm depth-6 volume mismatch: got {}, expected {expected_vol} (rel_err={rel_err_d6:.4e})",
        stats_d6.signed_volume
    );
}

#[test]
fn simplex_mesh_thin_slot_05mm() {
    // Solid 16 mm cube [-8, 8]^3 with a 0.5 mm sub-cell through-slot cut along
    // z in [0.18, 0.68] for x >= -2.0 (carving 10 * 16 * 0.5 = 80 mm^3).
    let block = Tree::x()
        .abs()
        .max(Tree::y().abs())
        .max(Tree::z().abs())
        - 8.0;
    let slot = ((Tree::z() - 0.43).abs() - 0.25).max(-(Tree::x() + 2.0));
    let part = block.max(-slot);

    let bbox = world_to_model_from_bbox([-16.0, -16.0, -16.0], [16.0, 16.0, 16.0]);
    let mesh = build_and_extract(part, 5, bbox);
    let stats = assert_clean_closed_mesh("slot_05mm", &mesh);

    let expected_vol = 16.0 * 16.0 * 16.0 - 10.0 * 16.0 * 0.5; // 4016.0 mm^3
    let rel_err = (stats.signed_volume - expected_vol).abs() / expected_vol;
    assert!(
        rel_err < 5e-3,
        "slot_05mm volume mismatch: got {}, expected {expected_vol} (rel_err={rel_err:.4e})",
        stats.signed_volume
    );
    // Explicitly confirm the 80 mm^3 slot was actually carved out (not lost).
    let carved = 4096.0 - stats.signed_volume;
    let slot_rel_err = (carved - 80.0).abs() / 80.0;
    assert!(
        slot_rel_err < 5e-2,
        "slot_05mm carved slot volume mismatch: carved {carved:.3}, expected 80.0 (err={slot_rel_err:.4e})"
    );
}

#[test]
fn simplex_mesh_thin_needle_02mm() {
    // 0.2 mm diameter needle (r = 0.10 mm) centered at (x = 0.37, y = 0.61),
    // |z| <= 8.0 in [-16, 16]^3 at depth 5 (cell = 1.0 mm: ALL corners outside).
    let dx = Tree::x() - 0.37;
    let dy = Tree::y() - 0.61;
    let cyl = (dx.square() + dy.square()).sqrt() - 0.10;
    let needle = cyl.max(Tree::z().abs() - 8.0);

    let bbox = world_to_model_from_bbox([-16.0, -16.0, -16.0], [16.0, 16.0, 16.0]);
    let mesh = build_and_extract(needle, 5, bbox);
    let stats = assert_clean_closed_mesh("needle_02mm", &mesh);

    let expected_vol = std::f64::consts::PI * 0.10 * 0.10 * 16.0; // ~0.50265 mm^3
    let rel_err = (stats.signed_volume - expected_vol).abs() / expected_vol;
    assert!(
        rel_err < 0.15,
        "needle_02mm volume mismatch: got {:.5}, expected {expected_vol:.5} (rel_err={rel_err:.4e})",
        stats.signed_volume
    );
}

#[test]
fn simplex_mesh_grazing_plane_1e7mm_depth5_and_depth7() {
    let bbox = world_to_model_from_bbox([-16.0, -16.0, -16.0], [16.0, 16.0, 16.0]);
    let expected_vol = 8.0 * 12.0 * 12.0; // 1152.0 mm^3

    // Test all three grid-plane grazing cases at x = 0:
    // - x = -1e-7 (f(0) = +1e-7 > 0): exercises the uniform-depth EMPTY halo
    //   directly across x = 0 during unified ON == IN snapping.
    // - x = +1e-7 (f(0) = -1e-7 < 0): exercises snapping from IN to ON == IN
    //   adjacent to a FILLED neighbor.
    // - x = 0.0 exact (f(0) == 0.0): exact zero on grid vertices.
    for &(label, offset) in &[
        ("neg_1e7", 1e-7f32),
        ("pos_1e7", -1e-7f32),
        ("exact_zero", 0.0f32),
    ] {
        for &depth in &[5u8, 7u8] {
            let name = format!("graze_plane_{label}_d{depth}");
            let cell_h = 32.0 / f64::from(1u32 << depth);
            let box_tree = (Tree::x() + offset)
                .max(-Tree::x() - 8.0)
                .max(Tree::y().abs() - 6.0)
                .max(Tree::z().abs() - 6.0);

            let mesh = build_and_extract(box_tree, depth, bbox);
            let stats = assert_clean_closed_mesh(&name, &mesh);

            // Verify Shewchuk snapping genuinely eliminated 1e-7 slivers
            // rather than leaving microscopic non-zero edges.
            assert!(
                stats.min_edge_len > 1e-2 * cell_h,
                "{name}: min edge length {:e} too small (expected > {:e})",
                stats.min_edge_len,
                1e-2 * cell_h
            );

            let rel_err =
                (stats.signed_volume - expected_vol).abs() / expected_vol;
            assert!(
                rel_err < 1e-3,
                "{name}: volume mismatch: got {}, expected {expected_vol} (rel_err={rel_err:.4e})",
                stats.signed_volume
            );
        }
    }

    // Confirm a non-origin grazing face (1 ULP off x = 4.0) also snaps cleanly.
    let non_origin_graze = (Tree::x() - (4.0 - 5e-7))
        .max(-Tree::x() - 4.0)
        .max(Tree::y().abs() - 6.0)
        .max(Tree::z().abs() - 6.0);
    let no_mesh = build_and_extract(non_origin_graze, 5, bbox);
    let no_stats = assert_clean_closed_mesh("graze_plane_x4_d5", &no_mesh);
    assert!(no_stats.min_edge_len > 1e-2);
    assert!(
        (no_stats.signed_volume - expected_vol).abs() / expected_vol < 1e-3
    );

    // Control check: disabling snapping (snap_alpha = 0.0) on depth-7
    // graze_plane leaves microscopic ~1e-7 slivers, proving the test genuinely
    // exercises Invariant 2 snapping + uniform-depth EMPTY halo.
    let unsnapped_tree = (Tree::x() + 1e-7)
        .max(-Tree::x() - 8.0)
        .max(Tree::y().abs() - 6.0)
        .max(Tree::z().abs() - 6.0);
    let unsnapped_shape = bind_tree(unsnapped_tree);
    let unsnapped_settings = SimplexSettings {
        depth: 7,
        world_to_model: bbox,
        snap_alpha: 0.0,
        ..Default::default()
    };
    let unsnapped_grid =
        SimplexGrid::build(&unsnapped_shape, &unsnapped_settings).unwrap();
    let unsnapped_mesh =
        unsnapped_grid.extract_mesh(&unsnapped_shape, unsnapped_settings.threads);
    let unsnapped_stats = inspect_mesh(&unsnapped_mesh);
    assert!(
        unsnapped_stats.min_edge_len < 1e-5,
        "expected unsnapped depth-7 graze_plane to have ~1e-7 slivers, got min_edge_len={:e}",
        unsnapped_stats.min_edge_len
    );
}

#[test]
fn simplex_mesh_deterministic_st_vs_mt() {
    let rot = Rotation3::from_euler_angles(0.31, -0.52, 0.74);
    let (rx, ry, rz) = rotate_tree_xyz(&rot);
    let shape = bind_tree(rx.abs().max(ry.abs()).max(rz.abs()) - 0.55);

    let st_settings = SimplexSettings {
        depth: 4,
        threads: None,
        ..Default::default()
    };
    let st_grid = SimplexGrid::build(&shape, &st_settings).expect("st build");
    let st_mesh = st_grid.extract_mesh(&shape, st_settings.threads);

    let mt_settings = SimplexSettings {
        depth: 4,
        threads: Some(&ThreadPool::Global),
        ..Default::default()
    };
    let mt_grid = SimplexGrid::build(&shape, &mt_settings).expect("mt build");
    let mt_mesh = mt_grid.extract_mesh(&shape, mt_settings.threads);

    assert_clean_closed_mesh("det_st", &st_mesh);
    assert_eq!(st_mesh.vertices.len(), mt_mesh.vertices.len());
    assert_eq!(st_mesh.triangles.len(), mt_mesh.triangles.len());
    assert_eq!(st_mesh.vertices, mt_mesh.vertices);
    assert_eq!(st_mesh.triangles, mt_mesh.triangles);
}

#[test]
fn simplex_mesh_anisotropic_reflected_empty_solid_and_cancel() {
    let sphere_tree =
        (Tree::x().square() + Tree::y().square() + Tree::z().square()).sqrt()
            - 0.8;
    let sphere = bind_tree(sphere_tree.clone());
    let expected_vol = (4.0 / 3.0) * std::f64::consts::PI * 0.8f64.powi(3);

    // 1. Anisotropic + rotated world_to_model (depth 4: R = 0.8, h_x = 0.3125,
    //    so R / h_x = 2.56; with surface-crossing QEF placing vertices directly
    //    on f = 0, exact inscribed chordal volume defect is ~0.60%).
    let rot = Rotation3::from_euler_angles(0.35, -0.5, 0.25).to_homogeneous();
    let rot_aniso =
        rot * world_to_model_from_bbox([-2.5, -1.5, -1.2], [2.5, 1.5, 1.2]);
    let ra_mesh = build_and_extract(sphere_tree.clone(), 4, rot_aniso);
    let ra_stats = assert_clean_closed_mesh("rotated_aniso_sphere", &ra_mesh);
    assert!(
        (ra_stats.signed_volume - expected_vol).abs() / expected_vol < 7e-3,
        "rotated_aniso_sphere vol {} vs {expected_vol}",
        ra_stats.signed_volume
    );

    // 2. Reflected world_to_model (det < 0): must still have positive signed
    //    volume and outward winding.
    let mut reflected =
        world_to_model_from_bbox([-1.5, -1.5, -1.5], [1.5, 1.5, 1.5]);
    reflected[(0, 0)] = -reflected[(0, 0)];
    let ref_mesh = build_and_extract(sphere_tree, 4, reflected);
    let ref_stats = assert_clean_closed_mesh("reflected_sphere", &ref_mesh);
    assert!(
        (ref_stats.signed_volume - expected_vol).abs() / expected_vol < 5e-3,
        "reflected_sphere vol {} vs {expected_vol}",
        ref_stats.signed_volume
    );

    // 3. Empty and completely solid shapes produce empty meshes.
    let empty = bind_tree(Tree::constant(1.0));
    let empty_grid =
        SimplexGrid::build(&empty, &SimplexSettings::default()).unwrap();
    let empty_mesh = empty_grid.extract_mesh(&empty, None);
    assert!(empty_mesh.vertices.is_empty() && empty_mesh.triangles.is_empty());

    let solid = bind_tree(Tree::constant(-1.0));
    let solid_grid =
        SimplexGrid::build(&solid, &SimplexSettings::default()).unwrap();
    let solid_mesh = solid_grid.extract_mesh(&solid, None);
    assert!(solid_mesh.vertices.is_empty() && solid_mesh.triangles.is_empty());

    // 4. Pre-cancelled extraction returns None.
    let grid = SimplexGrid::build(
        &sphere,
        &SimplexSettings {
            depth: 3,
            ..Default::default()
        },
    )
    .unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    assert!(grid.extract_mesh_cancellable(&sphere, None, &cancel).is_none());
}

#[test]
fn simplex_mesh_sphere_tangent_pinch_rejection_stays_clean() {
    // Sphere of radius 5 centered at (0, 0, 5) tangent to a 16x16x4 slab
    // at z = 0: vertices on z = 0 near the tangency point have f == 0.0 and
    // must be rejected by the local 2-manifold guard without collapsing
    // incident unsnapped edge crossings to identical f32 coordinates.
    let ball = (Tree::x().square()
        + Tree::y().square()
        + (Tree::z() - 5.0).square())
    .sqrt()
        - 5.0;
    let slab = (Tree::x().abs() - 8.0)
        .max(Tree::y().abs() - 8.0)
        .max((Tree::z() + 2.0).abs() - 2.0);
    let shape_tree = ball.min(slab);

    let bbox = world_to_model_from_bbox([-16.0, -16.0, -16.0], [16.0, 16.0, 16.0]);
    let mesh = build_and_extract(shape_tree, 5, bbox);
    let stats = assert_clean_closed_mesh("sphere_tangent", &mesh);

    let expected_vol =
        (4.0 / 3.0) * std::f64::consts::PI * 125.0 + 16.0 * 16.0 * 4.0;
    let rel_err = (stats.signed_volume - expected_vol).abs() / expected_vol;
    assert!(
        rel_err < 1e-2,
        "sphere_tangent volume mismatch: got {}, expected {expected_vol} (rel_err={rel_err:.4e})",
        stats.signed_volume
    );
}

#[test]
fn simplex_mesh_surface_crossing_qef_preserves_concave_sharp_rim() {
    // Concave CSG intersection modeling the conrod pocket corner: a flat-topped
    // plate `z <= 7.0` with a vertical cylindrical pocket `r <= 4.0` cut from
    // the top (`max(blank, -pocket)`). Corner-only QEF drops rim vertices below
    // `z = 7.0` (V-notch); surface-crossing QEF preserves `z = 7.000` cleanly.
    let blank = (Tree::x().abs() - 10.0)
        .max(Tree::y().abs() - 10.0)
        .max((Tree::z() - 3.5).abs() - 3.5); // z in [0.0, 7.0]
    let pocket = ((Tree::x().square() + Tree::y().square()).sqrt() - 4.0)
        .max(-(Tree::z() - 2.0)); // pocket opens upward for z >= 2.0
    let part = blank.max(-pocket);

    let bbox = world_to_model_from_bbox([-16.0, -16.0, -16.0], [16.0, 16.0, 16.0]);
    let mesh = build_and_extract(part, 5, bbox);
    let stats = assert_clean_closed_mesh("concave_pocket_rim", &mesh);

    // Expected volume: 20 * 20 * 7 - pi * 4^2 * 5.
    let expected_vol = 20.0 * 20.0 * 7.0 - std::f64::consts::PI * 16.0 * 5.0;
    let rel_err = (stats.signed_volume - expected_vol).abs() / expected_vol;
    assert!(
        rel_err < 5e-3,
        "concave_pocket_rim volume mismatch: got {}, expected {expected_vol} (rel_err={rel_err:.4e})",
        stats.signed_volume
    );

    // Every upward-facing top-plane triangle (`n.z > 0.9`) near the concave
    // pocket rim (`r in [3.5, 5.0]`, `z > 6.0`) must keep its vertices right on
    // `z = 7.000` (no concave V-notch dipping below `z = 6.95`).
    let mut top_rim_tris = 0usize;
    let mut min_top_z = f64::INFINITY;
    for t in &mesh.triangles {
        let a = mesh.vertices[t.x];
        let b = mesh.vertices[t.y];
        let c = mesh.vertices[t.z];
        let n = (b - a).cross(&(c - a)).normalize();
        let centroid = (a + b + c) / 3.0;
        let r = f64::from(centroid.x).hypot(f64::from(centroid.y));
        if n.z > 0.9 && r >= 3.5 && r <= 5.5 && centroid.z > 6.0 {
            top_rim_tris += 1;
            for v in [a, b, c] {
                min_top_z = min_top_z.min(f64::from(v.z));
            }
        }
    }
    assert!(top_rim_tris > 0, "expected top-plane triangles near pocket rim");
    assert!(
        min_top_z >= 6.98,
        "concave pocket rim dropped to z = {min_top_z:.4} (expected >= 6.98 near z = 7.0)"
    );
}

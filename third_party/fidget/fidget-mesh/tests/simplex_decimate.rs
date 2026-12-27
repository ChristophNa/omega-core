//! Integration tests for `fidget_mesh::simplex::decimate`.

use fidget_core::{context::Tree, vm::VmShape};
use fidget_mesh::{
    Mesh,
    simplex::{
        DEFAULT_DECIMATE_TOLERANCE_FRAC, DecimateSettings, SimplexGrid,
        SimplexSettings, decimate_mesh, decimate_mesh_with_shape,
    },
};
use nalgebra::{Matrix4, Vector3};
use std::collections::HashMap;

fn norm_f32_key(v: Vector3<f32>) -> [u32; 3] {
    let norm = |x: f32| if x == 0.0 { 0.0f32.to_bits() } else { x.to_bits() };
    [norm(v.x), norm(v.y), norm(v.z)]
}

struct MeshTopology {
    open_edges: usize,
    non_manifold_edges: usize,
    flipped_edges: usize,
    collapsed_tris: usize,
    signed_volume: f64,
}

fn inspect_mesh(mesh: &Mesh) -> MeshTopology {
    let mut edges: HashMap<([u32; 3], [u32; 3]), (usize, i32)> = HashMap::new();
    let mut collapsed_tris = 0usize;
    let mut vol6 = 0.0f64;

    for t in &mesh.triangles {
        let a = mesh.vertices[t.x];
        let b = mesh.vertices[t.y];
        let c = mesh.vertices[t.z];
        let ka = norm_f32_key(a);
        let kb = norm_f32_key(b);
        let kc = norm_f32_key(c);

        let ab = b - a;
        let ac = c - a;
        let cross = ab.cross(&ac);
        let n2 = cross.norm_squared();
        if ka == kb || kb == kc || ka == kc || !(n2 > 0.0) || !n2.is_finite() {
            collapsed_tris += 1;
        }

        let keys = [ka, kb, kc];
        for i in 0..3 {
            let mut u = keys[i];
            let mut v = keys[(i + 1) % 3];
            if u == v {
                continue;
            }
            let dir = if v < u {
                std::mem::swap(&mut u, &mut v);
                -1
            } else {
                1
            };
            let e = edges.entry((u, v)).or_insert((0, 0));
            e.0 += 1;
            e.1 += dir;
        }

        let a64 = a.cast::<f64>();
        let b64 = b.cast::<f64>();
        let c64 = c.cast::<f64>();
        vol6 += a64.dot(&b64.cross(&c64));
    }

    let mut open_edges = 0;
    let mut non_manifold_edges = 0;
    let mut flipped_edges = 0;
    for &(uses, net) in edges.values() {
        if uses == 1 {
            open_edges += 1;
        } else if uses != 2 {
            non_manifold_edges += 1;
        } else if net != 0 {
            flipped_edges += 1;
        }
    }

    MeshTopology {
        open_edges,
        non_manifold_edges,
        flipped_edges,
        collapsed_tris,
        signed_volume: vol6 / 6.0,
    }
}

fn world_to_model_box(half: f32) -> Matrix4<f32> {
    Matrix4::new_scaling(half)
}

#[test]
fn decimate_disabled_leaves_raw_mesh_unchanged() {
    let tree = Tree::x().abs().max(Tree::y().abs()).max(Tree::z().abs()) - 0.5;
    let shape = VmShape::from(tree);
    let bound = shape.try_into().expect("no vars");
    let settings = SimplexSettings {
        depth: 4,
        ..Default::default()
    };
    let grid = SimplexGrid::build(&bound, &settings).unwrap();
    let mut mesh = grid.extract_mesh(&bound, settings.threads);
    let raw_tris = mesh.triangles.len();
    let raw_verts = mesh.vertices.len();

    let stats = decimate_mesh(
        &mut mesh,
        &DecimateSettings {
            max_error: 0.0,
            ..Default::default()
        },
    );
    assert_eq!(stats.tris_before, raw_tris);
    assert_eq!(stats.tris_after, raw_tris);
    assert_eq!(stats.collapses, 0);
    assert_eq!(mesh.triangles.len(), raw_tris);
    assert_eq!(mesh.vertices.len(), raw_verts);
}

#[test]
fn decimate_preserves_minimal_tetrahedron() {
    let mut mesh = Mesh {
        vertices: vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 1.0, 0.0),
            Vector3::new(0.0, 0.0, 1.0),
        ],
        triangles: vec![
            Vector3::new(0, 2, 1),
            Vector3::new(0, 1, 3),
            Vector3::new(1, 2, 3),
            Vector3::new(2, 0, 3),
        ],
    };
    let stats = decimate_mesh(
        &mut mesh,
        &DecimateSettings {
            max_error: 100.0,
            ..Default::default()
        },
    );
    assert_eq!(stats.tris_after, 4);
    assert_eq!(stats.collapses, 0);
    let topo = inspect_mesh(&mesh);
    assert_eq!(topo.open_edges, 0);
    assert_eq!(topo.non_manifold_edges, 0);
    assert_eq!(topo.flipped_edges, 0);
    assert_eq!(topo.collapsed_tris, 0);
}

#[test]
fn decimate_axis_aligned_cube_collapses_to_12_triangles() {
    let tree = Tree::x().abs().max(Tree::y().abs()).max(Tree::z().abs()) - 10.25;
    let shape = VmShape::from(tree);
    let bound = shape.try_into().expect("no vars");
    let settings = SimplexSettings {
        depth: 5,
        world_to_model: world_to_model_box(16.0),
        ..Default::default()
    };
    let grid = SimplexGrid::build(&bound, &settings).unwrap();
    let max_error = DEFAULT_DECIMATE_TOLERANCE_FRAC * grid.mean_cell_extent();
    let mut mesh = grid.extract_mesh(&bound, settings.threads);
    let raw_tris = mesh.triangles.len();
    assert!(raw_tris > 10_000, "expected dense raw cube mesh, got {raw_tris}");

    let stats = decimate_mesh(
        &mut mesh,
        &DecimateSettings {
            max_error,
            ..Default::default()
        },
    );
    assert_eq!(stats.tris_after, 12, "expected exact 12-triangle cube");
    let topo = inspect_mesh(&mesh);
    assert_eq!(topo.open_edges, 0);
    assert_eq!(topo.non_manifold_edges, 0);
    assert_eq!(topo.flipped_edges, 0);
    assert_eq!(topo.collapsed_tris, 0);
    let expected_vol = 20.5f64.powi(3);
    let rel_err = (topo.signed_volume - expected_vol).abs() / expected_vol;
    assert!(rel_err < 1e-4, "cube volume rel_err={rel_err}");
}

#[test]
fn decimate_cylinder_reduces_massively_and_stays_clean() {
    let r = (Tree::x().square() + Tree::y().square()).sqrt() - 5.0;
    let z = Tree::z().abs() - 3.0;
    let tree = r.max(z);
    let shape = VmShape::from(tree);
    let bound = shape.try_into().expect("no vars");
    let settings = SimplexSettings {
        depth: 5,
        world_to_model: world_to_model_box(8.0),
        ..Default::default()
    };
    let grid = SimplexGrid::build(&bound, &settings).unwrap();
    let max_error = DEFAULT_DECIMATE_TOLERANCE_FRAC * grid.mean_cell_extent();
    let mut mesh = grid.extract_mesh(&bound, settings.threads);
    let raw_tris = mesh.triangles.len();

    let stats = decimate_mesh(
        &mut mesh,
        &DecimateSettings {
            max_error,
            ..Default::default()
        },
    );
    assert!(
        stats.tris_after * 10 < raw_tris,
        "expected >10x reduction on cylinder: {} -> {}",
        raw_tris,
        stats.tris_after
    );
    let topo = inspect_mesh(&mesh);
    assert_eq!(topo.open_edges, 0);
    assert_eq!(topo.non_manifold_edges, 0);
    assert_eq!(topo.flipped_edges, 0);
    assert_eq!(topo.collapsed_tris, 0);
    let expected_vol = std::f64::consts::PI * 25.0 * 6.0;
    let rel_err = (topo.signed_volume - expected_vol).abs() / expected_vol;
    assert!(rel_err < 1e-2, "cylinder volume rel_err={rel_err}");
}

#[test]
fn decimate_clipped_open_mesh_preserves_boundary() {
    // Half-space z <= 0 clipped by [-1, 1]^3 produces an open planar sheet.
    let tree = Tree::z();
    let shape = VmShape::from(tree);
    let bound = shape.try_into().expect("no vars");
    let settings = SimplexSettings {
        depth: 4,
        ..Default::default()
    };
    let grid = SimplexGrid::build(&bound, &settings).unwrap();
    let max_error = DEFAULT_DECIMATE_TOLERANCE_FRAC * grid.mean_cell_extent();
    let mut mesh = grid.extract_mesh(&bound, settings.threads);
    let raw_topo = inspect_mesh(&mesh);
    assert!(raw_topo.open_edges > 0, "clipped plane must have open boundary edges");

    let stats = decimate_mesh(
        &mut mesh,
        &DecimateSettings {
            max_error,
            ..Default::default()
        },
    );
    assert!(stats.tris_after < stats.tris_before);
    let topo = inspect_mesh(&mesh);
    assert_eq!(topo.non_manifold_edges, 0);
    assert_eq!(topo.flipped_edges, 0);
    assert_eq!(topo.collapsed_tris, 0);
    // Boundary edges are pinned so the exact open boundary edge count is preserved.
    assert_eq!(topo.open_edges, raw_topo.open_edges);
}

struct MeshQualityStats {
    min_q: f64,
    median_q: f64,
    frac_lt_020: f64,
    max_valence: usize,
}

fn mesh_fe_quality(mesh: &Mesh) -> MeshQualityStats {
    const TWO_SQRT3: f64 = 3.464_101_615_137_754_4;
    let mut quals = Vec::with_capacity(mesh.triangles.len());
    let mut valence = vec![0usize; mesh.vertices.len()];
    for t in &mesh.triangles {
        valence[t.x] += 1;
        valence[t.y] += 1;
        valence[t.z] += 1;
        let a = mesh.vertices[t.x].cast::<f64>();
        let b = mesh.vertices[t.y].cast::<f64>();
        let c = mesh.vertices[t.z].cast::<f64>();
        let ab = b - a;
        let ac = c - a;
        let bc = c - b;
        let norm = ab.cross(&ac).norm();
        let sum_l2 = ab.norm_squared() + ac.norm_squared() + bc.norm_squared();
        let q = if sum_l2 > 0.0 {
            (TWO_SQRT3 * norm / sum_l2).min(1.0)
        } else {
            0.0
        };
        quals.push(q);
    }
    quals.sort_by(|a, b| a.total_cmp(b));
    let n = quals.len();
    let lt_020 = quals.iter().filter(|&&q| q < 0.20).count();
    MeshQualityStats {
        min_q: quals.first().copied().unwrap_or(0.0),
        median_q: quals.get(n / 2).copied().unwrap_or(0.0),
        frac_lt_020: if n > 0 { lt_020 as f64 / n as f64 } else { 0.0 },
        max_valence: valence.into_iter().max().unwrap_or(0),
    }
}

#[test]
fn decimate_with_shape_flips_curved_fin_and_preserves_thin_plate() {
    // 1. Curved cylinder decimated via `decimate_mesh_with_shape`: verifies
    //    `grad_f`-guided edge flips fire, FE triangle quality and vertex
    //    valence stay high (catching regressions in `QUALITY_PENALTY_THR` or
    //    `DEFAULT_MIN_TRIANGLE_QUALITY`), and topology + volume remain exact.
    let cyl = ((Tree::x().square() + Tree::y().square()).sqrt() - 5.0)
        .max(Tree::z().abs() - 3.0);
    let shape = VmShape::from(cyl);
    let bound = shape.try_into().expect("no vars");
    let settings = SimplexSettings {
        depth: 5,
        world_to_model: world_to_model_box(8.0),
        ..Default::default()
    };
    let grid = SimplexGrid::build(&bound, &settings).unwrap();
    let max_error = DEFAULT_DECIMATE_TOLERANCE_FRAC * grid.mean_cell_extent();
    let mut mesh = grid.extract_mesh(&bound, settings.threads);
    let raw_tris = mesh.triangles.len();

    let stats = decimate_mesh_with_shape(
        &mut mesh,
        &bound,
        &DecimateSettings {
            max_error,
            ..Default::default()
        },
        settings.threads,
    );
    assert!(stats.tris_after * 8 < raw_tris);
    assert!(
        stats.flips > 0,
        "expected grad_f-guided edge flips on curved cylinder"
    );
    let topo = inspect_mesh(&mesh);
    assert_eq!(topo.open_edges, 0);
    assert_eq!(topo.non_manifold_edges, 0);
    assert_eq!(topo.flipped_edges, 0);
    assert_eq!(topo.collapsed_tris, 0);
    let expected_vol = std::f64::consts::PI * 25.0 * 6.0;
    let rel_err = (topo.signed_volume - expected_vol).abs() / expected_vol;
    assert!(rel_err < 1e-2, "cylinder volume rel_err={rel_err}");

    let cyl_q = mesh_fe_quality(&mesh);
    assert!(
        cyl_q.median_q >= 0.40,
        "expected cylinder median FE quality >= 0.40, got {:.4}",
        cyl_q.median_q
    );
    assert!(
        cyl_q.frac_lt_020 <= 0.12,
        "expected <= 12% skinny triangles (q < 0.20) on cylinder, got {:.2}%",
        100.0 * cyl_q.frac_lt_020
    );
    assert!(
        cyl_q.max_valence <= 16,
        "expected cylinder max vertex valence <= 16, got {}",
        cyl_q.max_valence
    );

    // 2. Sub-cell thin plate (`plate05`): edge flips and QEM must NOT shave
    //    perimeter bevels into flat faces (volume must remain accurate to 128),
    //    and the 0.20 quality floor must prevent skinny needle strips along the
    //    thin side walls.
    let plate = ((Tree::z() - 0.43).abs() - 0.25)
        .max(Tree::x().abs() - 8.0)
        .max(Tree::y().abs() - 8.0);
    let p_shape = VmShape::from(plate);
    let p_bound = p_shape.try_into().expect("no vars");
    let p_settings = SimplexSettings {
        depth: 5,
        world_to_model: world_to_model_box(16.0),
        ..Default::default()
    };
    let p_grid = SimplexGrid::build(&p_bound, &p_settings).unwrap();
    let p_max_err = DEFAULT_DECIMATE_TOLERANCE_FRAC * p_grid.mean_cell_extent();
    let mut p_mesh = p_grid.extract_mesh(&p_bound, p_settings.threads);
    let raw_plate_vol = inspect_mesh(&p_mesh).signed_volume;

    let _p_stats = decimate_mesh_with_shape(
        &mut p_mesh,
        &p_bound,
        &DecimateSettings {
            max_error: p_max_err,
            ..Default::default()
        },
        p_settings.threads,
    );
    let p_topo = inspect_mesh(&p_mesh);
    assert_eq!(p_topo.open_edges, 0);
    assert_eq!(p_topo.non_manifold_edges, 0);
    assert_eq!(p_topo.flipped_edges, 0);
    assert_eq!(p_topo.collapsed_tris, 0);
    assert!(
        (p_topo.signed_volume - 128.0).abs() / 128.0 < 0.05,
        "plate05 volume drifted: got {:.3} (raw {:.3}, expected 128.0)",
        p_topo.signed_volume,
        raw_plate_vol
    );
    assert!(
        (p_topo.signed_volume - raw_plate_vol).abs() / raw_plate_vol < 1e-2,
        "edge flips / QEM shaved plate05: raw {:.3} -> dec {:.3}",
        raw_plate_vol,
        p_topo.signed_volume
    );
    let plate_q = mesh_fe_quality(&p_mesh);
    assert!(
        plate_q.min_q >= 0.20 && plate_q.frac_lt_020 == 0.0,
        "expected plate05 quality floor >= 0.20 (0% skinny tris), got min_q={:.4}, lt020={:.2}%",
        plate_q.min_q,
        100.0 * plate_q.frac_lt_020
    );
}

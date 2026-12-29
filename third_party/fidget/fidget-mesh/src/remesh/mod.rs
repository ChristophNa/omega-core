//! Crossing-guarded, feature-preserving Planar-Quadric QEM and Botsch & Kobbelt
//! (2004) Isotropic Explicit Remeshing (Stage 3 of `doc/meshing/DESIGN.md`).
//!
//! Operates on any watertight, 2-manifold, crossing-free [`Mesh`] paired with
//! its analytical implicit field [`BoundShape`] (`f(x), ∇f(x)`) to produce
//! homogeneous FEA-grade surface triangulations while strictly preserving:
//! - Watertightness (`0` open edges) and 2-manifoldness (`0` non-manifold or
//!   flipped edges)
//! - Non-degeneracy (`0` `f32`-collapsed triangles)
//! - `0` exact Shewchuk `orient3d` triangle-triangle self-intersections
//! - Razor-sharp CAD creases via crease locking and analytical 2-plane
//!   sharp-edge Newton projection
//! - Smooth fillets via analytical `f(x) = 0` Newton projection and optional
//!   curvature-adaptive sizing `L(x) ∈ [L_min, L_max]`
//!
//! ## Pipeline
//!
//! - **Stage 3a (`qem`)**: Planar-quadric QEM pre-pass that cleans up
//!   ultra-short edges and redundant flat-face triangulation with topology,
//!   normal, quality-threshold, crease-lock, and exact crossing guards.
//! - **Stage 3b (`isotropic`)**: `remesh_iterations` passes of Botsch & Kobbelt
//!   4-op isotropic remeshing (Split `> 4/3 L`, Collapse `< 4/5 L`, Flip toward
//!   valence 6, Tangential Smooth with implicit `f(x) = 0` and 2-plane crease
//!   projection).
//!
//! When `remesh_iterations == 0` and `qem_prepass == false`, the input [`Mesh`]
//! is returned verbatim.
//!
//! ## References
//!
//! - Mario Botsch and Leif Kobbelt, *"A Remeshing Approach to Multiresolution
//!   Modeling"*, Symposium on Geometry Processing (SGP 2004), pp. 185–192.
//! - Michael Garland and Paul S. Heckbert, *"Surface Simplification Using
//!   Quadric Error Metrics"*, ACM SIGGRAPH 1997, pp. 209–216.
//! - Jonathan Richard Shewchuk, *"Adaptive Precision Floating-Point Arithmetic
//!   and Fast Robust Geometric Predicates"*, Discrete & Computational
//!   Geometry, 18(3):305–363, 1997.

mod field;
mod heal;
mod isotropic;
mod mesh_state;
mod qem;

use crate::Mesh;
use fidget_core::{
    eval::Function,
    render::{CancelToken, RenderHints},
    shape::BoundShape,
};

/// Default sharp crease dihedral threshold in degrees (`30°`).
pub const DEFAULT_CREASE_ANGLE_DEG: f64 = 30.0;

/// Default normalized triangle quality threshold for the Stage 3a QEM pre-pass
/// (`0.3`, matching PyMeshLab's `qualitythr = 0.3` where equilateral = `1.0`).
pub const DEFAULT_QEM_QUALITY_THRESHOLD: f64 = 0.3;

/// Default planar-quadric edge-length regularization weight for Stage 3a QEM.
pub const DEFAULT_QEM_PLANAR_WEIGHT: f64 = 1e-3;

/// Default number of Botsch & Kobbelt isotropic remeshing iterations in Stage 3b.
pub const DEFAULT_REMESH_ITERATIONS: usize = 5;

/// Default minimum cosine of face normal rotation (`cos(60°) = 0.5`).
pub const DEFAULT_MIN_NORMAL_COS: f64 = 0.5;

/// Configuration for Stage 3 crossing-guarded, feature-preserving QEM and
/// Botsch & Kobbelt isotropic remeshing ([`remesh_mesh`]).
#[derive(Clone)]
pub struct RemeshSettings {
    /// Enable the Stage 3a planar-quadric QEM pre-pass before isotropic
    /// remeshing (default `true`).
    pub qem_prepass: bool,

    /// Optional target face count for Stage 3a QEM. When `None` (default),
    /// QEM cleans up ultra-short edges and redundant coplanar triangulation up
    /// to [`qem_max_error`](Self::qem_max_error) without over-coarsening past
    /// Stage 3b's target edge length.
    pub qem_target_faces: Option<usize>,

    /// Maximum geometric RMS plane error (world units) allowed during Stage 3a
    /// QEM. When `<= 0.0` (default), automatically derived as `0.25 * max_surf_dist`.
    pub qem_max_error: f64,

    /// Minimum normalized triangle quality (`4*sqrt(3)*Area / sum(l_i^2)`)
    /// protected from degradation during Stage 3a QEM
    /// (default [`DEFAULT_QEM_QUALITY_THRESHOLD`] = `0.3`).
    pub qem_quality_threshold: f64,

    /// Planar-quadric regularization weight prioritizing short coplanar edges
    /// over large flat faces during Stage 3a QEM
    /// (default [`DEFAULT_QEM_PLANAR_WEIGHT`] = `1e-3`).
    pub qem_planar_weight: f64,

    /// Number of Stage 3b Botsch & Kobbelt isotropic remeshing iterations.
    /// Setting `0` cleanly bypasses Stage 3b (default [`DEFAULT_REMESH_ITERATIONS`] = `5`).
    pub remesh_iterations: usize,

    /// Target edge length `L` in world units. When `<= 0.0` (default),
    /// automatically derived from the input mesh's median edge length.
    pub target_edge_length: f64,

    /// Enable curvature-adaptive target edge length `L(x) ∈ [min_edge_length, max_edge_length]`
    /// with Lipschitz grading (default `false` for uniform `L`).
    pub adaptive: bool,

    /// Lower bound `L_min` for curvature-adaptive sizing. When `<= 0.0`
    /// (default), automatically derived as `0.35 * target_edge_length`.
    pub min_edge_length: f64,

    /// Upper bound `L_max` for curvature-adaptive sizing. When `<= 0.0`
    /// (default), automatically derived as `2.0 * target_edge_length`.
    pub max_edge_length: f64,

    /// Maximum allowed surface deviation / Newton projection distance in world
    /// units. When `<= 0.0` (default), automatically derived as
    /// `0.15 * target_edge_length`.
    pub max_surf_dist: f64,

    /// Dihedral angle threshold in degrees above which edges are locked as
    /// sharp CAD creases (default [`DEFAULT_CREASE_ANGLE_DEG`] = `30.0`).
    pub crease_angle_deg: f64,

    /// Minimum allowed `dot(n_old, n_new)` on surviving/modified triangles
    /// (default [`DEFAULT_MIN_NORMAL_COS`] = `0.5`).
    pub min_normal_cos: f64,

    /// Cancellation token checked periodically across remeshing passes.
    pub cancel: CancelToken,
}

impl Default for RemeshSettings {
    fn default() -> Self {
        Self {
            qem_prepass: true,
            qem_target_faces: None,
            qem_max_error: 0.0,
            qem_quality_threshold: DEFAULT_QEM_QUALITY_THRESHOLD,
            qem_planar_weight: DEFAULT_QEM_PLANAR_WEIGHT,
            remesh_iterations: DEFAULT_REMESH_ITERATIONS,
            target_edge_length: 0.0,
            adaptive: false,
            min_edge_length: 0.0,
            max_edge_length: 0.0,
            max_surf_dist: 0.0,
            crease_angle_deg: DEFAULT_CREASE_ANGLE_DEG,
            min_normal_cos: DEFAULT_MIN_NORMAL_COS,
            cancel: CancelToken::new(),
        }
    }
}

/// Summary statistics returned alongside the remeshed surface by
/// [`remesh_mesh_with_stats`].
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct RemeshStats {
    /// Triangle count before Stage 3 remeshing.
    pub tris_before: usize,
    /// Triangle count after Stage 3 remeshing.
    pub tris_after: usize,
    /// Accepted collapses in Stage 3a QEM pre-pass.
    pub qem_collapses: usize,
    /// Accepted edge splits in Stage 3b isotropic remeshing.
    pub splits: usize,
    /// Accepted short-edge collapses in Stage 3b isotropic remeshing.
    pub collapses: usize,
    /// Accepted edge flips in Stage 3b isotropic remeshing.
    pub flips: usize,
    /// Accepted vertex relocations during Stage 3b tangential smoothing.
    pub smoothed_verts: usize,
    /// Number of locked sharp crease edges remaining in the output mesh.
    pub crease_edges: usize,
    /// Number of Stage 3b Botsch & Kobbelt iterations executed.
    pub iterations_run: usize,
}

/// Remeshes a watertight, 2-manifold, crossing-free [`Mesh`] against its
/// analytical implicit surface `bound` using Stage 3a (planar-quadric QEM)
/// followed by Stage 3b (Botsch & Kobbelt isotropic remeshing).
///
/// Returns `None` if cancelled via `settings.cancel`. When
/// `!settings.qem_prepass && settings.remesh_iterations == 0`, returns an exact
/// verbatim clone of `mesh`.
pub fn remesh_mesh<F: Function + RenderHints + Clone>(
    mesh: &Mesh,
    bound: &BoundShape<F, f32>,
    settings: &RemeshSettings,
) -> Option<Mesh> {
    remesh_mesh_with_stats(mesh, bound, settings).map(|(m, _)| m)
}

/// Like [`remesh_mesh`], also returning [`RemeshStats`].
pub fn remesh_mesh_with_stats<F: Function + RenderHints + Clone>(
    mesh: &Mesh,
    bound: &BoundShape<F, f32>,
    settings: &RemeshSettings,
) -> Option<(Mesh, RemeshStats)> {
    if settings.cancel.is_cancelled() {
        return None;
    }
    let tris_before = mesh.triangles.len();

    // Exact bypass guarantee: when both Stage 3a and Stage 3b are disabled,
    // return Stage 1+2 output verbatim without touching a single coordinate.
    if (!settings.qem_prepass && settings.remesh_iterations == 0)
        || mesh.triangles.is_empty()
    {
        let out = Mesh {
            vertices: mesh.vertices.clone(),
            triangles: mesh.triangles.clone(),
        };
        let stats = RemeshStats {
            tris_before,
            tris_after: tris_before,
            ..Default::default()
        };
        return Some((out, stats));
    }

    let mut oracle = field::ImplicitOracle::new(bound);
    let mut state =
        mesh_state::RemeshState::new(mesh, &mut oracle, settings.crease_angle_deg);

    let median_l = state.median_edge_length();
    let target_l = if settings.target_edge_length > 0.0 {
        settings.target_edge_length
    } else {
        median_l
    };

    // Pre-pass: heal residual off-plane bevel notches, chamfered 3-plane
    // corners, and acute knife-edge sawtooths before locking creases and
    // running QEM / isotropic remeshing.
    let _healed = heal::heal_sharp_features(
        &mut state,
        &mut oracle,
        settings,
        target_l,
        6,
        true,
    )?;

    let l_min = if settings.min_edge_length > 0.0 {
        settings.min_edge_length
    } else {
        0.35 * target_l
    };
    let l_max = if settings.max_edge_length > 0.0 {
        settings.max_edge_length.max(l_min)
    } else {
        (2.0 * target_l).max(l_min)
    };
    let max_surf_dist = if settings.max_surf_dist > 0.0 {
        settings.max_surf_dist
    } else {
        0.15 * target_l
    };
    let qem_max_error = if settings.qem_max_error > 0.0 {
        settings.qem_max_error
    } else {
        0.25 * max_surf_dist
    };

    // Stage 3a: Planar-quadric QEM pre-pass.
    let qem_collapses = if settings.qem_prepass {
        // When Stage 3b will follow without an explicit face-count target,
        // avoid coarsening flat faces past Stage 3b's split threshold.
        let max_edge_cap = if settings.remesh_iterations > 0
            && settings.qem_target_faces.is_none()
        {
            let upper = if settings.adaptive { l_max } else { target_l };
            (4.0 / 3.0) * upper
        } else {
            0.0
        };
        qem::run_qem_prepass(
            &mut state,
            &mut oracle,
            settings,
            qem_max_error,
            max_surf_dist,
            max_edge_cap,
            target_l,
        )?
    } else {
        0
    };

    if settings.cancel.is_cancelled() {
        return None;
    }

    // Post-QEM healing pass: once QEM has coarsened dense Stage 2 split-cell
    // bands along acute knife-edges down to 1-2 rings, a lightweight healing
    // sweep snaps any residual off-plane bevel triangles onto the exact
    // 2-plane/3-plane intersections before Stage 3b isotropic remeshing.
    // Creases are only re-detected when healing actually edited the mesh.
    if qem_collapses > 0 && settings.remesh_iterations > 0 {
        let _post_healed = heal::heal_sharp_features(
            &mut state,
            &mut oracle,
            settings,
            target_l,
            4,
            true,
        )?;
    }

    // Stage 3b: Botsch & Kobbelt 4-op isotropic remeshing.
    let iso = isotropic::run_isotropic_remesh(
        &mut state,
        &mut oracle,
        settings,
        target_l,
        l_min,
        l_max,
        max_surf_dist,
    )?;

    let out = state.compact();
    let stats = RemeshStats {
        tris_before,
        tris_after: out.triangles.len(),
        qem_collapses,
        splits: iso.splits,
        collapses: iso.collapses,
        flips: iso.flips,
        smoothed_verts: iso.smoothed_verts,
        crease_edges: state.crease_edges.len(),
        iterations_run: iso.iterations_run,
    };

    Some((out, stats))
}

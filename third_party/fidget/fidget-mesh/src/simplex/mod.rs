//! Quality-Guarded Simplex Mesher (bounded QEF, uniform-depth halo octree,
//! 48-tet marching, unified `ON ≡ IN` snapping, and crossing-guarded QEM
//! decimation).
//!
//! This module adapts Matt Keeter's simplex meshing algorithm from `libfive`
//! and SIGGRAPH 2020 (4D distance-field QEF placement on octree edges, faces,
//! and cells with 48-tetrahedron cell decomposition) and augments it with
//! strictly interior QEF bounds, Labelle & Shewchuk near-vertex snapping, and
//! exact-predicate crossing-guarded post-meshing decimation:
//!
//! - [`qef`]: 4D distance-field bounded QEF solver in `f64` enforcing
//!   Invariant 1 (safe interior margin `mu`).
//! - [`tree`]: Parallel uniform-depth octree with integer-keyed shared
//!   scaffold vertices and a uniform-depth 1-cell `EMPTY` halo around
//!   `AMBIGUOUS` cells.
//! - [`SimplexGrid::extract_mesh`]: 48-tetrahedron Marching Tetrahedra
//!   extraction with exact `f64` edge root-finding and Invariant 2 unified
//!   `ON ≡ IN` near-vertex surface snapping.
//! - [`decimate`]: Two-stage topology-, normal-, quality-, and exact
//!   3D crossing-guarded Garland–Heckbert QEM edge-collapse decimation.
//!
//! ## References
//!
//! - Matthew J. Keeter, *"Massively Parallel Rendering of Complex Closed-Form
//!   Implicit Surfaces"*, ACM Transactions on Graphics (SIGGRAPH 2020),
//!   39(4), Article 141, 2020 (and the `libfive` simplex mesher).
//! - François Labelle and Jonathan Richard Shewchuk, *"Isosurface Stuffing:
//!   Fast Tetrahedral Meshes with Good Dihedral Angles"*, ACM Transactions on
//!   Graphics (SIGGRAPH 2007), 26(3), Article 57, 2007.
//! - Jonathan Richard Shewchuk, *"Adaptive Precision Floating-Point Arithmetic
//!   and Fast Robust Geometric Predicates"*, Discrete & Computational
//!   Geometry, 18(3):305–363, 1997.
//! - Michael Garland and Paul S. Heckbert, *"Surface Simplification Using
//!   Quadric Error Metrics"*, Proceedings of SIGGRAPH 1997, pp. 209–216, 1997.

pub mod decimate;
mod mesher;
pub mod qef;
pub mod tree;

pub use decimate::{
    DEFAULT_DECIMATE_TOLERANCE_FRAC, DEFAULT_MIN_NORMAL_COS,
    DEFAULT_MIN_TRIANGLE_QUALITY, DecimateSettings, DecimateStats,
    decimate_mesh, decimate_mesh_with_shape,
};
pub use qef::{QefSolution, SimplexQef};
pub use tree::{
    CellKind, DEFAULT_MARGIN_MU, DEFAULT_SNAP_ALPHA, MAX_SIMPLEX_DEPTH,
    SimplexCell, SimplexGrid, SimplexSettings, SimplexVertex, VertexKey,
};


//! Quality-Guarded Simplex Mesher (bounded QEF, uniform-depth halo octree,
//! 48-tet marching, and unified `ON ≡ IN` Shewchuk snapping).
//!
//! This module implements the Quality-Guarded Simplex Mesher:
//! - [`qef`]: 4D distance-field bounded QEF solver in `f64` enforcing
//!   Invariant 1 (safe interior margin `mu`).
//! - [`tree`]: Parallel uniform-depth octree with integer-keyed shared
//!   scaffold vertices and a uniform-depth 1-cell `EMPTY` halo around
//!   `AMBIGUOUS` cells.
//! - [`SimplexGrid::extract_mesh`]: 48-tetrahedron Marching Tetrahedra
//!   extraction with exact `f64` edge root-finding and Invariant 2 unified
//!   `ON ≡ IN` near-vertex surface snapping.

pub mod decimate;
mod mesher;
pub mod qef;
pub mod tree;

pub use decimate::{
    DEFAULT_DECIMATE_TOLERANCE_FRAC, DEFAULT_MIN_NORMAL_COS,
    DEFAULT_MIN_TRIANGLE_QUALITY, DecimateSettings, DecimateStats,
    decimate_mesh,
};
pub use qef::{QefSolution, SimplexQef};
pub use tree::{
    CellKind, DEFAULT_MARGIN_MU, DEFAULT_SNAP_ALPHA, MAX_SIMPLEX_DEPTH,
    SimplexCell, SimplexGrid, SimplexSettings, SimplexVertex, VertexKey,
};


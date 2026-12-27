//! Quality-Guarded Simplex Mesher primitives (bounded QEF and uniform-depth
//! halo octree).
//!
//! This module implements the first building block of the Quality-Guarded
//! Simplex Mesher:
//! - [`qef`]: 4D distance-field bounded QEF solver in `f64` enforcing
//!   Invariant 1 (safe interior margin `mu`).
//! - [`tree`]: Parallel uniform-depth octree with integer-keyed shared
//!   scaffold vertices and a uniform-depth 1-cell `EMPTY` halo around
//!   `AMBIGUOUS` cells.

pub mod qef;
pub mod tree;

pub use qef::{QefSolution, SimplexQef};
pub use tree::{
    CellKind, DEFAULT_MARGIN_MU, DEFAULT_SNAP_ALPHA, MAX_SIMPLEX_DEPTH,
    SimplexCell, SimplexGrid, SimplexSettings, SimplexVertex, VertexKey,
};


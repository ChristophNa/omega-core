//! Octree construction and meshing
//!
//! This crate provides three implicit-surface meshers over any
//! [`Shape`](fidget_core::shape::Shape):
//!
//! - [`Octree`]: [Manifold Dual Contouring](https://people.engr.tamu.edu/schaefer/research/dualsimp_tvcg.pdf)
//!   (Schaefer, Ju & Warren, 2007) — fast, manifold, watertight, and preserves
//!   sharp features, though meshes may self-intersect on thin or grazing
//!   features.
//! - [`certified_mdc`]: Adaptive Isotropic 2:1 Balanced Manifold Dual
//!   Contouring paired with Ju & Udeshi (2006) cell-contained splitting and
//!   exact Shewchuk `orient3d` visibility-kernel vertex pullback — keeps crisp
//!   CAD creases and smooth fillets while guaranteeing watertight, 2-manifold,
//!   non-degenerate, self-intersection-free output.
//! - [`remesh`]: Crossing-guarded, feature-preserving Planar-Quadric QEM
//!   pre-pass and Botsch & Kobbelt (2004) 4-op isotropic explicit remeshing
//!   with crease locking and analytical `f(x) = 0` / 2-plane sharp-edge
//!   projection for homogeneous FEA-grade triangles.
//! - [`simplex`]: the Quality-Guarded Simplex Mesher, building on Matt
//!   Keeter's SIGGRAPH 2020 paper (*Massively Parallel Rendering of Complex
//!   Closed-Form Implicit Surfaces*, ACM Trans. Graph. 39(4), 2020) and
//!   `libfive` simplex meshing, combined with Labelle & Shewchuk's
//!   *Isosurface Stuffing* (SIGGRAPH 2007) near-vertex snapping and
//!   crossing-guarded QEM decimation for watertight, self-intersection-free
//!   meshes.
//!
//! The resulting [`Mesh`] objects can be written out as STL files.
//!
//! Here's a full example, meshing a sphere:
//!
//! ```
//! use fidget_core::{
//!     context::Tree,
//!     vm::VmShape
//! };
//! use fidget_mesh::{Octree, Settings};
//!
//! let radius_squared = Tree::x().square()
//!     + Tree::y().square()
//!     + Tree::z().square();
//! let tree: Tree = radius_squared.sqrt() - 0.6;
//! let shape = VmShape::from(tree);
//! let bound_shape = shape.try_into().expect("no extra vars");
//! let settings = Settings {
//!     depth: 4,
//!     ..Default::default()
//! };
//! let o = Octree::build(&bound_shape, &settings).unwrap();
//! let mesh = o.walk_dual();
//!
//! // Open a file to write, e.g.
//! // let mut f = std::fs::File::create("out.stl")?;
//! # let mut f = vec![];
//! mesh.write_stl(&mut f)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
#![warn(missing_docs)]

mod builder;
pub(crate) mod bvh;
mod cell;
pub mod certified_mdc;
mod codegen;
mod dc;
mod frame;
mod octree;
mod output;
pub(crate) mod predicates;
mod qef;
pub mod remesh;
pub mod simplex;

use fidget_core::render::{CancelToken, ThreadPool};

#[doc(hidden)]
pub mod types;

// Re-export the main Octree type as public
pub use octree::Octree;

////////////////////////////////////////////////////////////////////////////////

/// An indexed 3D mesh
#[derive(Default, Debug)]
pub struct Mesh {
    /// Triangles, as indexes into [`self.vertices`](Self::vertices)
    pub triangles: Vec<nalgebra::Vector3<usize>>,
    /// Vertex positions
    pub vertices: Vec<nalgebra::Vector3<f32>>,
}

impl Mesh {
    /// Builds a new mesh
    pub fn new() -> Self {
        Self::default()
    }
}

/// Optional progress sink the octree builder pings as parallel subtree
/// tasks complete. Callers wire this through to whatever UI / IPC
/// pipeline drives a progress bar; the default `None` keeps the old
/// behavior. The callback is invoked from rayon worker threads, so it
/// must be `Send + Sync` and is expected to be cheap (an atomic write,
/// or a non-blocking IPC dispatch).
///
/// `completed` is the number of subtree tasks done; `total` is the
/// total task count for the build (so callers can render a per-mille
/// or fractional progress bar without pre-knowing the depth).
pub type ProgressSink =
    std::sync::Arc<dyn Fn(u32, u32) + Send + Sync>;

/// Settings when building an octree and mesh
pub struct Settings<'a> {
    /// Depth to recurse in the octree
    pub depth: u8,

    /// Viewport to provide a world-to-model transform
    pub world_to_model: nalgebra::Matrix4<f32>,

    /// Thread pool to use for rendering
    ///
    /// If this is `None`, then rendering is done in a single thread; otherwise,
    /// the provided pool is used.
    pub threads: Option<&'a ThreadPool>,

    /// Token to cancel rendering
    pub cancel: CancelToken,

    /// Optional callback invoked as subtree tasks complete during the
    /// multithreaded octree build. Each call receives `(completed,
    /// total)` for a determinate progress bar.
    pub progress: Option<ProgressSink>,
}

impl Default for Settings<'_> {
    fn default() -> Self {
        Self {
            depth: 3,
            world_to_model: nalgebra::Matrix4::identity(),
            threads: Some(&ThreadPool::Global),
            cancel: CancelToken::new(),
            progress: None,
        }
    }
}

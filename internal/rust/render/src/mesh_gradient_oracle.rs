//! The gradient of a mesh distance oracle, one component per tree leaf: the
//! oracle behind the bvhSdfGradient / vdbSdfGradient builtins.
//!
//! The compiler expands `.dp` and `.d(var)` into GSL expressions, so the
//! gradient of `bvhSdf(i)` has to be a value an expression can read, not only
//! the carried partials fidget's gradient evaluator gets from
//! [`MeshOracle::grad`]. Each component leaf here reads that same `grad` of the
//! field oracle it wraps: for a BVH oracle the exact unit vector from the
//! nearest point on the mesh, for a VDB oracle the level set's central
//! difference. A leaf's own gradient, which the mesher reads to place its
//! vertices, is its row of the field's Hessian.
//!
//! A component oracle is registered when its tree leaf is built, against the
//! field oracle registered under the base id at that moment, so a mesh imported
//! again under the same asset id is picked up by the next compile, the way the
//! field leaf itself is.

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::raw::c_ulong;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::LocalKey;

use fidget::context::Tree;
use fidget::mesh_oracle::{self, MeshOracle};
use fidget::types::{Grad, Interval};

use crate::vdb_oracle::VDB_ASSET_BIT;

/// The block gradient leaves are keyed in: clear of the small asset ids omega
/// writes, of the ids loaded tapes take (0x4000_0000..), and of the
/// library-baked and spinodoid blocks (0xE0...). A vdbSdf field's gradient
/// keeps the field's VDB bit, which puts it at 0xA000_0000.. — still clear of
/// all of those.
pub const MESH_GRADIENT_ID_BASE: u32 = 0x2000_0000;

/// One past the largest bare asset id a gradient leaf can name: two bits of
/// the id hold the component, and the id has to stay below 0x4000_0000.
const MESH_GRADIENT_MAX_ASSET: u32 = 0x0800_0000;

/// The oracle id of component `comp` (0 x, 1 y, 2 z) of the gradient of the
/// field oracle registered under `field_id` (an asset id, with the VDB bit for
/// a vdbSdf). None for a component out of range or an asset id too large.
pub fn gradient_oracle_id(field_id: u32, comp: u32) -> Option<u32> {
    let bare = field_id & !VDB_ASSET_BIT;
    if comp >= 3 || bare >= MESH_GRADIENT_MAX_ASSET {
        return None;
    }
    Some((field_id & VDB_ASSET_BIT) | MESH_GRADIENT_ID_BASE | (bare << 2) | comp)
}

/// One component of a field oracle's gradient. The three components of one
/// field share a token, which keys their cache entries (see [`cached`]).
struct GradientComponent {
    field: Arc<dyn MeshOracle>,
    comp: usize,
    token: u64,
}

impl MeshOracle for GradientComponent {
    fn point(&self, x: f32, y: f32, z: f32) -> f32 {
        let g = cached(&GRAD_CACHE, self.token, [x, y, z], || {
            let g = self.field.grad(x, y, z);
            [g.dx, g.dy, g.dz]
        });
        g[self.comp].clamp(-1.0, 1.0)
    }

    fn interval(&self, _x: Interval, _y: Interval, _z: Interval) -> Interval {
        // `point` clamps to this range, so the bound holds for any field. It
        // is also all the clamp ever does for the fields omega registers:
        // both are 1-Lipschitz (their own interval bounds rest on it), so a
        // component of their gradient, analytic or a central difference,
        // already lies in [-1, 1] up to rounding.
        Interval::new(-1.0, 1.0)
    }

    /// The component with its own derivative: row `comp` of the field's
    /// Hessian. Fidget's mesher evaluates the tape's gradient at every edge
    /// crossing to place its vertices, and an exact blend such as
    /// `unionRoundExact(bvhSdf(0), ...)` reads its operands' gradients, so the
    /// blend's normal there needs how they turn.
    fn grad(&self, x: f32, y: f32, z: f32) -> Grad {
        let (g, h) = cached(&HESSIAN_CACHE, self.token, [x, y, z], || {
            hessian(self.field.as_ref(), [x, y, z])
        });
        let v = g[self.comp];
        if v.abs() > 1.0 {
            return Grad::new(v.clamp(-1.0, 1.0), 0.0, 0.0, 0.0);
        }
        let row = h[self.comp];
        Grad::new(v, row[0], row[1], row[2])
    }
}

/// The Hessian's central-difference step, relative to the distance to the
/// mesh: the truncation error of a central difference grows with the step
/// squared over the curvature radius of the gradient, which is the distance
/// itself off an edge or a vertex. The same rule as the compiler's second
/// derivative of a mesh field (meshGradientStep in
/// internal/assembler/property/derivative.go).
const HESSIAN_STEP: f32 = 1e-3;

/// The step's minimum, relative to the point's distance from the origin: near
/// the surface the step relative to the distance would vanish below f32
/// resolution of the coordinates. About 170 ulps of a coordinate.
const HESSIAN_FLOOR: f32 = 1e-5;

/// The field's gradient at `p` and its Hessian, a central difference of the
/// gradient along each axis. Exact for a BVH oracle on a face's region, where
/// the gradient is constant, and good to about `HESSIAN_STEP`^2 off an edge or
/// a vertex.
fn hessian(field: &dyn MeshOracle, p: [f32; 3]) -> ([f32; 3], [[f32; 3]; 3]) {
    let centre = field.grad(p[0], p[1], p[2]);
    let norm = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
    let step = (HESSIAN_STEP * centre.v.abs() + HESSIAN_FLOOR * norm).max(f32::MIN_POSITIVE);
    let mut h = [[0.0f32; 3]; 3];
    for k in 0..3 {
        let mut ahead = p;
        let mut behind = p;
        ahead[k] += step;
        behind[k] -= step;
        let a = field.grad(ahead[0], ahead[1], ahead[2]);
        let b = field.grad(behind[0], behind[1], behind[2]);
        let width = ahead[k] - behind[k];
        h[0][k] = (a.dx - b.dx) / width;
        h[1][k] = (a.dy - b.dy) / width;
        h[2][k] = (a.dz - b.dz) / width;
    }
    // A Hessian is symmetric; the differences are only up to their error.
    for i in 0..3 {
        for k in i + 1..3 {
            let m = 0.5 * (h[i][k] + h[k][i]);
            h[i][k] = m;
            h[k][i] = m;
        }
    }
    ([centre.dx, centre.dy, centre.dz], h)
}

/// The field oracle each gradient's components were last built over, by field
/// id, with the token their cache entries are keyed by: one token per field
/// oracle, so a mesh registered again under the same id never reads the
/// entries of the one it replaced.
static TOKENS: LazyLock<Mutex<HashMap<u32, (Arc<dyn MeshOracle>, u64)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn token_for(field_id: u32, field: &Arc<dyn MeshOracle>) -> u64 {
    let mut tokens = TOKENS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((known, token)) = tokens.get(&field_id) {
        if std::ptr::addr_eq(Arc::as_ptr(known), Arc::as_ptr(field)) {
            return *token;
        }
    }
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    tokens.insert(field_id, (field.clone(), token));
    token
}

/// Entries a thread's cache holds before it starts over: more than an
/// evaluator batch, so a batch's three component passes all hit.
const CACHE_CAPACITY: usize = 1 << 16;

type Cache<T> = RefCell<HashMap<(u64, [u32; 3]), T>>;

thread_local! {
    static GRAD_CACHE: Cache<[f32; 3]> = RefCell::new(HashMap::new());
    static HESSIAN_CACHE: Cache<([f32; 3], [[f32; 3]; 3])> = RefCell::new(HashMap::new());
}

/// `compute`'s result for the field with `token` at `p`, computed once for the
/// three components that read it. An evaluator reads one leaf at a time over a
/// batch of points (x over every point, then y, then z), and each read of the
/// BVH oracle's gradient is a nearest-point walk and a winding number: without
/// the cache an expression reading the whole gradient pays for both three
/// times, and for the Hessian's seven reads three times over.
fn cached<T: Copy + 'static>(
    cache: &'static LocalKey<Cache<T>>,
    token: u64,
    p: [f32; 3],
    compute: impl FnOnce() -> T,
) -> T {
    let key = (token, [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()]);
    cache.with(|cache| {
        if let Some(v) = cache.borrow().get(&key) {
            return *v;
        }
        let v = compute();
        let mut cache = cache.borrow_mut();
        if cache.len() >= CACHE_CAPACITY {
            cache.clear();
        }
        cache.insert(key, v);
        v
    })
}

/// Build a `Tree` leaf evaluating component `comp` (0 x, 1 y, 2 z) of the
/// gradient of the field oracle registered under `field_id` (an asset id, with
/// [`VDB_ASSET_BIT`] for a vdbSdf) at the implicit `(x, y, z)`. Registers the
/// component oracle, pushes the tree onto TREES and returns its index, or
/// u64::MAX when no field oracle is registered under `field_id` or the
/// component or id is out of range.
#[no_mangle]
pub extern "C" fn tree_mesh_oracle_gradient(field_id: u32, comp: u32) -> c_ulong {
    let Some(id) = gradient_oracle_id(field_id, comp) else {
        return u64::MAX;
    };
    let Some(field) = mesh_oracle::lookup(field_id) else {
        return u64::MAX;
    };
    let token = token_for(field_id, &field);
    mesh_oracle::register(
        id,
        Arc::new(GradientComponent {
            field,
            comp: comp as usize,
            token,
        }),
    );
    // Keep Var::X/Y/Z in the tape, as tree_mesh_oracle does.
    let (x, y, z) = Tree::axes();
    let zero_via_axes = (x.clone() - x) + (y.clone() - y) + (z.clone() - z);
    let tree = Tree::mesh_oracle(id) + zero_via_axes;
    let mut trees = crate::TREES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    trees.push(tree);
    (trees.len() - 1) as c_ulong
}

#[cfg(test)]
mod tests {
    use super::*;
    use fidget::{shape::EzShape, vm::VmShape};

    /// A cube spanning [-1, 1]^3: 8 corners, 12 outward-wound triangles.
    fn cube() -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        let v = vec![
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
        ];
        let t = vec![
            [0, 2, 1],
            [0, 3, 2], // -z
            [4, 5, 6],
            [4, 6, 7], // +z
            [0, 1, 5],
            [0, 5, 4], // -y
            [3, 7, 6],
            [3, 6, 2], // +y
            [0, 4, 7],
            [0, 7, 3], // -x
            [1, 2, 6],
            [1, 6, 5], // +x
        ];
        (v, t)
    }

    fn register_cube(asset: u32, half: f32) {
        let (v, t) = cube();
        let flat: Vec<f32> = v.iter().flatten().map(|c| c * half).collect();
        let idx: Vec<u32> = t.iter().flatten().copied().collect();
        let ret = unsafe {
            crate::mesh_oracle::register_mesh_oracle(
                asset,
                flat.as_ptr(),
                v.len(),
                idx.as_ptr(),
                t.len(),
            )
        };
        assert_eq!(ret, 0);
    }

    fn component(asset: u32, comp: u32) -> VmShape {
        let index = tree_mesh_oracle_gradient(asset, comp);
        assert_ne!(index, u64::MAX);
        let tree = crate::TREES.lock().unwrap()[index as usize].clone();
        let mut ctx = fidget::Context::new();
        let node = ctx.import(&tree);
        VmShape::new(&ctx, node).expect("VmShape::new")
    }

    #[test]
    fn ids_stay_in_their_block() {
        assert_eq!(gradient_oracle_id(5, 2), Some(0x2000_0016));
        assert_eq!(gradient_oracle_id(5 | VDB_ASSET_BIT, 0), Some(0xA000_0014));
        assert_eq!(gradient_oracle_id(5, 3), None);
        assert_eq!(gradient_oracle_id(MESH_GRADIENT_MAX_ASSET, 0), None);
        let top = gradient_oracle_id((MESH_GRADIENT_MAX_ASSET - 1) | VDB_ASSET_BIT, 2).unwrap();
        assert!(top < 0xC000_0000, "{top:#x}");
    }

    #[test]
    fn unregistered_field_has_no_leaf() {
        assert_eq!(tree_mesh_oracle_gradient(0x07FF_0001, 0), u64::MAX);
    }

    #[test]
    fn components_read_the_field_gradient() {
        let asset = 0x0123;
        register_cube(asset, 1.0);
        let shapes: Vec<VmShape> = (0..3).map(|c| component(asset, c)).collect();
        let mut eval = VmShape::new_point_eval();
        // Off each face the gradient is that face's outward normal, inside
        // too (toward the nearest face), and off an edge it points away from
        // the edge.
        let cases: [([f32; 3], [f32; 3]); 4] = [
            ([2.0, 0.1, -0.2], [1.0, 0.0, 0.0]),
            ([0.2, -0.1, -1.5], [0.0, 0.0, -1.0]),
            ([0.1, 0.8, 0.0], [0.0, 1.0, 0.0]),
            (
                [2.0, 2.0, 0.0],
                [
                    std::f32::consts::FRAC_1_SQRT_2,
                    std::f32::consts::FRAC_1_SQRT_2,
                    0.0,
                ],
            ),
        ];
        for (p, want) in cases {
            for c in 0..3 {
                let tape = shapes[c].ez_point_tape();
                let (got, _) = eval.eval(&tape, p[0], p[1], p[2]).unwrap();
                assert!(
                    (got - want[c]).abs() < 1e-4,
                    "p {p:?} comp {c}: {got} want {}",
                    want[c]
                );
            }
        }
    }

    /// A mesh registered again under the same id is read afresh by the next
    /// leaves built over it, not from the gradients cached for the old one.
    #[test]
    fn reregistered_mesh_is_read_afresh() {
        let asset = 0x0124;
        let x_at = || {
            let tape = component(asset, 0).ez_point_tape();
            VmShape::new_point_eval()
                .eval(&tape, 1.5_f32, 1.4_f32, 0.0_f32)
                .unwrap()
                .0
        };
        // Outside the half-size-1 cube, off its edge: x of (0.5, 0.4)/|..|.
        register_cube(asset, 1.0);
        let small = x_at();
        assert!((small - 0.5 / 0.41f32.sqrt()).abs() < 1e-4, "{small}");
        // Inside the half-size-2 cube, nearest its +x face: x of (1, 0, 0).
        register_cube(asset, 2.0);
        let large = x_at();
        assert!((large - 1.0).abs() < 1e-4, "{large}");
    }

    /// The exact Hessian of the distance to a convex polyhedron's feature,
    /// outside it: (I - n n^T - P) / d, with n the unit gradient, d the
    /// distance and P the projector onto the feature's own directions (the
    /// edge line for an edge, nothing for a vertex).
    fn feature_hessian(n: [f32; 3], d: f32, along: &[[f32; 3]]) -> [[f32; 3]; 3] {
        let mut h = [[0.0f32; 3]; 3];
        for i in 0..3 {
            for k in 0..3 {
                let mut v = if i == k { 1.0 } else { 0.0 } - n[i] * n[k];
                for t in along {
                    v -= t[i] * t[k];
                }
                h[i][k] = v / d;
            }
        }
        h
    }

    /// A component's own gradient, as fidget's mesher reads it through the
    /// gradient evaluator, is its row of the field's Hessian: zero off a face,
    /// where the normal is constant, and the curvature of the distance to the
    /// nearest edge or vertex off those.
    #[test]
    fn component_gradient_is_hessian_row() {
        let asset = 0x0125;
        register_cube(asset, 1.0);
        let shapes: Vec<VmShape> = (0..3).map(|c| component(asset, c)).collect();
        let mut eval = VmShape::new_grad_slice_eval();
        let unit = |v: [f32; 3]| {
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            ([v[0] / l, v[1] / l, v[2] / l], l)
        };
        // Off the +x+y edge (along z), off the (1, 1, 1) vertex, off the +x
        // face.
        let (n_edge, d_edge) = unit([0.7, 0.4, 0.0]);
        let (n_vert, d_vert) = unit([0.5, 0.3, 0.8]);
        let cases = [
            ([1.7, 1.4, 0.2], feature_hessian(n_edge, d_edge, &[[0.0, 0.0, 1.0]])),
            ([1.5, 1.3, 1.8], feature_hessian(n_vert, d_vert, &[])),
            ([2.0, 0.1, -0.2], [[0.0; 3]; 3]),
        ];
        for (p, want) in cases {
            for c in 0..3 {
                let tape = shapes[c].ez_grad_slice_tape();
                let g = eval
                    .eval(
                        &tape,
                        &[Grad::new(p[0], 1.0, 0.0, 0.0)],
                        &[Grad::new(p[1], 0.0, 1.0, 0.0)],
                        &[Grad::new(p[2], 0.0, 0.0, 1.0)],
                    )
                    .unwrap()[0];
                for (k, got) in [g.dx, g.dy, g.dz].into_iter().enumerate() {
                    assert!(
                        (got - want[c][k]).abs() < 1e-3,
                        "p {p:?} H[{c}][{k}]: {got} want {}",
                        want[c][k]
                    );
                }
            }
        }
    }

    /// A field whose gradient leaves [-1, 1], as a level set baked from a
    /// broken mesh could.
    struct Steep;

    impl MeshOracle for Steep {
        fn point(&self, x: f32, _y: f32, _z: f32) -> f32 {
            2.0 * x
        }
        fn interval(&self, x: Interval, _y: Interval, _z: Interval) -> Interval {
            Interval::new(2.0 * x.lower(), 2.0 * x.upper())
        }
        fn grad(&self, x: f32, _y: f32, _z: f32) -> Grad {
            Grad::new(2.0 * x, 2.0, 0.0, 0.0)
        }
    }

    /// Its gradient's components stay inside the interval the leaf promises
    /// the octree.
    #[test]
    fn components_stay_in_their_interval() {
        let field: Arc<dyn MeshOracle> = Arc::new(Steep);
        let leaf = GradientComponent {
            field: field.clone(),
            comp: 0,
            token: token_for(0x0126, &field),
        };
        let unit = Interval::new(0.0, 1.0);
        let range = leaf.interval(unit, unit, unit);
        assert_eq!((range.lower(), range.upper()), (-1.0, 1.0));
        assert_eq!(leaf.point(0.3, 0.0, 0.0), 1.0);
        let g = leaf.grad(0.3, 0.0, 0.0);
        assert_eq!((g.v, g.dx, g.dy, g.dz), (1.0, 0.0, 0.0, 0.0));
    }
}

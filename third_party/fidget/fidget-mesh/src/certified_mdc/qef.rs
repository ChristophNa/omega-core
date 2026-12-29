//! Unblunted sharp-feature `f64` QEF solver for Adaptive Isotropic Manifold
//! Dual Contouring.
//!
//! Solves the standard plane-distance Quadratic Error Function in cell-local
//! `[0, 1]^3` coordinates:
//!
//! ```text
//! E(x) = sum_i (n_i · (x - p_i))^2
//! ```
//!
//! - Uses symmetric eigendecomposition with a relative singular-value cutoff
//!   (`DEFAULT_EIGEN_CUTOFF = 1e-3`) so rank-deficient and near-antiparallel
//!   nullspaces (such as knife-edge slivers) bias cleanly toward the
//!   edge-crossing mass point instead of extrapolating wildly.
//! - When the unconstrained optimum lies inside `[eps, 1 - eps]^3`
//!   (`eps = 1e-4`), it is accepted verbatim (preserving `0.0000 mm` sharp CAD
//!   edges and corners).
//! - When the unconstrained optimum lies outside `[eps, 1 - eps]^3`, an exact
//!   active-set box-constrained QP solver minimizes `E(x)` (with a tiny
//!   mass-point tie-breaker) over all faces, edges, and corners of
//!   `[eps, 1 - eps]^3`.

use nalgebra::{Matrix2, Matrix3, SymmetricEigen, Vector2, Vector3};

/// Default boundary clamp `eps` in local `[0, 1]^3` cell coordinates.
///
/// At `1e-4` of a cell (vs `0.10` in 48-tet Simplex), sharp features passing
/// anywhere within `99.98%` of each axis are placed without chamfering.
pub const DEFAULT_QEF_CLAMP_EPS: f64 = 1e-4;

/// Default relative eigenvalue cutoff for pseudoinverse nullspace bias.
///
/// Matches `fidget`'s QEF cutoff (`1e-3`): preserves sharp edges down to ~7°
/// while biasing flat faces and near-antiparallel knife-edge slivers toward
/// the edge-crossing mass point.
pub const DEFAULT_EIGEN_CUTOFF: f64 = 1e-3;

/// Solution returned by [`SharpQef::solve`].
#[derive(Copy, Clone, Debug)]
pub struct SharpQefSolution {
    /// Optimal position strictly inside `[eps, 1 - eps]^3` (cell-local coords).
    pub pos: [f64; 3],
    /// Unconstrained minimum-norm QEF optimum in cell-local coordinates (may
    /// lie outside `[0, 1]^3`; equals `pos` when unclamped).
    pub unconstrained_pos: [f64; 3],
    /// Dimensionless RMS plane-distance residual in cell units.
    pub rms_residual: f64,
    /// Numerical rank (`0..=3`) of the normal matrix.
    pub rank: u8,
    /// `true` iff the unconstrained QEF optimum landed outside `[eps, 1 - eps]^3`
    /// and had to be projected onto the box boundary.
    pub clamped: bool,
    /// `true` iff the unconstrained QEF optimum shot far outside the cell
    /// (`[-0.25, 1.25]^3`), typical of knife-edge slivers or sharp transitions.
    pub extrapolated_far: bool,
}

/// Plane-distance Quadratic Error Function accumulated in cell-local `[0, 1]^3`
/// coordinates.
#[derive(Copy, Clone, Debug, Default)]
pub struct SharpQef {
    ata: Matrix3<f64>,
    atb: Vector3<f64>,
    btb: f64,
    mass_sum: Vector3<f64>,
    mass_count: u32,
    plane_count: u32,
}

impl SharpQef {
    /// Creates an empty QEF accumulator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an edge-crossing sample `(pos, normal)` in cell-local `[0, 1]^3`
    /// coordinates. `normal` need not be pre-normalized; zero or non-finite
    /// gradients still contribute to the mass point without adding a plane.
    pub fn add_plane(&mut self, pos: [f64; 3], normal: [f64; 3]) {
        if !pos[0].is_finite() || !pos[1].is_finite() || !pos[2].is_finite() {
            return;
        }
        let p = Vector3::new(pos[0], pos[1], pos[2]);
        self.mass_sum += p;
        self.mass_count += 1;

        if !normal[0].is_finite()
            || !normal[1].is_finite()
            || !normal[2].is_finite()
        {
            return;
        }
        let n_raw = Vector3::new(normal[0], normal[1], normal[2]);
        let len = n_raw.norm();
        if !(len > 1e-12) {
            return;
        }
        let n = n_raw / len;
        let d = n.dot(&p);
        self.ata += n * n.transpose();
        self.atb += n * d;
        self.btb += d * d;
        self.plane_count += 1;
    }

    /// Merges another QEF (in the same coordinate frame) into `self`.
    pub fn add_assign(&mut self, rhs: &Self) {
        self.ata += rhs.ata;
        self.atb += rhs.atb;
        self.btb += rhs.btb;
        self.mass_sum += rhs.mass_sum;
        self.mass_count += rhs.mass_count;
        self.plane_count += rhs.plane_count;
    }

    /// Returns the edge-crossing mass point (or `[0.5; 3]` if empty).
    pub fn mass_point(&self) -> [f64; 3] {
        if self.mass_count == 0 {
            [0.5, 0.5, 0.5]
        } else {
            let m = self.mass_sum / (self.mass_count as f64);
            [m.x, m.y, m.z]
        }
    }

    /// Number of valid plane constraints accumulated.
    pub fn plane_count(&self) -> u32 {
        self.plane_count
    }

    /// Evaluates the raw QEF energy `sum_i (n_i · (x - p_i))^2 >= 0`.
    #[inline]
    pub fn eval_energy(&self, x: Vector3<f64>) -> f64 {
        let e = x.dot(&(self.ata * x)) - 2.0 * x.dot(&self.atb) + self.btb;
        if e > 0.0 { e } else { 0.0 }
    }

    /// Evaluates the dimensionless RMS plane-distance residual at `x`.
    #[inline]
    pub fn rms_residual(&self, x: Vector3<f64>) -> f64 {
        if self.plane_count == 0 {
            0.0
        } else {
            (self.eval_energy(x) / (self.plane_count as f64)).sqrt()
        }
    }

    /// Solves the sharp-feature QEF clamped to `[eps, 1 - eps]^3`.
    pub fn solve(&self, eps: f64) -> SharpQefSolution {
        self.solve_with_cutoff(eps, DEFAULT_EIGEN_CUTOFF)
    }

    /// Solves the sharp-feature QEF clamped to `[eps, 1 - eps]^3` using a
    /// caller-specified relative eigenvalue cutoff `eigen_cutoff`.
    pub fn solve_with_cutoff(
        &self,
        eps: f64,
        eigen_cutoff: f64,
    ) -> SharpQefSolution {
        let eps = eps.clamp(1e-7, 0.49);
        self.solve_in_box_with_cutoff([eps; 3], [1.0 - eps; 3], eigen_cutoff)
    }

    /// Solves the sharp-feature QEF clamped to the per-axis box
    /// `[lo[0], hi[0]] × [lo[1], hi[1]] × [lo[2], hi[2]]` inside `[0, 1]^3`.
    pub fn solve_in_box(&self, lo: [f64; 3], hi: [f64; 3]) -> SharpQefSolution {
        self.solve_in_box_with_cutoff(lo, hi, DEFAULT_EIGEN_CUTOFF)
    }

    /// Solves the sharp-feature QEF clamped to `[lo, hi]` inside `[0, 1]^3`
    /// using a caller-specified relative eigenvalue cutoff `eigen_cutoff`.
    pub fn solve_in_box_with_cutoff(
        &self,
        lo: [f64; 3],
        hi: [f64; 3],
        eigen_cutoff: f64,
    ) -> SharpQefSolution {
        let mut bx_lo = [0.0f64; 3];
        let mut bx_hi = [1.0f64; 3];
        for k in 0..3 {
            bx_lo[k] = lo[k].clamp(1e-7, 1.0 - 2e-7);
            bx_hi[k] = hi[k].clamp(bx_lo[k] + 1e-7, 1.0 - 1e-7);
        }

        let m_arr = self.mass_point();
        let m = Vector3::new(
            m_arr[0].clamp(bx_lo[0], bx_hi[0]),
            m_arr[1].clamp(bx_lo[1], bx_hi[1]),
            m_arr[2].clamp(bx_lo[2], bx_hi[2]),
        );

        if self.plane_count == 0 {
            return SharpQefSolution {
                pos: [m.x, m.y, m.z],
                unconstrained_pos: [m.x, m.y, m.z],
                rms_residual: 0.0,
                rank: 0,
                clamped: false,
                extrapolated_far: false,
            };
        }

        // Shift to mass point so minimum-norm pseudoinverse biases toward `m`.
        let rhs = self.atb - self.ata * m;
        let eig = SymmetricEigen::new(self.ata);
        let evals = eig.eigenvalues;
        let max_eval = evals[0].max(evals[1]).max(evals[2]);
        if !(max_eval > 1e-12) || !max_eval.is_finite() {
            return SharpQefSolution {
                pos: [m.x, m.y, m.z],
                unconstrained_pos: [m.x, m.y, m.z],
                rms_residual: self.rms_residual(m),
                rank: 0,
                clamped: false,
                extrapolated_far: false,
            };
        }

        let cutoff = max_eval * eigen_cutoff.clamp(1e-12, 0.5);
        let mut step = Vector3::zeros();
        let mut rank = 0u8;
        for i in 0..3 {
            let lam = evals[i];
            if lam > cutoff {
                let v = eig.eigenvectors.column(i);
                step += (v.dot(&rhs) / lam) * v;
                rank += 1;
            }
        }

        let unconstrained = m + step;
        let unc_arr = if unconstrained.iter().all(|v| v.is_finite()) {
            [unconstrained.x, unconstrained.y, unconstrained.z]
        } else {
            [m.x, m.y, m.z]
        };
        let in_box = unconstrained.x >= bx_lo[0]
            && unconstrained.x <= bx_hi[0]
            && unconstrained.y >= bx_lo[1]
            && unconstrained.y <= bx_hi[1]
            && unconstrained.z >= bx_lo[2]
            && unconstrained.z <= bx_hi[2];

        if in_box && unconstrained.iter().all(|v| v.is_finite()) {
            return SharpQefSolution {
                pos: unc_arr,
                unconstrained_pos: unc_arr,
                rms_residual: self.rms_residual(unconstrained),
                rank,
                clamped: false,
                extrapolated_far: false,
            };
        }

        let extrapolated_far = !unconstrained.iter().all(|v| v.is_finite())
            || unconstrained.x < -0.25
            || unconstrained.x > 1.25
            || unconstrained.y < -0.25
            || unconstrained.y > 1.25
            || unconstrained.z < -0.25
            || unconstrained.z > 1.25;

        // Exact active-set minimization of regularized QEF over [bx_lo, bx_hi]:
        // E_reg(x) = E(x) + reg * ||x - m||^2
        // Use a small relative regularization (<= 1e-7 * max_eval) so acute
        // knife-edges (lambda_min / lambda_max ~ 1e-3 at 5 deg) are not pulled
        // off their planes toward the interior mass point when clamped.
        let reg = max_eval * (eigen_cutoff * 1e-3).clamp(1e-10, 1e-7);
        let a_reg = self.ata + Matrix3::identity() * reg;
        let b_reg = self.atb + m * reg;

        let eval_reg = |x: Vector3<f64>| -> f64 {
            let d = x - m;
            self.eval_energy(x) + reg * d.norm_squared()
        };

        let mut best_x = Vector3::new(
            unconstrained.x.clamp(bx_lo[0], bx_hi[0]),
            unconstrained.y.clamp(bx_lo[1], bx_hi[1]),
            unconstrained.z.clamp(bx_lo[2], bx_hi[2]),
        );
        if !best_x.iter().all(|v| v.is_finite()) {
            best_x = m;
        }
        let mut best_val = eval_reg(best_x);

        let mut consider = |cand: Vector3<f64>| {
            if cand.x >= bx_lo[0] - 1e-12
                && cand.x <= bx_hi[0] + 1e-12
                && cand.y >= bx_lo[1] - 1e-12
                && cand.y <= bx_hi[1] + 1e-12
                && cand.z >= bx_lo[2] - 1e-12
                && cand.z <= bx_hi[2] + 1e-12
                && cand.iter().all(|v| v.is_finite())
            {
                let c = Vector3::new(
                    cand.x.clamp(bx_lo[0], bx_hi[0]),
                    cand.y.clamp(bx_lo[1], bx_hi[1]),
                    cand.z.clamp(bx_lo[2], bx_hi[2]),
                );
                let v = eval_reg(c);
                if v < best_val {
                    best_val = v;
                    best_x = c;
                }
            }
        };

        // Also test mass point and unconstrained regularized interior point.
        consider(m);
        if let Some(lu) = a_reg.cholesky() {
            consider(lu.solve(&b_reg));
        }

        // 6 faces of [bx_lo, bx_hi]: fix axis k to val in {bx_lo[k], bx_hi[k]}, solve 2x2 SPD.
        for k in 0..3 {
            let u = (k + 1) % 3;
            let v = (k + 2) % 3;
            let a2 = Matrix2::new(
                a_reg[(u, u)],
                a_reg[(u, v)],
                a_reg[(v, u)],
                a_reg[(v, v)],
            );
            if let Some(chol) = a2.cholesky() {
                for &fixed in &[bx_lo[k], bx_hi[k]] {
                    let rhs2 = Vector2::new(
                        b_reg[u] - a_reg[(u, k)] * fixed,
                        b_reg[v] - a_reg[(v, k)] * fixed,
                    );
                    let sol2 = chol.solve(&rhs2);
                    let mut p = Vector3::zeros();
                    p[k] = fixed;
                    p[u] = sol2[0];
                    p[v] = sol2[1];
                    consider(p);
                }
            }
        }

        // 12 edges of [bx_lo, bx_hi]: fix two axes, solve 1D linear optimum.
        for free in 0..3 {
            let f1 = (free + 1) % 3;
            let f2 = (free + 2) % 3;
            let diag = a_reg[(free, free)];
            if diag > 1e-15 {
                for &v1 in &[bx_lo[f1], bx_hi[f1]] {
                    for &v2 in &[bx_lo[f2], bx_hi[f2]] {
                        let rhs1 = b_reg[free]
                            - a_reg[(free, f1)] * v1
                            - a_reg[(free, f2)] * v2;
                        let t = (rhs1 / diag).clamp(bx_lo[free], bx_hi[free]);
                        let mut p = Vector3::zeros();
                        p[free] = t;
                        p[f1] = v1;
                        p[f2] = v2;
                        consider(p);
                    }
                }
            }
        }

        // 8 corners of [bx_lo, bx_hi].
        for cx in [bx_lo[0], bx_hi[0]] {
            for cy in [bx_lo[1], bx_hi[1]] {
                for cz in [bx_lo[2], bx_hi[2]] {
                    consider(Vector3::new(cx, cy, cz));
                }
            }
        }

        SharpQefSolution {
            pos: [best_x.x, best_x.y, best_x.z],
            unconstrained_pos: unc_arr,
            rms_residual: self.rms_residual(best_x),
            rank,
            clamped: true,
            extrapolated_far,
        }
    }
}

//! 4D distance-field bounded Quadratic Error Function (QEF) solver in `f64`.
//!
//! Accumulates corner linearizations `g_i · (x - p_i) + v_i ≈ w` and solves
//! over the free spatial coordinates plus estimated distance `w` inside the
//! strictly interior box `[lo + mu * delta, hi - mu * delta]` (Invariant 1 of
//! the Quality-Guarded Simplex Mesher).

/// Relative eigenvalue cutoff for rank-deficient pseudoinverse projection.
const EIGENVALUE_CUTOFF_RELATIVE: f64 = 1e-12;

/// Minimum norm of the `w`-axis projection onto the QEF nullspace required
/// before fixing `w = 0` inside the nullspace (places vertices directly on
/// zero-isosurface planes, edges, and corners without increasing residual).
const NULLSPACE_W_TOL: f64 = 1e-6;

/// Residual tie tolerance when comparing candidate solutions on shrunk faces,
/// edges, and corners.
const RESIDUAL_TIE_TOL: f64 = 1e-12;

/// Solution produced by [`SimplexQef::solve_bounded`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct QefSolution {
    /// Solved 3D position in the same coordinate space as accumulated samples.
    pub pos: [f64; 3],
    /// Estimated field value `w` at `pos`.
    pub value: f64,
    /// Non-negative QEF residual error at `(pos, value)`.
    pub error: f64,
}

/// 4D distance-field Quadratic Error Function accumulator and bounded solver.
///
/// Each sample `(pos, grad, value)` contributes the normalized 4D hyperplane
/// constraint `(g · (x - p) + v - w) / sqrt(||g||^2 + 1) = 0`. Coordinates are
/// shifted relative to the first valid sample to preserve full `f64` precision
/// even far from the world origin.
#[derive(Copy, Clone, Debug)]
pub struct SimplexQef {
    /// Origin shift for numerical stability (initialized on first valid sample).
    origin: [f64; 3],
    /// Whether `origin` has been initialized.
    has_origin: bool,
    /// Symmetric 4x4 normal matrix `A^T A` over `[dx, dy, dz, w]`.
    ata: [[f64; 4]; 4],
    /// Right-hand side `A^T b` over `[dx, dy, dz, w]`.
    atb: [f64; 4],
    /// Scalar `b^T b` term for residual evaluation.
    btb: f64,
    /// Sum of finite sample values (used for fallback / nullspace target).
    sum_val: f64,
    /// Count of finite sample values accumulated (including zero-gradient samples).
    val_count: u32,
    /// Count of valid non-zero gradient hyperplane rows accumulated.
    grad_count: u32,
}

impl Default for SimplexQef {
    fn default() -> Self {
        Self::new()
    }
}

impl SimplexQef {
    /// Creates an empty 4D distance-field QEF accumulator.
    pub fn new() -> Self {
        Self {
            origin: [0.0; 3],
            has_origin: false,
            ata: [[0.0; 4]; 4],
            atb: [0.0; 4],
            btb: 0.0,
            sum_val: 0.0,
            val_count: 0,
            grad_count: 0,
        }
    }

    /// Returns the number of valid non-zero gradient samples accumulated.
    pub fn sample_count(&self) -> u32 {
        self.grad_count
    }

    /// Accumulates a corner linearization `grad · (x - pos) + value ≈ w`.
    ///
    /// Samples with any non-finite coordinate, gradient component, or value
    /// are ignored. Samples with zero (or near-zero) gradient are skipped from
    /// the hyperplane normal matrix while still contributing to the average
    /// field value fallback.
    pub fn add_sample(&mut self, pos: [f64; 3], grad: [f64; 3], value: f64) {
        if !pos.iter().all(|v| v.is_finite())
            || !grad.iter().all(|v| v.is_finite())
            || !value.is_finite()
        {
            return;
        }

        self.sum_val += value;
        self.val_count += 1;

        let g_norm_sq =
            grad[0] * grad[0] + grad[1] * grad[1] + grad[2] * grad[2];
        if !(g_norm_sq > 1e-30) {
            return;
        }

        if !self.has_origin {
            self.origin = pos;
            self.has_origin = true;
        }

        let dp = [
            pos[0] - self.origin[0],
            pos[1] - self.origin[1],
            pos[2] - self.origin[2],
        ];

        // Normalize the 4D hyperplane normal `[gx, gy, gz, -1]` so residuals
        // measure Euclidean 4D distance and steep gradients cannot drown out
        // unit-gradient samples.
        let inv_scale = 1.0 / (g_norm_sq + 1.0).sqrt();
        let row = [
            grad[0] * inv_scale,
            grad[1] * inv_scale,
            grad[2] * inv_scale,
            -inv_scale,
        ];
        let rhs =
            (grad[0] * dp[0] + grad[1] * dp[1] + grad[2] * dp[2] - value)
                * inv_scale;

        for i in 0..4 {
            for j in 0..4 {
                self.ata[i][j] += row[i] * row[j];
            }
            self.atb[i] += row[i] * rhs;
        }
        self.btb += rhs * rhs;
        self.grad_count += 1;
    }

    /// Solves the QEF bounded strictly inside the shrunk subspace box
    /// `[lo + mu * (hi - lo), hi - mu * (hi - lo)]` on every free axis.
    ///
    /// On fixed axes (`!free_axes[a]`), the coordinate is held at
    /// `0.5 * (lo[a] + hi[a])` (exact `lo[a]` when `lo[a] == hi[a]`).
    ///
    /// First solves unconstrained over the free axes; if outside the shrunk
    /// box, recursively solves on shrunk faces → shrunk edges → shrunk corners
    /// and picks the in-bounds candidate with lowest residual error.
    pub fn solve_bounded(
        &self,
        lo: [f64; 3],
        hi: [f64; 3],
        free_axes: [bool; 3],
        margin_mu: f64,
    ) -> QefSolution {
        let mu = if margin_mu.is_finite() {
            margin_mu.clamp(0.0, 0.5)
        } else {
            0.10
        };

        let mut s_lo = [0.0; 3];
        let mut s_hi = [0.0; 3];
        let mut center = [0.0; 3];
        for a in 0..3 {
            let a_lo = lo[a].min(hi[a]);
            let a_hi = lo[a].max(hi[a]);
            center[a] = 0.5 * (a_lo + a_hi);
            if free_axes[a] {
                let delta = a_hi - a_lo;
                s_lo[a] = a_lo + mu * delta;
                s_hi[a] = a_hi - mu * delta;
                if s_lo[a] > s_hi[a] {
                    s_lo[a] = center[a];
                    s_hi[a] = center[a];
                }
            } else {
                s_lo[a] = center[a];
                s_hi[a] = center[a];
            }
        }

        let avg_val = if self.val_count > 0 {
            self.sum_val / f64::from(self.val_count)
        } else {
            0.0
        };

        // If no valid gradient hyperplanes were accumulated, fall back cleanly
        // to the subspace center (guaranteed strictly inside [mu, 1-mu]^d).
        if self.grad_count == 0 {
            return QefSolution {
                pos: center,
                value: avg_val,
                error: 0.0,
            };
        }

        // Convert box and center into origin-shifted coordinates.
        let sh_lo = [
            s_lo[0] - self.origin[0],
            s_lo[1] - self.origin[1],
            s_lo[2] - self.origin[2],
        ];
        let sh_hi = [
            s_hi[0] - self.origin[0],
            s_hi[1] - self.origin[1],
            s_hi[2] - self.origin[2],
        ];
        let sh_center = [
            center[0] - self.origin[0],
            center[1] - self.origin[1],
            center[2] - self.origin[2],
        ];

        let mut fixed_val = sh_center;
        let sol = self.solve_recursive(
            &sh_lo,
            &sh_hi,
            &sh_center,
            avg_val,
            free_axes,
            &mut fixed_val,
        );

        let mut out_pos = [
            sol.pos[0] + self.origin[0],
            sol.pos[1] + self.origin[1],
            sol.pos[2] + self.origin[2],
        ];
        // Final ULP-safe clamp onto the shrunk box on free axes, exact on fixed.
        for a in 0..3 {
            if free_axes[a] {
                if !out_pos[a].is_finite() {
                    out_pos[a] = center[a];
                } else {
                    out_pos[a] = out_pos[a].clamp(s_lo[a], s_hi[a]);
                }
            } else {
                out_pos[a] = center[a];
            }
        }

        QefSolution {
            pos: out_pos,
            value: if sol.value.is_finite() {
                sol.value
            } else {
                avg_val
            },
            error: if sol.error.is_finite() {
                sol.error.max(0.0)
            } else {
                0.0
            },
        }
    }

    /// Recursive bounded solver over a subset of free axes in shifted coords.
    fn solve_recursive(
        &self,
        sh_lo: &[f64; 3],
        sh_hi: &[f64; 3],
        sh_center: &[f64; 3],
        avg_val: f64,
        free_axes: [bool; 3],
        fixed_val: &mut [f64; 3],
    ) -> QefSolution {
        let sol = self.solve_subspace(sh_center, avg_val, free_axes, fixed_val);

        // Check whether every free coordinate lies within the shrunk box
        // (with a tiny relative tolerance so exact boundary optima pass).
        let mut in_bounds = true;
        for a in 0..3 {
            if free_axes[a] {
                let tol = 1e-12 * (sh_hi[a] - sh_lo[a]).max(1.0);
                if !sol.pos[a].is_finite()
                    || sol.pos[a] < sh_lo[a] - tol
                    || sol.pos[a] > sh_hi[a] + tol
                {
                    in_bounds = false;
                    break;
                }
            }
        }
        if in_bounds {
            let mut clamped = sol.pos;
            for a in 0..3 {
                if free_axes[a] {
                    clamped[a] = clamped[a].clamp(sh_lo[a], sh_hi[a]);
                } else {
                    clamped[a] = fixed_val[a];
                }
            }
            let err = self.eval_residual(clamped, sol.value);
            return QefSolution {
                pos: clamped,
                value: sol.value,
                error: err,
            };
        }

        // Unconstrained solution is outside the shrunk box: constrain each
        // free axis in turn to its lower and upper shrunk bounds and pick the
        // best in-bounds candidate.
        let mut best: Option<QefSolution> = None;
        for a in 0..3 {
            if !free_axes[a] {
                continue;
            }
            let mut sub_free = free_axes;
            sub_free[a] = false;
            let saved = fixed_val[a];

            for bound in [sh_lo[a], sh_hi[a]] {
                fixed_val[a] = bound;
                let cand = self.solve_recursive(
                    sh_lo, sh_hi, sh_center, avg_val, sub_free, fixed_val,
                );
                if is_better_candidate(cand, best, sh_center) {
                    best = Some(cand);
                }
            }

            fixed_val[a] = saved;
        }

        best.unwrap_or(QefSolution {
            pos: *sh_center,
            value: avg_val,
            error: self.eval_residual(*sh_center, avg_val),
        })
    }

    /// Unconstrained pseudoinverse solve over `free_axes` plus `w` in shifted coords.
    fn solve_subspace(
        &self,
        sh_center: &[f64; 3],
        avg_val: f64,
        free_axes: [bool; 3],
        fixed_val: &[f64; 3],
    ) -> QefSolution {
        // Map reduced indices 0..d to spatial axes, and index d to w (col 3).
        let mut idx_map = [0usize; 4];
        let mut d = 0usize;
        for (a, &is_free) in free_axes.iter().enumerate() {
            if is_free {
                idx_map[d] = a;
                d += 1;
            }
        }
        idx_map[d] = 3; // w coordinate
        let m = d + 1;

        // Build reduced normal matrix M (m x m) and RHS after substituting
        // fixed spatial coordinates.
        let mut mat = [[0.0f64; 4]; 4];
        let mut rhs = [0.0f64; 4];
        for r in 0..m {
            let ri = idx_map[r];
            let mut b_r = self.atb[ri];
            for (a, &is_free) in free_axes.iter().enumerate() {
                if !is_free {
                    b_r -= self.ata[ri][a] * fixed_val[a];
                }
            }
            rhs[r] = b_r;
            for c in 0..m {
                mat[r][c] = self.ata[ri][idx_map[c]];
            }
        }

        // Special case d == 0: all spatial coordinates are fixed, solve 1x1 for w.
        if d == 0 {
            let w = if mat[0][0] > 1e-30 {
                rhs[0] / mat[0][0]
            } else {
                avg_val
            };
            let pos = *fixed_val;
            return QefSolution {
                pos,
                value: w,
                error: self.eval_residual(pos, w),
            };
        }

        // Eigendecompose the symmetric PSD matrix M (size m <= 4).
        let (evals, evecs) = jacobi_eigen(m, mat);
        let max_eval = evals[..m]
            .iter()
            .copied()
            .fold(0.0f64, f64::max);

        if !(max_eval > 1e-30) {
            let mut pos = *fixed_val;
            for r in 0..d {
                pos[idx_map[r]] = sh_center[idx_map[r]];
            }
            return QefSolution {
                pos,
                value: avg_val,
                error: self.eval_residual(pos, avg_val),
            };
        }

        let cutoff = max_eval * EIGENVALUE_CUTOFF_RELATIVE;

        // Check whether `w` (index `d`) has a non-trivial component in the
        // nullspace of `M`. When it does, the equations are consistent on the
        // zero-isosurface `w = 0` (planes, edges, wedges, 3-plane corners), so
        // we select the minimum-distance-to-center solution with `w = 0` inside
        // the nullspace without increasing residual error. When `w` is locked
        // by opposing planes (thin plates, slots, needles), `u_w_norm_sq ≈ 0`
        // and we project toward `(subspace_center, avg_value)` directly.
        let mut null_w_vec = [0.0f64; 4];
        let mut u_w_norm_sq = 0.0f64;
        for k in 0..m {
            if evals[k] <= cutoff {
                let u_k = evecs[d][k];
                u_w_norm_sq += u_k * u_k;
                for i in 0..m {
                    null_w_vec[i] += u_k * evecs[i][k];
                }
            }
        }

        let target_w = if u_w_norm_sq > NULLSPACE_W_TOL * NULLSPACE_W_TOL {
            0.0
        } else {
            avg_val
        };

        // Reference target q0 = (subspace_center_free, target_w).
        let mut q0 = [0.0f64; 4];
        for r in 0..d {
            q0[r] = sh_center[idx_map[r]];
        }
        q0[d] = target_w;

        // Shifted right-hand side: rhs - M * q0.
        let mut delta_rhs = [0.0f64; 4];
        for r in 0..m {
            let mut mq = 0.0;
            for c in 0..m {
                mq += mat[r][c] * q0[c];
            }
            delta_rhs[r] = rhs[r] - mq;
        }

        // Minimum-norm pseudoinverse update in the range space of M.
        let mut q = q0;
        for k in 0..m {
            if evals[k] > cutoff {
                let mut dot = 0.0;
                for i in 0..m {
                    dot += evecs[i][k] * delta_rhs[i];
                }
                let coeff = dot / evals[k];
                for i in 0..m {
                    q[i] += coeff * evecs[i][k];
                }
            }
        }

        // If `w` lies in the nullspace, move along `V_N u_w` (purely inside
        // the nullspace, leaving `M q` and residual invariant) to enforce w = 0
        // while staying closest to `subspace_center` in spatial coordinates.
        if u_w_norm_sq > NULLSPACE_W_TOL * NULLSPACE_W_TOL {
            let shift = q[d] / u_w_norm_sq;
            for i in 0..m {
                q[i] -= shift * null_w_vec[i];
            }
            q[d] = 0.0;
        }

        let mut pos = *fixed_val;
        for r in 0..d {
            pos[idx_map[r]] = q[r];
        }
        let w = q[d];
        let err = self.eval_residual(pos, w);
        QefSolution {
            pos,
            value: w,
            error: err,
        }
    }

    /// Evaluates the non-negative QEF residual `q^T A^T A q - 2 q^T A^T b + b^T b`
    /// in shifted coordinates.
    fn eval_residual(&self, sh_pos: [f64; 3], w: f64) -> f64 {
        let q = [sh_pos[0], sh_pos[1], sh_pos[2], w];
        let mut quad = 0.0;
        let mut lin = 0.0;
        for i in 0..4 {
            let mut row_dot = 0.0;
            for j in 0..4 {
                row_dot += self.ata[i][j] * q[j];
            }
            quad += q[i] * row_dot;
            lin += q[i] * self.atb[i];
        }
        (quad - 2.0 * lin + self.btb).max(0.0)
    }
}

/// Compares candidate solutions on constrained sub-faces/edges/corners:
/// prefers lowest residual, breaking near-ties by smaller `|w|` (closer to
/// the zero-isosurface) and then smaller squared distance to `center`.
fn is_better_candidate(
    cand: QefSolution,
    best: Option<QefSolution>,
    center: &[f64; 3],
) -> bool {
    let Some(cur) = best else {
        return true;
    };
    let tol = RESIDUAL_TIE_TOL * (1.0 + cur.error.min(cand.error));
    if cand.error + tol < cur.error {
        return true;
    }
    if cur.error + tol < cand.error {
        return false;
    }
    let cand_w = cand.value.abs();
    let cur_w = cur.value.abs();
    let w_tol = 1e-12 * (1.0 + cand_w.min(cur_w));
    if cand_w + w_tol < cur_w {
        return true;
    }
    if cur_w + w_tol < cand_w {
        return false;
    }
    dist_sq(cand.pos, *center) < dist_sq(cur.pos, *center)
}

#[inline]
fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

/// Cyclic Jacobi symmetric eigensolver for small (`n <= 4`) symmetric matrices.
///
/// Returns `(eigenvalues, eigenvectors)` where column `k` (`evecs[..n][k]`) is
/// the unit eigenvector corresponding to `evals[k]`.
pub(crate) fn jacobi_eigen(
    n: usize,
    mut a: [[f64; 4]; 4],
) -> ([f64; 4], [[f64; 4]; 4]) {
    let mut v = [[0.0f64; 4]; 4];
    for (i, row) in v.iter_mut().enumerate().take(n) {
        row[i] = 1.0;
    }

    const MAX_ITERS: usize = 64;
    for _ in 0..MAX_ITERS {
        // Find the largest off-diagonal entry in magnitude.
        let mut p = 0;
        let mut q = 1;
        let mut max_off = 0.0f64;
        for (i, row) in a.iter().enumerate().take(n) {
            for (j, &val) in row.iter().enumerate().take(n).skip(i + 1) {
                let abs_val = val.abs();
                if abs_val > max_off {
                    max_off = abs_val;
                    p = i;
                    q = j;
                }
            }
        }

        let max_diag = (0..n).map(|i| a[i][i].abs()).fold(0.0f64, f64::max);
        if max_off <= 1e-15 * max_diag.max(1e-300) {
            break;
        }

        let app = a[p][p];
        let aqq = a[q][q];
        let apq = a[p][q];

        let tau = (aqq - app) / (2.0 * apq);
        let t = if tau >= 0.0 {
            1.0 / (tau + (1.0 + tau * tau).sqrt())
        } else {
            -1.0 / (-tau + (1.0 + tau * tau).sqrt())
        };
        let c = 1.0 / (1.0 + t * t).sqrt();
        let s = t * c;

        // Update diagonal entries and zero out (p, q).
        a[p][p] = app - t * apq;
        a[q][q] = aqq + t * apq;
        a[p][q] = 0.0;
        a[q][p] = 0.0;

        // Update remaining rows/columns of A.
        for r in 0..n {
            if r != p && r != q {
                let arp = a[r][p];
                let arq = a[r][q];
                let new_rp = c * arp - s * arq;
                let new_rq = s * arp + c * arq;
                a[r][p] = new_rp;
                a[p][r] = new_rp;
                a[r][q] = new_rq;
                a[q][r] = new_rq;
            }
        }

        // Accumulate orthogonal eigenvector matrix V.
        for row in v.iter_mut().take(n) {
            let vrp = row[p];
            let vrq = row[q];
            row[p] = c * vrp - s * vrq;
            row[q] = s * vrp + c * vrq;
        }
    }

    let mut evals = [0.0f64; 4];
    for i in 0..n {
        evals[i] = a[i][i];
    }
    (evals, v)
}


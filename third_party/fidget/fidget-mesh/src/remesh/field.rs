//! Analytical implicit-surface oracle (`f(x), ∇f(x)`) for Stage 3 remeshing.
//!
//! Provides scale-invariant damped Newton projection onto smooth surfaces
//! `f(x) = 0` and exact 2-plane Gram-matrix Newton projection onto sharp CAD
//! crease curves.

use fidget_core::{
    eval::Function,
    render::{RenderHandle, RenderHints},
    shape::{BoundShape, Shape, ShapeBulkEval, ShapeBulkEvalError, ShapeVars},
    types::Grad,
};

#[inline]
pub(crate) fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
pub(crate) fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
pub(crate) fn norm3(a: [f64; 3]) -> f64 {
    dot3(a, a).sqrt()
}

#[inline]
pub(crate) fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
pub(crate) fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
pub(crate) fn scale3(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
pub(crate) fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    norm3(sub3(a, b))
}

#[inline]
pub(crate) fn dist_sq3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = sub3(a, b);
    dot3(d, d)
}

#[inline]
pub(crate) fn normalize3(a: [f64; 3]) -> Option<[f64; 3]> {
    let n = norm3(a);
    if n > 1e-12 && n.is_finite() {
        Some([a[0] / n, a[1] / n, a[2] / n])
    } else {
        None
    }
}

/// Evaluates `f(x)` and `∇f(x)` directly in world/model space (`mat = None`)
/// for a [`BoundShape`].
pub(crate) struct ImplicitOracle<'a, F: Function + RenderHints> {
    handle: RenderHandle<F>,
    vars: &'a ShapeVars<f32>,
    eval_grad: ShapeBulkEval<F::GradSliceEval>,
    tape_storage: Vec<F::TapeStorage>,
}

impl<'a, F: Function + RenderHints + Clone> ImplicitOracle<'a, F> {
    pub(crate) fn new(bound: &'a BoundShape<F, f32>) -> Self {
        Self {
            handle: RenderHandle::new(bound.shape().clone()),
            vars: bound.vars(),
            eval_grad: Shape::<F>::new_grad_slice_eval(),
            tape_storage: Vec::new(),
        }
    }

    /// Evaluates `(f(p), ∇f(p))` at a single world-space point `p`.
    #[inline]
    pub(crate) fn eval_grad(&mut self, p: [f64; 3]) -> Option<(f64, [f64; 3])> {
        let gx = [Grad::new(p[0] as f32, 1.0, 0.0, 0.0)];
        let gy = [Grad::new(p[1] as f32, 0.0, 1.0, 0.0)];
        let gz = [Grad::new(p[2] as f32, 0.0, 0.0, 1.0)];
        let out = match self.eval_grad.eval_raw(
            self.handle.g_tape(&mut self.tape_storage),
            &gx,
            &gy,
            &gz,
            None,
            ShapeBulkEval::<F::GradSliceEval>::var_value(self.vars),
        ) {
            Ok(v) => v[0],
            Err(
                ShapeBulkEvalError::MissingVar(..)
                | ShapeBulkEvalError::MismatchedVarSlices { .. },
            ) => unreachable!(),
        };
        let v = out.v as f64;
        let g = [out.dx as f64, out.dy as f64, out.dz as f64];
        if v.is_finite()
            && g[0].is_finite()
            && g[1].is_finite()
            && g[2].is_finite()
        {
            Some((v, g))
        } else {
            None
        }
    }

    /// Evaluates `(f(p), ∇f(p))` for a batch of world-space points.
    pub(crate) fn eval_grads_batch(
        &mut self,
        pts: &[[f64; 3]],
    ) -> Vec<Option<(f64, [f64; 3])>> {
        if pts.is_empty() {
            return Vec::new();
        }
        let mut gx = Vec::with_capacity(pts.len());
        let mut gy = Vec::with_capacity(pts.len());
        let mut gz = Vec::with_capacity(pts.len());
        for &p in pts {
            gx.push(Grad::new(p[0] as f32, 1.0, 0.0, 0.0));
            gy.push(Grad::new(p[1] as f32, 0.0, 1.0, 0.0));
            gz.push(Grad::new(p[2] as f32, 0.0, 0.0, 1.0));
        }
        let vals = match self.eval_grad.eval_raw(
            self.handle.g_tape(&mut self.tape_storage),
            &gx,
            &gy,
            &gz,
            None,
            ShapeBulkEval::<F::GradSliceEval>::var_value(self.vars),
        ) {
            Ok(v) => v,
            Err(
                ShapeBulkEvalError::MissingVar(..)
                | ShapeBulkEvalError::MismatchedVarSlices { .. },
            ) => unreachable!(),
        };
        vals.iter()
            .map(|g| {
                let v = g.v as f64;
                let gv = [g.dx as f64, g.dy as f64, g.dz as f64];
                if v.is_finite()
                    && gv[0].is_finite()
                    && gv[1].is_finite()
                    && gv[2].is_finite()
                {
                    Some((v, gv))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Scale-invariant first-order distance estimate `|f(p)| / |∇f(p)|`.
    #[inline]
    pub(crate) fn surf_dist(&mut self, p: [f64; 3]) -> Option<f64> {
        let (v, g) = self.eval_grad(p)?;
        let gn = norm3(g);
        if gn > 1e-9 && gn.is_finite() {
            Some(v.abs() / gn)
        } else {
            None
        }
    }

    /// Projects `p` onto the smooth implicit surface `f(x) = 0` via up to 3
    /// damped Newton steps `p <- p - (f(p) / |∇f(p)|^2) * ∇f(p)`, rejecting
    /// steps that invert the local gradient or displace beyond `max_dist`.
    pub(crate) fn project_to_surface(
        &mut self,
        p: [f64; 3],
        max_dist: f64,
    ) -> Option<[f64; 3]> {
        if !(max_dist > 0.0) {
            return Some(p);
        }
        let (mut f_cur, mut g_cur) = self.eval_grad(p)?;
        let mut gn_cur = norm3(g_cur);
        if !(gn_cur > 1e-9) {
            return None;
        }
        let u0 = scale3(g_cur, 1.0 / gn_cur);
        let mut err_cur = f_cur.abs() / gn_cur;
        let coord_scale = p[0]
            .abs()
            .max(p[1].abs())
            .max(p[2].abs())
            .max(max_dist);
        let tol = (1e-5 * max_dist).max(1e-6 * coord_scale);
        if err_cur <= tol {
            return Some(p);
        }

        let mut cur = p;
        for _ in 0..3 {
            let g2 = gn_cur * gn_cur;
            let raw_step = scale3(g_cur, -f_cur / g2);
            let step_len = err_cur;
            let step = if step_len > max_dist {
                scale3(raw_step, max_dist / step_len)
            } else {
                raw_step
            };

            let mut accepted = false;
            for &alpha in &[1.0_f64, 0.5, 0.25] {
                let cand = add3(cur, scale3(step, alpha));
                if dist3(cand, p) > max_dist {
                    continue;
                }
                let Some((f_next, g_next)) = self.eval_grad(cand) else {
                    continue;
                };
                let gn_next = norm3(g_next);
                if !(gn_next > 1e-9) {
                    continue;
                }
                let u_next = scale3(g_next, 1.0 / gn_next);
                if dot3(u_next, u0) < 0.5 {
                    continue;
                }
                let err_next = f_next.abs() / gn_next;
                if err_next < err_cur {
                    cur = cand;
                    f_cur = f_next;
                    g_cur = g_next;
                    gn_cur = gn_next;
                    err_cur = err_next;
                    accepted = true;
                    break;
                }
            }
            if !accepted || err_cur <= tol {
                break;
            }
        }

        if dist3(cur, p) <= max_dist && err_cur <= max_dist {
            Some(cur)
        } else {
            None
        }
    }

    /// Projects a crease point `p` onto the local 2-plane sharp-edge
    /// intersection formed by the two CAD faces meeting along the crease.
    ///
    /// - `n_a`, `n_b`: expected outward unit normals of the two incident faces.
    /// - `s_a`, `s_b`: unit in-face directions pointing away from the crease
    ///   into face A and face B respectively.
    /// - `probe_scale`: characteristic local edge length used to choose small
    ///   off-crease probe offsets.
    /// - `max_dist`: maximum allowed total displacement from `p`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn project_to_crease(
        &mut self,
        p: [f64; 3],
        n_a: [f64; 3],
        s_a: [f64; 3],
        n_b: [f64; 3],
        s_b: [f64; 3],
        probe_scale: f64,
        max_dist: f64,
    ) -> Option<[f64; 3]> {
        if !(max_dist > 0.0) || !(probe_scale > 0.0) {
            return None;
        }
        // Require linearly independent face normals (~> 8.6 deg).
        if norm3(cross3(n_a, n_b)) < 0.15 {
            return None;
        }

        let mut cur = p;
        let mut any_step = false;
        let delta_fracs = [0.08_f64, 0.03, 0.01];
        let coord_scale = p[0]
            .abs()
            .max(p[1].abs())
            .max(p[2].abs())
            .max(probe_scale);
        let min_probe = (1e-4 * probe_scale).max(2e-6 * coord_scale);
        let max_probe = (0.5 * max_dist).max(min_probe);
        let conv_tol = (1e-5 * probe_scale).max(1e-6 * coord_scale);

        for (iter, &frac) in delta_fracs.iter().enumerate() {
            let base_d = (frac * probe_scale).clamp(min_probe, max_probe);
            let tries: &[f64] = if iter == 0 {
                &[base_d, (2.5 * base_d).min(max_probe)]
            } else {
                &[base_d]
            };

            let mut step_done = false;
            for &d in tries {
                if !(d > 0.0) {
                    continue;
                }
                let q_a = add3(cur, scale3(s_a, d));
                let q_b = add3(cur, scale3(s_b, d));
                let (Some((fa, ga)), Some((fb, gb))) =
                    (self.eval_grad(q_a), self.eval_grad(q_b))
                else {
                    continue;
                };
                let (Some(ua), Some(ub)) = (normalize3(ga), normalize3(gb)) else {
                    continue;
                };
                // Verify each probe landed cleanly on its intended CAD face.
                if dot3(ua, n_a) < 0.6 || dot3(ub, n_b) < 0.6 {
                    continue;
                }
                let g12 = dot3(ua, ub);
                let det = 1.0 - g12 * g12;
                if !(det > 0.02) {
                    continue;
                }
                let gn_a = norm3(ga);
                let gn_b = norm3(gb);
                // First-order Taylor planes:
                //   ua . (cur + dp - q_a) = -fa / |ga|
                //   ub . (cur + dp - q_b) = -fb / |gb|
                let ra = -(fa / gn_a) + d * dot3(ua, s_a);
                let rb = -(fb / gn_b) + d * dot3(ub, s_b);
                let alpha = (ra - g12 * rb) / det;
                let beta = (rb - g12 * ra) / det;
                let dp = add3(scale3(ua, alpha), scale3(ub, beta));
                let dp_len = norm3(dp);
                if !dp_len.is_finite() {
                    continue;
                }
                let cand = add3(cur, dp);
                if dist3(cand, p) > max_dist {
                    continue;
                }
                cur = cand;
                any_step = true;
                step_done = true;
                if dp_len <= conv_tol {
                    return Some(cur);
                }
                break;
            }
            if !step_done {
                break;
            }
        }

        if any_step && dist3(cur, p) <= max_dist {
            Some(cur)
        } else {
            None
        }
    }
}

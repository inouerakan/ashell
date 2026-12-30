use serde::{Deserialize, Serialize};

/// Standard easing curves for duration-based transitions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EasingCurve {
    Linear,
    #[default]
    EaseOutCubic,
    EaseOutExpo,
    CubicBezier(f64, f64, f64, f64),
}

impl EasingCurve {
    /// Evaluates the easing curve for progress `t` (clamped to `0.0..=1.0`).
    /// Output may exceed `0.0..=1.0` for overshooting `CubicBezier` control points.
    pub fn sample(self, t: f64) -> f64 {
        if !t.is_finite() || t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }

        match self {
            Self::Linear => t,
            Self::EaseOutCubic => {
                let inv = 1.0 - t;
                1.0 - inv * inv * inv
            }
            Self::EaseOutExpo => 1.0 - 2.0_f64.powf(-10.0 * t),
            Self::CubicBezier(x1, y1, x2, y2) => {
                let x1 = x1.clamp(0.0, 1.0);
                let x2 = x2.clamp(0.0, 1.0);
                solve_cubic_bezier(x1, y1, x2, y2, t)
            }
        }
    }
}

/// Evaluates `B(u)` for 1D cubic Bezier with endpoints `(0, 1)` and interior controls `(p1, p2)`.
#[inline]
fn bezier_eval(p1: f64, p2: f64, u: f64) -> f64 {
    let a = 3.0 * p1 - 3.0 * p2 + 1.0;
    let b = 3.0 * p2 - 6.0 * p1;
    let c = 3.0 * p1;
    ((a * u + b) * u + c) * u
}

#[inline]
fn bezier_deriv(p1: f64, p2: f64, u: f64) -> f64 {
    let a = 3.0 * p1 - 3.0 * p2 + 1.0;
    let b = 3.0 * p2 - 6.0 * p1;
    let c = 3.0 * p1;
    (3.0 * a * u + 2.0 * b) * u + c
}

/// Solves `x(u) = target_x` via Newton-Raphson with bracketed bisection fallback,
/// then returns `y(u)`.
fn solve_cubic_bezier(x1: f64, y1: f64, x2: f64, y2: f64, target_x: f64) -> f64 {
    let mut u = target_x;
    for _ in 0..8 {
        let err = bezier_eval(x1, x2, u) - target_x;
        if err.abs() < 1e-7 {
            return bezier_eval(y1, y2, u);
        }
        let d = bezier_deriv(x1, x2, u);
        if d.abs() < 1e-6 {
            break;
        }
        let next = u - err / d;
        if !(0.0..=1.0).contains(&next) {
            break;
        }
        u = next;
    }

    // Guaranteed-convergent bisection fallback.
    let mut lo = 0.0;
    let mut hi = 1.0;
    u = target_x;
    for _ in 0..32 {
        let x = bezier_eval(x1, x2, u);
        if (x - target_x).abs() < 1e-7 {
            break;
        }
        if x < target_x {
            lo = u;
        } else {
            hi = u;
        }
        u = 0.5 * (lo + hi);
    }
    bezier_eval(y1, y2, u)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_curves_hit_endpoints_and_increase_monotonically() {
        let curves = [
            EasingCurve::Linear,
            EasingCurve::EaseOutCubic,
            EasingCurve::EaseOutExpo,
            EasingCurve::CubicBezier(0.22, 1.0, 0.36, 1.0),
        ];

        for curve in curves {
            assert_eq!(curve.sample(0.0), 0.0);
            assert_eq!(curve.sample(1.0), 1.0);
            assert_eq!(curve.sample(-0.5), 0.0);
            assert_eq!(curve.sample(1.5), 1.0);

            let mut prev = 0.0;
            for step in 1..=20 {
                let t = f64::from(step) / 20.0;
                let v = curve.sample(t);
                assert!(v >= prev - 1e-9, "curve {curve:?} went backwards at t={t}");
                prev = v;
            }
        }
    }

    #[test]
    fn ease_out_curves_start_faster_than_linear() {
        let mid = 0.25;
        assert!(EasingCurve::EaseOutCubic.sample(mid) > mid);
        assert!(EasingCurve::EaseOutExpo.sample(mid) > EasingCurve::EaseOutCubic.sample(mid));
    }

    #[test]
    fn cubic_bezier_matches_linear_and_supports_overshoot() {
        let lin = EasingCurve::CubicBezier(0.0, 0.0, 1.0, 1.0);
        for i in 0..=10 {
            let t = f64::from(i) / 10.0;
            assert!((lin.sample(t) - t).abs() < 1e-6);
        }

        // Back-out overshoot curve (y2 > 1.0)
        let back_out = EasingCurve::CubicBezier(0.34, 1.56, 0.64, 1.0);
        let peak = (1..100)
            .map(|i| back_out.sample(f64::from(i) / 100.0))
            .fold(0.0_f64, f64::max);
        assert!(peak > 1.05, "expected overshoot > 1.05, got {peak}");
    }
}

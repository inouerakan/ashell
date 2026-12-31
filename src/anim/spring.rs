use serde::{Deserialize, Serialize};

/// Maximum step delta time (1/30 s) to guarantee numerical stability even after a system stall.
pub const MAX_DT_SECS: f64 = 1.0 / 30.0;

/// Damped harmonic oscillator parameters matching Niri's spring parameterization.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpringParams {
    /// `< 1.0` = underdamped (organic bounce), `1.0` = critically damped, `> 1.0` = overdamped.
    pub damping_ratio: f64,
    /// Spring stiffness (`omega_0 = sqrt(stiffness)`). Typical range: `300.0..=1000.0`.
    pub stiffness: f64,
    /// Rest threshold: settles once `|pos - target| <= epsilon && |vel| <= epsilon`.
    pub epsilon: f64,
}

impl SpringParams {
    pub const fn new(damping_ratio: f64, stiffness: f64, epsilon: f64) -> Self {
        Self {
            damping_ratio,
            stiffness,
            epsilon,
        }
    }

    /// Snappy preset (responsive close transitions & quick interactions).
    pub const fn snappy() -> Self {
        Self::new(0.92, 460.0, 0.0002)
    }

    /// Slate Dark Soft Bento default preset (calm, precise indicator & cards).
    pub const fn bento() -> Self {
        Self::new(0.90, 360.0, 0.0002)
    }

    /// Gentle bouncy preset (alive yet calm, minimal overshoot).
    pub const fn bouncy() -> Self {
        Self::new(0.82, 340.0, 0.0002)
    }

    /// Soft plush preset (barely-there overshoot).
    pub const fn mochi() -> Self {
        Self::new(0.86, 310.0, 0.0002)
    }

    /// Critically damped silky preset (zero bounce, calm deceleration).
    pub const fn silky() -> Self {
        Self::new(1.00, 280.0, 0.0002)
    }

    pub fn sanitize(mut self) -> Self {
        if !self.damping_ratio.is_finite() {
            self.damping_ratio = Self::bento().damping_ratio;
        }
        self.damping_ratio = self.damping_ratio.clamp(0.1, 4.0);

        if !self.stiffness.is_finite() {
            self.stiffness = Self::bento().stiffness;
        }
        self.stiffness = self.stiffness.clamp(20.0, 5000.0);

        if !self.epsilon.is_finite() {
            self.epsilon = 0.0005;
        }
        self.epsilon = self.epsilon.clamp(1e-6, 0.1);
        self
    }
}

impl Default for SpringParams {
    fn default() -> Self {
        Self::bento()
    }
}

/// Closed-form analytical damped harmonic oscillator solver.
///
/// Exact at any refresh rate (60Hz–360Hz+) in `O(1)` time per frame and supports
/// seamless mid-flight target changes while preserving position and velocity momentum.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringSolver {
    params: SpringParams,
    position: f64,
    velocity: f64,
    target: f64,
    settled: bool,
}

impl SpringSolver {
    pub fn new(initial: f64, target: f64, params: SpringParams) -> Self {
        let params = params.sanitize();
        let settled = (initial - target).abs() <= params.epsilon;
        Self {
            params,
            position: if settled { target } else { initial },
            velocity: 0.0,
            target,
            settled,
        }
    }

    pub fn settled_at(value: f64, params: SpringParams) -> Self {
        Self {
            params: params.sanitize(),
            position: value,
            velocity: 0.0,
            target: value,
            settled: true,
        }
    }

    pub fn value(&self) -> f64 {
        self.position
    }

    #[allow(dead_code)]
    pub fn velocity(&self) -> f64 {
        self.velocity
    }

    #[allow(dead_code)]
    pub fn target(&self) -> f64 {
        self.target
    }

    pub fn is_settled(&self) -> bool {
        self.settled
    }

    /// Updates spring parameters without resetting position or velocity.
    pub fn set_params(&mut self, params: SpringParams) {
        self.params = params.sanitize();
    }

    /// Redirects the spring toward `new_target` while preserving current position and velocity.
    pub fn set_target(&mut self, new_target: f64) {
        self.target = new_target;
        if (self.position - new_target).abs() <= self.params.epsilon
            && self.velocity.abs() <= self.params.epsilon
        {
            self.position = new_target;
            self.velocity = 0.0;
            self.settled = true;
        } else {
            self.settled = false;
        }
    }

    /// Immediately snaps to `value` with zero velocity and marks settled.
    pub fn snap_to(&mut self, value: f64) {
        self.position = value;
        self.target = value;
        self.velocity = 0.0;
        self.settled = true;
    }

    /// Advances the oscillator by `raw_dt` seconds (clamped to `MAX_DT_SECS`) and returns
    /// the updated position.
    pub fn step(&mut self, raw_dt: f64) -> f64 {
        if self.settled {
            return self.position;
        }
        if !raw_dt.is_finite() || raw_dt <= 0.0 {
            return self.position;
        }

        let dt = raw_dt.min(MAX_DT_SECS);
        let x0 = self.position - self.target;
        let v0 = self.velocity;
        let omega = self.params.stiffness.sqrt();
        let zeta = self.params.damping_ratio;

        let (x, v) = if zeta < 1.0 - 1e-6 {
            // Underdamped: decays with sinusoidal oscillation.
            let omega_d = omega * (1.0 - zeta * zeta).sqrt();
            let decay = (-zeta * omega * dt).exp();
            let c1 = x0;
            let c2 = (v0 + zeta * omega * x0) / omega_d;
            let (sin_t, cos_t) = (omega_d * dt).sin_cos();

            let x = decay * (c1 * cos_t + c2 * sin_t);
            let v = decay
                * ((c2 * omega_d - c1 * zeta * omega) * cos_t
                    - (c1 * omega_d + c2 * zeta * omega) * sin_t);
            (x, v)
        } else if (zeta - 1.0).abs() <= 1e-6 {
            // Critically damped: fastest convergence without overshoot.
            let decay = (-omega * dt).exp();
            let c1 = x0;
            let c2 = v0 + omega * x0;

            let x = decay * (c1 + c2 * dt);
            let v = decay * (c2 - omega * (c1 + c2 * dt));
            (x, v)
        } else {
            // Overdamped: two real negative exponential roots.
            let s = (zeta * zeta - 1.0).sqrt();
            let r1 = -omega * (zeta - s);
            let r2 = -omega * (zeta + s);
            let diff = r1 - r2; // 2 * omega * s > 0
            let c1 = (v0 - r2 * x0) / diff;
            let c2 = (r1 * x0 - v0) / diff;
            let e1 = (r1 * dt).exp();
            let e2 = (r2 * dt).exp();

            let x = c1 * e1 + c2 * e2;
            let v = c1 * r1 * e1 + c2 * r2 * e2;
            (x, v)
        };

        let next_pos = self.target + x;
        let eps = self.params.epsilon;
        if (next_pos - self.target).abs() <= eps && v.abs() <= eps {
            self.position = self.target;
            self.velocity = 0.0;
            self.settled = true;
        } else {
            self.position = next_pos;
            self.velocity = v;
        }

        self.position
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simulate_until_settled(solver: &mut SpringSolver, dt: f64, max_secs: f64) -> (f64, f64) {
        let mut elapsed = 0.0;
        let mut peak = solver.value();
        while !solver.is_settled() && elapsed < max_secs {
            let v = solver.step(dt);
            if v > peak {
                peak = v;
            }
            elapsed += dt;
        }
        (elapsed, peak)
    }

    #[test]
    fn underdamped_spring_overshoots_and_converges() {
        let mut solver = SpringSolver::new(0.0, 1.0, SpringParams::new(0.7, 600.0, 0.0005));
        let (elapsed, peak) = simulate_until_settled(&mut solver, 1.0 / 120.0, 3.0);

        assert!(solver.is_settled(), "underdamped spring should settle");
        assert_eq!(solver.value(), 1.0);
        assert_eq!(solver.velocity(), 0.0);
        assert!(peak > 1.01, "expected slight overshoot, got peak={peak}");
        assert!(elapsed < 1.2, "expected fast settle, got {elapsed:.3}s");
    }

    #[test]
    fn critically_damped_spring_converges_without_overshoot() {
        let mut solver = SpringSolver::new(0.0, 1.0, SpringParams::new(1.0, 500.0, 0.0005));
        let (elapsed, peak) = simulate_until_settled(&mut solver, 1.0 / 120.0, 3.0);

        assert!(solver.is_settled());
        assert_eq!(solver.value(), 1.0);
        assert!(
            peak <= 1.0 + 1e-9,
            "critically damped must not overshoot, got {peak}"
        );
        assert!(elapsed < 1.2);
    }

    #[test]
    fn overdamped_spring_converges_monotonically_without_overshoot() {
        let mut solver = SpringSolver::new(0.0, 1.0, SpringParams::new(1.3, 500.0, 0.0005));
        let mut prev = solver.value();
        let mut elapsed = 0.0;
        while !solver.is_settled() && elapsed < 4.0 {
            let cur = solver.step(1.0 / 120.0);
            assert!(cur >= prev - 1e-12, "overdamped should be monotonic");
            assert!(cur <= 1.0 + 1e-9, "overdamped must not overshoot");
            prev = cur;
            elapsed += 1.0 / 120.0;
        }
        assert!(solver.is_settled());
        assert_eq!(solver.value(), 1.0);
    }

    #[test]
    fn mid_flight_reversal_preserves_momentum_and_settles_at_new_target() {
        let mut solver = SpringSolver::new(0.0, 1.0, SpringParams::bento());

        // Advance partway toward 1.0 so it has strong positive velocity.
        for _ in 0..8 {
            solver.step(1.0 / 120.0);
        }
        let pos_at_interrupt = solver.value();
        let vel_at_interrupt = solver.velocity();
        assert!(pos_at_interrupt > 0.1 && pos_at_interrupt < 0.9);
        assert!(vel_at_interrupt > 1.0);

        // Reverse target back to 0.0 mid-flight.
        solver.set_target(0.0);
        assert_eq!(solver.value(), pos_at_interrupt);
        assert_eq!(solver.velocity(), vel_at_interrupt);
        assert!(!solver.is_settled());

        // Because velocity was positive, the very next tiny step carries inertia slightly further
        // before smoothly turning around back to 0.0.
        let after_tiny_step = solver.step(1.0 / 240.0);
        assert!(
            after_tiny_step > pos_at_interrupt,
            "momentum should carry briefly before reversing"
        );

        let (elapsed, _) = simulate_until_settled(&mut solver, 1.0 / 120.0, 3.0);
        assert!(solver.is_settled());
        assert_eq!(solver.value(), 0.0);
        assert!(elapsed < 1.5);
    }

    #[test]
    fn clamps_large_dt_spikes_without_explosion() {
        let mut solver = SpringSolver::new(0.0, 1.0, SpringParams::bouncy());
        let pos = solver.step(5.0); // simulated 5s stall
        assert!(pos.is_finite());
        assert!(pos > 0.0 && pos < 1.5);
    }

    #[test]
    fn analytical_solution_is_consistent_across_refresh_rates() {
        let mut s60 = SpringSolver::new(0.0, 1.0, SpringParams::bento());
        let mut s240 = SpringSolver::new(0.0, 1.0, SpringParams::bento());

        for _ in 0..10 {
            s60.step(1.0 / 60.0);
        }
        for _ in 0..40 {
            s240.step(1.0 / 240.0);
        }
        assert!(
            (s60.value() - s240.value()).abs() < 1e-6,
            "60Hz={} vs 240Hz={}",
            s60.value(),
            s240.value()
        );
    }
}

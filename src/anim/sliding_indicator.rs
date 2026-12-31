use std::cell::RefCell;

use gtk4::glib;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use super::spring::{MAX_DT_SECS, SpringParams, SpringSolver};

/// Computes an elastically stretched horizontal span `[x, width]` proportional to `velocity_x`.
/// Stretching lags slightly behind the moving edge so the pill feels fluid while flying
/// across multiple items and snaps back cleanly as velocity approaches zero.
pub fn apply_velocity_stretch(
    x: f64,
    width: f64,
    velocity_x: f64,
    max_stretch_ratio: f64,
) -> (f32, f32) {
    let w = width.max(1.0);
    let ratio = max_stretch_ratio.clamp(0.0, 0.45);
    if ratio <= 1e-4 || velocity_x.abs() < 1.0 {
        return (x as f32, w as f32);
    }

    // Scale pixels/sec smoothly into stretch pixels, capped at `ratio * width`.
    let stretch = (velocity_x.abs() * 0.014).min(w * ratio);
    let (draw_x, draw_w) = if velocity_x > 0.0 {
        // Moving right: trail slightly behind left edge, lead slightly ahead of right edge.
        (x - stretch * 0.7, w + stretch)
    } else {
        // Moving left: lead slightly ahead of left edge, trail behind right edge.
        (x - stretch * 0.3, w + stretch)
    };
    (draw_x as f32, draw_w as f32)
}

struct IndicatorState {
    enabled: bool,
    visible: bool,
    initialized: bool,
    spring_params: SpringParams,
    max_stretch: f64,
    speed_multiplier: f64,
    corner_radius_cap: f32,
    x: SpringSolver,
    y: SpringSolver,
    w: SpringSolver,
    h: SpringSolver,
    target_widget: Option<glib::WeakRef<gtk4::Widget>>,
    last_frame_time_us: Option<i64>,
    tick_id: Option<gtk4::TickCallbackId>,
}

impl Default for IndicatorState {
    fn default() -> Self {
        let p = SpringParams::snappy();
        Self {
            enabled: true,
            visible: false,
            initialized: false,
            spring_params: p,
            max_stretch: 0.16,
            speed_multiplier: 1.0,
            corner_radius_cap: 9999.0,
            x: SpringSolver::settled_at(0.0, p),
            y: SpringSolver::settled_at(0.0, p),
            w: SpringSolver::settled_at(0.0, p),
            h: SpringSolver::settled_at(0.0, p),
            target_widget: None,
            last_frame_time_us: None,
            tick_id: None,
        }
    }
}

impl IndicatorState {
    fn is_settled(&self) -> bool {
        self.x.is_settled() && self.y.is_settled() && self.w.is_settled() && self.h.is_settled()
    }

    fn set_spring_params(&mut self, p: SpringParams) {
        self.spring_params = p.sanitize();
        // Use pixel-appropriate epsilon (0.15px) so pixel springs settle crisply without lingering.
        let px_params = SpringParams::new(
            self.spring_params.damping_ratio,
            self.spring_params.stiffness,
            0.15,
        );
        self.x.set_params(px_params);
        self.y.set_params(px_params);
        self.w.set_params(px_params);
        self.h.set_params(px_params);
    }

    fn snap_rect(&mut self, rx: f64, ry: f64, rw: f64, rh: f64) {
        self.x.snap_to(rx);
        self.y.snap_to(ry);
        self.w.snap_to(rw);
        self.h.snap_to(rh);
        self.initialized = true;
        self.visible = rw > 0.5 && rh > 0.5;
    }

    fn retarget_rect(&mut self, rx: f64, ry: f64, rw: f64, rh: f64, instant: bool) {
        if rw <= 0.5 || rh <= 0.5 {
            return;
        }
        let px_params = SpringParams::new(
            self.spring_params.damping_ratio,
            self.spring_params.stiffness,
            0.15,
        );
        self.x.set_params(px_params);
        self.y.set_params(px_params);
        self.w.set_params(px_params);
        self.h.set_params(px_params);

        if instant || !self.initialized || !self.visible {
            self.snap_rect(rx, ry, rw, rh);
        } else {
            self.x.set_target(rx);
            self.y.set_target(ry);
            self.w.set_target(rw);
            self.h.set_target(rh);
            self.visible = true;
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SlidingIndicator {
        pub(super) child: RefCell<Option<gtk4::Widget>>,
        pub(super) state: RefCell<IndicatorState>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SlidingIndicator {
        const NAME: &'static str = "ShellieSlidingIndicator";
        type Type = super::SlidingIndicator;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
            klass.set_css_name("sliding-indicator");
        }
    }

    impl ObjectImpl for SlidingIndicator {
        fn dispose(&self) {
            if let Ok(mut state) = self.state.try_borrow_mut()
                && let Some(id) = state.tick_id.take()
            {
                id.remove();
                crate::anim::shader::record_tick_stopped();
            }
            if let Some(child) = self.child.borrow_mut().take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for SlidingIndicator {
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);

            // Keep pill aligned after layout changes (e.g. window resize or new workspace button).
            if self.sync_target_bounds(true) {
                self.obj().start_tick_loop();
            }
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            // Re-verify target bounds right before painting so class-driven width changes
            // (e.g. focused workspace growing to `active_width_px`) never leave the pill off-center.
            self.sync_target_bounds(false);

            let draw_pill = {
                let Ok(state) = self.state.try_borrow() else {
                    return;
                };
                if state.enabled && state.visible {
                    let (dx, dw) = apply_velocity_stretch(
                        state.x.value(),
                        state.w.value(),
                        state.x.velocity(),
                        state.max_stretch,
                    );
                    let (dy, dh) = apply_velocity_stretch(
                        state.y.value(),
                        state.h.value(),
                        state.y.velocity(),
                        state.max_stretch,
                    );
                    Some((dx, dy, dw.max(1.0), dh.max(1.0), state.corner_radius_cap))
                } else {
                    None
                }
            };

            // 1. Paint the sliding pill BEHIND the child buttons using the live CSS `color` token.
            if let Some((dx, dy, dw, dh, cap)) = draw_pill
                && dw > 0.5
                && dh > 0.5
            {
                let rgba = self.obj().color();
                let rect = graphene::Rect::new(dx, dy, dw, dh);
                let radius = (dh * 0.5).min(dw * 0.5).min(cap);
                let rounded = gsk::RoundedRect::from_rect(rect, radius);
                snapshot.push_rounded_clip(&rounded);
                snapshot.append_color(&rgba, &rect);
                snapshot.pop();
            }

            // 2. Paint the buttons strip cleanly on top.
            if let Some(child) = self.child.borrow().as_ref() {
                self.obj().snapshot_child(child, snapshot);
            }
        }
    }

    impl SlidingIndicator {
        fn sync_target_bounds(&self, allow_start_tick: bool) -> bool {
            let target = self
                .state
                .try_borrow()
                .ok()
                .and_then(|s| s.target_widget.as_ref().and_then(|w| w.upgrade()));
            let Some(btn) = target else {
                return false;
            };
            let Some(bounds) = btn.compute_bounds(&*self.obj()) else {
                return false;
            };
            let bx = f64::from(bounds.x());
            let by = f64::from(bounds.y());
            let bw = f64::from(bounds.width());
            let bh = f64::from(bounds.height());
            if bw <= 0.5 || bh <= 0.5 {
                return false;
            }
            let Ok(mut state) = self.state.try_borrow_mut() else {
                return false;
            };
            if !state.enabled {
                return false;
            }
            if !state.initialized {
                state.snap_rect(bx, by, bw, bh);
                return false;
            }
            if state.is_settled() {
                let dx = (state.x.value() - bx).abs();
                let dy = (state.y.value() - by).abs();
                let dw = (state.w.value() - bw).abs();
                let dh = (state.h.value() - bh).abs();
                if dx > 0.25 || dy > 0.25 || dw > 0.25 || dh > 0.25 {
                    state.snap_rect(bx, by, bw, bh);
                }
                false
            } else {
                state.x.set_target(bx);
                state.y.set_target(by);
                state.w.set_target(bw);
                state.h.set_target(bh);
                if state.tick_id.is_none() && !allow_start_tick {
                    state.snap_rect(bx, by, bw, bh);
                    false
                } else {
                    state.tick_id.is_none()
                }
            }
        }
    }
}

glib::wrapper! {
    /// Custom GTK4 container that draws a spring-animated pill indicator behind its child
    /// strip (workspace pills or folder tabs) with elastic velocity stretch and 0% idle CPU.
    pub struct SlidingIndicator(ObjectSubclass<imp::SlidingIndicator>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Default for SlidingIndicator {
    fn default() -> Self {
        Self::new()
    }
}

impl SlidingIndicator {
    pub fn new() -> Self {
        let obj: Self = glib::Object::new();
        obj.add_css_class("sliding-indicator");
        obj
    }

    pub fn set_child(&self, child: Option<&impl IsA<gtk4::Widget>>) {
        let imp = self.imp();
        if let Some(old) = imp.child.borrow_mut().take() {
            old.unparent();
        }
        if let Some(new_child) = child {
            let widget: gtk4::Widget = new_child.clone().upcast();
            widget.set_parent(self);
            *imp.child.borrow_mut() = Some(widget);
        }
    }

    pub fn configure(
        &self,
        enabled: bool,
        spring: SpringParams,
        stretch: f64,
        speed_multiplier: f64,
        pill_radius: i32,
    ) {
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            state.enabled = enabled;
            state.set_spring_params(spring);
            state.max_stretch = stretch.clamp(0.0, 0.45);
            state.speed_multiplier = speed_multiplier.clamp(0.25, 4.0);
            state.corner_radius_cap = (pill_radius.max(0)) as f32;
            if !enabled {
                if let Some(id) = state.tick_id.take() {
                    id.remove();
                    crate::anim::shader::record_tick_stopped();
                }
                state.visible = false;
            }
        }
        self.queue_draw();
    }

    pub fn is_enabled(&self) -> bool {
        self.imp()
            .state
            .try_borrow()
            .is_ok_and(|s| s.enabled)
    }

    /// Moves the indicator smoothly to `target` (or hides it when `None`).
    pub fn set_target(&self, target: Option<&impl IsA<gtk4::Widget>>, instant: bool) {
        let Some(target_ref) = target else {
            if let Ok(mut state) = self.imp().state.try_borrow_mut() {
                state.target_widget = None;
                state.visible = false;
                if let Some(id) = state.tick_id.take() {
                    id.remove();
                    crate::anim::shader::record_tick_stopped();
                }
            }
            self.queue_draw();
            return;
        };

        let target_widget: gtk4::Widget = target_ref.clone().upcast();
        let enabled = {
            let Ok(mut state) = self.imp().state.try_borrow_mut() else {
                return;
            };
            state.target_widget = Some(target_widget.downgrade());
            state.enabled
        };

        if !enabled {
            return;
        }

        if let Some(bounds) = target_widget.compute_bounds(self)
            && bounds.width() > 0.5
            && bounds.height() > 0.5
        {
            self.apply_target_bounds(bounds, instant);
        } else {
            // Widget not yet allocated; measure right after GTK layout pass.
            let this = self.clone();
            let weak_target = target_widget.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(btn) = weak_target.upgrade()
                    && let Some(bounds) = btn.compute_bounds(&this)
                    && bounds.width() > 0.5
                    && bounds.height() > 0.5
                {
                    this.apply_target_bounds(bounds, instant);
                }
            });
        }
    }

    /// Clears initialization so the next target snaps instead of flying in from an old layout.
    pub fn reset(&self) {
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            if let Some(id) = state.tick_id.take() {
                id.remove();
                super::shader::record_tick_stopped();
            }
            state.initialized = false;
            state.visible = false;
            state.target_widget = None;
            state.last_frame_time_us = None;
        }
        self.queue_draw();
    }

    fn apply_target_bounds(&self, bounds: graphene::Rect, instant: bool) {
        let needs_tick = {
            let Ok(mut state) = self.imp().state.try_borrow_mut() else {
                return;
            };
            if !state.enabled {
                return;
            }
            state.retarget_rect(
                f64::from(bounds.x()),
                f64::from(bounds.y()),
                f64::from(bounds.width()),
                f64::from(bounds.height()),
                instant,
            );
            !state.is_settled() && state.tick_id.is_none()
        };

        self.queue_draw();
        if needs_tick {
            self.start_tick_loop();
        }
    }

    fn start_tick_loop(&self) {
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            if state.tick_id.is_some() {
                return;
            }
            state.last_frame_time_us = None;
        }

        let tick_id = self.add_tick_callback(|widget, frame_clock| {
            let now_us = frame_clock.frame_time();
            let settled = {
                let Ok(mut state) = widget.imp().state.try_borrow_mut() else {
                    return glib::ControlFlow::Continue;
                };

                let raw_dt = match state.last_frame_time_us {
                    Some(prev) if now_us > prev => (now_us - prev) as f64 / 1_000_000.0,
                    Some(_) => 0.0,
                    None => 1.0 / 120.0,
                };
                state.last_frame_time_us = Some(now_us);
                let dt = (raw_dt * state.speed_multiplier).min(MAX_DT_SECS);

                state.x.step(dt);
                state.y.step(dt);
                state.w.step(dt);
                state.h.step(dt);

                if state.is_settled() {
                    state.tick_id = None;
                    state.last_frame_time_us = None;
                    super::shader::record_tick_stopped();
                    true
                } else {
                    false
                }
            };

            widget.queue_draw();

            if settled {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });

        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            state.tick_id = Some(tick_id);
            super::shader::record_tick_started();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn velocity_stretch_expands_proportionally_and_respects_cap() {
        // Stationary: no stretch
        let (x0, w0) = apply_velocity_stretch(40.0, 30.0, 0.0, 0.16);
        assert_eq!(x0, 40.0);
        assert_eq!(w0, 30.0);

        // Moving right fast: capped at 16% of width (4.8px), trails left edge
        let (xr, wr) = apply_velocity_stretch(40.0, 30.0, 2000.0, 0.16);
        assert!((wr - 34.8).abs() < 1e-3, "wr={wr}");
        assert!(xr < 40.0, "moving right should trail left edge, got {xr}");

        // Moving left fast: also capped at 16% of width
        let (xl, wl) = apply_velocity_stretch(40.0, 30.0, -2000.0, 0.16);
        assert!((wl - 34.8).abs() < 1e-3, "wl={wl}");
        assert!(xl < 40.0);

        // Vertical axis uses the exact same stretch formula (velocity_y for side bars)
        let (yd, hd) = apply_velocity_stretch(20.0, 28.0, 2000.0, 0.16);
        assert!((hd - (28.0 * 1.16)).abs() < 1e-3, "hd={hd}");
        assert!(yd < 20.0, "moving down should trail top edge, got {yd}");
        let (yu, hu) = apply_velocity_stretch(20.0, 28.0, -2000.0, 0.16);
        assert!((hu - (28.0 * 1.16)).abs() < 1e-3, "hu={hu}");
        assert!(yu < 20.0);
    }

    #[test]
    fn indicator_state_snaps_on_first_target_and_springs_on_subsequent_moves() {
        let mut st = IndicatorState::default();
        st.retarget_rect(10.0, 2.0, 28.0, 24.0, false);
        assert!(st.initialized);
        assert!(st.visible);
        assert!(st.is_settled());
        assert_eq!(st.x.value(), 10.0);

        // Second move animates smoothly instead of snapping
        st.retarget_rect(70.0, 2.0, 36.0, 24.0, false);
        assert!(!st.is_settled());
        let mut steps = 0;
        while !st.is_settled() && steps < 400 {
            st.x.step(1.0 / 120.0);
            st.y.step(1.0 / 120.0);
            st.w.step(1.0 / 120.0);
            st.h.step(1.0 / 120.0);
            steps += 1;
        }
        assert!(st.is_settled());
        assert_eq!(st.x.value(), 70.0);
        assert_eq!(st.w.value(), 36.0);
    }
}

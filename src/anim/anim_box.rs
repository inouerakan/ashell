use std::cell::RefCell;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::gsk;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use super::easing::EasingCurve;
use super::shader::{self, ShaderUniforms, TransientShaderView};
use super::spring::{MAX_DT_SECS, SpringParams, SpringSolver};
use super::{AnimMotion, AnimTransformSpec, ResolvedPanelAnim, SlideEdge};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AnimPhase {
    #[default]
    Closed,
    Opening,
    Open,
    Closing,
}

#[derive(Clone, Default)]
enum ShaderMode {
    #[default]
    Inactive,
    PendingCapture {
        source: String,
        label: String,
        direction: i32,
        wait_frames: u8,
    },
    Active {
        view: TransientShaderView,
        direction: i32,
        logical_size: (f32, f32),
        elapsed_secs: f32,
    },
}

#[derive(Debug, Clone, Copy)]
enum ProgressDriver {
    Spring(SpringSolver),
    Timed {
        curve: EasingCurve,
        start: f64,
        target: f64,
        duration_secs: f64,
        elapsed_secs: f64,
        current: f64,
        settled: bool,
    },
}

impl Default for ProgressDriver {
    fn default() -> Self {
        Self::Spring(SpringSolver::settled_at(0.0, SpringParams::bento()))
    }
}

impl ProgressDriver {
    fn value(&self) -> f64 {
        match *self {
            Self::Spring(ref s) => s.value(),
            Self::Timed { current, .. } => current,
        }
    }

    fn is_settled(&self) -> bool {
        match *self {
            Self::Spring(ref s) => s.is_settled(),
            Self::Timed { settled, .. } => settled,
        }
    }

    /// Redirects the driver toward `target` while preserving momentum (for springs)
    /// or smoothly interpolating from the current progress (for easing curves).
    fn retarget(&mut self, target: f64, motion: AnimMotion) {
        let cur = self.value();
        match (self, motion) {
            (Self::Spring(solver), AnimMotion::Spring(params)) => {
                solver.set_params(params);
                solver.set_target(target);
            }
            (slot, AnimMotion::Spring(params)) => {
                let mut solver = SpringSolver::new(cur, target, params);
                solver.set_target(target);
                *slot = Self::Spring(solver);
            }
            (slot, AnimMotion::Timed { curve, duration_secs }) => {
                let dist = (target - cur).abs();
                if dist <= 1e-5 || duration_secs <= 1e-5 {
                    *slot = Self::Timed {
                        curve,
                        start: target,
                        target,
                        duration_secs: 0.0,
                        elapsed_secs: 0.0,
                        current: target,
                        settled: true,
                    };
                } else {
                    let scaled_dur = (duration_secs * dist.clamp(0.25, 1.0)).max(0.02);
                    *slot = Self::Timed {
                        curve,
                        start: cur,
                        target,
                        duration_secs: scaled_dur,
                        elapsed_secs: 0.0,
                        current: cur,
                        settled: false,
                    };
                }
            }
        }
    }

    fn snap_to(&mut self, value: f64) {
        match self {
            Self::Spring(s) => s.snap_to(value),
            Self::Timed {
                start,
                target,
                elapsed_secs,
                duration_secs,
                current,
                settled,
                ..
            } => {
                *start = value;
                *target = value;
                *elapsed_secs = *duration_secs;
                *current = value;
                *settled = true;
            }
        }
    }

    fn step(&mut self, dt_secs: f64) -> f64 {
        let dt = dt_secs.clamp(0.0, MAX_DT_SECS);
        match self {
            Self::Spring(s) => s.step(dt),
            Self::Timed {
                curve,
                start,
                target,
                duration_secs,
                elapsed_secs,
                current,
                settled,
            } => {
                if *settled {
                    return *current;
                }
                *elapsed_secs += dt;
                if *duration_secs <= 1e-6 || *elapsed_secs >= *duration_secs {
                    *current = *target;
                    *settled = true;
                } else {
                    let t = (*elapsed_secs / *duration_secs).clamp(0.0, 1.0);
                    let eased = curve.sample(t);
                    *current = *start + (*target - *start) * eased;
                }
                *current
            }
        }
    }
}

#[derive(Clone)]
struct CachedSnapshot {
    texture: gdk::Texture,
    bounds: graphene::Rect,
    widget_size: (i32, i32),
    scale: f64,
}

struct AnimBoxState {
    phase: AnimPhase,
    driver: ProgressDriver,
    panel_anim: ResolvedPanelAnim,
    active_spec: AnimTransformSpec,
    shader_mode: ShaderMode,
    cache_on_open: bool,
    cache_on_close: bool,
    cached_snapshot: Option<CachedSnapshot>,
    fixed_width: Option<i32>,
    max_width: Option<i32>,
    last_frame_time_us: Option<i64>,
    slow_frame_streak: u8,
    tick_id: Option<gtk4::TickCallbackId>,
    on_opened: Option<Rc<dyn Fn()>>,
    on_closed: Option<Rc<dyn Fn()>>,
}

impl AnimBoxState {
    fn stop_tick(&mut self) {
        if let Some(id) = self.tick_id.take() {
            id.remove();
            shader::record_tick_stopped();
        }
        self.last_frame_time_us = None;
        self.slow_frame_streak = 0;
    }
}

impl Default for AnimBoxState {
    fn default() -> Self {
        let panel_anim = ResolvedPanelAnim::default();
        let active_spec = panel_anim.open.clone();
        Self {
            phase: AnimPhase::Closed,
            driver: ProgressDriver::default(),
            active_spec,
            panel_anim,
            shader_mode: ShaderMode::Inactive,
            cache_on_open: true,
            cache_on_close: true,
            cached_snapshot: None,
            fixed_width: None,
            max_width: None,
            last_frame_time_us: None,
            slow_frame_streak: 0,
            tick_id: None,
            on_opened: None,
            on_closed: None,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct AnimBox {
        pub(super) child: RefCell<Option<gtk4::Widget>>,
        pub(super) state: RefCell<AnimBoxState>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AnimBox {
        const NAME: &'static str = "ShellieAnimBox";
        type Type = super::AnimBox;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("anim-box");
        }
    }

    impl ObjectImpl for AnimBox {
        fn dispose(&self) {
            let active_shader = if let Ok(mut state) = self.state.try_borrow_mut() {
                state.stop_tick();
                state.cached_snapshot = None;
                match std::mem::take(&mut state.shader_mode) {
                    ShaderMode::Active { view, .. } => Some(view),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(view) = active_shader {
                view.teardown();
            }
            if let Some(child) = self.child.borrow_mut().take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for AnimBox {
        fn measure(&self, orientation: gtk4::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (fixed_w, max_w) = self
                .state
                .try_borrow()
                .map(|s| (s.fixed_width, s.max_width))
                .unwrap_or((None, None));
            if orientation == gtk4::Orientation::Horizontal
                && let Some(w) = fixed_w
            {
                return (w, w, -1, -1);
            }
            let effective_for_size = if orientation == gtk4::Orientation::Vertical {
                if let Some(w) = fixed_w {
                    w
                } else if let Some(mw) = max_w {
                    if for_size > 0 { for_size.min(mw) } else { mw }
                } else {
                    for_size
                }
            } else {
                for_size
            };
            let (min, nat, min_b, nat_b) = if let Some(child) = self.child.borrow().as_ref()
                && child.should_layout()
            {
                child.measure(orientation, effective_for_size)
            } else {
                (0, 0, -1, -1)
            };
            if orientation == gtk4::Orientation::Horizontal {
                let (c_min, c_nat) = clamp_horizontal_measure(min, nat, fixed_w, max_w);
                (c_min, c_nat, min_b, nat_b)
            } else {
                (min, nat, min_b, nat_b)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Ok(mut state) = self.state.try_borrow_mut()
                && state
                    .cached_snapshot
                    .as_ref()
                    .is_some_and(|c| c.widget_size != (width, height))
            {
                state.cached_snapshot = None;
            }
            if let Some(child) = self.child.borrow().as_ref()
                && child.should_layout()
            {
                child.allocate(width, height, baseline, None);
            }
            // Keep transient shader GLArea allocated to fill AnimBox when active.
            let active_gl = self.state.try_borrow().ok().and_then(|s| match &s.shader_mode {
                ShaderMode::Active { view, .. } => Some(view.widget().clone()),
                _ => None,
            });
            if let Some(gl_area) = active_gl
                && gl_area.should_layout()
            {
                gl_area.allocate(width, height, baseline, None);
            }
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let child = match self.child.borrow().clone() {
                Some(c) => c,
                None => return,
            };

            let (progress, spec, settled, phase, shader_mode, cache_allowed, existing_cache) = {
                let Ok(guard) = self.state.try_borrow() else {
                    self.obj().snapshot_child(&child, snapshot);
                    return;
                };
                let allowed = match guard.phase {
                    AnimPhase::Opening => guard.cache_on_open,
                    AnimPhase::Closing => guard.cache_on_close,
                    _ => false,
                };
                (
                    guard.driver.value() as f32,
                    guard.active_spec.clone(),
                    guard.driver.is_settled(),
                    guard.phase,
                    guard.shader_mode.clone(),
                    allowed,
                    guard.cached_snapshot.clone(),
                )
            };

            // While capturing the initial open snapshot, keep child invisible to avoid a 1-frame flash.
            match shader_mode {
                ShaderMode::PendingCapture { .. } => return,
                ShaderMode::Active { view, .. } => {
                    self.obj().snapshot_child(view.widget(), snapshot);
                    return;
                }
                ShaderMode::Inactive => {}
            }

            // Zero-overhead fast path when settled at the open identity state.
            if settled && phase == AnimPhase::Open && (progress - 1.0).abs() <= 1e-4 {
                self.obj().snapshot_child(&child, snapshot);
                return;
            }

            let opacity =
                (spec.from_opacity + (1.0 - spec.from_opacity) * progress).clamp(0.0, 1.0);
            if opacity <= 0.0005 {
                return;
            }

            let inv = 1.0 - progress;
            let w = self.obj().width() as f32;
            let h = self.obj().height() as f32;

            let (base_tx, base_ty) = match spec.slide_edge {
                Some(SlideEdge::Top) => (spec.from_tx, -(h.max(120.0))),
                Some(SlideEdge::Bottom) => (spec.from_tx, h.max(120.0)),
                Some(SlideEdge::Left) => (-(w.max(160.0)), spec.from_ty),
                Some(SlideEdge::Right) => (w.max(160.0), spec.from_ty),
                Some(SlideEdge::Auto) | None => (spec.from_tx, spec.from_ty),
            };

            let tx = base_tx * inv;
            let ty = base_ty * inv;
            let sx = (1.0 + (spec.from_scale_x - 1.0) * inv).max(0.05);
            let sy = (1.0 + (spec.from_scale_y - 1.0) * inv).max(0.05);
            let rx = spec.from_rotate_x * inv;
            let rz = spec.from_rotate_z * inv;
            let persp = spec.perspective;

            let needs_translate = tx.abs() > 0.01 || ty.abs() > 0.01;
            let needs_pivot = (sx - 1.0).abs() > 0.0005
                || (sy - 1.0).abs() > 0.0005
                || rx.abs() > 0.01
                || rz.abs() > 0.01;
            let needs_opacity = opacity < 0.9995;

            if !needs_translate && !needs_pivot && !needs_opacity {
                self.obj().snapshot_child(&child, snapshot);
                return;
            }

            snapshot.save();

            if needs_translate || needs_pivot {
                let mut transform = gsk::Transform::new();
                if needs_translate {
                    transform = transform.translate(&graphene::Point::new(tx, ty));
                }
                if needs_pivot {
                    let px = w * spec.origin_x;
                    let py = h * spec.origin_y;
                    transform = transform.translate(&graphene::Point::new(px, py));
                    if persp > 1.0 && rx.abs() > 0.01 {
                        transform = transform.perspective(persp);
                        transform = transform.rotate_3d(rx, &graphene::Vec3::x_axis());
                    }
                    if rz.abs() > 0.01 {
                        transform = transform.rotate(rz);
                    }
                    if (sx - 1.0).abs() > 0.0005 || (sy - 1.0).abs() > 0.0005 {
                        transform = transform.scale(sx, sy);
                    }
                    transform = transform.translate(&graphene::Point::new(-px, -py));
                }
                snapshot.transform(Some(&transform));
            }

            if needs_opacity {
                snapshot.push_opacity(f64::from(opacity));
            }

            // Use a pure-GPU VRAM texture snapshot while animating Opening/Closing so panels
            // containing many `GtkPicture` + `overflow: hidden` rounded clips render as ONE
            // textured quad per frame (zero CPU readback, zero nested offscreen FBO passes).
            let draw_cached = if cache_allowed && !settled && w > 1.0 && h > 1.0 {
                let wi = self.obj().width();
                let hi = self.obj().height();
                let scale = self
                    .obj()
                    .native()
                    .and_then(|n| n.surface())
                    .map_or(f64::from(self.obj().scale_factor().max(1)), |s| s.scale())
                    .max(1.0);

                if let Some(cached) = existing_cache
                    && cached.widget_size == (wi, hi)
                    && (cached.scale - scale).abs() < 0.01
                {
                    Some(cached)
                } else if let Some(renderer) = self.obj().native().and_then(|n| n.renderer()) {
                    let sub_snap = gtk4::Snapshot::new();
                    if (scale - 1.0).abs() > 0.01 {
                        sub_snap.scale(scale as f32, scale as f32);
                    }
                    self.obj().snapshot_child(&child, &sub_snap);
                    if let Some(node) = sub_snap.to_node() {
                        let vw = (w * scale as f32).ceil().max(1.0);
                        let vh = (h * scale as f32).ceil().max(1.0);
                        let viewport = graphene::Rect::new(0.0, 0.0, vw, vh);
                        let bounds = graphene::Rect::new(
                            0.0,
                            0.0,
                            vw / scale as f32,
                            vh / scale as f32,
                        );
                        let texture = renderer.render_texture(&node, Some(&viewport));
                        let cached = CachedSnapshot {
                            texture,
                            bounds,
                            widget_size: (wi, hi),
                            scale,
                        };
                        if let Ok(mut guard) = self.state.try_borrow_mut()
                            && matches!(guard.phase, AnimPhase::Opening | AnimPhase::Closing)
                        {
                            guard.cached_snapshot = Some(cached.clone());
                        }
                        Some(cached)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };

            if let Some(cached) = draw_cached {
                snapshot.append_texture(&cached.texture, &cached.bounds);
            } else {
                self.obj().snapshot_child(&child, snapshot);
            }

            if needs_opacity {
                snapshot.pop();
            }
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    /// GPU-accelerated spring/easing/GLSL shader container widget using `gsk::Transform`,
    /// transient `gtk4::GLArea`, and VSync `add_tick_callback`. Stops ticking immediately
    /// when settled (0.0% idle CPU) and cleans up all GL resources deterministically.
    pub struct AnimBox(ObjectSubclass<imp::AnimBox>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Default for AnimBox {
    fn default() -> Self {
        Self::new()
    }
}

impl AnimBox {
    pub fn new() -> Self {
        glib::Object::new()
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

    /// Locks the container's horizontal minimum AND natural width so long child labels
    /// ellipsize cleanly instead of expanding the panel beyond its configured width.
    pub fn set_fixed_width(&self, width: Option<i32>) {
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            let next = width.filter(|&w| w > 0);
            if state.fixed_width != next {
                state.fixed_width = next;
                drop(state);
                self.queue_resize();
            }
        }
    }

    /// Caps the container's maximum horizontal minimum AND natural width so dynamic labels
    /// without `ellipsize="end"` cannot expand the panel past `width`.
    pub fn set_max_width(&self, width: Option<i32>) {
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            let next = width.filter(|&w| w > 0);
            if state.max_width != next {
                state.max_width = next;
                drop(state);
                self.queue_resize();
            }
        }
    }

    /// Immediately sets progress to `1.0` (fully open, zero-overhead identity snapshot path).
    pub fn snap_open(&self) {
        self.teardown_shader();
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            state.stop_tick();
            state.cached_snapshot = None;
            state.driver.snap_to(1.0);
            state.phase = AnimPhase::Open;
            state.active_spec = state.panel_anim.open.clone();
        }
        self.queue_draw();
    }

    pub fn set_panel_anim(&self, anim: ResolvedPanelAnim) {
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            match state.phase {
                AnimPhase::Opening | AnimPhase::Open => state.active_spec = anim.open.clone(),
                AnimPhase::Closing | AnimPhase::Closed => state.active_spec = anim.close.clone(),
            }
            state.panel_anim = anim;
        }
    }

    /// Registers the callback invoked once an `open()` transition settles (useful for deferring
    /// heavy image decoding until the opening spring has finished smoothly).
    pub fn set_on_opened(&self, cb: impl Fn() + 'static) {
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            state.on_opened = Some(Rc::new(cb));
        }
    }

    /// Registers the callback invoked once a `close()` transition settles (so the parent
    /// overlay can set `visible = false`, `KeyboardMode::None`, and clear list widgets).
    pub fn set_on_closed(&self, cb: impl Fn() + 'static) {
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            state.on_closed = Some(Rc::new(cb));
        }
    }

    #[allow(dead_code)]
    pub fn is_animating(&self) -> bool {
        self.imp()
            .state
            .try_borrow()
            .is_ok_and(|s| s.tick_id.is_some())
    }

    /// Controls whether `AnimBox` caches the child widget as a GPU-resident `gdk::Texture`
    /// while animating `open()` (disable only on outer containers that run live child stagger).
    pub fn set_cache_on_open(&self, enabled: bool) {
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            state.cache_on_open = enabled;
            if !enabled && state.phase == AnimPhase::Opening {
                state.cached_snapshot = None;
            }
        }
    }

    /// Immediately resets progress to `0.0` (hidden) without triggering `on_closed`.
    pub fn snap_closed(&self) {
        self.teardown_shader();
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            state.stop_tick();
            state.cached_snapshot = None;
            state.driver.snap_to(0.0);
            state.phase = AnimPhase::Closed;
            state.active_spec = state.panel_anim.open.clone();
        }
        self.queue_draw();
    }

    /// Animates from current progress toward `1.0` (preserving momentum if interrupting a close).
    pub fn open(&self) {
        let old_shader = self.take_active_shader();
        if let Some(v) = old_shader {
            v.teardown();
        }

        let (instant, needs_tick, immediate_opened_cb) = {
            let Ok(mut state) = self.imp().state.try_borrow_mut() else {
                return;
            };
            let spec = state.panel_anim.open.clone();
            state.active_spec = spec.clone();
            state.shader_mode = ShaderMode::Inactive;

            if spec.instant {
                state.stop_tick();
                state.driver.snap_to(1.0);
                state.phase = AnimPhase::Open;
                (true, false, state.on_opened.clone())
            } else {
                state.phase = AnimPhase::Opening;
                let shader_req = spec.shader.clone().and_then(|name| {
                    if shader::should_downgrade_shader_for_power_saver() {
                        shader::record_shader_fallback_reason("power-saver downgrade");
                        state.active_spec.shader = None;
                        state.active_spec.motion = AnimMotion::Spring(SpringParams::bento());
                        return None;
                    }
                    if !shader::can_acquire_gl_area() {
                        let msg = format!(
                            "batas {} GLArea aktif tercapai",
                            shader::MAX_CONCURRENT_GL_AREAS
                        );
                        eprintln!("shellie: {msg}; fallback ke spring-drop");
                        shader::record_shader_fallback_reason(msg);
                        state.active_spec.shader = None;
                        state.active_spec.motion = AnimMotion::Spring(SpringParams::bento());
                        return None;
                    }
                    match shader::resolve_shader_source(&name) {
                        Ok((src, label)) => Some((src, label)),
                        Err(err) => {
                            eprintln!("shellie: {err}; fallback ke spring-drop");
                            shader::record_shader_fallback_reason(err);
                            state.active_spec.shader = None;
                            state.active_spec.motion = AnimMotion::Spring(SpringParams::bento());
                            None
                        }
                    }
                });

                let motion = state.active_spec.motion;
                state.driver.retarget(1.0, motion);
                let needs = state.tick_id.is_none() && !state.driver.is_settled();
                if state.driver.is_settled() {
                    state.phase = AnimPhase::Open;
                    (false, false, state.on_opened.clone())
                } else {
                    if let Some((source, label)) = shader_req {
                        state.shader_mode = ShaderMode::PendingCapture {
                            source,
                            label,
                            direction: 1,
                            wait_frames: 0,
                        };
                    }
                    (false, needs, None)
                }
            }
        };

        if let Some(cb) = immediate_opened_cb {
            cb();
        }
        if instant {
            self.queue_draw();
            return;
        }
        self.queue_draw();
        if needs_tick {
            self.start_tick_loop();
        }
    }

    /// Animates from current progress toward `0.0` (preserving momentum if interrupting an open).
    /// Invokes `on_closed` immediately if animations are disabled or the widget is unmapped.
    pub fn close(&self) {
        let mapped = self.is_mapped();
        let old_shader = self.take_active_shader();
        if let Some(v) = old_shader {
            v.teardown();
        }

        let (immediate_cb, needs_tick, has_pending_shader) = {
            let Ok(mut state) = self.imp().state.try_borrow_mut() else {
                return;
            };
            let spec = state.panel_anim.close.clone();
            state.active_spec = spec.clone();
            state.shader_mode = ShaderMode::Inactive;

            if spec.instant || !mapped {
                state.stop_tick();
                state.driver.snap_to(0.0);
                state.phase = AnimPhase::Closed;
                (state.on_closed.clone(), false, false)
            } else {
                state.phase = AnimPhase::Closing;
                let shader_req = spec.shader.clone().and_then(|name| {
                    if shader::should_downgrade_shader_for_power_saver() {
                        shader::record_shader_fallback_reason("power-saver downgrade");
                        state.active_spec.shader = None;
                        state.active_spec.motion = AnimMotion::Spring(SpringParams::snappy());
                        return None;
                    }
                    if !shader::can_acquire_gl_area() {
                        let msg = format!(
                            "batas {} GLArea aktif tercapai",
                            shader::MAX_CONCURRENT_GL_AREAS
                        );
                        eprintln!("shellie: {msg}; fallback ke spring-drop");
                        shader::record_shader_fallback_reason(msg);
                        state.active_spec.shader = None;
                        state.active_spec.motion = AnimMotion::Spring(SpringParams::snappy());
                        return None;
                    }
                    match shader::resolve_shader_source(&name) {
                        Ok((src, label)) => Some((src, label)),
                        Err(err) => {
                            eprintln!("shellie: {err}; fallback ke spring-drop");
                            shader::record_shader_fallback_reason(err);
                            state.active_spec.shader = None;
                            state.active_spec.motion = AnimMotion::Spring(SpringParams::snappy());
                            None
                        }
                    }
                });

                let motion = state.active_spec.motion;
                state.driver.retarget(0.0, motion);
                if state.driver.is_settled() {
                    state.stop_tick();
                    state.phase = AnimPhase::Closed;
                    (state.on_closed.clone(), false, false)
                } else {
                    let pending = if let Some((source, label)) = shader_req {
                        state.shader_mode = ShaderMode::PendingCapture {
                            source,
                            label,
                            direction: -1,
                            wait_frames: 0,
                        };
                        true
                    } else {
                        false
                    };
                    (None, state.tick_id.is_none(), pending)
                }
            }
        };

        if has_pending_shader {
            self.try_activate_pending_shader();
        }
        self.queue_draw();
        if let Some(cb) = immediate_cb {
            cb();
        } else if needs_tick {
            self.start_tick_loop();
        }
    }

    fn take_active_shader(&self) -> Option<TransientShaderView> {
        let Ok(mut state) = self.imp().state.try_borrow_mut() else {
            return None;
        };
        match std::mem::take(&mut state.shader_mode) {
            ShaderMode::Active { view, .. } => Some(view),
            _ => None,
        }
    }

    fn teardown_shader(&self) {
        if let Some(view) = self.take_active_shader() {
            view.teardown();
        }
    }

    /// Gracefully aborts a failing shader transition and continues smoothly via `spring-drop`.
    fn fallback_from_shader(&self, reason: String) {
        shader::record_shader_fallback_reason(reason);
        self.teardown_shader();
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            state.slow_frame_streak = 0;
            state.active_spec.shader = None;
            let (target, params) = match state.phase {
                AnimPhase::Opening | AnimPhase::Open => (1.0, SpringParams::bento()),
                AnimPhase::Closing | AnimPhase::Closed => (0.0, SpringParams::snappy()),
            };
            state.active_spec.motion = AnimMotion::Spring(params);
            if matches!(state.phase, AnimPhase::Opening | AnimPhase::Closing) {
                state.driver.retarget(target, AnimMotion::Spring(params));
            }
        }
        self.queue_draw();
    }

    fn try_activate_pending_shader(&self) {
        let child = match self.imp().child.borrow().clone() {
            Some(c) => c,
            None => return,
        };

        let (source, label, direction, origin, driver_val) = {
            let Ok(mut state) = self.imp().state.try_borrow_mut() else {
                return;
            };
            let ShaderMode::PendingCapture {
                ref source,
                ref label,
                direction,
                ref mut wait_frames,
            } = state.shader_mode
            else {
                return;
            };

            const MAX_CAPTURE_WAIT_FRAMES: u8 = 8;

            // For opening transitions, wait 2 frame clock cycles so GTK finishes its fresh
            // layout pass for newly mounted panel children (including dynamic media/power cards).
            if direction >= 0 && *wait_frames < 2 {
                *wait_frames = wait_frames.saturating_add(1);
                return;
            }

            let has_bounds = child
                .compute_bounds(self.upcast_ref::<gtk4::Widget>())
                .is_some_and(|b| b.width() > 0.0 && b.height() > 0.0)
                || (child.width() > 0 && child.height() > 0);
            if !has_bounds {
                *wait_frames = wait_frames.saturating_add(1);
                if *wait_frames > MAX_CAPTURE_WAIT_FRAMES {
                    eprintln!(
                        "shellie: widget belum teralokasi untuk shader '{label}'; fallback ke spring-drop"
                    );
                    shader::record_shader_fallback_reason(format!(
                        "capture snapshot gagal (unallocated, {label})"
                    ));
                    state.shader_mode = ShaderMode::Inactive;
                    state.active_spec.shader = None;
                    let params = if direction >= 0 {
                        SpringParams::bento()
                    } else {
                        SpringParams::snappy()
                    };
                    let target = if direction >= 0 { 1.0 } else { 0.0 };
                    state.active_spec.motion = AnimMotion::Spring(params);
                    state.driver.retarget(target, AnimMotion::Spring(params));
                }
                return;
            }

            (
                source.clone(),
                label.clone(),
                direction,
                (state.active_spec.origin_x, state.active_spec.origin_y),
                state.driver.value(),
            )
        };

        let captured = match shader::capture_widget_rgba(self.upcast_ref(), &child) {
            Ok(cap) => cap,
            Err(shader::CaptureError::NotReady(why)) => {
                let mut give_up = false;
                if let Ok(mut state) = self.imp().state.try_borrow_mut()
                    && let ShaderMode::PendingCapture { ref mut wait_frames, .. } =
                        state.shader_mode
                {
                    *wait_frames = wait_frames.saturating_add(1);
                    give_up = *wait_frames > 8;
                }
                if give_up {
                    eprintln!(
                        "shellie: gagal capture offscreen snapshot '{label}' ({why}); fallback ke spring-drop"
                    );
                    self.fallback_from_shader(format!("capture snapshot gagal ({why}, {label})"));
                }
                return;
            }
            Err(shader::CaptureError::Failed(why)) => {
                eprintln!(
                    "shellie: gagal capture offscreen snapshot '{label}' ({why}); fallback ke spring-drop"
                );
                self.fallback_from_shader(format!("capture snapshot gagal ({why}, {label})"));
                return;
            }
        };

        let logical_size = captured.logical_size;
        let u_progress = shader_progress(driver_val, direction);
        let initial_uniforms = ShaderUniforms {
            progress: u_progress,
            size: logical_size,
            time: 0.0,
            direction,
            origin,
        };

        let weak_box = self.downgrade();
        let view = TransientShaderView::new(source, label, captured, initial_uniforms, move |err| {
            let weak = weak_box.clone();
            glib::idle_add_local_once(move || {
                if let Some(ab) = weak.upgrade() {
                    ab.fallback_from_shader(err);
                }
            });
        });

        view.widget().set_parent(self);
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            state.shader_mode = ShaderMode::Active {
                view: view.clone(),
                direction,
                logical_size,
                elapsed_secs: 0.0,
            };
        }
        self.queue_allocate();
        view.widget().queue_render();
    }

    fn start_tick_loop(&self) {
        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            if state.tick_id.is_some() {
                return;
            }
            state.last_frame_time_us = None;
        }

        let tick_id = self.add_tick_callback(|widget, frame_clock| {
            // Capture pending shader snapshot once child has received its GTK allocation.
            let is_pending = widget
                .imp()
                .state
                .try_borrow()
                .is_ok_and(|s| matches!(s.shader_mode, ShaderMode::PendingCapture { .. }));
            if is_pending {
                widget.try_activate_pending_shader();
            }

            let now_us = frame_clock.frame_time();
            let (settled, settled_cb, shader_update, finished_shader, need_slow_fallback) = {
                let Ok(mut state) = widget.imp().state.try_borrow_mut() else {
                    return glib::ControlFlow::Continue;
                };

                // Hold progress at 0 while waiting 1 frame for initial open layout allocation.
                if matches!(state.shader_mode, ShaderMode::PendingCapture { .. }) {
                    return glib::ControlFlow::Continue;
                }

                let raw_dt = match state.last_frame_time_us {
                    Some(prev) if now_us > prev => (now_us - prev) as f64 / 1_000_000.0,
                    Some(_) => 0.0,
                    None => 1.0 / 120.0,
                };
                state.last_frame_time_us = Some(now_us);

                let scaled_dt = raw_dt * state.panel_anim.speed_multiplier;
                let driver_val = state.driver.step(scaled_dt);
                let origin = (state.active_spec.origin_x, state.active_spec.origin_y);

                let mut slow_fallback: Option<String> = None;
                let prev_streak = state.slow_frame_streak;
                let next_streak = if matches!(state.shader_mode, ShaderMode::Active { .. }) {
                    // Skip the initial frame right after PendingCapture so one-time GL realize/compile
                    // overhead doesn't falsely trip the 28ms slow-frame budget.
                    if raw_dt > shader::SLOW_FRAME_THRESHOLD_SECS {
                        prev_streak.saturating_add(1)
                    } else {
                        0
                    }
                } else {
                    0
                };
                state.slow_frame_streak = next_streak;

                let shader_upd = if let ShaderMode::Active {
                    ref view,
                    direction,
                    logical_size,
                    ref mut elapsed_secs,
                } = state.shader_mode
                {
                    if next_streak >= shader::SLOW_FRAME_FALLBACK_STREAK {
                        slow_fallback = Some(format!(
                            "slow frames >= 28ms x{} (last={:.1}ms)",
                            shader::SLOW_FRAME_FALLBACK_STREAK,
                            raw_dt * 1000.0
                        ));
                        None
                    } else {
                        *elapsed_secs += scaled_dt as f32;
                        let u = ShaderUniforms {
                            progress: shader_progress(driver_val, direction),
                            size: logical_size,
                            time: *elapsed_secs,
                            direction,
                            origin,
                        };
                        Some((view.clone(), u))
                    }
                } else {
                    None
                };

                if let Some(reason) = slow_fallback {
                    eprintln!("shellie: shader {reason}; fallback ke spring-drop");
                    (false, None, None, None, Some(reason))
                } else if state.driver.is_settled() {
                    state.tick_id = None;
                    state.last_frame_time_us = None;
                    state.slow_frame_streak = 0;
                    shader::record_tick_stopped();
                    // Immediately free transient GPU snapshot texture once animation lands (0 idle VRAM).
                    state.cached_snapshot = None;
                    let old_shader = match std::mem::take(&mut state.shader_mode) {
                        ShaderMode::Active { view, .. } => Some(view),
                        _ => None,
                    };
                    let cb = match state.phase {
                        AnimPhase::Opening => {
                            state.phase = AnimPhase::Open;
                            state.on_opened.clone().map(|f| (AnimPhase::Open, f))
                        }
                        AnimPhase::Closing => {
                            state.phase = AnimPhase::Closed;
                            state.on_closed.clone().map(|f| (AnimPhase::Closed, f))
                        }
                        _ => None,
                    };
                    (true, cb, None, old_shader, None)
                } else {
                    (false, None, shader_upd, None, None)
                }
            };

            if let Some(reason) = need_slow_fallback {
                widget.fallback_from_shader(reason);
            }
            if let Some((view, uniforms)) = shader_update {
                view.update_uniforms(uniforms);
            }
            if let Some(view) = finished_shader {
                view.teardown();
            }

            widget.queue_draw();

            // Dispatch settle callbacks outside `add_tick_callback` so hiding the window or
            // freeing child widgets never stalls the final compositor animation frame.
            if let Some((expected_phase, cb)) = settled_cb {
                let weak_ab = widget.downgrade();
                glib::idle_add_local_once(move || {
                    let still_matches = weak_ab.upgrade().is_some_and(|ab| {
                        ab.imp()
                            .state
                            .try_borrow()
                            .is_ok_and(|s| s.phase == expected_phase)
                    });
                    if still_matches {
                        cb();
                    }
                });
            }

            if settled {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });

        if let Ok(mut state) = self.imp().state.try_borrow_mut() {
            state.tick_id = Some(tick_id);
            shader::record_tick_started();
        }
    }
}

/// Maps driver progress (`0 -> 1` on open, `1 -> 0` on close) into the `u_progress`
/// convention expected by Niri-style user shaders (`0.0 -> 1.0` for both open and close,
/// with `u_direction` distinguishing direction).
pub(crate) fn shader_progress(driver_value: f64, direction: i32) -> f32 {
    if direction >= 0 {
        driver_value as f32
    } else {
        (1.0 - driver_value) as f32
    }
}

/// Applies `fixed_w` (exact `min == nat == w`) or `max_w` (ceiling) to a measured
/// horizontal `(min, nat)` pair so long dynamic labels cannot stretch containers.
pub(crate) fn clamp_horizontal_measure(
    min: i32,
    nat: i32,
    fixed_w: Option<i32>,
    max_w: Option<i32>,
) -> (i32, i32) {
    if let Some(w) = fixed_w.filter(|&v| v > 0) {
        return (w, w);
    }
    if let Some(mw) = max_w.filter(|&v| v > 0) {
        return (min.min(mw), nat.min(mw));
    }
    (min, nat)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_horizontal_measure_locks_fixed_and_caps_max_width() {
        assert_eq!(clamp_horizontal_measure(120, 640, Some(380), None), (380, 380));
        assert_eq!(clamp_horizontal_measure(120, 640, None, Some(380)), (120, 380));
        assert_eq!(clamp_horizontal_measure(500, 640, None, Some(380)), (380, 380));
        assert_eq!(clamp_horizontal_measure(120, 260, None, Some(380)), (120, 260));
        assert_eq!(clamp_horizontal_measure(120, 260, None, None), (120, 260));
        assert_eq!(clamp_horizontal_measure(120, 640, Some(360), Some(500)), (360, 360));
    }

    #[test]
    fn shader_progress_maps_open_and_close_consistently() {
        // Open: driver 0 -> 1 maps to u_progress 0 -> 1
        assert_eq!(shader_progress(0.0, 1), 0.0);
        assert_eq!(shader_progress(0.4, 1), 0.4);
        assert_eq!(shader_progress(1.0, 1), 1.0);

        // Close: driver 1 -> 0 maps to u_progress 0 -> 1
        assert_eq!(shader_progress(1.0, -1), 0.0);
        assert_eq!(shader_progress(0.4, -1), 0.6);
        assert_eq!(shader_progress(0.0, -1), 1.0);
    }

    #[test]
    fn progress_driver_preserves_spring_momentum_and_smoothly_reverses_timed_easing() {
        let mut spring_drv = ProgressDriver::default();
        spring_drv.retarget(1.0, AnimMotion::Spring(SpringParams::bento()));
        for _ in 0..8 {
            spring_drv.step(1.0 / 120.0);
        }
        let mid = spring_drv.value();
        assert!(mid > 0.1 && mid < 0.95);

        spring_drv.retarget(0.0, AnimMotion::Spring(SpringParams::snappy()));
        assert_eq!(spring_drv.value(), mid);
        let mut steps = 0;
        while !spring_drv.is_settled() && steps < 400 {
            spring_drv.step(1.0 / 120.0);
            steps += 1;
        }
        assert!(spring_drv.is_settled());
        assert_eq!(spring_drv.value(), 0.0);

        let mut timed = ProgressDriver::default();
        timed.retarget(
            1.0,
            AnimMotion::Timed {
                curve: EasingCurve::EaseOutCubic,
                duration_secs: 0.2,
            },
        );
        for _ in 0..10 {
            timed.step(0.01);
        }
        let timed_mid = timed.value();
        assert!(timed_mid > 0.5 && timed_mid < 1.0);
        timed.retarget(
            0.0,
            AnimMotion::Timed {
                curve: EasingCurve::EaseOutExpo,
                duration_secs: 0.2,
            },
        );
        assert_eq!(timed.value(), timed_mid);
        for _ in 0..40 {
            timed.step(0.01);
        }
        assert!(timed.is_settled());
        assert_eq!(timed.value(), 0.0);
    }
}

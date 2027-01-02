use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use crate::anim::shader;
use crate::anim::spring::{SpringParams, SpringSolver};
use crate::anim::{AnimBox, AnimationsConfig};

use super::compiler::{CompileCtx, scope_from_locals_and_state};
use super::expr::Expr;
use super::template::{AttrValue, ElementNode};
use super::value::Value;

/// Pixel-space settle threshold (within `SpringParams::sanitize`'s `[1e-6, 0.1]` range).
/// Stopping at `0.1px` / `0.1px/s` avoids burning extra frames on invisible sub-pixel motion.
pub(crate) const SCROLL_PIXEL_EPSILON: f64 = 0.1;

/// Vertical alignment mode for `<scroll scroll-align="...">`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ScrollAlign {
    Start,
    #[default]
    Center,
    End,
}

/// Pure decision emitted when evaluating whether an auto-scroll adjustment should snap,
/// animate continuously via `SpringSolver`, or do nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ScrollAction {
    Noop,
    Snap(f64),
    Animate(f64),
}

type RecomputeCallback = Rc<dyn Fn()>;

/// Lightweight hook passed through `CompileCtx` so dynamic `<for>` containers inside a
/// `<scroll scroll-to="...">` can trigger a single coalesced layout recompute after reconciling.
#[derive(Clone, Default)]
pub(crate) struct AutoScrollHook {
    on_recompute: Rc<RefCell<Option<RecomputeCallback>>>,
}

impl AutoScrollHook {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn set_callback(&self, cb: Rc<dyn Fn()>) {
        *self.on_recompute.borrow_mut() = Some(cb);
    }

    pub(crate) fn schedule_recompute(&self) {
        if let Some(cb) = self.on_recompute.borrow().clone() {
            cb();
        }
    }
}

pub(crate) fn parse_scroll_align(raw: Option<&str>) -> ScrollAlign {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("start") => ScrollAlign::Start,
        Some("end") => ScrollAlign::End,
        _ => ScrollAlign::Center,
    }
}

pub(crate) fn parse_scroll_smooth(raw: Option<&str>) -> bool {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("false" | "0" | "no") => false,
        Some("true" | "1" | "yes") => true,
        _ => true,
    }
}

/// Resolves the spring preset name for `<scroll scroll-spring="...">`, defaulting to `"silky"`.
/// Uses a pixel-appropriate epsilon (`>= 0.1px`) so the tick loop halts promptly at idle.
pub(crate) fn resolve_scroll_spring(name: Option<&str>, anim_cfg: &AnimationsConfig) -> SpringParams {
    let trimmed = name.map(str::trim).filter(|s| !s.is_empty());
    let mut params = if let Some(key) = trimmed {
        if let Some(exact) = anim_cfg.spring_presets.get(key) {
            *exact
        } else {
            let lower = key.to_ascii_lowercase();
            anim_cfg.resolve_spring(Some(lower.as_str()), SpringParams::silky())
        }
    } else {
        anim_cfg.resolve_spring(Some("silky"), SpringParams::silky())
    };
    params.epsilon = params.epsilon.max(SCROLL_PIXEL_EPSILON);
    params.sanitize()
}

/// Extracts a 0-based child index from a `StateBus` [`Value`].
/// Rejects negative values, booleans, null, non-finite/fractional floats, and invalid strings.
pub(crate) fn parse_scroll_index_value(val: &Value) -> Option<usize> {
    match val {
        Value::Int(i) if *i >= 0 => usize::try_from(*i).ok(),
        Value::Float(f)
            if f.is_finite()
                && *f >= 0.0
                && f.fract() == 0.0
                && *f <= i64::MAX as f64 =>
        {
            usize::try_from(*f as i64).ok()
        }
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|&i| i >= 0)
            .and_then(|i| usize::try_from(i).ok()),
        _ => None,
    }
}

/// Computes the clamped vertical scroll offset in `[0.0, max(0.0, upper - viewport_height)]`
/// for a child spanning `[child_top, child_top + child_height]`.
pub(crate) fn compute_scroll_target_y(
    child_top: f64,
    child_height: f64,
    viewport_height: f64,
    upper: f64,
    align: ScrollAlign,
) -> f64 {
    if !child_top.is_finite()
        || !child_height.is_finite()
        || !viewport_height.is_finite()
        || !upper.is_finite()
    {
        return 0.0;
    }
    let max_scroll = (upper - viewport_height).max(0.0);
    if max_scroll <= 0.0 {
        return 0.0;
    }
    let raw = match align {
        ScrollAlign::Start => child_top,
        ScrollAlign::Center => child_top + (child_height - viewport_height) * 0.5,
        ScrollAlign::End => child_top + child_height - viewport_height,
    };
    if !raw.is_finite() {
        return 0.0;
    }
    raw.clamp(0.0, max_scroll)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_scroll_transition(
    current_pos: f64,
    target_y: f64,
    epsilon: f64,
    initialized: bool,
    is_visible_mapped: bool,
    smooth: bool,
    reduce_motion: bool,
    power_saver_downgrade: bool,
    tick_active: bool,
) -> ScrollAction {
    if !target_y.is_finite() || !is_visible_mapped {
        return ScrollAction::Noop;
    }
    if !initialized || !smooth || reduce_motion || power_saver_downgrade {
        return ScrollAction::Snap(target_y);
    }
    if tick_active {
        return ScrollAction::Animate(target_y);
    }
    if (current_pos - target_y).abs() <= epsilon {
        return ScrollAction::Noop;
    }
    ScrollAction::Animate(target_y)
}

struct AutoScrollState {
    solver: SpringSolver,
    epsilon: f64,
    speed_multiplier: f64,
    align: ScrollAlign,
    smooth: bool,
    initialized: bool,
    target_idx: Option<usize>,
    last_frame_time_us: Option<i64>,
    tick_active: bool,
    pending_recompute: bool,
    pending_snap_val: Option<f64>,
}

fn resolve_items_container(root: &gtk4::Widget) -> gtk4::Widget {
    let mut cur = root.clone();
    loop {
        if let Some(vp) = cur.downcast_ref::<gtk4::Viewport>()
            && let Some(inner) = vp.child()
        {
            cur = inner;
            continue;
        }
        if cur.is::<AnimBox>()
            && let Some(inner) = cur.first_child()
        {
            cur = inner;
            continue;
        }
        break;
    }
    cur
}

fn find_nth_child(container: &gtk4::Widget, index: usize) -> Option<gtk4::Widget> {
    let mut cur = container.first_child();
    let mut i = 0usize;
    while let Some(child) = cur {
        if i == index {
            return Some(child);
        }
        i += 1;
        cur = child.next_sibling();
    }
    None
}

fn measure_target_y(sw: &gtk4::ScrolledWindow, index: usize, align: ScrollAlign) -> Option<f64> {
    let vp = sw.child()?;
    let container = resolve_items_container(&vp);
    let target = find_nth_child(&container, index)?;
    if !target.is_visible() {
        return None;
    }
    let bounds = target.compute_bounds(&vp)?;
    let bh = f64::from(bounds.height());
    if bh <= 0.0 {
        return None;
    }
    let vadj = sw.vadjustment();
    let lower = vadj.lower();
    let upper = vadj.upper();
    let page_size = vadj.page_size();
    if upper <= lower || page_size <= 0.0 {
        return None;
    }
    // `target.compute_bounds(&vp)` includes GTK4 `Viewport`'s `-vadj.value()` transform,
    // so adding `vadj.value()` yields the child's document coordinate in `[lower, upper]`.
    let child_top = f64::from(bounds.y()) + vadj.value();
    Some(compute_scroll_target_y(child_top - lower, bh, page_size, upper - lower, align) + lower)
}

fn start_tick_if_needed(
    sw: &gtk4::ScrolledWindow,
    state_rc: &Rc<RefCell<AutoScrollState>>,
    anim_enabled: bool,
    anim_reduce_motion: bool,
    bus: StateBusHandle,
) {
    {
        let mut st = state_rc.borrow_mut();
        if st.tick_active {
            return;
        }
        st.tick_active = true;
        st.last_frame_time_us = None;
    }
    shader::record_tick_started();

    let st_cb = Rc::clone(state_rc);
    sw.add_tick_callback(move |widget, frame_clock| {
        let Some(sw_w) = widget.downcast_ref::<gtk4::ScrolledWindow>() else {
            let mut st = st_cb.borrow_mut();
            st.tick_active = false;
            st.last_frame_time_us = None;
            shader::record_tick_stopped();
            return glib::ControlFlow::Break;
        };

        let vadj = sw_w.vadjustment();
        let lower = vadj.lower();
        let max_scroll = (vadj.upper() - vadj.page_size()).max(lower);

        let now_us = frame_clock.frame_time();
        let rm_now = !anim_enabled
            || anim_reduce_motion
            || bus.get("config.animations.reduce_motion").is_truthy();
        let ps_now = shader::should_downgrade_shader_for_power_saver();

        let (apply_val, stop) = {
            let mut st = st_cb.borrow_mut();
            if !sw_w.is_mapped() || !sw_w.is_visible() {
                st.tick_active = false;
                st.last_frame_time_us = None;
                st.initialized = false;
                shader::record_tick_stopped();
                return glib::ControlFlow::Break;
            }
            if let Some(snap_y) = st.pending_snap_val.take() {
                let clamped = snap_y.clamp(lower, max_scroll);
                st.solver.snap_to(clamped);
                st.tick_active = false;
                st.last_frame_time_us = None;
                shader::record_tick_stopped();
                (clamped, true)
            } else if !st.smooth || rm_now || ps_now {
                let clamped = st.solver.target().clamp(lower, max_scroll);
                st.solver.snap_to(clamped);
                st.tick_active = false;
                st.last_frame_time_us = None;
                shader::record_tick_stopped();
                (clamped, true)
            } else {
                let raw_dt = match st.last_frame_time_us {
                    Some(prev) if now_us > prev => (now_us - prev) as f64 / 1_000_000.0,
                    Some(_) => 0.0,
                    None => 1.0 / 120.0,
                };
                st.last_frame_time_us = Some(now_us);
                let scaled_dt = raw_dt * st.speed_multiplier;
                let next_pos = st.solver.step(scaled_dt);
                let settled = st.solver.is_settled();
                if settled {
                    st.tick_active = false;
                    st.last_frame_time_us = None;
                    shader::record_tick_stopped();
                }
                (next_pos.clamp(lower, max_scroll), settled)
            }
        };

        vadj.set_value(apply_val);
        if stop {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

type StateBusHandle = super::state_bus::StateBus;

/// Attaches reactive, interruptible spring auto-scrolling to `sw`.
/// Leaves legacy `<scroll>` elements completely untouched when `scroll-to` is omitted.
pub(crate) fn attach_auto_scroll(
    sw: &gtk4::ScrolledWindow,
    el: &ElementNode,
    scroll_to_attr: &AttrValue,
    ctx: &CompileCtx,
    hook: AutoScrollHook,
) {
    let align = parse_scroll_align(el.static_attr("scroll-align"));
    let smooth = parse_scroll_smooth(el.static_attr("scroll-smooth"));
    let params = resolve_scroll_spring(el.static_attr("scroll-spring"), &ctx_anim_cfg(ctx));
    let anim_cfg = ctx_anim_cfg(ctx);
    let anim_enabled = anim_cfg.enabled;
    let anim_reduce_motion = anim_cfg.reduce_motion;
    let speed_multiplier = anim_cfg.speed_multiplier;

    let state_rc = Rc::new(RefCell::new(AutoScrollState {
        solver: SpringSolver::settled_at(sw.vadjustment().value(), params),
        epsilon: params.epsilon,
        speed_multiplier,
        align,
        smooth,
        initialized: false,
        target_idx: None,
        last_frame_time_us: None,
        tick_active: false,
        pending_recompute: false,
        pending_snap_val: None,
    }));

    let bus_recomp = ctx.bus.clone();
    let sw_weak = sw.downgrade();
    let state_recomp = Rc::clone(&state_rc);
    let schedule_recompute: Rc<dyn Fn()> = Rc::new(move || {
        {
            let mut st = state_recomp.borrow_mut();
            if st.pending_recompute {
                return;
            }
            st.pending_recompute = true;
        }
        let sw_w = sw_weak.clone();
        let st_rc = Rc::clone(&state_recomp);
        let bus_c = bus_recomp.clone();
        glib::idle_add_local_once(move || {
            let target_idx_align = {
                let mut st = st_rc.borrow_mut();
                st.pending_recompute = false;
                (st.target_idx, st.align)
            };
            let Some(sw_live) = sw_w.upgrade() else {
                return;
            };
            let Some(idx) = target_idx_align.0 else {
                return;
            };
            let is_vis_mapped = sw_live.is_mapped() && sw_live.is_visible();
            if !is_vis_mapped {
                return;
            }
            let Some(target_y) = measure_target_y(&sw_live, idx, target_idx_align.1) else {
                return;
            };

            let vadj = sw_live.vadjustment();
            let current_pos = vadj.value();
            let reduce_motion = !anim_enabled
                || anim_reduce_motion
                || bus_c.get("config.animations.reduce_motion").is_truthy();
            let power_saver_down = shader::should_downgrade_shader_for_power_saver();

            let (action, need_start_tick, snap_immediate) = {
                let mut st = st_rc.borrow_mut();
                let act = plan_scroll_transition(
                    current_pos,
                    target_y,
                    st.epsilon,
                    st.initialized,
                    true,
                    st.smooth,
                    reduce_motion,
                    power_saver_down,
                    st.tick_active,
                );
                match act {
                    ScrollAction::Noop => (act, false, None),
                    ScrollAction::Snap(y) => {
                        st.initialized = true;
                        if st.tick_active {
                            // Let the active tick callback perform the snap and terminate cleanly.
                            st.pending_snap_val = Some(y);
                            (act, false, None)
                        } else {
                            st.pending_snap_val = None;
                            st.solver.snap_to(y);
                            (act, false, Some(y))
                        }
                    }
                    ScrollAction::Animate(y) => {
                        st.initialized = true;
                        st.pending_snap_val = None;
                        if st.tick_active {
                            // Mid-flight retarget: preserve current position & velocity!
                            st.solver.set_target(y);
                            (act, false, None)
                        } else {
                            if (current_pos - st.solver.value()).abs() > 0.5 {
                                st.solver.snap_to(current_pos);
                            }
                            st.solver.set_target(y);
                            (act, !st.solver.is_settled(), None)
                        }
                    }
                }
            };

            if let Some(y) = snap_immediate {
                vadj.set_value(y);
            } else if matches!(action, ScrollAction::Animate(_)) && need_start_tick {
                start_tick_if_needed(
                    &sw_live,
                    &st_rc,
                    anim_enabled,
                    anim_reduce_motion,
                    bus_c,
                );
            }
        });
    });

    hook.set_callback(Rc::clone(&schedule_recompute));

    // Recompute once after layout/allocation changes (`upper` / `page_size`) and snap on map.
    {
        let vadj = sw.vadjustment();
        let sched_u = Rc::clone(&schedule_recompute);
        vadj.connect_upper_notify(move |_| sched_u());
        let sched_p = Rc::clone(&schedule_recompute);
        vadj.connect_page_size_notify(move |_| sched_p());
    }
    {
        let sched_map = Rc::clone(&schedule_recompute);
        sw.connect_map(move |_| sched_map());
    }
    {
        let st_unmap = Rc::clone(&state_rc);
        sw.connect_unmap(move |_| {
            st_unmap.borrow_mut().initialized = false;
        });
    }

    // Bind `scroll-to` expression plus live `reduce_motion` / `power.profile` flags.
    let bus_bind = ctx.bus.clone();
    let locals = ctx.snapshot_locals();
    let ls = ctx.snapshot_local_state();
    match scroll_to_attr {
        AttrValue::Static(raw) => match Expr::parse(raw.trim()) {
            Ok(expr) => {
                let mut keys = expr.referenced_keys();
                keys.insert("config.animations.reduce_motion".to_owned());
                keys.insert("power.profile".to_owned());
                let st_b = Rc::clone(&state_rc);
                let sched_b = Rc::clone(&schedule_recompute);
                ctx.bind_keys(keys, move || {
                    let scope = scope_from_locals_and_state(&locals, ls.as_ref());
                    let next_idx = expr
                        .eval(&bus_bind, &scope)
                        .ok()
                        .and_then(|v| parse_scroll_index_value(&v));
                    // Negative/out-of-bounds/null values are ignored cleanly without resetting scroll.
                    if let Some(idx) = next_idx {
                        st_b.borrow_mut().target_idx = Some(idx);
                        sched_b();
                    }
                });
            }
            Err(err) => {
                eprintln!("shellie: atribut scroll-to tidak valid '{raw}': {err}");
            }
        },
        AttrValue::Template(tpl) => {
            let mut keys: HashSet<String> = tpl.referenced_keys();
            keys.insert("config.animations.reduce_motion".to_owned());
            keys.insert("power.profile".to_owned());
            let tpl_c = tpl.clone();
            let st_b = Rc::clone(&state_rc);
            let sched_b = Rc::clone(&schedule_recompute);
            ctx.bind_keys(keys, move || {
                let scope = scope_from_locals_and_state(&locals, ls.as_ref());
                if let Ok(rendered) = tpl_c.eval(&bus_bind, &scope)
                    && let Ok(i) = rendered.trim().parse::<i64>()
                    && i >= 0
                    && let Ok(idx) = usize::try_from(i)
                {
                    st_b.borrow_mut().target_idx = Some(idx);
                    sched_b();
                }
            });
        }
    }
}

fn ctx_anim_cfg(ctx: &CompileCtx) -> AnimationsConfig {
    ctx.anim_cfg_clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::template::{TemplateNode, parse_file};

    #[test]
    fn parses_scroll_align_smooth_and_spring_presets() {
        assert_eq!(parse_scroll_align(None), ScrollAlign::Center);
        assert_eq!(parse_scroll_align(Some("start")), ScrollAlign::Start);
        assert_eq!(parse_scroll_align(Some("END")), ScrollAlign::End);
        assert_eq!(parse_scroll_align(Some("unknown")), ScrollAlign::Center);

        assert!(parse_scroll_smooth(None));
        assert!(parse_scroll_smooth(Some("true")));
        assert!(!parse_scroll_smooth(Some("false")));
        assert!(!parse_scroll_smooth(Some("0")));

        let mut cfg = AnimationsConfig::default();
        let silky = resolve_scroll_spring(None, &cfg);
        assert_eq!(silky.damping_ratio, SpringParams::silky().damping_ratio);
        assert_eq!(silky.stiffness, SpringParams::silky().stiffness);
        assert!((silky.epsilon - SCROLL_PIXEL_EPSILON).abs() < 1e-9);

        let bouncy = resolve_scroll_spring(Some("bouncy"), &cfg);
        assert_eq!(bouncy.damping_ratio, SpringParams::bouncy().damping_ratio);

        let fallback = resolve_scroll_spring(Some("does-not-exist"), &cfg);
        assert_eq!(fallback.stiffness, SpringParams::silky().stiffness);

        cfg.spring_presets.insert(
            "customLyric".to_owned(),
            SpringParams::new(0.95, 220.0, 0.0002),
        );
        let custom = resolve_scroll_spring(Some("customLyric"), &cfg);
        assert!((custom.stiffness - 220.0).abs() < 1e-9);
        assert!((custom.epsilon - SCROLL_PIXEL_EPSILON).abs() < 1e-9);
    }

    #[test]
    fn parses_valid_scroll_indices_and_rejects_invalid_values() {
        assert_eq!(parse_scroll_index_value(&Value::Int(0)), Some(0));
        assert_eq!(parse_scroll_index_value(&Value::Int(7)), Some(7));
        assert_eq!(parse_scroll_index_value(&Value::Float(4.0)), Some(4));
        assert_eq!(
            parse_scroll_index_value(&Value::String(" 12 ".to_owned())),
            Some(12)
        );

        assert_eq!(parse_scroll_index_value(&Value::Int(-1)), None);
        assert_eq!(parse_scroll_index_value(&Value::Float(-2.0)), None);
        assert_eq!(parse_scroll_index_value(&Value::Float(2.5)), None);
        assert_eq!(parse_scroll_index_value(&Value::Float(f64::NAN)), None);
        assert_eq!(parse_scroll_index_value(&Value::Bool(true)), None);
        assert_eq!(parse_scroll_index_value(&Value::Null), None);
        assert_eq!(
            parse_scroll_index_value(&Value::String("abc".to_owned())),
            None
        );
    }

    #[test]
    fn computes_clamped_scroll_targets_for_all_alignments() {
        // Middle item: upper=400, viewport=96 => max_scroll=304
        assert_eq!(
            compute_scroll_target_y(180.0, 24.0, 96.0, 400.0, ScrollAlign::Start),
            180.0
        );
        assert_eq!(
            compute_scroll_target_y(180.0, 24.0, 96.0, 400.0, ScrollAlign::Center),
            144.0
        );
        assert_eq!(
            compute_scroll_target_y(180.0, 24.0, 96.0, 400.0, ScrollAlign::End),
            108.0
        );

        // Near top clamps to 0.0
        assert_eq!(
            compute_scroll_target_y(10.0, 24.0, 96.0, 400.0, ScrollAlign::Center),
            0.0
        );
        // Near bottom clamps to max_scroll (304.0)
        assert_eq!(
            compute_scroll_target_y(360.0, 24.0, 96.0, 400.0, ScrollAlign::Center),
            304.0
        );
        // Non-scrollable content (upper <= viewport) returns 0.0
        assert_eq!(
            compute_scroll_target_y(20.0, 24.0, 96.0, 80.0, ScrollAlign::Center),
            0.0
        );
        // Non-finite input stays safe
        assert_eq!(
            compute_scroll_target_y(f64::NAN, 24.0, 96.0, 400.0, ScrollAlign::Center),
            0.0
        );
    }

    #[test]
    fn plans_snap_vs_animate_and_preserves_momentum_mid_flight() {
        // Hidden/unmapped -> Noop (waits for map).
        assert_eq!(
            plan_scroll_transition(0.0, 120.0, 0.1, false, false, true, false, false, false),
            ScrollAction::Noop
        );
        // First mount -> Snap.
        assert_eq!(
            plan_scroll_transition(0.0, 120.0, 0.1, false, true, true, false, false, false),
            ScrollAction::Snap(120.0)
        );
        // scroll-smooth="false", reduce_motion, power_saver -> Snap.
        assert_eq!(
            plan_scroll_transition(0.0, 120.0, 0.1, true, true, false, false, false, false),
            ScrollAction::Snap(120.0)
        );
        assert_eq!(
            plan_scroll_transition(0.0, 120.0, 0.1, true, true, true, true, false, false),
            ScrollAction::Snap(120.0)
        );
        assert_eq!(
            plan_scroll_transition(0.0, 120.0, 0.1, true, true, true, false, true, false),
            ScrollAction::Snap(120.0)
        );
        // Already settled within epsilon -> Noop.
        assert_eq!(
            plan_scroll_transition(120.05, 120.0, 0.1, true, true, true, false, false, false),
            ScrollAction::Noop
        );
        // Normal transition -> Animate.
        assert_eq!(
            plan_scroll_transition(0.0, 120.0, 0.1, true, true, true, false, false, false),
            ScrollAction::Animate(120.0)
        );
        // Mid-flight update keeps animating even if target is close to current_pos.
        assert_eq!(
            plan_scroll_transition(120.0, 120.02, 0.1, true, true, true, false, false, true),
            ScrollAction::Animate(120.02)
        );

        // Verify continuous velocity preservation across rapid lyric line changes.
        let cfg = AnimationsConfig::default();
        let params = resolve_scroll_spring(Some("silky"), &cfg);
        let mut solver = SpringSolver::new(0.0, 144.0, params);
        for _ in 0..6 {
            solver.step(1.0 / 60.0);
        }
        let mid_pos = solver.value();
        let mid_vel = solver.velocity();
        assert!(mid_pos > 10.0 && mid_pos < 144.0);
        assert!(mid_vel > 100.0);

        // Retarget ahead (fast next lyric line) without resetting velocity.
        solver.set_target(210.0);
        assert_eq!(solver.value(), mid_pos);
        assert_eq!(solver.velocity(), mid_vel);
        assert!(!solver.is_settled());

        // Settle cleanly at 210.0 within pixel epsilon.
        for _ in 0..240 {
            if solver.is_settled() {
                break;
            }
            solver.step(1.0 / 60.0);
        }
        assert!(solver.is_settled());
        assert!((solver.value() - 210.0).abs() <= params.epsilon);
    }

    #[test]
    fn parses_dynamic_island_auto_scroll_xml_snippet() {
        let xml = r#"
        <window name="dynamic-island" xmlns:class="urn:shellie:class">
          <scroll hpolicy="never"
                  vpolicy="external"
                  max-height="96"
                  scroll-to="source.lyrics.active_idx"
                  scroll-align="center"
                  scroll-spring="silky"
                  scroll-smooth="true">
            <box orientation="vertical" spacing="6">
              <for each="line in source.lyrics.all_lines" key="line.i">
                <label class="island-lyric-line"
                       class:active="line.i == source.lyrics.active_idx"
                       text="{{ line.text }}"
                       halign="center"
                       ellipsize="end" />
              </for>
            </box>
          </scroll>
        </window>
        "#;
        let parsed = parse_file("dynamic-island.xml", xml).expect("xml should parse");
        let TemplateNode::Element(win) = &parsed.nodes[0] else {
            panic!("expected window");
        };
        let TemplateNode::Element(scroll) = &win.children[0] else {
            panic!("expected scroll");
        };
        assert_eq!(scroll.tag, "scroll");
        assert_eq!(scroll.static_attr("vpolicy"), Some("external"));
        assert_eq!(
            scroll.static_attr("scroll-to"),
            Some("source.lyrics.active_idx")
        );
        assert_eq!(scroll.static_attr("scroll-align"), Some("center"));
        assert_eq!(scroll.static_attr("scroll-spring"), Some("silky"));
        assert_eq!(scroll.static_attr("scroll-smooth"), Some("true"));
    }
}

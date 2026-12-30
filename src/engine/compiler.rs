#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::gdk;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::easing::EasingCurve;
use crate::anim::spring::SpringParams;
use crate::anim::{
    AnimBox, AnimKind, AnimMotion, AnimTransformSpec, AnimationsConfig, ResolvedPanelAnim,
    SlidingIndicator, SlideEdge,
};

use super::expr::{EvalScope, Expr, TemplateString};
use super::reconcile::{ForContainer, GtkForSlot, KeyedReconciler};
use super::state_bus::{StateBus, SubscriptionGroup};
use super::template::{AttrValue, ElementNode, TemplateNode};
use super::value::Value;

const SLIDER_THROTTLE_MS: u64 = 45;
const SLIDER_COOLDOWN_MS: u64 = 400;

/// Live GTK4 declarative windows and their reactive subscriptions.
/// Dropping or calling [`CompiledRuntime::teardown`] cleanly closes every window and
/// detaches every `StateBus` subscription with zero leaks.
pub struct CompiledRuntime {
    windows: Vec<gtk4::ApplicationWindow>,
    subs: SubscriptionGroup,
}

impl CompiledRuntime {
    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    pub fn teardown(&mut self) {
        self.subs.clear();
        for win in self.windows.drain(..) {
            win.set_visible(false);
            win.close();
        }
    }
}

impl Drop for CompiledRuntime {
    fn drop(&mut self) {
        self.teardown();
    }
}

#[derive(Clone)]
struct LocalRowBinding {
    var_name: String,
    value_cell: Rc<RefCell<Value>>,
}

#[derive(Clone)]
struct IndicatorHook {
    indicator: SlidingIndicator,
    target_class: String,
    container: Rc<RefCell<Option<gtk4::Widget>>>,
}

impl IndicatorHook {
    fn sync_container(&self) {
        let Some(root) = self.container.borrow().clone() else {
            return;
        };
        if let Some(active) = find_widget_with_class(&root, &self.target_class) {
            self.indicator.set_target(Some(&active), false);
        } else {
            self.indicator.set_target(None::<&gtk4::Widget>, false);
        }
    }
}

fn find_widget_with_class(root: &gtk4::Widget, class_name: &str) -> Option<gtk4::Widget> {
    let mut cur = root.first_child();
    while let Some(child) = cur {
        if child.has_css_class(class_name) {
            return Some(child);
        }
        if let Some(nested) = find_widget_with_class(&child, class_name) {
            return Some(nested);
        }
        cur = child.next_sibling();
    }
    None
}

type RowUpdaters = Rc<RefCell<Vec<Rc<dyn Fn()>>>>;

struct CompileCtx {
    bus: StateBus,
    anim_cfg: AnimationsConfig,
    locals: Vec<LocalRowBinding>,
    subs: Rc<RefCell<SubscriptionGroup>>,
    row_updaters: Option<RowUpdaters>,
    indicator_hook: Option<IndicatorHook>,
}

impl CompileCtx {
    fn make_scope(&self) -> EvalScope {
        let mut scope = EvalScope::empty();
        for b in &self.locals {
            scope.set_local(b.var_name.clone(), b.value_cell.borrow().clone());
        }
        scope
    }

    fn local_names(&self) -> HashSet<String> {
        self.locals.iter().map(|b| b.var_name.clone()).collect()
    }

    fn with_row_scope(
        &self,
        var_name: String,
        value_cell: Rc<RefCell<Value>>,
        subs: Rc<RefCell<SubscriptionGroup>>,
        row_updaters: RowUpdaters,
    ) -> Self {
        let mut locals = self.locals.clone();
        locals.push(LocalRowBinding {
            var_name,
            value_cell,
        });
        Self {
            bus: self.bus.clone(),
            anim_cfg: self.anim_cfg.clone(),
            locals,
            subs,
            row_updaters: Some(row_updaters),
            indicator_hook: self.indicator_hook.clone(),
        }
    }

    fn with_indicator(&self, hook: IndicatorHook) -> Self {
        Self {
            bus: self.bus.clone(),
            anim_cfg: self.anim_cfg.clone(),
            locals: self.locals.clone(),
            subs: Rc::clone(&self.subs),
            row_updaters: self.row_updaters.clone(),
            indicator_hook: Some(hook),
        }
    }

    /// Binds a reactive update closure to all global `StateBus` keys referenced by `keys`
    /// AND registers it into `row_updaters` if it references any local `<for>` variable.
    fn bind_keys(&self, keys: HashSet<String>, updater: impl Fn() + 'static) {
        let cb: Rc<dyn Fn()> = Rc::new(updater);
        cb();

        let local_names = self.local_names();
        let mut uses_local = false;
        let mut global_keys = Vec::new();
        for k in keys {
            let root = k.split('.').next().unwrap_or(k.as_str());
            if local_names.contains(root) {
                uses_local = true;
            } else {
                global_keys.push(k);
            }
        }

        if !global_keys.is_empty() {
            let cb_bus = Rc::clone(&cb);
            let ids = self.bus.subscribe_many(global_keys, move || cb_bus());
            self.subs.borrow_mut().extend(ids);
        }

        if uses_local
            && let Some(ref list) = self.row_updaters
        {
            list.borrow_mut().push(cb);
        }
    }

    fn snapshot_locals(&self) -> Vec<LocalRowBinding> {
        self.locals.clone()
    }
}

/// Compiles all expanded `<window>` nodes into live GTK4 layer-shell windows bound to `bus`.
pub fn compile_windows(
    app: &gtk4::Application,
    nodes: &[TemplateNode],
    bus: &StateBus,
    anim_cfg: &AnimationsConfig,
) -> CompiledRuntime {
    let subs = Rc::new(RefCell::new(SubscriptionGroup::new(bus.clone())));
    let ctx = CompileCtx {
        bus: bus.clone(),
        anim_cfg: anim_cfg.clone(),
        locals: Vec::new(),
        subs: Rc::clone(&subs),
        row_updaters: None,
        indicator_hook: None,
    };

    let mut windows = Vec::new();
    for node in nodes {
        if let TemplateNode::Element(el) = node
            && el.tag == "window"
            && let Some(win) = compile_window(app, el, &ctx)
        {
            windows.push(win);
        }
    }

    // Move ownership of SubscriptionGroup out of Rc<RefCell> cleanly.
    let owned_subs = std::mem::replace(
        &mut *subs.borrow_mut(),
        SubscriptionGroup::new(bus.clone()),
    );
    CompiledRuntime {
        windows,
        subs: owned_subs,
    }
}

fn compile_window(
    app: &gtk4::Application,
    el: &ElementNode,
    ctx: &CompileCtx,
) -> Option<gtk4::ApplicationWindow> {
    let name = el.static_attr("name").unwrap_or("ashell-widget");
    let layer = match el.static_attr("layer").unwrap_or("top") {
        "background" => Layer::Background,
        "bottom" => Layer::Bottom,
        "overlay" => Layer::Overlay,
        _ => Layer::Top,
    };
    let keyboard = match el.static_attr("keyboard").unwrap_or("none") {
        "on-demand" => KeyboardMode::OnDemand,
        "exclusive" => KeyboardMode::Exclusive,
        _ => KeyboardMode::None,
    };
    let exclusive = parse_bool_attr(el.static_attr("exclusive"), false);

    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(name)
        .css_classes(["ashell-window", "ashell-dsl-window"])
        .build();

    window.init_layer_shell();
    window.set_namespace(Some(name));
    window.set_layer(layer);

    if let Some(anchor_str) = el.static_attr("anchor") {
        for tok in anchor_str.split_whitespace() {
            match tok {
                "top" => window.set_anchor(Edge::Top, true),
                "bottom" => window.set_anchor(Edge::Bottom, true),
                "left" => window.set_anchor(Edge::Left, true),
                "right" => window.set_anchor(Edge::Right, true),
                _ => {}
            }
        }
    }

    let uniform_margin = el
        .static_attr("margin")
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0);
    window.set_margin(
        Edge::Top,
        el.static_attr("margin-top")
            .and_then(|s| s.parse().ok())
            .unwrap_or(uniform_margin),
    );
    window.set_margin(
        Edge::Bottom,
        el.static_attr("margin-bottom")
            .and_then(|s| s.parse().ok())
            .unwrap_or(uniform_margin),
    );
    window.set_margin(
        Edge::Left,
        el.static_attr("margin-left")
            .and_then(|s| s.parse().ok())
            .unwrap_or(uniform_margin),
    );
    window.set_margin(
        Edge::Right,
        el.static_attr("margin-right")
            .and_then(|s| s.parse().ok())
            .unwrap_or(uniform_margin),
    );

    if exclusive {
        window.auto_exclusive_zone_enable();
    } else {
        window.set_exclusive_zone(0);
    }

    let content = compile_single_child(&el.children, ctx);

    let anim_in_raw = el.static_attr("anim-in");
    let anim_out_raw = el.static_attr("anim-out");
    let has_anim = anim_in_raw.is_some() || anim_out_raw.is_some();

    let anim_box = if has_anim {
        let ab = AnimBox::new();
        let open_spec = anim_in_raw
            .map(|s| parse_inline_anim_spec(s, false, &ctx.anim_cfg))
            .unwrap_or_else(|| ctx.anim_cfg.resolve_panel("default", false, 0.5).open);
        let close_spec = anim_out_raw
            .map(|s| parse_inline_anim_spec(s, true, &ctx.anim_cfg))
            .unwrap_or_else(|| ctx.anim_cfg.resolve_panel("default", false, 0.5).close);
        ab.set_panel_anim(ResolvedPanelAnim {
            open: open_spec,
            close: close_spec,
            speed_multiplier: ctx.anim_cfg.speed_multiplier,
        });
        if let Some(ref c) = content {
            ab.set_child(Some(c));
        }
        window.set_child(Some(&ab));
        Some(ab)
    } else {
        if let Some(ref c) = content {
            window.set_child(Some(c));
        }
        None
    };

    apply_universal_attrs(window.upcast_ref(), el, ctx, false);

    if let Some(visible_raw) = el.static_attr("visible")
        && let Ok(vis_expr) = Expr::parse(visible_raw.trim())
    {
        if let Some(ref ab) = anim_box {
            let win_closed = window.clone();
            ab.set_on_closed(move || {
                win_closed.set_keyboard_mode(KeyboardMode::None);
                win_closed.set_visible(false);
            });
            ab.snap_closed();
        }
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let keys = vis_expr.referenced_keys();
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let win_cb = window.clone();
        let ab_cb = anim_box.clone();
        let last_vis = Rc::new(Cell::new(false));
        let initialized = Rc::new(Cell::new(false));

        ctx.bind_keys(keys, move || {
            let scope = scope_from_locals(&locals);
            let show = vis_expr
                .eval(&bus, &scope)
                .map(|v| v.is_truthy())
                .unwrap_or(false);
            let prev = last_vis.replace(show);
            let first = !initialized.replace(true);
            if !first && prev == show {
                return;
            }
            if show {
                win_cb.set_keyboard_mode(keyboard);
                win_cb.set_visible(true);
                if let Some(ref ab) = ab_cb {
                    ab.open();
                }
            } else if let Some(ref ab) = ab_cb {
                if first {
                    ab.snap_closed();
                    win_cb.set_keyboard_mode(KeyboardMode::None);
                    win_cb.set_visible(false);
                } else {
                    ab.close();
                }
            } else {
                win_cb.set_keyboard_mode(KeyboardMode::None);
                win_cb.set_visible(false);
            }
        });
    } else {
        window.set_keyboard_mode(keyboard);
        window.present();
        if let Some(ref ab) = anim_box {
            ab.snap_closed();
            ab.open();
        }
    }

    Some(window)
}

fn compile_single_child(children: &[TemplateNode], ctx: &CompileCtx) -> Option<gtk4::Widget> {
    let mut built = Vec::new();
    for ch in children {
        if let Some(w) = compile_node_standalone(ch, ctx) {
            built.push(w);
        }
    }
    match built.len() {
        0 => None,
        1 => built.into_iter().next(),
        _ => {
            let bx = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            for w in built {
                bx.append(&w);
            }
            Some(bx.upcast())
        }
    }
}

fn compile_node_standalone(node: &TemplateNode, ctx: &CompileCtx) -> Option<gtk4::Widget> {
    match node {
        TemplateNode::Source(_) | TemplateNode::Slot { .. } => None,
        TemplateNode::Element(el) => compile_element(el, ctx),
        TemplateNode::If { test, children, .. } => {
            let child_widget = compile_single_child(children, ctx)?;
            bind_visibility(&child_widget, test.clone(), ctx);
            Some(child_widget)
        }
        TemplateNode::For {
            item_var,
            list_expr,
            key_expr,
            children,
            ..
        } => {
            let wrapper = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            mount_for_into_container(
                ForContainer::Box {
                    parent: wrapper.clone(),
                    anchor_prev: None,
                },
                item_var,
                list_expr,
                key_expr.as_ref(),
                children,
                ctx,
            );
            Some(wrapper.upcast())
        }
    }
}

fn compile_element(el: &ElementNode, ctx: &CompileCtx) -> Option<gtk4::Widget> {
    let widget: gtk4::Widget = match el.tag.as_str() {
        "box" => {
            let orientation = match el.static_attr("orientation").unwrap_or("horizontal") {
                "vertical" => gtk4::Orientation::Vertical,
                _ => gtk4::Orientation::Horizontal,
            };
            let spacing = el
                .static_attr("spacing")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            let bx = gtk4::Box::new(orientation, spacing);
            if parse_bool_attr(el.static_attr("homogeneous"), false) {
                bx.set_homogeneous(true);
            }
            append_children_to_box(&bx, &el.children, ctx);
            bx.upcast()
        }
        "centerbox" => {
            let cb = gtk4::CenterBox::new();
            let orientation = match el.static_attr("orientation").unwrap_or("horizontal") {
                "vertical" => gtk4::Orientation::Vertical,
                _ => gtk4::Orientation::Horizontal,
            };
            cb.set_orientation(orientation);
            let mut positional_idx = 0usize;
            for ch in &el.children {
                let slot = match ch {
                    TemplateNode::Element(child_el) => child_el.slot_attr.as_deref(),
                    _ => None,
                };
                if let Some(w) = compile_node_standalone(ch, ctx) {
                    match slot {
                        Some("start") => cb.set_start_widget(Some(&w)),
                        Some("center") => cb.set_center_widget(Some(&w)),
                        Some("end") => cb.set_end_widget(Some(&w)),
                        _ => {
                            match positional_idx {
                                0 => cb.set_start_widget(Some(&w)),
                                1 => cb.set_center_widget(Some(&w)),
                                _ => cb.set_end_widget(Some(&w)),
                            }
                            positional_idx += 1;
                        }
                    }
                }
            }
            cb.upcast()
        }
        "overlay" => compile_overlay(el, ctx),
        "scroll" => {
            let sw = gtk4::ScrolledWindow::new();
            let hp = parse_policy(el.static_attr("hpolicy").unwrap_or("never"));
            let vp = parse_policy(el.static_attr("vpolicy").unwrap_or("automatic"));
            sw.set_policy(hp, vp);
            sw.set_propagate_natural_height(true);
            if let Some(mh) = el.static_attr("max-height").and_then(|s| s.parse::<i32>().ok()) {
                sw.set_max_content_height(mh.max(1));
            }
            if let Some(mw) = el.static_attr("max-width").and_then(|s| s.parse::<i32>().ok()) {
                sw.set_max_content_width(mw.max(1));
            }
            if let Some(child) = compile_single_child(&el.children, ctx) {
                sw.set_child(Some(&child));
            }
            sw.upcast()
        }
        "grid" => {
            let fb = gtk4::FlowBox::new();
            fb.set_selection_mode(gtk4::SelectionMode::None);
            fb.set_homogeneous(true);
            if let Some(rs) = el.static_attr("row-spacing").and_then(|s| s.parse::<u32>().ok()) {
                fb.set_row_spacing(rs);
            }
            if let Some(cs) = el.static_attr("col-spacing").and_then(|s| s.parse::<u32>().ok()) {
                fb.set_column_spacing(cs);
            }
            if let Some(cols) = el.static_attr("columns").and_then(|s| s.parse::<u32>().ok()) {
                let c = cols.max(1);
                fb.set_min_children_per_line(c);
                fb.set_max_children_per_line(c);
            }
            for ch in &el.children {
                match ch {
                    TemplateNode::For {
                        item_var,
                        list_expr,
                        key_expr,
                        children,
                        ..
                    } => {
                        mount_for_into_container(
                            ForContainer::FlowBox { parent: fb.clone() },
                            item_var,
                            list_expr,
                            key_expr.as_ref(),
                            children,
                            ctx,
                        );
                    }
                    other => {
                        if let Some(w) = compile_node_standalone(other, ctx) {
                            fb.append(&w);
                        }
                    }
                }
            }
            fb.upcast()
        }
        "stack" => {
            let stack = gtk4::Stack::new();
            let transition = match el.static_attr("transition").unwrap_or("none") {
                "crossfade" => gtk4::StackTransitionType::Crossfade,
                _ => gtk4::StackTransitionType::None,
            };
            stack.set_transition_type(transition);
            for (idx, ch) in el.children.iter().enumerate() {
                let page_name = match ch {
                    TemplateNode::Element(cel) => cel
                        .static_attr("name")
                        .map(str::to_owned)
                        .unwrap_or_else(|| idx.to_string()),
                    _ => idx.to_string(),
                };
                if let Some(w) = compile_node_standalone(ch, ctx) {
                    stack.add_named(&w, Some(&page_name));
                }
            }
            if let Some(active_attr) = el.attr("active") {
                let stack_cb = stack.clone();
                bind_attr_string(active_attr, ctx, move |val| {
                    if !val.is_empty() {
                        stack_cb.set_visible_child_name(&val);
                    }
                });
            }
            stack.upcast()
        }
        "anim" => compile_anim_container(el, ctx),
        "indicator" => compile_standalone_indicator(el, ctx),
        "label" => compile_label(el, ctx),
        "icon" => compile_icon(el, ctx),
        "image" => compile_image(el, ctx),
        "button" => compile_button(el, ctx),
        "slider" => compile_slider(el, ctx),
        "switch" => compile_switch(el, ctx),
        "entry" => compile_entry(el, ctx),
        "progress" => compile_progress(el, ctx),
        _ => return None,
    };

    let skip_click_gesture = el.tag == "button";
    apply_universal_attrs(&widget, el, ctx, skip_click_gesture);
    Some(widget)
}

fn append_children_to_box(bx: &gtk4::Box, children: &[TemplateNode], ctx: &CompileCtx) {
    for ch in children {
        match ch {
            TemplateNode::For {
                item_var,
                list_expr,
                key_expr,
                children: for_children,
                ..
            } => {
                let anchor_prev = bx.last_child();
                mount_for_into_container(
                    ForContainer::Box {
                        parent: bx.clone(),
                        anchor_prev,
                    },
                    item_var,
                    list_expr,
                    key_expr.as_ref(),
                    for_children,
                    ctx,
                );
            }
            other => {
                if let Some(w) = compile_node_standalone(other, ctx) {
                    bx.append(&w);
                }
            }
        }
    }
}

thread_local! {
    static LAST_CLICKED_WIDGET: RefCell<Option<glib::WeakRef<gtk4::Widget>>> =
        const { RefCell::new(None) };
}

/// Returns the most recently clicked declarative widget (still alive and mapped),
/// used by actions like `tray.menu(id)` to anchor popovers next to the clicked icon.
pub fn last_clicked_widget() -> Option<gtk4::Widget> {
    LAST_CLICKED_WIDGET.with(|slot| slot.borrow().as_ref().and_then(|w| w.upgrade()))
}

fn record_clicked_widget(widget: &gtk4::Widget) {
    LAST_CLICKED_WIDGET.with(|slot| {
        *slot.borrow_mut() = Some(widget.downgrade());
    });
}

fn compile_overlay(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    // Special fast path for `<overlay><indicator ... /><box>...</box></overlay>` (as in bar.xml):
    // wrap the content sibling directly inside `SlidingIndicator` so the spring pill paints behind!
    let indicator_idx = el.children.iter().position(|ch| {
        matches!(ch, TemplateNode::Element(cel) if cel.tag == "indicator")
    });

    if let Some(idx) = indicator_idx
        && let TemplateNode::Element(ind_el) = &el.children[idx]
    {
        let indicator = build_sliding_indicator(ind_el, &ctx.anim_cfg);
        let target_class = ind_el
            .static_attr("target")
            .unwrap_or(".active")
            .trim_start_matches('.')
            .to_owned();
        let container_cell: Rc<RefCell<Option<gtk4::Widget>>> = Rc::new(RefCell::new(None));
        let hook = IndicatorHook {
            indicator: indicator.clone(),
            target_class,
            container: Rc::clone(&container_cell),
        };
        let child_ctx = ctx.with_indicator(hook.clone());

        let rest: Vec<TemplateNode> = el
            .children
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != idx)
            .map(|(_, n)| n.clone())
            .collect();

        if let Some(content) = compile_single_child(&rest, &child_ctx) {
            indicator.set_child(Some(&content));
            *container_cell.borrow_mut() = Some(content);
            hook.sync_container();
        }
        return indicator.upcast();
    }

    let ov = gtk4::Overlay::new();
    let mut has_base = false;
    for ch in &el.children {
        if let Some(w) = compile_node_standalone(ch, ctx) {
            if !has_base {
                ov.set_child(Some(&w));
                has_base = true;
            } else {
                ov.add_overlay(&w);
            }
        }
    }
    ov.upcast()
}

fn build_sliding_indicator(el: &ElementNode, anim_cfg: &AnimationsConfig) -> SlidingIndicator {
    let ind = SlidingIndicator::new();
    let spring_name = el.static_attr("spring").or(Some("snappy"));
    let spring = anim_cfg.resolve_spring(spring_name, SpringParams::snappy());
    let stretch = el
        .static_attr("stretch")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(anim_cfg.workspace_indicator.stretch);
    let enabled = anim_cfg.enabled && !anim_cfg.reduce_motion;
    ind.configure(enabled, spring, stretch, anim_cfg.speed_multiplier, 999);
    ind
}

fn compile_standalone_indicator(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let ind = build_sliding_indicator(el, &ctx.anim_cfg);
    let target_class = el
        .static_attr("target")
        .unwrap_or(".active")
        .trim_start_matches('.')
        .to_owned();
    let container_cell: Rc<RefCell<Option<gtk4::Widget>>> = Rc::new(RefCell::new(None));
    let hook = IndicatorHook {
        indicator: ind.clone(),
        target_class,
        container: Rc::clone(&container_cell),
    };
    let child_ctx = ctx.with_indicator(hook.clone());
    if let Some(content) = compile_single_child(&el.children, &child_ctx) {
        ind.set_child(Some(&content));
        *container_cell.borrow_mut() = Some(content);
        hook.sync_container();
    }
    ind.upcast()
}

fn compile_anim_container(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let ab = AnimBox::new();
    let open_spec = el
        .static_attr("in")
        .map(|s| parse_inline_anim_spec(s, false, &ctx.anim_cfg))
        .unwrap_or_else(|| ctx.anim_cfg.resolve_panel("default", false, 0.5).open);
    let close_spec = el
        .static_attr("out")
        .map(|s| parse_inline_anim_spec(s, true, &ctx.anim_cfg))
        .unwrap_or_else(|| ctx.anim_cfg.resolve_panel("default", false, 0.5).close);
    let (mut open_spec, mut close_spec) = (open_spec, close_spec);
    if let Some(origin) = el.static_attr("origin") {
        let (ox, oy) = parse_origin(origin);
        open_spec.origin_x = ox;
        open_spec.origin_y = oy;
        close_spec.origin_x = ox;
        close_spec.origin_y = oy;
    }
    ab.set_panel_anim(ResolvedPanelAnim {
        open: open_spec,
        close: close_spec,
        speed_multiplier: ctx.anim_cfg.speed_multiplier,
    });
    if let Some(child) = compile_single_child(&el.children, ctx) {
        ab.set_child(Some(&child));
    }

    if let Some(vis_raw) = el.static_attr("visible")
        && let Ok(vis_expr) = Expr::parse(vis_raw.trim())
    {
        let ab_closed = ab.clone();
        ab.set_on_closed(move || {
            ab_closed.set_visible(false);
        });
        ab.snap_closed();
        ab.set_visible(false);

        let keys = vis_expr.referenced_keys();
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let ab_cb = ab.clone();
        let last = Rc::new(Cell::new(false));
        let initialized = Rc::new(Cell::new(false));
        ctx.bind_keys(keys, move || {
            let scope = scope_from_locals(&locals);
            let show = vis_expr
                .eval(&bus, &scope)
                .map(|v| v.is_truthy())
                .unwrap_or(false);
            let prev = last.replace(show);
            let first = !initialized.replace(true);
            if !first && prev == show {
                return;
            }
            if show {
                ab_cb.set_visible(true);
                ab_cb.open();
            } else if first {
                ab_cb.snap_closed();
                ab_cb.set_visible(false);
            } else {
                ab_cb.close();
            }
        });
    } else {
        ab.open();
    }

    ab.upcast()
}

fn compile_label(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let label = gtk4::Label::new(None);
    let ellipsize = match el.static_attr("ellipsize").unwrap_or("none") {
        "start" => pango::EllipsizeMode::Start,
        "middle" => pango::EllipsizeMode::Middle,
        "end" => pango::EllipsizeMode::End,
        _ => pango::EllipsizeMode::None,
    };
    label.set_ellipsize(ellipsize);
    if let Some(mc) = el.static_attr("max-chars").and_then(|s| s.parse::<i32>().ok()) {
        label.set_max_width_chars(mc);
    }
    if parse_bool_attr(el.static_attr("wrap"), false) {
        label.set_wrap(true);
    }
    let use_markup = parse_bool_attr(el.static_attr("markup"), false);
    if let Some(text_attr) = el.attr("text") {
        let lbl_cb = label.clone();
        bind_attr_string(text_attr, ctx, move |text| {
            if use_markup {
                lbl_cb.set_markup(&text);
            } else {
                lbl_cb.set_text(&text);
            }
        });
    }
    label.upcast()
}

fn compile_icon(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let img = gtk4::Image::new();
    if let Some(sz) = el.static_attr("size").and_then(|s| s.parse::<i32>().ok()) {
        img.set_pixel_size(sz.max(8));
    }
    if let Some(name_attr) = el.attr("name") {
        let img_cb = img.clone();
        bind_attr_string(name_attr, ctx, move |name| {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                img_cb.clear();
            } else {
                img_cb.set_icon_name(Some(trimmed));
            }
        });
    }
    img.upcast()
}

fn compile_image(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let pic = gtk4::Picture::new();
    let fit = match el.static_attr("fit").unwrap_or("contain") {
        "cover" => gtk4::ContentFit::Cover,
        _ => gtk4::ContentFit::Contain,
    };
    pic.set_content_fit(fit);
    pic.set_can_shrink(true);
    let req_w = el
        .static_attr("width")
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(-1);
    let req_h = el
        .static_attr("height")
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(-1);
    if let Some(src_attr) = el.attr("src") {
        let pic_cb = pic.clone();
        bind_attr_string(src_attr, ctx, move |src| {
            let trimmed = src.trim();
            let local_path = trimmed
                .strip_prefix("file://")
                .map(str::to_owned)
                .unwrap_or_else(|| trimmed.to_owned());
            if !trimmed.is_empty() && Path::new(&local_path).is_file() {
                pic_cb.set_size_request(req_w, req_h);
                pic_cb.set_filename(Some(&local_path));
            } else {
                pic_cb.set_paintable(None::<&gdk::Paintable>);
                pic_cb.set_size_request(0, 0);
            }
        });
    }
    pic.upcast()
}

fn compile_button(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let btn = gtk4::Button::builder()
        .can_focus(false)
        .focus_on_click(false)
        .build();

    if let Some(child) = compile_single_child(&el.children, ctx) {
        btn.set_child(Some(&child));
    }

    if let Some(disabled_raw) = el.static_attr("disabled")
        && let Ok(expr) = Expr::parse(disabled_raw.trim())
    {
        let keys = expr.referenced_keys();
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let btn_cb = btn.clone();
        ctx.bind_keys(keys, move || {
            let scope = scope_from_locals(&locals);
            let disabled = expr
                .eval(&bus, &scope)
                .map(|v| v.is_truthy())
                .unwrap_or(false);
            btn_cb.set_sensitive(!disabled);
        });
    }

    for (ev_name, expr) in &el.events {
        if ev_name == "click" {
            let bus = ctx.bus.clone();
            let locals = ctx.snapshot_locals();
            let expr_c = expr.clone();
            btn.connect_clicked(move |b| {
                record_clicked_widget(b.upcast_ref());
                let scope = scope_from_locals(&locals);
                if let Err(err) = expr_c.exec(&bus, &scope) {
                    eprintln!("ashell: on:click error: {err}");
                }
            });
        }
    }

    btn.upcast()
}

/// Drag-guarded slider synchronizer preventing thumb snap-back during pointer drag
/// and throttling outgoing action dispatches.
struct DslSliderSync {
    pressed: Cell<bool>,
    cooldown_until: Cell<Option<Instant>>,
    syncing: Cell<bool>,
    pending: Cell<Option<f64>>,
    throttle_active: Cell<bool>,
}

impl DslSliderSync {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            pressed: Cell::new(false),
            cooldown_until: Cell::new(None),
            syncing: Cell::new(false),
            pending: Cell::new(None),
            throttle_active: Cell::new(false),
        })
    }

    fn bump_cooldown(&self) {
        self.cooldown_until
            .set(Some(Instant::now() + Duration::from_millis(SLIDER_COOLDOWN_MS)));
    }

    fn is_user_active(&self) -> bool {
        self.pressed.get()
            || self
                .cooldown_until
                .get()
                .is_some_and(|until| Instant::now() < until)
    }

    fn attach_drag_guard(self: &Rc<Self>, scale: &gtk4::Scale) {
        let gesture = gtk4::GestureClick::new();
        gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let s1 = Rc::clone(self);
        gesture.connect_pressed(move |_, _, _, _| {
            s1.pressed.set(true);
            s1.bump_cooldown();
        });
        let s2 = Rc::clone(self);
        gesture.connect_released(move |_, _, _, _| {
            s2.pressed.set(false);
            s2.bump_cooldown();
        });
        let s3 = Rc::clone(self);
        gesture.connect_stopped(move |_| {
            s3.pressed.set(false);
            s3.bump_cooldown();
        });
        scale.add_controller(gesture);
    }

    fn on_user_value(self: &Rc<Self>, val: f64, send: Rc<dyn Fn(f64)>) {
        self.bump_cooldown();
        self.pending.set(Some(val));
        if !self.throttle_active.replace(true) {
            if let Some(v) = self.pending.take() {
                send(v);
            }
            let s = Rc::clone(self);
            glib::timeout_add_local_once(Duration::from_millis(SLIDER_THROTTLE_MS), move || {
                s.throttle_active.set(false);
                if let Some(v) = s.pending.take() {
                    send(v);
                }
            });
        }
    }
}

fn compile_slider(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let min = el
        .static_attr("min")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let max = el
        .static_attr("max")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(100.0);
    let step = el
        .static_attr("step")
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(1.0)
        .max(0.01);

    let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, min, max.max(min + step), step);
    scale.set_draw_value(false);
    scale.set_hexpand(true);

    let sync = DslSliderSync::new();
    sync.attach_drag_guard(&scale);

    if let Some(val_raw) = el.static_attr("value")
        && let Ok(expr) = Expr::parse(val_raw.trim())
    {
        let keys = expr.referenced_keys();
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let scale_cb = scale.clone();
        let sync_cb = Rc::clone(&sync);
        ctx.bind_keys(keys, move || {
            if sync_cb.is_user_active() {
                return;
            }
            let scope = scope_from_locals(&locals);
            if let Ok(v) = expr.eval(&bus, &scope)
                && let Some(num) = v.as_f64()
            {
                sync_cb.syncing.set(true);
                scale_cb.set_value(num.clamp(min, max));
                sync_cb.syncing.set(false);
            }
        });
    }

    if let Some((_, on_change)) = el.events.iter().find(|(n, _)| n == "change") {
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let expr_c = on_change.clone();
        let send: Rc<dyn Fn(f64)> = Rc::new(move |val| {
            let mut scope = scope_from_locals(&locals);
            scope.set_event_value(Value::Float(val));
            if let Err(err) = expr_c.exec(&bus, &scope) {
                eprintln!("ashell: on:change error: {err}");
            }
        });
        let sync_ch = Rc::clone(&sync);
        scale.connect_value_changed(move |sc| {
            if sync_ch.syncing.get() {
                return;
            }
            sync_ch.on_user_value(sc.value(), Rc::clone(&send));
        });
    }

    scale.upcast()
}

fn compile_switch(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let sw = gtk4::Switch::new();
    let syncing = Rc::new(Cell::new(false));

    if let Some(active_raw) = el.static_attr("active")
        && let Ok(expr) = Expr::parse(active_raw.trim())
    {
        let keys = expr.referenced_keys();
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let sw_cb = sw.clone();
        let sync_cb = Rc::clone(&syncing);
        ctx.bind_keys(keys, move || {
            let scope = scope_from_locals(&locals);
            let active = expr
                .eval(&bus, &scope)
                .map(|v| v.is_truthy())
                .unwrap_or(false);
            if sw_cb.is_active() != active {
                sync_cb.set(true);
                sw_cb.set_active(active);
                sync_cb.set(false);
            }
        });
    }

    if let Some((_, on_toggle)) = el.events.iter().find(|(n, _)| n == "toggle") {
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let expr_c = on_toggle.clone();
        let sync_ev = Rc::clone(&syncing);
        sw.connect_state_set(move |_, active| {
            if sync_ev.get() {
                return glib::Propagation::Proceed;
            }
            let mut scope = scope_from_locals(&locals);
            scope.set_event_value(Value::Bool(active));
            if let Err(err) = expr_c.exec(&bus, &scope) {
                eprintln!("ashell: on:toggle error: {err}");
            }
            glib::Propagation::Proceed
        });
    }

    sw.upcast()
}

fn compile_entry(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let entry = gtk4::Entry::new();
    let syncing = Rc::new(Cell::new(false));

    if let Some(ph) = el.static_attr("placeholder") {
        entry.set_placeholder_text(Some(ph));
    }
    if parse_bool_attr(el.static_attr("password"), false) {
        entry.set_visibility(false);
    }

    if let Some(text_attr) = el.attr("text") {
        let entry_cb = entry.clone();
        let sync_cb = Rc::clone(&syncing);
        bind_attr_string(text_attr, ctx, move |text| {
            if entry_cb.text().as_str() != text {
                sync_cb.set(true);
                entry_cb.set_text(&text);
                sync_cb.set(false);
            }
        });
    }

    for (ev_name, expr) in &el.events {
        match ev_name.as_str() {
            "change" => {
                let bus = ctx.bus.clone();
                let locals = ctx.snapshot_locals();
                let expr_c = expr.clone();
                let sync_ev = Rc::clone(&syncing);
                entry.connect_changed(move |e| {
                    if sync_ev.get() {
                        return;
                    }
                    let mut scope = scope_from_locals(&locals);
                    scope.set_event_value(Value::String(e.text().to_string()));
                    if let Err(err) = expr_c.exec(&bus, &scope) {
                        eprintln!("ashell: on:change error: {err}");
                    }
                });
            }
            "submit" => {
                let bus = ctx.bus.clone();
                let locals = ctx.snapshot_locals();
                let expr_c = expr.clone();
                entry.connect_activate(move |e| {
                    let mut scope = scope_from_locals(&locals);
                    scope.set_event_value(Value::String(e.text().to_string()));
                    if let Err(err) = expr_c.exec(&bus, &scope) {
                        eprintln!("ashell: on:submit error: {err}");
                    }
                });
            }
            "escape" => {
                let key_ctrl = gtk4::EventControllerKey::new();
                let bus = ctx.bus.clone();
                let locals = ctx.snapshot_locals();
                let expr_c = expr.clone();
                key_ctrl.connect_key_pressed(move |_, key, _, _| {
                    if key == gdk::Key::Escape {
                        let scope = scope_from_locals(&locals);
                        if let Err(err) = expr_c.exec(&bus, &scope) {
                            eprintln!("ashell: on:escape error: {err}");
                        }
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
                entry.add_controller(key_ctrl);
            }
            _ => {}
        }
    }

    entry.upcast()
}

fn compile_progress(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let pb = gtk4::ProgressBar::new();
    if el.static_attr("orientation") == Some("vertical") {
        pb.set_orientation(gtk4::Orientation::Vertical);
    }
    if let Some(val_raw) = el.static_attr("value")
        && let Ok(expr) = Expr::parse(val_raw.trim())
    {
        let keys = expr.referenced_keys();
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let pb_cb = pb.clone();
        ctx.bind_keys(keys, move || {
            let scope = scope_from_locals(&locals);
            if let Ok(v) = expr.eval(&bus, &scope)
                && let Some(num) = v.as_f64()
            {
                let frac = if num > 1.0 && num <= 100.0 {
                    num / 100.0
                } else {
                    num
                };
                pb_cb.set_fraction(frac.clamp(0.0, 1.0));
            }
        });
    }
    pb.upcast()
}

fn mount_for_into_container(
    container: ForContainer,
    item_var: &str,
    list_expr: &Expr,
    key_expr: Option<&Expr>,
    children: &[TemplateNode],
    ctx: &CompileCtx,
) {
    let reconciler: Rc<RefCell<KeyedReconciler<String, GtkForSlot>>> =
        Rc::new(RefCell::new(KeyedReconciler::new()));

    let keys = list_expr.referenced_keys();
    let list_expr_c = list_expr.clone();
    let key_expr_c = key_expr.cloned();
    let item_var_s = item_var.to_owned();
    let template_children = children.to_vec();
    let bus = ctx.bus.clone();
    let anim_cfg = ctx.anim_cfg.clone();
    let parent_locals = ctx.snapshot_locals();
    let indicator_hook = ctx.indicator_hook.clone();

    ctx.bind_keys(keys, move || {
        let scope = scope_from_locals(&parent_locals);
        let list_val = list_expr_c.eval(&bus, &scope).unwrap_or(Value::Null);
        let items = list_val.as_list().unwrap_or(&[]);

        let keyed_items: Vec<(String, Value)> = items
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let key = if let Some(ref ke) = key_expr_c {
                    let mut item_scope = scope.clone();
                    item_scope.set_local(item_var_s.clone(), item.clone());
                    ke.eval(&bus, &item_scope)
                        .map(|v| v.to_display_string())
                        .unwrap_or_else(|_| idx.to_string())
                } else {
                    idx.to_string()
                };
                (key, item.clone())
            })
            .collect();

        let container_ref = container.clone();
        let bus_ref = bus.clone();
        let anim_ref = anim_cfg.clone();
        let parent_locals_ref = parent_locals.clone();
        let ind_ref = indicator_hook.clone();

        reconciler.borrow_mut().reconcile(
            keyed_items,
            |item_val| {
                let item_cell = Rc::new(RefCell::new(item_val.clone()));
                let row_subs = Rc::new(RefCell::new(SubscriptionGroup::new(bus_ref.clone())));
                let row_updaters: RowUpdaters = Rc::new(RefCell::new(Vec::new()));

                let row_ctx = CompileCtx {
                    bus: bus_ref.clone(),
                    anim_cfg: anim_ref.clone(),
                    locals: parent_locals_ref.clone(),
                    subs: Rc::clone(&row_subs),
                    row_updaters: None,
                    indicator_hook: ind_ref.clone(),
                }
                .with_row_scope(
                    item_var_s.clone(),
                    Rc::clone(&item_cell),
                    Rc::clone(&row_subs),
                    Rc::clone(&row_updaters),
                );

                let widget = compile_single_child(&template_children, &row_ctx)
                    .unwrap_or_else(|| gtk4::Box::new(gtk4::Orientation::Horizontal, 0).upcast());

                let owned_subs = std::mem::replace(
                    &mut *row_subs.borrow_mut(),
                    SubscriptionGroup::new(bus_ref.clone()),
                );

                let updaters_cb = Rc::clone(&row_updaters);
                let cell_cb = Rc::clone(&item_cell);
                GtkForSlot {
                    widget,
                    on_item_update: Box::new(move |new_val| {
                        *cell_cb.borrow_mut() = new_val.clone();
                        let list = updaters_cb.borrow().clone();
                        for f in list {
                            f();
                        }
                    }),
                    _subs: owned_subs,
                }
            },
            |slot, new_val| {
                (slot.on_item_update)(new_val);
            },
            |slot, prev| {
                container_ref.place(&slot.widget, prev.map(|p| &p.widget));
            },
            |slot| {
                container_ref.remove(&slot.widget);
            },
        );

        if let Some(ref hook) = indicator_hook {
            hook.sync_container();
        }
    });
}

fn apply_universal_attrs(
    widget: &gtk4::Widget,
    el: &ElementNode,
    ctx: &CompileCtx,
    skip_left_click_gesture: bool,
) {
    if let Some(id) = el.static_attr("id") {
        widget.set_widget_name(id);
    }
    if let Some(halign) = el.static_attr("halign") {
        widget.set_halign(parse_align(halign));
    }
    if let Some(valign) = el.static_attr("valign") {
        widget.set_valign(parse_align(valign));
    }
    if let Some(hexp) = el.static_attr("hexpand") {
        widget.set_hexpand(parse_bool_attr(Some(hexp), false));
    }
    if let Some(vexp) = el.static_attr("vexpand") {
        widget.set_vexpand(parse_bool_attr(Some(vexp), false));
    }
    if el.tag != "image" {
        let req_w = el
            .static_attr("width")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(-1);
        let req_h = el
            .static_attr("height")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(-1);
        if req_w > 0 || req_h > 0 {
            widget.set_size_request(req_w, req_h);
        }
    }

    if let Some(class_attr) = el.attr("class") {
        match class_attr {
            AttrValue::Static(s) => {
                for cls in s.split_whitespace() {
                    widget.add_css_class(cls);
                }
            }
            AttrValue::Template(tpl) => {
                let applied: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
                let w_cb = widget.clone();
                bind_template_string(tpl, ctx, move |classes_str| {
                    let mut prev = applied.borrow_mut();
                    for old in prev.drain(..) {
                        w_cb.remove_css_class(&old);
                    }
                    for cls in classes_str.split_whitespace() {
                        w_cb.add_css_class(cls);
                        prev.push(cls.to_owned());
                    }
                });
            }
        }
    }

    if let Some(tip_attr) = el.attr("tooltip") {
        let w_cb = widget.clone();
        bind_attr_string(tip_attr, ctx, move |tip| {
            if tip.trim().is_empty() {
                w_cb.set_tooltip_text(None);
            } else {
                w_cb.set_tooltip_text(Some(&tip));
            }
        });
    }

    for (cls_name, expr) in &el.class_bindings {
        let keys = expr.referenced_keys();
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let w_cb = widget.clone();
        let cls = cls_name.clone();
        let expr_c = expr.clone();
        let ind_hook = ctx.indicator_hook.clone();
        ctx.bind_keys(keys, move || {
            let scope = scope_from_locals(&locals);
            let active = expr_c
                .eval(&bus, &scope)
                .map(|v| v.is_truthy())
                .unwrap_or(false);
            if active {
                w_cb.add_css_class(&cls);
            } else {
                w_cb.remove_css_class(&cls);
            }
            if let Some(ref hook) = ind_hook
                && hook.target_class == cls
            {
                if active {
                    hook.indicator.set_target(Some(&w_cb), false);
                } else {
                    hook.sync_container();
                }
            }
        });
    }

    if let Some(ref if_expr) = el.if_expr {
        bind_visibility(widget, if_expr.clone(), ctx);
    }

    // Pointer & scroll event controllers (`on:click`, `on:right-click`, `on:middle-click`, `on:scroll-up/down`)
    let mut scroll_up: Option<Expr> = None;
    let mut scroll_down: Option<Expr> = None;
    for (ev_name, expr) in &el.events {
        match ev_name.as_str() {
            "click" if !skip_left_click_gesture => {
                attach_click(widget, 1, expr.clone(), ctx);
            }
            "middle-click" => {
                attach_click(widget, 2, expr.clone(), ctx);
            }
            "right-click" => {
                attach_click(widget, 3, expr.clone(), ctx);
            }
            "scroll-up" => scroll_up = Some(expr.clone()),
            "scroll-down" => scroll_down = Some(expr.clone()),
            _ => {}
        }
    }
    if scroll_up.is_some() || scroll_down.is_some() {
        let ctrl = gtk4::EventControllerScroll::new(
            gtk4::EventControllerScrollFlags::VERTICAL
                | gtk4::EventControllerScrollFlags::DISCRETE,
        );
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        ctrl.connect_scroll(move |_, _, dy| {
            let scope = scope_from_locals(&locals);
            if dy < 0.0
                && let Some(ref up) = scroll_up
            {
                if let Err(err) = up.exec(&bus, &scope) {
                    eprintln!("ashell: on:scroll-up error: {err}");
                }
                return glib::Propagation::Stop;
            }
            if dy > 0.0
                && let Some(ref down) = scroll_down
            {
                if let Err(err) = down.exec(&bus, &scope) {
                    eprintln!("ashell: on:scroll-down error: {err}");
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        widget.add_controller(ctrl);
    }
}

fn attach_click(widget: &gtk4::Widget, button: u32, expr: Expr, ctx: &CompileCtx) {
    let gesture = gtk4::GestureClick::builder().button(button).build();
    let bus = ctx.bus.clone();
    let locals = ctx.snapshot_locals();
    let weak_w = widget.downgrade();
    gesture.connect_released(move |_, _, _, _| {
        if let Some(w) = weak_w.upgrade() {
            record_clicked_widget(&w);
        }
        let scope = scope_from_locals(&locals);
        if let Err(err) = expr.exec(&bus, &scope) {
            eprintln!("ashell: pointer click error: {err}");
        }
    });
    widget.add_controller(gesture);
}

fn bind_visibility(widget: &gtk4::Widget, expr: Expr, ctx: &CompileCtx) {
    let keys = expr.referenced_keys();
    let bus = ctx.bus.clone();
    let locals = ctx.snapshot_locals();
    let w_cb = widget.clone();
    ctx.bind_keys(keys, move || {
        let scope = scope_from_locals(&locals);
        let visible = expr
            .eval(&bus, &scope)
            .map(|v| v.is_truthy())
            .unwrap_or(false);
        w_cb.set_visible(visible);
    });
}

fn bind_attr_string(attr: &AttrValue, ctx: &CompileCtx, apply: impl Fn(String) + 'static) {
    match attr {
        AttrValue::Static(s) => apply(s.clone()),
        AttrValue::Template(tpl) => bind_template_string(tpl, ctx, apply),
    }
}

fn bind_template_string(tpl: &TemplateString, ctx: &CompileCtx, apply: impl Fn(String) + 'static) {
    let keys = tpl.referenced_keys();
    let bus = ctx.bus.clone();
    let locals = ctx.snapshot_locals();
    let tpl_c = tpl.clone();
    ctx.bind_keys(keys, move || {
        let scope = scope_from_locals(&locals);
        let rendered = tpl_c.eval(&bus, &scope).unwrap_or_default();
        apply(rendered);
    });
}

fn scope_from_locals(locals: &[LocalRowBinding]) -> EvalScope {
    let mut scope = EvalScope::empty();
    for b in locals {
        scope.set_local(b.var_name.clone(), b.value_cell.borrow().clone());
    }
    scope
}

fn parse_bool_attr(raw: Option<&str>, default: bool) -> bool {
    match raw.map(str::trim) {
        Some("true" | "1" | "yes") => true,
        Some("false" | "0" | "no") => false,
        _ => default,
    }
}

fn parse_align(raw: &str) -> gtk4::Align {
    match raw.trim() {
        "start" => gtk4::Align::Start,
        "center" => gtk4::Align::Center,
        "end" => gtk4::Align::End,
        "baseline" => gtk4::Align::Baseline,
        _ => gtk4::Align::Fill,
    }
}

fn parse_policy(raw: &str) -> gtk4::PolicyType {
    match raw.trim() {
        "always" => gtk4::PolicyType::Always,
        "never" => gtk4::PolicyType::Never,
        "external" => gtk4::PolicyType::External,
        _ => gtk4::PolicyType::Automatic,
    }
}

/// Parses compact inline animation specs used in XML attributes `anim-in` / `anim-out`, e.g.:
/// - `"spring-drop"`, `"hinge-3d"`, `"pop-origin"`, `"slide-edge"`, `"fade"`, `"none"`
/// - `"spring(damping: 0.72, stiffness: 600, from: 'scale(0.92) translateY(16px)', origin: 'bottom right')"`
/// - `"shader('pixel-dissolve.glsl', duration: 200ms)"`
/// - `"ease(curve: 'ease-out-cubic', duration: 180ms, from: 'translateY(-12px)')"`
pub fn parse_inline_anim_spec(
    raw: &str,
    is_close: bool,
    anim_cfg: &AnimationsConfig,
) -> AnimTransformSpec {
    let trimmed = raw.trim();
    if !anim_cfg.enabled || trimmed.eq_ignore_ascii_case("none") {
        return AnimTransformSpec {
            instant: true,
            ..AnimTransformSpec::default()
        };
    }
    if anim_cfg.reduce_motion {
        return AnimTransformSpec {
            motion: AnimMotion::Timed {
                curve: EasingCurve::EaseOutCubic,
                duration_secs: if is_close { 0.11 } else { 0.14 },
            },
            from_tx: 0.0,
            from_ty: 0.0,
            from_scale_x: 1.0,
            from_scale_y: 1.0,
            ..AnimTransformSpec::default()
        };
    }

    // Check function-like form: `kind(args...)`
    if let Some(open_paren) = trimmed.find('(')
        && trimmed.ends_with(')')
    {
        let fn_name = trimmed[..open_paren].trim().to_lowercase();
        let inner = &trimmed[open_paren + 1..trimmed.len() - 1];
        let (positional, named) = parse_inline_call_args(inner);

        match fn_name.as_str() {
            "spring" => {
                let mut params = positional
                    .first()
                    .map(|p| anim_cfg.resolve_spring(Some(p.as_str()), SpringParams::bento()))
                    .unwrap_or_else(|| {
                        if is_close {
                            SpringParams::snappy()
                        } else {
                            SpringParams::bento()
                        }
                    });
                if let Some(d) = named.get("damping").and_then(|s| s.parse::<f64>().ok()) {
                    params.damping_ratio = d;
                }
                if let Some(s) = named.get("stiffness").and_then(|s| s.parse::<f64>().ok()) {
                    params.stiffness = s;
                }
                if let Some(e) = named.get("epsilon").and_then(|s| s.parse::<f64>().ok()) {
                    params.epsilon = e;
                }
                let mut spec = AnimTransformSpec {
                    motion: AnimMotion::Spring(params.sanitize()),
                    ..AnimTransformSpec::default()
                };
                if let Some(from) = named.get("from") {
                    apply_from_transform(&mut spec, from);
                }
                if let Some(origin) = named.get("origin") {
                    let (ox, oy) = parse_origin(origin);
                    spec.origin_x = ox;
                    spec.origin_y = oy;
                }
                return spec;
            }
            "shader" => {
                let shader_name = positional
                    .first()
                    .or_else(|| named.get("file"))
                    .or_else(|| named.get("shader"))
                    .cloned();
                let motion = if let Some(dur) = named.get("duration") {
                    let ms = parse_ms_value(dur).unwrap_or(if is_close { 200 } else { 240 });
                    AnimMotion::Timed {
                        curve: EasingCurve::Linear,
                        duration_secs: (f64::from(ms.clamp(20, 2000))) / 1000.0,
                    }
                } else if let Some(sp) = named.get("spring") {
                    AnimMotion::Spring(anim_cfg.resolve_spring(Some(sp.as_str()), SpringParams::bento()))
                } else {
                    AnimMotion::Timed {
                        curve: EasingCurve::Linear,
                        duration_secs: if is_close { 0.20 } else { 0.24 },
                    }
                };
                let mut spec = AnimTransformSpec {
                    motion,
                    shader: shader_name,
                    ..AnimTransformSpec::default()
                };
                if let Some(origin) = named.get("origin") {
                    let (ox, oy) = parse_origin(origin);
                    spec.origin_x = ox;
                    spec.origin_y = oy;
                }
                return spec;
            }
            "ease" => {
                let curve_name = named
                    .get("curve")
                    .or_else(|| positional.first())
                    .map(String::as_str)
                    .unwrap_or("ease-out-cubic");
                let curve = match curve_name {
                    "linear" => EasingCurve::Linear,
                    "ease-out-expo" => EasingCurve::EaseOutExpo,
                    _ => EasingCurve::EaseOutCubic,
                };
                let ms = named
                    .get("duration")
                    .and_then(|s| parse_ms_value(s))
                    .unwrap_or(if is_close { 170 } else { 220 });
                let mut spec = AnimTransformSpec {
                    motion: AnimMotion::Timed {
                        curve,
                        duration_secs: (f64::from(ms.clamp(20, 2000))) / 1000.0,
                    },
                    ..AnimTransformSpec::default()
                };
                if let Some(from) = named.get("from") {
                    apply_from_transform(&mut spec, from);
                }
                if let Some(origin) = named.get("origin") {
                    let (ox, oy) = parse_origin(origin);
                    spec.origin_x = ox;
                    spec.origin_y = oy;
                }
                return spec;
            }
            _ => {}
        }
    }

    // Simple preset names
    let kind = match trimmed.to_lowercase().as_str() {
        "hinge-3d" => AnimKind::Hinge3d,
        "pop-origin" => AnimKind::PopOrigin,
        "slide-edge" => AnimKind::SlideEdge,
        "fade" => AnimKind::Fade,
        _ => AnimKind::SpringDrop,
    };
    let mut cfg_tmp = anim_cfg.clone();
    let mut panel = crate::anim::PanelAnimConfig::default();
    if is_close {
        panel.close.kind = kind;
    } else {
        panel.open.kind = kind;
    }
    cfg_tmp.panels.insert("__inline".to_owned(), panel);
    let resolved = cfg_tmp.resolve_panel("__inline", false, 0.5);
    if is_close {
        resolved.close
    } else {
        resolved.open
    }
}

fn parse_inline_call_args(inner: &str) -> (Vec<String>, HashMap<String, String>) {
    let mut positional = Vec::new();
    let mut named = HashMap::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut paren_depth = 0usize;

    let push_part = |part: &str, pos: &mut Vec<String>, map: &mut HashMap<String, String>| {
        let p = part.trim();
        if p.is_empty() {
            return;
        }
        if let Some((k, v)) = p.split_once(':') {
            let key = k.trim().to_lowercase();
            let val = unquote(v.trim());
            map.insert(key, val);
        } else {
            pos.push(unquote(p));
        }
    };

    for ch in inner.chars() {
        match quote {
            Some(q) => {
                current.push(ch);
                if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    current.push(ch);
                }
                '(' => {
                    paren_depth += 1;
                    current.push(ch);
                }
                ')' => {
                    paren_depth = paren_depth.saturating_sub(1);
                    current.push(ch);
                }
                ',' if paren_depth == 0 => {
                    push_part(&current, &mut positional, &mut named);
                    current.clear();
                }
                _ => current.push(ch),
            },
        }
    }
    push_part(&current, &mut positional, &mut named);
    (positional, named)
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('\'') && t.ends_with('\''))
            || (t.starts_with('"') && t.ends_with('"')))
    {
        t[1..t.len() - 1].to_owned()
    } else {
        t.to_owned()
    }
}

fn parse_ms_value(raw: &str) -> Option<u32> {
    let s = raw.trim().to_lowercase();
    if let Some(ms) = s.strip_suffix("ms") {
        ms.trim().parse::<u32>().ok()
    } else if let Some(secs) = s.strip_suffix('s') {
        secs.trim()
            .parse::<f64>()
            .ok()
            .map(|v| (v * 1000.0).round().clamp(0.0, 10_000.0) as u32)
    } else {
        s.parse::<u32>().ok()
    }
}

fn apply_from_transform(spec: &mut AnimTransformSpec, from: &str) {
    // Reset default drop offsets when caller supplies an explicit `from: '...'` transform.
    spec.from_tx = 0.0;
    spec.from_ty = 0.0;
    spec.from_scale_x = 1.0;
    spec.from_scale_y = 1.0;
    spec.slide_edge = None;

    let mut rest = from;
    while let Some(open) = rest.find('(') {
        let Some(close_rel) = rest[open + 1..].find(')') else {
            break;
        };
        let fn_name = rest[..open]
            .split_whitespace()
            .last()
            .unwrap_or("")
            .to_lowercase();
        let arg = rest[open + 1..open + 1 + close_rel].trim();
        let num = arg
            .trim_end_matches("px")
            .trim_end_matches("deg")
            .trim()
            .parse::<f32>()
            .ok();
        if let Some(v) = num {
            match fn_name.as_str() {
                "scale" => {
                    spec.from_scale_x = v.clamp(0.2, 2.0);
                    spec.from_scale_y = v.clamp(0.2, 2.0);
                }
                "scalex" => spec.from_scale_x = v.clamp(0.2, 2.0),
                "scaley" => spec.from_scale_y = v.clamp(0.2, 2.0),
                "translatex" => spec.from_tx = v,
                "translatey" => spec.from_ty = v,
                "rotatex" => {
                    spec.from_rotate_x = v;
                    if spec.perspective < 100.0 {
                        spec.perspective = 900.0;
                    }
                }
                "rotatez" | "rotate" => spec.from_rotate_z = v,
                "perspective" => spec.perspective = v.clamp(100.0, 4000.0),
                "opacity" => spec.from_opacity = v.clamp(0.0, 1.0),
                _ => {}
            }
        }
        if fn_name == "slide" {
            spec.slide_edge = match arg.to_lowercase().as_str() {
                "top" => Some(SlideEdge::Top),
                "bottom" => Some(SlideEdge::Bottom),
                "left" => Some(SlideEdge::Left),
                "right" => Some(SlideEdge::Right),
                _ => Some(SlideEdge::Auto),
            };
        }
        rest = &rest[open + 1 + close_rel + 1..];
    }
}

fn parse_origin(raw: &str) -> (f32, f32) {
    let mut ox = 0.5f32;
    let mut oy = 0.5f32;
    for tok in raw.split_whitespace() {
        match tok.to_lowercase().as_str() {
            "left" => ox = 0.0,
            "right" => ox = 1.0,
            "top" => oy = 0.0,
            "bottom" => oy = 1.0,
            "center" => {}
            _ => {}
        }
    }
    (ox, oy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_inline_anim_specs_from_mini_media_example() {
        let cfg = AnimationsConfig::default();

        let open_spec = parse_inline_anim_spec(
            "spring(damping: 0.72, stiffness: 600, from: 'scale(0.92) translateY(16px)', origin: 'bottom right')",
            false,
            &cfg,
        );
        match open_spec.motion {
            AnimMotion::Spring(p) => {
                assert!((p.damping_ratio - 0.72).abs() < 1e-6);
                assert!((p.stiffness - 600.0).abs() < 1e-6);
            }
            other => panic!("expected spring motion, got {other:?}"),
        }
        assert!((open_spec.from_scale_x - 0.92).abs() < 1e-5);
        assert!((open_spec.from_ty - 16.0).abs() < 1e-5);
        assert_eq!((open_spec.origin_x, open_spec.origin_y), (1.0, 1.0));

        let close_spec =
            parse_inline_anim_spec("shader('pixel-dissolve.glsl', duration: 200ms)", true, &cfg);
        assert_eq!(close_spec.shader.as_deref(), Some("pixel-dissolve.glsl"));
        assert_eq!(
            close_spec.motion,
            AnimMotion::Timed {
                curve: EasingCurve::Linear,
                duration_secs: 0.2,
            }
        );

        let hinge = parse_inline_anim_spec("hinge-3d", false, &cfg);
        assert_eq!(hinge.perspective, 900.0);
        assert!(hinge.from_rotate_x < 0.0);

        let eased = parse_inline_anim_spec(
            "ease(curve: 'ease-out-expo', duration: 150ms, from: 'translateX(20px)')",
            false,
            &cfg,
        );
        assert_eq!(eased.from_tx, 20.0);
        assert_eq!(
            eased.motion,
            AnimMotion::Timed {
                curve: EasingCurve::EaseOutExpo,
                duration_secs: 0.15,
            }
        );

        let mut rm_cfg = cfg;
        rm_cfg.reduce_motion = true;
        let rm_spec =
            parse_inline_anim_spec("shader('pixel-dissolve.glsl', duration: 200ms)", false, &rm_cfg);
        assert!(rm_spec.shader.is_none());
        assert_eq!(rm_spec.from_ty, 0.0);
    }
}

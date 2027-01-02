#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::easing::EasingCurve;
use crate::anim::shader::{MAX_SHADER_DURATION_MS, MIN_SHADER_DURATION_MS};
use crate::anim::spring::SpringParams;
use crate::anim::{
    AnimBox, AnimKind, AnimMotion, AnimTransformSpec, AnimationsConfig, ResolvedPanelAnim,
    SlideEdge, SlidingIndicator,
};

use super::expr::{EvalScope, Expr, LocalStateBackend, TemplateString};
use super::image_cache;
use super::reconcile::{ForContainer, GtkForSlot, KeyedReconciler};
use super::state_bus::{StateBus, SubscriptionGroup, SubscriptionId};
use super::template::{AttrValue, ElementNode, TemplateNode};
use super::value::Value;
use super::window_runtime::{
    LocalStateStore, StateDecl, compute_follow_bar_margins, default_ui_state_path,
    diff_window_outputs, infer_bar_edge, parse_key_binding, resolve_bar_auto_anim,
    resolve_target_outputs,
};

const SLIDER_THROTTLE_MS: u64 = 45;
const SLIDER_COOLDOWN_MS: u64 = 400;
const FOR_SOFT_CAP: usize = 100;

/// Live window metrics reported by `shellie inspect --perf`.
#[derive(Debug, Clone)]
pub struct WindowPerfSnapshot {
    pub name: String,
    pub output: String,
    pub mounted: bool,
    pub widget_count: usize,
    pub window_subs: usize,
    pub subscription_count: usize,
}

struct WindowPerfTracker {
    name: String,
    output: String,
    mounted: Cell<bool>,
    root_widget: RefCell<Option<glib::WeakRef<gtk4::Widget>>>,
    win_subs_count: Cell<usize>,
    subs_count: Cell<usize>,
}

enum StyleLeaseEntry {
    Static(crate::ui::css::InlineStyleLease),
    Dynamic(Rc<RefCell<Option<crate::ui::css::InlineStyleLease>>>),
    Popover(gtk4::Popover),
}

/// Shared bag tracking inline `style="..."` leases and attached `<popover>` instances so
/// every CSS rule and popover parent link is cleaned up deterministically on reload/unmount/drop.
#[derive(Clone, Default)]
struct StyleLeaseBag(Rc<RefCell<Vec<StyleLeaseEntry>>>);

impl StyleLeaseBag {
    fn new() -> Self {
        Self::default()
    }

    fn push_static(&self, lease: crate::ui::css::InlineStyleLease) {
        self.0.borrow_mut().push(StyleLeaseEntry::Static(lease));
    }

    fn push_dynamic(&self, slot: Rc<RefCell<Option<crate::ui::css::InlineStyleLease>>>) {
        self.0.borrow_mut().push(StyleLeaseEntry::Dynamic(slot));
    }

    fn push_popover(&self, popover: gtk4::Popover) {
        self.0.borrow_mut().push(StyleLeaseEntry::Popover(popover));
    }

    fn clear(&self) {
        for entry in self.0.borrow_mut().drain(..) {
            match entry {
                StyleLeaseEntry::Static(_) => {}
                StyleLeaseEntry::Dynamic(slot) => {
                    drop(slot.borrow_mut().take());
                }
                StyleLeaseEntry::Popover(pop) => {
                    if pop.parent().is_some() {
                        pop.unparent();
                    }
                }
            }
        }
    }
}

struct OwnedStyleLeaseBag(StyleLeaseBag);

impl Drop for OwnedStyleLeaseBag {
    fn drop(&mut self) {
        self.0.clear();
    }
}

struct WindowInstance {
    window: gtk4::ApplicationWindow,
    window_subs: SubscriptionGroup,
    child_subs: Rc<RefCell<Option<SubscriptionGroup>>>,
    window_style_leases: StyleLeaseBag,
    child_style_leases: Rc<RefCell<Option<StyleLeaseBag>>>,
    local_state: LocalStateStore,
    tracker: Rc<WindowPerfTracker>,
    is_bar: bool,
    output: String,
}

impl WindowInstance {
    fn teardown(mut self, bus: &StateBus) {
        self.local_state.clear_listeners();
        if let Some(leases) = self.child_style_leases.borrow_mut().take() {
            leases.clear();
        }
        self.window_style_leases.clear();
        drop(self.child_subs.borrow_mut().take());
        self.window_subs.clear();
        self.tracker.mounted.set(false);
        self.tracker.win_subs_count.set(0);
        self.tracker.subs_count.set(0);
        *self.tracker.root_widget.borrow_mut() = None;
        if self.is_bar {
            super::bridge::clear_bar_geometry_for_output(bus, &self.output);
        }
        self.window.set_visible(false);
        self.window.close();
    }
}

struct RuntimeInner {
    app: gtk4::Application,
    bus: StateBus,
    anim_cfg: AnimationsConfig,
    image_max_cache_px: i32,
    window_specs: Vec<ElementNode>,
    instances: HashMap<(usize, String), WindowInstance>,
    monitors_list: Option<gio::ListModel>,
    monitors_sig_id: Option<glib::SignalHandlerId>,
    focus_sub: Option<SubscriptionId>,
}

/// Live GTK4 declarative windows (with multi-monitor hot-plug support) and their reactive
/// subscriptions. Dropping or calling [`CompiledRuntime::teardown`] cleanly closes every window
/// and detaches every `StateBus` subscription with zero leaks.
pub struct CompiledRuntime {
    inner: Rc<RefCell<RuntimeInner>>,
}

impl CompiledRuntime {
    pub fn window_count(&self) -> usize {
        self.inner.borrow().instances.len()
    }

    /// Toggles visibility of all mounted window instances matching `name` (e.g. `"shellie-bar"`).
    pub fn toggle_window(&self, name: &str) -> bool {
        let matching: Vec<gtk4::ApplicationWindow> = self
            .inner
            .borrow()
            .instances
            .values()
            .filter(|inst| inst.tracker.name == name)
            .map(|inst| inst.window.clone())
            .collect();
        if matching.is_empty() {
            return false;
        }
        let target_vis = !matching.iter().any(|w| w.is_visible());
        for w in matching {
            w.set_visible(target_vis);
        }
        true
    }

    pub fn perf_snapshots(&self) -> Vec<WindowPerfSnapshot> {
        let mut list: Vec<WindowPerfSnapshot> = self
            .inner
            .borrow()
            .instances
            .values()
            .map(|inst| {
                let p = &inst.tracker;
                let widget_count = if p.mounted.get() {
                    p.root_widget
                        .borrow()
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .map_or(0, |root| count_widgets(&root))
                } else {
                    0
                };
                WindowPerfSnapshot {
                    name: p.name.clone(),
                    output: p.output.clone(),
                    mounted: p.mounted.get(),
                    widget_count,
                    window_subs: p.win_subs_count.get(),
                    subscription_count: p.subs_count.get(),
                }
            })
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.output.cmp(&b.output)));
        list
    }

    /// Walks mounted GTK4 widget trees on demand for `shellie inspect --tree [window]`.
    /// Zero runtime overhead when not invoked.
    pub fn tree_report(&self, filter_window: Option<&str>) -> String {
        let filter = filter_window.map(str::trim).filter(|s| !s.is_empty());
        let guard = self.inner.borrow();
        let mut keys: Vec<&(usize, String)> = guard.instances.keys().collect();
        keys.sort_by(|a, b| {
            let ia = &guard.instances[*a];
            let ib = &guard.instances[*b];
            ia.tracker
                .name
                .cmp(&ib.tracker.name)
                .then_with(|| ia.output.cmp(&ib.output))
        });

        let mut out = String::new();
        let mut matched = 0usize;
        for key in keys {
            let inst = &guard.instances[key];
            if let Some(target) = filter
                && inst.tracker.name != target
            {
                continue;
            }
            matched += 1;
            let status = if inst.tracker.mounted.get() {
                "mounted"
            } else {
                "unmounted"
            };
            let out_lbl = if inst.output.is_empty() {
                "-"
            } else {
                inst.output.as_str()
            };
            out.push_str(&format!(
                "=== {} (output={out_lbl}, {status}) ===\n",
                inst.tracker.name
            ));
            if inst.tracker.mounted.get() {
                dump_widget_tree(inst.window.upcast_ref(), 0, &mut out);
            } else {
                out.push_str("  (unmounted / lazy)\n");
            }
        }
        if matched == 0 {
            if let Some(target) = filter {
                out.push_str(&format!("window '{target}' tidak ditemukan\n"));
            } else {
                out.push_str("(tidak ada window deklaratif aktif)\n");
            }
        }
        out
    }

    pub fn teardown(&mut self) {
        let (bus, monitors_opt, sig_opt, focus_sub, drained): (
            StateBus,
            Option<gio::ListModel>,
            Option<glib::SignalHandlerId>,
            Option<SubscriptionId>,
            Vec<WindowInstance>,
        ) = {
            let mut g = self.inner.borrow_mut();
            let drained = g.instances.drain().map(|(_, v)| v).collect();
            (
                g.bus.clone(),
                g.monitors_list.take(),
                g.monitors_sig_id.take(),
                g.focus_sub.take(),
                drained,
            )
        };
        if let (Some(list), Some(sig)) = (monitors_opt, sig_opt) {
            list.disconnect(sig);
        }
        if let Some(id) = focus_sub {
            bus.unsubscribe(id);
        }
        for inst in drained {
            inst.teardown(&bus);
        }
    }
}

fn count_widgets(root: &gtk4::Widget) -> usize {
    let mut count = 1usize;
    let mut child = root.first_child();
    while let Some(c) = child {
        count += count_widgets(&c);
        child = c.next_sibling();
    }
    count
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WidgetTreeInfo {
    pub type_name: String,
    pub id: String,
    pub classes: Vec<String>,
    pub width: i32,
    pub height: i32,
    pub visible: bool,
    pub halign: &'static str,
    pub valign: &'static str,
    pub hexpand: bool,
    pub vexpand: bool,
    pub constraints: String,
}

pub(crate) fn format_widget_tree_line(info: &WidgetTreeInfo, depth: usize) -> String {
    let indent = "  ".repeat(depth);
    let id_part = if !info.id.is_empty() && info.id != info.type_name {
        format!("#{}", info.id)
    } else {
        String::new()
    };
    let cls_part = if info.classes.is_empty() {
        String::new()
    } else {
        format!(".{}", info.classes.join("."))
    };
    let cons_part = if info.constraints.is_empty() {
        String::new()
    } else {
        format!(" [{}]", info.constraints)
    };
    format!(
        "{indent}{}{id_part}{cls_part} alloc={}x{} vis={} align={}/{} exp={}/{}{cons_part}\n",
        info.type_name,
        info.width,
        info.height,
        info.visible,
        info.halign,
        info.valign,
        u8::from(info.hexpand),
        u8::from(info.vexpand),
    )
}

fn align_short_name(a: gtk4::Align) -> &'static str {
    match a {
        gtk4::Align::Fill => "fill",
        gtk4::Align::Start => "start",
        gtk4::Align::Center => "center",
        gtk4::Align::End => "end",
        gtk4::Align::Baseline => "base",
        _ => "fill",
    }
}

fn dump_widget_tree(widget: &gtk4::Widget, depth: usize, out: &mut String) {
    let constraints = if let Some(bin) = widget.downcast_ref::<super::layout_bin::LayoutBin>() {
        bin.constraints().format_summary()
    } else {
        String::new()
    };
    let info = WidgetTreeInfo {
        type_name: widget.type_().name().to_owned(),
        id: widget.widget_name().to_string(),
        classes: widget.css_classes().into_iter().map(|c| c.to_string()).collect(),
        width: widget.width(),
        height: widget.height(),
        visible: widget.is_visible(),
        halign: align_short_name(widget.halign()),
        valign: align_short_name(widget.valign()),
        hexpand: widget.hexpands(),
        vexpand: widget.vexpands(),
        constraints,
    };
    out.push_str(&format_widget_tree_line(&info, depth));
    let mut child = widget.first_child();
    while let Some(c) = child {
        dump_widget_tree(&c, depth + 1, out);
        child = c.next_sibling();
    }
}

impl Drop for CompiledRuntime {
    fn drop(&mut self) {
        self.teardown();
    }
}

#[derive(Clone)]
pub(crate) struct LocalRowBinding {
    var_name: String,
    value_cell: Rc<RefCell<Value>>,
}

#[derive(Clone)]
struct IndicatorHook {
    indicator: SlidingIndicator,
    target_class: String,
    container: Rc<RefCell<Option<gtk4::Widget>>>,
    sync_pending: Rc<Cell<bool>>,
}

impl IndicatorHook {
    /// Coalesces indicator lookups to the next idle pass so per-row `class:active` updates
    /// (e.g. workspace 1 losing `.active` before workspace 2 gains it) never momentarily
    /// hide/reset the indicator and always slide smoothly in both directions.
    fn sync_container(&self) {
        if self.sync_pending.replace(true) {
            return;
        }
        let this = self.clone();
        glib::idle_add_local_once(move || {
            this.sync_pending.set(false);
            let Some(root) = this.container.borrow().clone() else {
                return;
            };
            if let Some(active) = find_widget_with_class(&root, &this.target_class) {
                this.indicator.set_target(Some(&active), false);
            } else {
                this.indicator.set_target(None::<&gtk4::Widget>, false);
            }
        });
    }
}

fn find_widget_with_class(root: &gtk4::Widget, class_name: &str) -> Option<gtk4::Widget> {
    let mut cur = root.first_child();
    while let Some(child) = cur {
        if child.is_visible() {
            if child.has_css_class(class_name) {
                return Some(child);
            }
            if let Some(nested) = find_widget_with_class(&child, class_name) {
                return Some(nested);
            }
        }
        cur = child.next_sibling();
    }
    None
}

type RowUpdaters = Rc<RefCell<Vec<Rc<dyn Fn()>>>>;

pub(crate) struct CompileCtx {
    pub(crate) bus: StateBus,
    anim_cfg: AnimationsConfig,
    image_max_cache_px: i32,
    locals: Vec<LocalRowBinding>,
    local_state: Option<LocalStateStore>,
    subs: Rc<RefCell<SubscriptionGroup>>,
    style_leases: StyleLeaseBag,
    row_updaters: Option<RowUpdaters>,
    indicator_hook: Option<IndicatorHook>,
    auto_scroll_hook: Option<super::auto_scroll::AutoScrollHook>,
    parent_orientation: gtk4::Orientation,
}

impl CompileCtx {
    fn make_scope(&self) -> EvalScope {
        scope_from_locals_and_state(&self.locals, self.local_state.as_ref())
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
            image_max_cache_px: self.image_max_cache_px,
            locals,
            local_state: self.local_state.clone(),
            subs,
            style_leases: self.style_leases.clone(),
            row_updaters: Some(row_updaters),
            indicator_hook: self.indicator_hook.clone(),
            auto_scroll_hook: self.auto_scroll_hook.clone(),
            parent_orientation: self.parent_orientation,
        }
    }

    fn with_indicator(&self, hook: IndicatorHook) -> Self {
        Self {
            bus: self.bus.clone(),
            anim_cfg: self.anim_cfg.clone(),
            image_max_cache_px: self.image_max_cache_px,
            locals: self.locals.clone(),
            local_state: self.local_state.clone(),
            subs: Rc::clone(&self.subs),
            style_leases: self.style_leases.clone(),
            row_updaters: self.row_updaters.clone(),
            indicator_hook: Some(hook),
            auto_scroll_hook: self.auto_scroll_hook.clone(),
            parent_orientation: self.parent_orientation,
        }
    }

    fn with_auto_scroll(&self, hook: Option<super::auto_scroll::AutoScrollHook>) -> Self {
        Self {
            bus: self.bus.clone(),
            anim_cfg: self.anim_cfg.clone(),
            image_max_cache_px: self.image_max_cache_px,
            locals: self.locals.clone(),
            local_state: self.local_state.clone(),
            subs: Rc::clone(&self.subs),
            style_leases: self.style_leases.clone(),
            row_updaters: self.row_updaters.clone(),
            indicator_hook: self.indicator_hook.clone(),
            auto_scroll_hook: hook,
            parent_orientation: self.parent_orientation,
        }
    }

    fn with_orientation(&self, orientation: gtk4::Orientation) -> Self {
        Self {
            bus: self.bus.clone(),
            anim_cfg: self.anim_cfg.clone(),
            image_max_cache_px: self.image_max_cache_px,
            locals: self.locals.clone(),
            local_state: self.local_state.clone(),
            subs: Rc::clone(&self.subs),
            style_leases: self.style_leases.clone(),
            row_updaters: self.row_updaters.clone(),
            indicator_hook: self.indicator_hook.clone(),
            auto_scroll_hook: self.auto_scroll_hook.clone(),
            parent_orientation: orientation,
        }
    }

    pub(crate) fn anim_cfg_clone(&self) -> AnimationsConfig {
        self.anim_cfg.clone()
    }

    /// Binds a reactive update closure to global `StateBus` keys (frame-coalesced),
    /// per-window `<state>` entries (`state.<name>`), AND local `<for>`/`<list>` row updaters.
    pub(crate) fn bind_keys(&self, keys: HashSet<String>, updater: impl Fn() + 'static) {
        let cb: Rc<dyn Fn()> = Rc::new(updater);
        cb();

        let local_names = self.local_names();
        let mut uses_local = false;
        let mut global_keys = Vec::new();
        let mut state_keys = Vec::new();
        for k in keys {
            if let Some(st_name) = k.strip_prefix("state.") {
                state_keys.push(st_name.to_owned());
                continue;
            }
            let root = k.split('.').next().unwrap_or(k.as_str());
            if local_names.contains(root) {
                uses_local = true;
            } else {
                global_keys.push(k);
            }
        }

        if !state_keys.is_empty()
            && let Some(ref ls) = self.local_state
        {
            for st_name in state_keys {
                let cb_st = Rc::clone(&cb);
                ls.subscribe(&st_name, move || cb_st());
            }
        }

        if !global_keys.is_empty() {
            let cb_bus = Rc::clone(&cb);
            let ids = self
                .bus
                .subscribe_many_coalesced(global_keys, move || cb_bus());
            self.subs.borrow_mut().extend(ids);
        }

        if uses_local
            && let Some(ref list) = self.row_updaters
        {
            list.borrow_mut().push(cb);
        }
    }

    pub(crate) fn snapshot_locals(&self) -> Vec<LocalRowBinding> {
        self.locals.clone()
    }

    pub(crate) fn snapshot_local_state(&self) -> Option<LocalStateStore> {
        self.local_state.clone()
    }
}

fn active_display_monitors() -> (Vec<String>, HashMap<String, gdk::Monitor>) {
    let mut names = Vec::new();
    let mut map = HashMap::new();
    if let Some(display) = gdk::Display::default() {
        let list = display.monitors();
        for i in 0..list.n_items() {
            if let Some(mon) = list
                .item(i)
                .and_then(|obj| obj.downcast::<gdk::Monitor>().ok())
            {
                let conn = mon
                    .connector()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("monitor-{i}"));
                if let std::collections::hash_map::Entry::Vacant(e) = map.entry(conn) {
                    names.push(e.key().clone());
                    e.insert(mon);
                }
            }
        }
    }
    (names, map)
}

fn reconcile_runtime_outputs(inner_rc: &Rc<RefCell<RuntimeInner>>) {
    let (active_names, monitor_map) = active_display_monitors();
    let (app, bus, anim_cfg, max_px, specs, focused_out) = {
        let g = inner_rc.borrow();
        let foc = g.bus.get("niri.focused_output").to_display_string();
        (
            g.app.clone(),
            g.bus.clone(),
            g.anim_cfg.clone(),
            g.image_max_cache_px,
            g.window_specs.clone(),
            (!foc.is_empty()).then_some(foc),
        )
    };

    let mut to_remove_insts = Vec::new();
    let mut to_add_pairs = Vec::new();

    {
        let mut g = inner_rc.borrow_mut();
        for (idx, el) in specs.iter().enumerate() {
            let desired = resolve_target_outputs(
                el.static_attr("output"),
                &active_names,
                focused_out.as_deref(),
            );
            let mounted: std::collections::BTreeSet<String> = g
                .instances
                .keys()
                .filter(|(wi, _)| *wi == idx)
                .map(|(_, o)| o.clone())
                .collect();
            let (add, rem) = diff_window_outputs(&mounted, &desired);
            for o in rem {
                if let Some(inst) = g.instances.remove(&(idx, o)) {
                    to_remove_insts.push(inst);
                }
            }
            for o in add {
                to_add_pairs.push((idx, o));
            }
        }
    }

    for inst in to_remove_insts {
        inst.teardown(&bus);
    }

    for (idx, out_name) in to_add_pairs {
        let monitor_ref = monitor_map.get(&out_name);
        if let Some(inst) = compile_window_instance(
            &app,
            &specs[idx],
            &bus,
            &anim_cfg,
            max_px,
            &out_name,
            monitor_ref,
        ) {
            inner_rc.borrow_mut().instances.insert((idx, out_name), inst);
        }
    }
}

pub fn compile_windows_with_opts(
    app: &gtk4::Application,
    nodes: &[TemplateNode],
    bus: &StateBus,
    anim_cfg: &AnimationsConfig,
    image_max_cache_px: i32,
) -> CompiledRuntime {
    let window_specs: Vec<ElementNode> = nodes
        .iter()
        .filter_map(|node| match node {
            TemplateNode::Element(el) if el.tag == "window" => Some(el.clone()),
            _ => None,
        })
        .collect();

    let inner = Rc::new(RefCell::new(RuntimeInner {
        app: app.clone(),
        bus: bus.clone(),
        anim_cfg: anim_cfg.clone(),
        image_max_cache_px: image_max_cache_px.clamp(64, 1024),
        window_specs,
        instances: HashMap::new(),
        monitors_list: None,
        monitors_sig_id: None,
        focus_sub: None,
    }));

    reconcile_runtime_outputs(&inner);

    if let Some(display) = gdk::Display::default() {
        let monitors = display.monitors();
        let inner_weak = Rc::downgrade(&inner);
        let sig = monitors.connect_items_changed(move |_, _, _, _| {
            if let Some(rc) = inner_weak.upgrade() {
                reconcile_runtime_outputs(&rc);
            }
        });
        let mut g = inner.borrow_mut();
        g.monitors_list = Some(monitors);
        g.monitors_sig_id = Some(sig);
    }

    {
        let inner_weak = Rc::downgrade(&inner);
        let sub_id = bus.subscribe("niri.focused_output", move |_| {
            if let Some(rc) = inner_weak.upgrade() {
                reconcile_runtime_outputs(&rc);
            }
        });
        inner.borrow_mut().focus_sub = Some(sub_id);
    }

    CompiledRuntime { inner }
}

fn compile_window_instance(
    app: &gtk4::Application,
    el: &ElementNode,
    bus: &StateBus,
    anim_cfg: &AnimationsConfig,
    image_max_cache_px: i32,
    output_name: &str,
    monitor: Option<&gdk::Monitor>,
) -> Option<WindowInstance> {
    let win_subs = Rc::new(RefCell::new(SubscriptionGroup::new(bus.clone())));
    let win_style_leases = StyleLeaseBag::new();
    let ctx = CompileCtx {
        bus: bus.clone(),
        anim_cfg: anim_cfg.clone(),
        image_max_cache_px,
        locals: Vec::new(),
        local_state: None,
        subs: Rc::clone(&win_subs),
        style_leases: win_style_leases.clone(),
        row_updaters: None,
        indicator_hook: None,
        auto_scroll_hook: None,
        parent_orientation: gtk4::Orientation::Horizontal,
    };

    let name = el.static_attr("name").unwrap_or("shellie-widget");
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
    let overlay_group = parse_bool_attr(el.static_attr("overlay-group"), false);
    let lazy_mount = parse_bool_attr(el.static_attr("lazy-mount"), overlay_group);

    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title(name)
        .css_classes(["shellie-window", "shellie-dsl-window"])
        .build();

    window.init_layer_shell();
    if let Some(mon) = monitor {
        window.set_monitor(Some(mon));
    }
    window.set_namespace(Some(name));
    window.set_layer(layer);

    let uniform_margin = el
        .static_attr("margin")
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0);
    let base_mt = el
        .static_attr("margin-top")
        .and_then(|s| s.parse().ok())
        .unwrap_or(uniform_margin);
    let base_mb = el
        .static_attr("margin-bottom")
        .and_then(|s| s.parse().ok())
        .unwrap_or(uniform_margin);
    let base_ml = el
        .static_attr("margin-left")
        .and_then(|s| s.parse().ok())
        .unwrap_or(uniform_margin);
    let base_mr = el
        .static_attr("margin-right")
        .and_then(|s| s.parse().ok())
        .unwrap_or(uniform_margin);

    let use_backdrop = overlay_group;
    let panel_slot: Option<gtk4::Box> = if use_backdrop {
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_margin(Edge::Top, 0);
        window.set_margin(Edge::Bottom, 0);
        window.set_margin(Edge::Left, 0);
        window.set_margin(Edge::Right, 0);

        let (panel_halign, panel_valign) = parse_anchor_align(el.static_attr("anchor"));
        let root_overlay = gtk4::Overlay::new();
        let backdrop = gtk4::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .css_classes(["panel-backdrop"])
            .build();
        let dismiss = gtk4::GestureClick::builder().button(0).build();
        let bus_dismiss = bus.clone();
        dismiss.connect_pressed(move |_, _, _, _| {
            let _ = bus_dismiss.dispatch("overlay.close", &[]);
        });
        backdrop.add_controller(dismiss);
        root_overlay.set_child(Some(&backdrop));

        let slot = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .halign(panel_halign)
            .valign(panel_valign)
            .margin_top(base_mt)
            .margin_bottom(base_mb)
            .margin_start(base_ml)
            .margin_end(base_mr)
            .build();
        root_overlay.add_overlay(&slot);
        window.set_child(Some(&root_overlay));
        Some(slot)
    } else {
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
        window.set_margin(Edge::Top, base_mt);
        window.set_margin(Edge::Bottom, base_mb);
        window.set_margin(Edge::Left, base_ml);
        window.set_margin(Edge::Right, base_mr);
        None
    };

    // Extract `<state>` and `<bind>` declarations from direct window children.
    let mut state_decls = Vec::new();
    let mut bind_decls = Vec::new();
    let mut ui_children = Vec::new();
    for ch in &el.children {
        match ch {
            TemplateNode::State {
                name: st_name,
                default_expr,
                persist,
                ..
            } => state_decls.push(StateDecl {
                name: st_name.clone(),
                default_expr: default_expr.clone(),
                persist: *persist,
            }),
            TemplateNode::Bind { key, action, pos } => {
                bind_decls.push((key.clone(), action.clone(), pos.clone()));
            }
            other => ui_children.push(other.clone()),
        }
    }
    let local_state = LocalStateStore::new(name, &state_decls, bus, default_ui_state_path());

    // Scoped `$output` and per-monitor `bar.edge` / `bar.size` locals.
    let bar_edge_cell = Rc::new(RefCell::new(bus.get("bar.edge")));
    let bar_size_cell = Rc::new(RefCell::new(bus.get("bar.size")));
    let window_locals = vec![
        LocalRowBinding {
            var_name: "$output".to_owned(),
            value_cell: Rc::new(RefCell::new(Value::String(output_name.to_owned()))),
        },
        LocalRowBinding {
            var_name: "bar.edge".to_owned(),
            value_cell: Rc::clone(&bar_edge_cell),
        },
        LocalRowBinding {
            var_name: "bar.size".to_owned(),
            value_cell: Rc::clone(&bar_size_cell),
        },
    ];

    let bar_edge_key = if output_name.is_empty() {
        "bar.edge".to_owned()
    } else {
        format!("bar.by_output.{output_name}.edge")
    };
    let bar_size_key = if output_name.is_empty() {
        "bar.size".to_owned()
    } else {
        format!("bar.by_output.{output_name}.size")
    };
    let read_bar_geom = {
        let bus_g = bus.clone();
        let ek = bar_edge_key.clone();
        let sk = bar_size_key.clone();
        Rc::new(move || -> (String, i32) {
            let e_val = bus_g.get(&ek);
            let edge = if e_val.is_null() {
                bus_g.get("bar.edge").to_display_string()
            } else {
                e_val.to_display_string()
            };
            let s_val = bus_g.get(&sk);
            let size = if s_val.is_null() {
                bus_g.get("bar.size").as_i64().unwrap_or(0)
            } else {
                s_val.as_i64().unwrap_or(0)
            };
            (edge, size.max(0) as i32)
        })
    };

    // Keep local `bar.edge`/`bar.size` synced for this monitor (and apply `follow-bar`
    // margins in the same binding to avoid 4 duplicate StateBus subscriptions per window).
    {
        let rbg = Rc::clone(&read_bar_geom);
        let ec = Rc::clone(&bar_edge_cell);
        let sc = Rc::clone(&bar_size_cell);
        let follow_bar_cfg = if parse_bool_attr(el.static_attr("follow-bar"), false) {
            let bar_gap = el
                .static_attr("bar-gap")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(8)
                .clamp(0, 64);
            Some((window.clone(), panel_slot.clone(), bar_gap))
        } else {
            None
        };
        let keys = [
            bar_edge_key.clone(),
            bar_size_key.clone(),
            "bar.edge".to_owned(),
            "bar.size".to_owned(),
        ]
        .into_iter()
        .collect();
        ctx.bind_keys(keys, move || {
            let (e, s) = rbg();
            if let Some((ref win_fb, ref slot_fb, bar_gap)) = follow_bar_cfg {
                let (mt, mb, ml, mr) = compute_follow_bar_margins(
                    (base_mt, base_mb, base_ml, base_mr),
                    &e,
                    s,
                    bar_gap,
                );
                if let Some(slot) = slot_fb {
                    slot.set_margin_top(mt);
                    slot.set_margin_bottom(mb);
                    slot.set_margin_start(ml);
                    slot.set_margin_end(mr);
                } else {
                    win_fb.set_margin(Edge::Top, mt);
                    win_fb.set_margin(Edge::Bottom, mb);
                    win_fb.set_margin(Edge::Left, ml);
                    win_fb.set_margin(Edge::Right, mr);
                }
            }
            *ec.borrow_mut() = Value::String(e);
            *sc.borrow_mut() = Value::Int(i64::from(s));
        });
    }

    // Automatic root state classes (`.dark`/`.light`, `.power-saver`, `.reduce-motion`).
    {
        let win_cls = window.clone();
        let bus_cls = ctx.bus.clone();
        let keys = ["theme.is_dark", "power.profile", "config.animations.reduce_motion"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        ctx.bind_keys(keys, move || {
            let dark = bus_cls.get("theme.is_dark").is_truthy();
            let power_saver = bus_cls.get("power.profile").to_display_string() == "power-saver";
            let reduce_motion = bus_cls.get("config.animations.reduce_motion").is_truthy();
            crate::ui::css::apply_root_state_classes(&win_cls, dark, power_saver, reduce_motion);
        });
    }

    let is_follow_bar = parse_bool_attr(el.static_attr("follow-bar"), false);
    let is_bar = exclusive && infer_bar_edge(el.static_attr("anchor")).is_some();
    if exclusive {
        window.auto_exclusive_zone_enable();
        if let Some(edge) = infer_bar_edge(el.static_attr("anchor")) {
            let extra_margin = match edge {
                "top" => base_mt,
                "bottom" => base_mb,
                "left" => base_ml,
                "right" => base_mr,
                _ => 0,
            };
            // Measure actual laid-out bar thickness across up to 3 stable frames and then
            // stop (`ControlFlow::Break`, 0.0% idle CPU). Re-triggered cleanly on map, CSS
            // hot-reload (`theme.css_version`), and integer/fractional DPI scale changes.
            let win_bar = window.clone();
            let measuring = Rc::new(Cell::new(false));
            let last_thickness = Rc::new(Cell::new(0i32));
            let stable_frames = Rc::new(Cell::new(0u8));
            let bus_bar_m = ctx.bus.clone();
            let out_bar_m = output_name.to_owned();
            let schedule_bar_measure = Rc::new(move || {
                last_thickness.set(0);
                stable_frames.set(0);
                if measuring.replace(true) {
                    return;
                }
                let m_flag = Rc::clone(&measuring);
                let last_t = Rc::clone(&last_thickness);
                let stable_f = Rc::clone(&stable_frames);
                let bus_cb = bus_bar_m.clone();
                let out_cb = out_bar_m.clone();
                win_bar.add_tick_callback(move |w, _| {
                    if !w.is_mapped() {
                        return glib::ControlFlow::Continue;
                    }
                    let thickness = if edge == "left" || edge == "right" {
                        w.width()
                    } else {
                        w.height()
                    };
                    if thickness > 0 {
                        if last_t.replace(thickness) != thickness {
                            stable_f.set(0);
                            super::bridge::publish_bar_geometry_for_output(
                                &bus_cb,
                                &out_cb,
                                edge,
                                thickness + extra_margin,
                            );
                        } else {
                            let n = stable_f.get().saturating_add(1);
                            stable_f.set(n);
                            if n >= 3 {
                                m_flag.set(false);
                                return glib::ControlFlow::Break;
                            }
                        }
                    }
                    glib::ControlFlow::Continue
                });
            });

            let surface_hooked = Rc::new(Cell::new(false));
            {
                let sched_map = Rc::clone(&schedule_bar_measure);
                let hooked = Rc::clone(&surface_hooked);
                window.connect_map(move |w| {
                    if !hooked.replace(true)
                        && let Some(surf) = w.surface()
                    {
                        let sched_s = Rc::clone(&sched_map);
                        surf.connect_scale_notify(move |_| {
                            sched_s();
                        });
                    }
                    sched_map();
                });
            }
            {
                let sched_dpi = Rc::clone(&schedule_bar_measure);
                window.connect_scale_factor_notify(move |_| {
                    sched_dpi();
                });
            }
            {
                let sched_css = Rc::clone(&schedule_bar_measure);
                let css_keys = ["theme.css_version".to_owned()].into_iter().collect();
                ctx.bind_keys(css_keys, move || {
                    sched_css();
                });
            }
        }
    } else {
        // Full-screen overlay backdrops AND `follow-bar` windows span from `y = 0` (`-1`)
        // so adding `bar.size + bar-gap` never double-counts the bar's exclusive zone.
        window.set_exclusive_zone(if use_backdrop || is_follow_bar { -1 } else { 0 });
    }

    // Attach `<bind key="..." action="...">` via `gtk4::EventControllerKey`.
    for (key_raw, action_raw, pos) in bind_decls {
        let parsed_key = match parse_key_binding(&key_raw) {
            Ok(pk) => pk,
            Err(err) => {
                eprintln!("shellie: {pos}: {err}");
                continue;
            }
        };
        let action_expr = match Expr::parse(&action_raw) {
            Ok(e) => e,
            Err(err) => {
                eprintln!("shellie: {pos}: aksi <bind> tidak valid: {err}");
                continue;
            }
        };
        let ctrl = gtk4::EventControllerKey::new();
        if parsed_key.use_capture_phase() {
            ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
        }
        let bus_k = bus.clone();
        let locals_k = window_locals.clone();
        let ls_k = local_state.clone();
        ctrl.connect_key_pressed(move |_, key, _, mods| {
            if parsed_key.matches(key, mods) {
                let scope = scope_from_locals_and_state(&locals_k, Some(&ls_k));
                if let Err(err) = action_expr.exec(&bus_k, &scope) {
                    eprintln!("shellie: <bind> error: {err}");
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        window.add_controller(ctrl);
    }

    let anim_in_raw = el.static_attr("anim-in").map(str::to_owned);
    let anim_out_raw = el.static_attr("anim-out").map(str::to_owned);
    let has_anim = anim_in_raw.is_some() || anim_out_raw.is_some();

    let root_width_lock = extract_root_width_constraints(&ui_children);
    let anim_box = if has_anim || root_width_lock.0.is_some() || root_width_lock.1.is_some() {
        let ab = AnimBox::new();
        ab.set_fixed_width(root_width_lock.0);
        ab.set_max_width(root_width_lock.1);
        if has_anim {
            let in_is_auto = anim_in_raw
                .as_deref()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("bar-auto"));
            let out_is_auto = anim_out_raw
                .as_deref()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("bar-auto"));
            let (init_edge, _) = read_bar_geom();
            let open_spec = if in_is_auto {
                resolve_bar_auto_anim(&init_edge, false, anim_cfg)
            } else {
                anim_in_raw
                    .as_deref()
                    .map(|s| parse_inline_anim_spec(s, false, anim_cfg))
                    .unwrap_or_else(|| anim_cfg.resolve_panel("default", false, 0.5).open)
            };
            let close_spec = if out_is_auto {
                resolve_bar_auto_anim(&init_edge, true, anim_cfg)
            } else {
                anim_out_raw
                    .as_deref()
                    .map(|s| parse_inline_anim_spec(s, true, anim_cfg))
                    .unwrap_or_else(|| anim_cfg.resolve_panel("default", false, 0.5).close)
            };
            ab.set_panel_anim(ResolvedPanelAnim {
                open: open_spec,
                close: close_spec,
                speed_multiplier: anim_cfg.speed_multiplier,
            });
            if in_is_auto || out_is_auto {
                let ab_dyn = ab.clone();
                let rbg = Rc::clone(&read_bar_geom);
                let cfg_dyn = anim_cfg.clone();
                let in_raw = anim_in_raw.clone();
                let out_raw = anim_out_raw.clone();
                let keys = [bar_edge_key.clone(), "bar.edge".to_owned()]
                    .into_iter()
                    .collect();
                ctx.bind_keys(keys, move || {
                    let (edge, _) = rbg();
                    let open = if in_is_auto {
                        resolve_bar_auto_anim(&edge, false, &cfg_dyn)
                    } else {
                        in_raw
                            .as_deref()
                            .map(|s| parse_inline_anim_spec(s, false, &cfg_dyn))
                            .unwrap_or_else(|| cfg_dyn.resolve_panel("default", false, 0.5).open)
                    };
                    let close = if out_is_auto {
                        resolve_bar_auto_anim(&edge, true, &cfg_dyn)
                    } else {
                        out_raw
                            .as_deref()
                            .map(|s| parse_inline_anim_spec(s, true, &cfg_dyn))
                            .unwrap_or_else(|| cfg_dyn.resolve_panel("default", false, 0.5).close)
                    };
                    ab_dyn.set_panel_anim(ResolvedPanelAnim {
                        open,
                        close,
                        speed_multiplier: cfg_dyn.speed_multiplier,
                    });
                });
            }
        } else {
            ab.snap_open();
        }
        if let Some(ref slot) = panel_slot {
            slot.append(&ab);
        } else {
            window.set_child(Some(&ab));
        }
        Some(ab)
    } else {
        None
    };

    let tracker = Rc::new(WindowPerfTracker {
        name: name.to_owned(),
        output: output_name.to_owned(),
        mounted: Cell::new(false),
        root_widget: RefCell::new(None),
        win_subs_count: Cell::new(0),
        subs_count: Cell::new(0),
    });
    let child_subs_slot: Rc<RefCell<Option<SubscriptionGroup>>> = Rc::new(RefCell::new(None));
    let child_leases_slot: Rc<RefCell<Option<StyleLeaseBag>>> = Rc::new(RefCell::new(None));

    let bus_mount = ctx.bus.clone();
    let anim_mount = ctx.anim_cfg.clone();
    let max_px = ctx.image_max_cache_px;
    let win_mount = window.clone();
    let slot_mount = panel_slot.clone();
    let ab_mount = anim_box.clone();
    let subs_slot_m = Rc::clone(&child_subs_slot);
    let leases_slot_m = Rc::clone(&child_leases_slot);
    let tracker_m = Rc::clone(&tracker);
    let locals_mount = window_locals.clone();
    let ls_mount = local_state.clone();
    let mount_children = Rc::new(move || {
        if tracker_m.mounted.get() {
            return;
        }
        let child_subs = Rc::new(RefCell::new(SubscriptionGroup::new(bus_mount.clone())));
        let child_leases = StyleLeaseBag::new();
        let child_ctx = CompileCtx {
            bus: bus_mount.clone(),
            anim_cfg: anim_mount.clone(),
            image_max_cache_px: max_px,
            locals: locals_mount.clone(),
            local_state: Some(ls_mount.clone()),
            subs: Rc::clone(&child_subs),
            style_leases: child_leases.clone(),
            row_updaters: None,
            indicator_hook: None,
            auto_scroll_hook: None,
            parent_orientation: gtk4::Orientation::Vertical,
        };
        let built = compile_single_child(&ui_children, &child_ctx);
        let owned = std::mem::replace(
            &mut *child_subs.borrow_mut(),
            SubscriptionGroup::new(bus_mount.clone()),
        );
        tracker_m.subs_count.set(owned.len());
        *subs_slot_m.borrow_mut() = Some(owned);
        *leases_slot_m.borrow_mut() = Some(child_leases);
        if let Some(ref c) = built {
            *tracker_m.root_widget.borrow_mut() = Some(c.downgrade());
            if let Some(ref ab) = ab_mount {
                // When AnimBox enforces the root panel's outer border-box width, clear child's
                // content-box min-width so GTK4 never warns `allocation < minimum`.
                if root_width_lock.0.is_some() || root_width_lock.1.is_some() {
                    let (cw, ch) = c.size_request();
                    if cw > 0 {
                        c.set_size_request(-1, ch);
                    }
                }
                ab.set_child(Some(c));
            } else if let Some(ref slot) = slot_mount {
                while let Some(prev) = slot.first_child() {
                    slot.remove(&prev);
                }
                slot.append(c);
            } else {
                win_mount.set_child(Some(c));
            }
        }
        tracker_m.mounted.set(true);
    });

    let win_unmount = window.clone();
    let slot_unmount = panel_slot;
    let ab_unmount = anim_box.clone();
    let subs_slot_u = Rc::clone(&child_subs_slot);
    let leases_slot_u = Rc::clone(&child_leases_slot);
    let tracker_u = Rc::clone(&tracker);
    let ls_unmount = local_state.clone();
    let unmount_children = Rc::new(move || {
        if !tracker_u.mounted.replace(false) {
            return;
        }
        ls_unmount.clear_listeners();
        ls_unmount.reset_ephemeral();
        gtk4::prelude::GtkWindowExt::set_focus(&win_unmount, None::<&gtk4::Widget>);
        if let Some(ref ab) = ab_unmount {
            ab.set_child(None::<&gtk4::Widget>);
        } else if let Some(ref slot) = slot_unmount {
            while let Some(prev) = slot.first_child() {
                slot.remove(&prev);
            }
        } else {
            win_unmount.set_child(None::<&gtk4::Widget>);
        }
        *tracker_u.root_widget.borrow_mut() = None;
        tracker_u.subs_count.set(0);
        if let Some(leases) = leases_slot_u.borrow_mut().take() {
            leases.clear();
        }
        drop(subs_slot_u.borrow_mut().take());
    });

    let win_ctx = CompileCtx {
        bus: ctx.bus.clone(),
        anim_cfg: ctx.anim_cfg.clone(),
        image_max_cache_px: ctx.image_max_cache_px,
        locals: window_locals,
        local_state: Some(local_state.clone()),
        subs: Rc::clone(&ctx.subs),
        style_leases: win_style_leases.clone(),
        row_updaters: None,
        indicator_hook: None,
        auto_scroll_hook: None,
        parent_orientation: gtk4::Orientation::Vertical,
    };
    apply_universal_attrs(window.upcast_ref(), el, &win_ctx, false, false);

    if let Some(visible_raw) = el.static_attr("visible")
        && let Ok(vis_expr) = Expr::parse(visible_raw.trim())
    {
        if !lazy_mount {
            mount_children();
        }
        if let Some(ref ab) = anim_box {
            let win_closed = window.clone();
            let unmount_cb = Rc::clone(&unmount_children);
            let ls_closed = local_state.clone();
            let do_lazy = lazy_mount;
            ab.set_on_closed(move || {
                win_closed.set_keyboard_mode(KeyboardMode::None);
                win_closed.set_visible(false);
                if do_lazy {
                    unmount_cb();
                } else {
                    ls_closed.reset_ephemeral();
                }
            });
            ab.snap_closed();
        }
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let keys = vis_expr.referenced_keys();
        let bus = ctx.bus.clone();
        let locals = win_ctx.snapshot_locals();
        let ls_vis = local_state.clone();
        let win_cb = window.clone();
        let ab_cb = anim_box.clone();
        let mount_cb = Rc::clone(&mount_children);
        let unmount_cb = Rc::clone(&unmount_children);
        let last_vis = Rc::new(Cell::new(false));
        let initialized = Rc::new(Cell::new(false));

        win_ctx.bind_keys(keys, move || {
            let scope = scope_from_locals_and_state(&locals, Some(&ls_vis));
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
                if lazy_mount {
                    mount_cb();
                }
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
                    if lazy_mount {
                        unmount_cb();
                    }
                } else {
                    ab.close();
                }
            } else {
                win_cb.set_keyboard_mode(KeyboardMode::None);
                win_cb.set_visible(false);
                if lazy_mount {
                    unmount_cb();
                } else {
                    ls_vis.reset_ephemeral();
                }
            }
        });
    } else {
        mount_children();
        window.set_keyboard_mode(keyboard);
        window.present();
        if let Some(ref ab) = anim_box {
            ab.snap_closed();
            ab.open();
        }
    }

    let owned_win_subs = std::mem::replace(
        &mut *win_subs.borrow_mut(),
        SubscriptionGroup::new(bus.clone()),
    );
    tracker.win_subs_count.set(owned_win_subs.len());
    Some(WindowInstance {
        window,
        window_subs: owned_win_subs,
        child_subs: child_subs_slot,
        window_style_leases: win_style_leases,
        child_style_leases: child_leases_slot,
        local_state,
        tracker,
        is_bar,
        output: output_name.to_owned(),
    })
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
        TemplateNode::Source(_)
        | TemplateNode::Slot { .. }
        | TemplateNode::State { .. }
        | TemplateNode::Bind { .. } => None,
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
        TemplateNode::List {
            item_var,
            list_expr,
            key_expr,
            item_height,
            children,
            ..
        } => Some(compile_virtual_list(
            item_var,
            list_expr,
            key_expr.as_ref(),
            *item_height,
            children,
            ctx,
        )),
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
                .static_attr("gap")
                .or_else(|| el.static_attr("spacing"))
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0)
                .max(0);
            let bx = gtk4::Box::new(orientation, spacing);
            if parse_bool_attr(el.static_attr("homogeneous"), false) {
                bx.set_homogeneous(true);
            }
            if let Some((pt, pr, pb, pl)) = resolve_box_padding(el)
                && let Some(lease) = crate::ui::css::acquire_inline_style(&format!(
                    "padding: {pt}px {pr}px {pb}px {pl}px"
                ))
            {
                bx.add_css_class(lease.class_name());
                ctx.style_leases.push_static(lease);
            }
            let justify = parse_box_justify(el.static_attr("justify"));
            let cross_align = el.static_attr("align").map(parse_align);
            let child_ctx = ctx.with_orientation(orientation);
            append_children_to_box(&bx, &el.children, &child_ctx, orientation, justify, cross_align);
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
            if let Some(scroll_to_attr) = el.attr("scroll-to") {
                let hook = super::auto_scroll::AutoScrollHook::new();
                let child_ctx = ctx.with_auto_scroll(Some(hook.clone()));
                if let Some(child) = compile_single_child(&el.children, &child_ctx) {
                    sw.set_child(Some(&child));
                }
                super::auto_scroll::attach_auto_scroll(&sw, el, scroll_to_attr, ctx, hook);
            } else {
                let child_ctx = ctx.with_auto_scroll(None);
                if let Some(child) = compile_single_child(&el.children, &child_ctx) {
                    sw.set_child(Some(&child));
                }
            }
            sw.upcast()
        }
        "grid" => {
            let fb = gtk4::FlowBox::new();
            fb.set_selection_mode(gtk4::SelectionMode::None);
            fb.set_homogeneous(true);
            if let Some(rs) = el
                .static_attr("row-spacing")
                .or_else(|| el.static_attr("gap"))
                .and_then(|s| s.parse::<u32>().ok())
            {
                fb.set_row_spacing(rs);
            }
            if let Some(cs) = el
                .static_attr("col-spacing")
                .or_else(|| el.static_attr("gap"))
                .and_then(|s| s.parse::<u32>().ok())
            {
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
        "flowbox" => compile_flowbox(el, ctx),
        "popover" => compile_popover(el, ctx).upcast(),
        "spacer" => {
            let fixed = el
                .static_attr("size")
                .and_then(|s| s.trim().parse::<i32>().ok())
                .filter(|&v| v > 0);
            make_flex_spacer(ctx.parent_orientation, fixed).upcast()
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
        "linechart" => super::linechart::compile_linechart(el, ctx),
        "separator" => {
            let orientation = match el.static_attr("orientation").unwrap_or("horizontal") {
                "vertical" => gtk4::Orientation::Vertical,
                _ => gtk4::Orientation::Horizontal,
            };
            gtk4::Separator::new(orientation).upcast()
        }
        _ => return None,
    };

    let skip_click_gesture = el.tag == "button";
    let constraints = super::layout_bin::LayoutConstraints::from_element(el);
    let wrap_bin = !constraints.is_empty();
    apply_universal_attrs(&widget, el, ctx, skip_click_gesture, wrap_bin);

    // Wrap with lightweight `LayoutBin` ONLY when explicit `min-*`, `max-*`, or `fixed-*`
    // constraints are set (zero overhead for ordinary widgets).
    if wrap_bin {
        let (cw, ch) = widget.size_request();
        let next_w = if constraints.constrains_width() { -1 } else { cw };
        let next_h = if constraints.constrains_height() { -1 } else { ch };
        if next_w != cw || next_h != ch {
            widget.set_size_request(next_w, next_h);
        }
        let bin = super::layout_bin::LayoutBin::new(constraints);
        bin.set_halign(widget.halign());
        bin.set_valign(widget.valign());
        bin.set_hexpand(widget.hexpands());
        bin.set_vexpand(widget.vexpands());
        widget.set_halign(gtk4::Align::Fill);
        widget.set_valign(gtk4::Align::Fill);
        widget.set_hexpand(false);
        widget.set_vexpand(false);
        bin.set_child(Some(&widget));
        if let Some(ref if_expr) = el.if_expr {
            bind_visibility(bin.upcast_ref(), if_expr.clone(), ctx);
        }
        return Some(bin.upcast());
    }
    Some(widget)
}

/// Computes `(fixed_width, max_width)` for a panel container.
/// Priority: `fixed-width` > `max-width` > `width` (when `lock_width_as_fixed` is true).
pub(crate) fn compute_width_constraints(
    fixed_width: Option<i32>,
    max_width: Option<i32>,
    width: Option<i32>,
    lock_width_as_fixed: bool,
) -> (Option<i32>, Option<i32>) {
    if let Some(fw) = fixed_width.filter(|&w| w > 0) {
        return (Some(fw), None);
    }
    if let Some(mw) = max_width.filter(|&w| w > 0) {
        return (None, Some(mw));
    }
    if lock_width_as_fixed
        && let Some(w) = width.filter(|&w| w > 0)
    {
        return (Some(w), None);
    }
    (None, None)
}

fn extract_root_width_constraints(nodes: &[TemplateNode]) -> (Option<i32>, Option<i32>) {
    for node in nodes {
        if let TemplateNode::Element(el) = node {
            let fw = el.static_attr("fixed-width").and_then(|s| s.parse::<i32>().ok());
            let mw = el.static_attr("max-width").and_then(|s| s.parse::<i32>().ok());
            let w = el.static_attr("width").and_then(|s| s.parse::<i32>().ok());
            return compute_width_constraints(fw, mw, w, true);
        }
    }
    (None, None)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum BoxJustify {
    #[default]
    Start,
    Center,
    End,
    Between,
    Around,
}

pub(crate) fn parse_box_justify(raw: Option<&str>) -> BoxJustify {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("center") => BoxJustify::Center,
        Some("end") => BoxJustify::End,
        Some("between" | "space-between") => BoxJustify::Between,
        Some("around" | "space-around") => BoxJustify::Around,
        _ => BoxJustify::Start,
    }
}

/// Returns `(leading_spacer, between_spacers, trailing_spacer)` for Flexbox-style `justify`.
pub(crate) fn plan_justify_spacers(justify: BoxJustify, child_count: usize) -> (bool, bool, bool) {
    if child_count == 0 {
        return (false, false, false);
    }
    match justify {
        BoxJustify::Start => (false, false, false),
        BoxJustify::Center => (true, false, true),
        BoxJustify::End => (true, false, false),
        BoxJustify::Between => (false, child_count > 1, false),
        BoxJustify::Around => (true, child_count > 1, true),
    }
}

/// Resolves `pad`, `pad-x`, `pad-y`, and `pad-{top,right,bottom,left}` into `(top, right, bottom, left)`.
pub(crate) fn resolve_box_padding(el: &ElementNode) -> Option<(i32, i32, i32, i32)> {
    let parse_p = |k: &str| {
        el.static_attr(k)
            .and_then(|s| s.trim().parse::<i32>().ok())
            .map(|v| v.max(0))
    };
    let base = parse_p("pad");
    let px = parse_p("pad-x");
    let py = parse_p("pad-y");
    let pt = parse_p("pad-top");
    let pr = parse_p("pad-right");
    let pb = parse_p("pad-bottom");
    let pl = parse_p("pad-left");
    if base.is_none()
        && px.is_none()
        && py.is_none()
        && pt.is_none()
        && pr.is_none()
        && pb.is_none()
        && pl.is_none()
    {
        return None;
    }
    let all = base.unwrap_or(0);
    let top = pt.or(py).unwrap_or(all);
    let bottom = pb.or(py).unwrap_or(all);
    let left = pl.or(px).unwrap_or(all);
    let right = pr.or(px).unwrap_or(all);
    Some((top, right, bottom, left))
}

fn make_flex_spacer(orientation: gtk4::Orientation, fixed_size: Option<i32>) -> gtk4::Box {
    let sp = gtk4::Box::new(orientation, 0);
    sp.add_css_class("shellie-spacer");
    if let Some(sz) = fixed_size.filter(|&v| v > 0) {
        if orientation == gtk4::Orientation::Horizontal {
            sp.set_width_request(sz);
        } else {
            sp.set_height_request(sz);
        }
    } else if orientation == gtk4::Orientation::Horizontal {
        sp.set_hexpand(true);
    } else {
        sp.set_vexpand(true);
    }
    sp
}

fn compile_flowbox(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Widget {
    let fb = gtk4::FlowBox::new();
    let sel_mode = match el
        .static_attr("selection")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("single") => gtk4::SelectionMode::Single,
        _ => gtk4::SelectionMode::None,
    };
    fb.set_selection_mode(sel_mode);
    fb.set_homogeneous(parse_bool_attr(el.static_attr("homogeneous"), false));
    if let Some(rs) = el
        .static_attr("row-spacing")
        .or_else(|| el.static_attr("gap"))
        .and_then(|s| s.parse::<u32>().ok())
    {
        fb.set_row_spacing(rs);
    }
    if let Some(cs) = el
        .static_attr("col-spacing")
        .or_else(|| el.static_attr("gap"))
        .and_then(|s| s.parse::<u32>().ok())
    {
        fb.set_column_spacing(cs);
    }
    if let Some(min_c) = el.static_attr("min-cols").and_then(|s| s.parse::<u32>().ok()) {
        fb.set_min_children_per_line(min_c.max(1));
    }
    if let Some(max_c) = el.static_attr("max-cols").and_then(|s| s.parse::<u32>().ok()) {
        fb.set_max_children_per_line(max_c.max(1));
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

fn compile_popover(el: &ElementNode, ctx: &CompileCtx) -> gtk4::Popover {
    let pop = gtk4::Popover::new();
    let pos = match el
        .static_attr("position")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("top") => gtk4::PositionType::Top,
        Some("left") => gtk4::PositionType::Left,
        Some("right") => gtk4::PositionType::Right,
        _ => gtk4::PositionType::Bottom,
    };
    pop.set_position(pos);
    pop.set_has_arrow(parse_bool_attr(el.static_attr("has-arrow"), true));
    pop.set_autohide(parse_bool_attr(el.static_attr("autohide"), true));
    if let Some(child) = compile_single_child(&el.children, ctx) {
        pop.set_child(Some(&child));
    }
    pop
}

fn child_has_explicit_cross_align(node: &TemplateNode, orientation: gtk4::Orientation) -> bool {
    let key = if orientation == gtk4::Orientation::Horizontal {
        "valign"
    } else {
        "halign"
    };
    matches!(node, TemplateNode::Element(cel) if cel.static_attr(key).is_some())
}

fn append_children_to_box(
    bx: &gtk4::Box,
    children: &[TemplateNode],
    ctx: &CompileCtx,
    orientation: gtk4::Orientation,
    justify: BoxJustify,
    cross_align: Option<gtk4::Align>,
) {
    let has_for = children
        .iter()
        .any(|ch| matches!(ch, TemplateNode::For { .. }));
    if !has_for && justify != BoxJustify::Start {
        let mut built: Vec<(gtk4::Widget, bool)> = Vec::new();
        for ch in children {
            let explicit = child_has_explicit_cross_align(ch, orientation);
            if let Some(w) = compile_node_standalone(ch, ctx) {
                built.push((w, explicit));
            }
        }
        let (lead, between, trail) = plan_justify_spacers(justify, built.len());
        if lead {
            bx.append(&make_flex_spacer(orientation, None));
        }
        for (idx, (w, explicit)) in built.into_iter().enumerate() {
            if idx > 0 && between {
                bx.append(&make_flex_spacer(orientation, None));
            }
            if let Some(a) = cross_align
                && !explicit
            {
                if orientation == gtk4::Orientation::Horizontal {
                    w.set_valign(a);
                } else {
                    w.set_halign(a);
                }
            }
            bx.append(&w);
        }
        if trail {
            bx.append(&make_flex_spacer(orientation, None));
        }
        return;
    }

    let (lead, _, trail) = plan_justify_spacers(justify, children.len());
    if lead {
        bx.append(&make_flex_spacer(orientation, None));
    }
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
                    if let Some(a) = cross_align
                        && !child_has_explicit_cross_align(other, orientation)
                    {
                        if orientation == gtk4::Orientation::Horizontal {
                            w.set_valign(a);
                        } else {
                            w.set_halign(a);
                        }
                    }
                    bx.append(&w);
                }
            }
        }
    }
    if trail {
        bx.append(&make_flex_spacer(orientation, None));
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
            sync_pending: Rc::new(Cell::new(false)),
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
        sync_pending: Rc::new(Cell::new(false)),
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
        let ls = ctx.snapshot_local_state();
        let ab_cb = ab.clone();
        let last = Rc::new(Cell::new(false));
        let initialized = Rc::new(Cell::new(false));
        ctx.bind_keys(keys, move || {
            let scope = scope_from_locals_and_state(&locals, ls.as_ref());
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
    let max_cache_px = ctx.image_max_cache_px;
    let gen_guard = Arc::new(AtomicU64::new(0));
    if let Some(src_attr) = el.attr("src") {
        let pic_cb = pic.clone();
        let gen_cb = Arc::clone(&gen_guard);
        bind_attr_string(src_attr, ctx, move |src| {
            let gen_id = gen_cb.fetch_add(1, Ordering::AcqRel) + 1;
            let trimmed = src.trim();
            let local_path = trimmed
                .strip_prefix("file://")
                .map(str::to_owned)
                .unwrap_or_else(|| trimmed.to_owned());
            if !trimmed.is_empty() && Path::new(&local_path).is_file() {
                pic_cb.set_size_request(req_w, req_h);
                let scale = pic_cb.scale_factor().max(1);
                let pic_ready = pic_cb.clone();
                image_cache::load_downsampled_texture(
                    image_cache::ImageLoadRequest {
                        path: PathBuf::from(local_path),
                        req_w,
                        req_h,
                        scale_factor: scale,
                        max_cache_px,
                        gen_guard: Arc::clone(&gen_cb),
                        expected_gen: gen_id,
                    },
                    move |opt_tex| {
                        pic_ready.set_paintable(opt_tex.as_ref());
                    },
                );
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

    let mut visual_children: Vec<TemplateNode> = Vec::with_capacity(el.children.len());
    let mut attached_popovers: Vec<gtk4::Popover> = Vec::new();
    for ch in &el.children {
        if let TemplateNode::Element(cel) = ch
            && cel.tag == "popover"
        {
            let pop = compile_popover(cel, ctx);
            apply_universal_attrs(pop.upcast_ref(), cel, ctx, false, false);
            pop.set_parent(&btn);
            ctx.style_leases.push_popover(pop.clone());
            attached_popovers.push(pop);
        } else {
            visual_children.push(ch.clone());
        }
    }

    if let Some(child) = compile_single_child(&visual_children, ctx) {
        btn.set_child(Some(&child));
    }

    if let Some(disabled_raw) = el.static_attr("disabled")
        && let Ok(expr) = Expr::parse(disabled_raw.trim())
    {
        let keys = expr.referenced_keys();
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let ls = ctx.snapshot_local_state();
        let btn_cb = btn.clone();
        ctx.bind_keys(keys, move || {
            let scope = scope_from_locals_and_state(&locals, ls.as_ref());
            let disabled = expr
                .eval(&bus, &scope)
                .map(|v| v.is_truthy())
                .unwrap_or(false);
            btn_cb.set_sensitive(!disabled);
        });
    }

    let click_expr = el
        .events
        .iter()
        .find(|(ev_name, _)| ev_name == "click")
        .map(|(_, e)| e.clone());
    if click_expr.is_some() || !attached_popovers.is_empty() {
        let bus = ctx.bus.clone();
        let locals = ctx.snapshot_locals();
        let ls = ctx.snapshot_local_state();
        btn.connect_clicked(move |b| {
            record_clicked_widget(b.upcast_ref());
            for pop in &attached_popovers {
                if pop.is_visible() {
                    pop.popdown();
                } else {
                    pop.popup();
                }
            }
            if let Some(ref expr_c) = click_expr {
                let scope = scope_from_locals_and_state(&locals, ls.as_ref());
                if let Err(err) = expr_c.exec(&bus, &scope) {
                    eprintln!("shellie: on:click error: {err}");
                }
            }
        });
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
        let ls = ctx.snapshot_local_state();
        let scale_cb = scale.clone();
        let sync_cb = Rc::clone(&sync);
        ctx.bind_keys(keys, move || {
            if sync_cb.is_user_active() {
                return;
            }
            let scope = scope_from_locals_and_state(&locals, ls.as_ref());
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
        let ls = ctx.snapshot_local_state();
        let expr_c = on_change.clone();
        let send: Rc<dyn Fn(f64)> = Rc::new(move |val| {
            let mut scope = scope_from_locals_and_state(&locals, ls.as_ref());
            scope.set_event_value(Value::Float(val));
            if let Err(err) = expr_c.exec(&bus, &scope) {
                eprintln!("shellie: on:change error: {err}");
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
        let ls = ctx.snapshot_local_state();
        let sw_cb = sw.clone();
        let sync_cb = Rc::clone(&syncing);
        ctx.bind_keys(keys, move || {
            let scope = scope_from_locals_and_state(&locals, ls.as_ref());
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
        let ls = ctx.snapshot_local_state();
        let expr_c = on_toggle.clone();
        let sync_ev = Rc::clone(&syncing);
        sw.connect_state_set(move |_, active| {
            if sync_ev.get() {
                return glib::Propagation::Proceed;
            }
            let mut scope = scope_from_locals_and_state(&locals, ls.as_ref());
            scope.set_event_value(Value::Bool(active));
            if let Err(err) = expr_c.exec(&bus, &scope) {
                eprintln!("shellie: on:toggle error: {err}");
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
    let is_password = parse_bool_attr(el.static_attr("password"), false);
    if is_password {
        entry.set_visibility(false);
    }
    if parse_bool_attr(el.static_attr("autofocus"), false) {
        entry.connect_map(|w| {
            let weak = w.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(target) = weak.upgrade() {
                    target.grab_focus();
                }
            });
        });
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
                let ls = ctx.snapshot_local_state();
                let expr_c = expr.clone();
                let sync_ev = Rc::clone(&syncing);
                entry.connect_changed(move |e| {
                    if sync_ev.get() {
                        return;
                    }
                    let mut scope = scope_from_locals_and_state(&locals, ls.as_ref());
                    scope.set_event_value(Value::String(e.text().to_string()));
                    if let Err(err) = expr_c.exec(&bus, &scope) {
                        eprintln!("shellie: on:change error: {err}");
                    }
                });
            }
            "submit" => {
                let bus = ctx.bus.clone();
                let locals = ctx.snapshot_locals();
                let ls = ctx.snapshot_local_state();
                let expr_c = expr.clone();
                entry.connect_activate(move |e| {
                    let mut scope = scope_from_locals_and_state(&locals, ls.as_ref());
                    scope.set_event_value(Value::String(e.text().to_string()));
                    if let Err(err) = expr_c.exec(&bus, &scope) {
                        eprintln!("shellie: on:submit error: {err}");
                    }
                    if is_password {
                        e.set_text("");
                    }
                });
            }
            "escape" => {
                let key_ctrl = gtk4::EventControllerKey::new();
                let bus = ctx.bus.clone();
                let locals = ctx.snapshot_locals();
                let ls = ctx.snapshot_local_state();
                let expr_c = expr.clone();
                key_ctrl.connect_key_pressed(move |_, key, _, _| {
                    if key == gdk::Key::Escape {
                        let scope = scope_from_locals_and_state(&locals, ls.as_ref());
                        if let Err(err) = expr_c.exec(&bus, &scope) {
                            eprintln!("shellie: on:escape error: {err}");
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
    if let Some(val_attr) = el.attr("value") {
        let pb_cb = pb.clone();
        match val_attr {
            AttrValue::Static(raw) => {
                if let Ok(expr) = Expr::parse(raw.trim()) {
                    let keys = expr.referenced_keys();
                    let bus = ctx.bus.clone();
                    let locals = ctx.snapshot_locals();
                    let ls = ctx.snapshot_local_state();
                    ctx.bind_keys(keys, move || {
                        let scope = scope_from_locals_and_state(&locals, ls.as_ref());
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
            }
            AttrValue::Template(tpl) => {
                bind_template_string(tpl, ctx, move |rendered| {
                    if let Ok(num) = rendered.trim().parse::<f64>() {
                        let frac = if num > 1.0 && num <= 100.0 {
                            num / 100.0
                        } else {
                            num
                        };
                        pb_cb.set_fraction(frac.clamp(0.0, 1.0));
                    }
                });
            }
        }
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
    let image_max_cache_px = ctx.image_max_cache_px;
    let parent_locals = ctx.snapshot_locals();
    let parent_ls = ctx.snapshot_local_state();
    let indicator_hook = ctx.indicator_hook.clone();
    let auto_scroll_hook = ctx.auto_scroll_hook.clone();
    let warned_cap = Rc::new(Cell::new(false));

    ctx.bind_keys(keys, move || {
        let scope = scope_from_locals_and_state(&parent_locals, parent_ls.as_ref());
        let list_val = list_expr_c.eval(&bus, &scope).unwrap_or(Value::Null);
        let items = list_val.as_list().unwrap_or(&[]);
        if items.len() > FOR_SOFT_CAP && !warned_cap.replace(true) {
            eprintln!(
                "shellie: peringatan <for> merender {} item (> {FOR_SOFT_CAP}); gunakan <list> untuk virtualisasi",
                items.len()
            );
        }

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
        let parent_ls_ref = parent_ls.clone();
        let ind_ref = indicator_hook.clone();
        let scroll_ref = auto_scroll_hook.clone();

        reconciler.borrow_mut().reconcile(
            keyed_items,
            |item_val| {
                let item_cell = Rc::new(RefCell::new(item_val.clone()));
                let row_subs = Rc::new(RefCell::new(SubscriptionGroup::new(bus_ref.clone())));
                let row_leases = StyleLeaseBag::new();
                let row_updaters: RowUpdaters = Rc::new(RefCell::new(Vec::new()));

                let row_ctx = CompileCtx {
                    bus: bus_ref.clone(),
                    anim_cfg: anim_ref.clone(),
                    image_max_cache_px,
                    locals: parent_locals_ref.clone(),
                    local_state: parent_ls_ref.clone(),
                    subs: Rc::clone(&row_subs),
                    style_leases: row_leases.clone(),
                    row_updaters: None,
                    indicator_hook: ind_ref.clone(),
                    auto_scroll_hook: scroll_ref.clone(),
                    parent_orientation: gtk4::Orientation::Horizontal,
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
                    _cleanup: Some(Box::new(OwnedStyleLeaseBag(row_leases))),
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
        if let Some(ref hook) = auto_scroll_hook {
            hook.schedule_recompute();
        }
    });
}

struct VirtualRowState {
    _subs: SubscriptionGroup,
    _style_leases: OwnedStyleLeaseBag,
}

/// Virtualized `<list each="item in list" key="..." item-height="...">` backed by
/// `gtk4::ListView` + `gio::ListStore` + `SignalListItemFactory`.
/// Only visible rows are instantiated; scrolling off-screen unbinds and drops `SubscriptionGroup`.
fn compile_virtual_list(
    item_var: &str,
    list_expr: &Expr,
    _key_expr: Option<&Expr>,
    item_height: Option<i32>,
    children: &[TemplateNode],
    ctx: &CompileCtx,
) -> gtk4::Widget {
    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let selection = gtk4::NoSelection::new(Some(store.clone()));
    let factory = gtk4::SignalListItemFactory::new();

    let template_children = children.to_vec();
    let item_var_s = item_var.to_owned();
    let bus_f = ctx.bus.clone();
    let anim_f = ctx.anim_cfg.clone();
    let max_px = ctx.image_max_cache_px;
    let parent_locals = ctx.snapshot_locals();
    let parent_ls = ctx.snapshot_local_state();
    let row_states: Rc<RefCell<HashMap<usize, VirtualRowState>>> =
        Rc::new(RefCell::new(HashMap::new()));

    let states_bind = Rc::clone(&row_states);
    let ls_bind = parent_ls.clone();
    factory.connect_bind(move |_, obj| {
        let Some(list_item) = obj.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        let Some(boxed) = list_item
            .item()
            .and_then(|it| it.downcast::<glib::BoxedAnyObject>().ok())
        else {
            return;
        };
        let val = boxed.borrow::<Value>().clone();
        let item_cell = Rc::new(RefCell::new(val));
        let row_subs = Rc::new(RefCell::new(SubscriptionGroup::new(bus_f.clone())));
        let row_leases = StyleLeaseBag::new();
        let row_updaters: RowUpdaters = Rc::new(RefCell::new(Vec::new()));

        let row_ctx = CompileCtx {
            bus: bus_f.clone(),
            anim_cfg: anim_f.clone(),
            image_max_cache_px: max_px,
            locals: parent_locals.clone(),
            local_state: ls_bind.clone(),
            subs: Rc::clone(&row_subs),
            style_leases: row_leases.clone(),
            row_updaters: None,
            indicator_hook: None,
            auto_scroll_hook: None,
            parent_orientation: gtk4::Orientation::Vertical,
        }
        .with_row_scope(
            item_var_s.clone(),
            item_cell,
            Rc::clone(&row_subs),
            row_updaters,
        );

        let widget = compile_single_child(&template_children, &row_ctx)
            .unwrap_or_else(|| gtk4::Box::new(gtk4::Orientation::Horizontal, 0).upcast());
        if let Some(h) = item_height {
            widget.set_height_request(h);
        }
        list_item.set_child(Some(&widget));

        let owned_subs = std::mem::replace(
            &mut *row_subs.borrow_mut(),
            SubscriptionGroup::new(bus_f.clone()),
        );
        let addr = list_item.as_ptr() as usize;
        states_bind.borrow_mut().insert(
            addr,
            VirtualRowState {
                _subs: owned_subs,
                _style_leases: OwnedStyleLeaseBag(row_leases),
            },
        );
    });

    let states_unbind = Rc::clone(&row_states);
    factory.connect_unbind(move |_, obj| {
        let Some(list_item) = obj.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        list_item.set_child(None::<&gtk4::Widget>);
        let addr = list_item.as_ptr() as usize;
        drop(states_unbind.borrow_mut().remove(&addr));
    });

    let list_view = gtk4::ListView::new(Some(selection), Some(factory));
    list_view.add_css_class("shellie-virtual-list");

    let keys = list_expr.referenced_keys();
    let list_expr_c = list_expr.clone();
    let bus_u = ctx.bus.clone();
    let locals_u = ctx.snapshot_locals();
    let ls_u = ctx.snapshot_local_state();
    ctx.bind_keys(keys, move || {
        let scope = scope_from_locals_and_state(&locals_u, ls_u.as_ref());
        let list_val = list_expr_c.eval(&bus_u, &scope).unwrap_or(Value::Null);
        let items = list_val.as_list().unwrap_or(&[]);
        let new_objs: Vec<glib::BoxedAnyObject> = items
            .iter()
            .map(|v| glib::BoxedAnyObject::new(v.clone()))
            .collect();
        store.splice(0, store.n_items(), &new_objs);
    });

    list_view.upcast()
}

fn apply_universal_attrs(
    widget: &gtk4::Widget,
    el: &ElementNode,
    ctx: &CompileCtx,
    skip_left_click_gesture: bool,
    skip_if_visibility: bool,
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

    if let Some(style_attr) = el.attr("style") {
        match style_attr {
            AttrValue::Static(s) => {
                if let Some(lease) = crate::ui::css::acquire_inline_style(s) {
                    widget.add_css_class(lease.class_name());
                    ctx.style_leases.push_static(lease);
                }
            }
            AttrValue::Template(tpl) => {
                let slot: Rc<RefCell<Option<crate::ui::css::InlineStyleLease>>> =
                    Rc::new(RefCell::new(None));
                ctx.style_leases.push_dynamic(Rc::clone(&slot));
                let w_cb = widget.clone();
                bind_template_string(tpl, ctx, move |rendered| {
                    let mut cur = slot.borrow_mut();
                    if let Some(prev) = cur.take() {
                        w_cb.remove_css_class(prev.class_name());
                    }
                    if let Some(next) = crate::ui::css::acquire_inline_style(&rendered) {
                        w_cb.add_css_class(next.class_name());
                        *cur = Some(next);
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
        let ls = ctx.snapshot_local_state();
        let w_cb = widget.clone();
        let cls = cls_name.clone();
        let expr_c = expr.clone();
        let ind_hook = ctx.indicator_hook.clone();
        ctx.bind_keys(keys, move || {
            let scope = scope_from_locals_and_state(&locals, ls.as_ref());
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

    if !skip_if_visibility
        && let Some(ref if_expr) = el.if_expr
    {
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
        let ls = ctx.snapshot_local_state();
        ctrl.connect_scroll(move |_, _, dy| {
            let scope = scope_from_locals_and_state(&locals, ls.as_ref());
            if dy < 0.0
                && let Some(ref up) = scroll_up
            {
                if let Err(err) = up.exec(&bus, &scope) {
                    eprintln!("shellie: on:scroll-up error: {err}");
                }
                return glib::Propagation::Stop;
            }
            if dy > 0.0
                && let Some(ref down) = scroll_down
            {
                if let Err(err) = down.exec(&bus, &scope) {
                    eprintln!("shellie: on:scroll-down error: {err}");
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
    let ls = ctx.snapshot_local_state();
    let weak_w = widget.downgrade();
    gesture.connect_released(move |_, _, _, _| {
        if let Some(w) = weak_w.upgrade() {
            record_clicked_widget(&w);
        }
        let scope = scope_from_locals_and_state(&locals, ls.as_ref());
        if let Err(err) = expr.exec(&bus, &scope) {
            eprintln!("shellie: pointer click error: {err}");
        }
    });
    widget.add_controller(gesture);
}

fn bind_visibility(widget: &gtk4::Widget, expr: Expr, ctx: &CompileCtx) {
    let keys = expr.referenced_keys();
    let bus = ctx.bus.clone();
    let locals = ctx.snapshot_locals();
    let ls = ctx.snapshot_local_state();
    let w_cb = widget.clone();
    ctx.bind_keys(keys, move || {
        let scope = scope_from_locals_and_state(&locals, ls.as_ref());
        let visible = expr
            .eval(&bus, &scope)
            .map(|v| v.is_truthy())
            .unwrap_or(false);
        w_cb.set_visible(visible);
    });
}

pub(crate) fn bind_attr_string(attr: &AttrValue, ctx: &CompileCtx, apply: impl Fn(String) + 'static) {
    match attr {
        AttrValue::Static(s) => apply(s.clone()),
        AttrValue::Template(tpl) => bind_template_string(tpl, ctx, apply),
    }
}

fn bind_template_string(tpl: &TemplateString, ctx: &CompileCtx, apply: impl Fn(String) + 'static) {
    let keys = tpl.referenced_keys();
    let bus = ctx.bus.clone();
    let locals = ctx.snapshot_locals();
    let ls = ctx.snapshot_local_state();
    let tpl_c = tpl.clone();
    ctx.bind_keys(keys, move || {
        let scope = scope_from_locals_and_state(&locals, ls.as_ref());
        let rendered = tpl_c.eval(&bus, &scope).unwrap_or_default();
        apply(rendered);
    });
}

pub(crate) fn scope_from_locals_and_state(
    locals: &[LocalRowBinding],
    local_state: Option<&LocalStateStore>,
) -> EvalScope {
    let mut scope = EvalScope::empty();
    for b in locals {
        scope.set_local(b.var_name.clone(), b.value_cell.borrow().clone());
    }
    if let Some(ls) = local_state {
        scope.set_local_state(Some(Rc::new(ls.clone()) as Rc<dyn LocalStateBackend>));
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
                        duration_secs: (f64::from(ms.clamp(
                            MIN_SHADER_DURATION_MS,
                            MAX_SHADER_DURATION_MS,
                        ))) / 1000.0,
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
    let is_bar_auto = trimmed.eq_ignore_ascii_case("bar-auto");
    let kind = match trimmed.to_lowercase().as_str() {
        "hinge-3d" => AnimKind::Hinge3d,
        "pop-origin" => AnimKind::PopOrigin,
        "slide-edge" | "bar-auto" => AnimKind::SlideEdge,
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
    let mut spec = if is_close {
        resolved.close
    } else {
        resolved.open
    };
    if is_bar_auto {
        spec.slide_edge = Some(SlideEdge::Auto);
    }
    spec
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

fn parse_anchor_align(anchor: Option<&str>) -> (gtk4::Align, gtk4::Align) {
    let tokens: Vec<&str> = anchor
        .unwrap_or("")
        .split_whitespace()
        .collect();
    let has = |k: &str| tokens.contains(&k);
    let h = if has("left") && has("right") {
        gtk4::Align::Fill
    } else if has("left") {
        gtk4::Align::Start
    } else if has("right") {
        gtk4::Align::End
    } else {
        gtk4::Align::Center
    };
    let v = if has("top") && has("bottom") {
        gtk4::Align::Fill
    } else if has("top") {
        gtk4::Align::Start
    } else if has("bottom") {
        gtk4::Align::End
    } else {
        gtk4::Align::Center
    };
    (h, v)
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

        let bar_auto = parse_inline_anim_spec("bar-auto", false, &AnimationsConfig::default());
        assert_eq!(bar_auto.slide_edge, Some(SlideEdge::Auto));

        assert_eq!(infer_bar_edge(Some("top left right")), Some("top"));
        assert_eq!(infer_bar_edge(Some("bottom left right")), Some("bottom"));
        assert_eq!(infer_bar_edge(Some("top left bottom")), Some("left"));
        assert_eq!(infer_bar_edge(Some("top right bottom")), Some("right"));
        assert_eq!(infer_bar_edge(Some("top right")), None);
    }

    #[test]
    fn parses_v06_bar_osd_toast_templates_and_vertical_centerbox() {
        for (label, xml) in [
            ("bar.xml", include_str!("../../docs/v0.6/template/widgets/bar.xml")),
            ("osd.xml", include_str!("../../docs/v0.6/template/widgets/osd.xml")),
            ("toast.xml", include_str!("../../docs/v0.6/template/widgets/toast.xml")),
        ] {
            let parsed = super::super::template::parse_file(label, xml).expect("template must parse");
            assert_eq!(parsed.nodes.len(), 1, "{label}");
        }

        // Verify <progress value="{{ osd.ratio }}"> parses as Template attr (now supported by compile_progress)
        let osd = super::super::template::parse_file(
            "osd.xml",
            include_str!("../../docs/v0.6/template/widgets/osd.xml"),
        )
        .unwrap();
        let TemplateNode::Element(win) = &osd.nodes[0] else {
            panic!("expected window");
        };
        let TemplateNode::Element(bx) = &win.children[0] else {
            panic!("expected box");
        };
        let has_template_progress = bx.children.iter().any(|ch| {
            matches!(ch, TemplateNode::Element(el) if el.tag == "progress" && matches!(el.attr("value"), Some(AttrValue::Template(_))))
        });
        assert!(has_template_progress);

        // Verify vertical <centerbox> parses cleanly
        let vert = super::super::template::parse_file(
            "vbar.xml",
            r#"<window name="vbar" anchor="top left bottom" exclusive="true"><centerbox orientation="vertical"><label slot="start" text="A"/><label slot="center" text="B"/><label slot="end" text="C"/></centerbox></window>"#,
        )
        .unwrap();
        let TemplateNode::Element(vw) = &vert.nodes[0] else {
            panic!("expected window");
        };
        let TemplateNode::Element(cb) = &vw.children[0] else {
            panic!("expected centerbox");
        };
        assert_eq!(cb.static_attr("orientation"), Some("vertical"));
    }

    #[test]
    fn computes_panel_width_constraints_with_expected_priority() {
        assert_eq!(compute_width_constraints(Some(360), Some(500), Some(380), true), (Some(360), None));
        assert_eq!(compute_width_constraints(None, Some(420), Some(380), true), (None, Some(420)));
        assert_eq!(compute_width_constraints(None, None, Some(380), true), (Some(380), None));
        assert_eq!(compute_width_constraints(None, None, Some(380), false), (None, None));
        assert_eq!(compute_width_constraints(Some(0), Some(-1), Some(0), true), (None, None));
    }

    #[test]
    fn plans_flexbox_justify_spacers_and_box_padding() {
        assert_eq!(plan_justify_spacers(BoxJustify::Start, 3), (false, false, false));
        assert_eq!(plan_justify_spacers(BoxJustify::Center, 2), (true, false, true));
        assert_eq!(plan_justify_spacers(BoxJustify::End, 2), (true, false, false));
        assert_eq!(plan_justify_spacers(BoxJustify::Between, 3), (false, true, false));
        assert_eq!(plan_justify_spacers(BoxJustify::Between, 1), (false, false, false));
        assert_eq!(plan_justify_spacers(BoxJustify::Around, 2), (true, true, true));
        assert_eq!(plan_justify_spacers(BoxJustify::Around, 0), (false, false, false));

        assert_eq!(parse_box_justify(Some("between")), BoxJustify::Between);
        assert_eq!(parse_box_justify(Some("space-around")), BoxJustify::Around);
        assert_eq!(parse_box_justify(None), BoxJustify::Start);

        let pf = super::super::template::parse_file(
            "box.xml",
            r#"<window name="w"><box pad="10" pad-x="16" pad-top="4" gap="6" justify="between" align="center"><label text="a"/><spacer size="8"/><label text="b"/></box></window>"#,
        )
        .unwrap();
        let TemplateNode::Element(win) = &pf.nodes[0] else {
            panic!("expected window");
        };
        let TemplateNode::Element(bx) = &win.children[0] else {
            panic!("expected box");
        };
        assert_eq!(resolve_box_padding(bx), Some((4, 16, 10, 16)));
        assert_eq!(bx.static_attr("gap"), Some("6"));
        assert_eq!(bx.static_attr("justify"), Some("between"));
        assert_eq!(bx.static_attr("align"), Some("center"));
    }

    #[test]
    fn parses_flowbox_popover_and_formats_tree_inspector_lines() {
        let xml = r#"
<window name="w">
  <box orientation="vertical">
    <flowbox gap="6" min-cols="2" max-cols="4" selection="single">
      <for each="t in tags" key="t"><label text="{{ t }}" /></for>
    </flowbox>
    <button>
      <label text="Menu" />
      <popover position="bottom" has-arrow="true" autohide="true">
        <label text="Item" />
      </popover>
    </button>
  </box>
</window>
"#;
        let pf = super::super::template::parse_file("ui.xml", xml).unwrap();
        assert!(pf.warnings.is_empty(), "{:?}", pf.warnings);
        let warns = super::super::template::audit_xml_unknown_attrs(&pf.nodes, None);
        assert!(warns.is_empty(), "{warns:?}");

        let line = format_widget_tree_line(
            &WidgetTreeInfo {
                type_name: "ShellieLayoutBin".to_owned(),
                id: "hero-card".to_owned(),
                classes: vec!["bento-card".to_owned(), "accent-sky".to_owned()],
                width: 320,
                height: 140,
                visible: true,
                halign: "fill",
                valign: "start",
                hexpand: true,
                vexpand: false,
                constraints: "fixed-w=320,max-h=200".to_owned(),
            },
            2,
        );
        assert_eq!(
            line,
            "    ShellieLayoutBin#hero-card.bento-card.accent-sky alloc=320x140 vis=true align=fill/start exp=1/0 [fixed-w=320,max-h=200]\n"
        );
    }
}

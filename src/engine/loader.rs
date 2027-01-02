#![allow(dead_code)]

use std::cell::RefCell;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk4::gio::{self, FileMonitorEvent, prelude::*};
use gtk4::glib;

use crate::config::Config;

use super::compiler::{CompiledRuntime, compile_windows_with_opts};
use super::lazy::ServicePlan;
use super::source::SourceManager;
use super::state_bus::StateBus;
use super::template::{
    ComponentRegistry, SourceDef, TemplateError, TemplateNode, expand_nodes, parse_file,
};

const RELOAD_DEBOUNCE_MS: u64 = 80;

/// Validated, expanded snapshot of all declarative `.xml` components, widgets, and `<source>`
/// definitions loaded atomically from disk before touching any live GTK window.
#[derive(Debug, Clone, Default)]
pub struct LoadedBundle {
    pub component_count: usize,
    pub widget_files: Vec<PathBuf>,
    pub expanded_nodes: Vec<TemplateNode>,
    pub sources: Vec<SourceDef>,
    pub overlay_names: Vec<String>,
    pub service_plan: ServicePlan,
}

impl LoadedBundle {
    pub fn is_empty(&self) -> bool {
        self.expanded_nodes.is_empty() && self.sources.is_empty()
    }
}

/// Resolves standard user declarative directories (`~/.config/shellie/components` and
/// `~/.config/shellie/widgets`, honoring `$XDG_CONFIG_HOME` when set).
pub fn default_declarative_dirs() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut comp_dirs = Vec::new();
    let mut widget_dirs = Vec::new();

    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        let base = PathBuf::from(xdg).join("shellie");
        comp_dirs.push(base.join("components"));
        widget_dirs.push(base.join("widgets"));
    } else if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        let base = PathBuf::from(home).join(".config/shellie");
        comp_dirs.push(base.join("components"));
        widget_dirs.push(base.join("widgets"));
    }

    if let Ok(cwd) = env::current_dir() {
        let local_comp = cwd.join("components");
        let local_widgets = cwd.join("widgets");
        if local_comp.is_dir() && !comp_dirs.contains(&local_comp) {
            comp_dirs.push(local_comp);
        }
        if local_widgets.is_dir() && !widget_dirs.contains(&local_widgets) {
            widget_dirs.push(local_widgets);
        }
    }

    (comp_dirs, widget_dirs)
}

/// Atomically reads, parses, validates, expands `<component>` / `<slot />`, and runs static
/// [`ServicePlan`] analysis across `component_dirs` and `widget_dirs`.
/// If ANY file contains an XML, expression, or expansion error, returns `Err(errors)` so the
/// caller preserves the previous valid live UI untouched.
pub fn load_bundle_from_dirs(
    component_dirs: &[PathBuf],
    widget_dirs: &[PathBuf],
) -> Result<LoadedBundle, Vec<TemplateError>> {
    let widget_files = collect_xml_files(widget_dirs);
    load_bundle_from_paths(component_dirs, &widget_files)
}

/// Atomically loads, parses, validates, expands `<component>` / `<slot />`, and analyzes
/// [`ServicePlan`] from explicit component directories and an ordered list of widget `.xml` paths
/// (supporting `preset.json` `entry_widgets` + user personal widgets).
pub fn load_bundle_from_paths(
    component_dirs: &[PathBuf],
    widget_files: &[PathBuf],
) -> Result<LoadedBundle, Vec<TemplateError>> {
    let mut errors = Vec::new();
    let mut registry = ComponentRegistry::new();

    // 1. Load all reusable components first.
    for path in collect_xml_files(component_dirs) {
        let label = path.display().to_string();
        match fs::read_to_string(&path) {
            Ok(src) => match parse_file(&label, &src) {
                Ok(parsed) => {
                    for comp in parsed.components {
                        registry.register(comp);
                    }
                }
                Err(err) => errors.push(err),
            },
            Err(err) => errors.push(TemplateError {
                file: label,
                line: 1,
                col: 1,
                message: format!("gagal membaca file komponen: {err}"),
            }),
        }
    }

    // 2. Parse all widget files (also permitting inline `<component>` definitions).
    let widget_files = widget_files.to_vec();
    let mut raw_widget_nodes = Vec::new();
    for path in &widget_files {
        let label = path.display().to_string();
        match fs::read_to_string(path) {
            Ok(src) => match parse_file(&label, &src) {
                Ok(parsed) => {
                    for comp in parsed.components {
                        registry.register(comp);
                    }
                    raw_widget_nodes.extend(parsed.nodes);
                }
                Err(err) => errors.push(err),
            },
            Err(err) => errors.push(TemplateError {
                file: label,
                line: 1,
                col: 1,
                message: format!("gagal membaca file widget: {err}"),
            }),
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    // 3. Expand all `<Component>` tags and `<slot />` placeholders.
    let expanded_nodes = match expand_nodes(&raw_widget_nodes, &registry) {
        Ok(nodes) => nodes,
        Err(err) => return Err(vec![err]),
    };

    // 4. Extract `<source>` definitions (tagging parent overlay if scoped inside one),
    // collect declarative overlay names (`overlay.active == '<name>'`),
    // and compute static Lazy Service Activation plan.
    let mut sources = Vec::new();
    collect_sources(&expanded_nodes, None, &mut sources);
    let mut overlay_names = Vec::new();
    collect_overlay_names(&expanded_nodes, &mut overlay_names);
    overlay_names.sort_unstable();
    overlay_names.dedup();
    let service_plan = ServicePlan::analyze(&expanded_nodes);

    Ok(LoadedBundle {
        component_count: registry.len(),
        widget_files,
        expanded_nodes,
        sources,
        overlay_names,
        service_plan,
    })
}

fn collect_xml_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut dir_files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("xml"))
            })
            .collect();
        dir_files.sort();
        files.extend(dir_files);
    }
    files
}

fn collect_sources(
    nodes: &[TemplateNode],
    parent_overlay: Option<&str>,
    out: &mut Vec<SourceDef>,
) {
    for node in nodes {
        match node {
            TemplateNode::Source(src) => {
                let mut cloned = src.clone();
                if cloned.owner_overlay.is_none() {
                    cloned.owner_overlay = parent_overlay.map(str::to_owned);
                }
                out.push(cloned);
            }
            TemplateNode::Element(el) => {
                let next_overlay = if el.tag == "window" {
                    extract_overlay_name(el.static_attr("visible"))
                        .or_else(|| parent_overlay.map(str::to_owned))
                } else {
                    parent_overlay.map(str::to_owned)
                };
                collect_sources(&el.children, next_overlay.as_deref(), out);
            }
            TemplateNode::If { children, .. }
            | TemplateNode::For { children, .. }
            | TemplateNode::List { children, .. } => {
                collect_sources(children, parent_overlay, out);
            }
            TemplateNode::Slot { .. } | TemplateNode::State { .. } | TemplateNode::Bind { .. } => {}
        }
    }
}

fn collect_overlay_names(nodes: &[TemplateNode], out: &mut Vec<String>) {
    for node in nodes {
        match node {
            TemplateNode::Element(el) => {
                if el.tag == "window"
                    && let Some(name) = extract_overlay_name(el.static_attr("visible"))
                {
                    out.push(name);
                }
                collect_overlay_names(&el.children, out);
            }
            TemplateNode::If { children, .. }
            | TemplateNode::For { children, .. }
            | TemplateNode::List { children, .. } => {
                collect_overlay_names(children, out);
            }
            TemplateNode::Source(_)
            | TemplateNode::Slot { .. }
            | TemplateNode::State { .. }
            | TemplateNode::Bind { .. } => {}
        }
    }
}

/// Extracts `'wifi'` from `visible="overlay.active == 'wifi'"`.
fn extract_overlay_name(visible_expr: Option<&str>) -> Option<String> {
    let raw = visible_expr?.trim();
    let (_, rhs) = raw.split_once("overlay.active")?;
    let rhs = rhs.trim().strip_prefix("==")?.trim();
    let unquoted = rhs
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .or_else(|| rhs.strip_prefix('"').and_then(|s| s.strip_suffix('"')))?;
    (!unquoted.is_empty()).then(|| unquoted.to_owned())
}

type OverlaysChangedFn = Rc<dyn Fn(&[String])>;

struct HostInner {
    app: gtk4::Application,
    bus: StateBus,
    config: Rc<RefCell<Config>>,
    component_dirs: Vec<PathBuf>,
    widget_dirs: Vec<PathBuf>,
    extra_watch_dirs: Vec<PathBuf>,
    on_fs_change: Option<Rc<dyn Fn()>>,
    on_overlays_changed: Option<OverlaysChangedFn>,
    runtime: Option<CompiledRuntime>,
    sources: SourceManager,
    service_plan: Option<ServicePlan>,
    debounce_id: Rc<RefCell<Option<glib::SourceId>>>,
    watched_dirs: Vec<PathBuf>,
    _monitors: Vec<gio::FileMonitor>,
}

/// Manages declarative user widgets from `~/.config/shellie/widgets/*.xml` and
/// `~/.config/shellie/components/*.xml` with `gio::FileMonitor` atomic hot-reload
/// (0 polling, keeps last valid UI intact on syntax errors, reaps all `<source>` processes on exit).
#[derive(Clone)]
pub struct DeclarativeHost {
    inner: Rc<RefCell<HostInner>>,
}

impl DeclarativeHost {
    pub fn start(
        app: &gtk4::Application,
        bus: StateBus,
        config: Rc<RefCell<Config>>,
    ) -> Self {
        let (component_dirs, widget_dirs) = default_declarative_dirs();
        let inner = Rc::new(RefCell::new(HostInner {
            app: app.clone(),
            bus,
            config,
            component_dirs,
            widget_dirs,
            extra_watch_dirs: Vec::new(),
            on_fs_change: None,
            on_overlays_changed: None,
            runtime: None,
            sources: SourceManager::new(),
            service_plan: None,
            debounce_id: Rc::new(RefCell::new(None)),
            watched_dirs: Vec::new(),
            _monitors: Vec::new(),
        }));

        let host = Self { inner };
        host.sync_watchers();
        host
    }

    /// Registers a hook invoked (debounced) when any watched `.xml`, `.css`, `.json`, or `.glsl`
    /// file changes inside `~/.config/shellie/` or the active preset directory.
    pub fn set_on_fs_change(&self, cb: impl Fn() + 'static) {
        self.inner.borrow_mut().on_fs_change = Some(Rc::new(cb));
    }

    /// Registers a hook invoked whenever a new bundle is applied so `OverlayCoordinator`
    /// stays synced with custom overlay names declared in `widgets/*.xml`.
    pub fn set_on_overlays_changed(&self, cb: impl Fn(&[String]) + 'static) {
        self.inner.borrow_mut().on_overlays_changed = Some(Rc::new(cb));
    }

    /// Atomically replaces the live compiled windows & `<source>` runners with a pre-validated
    /// [`LoadedBundle`] and updates preset directory watchers.
    /// When `allow_sources` is `false` (untrusted third-party preset), visual widgets still render
    /// while `<source>` command execution is safely skipped.
    pub fn apply_bundle(&self, bundle: LoadedBundle, extra_watch_dirs: Vec<PathBuf>) {
        self.apply_bundle_with_trust(bundle, extra_watch_dirs, true);
    }

    pub fn apply_bundle_with_trust(
        &self,
        bundle: LoadedBundle,
        extra_watch_dirs: Vec<PathBuf>,
        allow_sources: bool,
    ) {
        let (app, bus, anim_cfg, source_max_active, image_max_cache_px) = {
            let guard = self.inner.borrow();
            let cfg = guard.config.borrow();
            (
                guard.app.clone(),
                guard.bus.clone(),
                cfg.animations.clone(),
                cfg.source_max_active,
                cfg.image_max_cache_px,
            )
        };

        let mut new_sources = SourceManager::new();
        let new_runtime = if bundle.is_empty() {
            None
        } else {
            if allow_sources {
                new_sources.spawn_all_with_limit(&bundle.sources, &bus, source_max_active);
            } else if !bundle.sources.is_empty() {
                eprintln!(
                    "shellie: {} <source> diblokir (preset belum di-trust; jalankan `shellie preset trust <nama>`)",
                    bundle.sources.len()
                );
            }
            let rt = compile_windows_with_opts(
                &app,
                &bundle.expanded_nodes,
                &bus,
                &anim_cfg,
                image_max_cache_px,
            );
            let mut ns: Vec<&str> = bundle
                .service_plan
                .namespaces
                .iter()
                .map(String::as_str)
                .collect();
            ns.sort_unstable();
            eprintln!(
                "shellie: memuat {} widget XML ({} window, {} komponen, {} source, services: [{}])",
                bundle.widget_files.len(),
                rt.window_count(),
                bundle.component_count,
                bundle.sources.len(),
                ns.join(", "),
            );
            Some(rt)
        };

        let overlay_names = bundle.overlay_names.clone();
        let (old_runtime, mut old_sources, on_overlays) = {
            let mut guard = self.inner.borrow_mut();
            let prev_rt = std::mem::replace(&mut guard.runtime, new_runtime);
            let prev_src = std::mem::replace(&mut guard.sources, new_sources);
            guard.service_plan = (!bundle.is_empty()).then_some(bundle.service_plan);
            guard.extra_watch_dirs = extra_watch_dirs;
            (prev_rt, prev_src, guard.on_overlays_changed.clone())
        };

        if let Some(cb) = on_overlays {
            cb(&overlay_names);
        }
        old_sources.shutdown();
        if let Some(mut rt) = old_runtime {
            rt.teardown();
        }
        self.sync_watchers();
    }

    pub fn service_plan(&self) -> Option<ServicePlan> {
        self.inner.borrow().service_plan.clone()
    }

    pub fn toggle_window(&self, name: &str) -> bool {
        self.inner
            .borrow()
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.toggle_window(name))
    }

    /// Triggers an immediate safe refresh of `<source name="...">` on the active bundle.
    pub fn refresh_source(&self, name: &str) -> bool {
        self.inner.borrow().sources.refresh(name)
    }

    /// Formats the mounted GTK4 widget tree for `shellie inspect --tree [window]`.
    pub fn tree_report(&self, filter_window: Option<&str>) -> String {
        self.inner
            .borrow()
            .runtime
            .as_ref()
            .map_or_else(
                || "(tidak ada window deklaratif aktif)\n".to_owned(),
                |rt| rt.tree_report(filter_window),
            )
    }

    /// Formats a live performance summary for `shellie inspect --perf`.
    pub fn perf_report(&self) -> String {
        let guard = self.inner.borrow();
        let mut out = String::new();

        out.push_str("=== WINDOWS ===\n");
        let mut win_shell_subs = 0usize;
        let mut win_widget_subs = 0usize;
        if let Some(ref rt) = guard.runtime {
            let snaps = rt.perf_snapshots();
            if snaps.is_empty() {
                out.push_str("  (tidak ada window deklaratif aktif)\n");
            } else {
                out.push_str(&format!(
                    "  {:<22} {:<10} {:<11} {:>8} {:>8} {:>8}\n",
                    "NAME", "OUTPUT", "STATUS", "WIDGETS", "WIN_SUBS", "SUBS"
                ));
                for s in snaps {
                    win_shell_subs += s.window_subs;
                    win_widget_subs += s.subscription_count;
                    let st = if s.mounted { "mounted" } else { "unmounted" };
                    let out_lbl = if s.output.is_empty() { "-" } else { s.output.as_str() };
                    out.push_str(&format!(
                        "  {:<22} {:<10} {:<11} {:>8} {:>8} {:>8}\n",
                        s.name, out_lbl, st, s.widget_count, s.window_subs, s.subscription_count
                    ));
                }
            }
        } else {
            out.push_str("  (tidak ada window deklaratif aktif)\n");
        }

        out.push_str("\n=== SOURCES ===\n");
        let srcs = guard.sources.perf_snapshots();
        if srcs.is_empty() {
            out.push_str("  (0 source aktif)\n");
        } else {
            out.push_str(&format!(
                "  {:<18} {:<12} {:<8} {:>7} {:>8} {:>10} {:>9}\n",
                "NAME", "TYPE", "STATUS", "UPD/10S", "LAST_MS", "THROTTLED", "TRUNCATED"
            ));
            for s in srcs {
                let st = if s.active { "active" } else { "paused" };
                out.push_str(&format!(
                    "  {:<18} {:<12} {:<8} {:>7} {:>8} {:>10} {:>9}\n",
                    s.name,
                    s.kind,
                    st,
                    s.updates_last_10s,
                    s.last_exec_ms,
                    s.throttled_count,
                    s.truncated_lines
                ));
            }
        }

        let anim = crate::anim::shader::anim_perf_snapshot();
        out.push_str("\n=== ANIMATIONS & SHADERS ===\n");
        out.push_str(&format!(
            "  active_tick_callbacks = {}\n  active_gl_areas       = {}\n  shader_fallbacks      = {}\n  last_fallback_reason  = {}\n  power_saver_downgrade = {}\n",
            anim.active_ticks,
            anim.active_gl_areas,
            anim.shader_fallbacks,
            if anim.last_fallback_reason.is_empty() {
                "-"
            } else {
                anim.last_fallback_reason.as_str()
            },
            anim.power_saver_downgrade
        ));
        let total_subs = guard.bus.subscriber_count();
        let active_window_subs = win_shell_subs + win_widget_subs;
        let internal_subs = total_subs.saturating_sub(active_window_subs);
        out.push_str(&format!(
            "  window_subs           = {} (shell={}, widgets={})\n  internal_subs         = {}\n  total_statebus_subs   = {}\n  pending_coalesced     = {}\n",
            active_window_subs,
            win_shell_subs,
            win_widget_subs,
            internal_subs,
            total_subs,
            guard.bus.pending_coalesced_count()
        ));
        out
    }

    /// Re-reads and validates all XML files atomically. If valid, swaps in the new GTK windows
    /// and `<source>` runners; if invalid, logs clear `file:line:col` errors and preserves the
    /// currently running UI untouched.
    pub fn reload_now(&self) {
        let (comp_dirs, widget_dirs) = {
            let guard = self.inner.borrow();
            (guard.component_dirs.clone(), guard.widget_dirs.clone())
        };

        let bundle = match load_bundle_from_dirs(&comp_dirs, &widget_dirs) {
            Ok(b) => b,
            Err(errors) => {
                eprintln!(
                    "shellie: gagal memuat widget XML (mempertahankan tampilan terakhir yang valid):"
                );
                for err in errors {
                    eprintln!("  - {err}");
                }
                return;
            }
        };

        let (app, bus, anim_cfg, source_max_active, image_max_cache_px) = {
            let guard = self.inner.borrow();
            let cfg = guard.config.borrow();
            (
                guard.app.clone(),
                guard.bus.clone(),
                cfg.animations.clone(),
                cfg.source_max_active,
                cfg.image_max_cache_px,
            )
        };

        let mut new_sources = SourceManager::new();
        let new_runtime = if bundle.is_empty() {
            None
        } else {
            new_sources.spawn_all_with_limit(&bundle.sources, &bus, source_max_active);
            let rt = compile_windows_with_opts(
                &app,
                &bundle.expanded_nodes,
                &bus,
                &anim_cfg,
                image_max_cache_px,
            );
            let mut ns: Vec<&str> = bundle
                .service_plan
                .namespaces
                .iter()
                .map(String::as_str)
                .collect();
            ns.sort_unstable();
            eprintln!(
                "shellie: memuat {} widget XML ({} window, {} komponen, {} source, services: [{}])",
                bundle.widget_files.len(),
                rt.window_count(),
                bundle.component_count,
                bundle.sources.len(),
                ns.join(", "),
            );
            Some(rt)
        };

        let (old_runtime, mut old_sources) = {
            let mut guard = self.inner.borrow_mut();
            let prev_rt = std::mem::replace(&mut guard.runtime, new_runtime);
            let prev_src = std::mem::replace(&mut guard.sources, new_sources);
            guard.service_plan = (!bundle.is_empty()).then_some(bundle.service_plan);
            (prev_rt, prev_src)
        };

        // Tear down old runtime & sources outside the borrow.
        old_sources.shutdown();
        if let Some(mut rt) = old_runtime {
            rt.teardown();
        }
        self.sync_watchers();
    }

    pub fn shutdown(&self) {
        let (debounce_cell, old_rt, mut old_src) = {
            let mut guard = self.inner.borrow_mut();
            (
                Rc::clone(&guard.debounce_id),
                guard.runtime.take(),
                std::mem::take(&mut guard.sources),
            )
        };
        if let Some(id) = debounce_cell.borrow_mut().take() {
            id.remove();
        }
        old_src.shutdown();
        if let Some(mut rt) = old_rt {
            rt.teardown();
        }
    }

    fn schedule_debounced_reload(&self) {
        let debounce_cell = Rc::clone(&self.inner.borrow().debounce_id);
        if let Some(prev) = debounce_cell.borrow_mut().take() {
            prev.remove();
        }
        let host = self.clone();
        let slot = Rc::clone(&debounce_cell);
        let id = glib::timeout_add_local_once(Duration::from_millis(RELOAD_DEBOUNCE_MS), move || {
            *slot.borrow_mut() = None;
            let custom_cb = host.inner.borrow().on_fs_change.clone();
            if let Some(cb) = custom_cb {
                cb();
            } else {
                host.reload_now();
            }
        });
        *debounce_cell.borrow_mut() = Some(id);
    }

    fn sync_watchers(&self) {
        let (comp_dirs, widget_dirs, extra_dirs, already_watched) = {
            let guard = self.inner.borrow();
            (
                guard.component_dirs.clone(),
                guard.widget_dirs.clone(),
                guard.extra_watch_dirs.clone(),
                guard.watched_dirs.clone(),
            )
        };

        let mut desired: Vec<PathBuf> = Vec::new();
        for dir in comp_dirs
            .iter()
            .chain(widget_dirs.iter())
            .chain(extra_dirs.iter())
        {
            // Walk up at most 2 ancestors (`widgets` -> `shellie` -> `.config`) so creating
            // `~/.config/shellie/widgets/` while shellie is already running triggers hot-reload.
            let mut probe = Some(dir.as_path());
            for _ in 0..=2 {
                if let Some(p) = probe {
                    if p.is_dir() {
                        let pb = p.to_path_buf();
                        if !desired.contains(&pb) {
                            desired.push(pb);
                        }
                        break;
                    }
                    probe = p.parent();
                } else {
                    break;
                }
            }
        }

        let new_dirs: Vec<PathBuf> = desired
            .into_iter()
            .filter(|d| !already_watched.contains(d))
            .collect();
        if new_dirs.is_empty() {
            return;
        }

        let mut new_monitors = Vec::new();
        let mut added_paths = Vec::new();
        for dir in new_dirs {
            let file = gio::File::for_path(&dir);
            let Ok(monitor) =
                file.monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            else {
                continue;
            };
            let host = self.clone();
            monitor.connect_changed(move |_, changed_file, _, event| {
                let is_relevant = is_xml_or_declarative_dir(changed_file.path().as_deref());
                if is_relevant
                    && matches!(
                        event,
                        FileMonitorEvent::Changed
                            | FileMonitorEvent::ChangesDoneHint
                            | FileMonitorEvent::Created
                            | FileMonitorEvent::Deleted
                            | FileMonitorEvent::MovedIn
                            | FileMonitorEvent::MovedOut
                            | FileMonitorEvent::Renamed
                    )
                {
                    host.schedule_debounced_reload();
                }
            });
            added_paths.push(dir);
            new_monitors.push(monitor);
        }

        let mut guard = self.inner.borrow_mut();
        guard.watched_dirs.extend(added_paths);
        guard._monitors.extend(new_monitors);
    }
}

fn is_xml_or_declarative_dir(path: Option<&Path>) -> bool {
    let Some(p) = path else {
        return false;
    };
    if p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("xml")
                || ext.eq_ignore_ascii_case("css")
                || ext.eq_ignore_ascii_case("json")
                || ext.eq_ignore_ascii_case("glsl")
        })
    {
        return true;
    }
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| matches!(name, "shellie" | "widgets" | "components" | "presets" | "shaders"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn loads_bento_card_and_mini_media_atomically_and_rejects_broken_reload() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("shellie_dsl_loader_{nanos}"));
        let comp_dir = root.join("components");
        let widget_dir = root.join("widgets");
        fs::create_dir_all(&comp_dir).unwrap();
        fs::create_dir_all(&widget_dir).unwrap();

        fs::write(
            comp_dir.join("BentoCard.xml"),
            include_str!("../../docs/archive/v2/examples/widgets/BentoCard.xml"),
        )
        .unwrap();
        fs::write(
            widget_dir.join("mini-media.xml"),
            include_str!("../../docs/archive/v2/examples/widgets/mini-media.xml"),
        )
        .unwrap();

        let bundle = load_bundle_from_dirs(
            std::slice::from_ref(&comp_dir),
            std::slice::from_ref(&widget_dir),
        )
        .expect("valid bundle must load cleanly");
        assert_eq!(bundle.component_count, 1);
        assert_eq!(bundle.widget_files.len(), 1);
        assert_eq!(bundle.expanded_nodes.len(), 1);
        assert!(bundle.service_plan.services.media);
        assert!(!bundle.service_plan.services.bluetooth);

        // Introducing a broken XML file must return Err with file + line/col so atomic reload keeps previous UI.
        fs::write(
            widget_dir.join("broken.xml"),
            "<window name=\"bad\">\n  <label text=\"{{ 1 + }}\" />\n</window>",
        )
        .unwrap();
        let errs = load_bundle_from_dirs(
            std::slice::from_ref(&comp_dir),
            std::slice::from_ref(&widget_dir),
        )
        .unwrap_err();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].file.ends_with("broken.xml"));
        assert_eq!(errs[0].line, 2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn collects_custom_overlay_names_and_links_pause_when_hidden_sources() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!("shellie_custom_ov_{nanos}"));
        let comp_dir = root.join("components");
        let widget_dir = root.join("widgets");
        fs::create_dir_all(&comp_dir).unwrap();
        fs::create_dir_all(&widget_dir).unwrap();

        fs::write(
            widget_dir.join("sysmon.xml"),
            r#"<window name="shellie-sysmon" overlay-group="true" lazy-mount="true" visible="overlay.active == 'sysmon'">
  <source name="sys" exec="echo ok" interval="2s" pause-when-hidden="true" />
  <label text="sysmon" />
</window>"#,
        )
        .unwrap();

        let bundle = load_bundle_from_dirs(
            std::slice::from_ref(&comp_dir),
            std::slice::from_ref(&widget_dir),
        )
        .expect("custom overlay bundle must load");
        assert_eq!(bundle.overlay_names, vec!["sysmon".to_owned()]);
        assert_eq!(bundle.sources.len(), 1);
        assert_eq!(bundle.sources[0].owner_overlay.as_deref(), Some("sysmon"));

        let _ = fs::remove_dir_all(&root);
    }
}

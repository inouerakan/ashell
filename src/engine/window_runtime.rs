use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::gdk;
use gtk4::glib::translate::IntoGlib;

use crate::anim::easing::EasingCurve;
use crate::anim::spring::SpringParams;
use crate::anim::{AnimMotion, AnimTransformSpec, AnimationsConfig, SlideEdge};

use super::expr::{EvalScope, Expr, LocalStateBackend};
use super::state_bus::StateBus;
use super::value::Value;

// ─── 1. Multi-Monitor Output Routing & Hot-Plug Diff ─────────────────────────

/// Resolves which active Wayland connector names a `<window output="...">` should mount on.
/// Supports `"all"` (default), `"primary"`, `"focused"`, or a comma/space-separated list
/// of explicit connector names (e.g. `"DP-1,HDMI-A-1"`).
pub fn resolve_target_outputs(
    output_attr: Option<&str>,
    active_outputs: &[String],
    focused_output: Option<&str>,
) -> Vec<String> {
    if active_outputs.is_empty() {
        return vec![String::new()];
    }

    let raw = output_attr.map(str::trim).unwrap_or("all");
    match raw {
        "" | "all" => active_outputs.to_vec(),
        "primary" => active_outputs.first().cloned().into_iter().collect(),
        "focused" => {
            if let Some(foc) = focused_output.filter(|s| !s.is_empty())
                && active_outputs.iter().any(|o| o == foc)
            {
                return vec![foc.to_owned()];
            }
            active_outputs.first().cloned().into_iter().collect()
        }
        list => {
            let wanted: Vec<&str> = list
                .split([',', ' '])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            let mut matched = Vec::new();
            for o in active_outputs {
                if wanted.contains(&o.as_str()) && !matched.contains(o) {
                    matched.push(o.clone());
                }
            }
            matched
        }
    }
}

/// Computes `(to_add, to_remove)` when reconciling currently mounted outputs against `desired`.
pub fn diff_window_outputs(
    mounted: &BTreeSet<String>,
    desired: &[String],
) -> (Vec<String>, Vec<String>) {
    let desired_set: BTreeSet<&str> = desired.iter().map(String::as_str).collect();
    let to_add: Vec<String> = desired
        .iter()
        .filter(|o| !mounted.contains(o.as_str()))
        .cloned()
        .collect();
    let to_remove: Vec<String> = mounted
        .iter()
        .filter(|o| !desired_set.contains(o.as_str()))
        .cloned()
        .collect();
    (to_add, to_remove)
}

// ─── 2. Per-Monitor Bar Geometry & `bar-auto` Animations ─────────────────────

/// Infers the screen edge occupied by an `exclusive="true"` bar window from its `anchor` attr.
pub fn infer_bar_edge(anchor: Option<&str>) -> Option<&'static str> {
    let tokens: Vec<&str> = anchor?.split_whitespace().collect();
    let has = |k: &str| tokens.contains(&k);
    if has("top") && has("left") && has("right") && !has("bottom") {
        Some("top")
    } else if has("bottom") && has("left") && has("right") && !has("top") {
        Some("bottom")
    } else if has("left") && has("top") && has("bottom") && !has("right") {
        Some("left")
    } else if has("right") && has("top") && has("bottom") && !has("left") {
        Some("right")
    } else {
        None
    }
}

/// Adds `bar_size + bar_gap` exclusively to the margin edge facing `edge`, preserving all
/// other margins untouched.
pub fn compute_follow_bar_margins(
    base: (i32, i32, i32, i32),
    edge: &str,
    bar_size: i32,
    bar_gap: i32,
) -> (i32, i32, i32, i32) {
    let (mt, mb, ml, mr) = base;
    let extra = if bar_size > 0 {
        bar_size + bar_gap.clamp(0, 64)
    } else {
        0
    };
    (
        mt + if edge == "top" { extra } else { 0 },
        mb + if edge == "bottom" { extra } else { 0 },
        ml + if edge == "left" { extra } else { 0 },
        mr + if edge == "right" { extra } else { 0 },
    )
}

/// Builds an `AnimTransformSpec` adapting automatically to the monitor's active `bar.edge`.
pub fn resolve_bar_auto_anim(
    edge: &str,
    is_close: bool,
    anim_cfg: &AnimationsConfig,
) -> AnimTransformSpec {
    if !anim_cfg.enabled {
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
    let spring = if is_close {
        SpringParams::snappy()
    } else {
        SpringParams::bento()
    };
    let mut spec = AnimTransformSpec {
        motion: AnimMotion::Spring(spring),
        from_tx: 0.0,
        from_ty: 0.0,
        from_scale_x: 0.96,
        from_scale_y: 0.96,
        from_opacity: 0.0,
        origin_x: 0.5,
        origin_y: 0.5,
        slide_edge: None,
        ..AnimTransformSpec::default()
    };
    match edge {
        "top" => {
            spec.from_ty = -18.0;
            spec.origin_y = 0.0;
            spec.slide_edge = Some(SlideEdge::Top);
        }
        "bottom" => {
            spec.from_ty = 18.0;
            spec.origin_y = 1.0;
            spec.slide_edge = Some(SlideEdge::Bottom);
        }
        "left" => {
            spec.from_tx = -18.0;
            spec.origin_x = 0.0;
            spec.slide_edge = Some(SlideEdge::Left);
        }
        "right" => {
            spec.from_tx = 18.0;
            spec.origin_x = 1.0;
            spec.slide_edge = Some(SlideEdge::Right);
        }
        _ => {
            spec.from_scale_x = 0.94;
            spec.from_scale_y = 0.94;
        }
    }
    spec
}

// ─── 3. Per-Window Scalar `<state>` Store & Persistence ───────────────────────

#[derive(Debug, Clone)]
pub struct StateDecl {
    pub name: String,
    pub default_expr: String,
    pub persist: bool,
}

struct StateEntry {
    default: Value,
    value: Value,
    persist: bool,
}

type StateListener = Rc<dyn Fn()>;

struct LocalStateInner {
    window_name: String,
    entries: HashMap<String, StateEntry>,
    listeners: HashMap<String, Vec<StateListener>>,
    persist_path: Option<PathBuf>,
}

/// Lightweight scalar-only state store scoped to a single `<window>` instance.
/// Only `bool`, `int`, `float`, and `string` values are stored (never nested arrays/maps).
/// Entries marked `persist="true"` save to `~/.local/state/shellie/ui-state.json` keyed
/// `<window_name>:<state_name>`; ephemeral entries reset when the overlay unmounts.
#[derive(Clone)]
pub struct LocalStateStore {
    inner: Rc<RefCell<LocalStateInner>>,
}

pub fn default_ui_state_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("shellie/ui-state.json"))
}

fn coerce_scalar(val: Value) -> Value {
    match val {
        Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::String(_) => val,
        Value::Null => Value::String(String::new()),
        other => Value::String(other.to_display_string()),
    }
}

fn load_persisted_map(path: &Path) -> BTreeMap<String, serde_json::Value> {
    let Ok(raw) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn json_to_scalar(v: &serde_json::Value) -> Option<Value> {
    match v {
        serde_json::Value::Bool(b) => Some(Value::Bool(*b)),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(Value::Int(i))
            } else {
                n.as_f64().map(Value::Float)
            }
        }
        serde_json::Value::String(s) => Some(Value::String(s.clone())),
        _ => None,
    }
}

fn scalar_to_json(v: &Value) -> serde_json::Value {
    match v {
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Int(i) => serde_json::json!(*i),
        Value::Float(f) => serde_json::json!(*f),
        Value::String(s) => serde_json::Value::String(s.clone()),
        other => serde_json::Value::String(other.to_display_string()),
    }
}

impl LocalStateStore {
    pub fn new(
        window_name: &str,
        decls: &[StateDecl],
        bus: &StateBus,
        persist_path: Option<PathBuf>,
    ) -> Self {
        let persisted = persist_path
            .as_deref()
            .map(load_persisted_map)
            .unwrap_or_default();

        let mut entries = HashMap::new();
        let empty_scope = EvalScope::empty();
        for decl in decls {
            let default_val = Expr::parse(decl.default_expr.trim())
                .ok()
                .and_then(|e| e.eval(bus, &empty_scope).ok())
                .map(coerce_scalar)
                .unwrap_or_else(|| Value::String(String::new()));
            let storage_key = format!("{window_name}:{}", decl.name);
            let value = if decl.persist {
                persisted
                    .get(&storage_key)
                    .and_then(json_to_scalar)
                    .unwrap_or_else(|| default_val.clone())
            } else {
                default_val.clone()
            };
            entries.insert(
                decl.name.clone(),
                StateEntry {
                    default: default_val,
                    value,
                    persist: decl.persist,
                },
            );
        }

        Self {
            inner: Rc::new(RefCell::new(LocalStateInner {
                window_name: window_name.to_owned(),
                entries,
                listeners: HashMap::new(),
                persist_path,
            })),
        }
    }

    pub fn subscribe(&self, name: &str, cb: impl Fn() + 'static) {
        self.inner
            .borrow_mut()
            .listeners
            .entry(name.to_owned())
            .or_default()
            .push(Rc::new(cb));
    }

    pub fn clear_listeners(&self) {
        let listeners = std::mem::take(&mut self.inner.borrow_mut().listeners);
        drop(listeners);
    }

    pub fn reset_ephemeral(&self) {
        let cbs: Vec<StateListener> = {
            let mut g = self.inner.borrow_mut();
            let mut changed = Vec::new();
            for (name, entry) in &mut g.entries {
                if !entry.persist && entry.value != entry.default {
                    entry.value = entry.default.clone();
                    changed.push(name.clone());
                }
            }
            let mut list = Vec::new();
            for name in changed {
                if let Some(ls) = g.listeners.get(&name) {
                    list.extend(ls.iter().cloned());
                }
            }
            list
        };
        for cb in cbs {
            cb();
        }
    }

    fn save_persisted_entry(&self, name: &str, value: &Value) {
        let (path, storage_key) = {
            let g = self.inner.borrow();
            let Some(ref p) = g.persist_path else {
                return;
            };
            (p.clone(), format!("{}:{name}", g.window_name))
        };
        let mut map = load_persisted_map(&path);
        map.insert(storage_key, scalar_to_json(value));
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&map) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(&tmp, &path);
            }
        }
    }
}

impl LocalStateBackend for LocalStateStore {
    fn get(&self, name: &str) -> Value {
        self.inner
            .borrow()
            .entries
            .get(name)
            .map(|e| e.value.clone())
            .unwrap_or(Value::Null)
    }

    fn set(&self, name: &str, value: Value) -> Result<(), String> {
        let scalar = coerce_scalar(value);
        let (persist_now, cbs): (Option<Value>, Vec<StateListener>) = {
            let mut g = self.inner.borrow_mut();
            let entry = g
                .entries
                .entry(name.to_owned())
                .or_insert_with(|| StateEntry {
                    default: Value::String(String::new()),
                    value: Value::String(String::new()),
                    persist: false,
                });
            if entry.value == scalar {
                return Ok(());
            }
            entry.value = scalar.clone();
            let persist_now = entry.persist.then_some(scalar);
            let cbs = g.listeners.get(name).cloned().unwrap_or_default();
            (persist_now, cbs)
        };
        if let Some(val) = persist_now {
            self.save_persisted_entry(name, &val);
        }
        for cb in cbs {
            cb();
        }
        Ok(())
    }

    fn toggle(&self, name: &str) -> Result<(), String> {
        let next = !self.get(name).is_truthy();
        self.set(name, Value::Bool(next))
    }
}

// ─── 4. XML `<bind key="..." action="...">` Parser ───────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedKeyBind {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_mod: bool,
    pub key_name: String,
    pub gdk_key: u32,
}

impl ParsedKeyBind {
    /// Navigation and modifier combos run in `Capture` phase so `<entry>` does not swallow
    /// `Up`/`Down`/`Return`/`Tab` inside launcher/lists, while plain `Escape` runs in `Bubble`
    /// phase so `<entry on:escape="...">` can cancel password prompts before closing the panel.
    pub fn use_capture_phase(&self) -> bool {
        self.ctrl || self.alt || self.super_mod || self.key_name != "Escape"
    }

    pub fn matches(&self, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        let has_ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let has_alt = mods.contains(gdk::ModifierType::ALT_MASK);
        let has_shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let has_super = mods.contains(gdk::ModifierType::SUPER_MASK);
        if has_ctrl != self.ctrl || has_alt != self.alt || has_super != self.super_mod {
            return false;
        }
        // Ignore Shift mismatch when user bound a shifted punctuation/uppercase key or Tab alias.
        let key_u = key.into_glib();
        if self.key_name == "Tab" && key == gdk::Key::ISO_Left_Tab && self.shift {
            return true;
        }
        if has_shift != self.shift && !self.key_name.chars().any(|c| c.is_ascii_uppercase() && self.key_name.len() == 1) {
            return false;
        }
        key_u == self.gdk_key
            || key
                .name()
                .is_some_and(|n| n.eq_ignore_ascii_case(&self.key_name))
    }
}

pub fn parse_key_binding(raw: &str) -> Result<ParsedKeyBind, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("key binding tidak boleh kosong".to_owned());
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut super_mod = false;

    let parts: Vec<&str> = trimmed.split('+').map(str::trim).collect();
    if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
        return Err(format!("format <bind key=\"{raw}\"> tidak valid"));
    }

    let key_raw = parts[parts.len() - 1];
    for m in &parts[..parts.len() - 1] {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" | "mod1" => alt = true,
            "shift" => shift = true,
            "super" | "mod4" | "meta" => super_mod = true,
            other => return Err(format!("modifier tidak dikenal '{other}' pada '{raw}'")),
        }
    }

    let canonical = match key_raw.to_ascii_lowercase().as_str() {
        "escape" | "esc" => "Escape",
        "return" | "enter" => "Return",
        "tab" => "Tab",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "backspace" => "BackSpace",
        "delete" | "del" => "Delete",
        "space" => "space",
        "home" => "Home",
        "end" => "End",
        "pageup" | "page_up" => "Page_Up",
        "pagedown" | "page_down" => "Page_Down",
        _ => key_raw,
    };

    let gdk_key = gdk::Key::from_name(canonical)
        .map(|k| k.into_glib())
        .ok_or_else(|| format!("nama tombol tidak dikenal '{key_raw}' pada '{raw}'"))?;

    Ok(ParsedKeyBind {
        ctrl,
        alt,
        shift,
        super_mod,
        key_name: canonical.to_owned(),
        gdk_key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn resolves_output_modes_and_hotplug_diff() {
        let active = vec!["eDP-1".to_owned(), "DP-1".to_owned(), "HDMI-A-1".to_owned()];

        assert_eq!(resolve_target_outputs(None, &active, None), active);
        assert_eq!(resolve_target_outputs(Some("all"), &active, None), active);
        assert_eq!(
            resolve_target_outputs(Some("primary"), &active, Some("DP-1")),
            vec!["eDP-1"]
        );
        assert_eq!(
            resolve_target_outputs(Some("focused"), &active, Some("DP-1")),
            vec!["DP-1"]
        );
        assert_eq!(
            resolve_target_outputs(Some("focused"), &active, Some("MISSING")),
            vec!["eDP-1"]
        );
        assert_eq!(
            resolve_target_outputs(Some("DP-1, HDMI-A-1"), &active, None),
            vec!["DP-1", "HDMI-A-1"]
        );
        assert!(resolve_target_outputs(Some("DP-9"), &active, None).is_empty());

        let mounted: BTreeSet<String> = ["eDP-1", "DP-1"].into_iter().map(str::to_owned).collect();
        let desired = vec!["eDP-1".to_owned(), "HDMI-A-1".to_owned()];
        let (to_add, to_remove) = diff_window_outputs(&mounted, &desired);
        assert_eq!(to_add, vec!["HDMI-A-1"]);
        assert_eq!(to_remove, vec!["DP-1"]);
    }

    #[test]
    fn calculates_follow_bar_margins_and_bar_auto_animations() {
        let base = (4, 6, 10, 12);
        assert_eq!(compute_follow_bar_margins(base, "top", 38, 8), (50, 6, 10, 12));
        assert_eq!(
            compute_follow_bar_margins(base, "bottom", 40, 10),
            (4, 56, 10, 12)
        );
        assert_eq!(
            compute_follow_bar_margins(base, "left", 52, 8),
            (4, 6, 70, 12)
        );
        assert_eq!(
            compute_follow_bar_margins(base, "right", 52, 8),
            (4, 6, 10, 72)
        );
        assert_eq!(compute_follow_bar_margins(base, "none", 0, 8), base);

        let cfg = AnimationsConfig::default();
        assert_eq!(resolve_bar_auto_anim("top", false, &cfg).slide_edge, Some(SlideEdge::Top));
        assert_eq!(resolve_bar_auto_anim("bottom", false, &cfg).from_ty, 18.0);
        assert_eq!(resolve_bar_auto_anim("left", false, &cfg).from_tx, -18.0);
        assert_eq!(resolve_bar_auto_anim("right", false, &cfg).from_tx, 18.0);
        assert!(resolve_bar_auto_anim("none", false, &cfg).slide_edge.is_none());
    }

    #[test]
    fn local_state_scopes_per_window_resets_ephemeral_and_persists_marked_keys() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = env::temp_dir().join(format!("shellie_ui_state_{nanos}.json"));
        let bus = StateBus::new();

        let decls = vec![
            StateDecl {
                name: "confirm_action".to_owned(),
                default_expr: "''".to_owned(),
                persist: false,
            },
            StateDecl {
                name: "show_hidden".to_owned(),
                default_expr: "false".to_owned(),
                persist: true,
            },
        ];

        let st_a = LocalStateStore::new("win-a", &decls, &bus, Some(path.clone()));
        let st_b = LocalStateStore::new("win-b", &decls, &bus, Some(path.clone()));

        let hits = Rc::new(Cell::new(0usize));
        let h_cb = Rc::clone(&hits);
        st_a.subscribe("confirm_action", move || h_cb.set(h_cb.get() + 1));

        let scope_a = EvalScope::empty().with_local_state(Rc::new(st_a.clone()));
        let scope_b = EvalScope::empty().with_local_state(Rc::new(st_b.clone()));

        Expr::parse("state.set('confirm_action', 'reboot')")
            .unwrap()
            .exec(&bus, &scope_a)
            .unwrap();
        Expr::parse("state.toggle('show_hidden')")
            .unwrap()
            .exec(&bus, &scope_a)
            .unwrap();

        assert_eq!(st_a.get("confirm_action"), Value::from("reboot"));
        assert_eq!(
            Expr::parse("state.confirm_action")
                .unwrap()
                .eval(&bus, &scope_b)
                .unwrap(),
            Value::from("")
        );
        assert_eq!(st_a.get("show_hidden"), Value::Bool(true));
        assert_eq!(hits.get(), 1);
        // Must NEVER pollute global StateBus!
        assert_eq!(bus.get("state.confirm_action"), Value::Null);

        st_a.reset_ephemeral();
        assert_eq!(st_a.get("confirm_action"), Value::from(""));
        assert_eq!(st_a.get("show_hidden"), Value::Bool(true));

        // Reloading win-a must restore `show_hidden == true` from ui-state.json.
        let reloaded = LocalStateStore::new("win-a", &decls, &bus, Some(path.clone()));
        assert_eq!(reloaded.get("show_hidden"), Value::Bool(true));
        assert_eq!(reloaded.get("confirm_action"), Value::from(""));

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn parses_key_bindings_with_modifiers_and_navigation_aliases() {
        let esc = parse_key_binding("Escape").unwrap();
        assert!(!esc.use_capture_phase());
        assert!(esc.matches(gdk::Key::Escape, gdk::ModifierType::empty()));
        assert!(!esc.matches(gdk::Key::Escape, gdk::ModifierType::CONTROL_MASK));

        let ctrl_j = parse_key_binding("Ctrl+j").unwrap();
        assert!(ctrl_j.ctrl && !ctrl_j.alt && !ctrl_j.shift && !ctrl_j.super_mod);
        assert!(ctrl_j.use_capture_phase());
        assert!(ctrl_j.matches(gdk::Key::j, gdk::ModifierType::CONTROL_MASK));

        let enter = parse_key_binding("Enter").unwrap();
        assert_eq!(enter.key_name, "Return");
        let sup_space = parse_key_binding("Super+Space").unwrap();
        assert!(sup_space.super_mod && sup_space.key_name == "space");

        assert!(parse_key_binding("").is_err());
        assert!(parse_key_binding("Hyper+x").is_err());
        assert!(parse_key_binding("Ctrl+").is_err());
    }
}

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Identifier for built-in top-slide overlay dropdowns managed by [`OverlayCoordinator`].
/// Custom user overlays discovered from `<window visible="overlay.active == '<name>'">`
/// are also supported dynamically via [`OverlayCoordinator::toggle_name`] and related APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverlayId {
    Wallpaper,
    Wifi,
    Clipboard,
    Screenshot,
    ControlCenter,
    Bluetooth,
    Session,
    Launcher,
    Notifications,
}

impl OverlayId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wallpaper => "wallpaper",
            Self::Wifi => "wifi",
            Self::Clipboard => "clipboard",
            Self::Screenshot => "screenshot",
            Self::ControlCenter => "control-center",
            Self::Bluetooth => "bluetooth",
            Self::Session => "session",
            Self::Launcher => "launcher",
            Self::Notifications => "notifications",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "wallpaper" => Some(Self::Wallpaper),
            "wifi" => Some(Self::Wifi),
            "clipboard" => Some(Self::Clipboard),
            "screenshot" => Some(Self::Screenshot),
            "control-center" | "control_center" => Some(Self::ControlCenter),
            "bluetooth" => Some(Self::Bluetooth),
            "session" => Some(Self::Session),
            "launcher" => Some(Self::Launcher),
            "notifications" => Some(Self::Notifications),
            _ => None,
        }
    }
}

/// Validates and normalizes an overlay identifier (`[a-z0-9_-]+`, case-insensitive).
/// Maps the legacy alias `control_center` to `control-center`.
pub fn normalize_overlay_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return None;
    }
    if lower == "control_center" {
        Some("control-center".to_owned())
    } else {
        Some(lower)
    }
}

type OpenFn = Rc<dyn Fn(i32)>;
type CloseFn = Rc<dyn Fn()>;
type ChangeFn = Rc<dyn Fn(Option<&str>)>;

struct OverlayEntry {
    open: OpenFn,
    close: CloseFn,
    is_custom: bool,
}

#[derive(Default)]
struct CoordinatorInner {
    active: Option<String>,
    overlays: HashMap<String, OverlayEntry>,
    disabled: HashSet<String>,
    listeners: Vec<ChangeFn>,
}

/// Ensures only one top-slide overlay dropdown can be open at a time on the GTK4 main thread.
/// Uses `Rc<RefCell<_>>` (no `Arc<Mutex<_>>`) and drops borrows before invoking callbacks.
#[derive(Clone, Default)]
pub struct OverlayCoordinator {
    inner: Rc<RefCell<CoordinatorInner>>,
}

impl OverlayCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &self,
        id: OverlayId,
        open: impl Fn(i32) + 'static,
        close: impl Fn() + 'static,
    ) {
        self.inner.borrow_mut().overlays.insert(
            id.as_str().to_owned(),
            OverlayEntry {
                open: Rc::new(open),
                close: Rc::new(close),
                is_custom: false,
            },
        );
    }

    /// Syncs dynamically discovered overlay names from loaded XML windows, preserving all built-ins
    /// and removing stale custom overlays (closing the active one cleanly if it was removed).
    pub fn sync_custom_overlays(&self, names: &[String]) {
        let wanted: HashSet<String> = names
            .iter()
            .filter_map(|n| normalize_overlay_name(n))
            .collect();

        let (removed_active, listeners) = {
            let mut inner = self.inner.borrow_mut();
            for name in &wanted {
                inner
                    .overlays
                    .entry(name.clone())
                    .or_insert_with(|| OverlayEntry {
                        open: Rc::new(|_| {}),
                        close: Rc::new(|| {}),
                        is_custom: true,
                    });
            }
            inner
                .overlays
                .retain(|k, entry| !entry.is_custom || wanted.contains(k));
            let active_removed = inner
                .active
                .as_ref()
                .is_some_and(|act| !inner.overlays.contains_key(act));
            if active_removed {
                inner.active = None;
                (true, inner.listeners.clone())
            } else {
                (false, Vec::new())
            }
        };

        if removed_active {
            for cb in listeners {
                cb(None);
            }
        }
    }

    pub fn known_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.inner.borrow().overlays.keys().cloned().collect();
        names.sort_unstable();
        names
    }

    #[cfg(test)]
    pub fn toggle(&self, id: OverlayId, bar_height: i32) {
        self.toggle_name(id.as_str(), bar_height);
    }

    /// Toggles a registered built-in or custom overlay by name. Returns `false` if unregistered.
    pub fn toggle_name(&self, name: &str, bar_height: i32) -> bool {
        let Some(norm) = normalize_overlay_name(name) else {
            return false;
        };
        let (exists, is_active) = {
            let inner = self.inner.borrow();
            (
                inner.overlays.contains_key(&norm),
                inner.active.as_deref() == Some(norm.as_str()),
            )
        };
        if !exists {
            return false;
        }
        if is_active {
            self.close_name(&norm);
        } else {
            self.open_name(&norm, bar_height);
        }
        true
    }

    #[allow(dead_code)]
    pub fn set_disabled(&self, id: OverlayId, disabled: bool) {
        let key = id.as_str().to_owned();
        let close_if_active = {
            let mut inner = self.inner.borrow_mut();
            if disabled {
                inner.disabled.insert(key.clone());
                inner.active.as_deref() == Some(key.as_str())
            } else {
                inner.disabled.remove(&key);
                false
            }
        };
        if close_if_active {
            self.close_name(&key);
        }
    }

    #[allow(dead_code)]
    pub fn open(&self, id: OverlayId, bar_height: i32) {
        self.open_name(id.as_str(), bar_height);
    }

    /// Opens a registered built-in or custom overlay by name. Returns `false` if unregistered.
    pub fn open_name(&self, name: &str, bar_height: i32) -> bool {
        let Some(norm) = normalize_overlay_name(name) else {
            return false;
        };
        let (exists, to_close, to_open, next_active, listeners) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.overlays.contains_key(&norm) {
                return false;
            }
            if inner.active.as_deref() == Some(norm.as_str()) || inner.disabled.contains(&norm) {
                return true;
            }
            let prev = inner
                .active
                .as_ref()
                .and_then(|prev_id| inner.overlays.get(prev_id).map(|e| Rc::clone(&e.close)));
            let next = inner.overlays.get(&norm).map(|e| Rc::clone(&e.open));
            let next_active = next.as_ref().map(|_| norm.clone());
            inner.active = next_active.clone();
            (true, prev, next, next_active, inner.listeners.clone())
        };

        for cb in listeners {
            cb(next_active.as_deref());
        }
        if let Some(close_fn) = to_close {
            close_fn();
        }
        if let Some(open_fn) = to_open {
            open_fn(bar_height);
        }
        exists
    }

    #[allow(dead_code)]
    pub fn close(&self, id: OverlayId) {
        self.close_name(id.as_str());
    }

    pub fn close_name(&self, name: &str) {
        let Some(norm) = normalize_overlay_name(name) else {
            return;
        };
        let (to_close, listeners) = {
            let mut inner = self.inner.borrow_mut();
            if inner.active.as_deref() != Some(norm.as_str()) {
                return;
            }
            inner.active = None;
            (
                inner.overlays.get(&norm).map(|e| Rc::clone(&e.close)),
                inner.listeners.clone(),
            )
        };

        for cb in listeners {
            cb(None);
        }
        if let Some(close_fn) = to_close {
            close_fn();
        }
    }

    /// Closes whichever overlay is currently open, if any.
    pub fn close_active(&self) {
        let active = self.inner.borrow().active.clone();
        if let Some(name) = active {
            self.close_name(&name);
        }
    }

    /// Subscribes to active-overlay changes (e.g. to publish `overlay.active` to `StateBus`).
    pub fn add_change_listener(&self, cb: impl Fn(Option<&str>) + 'static) {
        self.inner.borrow_mut().listeners.push(Rc::new(cb));
    }

    /// Synchronizes coordinator state when an overlay dismisses itself
    /// (for example via Escape, close button, or clicking the backdrop).
    #[allow(dead_code)]
    pub fn notify_closed(&self, id: OverlayId) {
        self.notify_closed_name(id.as_str());
    }

    #[allow(dead_code)]
    pub fn notify_closed_name(&self, name: &str) {
        let Some(norm) = normalize_overlay_name(name) else {
            return;
        };
        let listeners = {
            let mut inner = self.inner.borrow_mut();
            if inner.active.as_deref() == Some(norm.as_str()) {
                inner.active = None;
                inner.listeners.clone()
            } else {
                return;
            }
        };
        for cb in listeners {
            cb(None);
        }
    }

    #[cfg(test)]
    pub fn active_name(&self) -> Option<String> {
        self.inner.borrow().active.clone()
    }

    #[cfg(test)]
    pub fn active(&self) -> Option<OverlayId> {
        self.inner
            .borrow()
            .active
            .as_deref()
            .and_then(OverlayId::from_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn enforces_single_active_overlay_and_handles_reentrant_notify() {
        let coord = OverlayCoordinator::new();
        let wp_open = Rc::new(Cell::new(false));
        let sec_open = Rc::new(Cell::new(false));
        let events: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));

        {
            let wp_open_o = Rc::clone(&wp_open);
            let wp_open_c = Rc::clone(&wp_open);
            let ev_o = Rc::clone(&events);
            let ev_c = Rc::clone(&events);
            let coord_c = coord.clone();
            coord.register(
                OverlayId::Wallpaper,
                move |_| {
                    wp_open_o.set(true);
                    ev_o.borrow_mut().push("wp:open");
                },
                move || {
                    wp_open_c.set(false);
                    ev_c.borrow_mut().push("wp:close");
                    coord_c.notify_closed(OverlayId::Wallpaper);
                },
            );
        }

        {
            let sec_open_o = Rc::clone(&sec_open);
            let sec_open_c = Rc::clone(&sec_open);
            let ev_o = Rc::clone(&events);
            let ev_c = Rc::clone(&events);
            let coord_c = coord.clone();
            coord.register(
                OverlayId::Wifi,
                move |_| {
                    sec_open_o.set(true);
                    ev_o.borrow_mut().push("wifi:open");
                },
                move || {
                    sec_open_c.set(false);
                    ev_c.borrow_mut().push("wifi:close");
                    coord_c.notify_closed(OverlayId::Wifi);
                },
            );
        }

        coord.toggle(OverlayId::Wallpaper, 40);
        assert_eq!(coord.active(), Some(OverlayId::Wallpaper));
        assert!(wp_open.get());

        // Opening Wifi must close Wallpaper first without clearing Wifi's active state.
        coord.toggle(OverlayId::Wifi, 40);
        assert_eq!(coord.active(), Some(OverlayId::Wifi));
        assert!(!wp_open.get());
        assert!(sec_open.get());

        // Self-dismissing Wallpaper after Wifi is active must not clobber Wifi.
        coord.notify_closed(OverlayId::Wallpaper);
        assert_eq!(coord.active(), Some(OverlayId::Wifi));

        // Toggling Wifi closes it cleanly.
        coord.toggle(OverlayId::Wifi, 40);
        assert_eq!(coord.active(), None);
        assert!(!sec_open.get());

        assert_eq!(
            *events.borrow(),
            vec!["wp:open", "wp:close", "wifi:open", "wifi:close"]
        );
    }

    #[test]
    fn supports_custom_overlay_names_and_rejects_invalid_identifiers() {
        let coord = OverlayCoordinator::new();
        let wifi_closed = Rc::new(Cell::new(false));
        let wc = Rc::clone(&wifi_closed);
        coord.register(
            OverlayId::Wifi,
            |_| {},
            move || wc.set(true),
        );

        let seen: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let seen_cb = Rc::clone(&seen);
        coord.add_change_listener(move |active| {
            seen_cb.borrow_mut().push(active.unwrap_or("").to_owned());
        });

        assert_eq!(normalize_overlay_name(""), None);
        assert_eq!(normalize_overlay_name("   "), None);
        assert_eq!(normalize_overlay_name("bad name!"), None);
        assert_eq!(normalize_overlay_name("a/b"), None);
        assert_eq!(normalize_overlay_name("control_center"), Some("control-center".to_owned()));
        assert_eq!(normalize_overlay_name("SysMon_1"), Some("sysmon_1".to_owned()));

        assert!(!coord.toggle_name("sysmon", 38));
        assert!(!coord.open_name("", 38));

        coord.sync_custom_overlays(&["sysmon".to_owned(), "bad name!".to_owned()]);
        assert!(coord.open_name("wifi", 38));
        assert!(coord.toggle_name("sysmon", 38));
        assert!(wifi_closed.get());
        assert_eq!(coord.active_name().as_deref(), Some("sysmon"));

        // Removing a custom overlay while active closes it and preserves built-ins.
        coord.sync_custom_overlays(&[]);
        assert_eq!(coord.active_name(), None);
        assert!(!coord.toggle_name("sysmon", 38));
        assert!(coord.toggle_name("wifi", 38));
        assert_eq!(seen.borrow().as_slice(), &["wifi", "sysmon", "", "wifi"]);
    }
}

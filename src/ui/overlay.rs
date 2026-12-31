use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Identifier for top-slide overlay dropdowns managed by [`OverlayCoordinator`].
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

type OpenFn = Rc<dyn Fn(i32)>;
type CloseFn = Rc<dyn Fn()>;
type ChangeFn = Rc<dyn Fn(Option<OverlayId>)>;

struct OverlayEntry {
    open: OpenFn,
    close: CloseFn,
}

#[derive(Default)]
struct CoordinatorInner {
    active: Option<OverlayId>,
    overlays: HashMap<OverlayId, OverlayEntry>,
    disabled: std::collections::HashSet<OverlayId>,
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
            id,
            OverlayEntry {
                open: Rc::new(open),
                close: Rc::new(close),
            },
        );
    }

    pub fn toggle(&self, id: OverlayId, bar_height: i32) {
        let is_active = self.inner.borrow().active == Some(id);
        if is_active {
            self.close(id);
        } else {
            self.open(id, bar_height);
        }
    }

    #[allow(dead_code)]
    pub fn set_disabled(&self, id: OverlayId, disabled: bool) {
        let close_if_active = {
            let mut inner = self.inner.borrow_mut();
            if disabled {
                inner.disabled.insert(id);
                inner.active == Some(id)
            } else {
                inner.disabled.remove(&id);
                false
            }
        };
        if close_if_active {
            self.close(id);
        }
    }

    pub fn open(&self, id: OverlayId, bar_height: i32) {
        let (to_close, to_open, next_active, listeners) = {
            let mut inner = self.inner.borrow_mut();
            if inner.active == Some(id) || inner.disabled.contains(&id) {
                return;
            }
            let prev = inner
                .active
                .and_then(|prev_id| inner.overlays.get(&prev_id).map(|e| Rc::clone(&e.close)));
            let next = inner.overlays.get(&id).map(|e| Rc::clone(&e.open));
            let next_active = next.as_ref().map(|_| id);
            inner.active = next_active;
            (prev, next, next_active, inner.listeners.clone())
        };

        for cb in listeners {
            cb(next_active);
        }
        if let Some(close_fn) = to_close {
            close_fn();
        }
        if let Some(open_fn) = to_open {
            open_fn(bar_height);
        }
    }

    pub fn close(&self, id: OverlayId) {
        let (to_close, listeners) = {
            let mut inner = self.inner.borrow_mut();
            if inner.active != Some(id) {
                return;
            }
            inner.active = None;
            (
                inner.overlays.get(&id).map(|e| Rc::clone(&e.close)),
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
        let active = self.inner.borrow().active;
        if let Some(id) = active {
            self.close(id);
        }
    }

    /// Subscribes to active-overlay changes (e.g. to publish `overlay.active` to `StateBus`).
    pub fn add_change_listener(&self, cb: impl Fn(Option<OverlayId>) + 'static) {
        self.inner.borrow_mut().listeners.push(Rc::new(cb));
    }

    /// Synchronizes coordinator state when an overlay dismisses itself
    /// (for example via Escape, close button, or clicking the backdrop).
    #[allow(dead_code)]
    pub fn notify_closed(&self, id: OverlayId) {
        let listeners = {
            let mut inner = self.inner.borrow_mut();
            if inner.active == Some(id) {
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
    pub fn active(&self) -> Option<OverlayId> {
        self.inner.borrow().active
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
}

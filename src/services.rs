use std::collections::{BTreeSet, HashMap};

use crate::config::{Config, PresetMode};
use crate::engine::lazy::ServicePlan;
use crate::preset::ReplacedComponents;

/// Optional background backends managed lazily by [`ServiceManager`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ServiceKind {
    Wifi,
    Bluetooth,
    Audio,
    Brightness,
    Power,
    Media,
    Clipboard,
    Notifications,
    Tray,
    Wallpaper,
}

impl ServiceKind {
    #[cfg(test)]
    pub const ALL: [Self; 10] = [
        Self::Wifi,
        Self::Bluetooth,
        Self::Audio,
        Self::Brightness,
        Self::Power,
        Self::Media,
        Self::Clipboard,
        Self::Notifications,
        Self::Tray,
        Self::Wallpaper,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wifi => "wifi",
            Self::Bluetooth => "bluetooth",
            Self::Audio => "audio",
            Self::Brightness => "brightness",
            Self::Power => "power",
            Self::Media => "media",
            Self::Clipboard => "clipboard",
            Self::Notifications => "notifications",
            Self::Tray => "tray",
            Self::Wallpaper => "wallpaper",
        }
    }
}

/// Set of [`ServiceKind`] backends required by the active preset and native UI components.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceMask {
    kinds: BTreeSet<ServiceKind>,
}

impl ServiceMask {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, kind: ServiceKind) {
        self.kinds.insert(kind);
    }

    #[cfg(test)]
    pub fn contains(&self, kind: ServiceKind) -> bool {
        self.kinds.contains(&kind)
    }

    pub fn iter(&self) -> impl Iterator<Item = ServiceKind> + '_ {
        self.kinds.iter().copied()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.kinds.len()
    }

    pub fn from_plan(plan: &ServicePlan) -> Self {
        let mut mask = Self::empty();
        let s = &plan.services;
        if s.wifi {
            mask.insert(ServiceKind::Wifi);
        }
        if s.bluetooth {
            mask.insert(ServiceKind::Bluetooth);
        }
        if s.audio {
            mask.insert(ServiceKind::Audio);
        }
        if s.brightness {
            mask.insert(ServiceKind::Brightness);
        }
        if s.power {
            mask.insert(ServiceKind::Power);
        }
        if s.media {
            mask.insert(ServiceKind::Media);
        }
        if s.clipboard {
            mask.insert(ServiceKind::Clipboard);
        }
        if s.notifications {
            mask.insert(ServiceKind::Notifications);
        }
        if s.tray {
            mask.insert(ServiceKind::Tray);
        }
        if s.wallpaper {
            mask.insert(ServiceKind::Wallpaper);
        }
        mask
    }
}

/// Computes which optional backends must be active for the given preset mode, replaced
/// native components, static XML [`ServicePlan`], and user `config.json`.
///
/// - In [`PresetMode::Extend`]: all native backends needed by `StatusBar` / panels stay active
///   (respecting `notifications.enabled` and `tray.visible`), merged with `plan`.
/// - In [`PresetMode::Override`]: **only** backends referenced by `plan` (or explicitly needed
///   by a non-replaced native `StatusBar`) are started at launch. Remaining native panels wake
///   their backend on-demand via [`ServiceManager::ensure_active`].
pub fn resolve_service_mask(
    mode: PresetMode,
    replaced: &ReplacedComponents,
    plan: &ServicePlan,
    cfg: &Config,
) -> ServiceMask {
    let mut mask = ServiceMask::from_plan(plan);

    match mode {
        PresetMode::Extend => {
            if !replaced.wifi {
                mask.insert(ServiceKind::Wifi);
            }
            if !replaced.bluetooth {
                mask.insert(ServiceKind::Bluetooth);
            }
            if !replaced.control_center || !replaced.osd || !replaced.bar {
                mask.insert(ServiceKind::Audio);
            }
            if !replaced.control_center || !replaced.osd {
                mask.insert(ServiceKind::Brightness);
            }
            if !replaced.control_center || !replaced.bar {
                mask.insert(ServiceKind::Power);
            }
            if !replaced.control_center {
                mask.insert(ServiceKind::Media);
            }
            if !replaced.clipboard {
                mask.insert(ServiceKind::Clipboard);
            }
            if !replaced.wallpaper {
                mask.insert(ServiceKind::Wallpaper);
            }
            if cfg.panels.notifications.enabled && (!replaced.notifications || !replaced.toasts) {
                mask.insert(ServiceKind::Notifications);
            }
            if cfg.bar.modules.tray.visible && !replaced.bar {
                mask.insert(ServiceKind::Tray);
            }
        }
        PresetMode::Override => {
            // In pure declarative mode, native bar widgets still need their backends only
            // if the preset did NOT replace `bar`.
            if !replaced.bar {
                let qs = &cfg.bar.modules.quick_settings;
                let has = |name: &str| {
                    cfg.bar.layout.left.iter().any(|s| s == name)
                        || cfg.bar.layout.center.iter().any(|s| s == name)
                        || cfg.bar.layout.right.iter().any(|s| s == name)
                };
                if qs.show_wifi || has("wifi") {
                    mask.insert(ServiceKind::Wifi);
                }
                if qs.show_bluetooth || has("bluetooth") {
                    mask.insert(ServiceKind::Bluetooth);
                }
                if qs.show_audio || has("audio") || has("quick_settings") {
                    mask.insert(ServiceKind::Audio);
                }
                if qs.show_battery || has("battery") {
                    mask.insert(ServiceKind::Power);
                }
                if cfg.bar.modules.tray.visible && has("tray") {
                    mask.insert(ServiceKind::Tray);
                }
                if cfg.panels.notifications.enabled && has("notifications") {
                    mask.insert(ServiceKind::Notifications);
                }
            }
        }
    }

    mask
}

type StarterFn = Box<dyn FnMut()>;

/// Lazily spawns optional backend services once on demand and tracks active lifecycle
/// without ever restarting already-running services during preset hot-reloads.
#[derive(Default)]
pub struct ServiceManager {
    starters: HashMap<ServiceKind, StarterFn>,
    active: BTreeSet<ServiceKind>,
}

impl ServiceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, kind: ServiceKind, starter: impl FnMut() + 'static) {
        self.starters.insert(kind, Box::new(starter));
    }

    /// Starts `kind` if it is registered and not yet running. Returns `true` when newly started.
    pub fn ensure_active(&mut self, kind: ServiceKind) -> bool {
        if self.active.contains(&kind) {
            return false;
        }
        let Some(starter) = self.starters.get_mut(&kind) else {
            return false;
        };
        self.active.insert(kind);
        starter();
        true
    }

    /// Ensures every service included in `mask` is running, returning the newly started kinds.
    pub fn ensure_mask(&mut self, mask: &ServiceMask) -> Vec<ServiceKind> {
        let mut started = Vec::new();
        for kind in mask.iter() {
            if self.ensure_active(kind) {
                started.push(kind);
            }
        }
        started
    }

    #[cfg(test)]
    pub fn is_active(&self, kind: ServiceKind) -> bool {
        self.active.contains(&kind)
    }

    #[cfg(test)]
    pub fn active_count(&self) -> usize {
        self.active.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn override_mode_starts_only_planned_services_and_wakes_on_demand() {
        let log: Rc<RefCell<Vec<ServiceKind>>> = Rc::new(RefCell::new(Vec::new()));
        let mut mgr = ServiceManager::new();
        for kind in ServiceKind::ALL {
            let l = Rc::clone(&log);
            mgr.register(kind, move || l.borrow_mut().push(kind));
        }

        let mut plan = ServicePlan::default();
        plan.services.audio = true;
        plan.services.tray = true;
        let replaced = ReplacedComponents {
            bar: true,
            ..ReplacedComponents::default()
        };
        let cfg = Config::default();

        let mask = resolve_service_mask(PresetMode::Override, &replaced, &plan, &cfg);
        assert_eq!(mask.len(), 2);
        assert!(mask.contains(ServiceKind::Audio));
        assert!(mask.contains(ServiceKind::Tray));
        assert!(!mask.contains(ServiceKind::Wifi));
        assert!(!mask.contains(ServiceKind::Bluetooth));
        assert!(!mask.contains(ServiceKind::Wallpaper));

        let started = mgr.ensure_mask(&mask);
        assert_eq!(started, vec![ServiceKind::Audio, ServiceKind::Tray]);
        assert_eq!(mgr.active_count(), 2);

        // Re-applying the same mask must never double-start services.
        assert!(mgr.ensure_mask(&mask).is_empty());
        assert_eq!(log.borrow().len(), 2);

        // Switching to a preset that needs Bluetooth starts ONLY Bluetooth on demand.
        plan.services.bluetooth = true;
        let mask2 = resolve_service_mask(PresetMode::Override, &replaced, &plan, &cfg);
        let started2 = mgr.ensure_mask(&mask2);
        assert_eq!(started2, vec![ServiceKind::Bluetooth]);
        assert!(mgr.is_active(ServiceKind::Bluetooth));
        assert_eq!(mgr.active_count(), 3);

        // Switching back to Extend mode wakes the remaining native services.
        let extend_mask = resolve_service_mask(
            PresetMode::Extend,
            &ReplacedComponents::default(),
            &ServicePlan::default(),
            &cfg,
        );
        assert!(extend_mask.contains(ServiceKind::Wifi));
        assert!(extend_mask.contains(ServiceKind::Wallpaper));
        assert!(extend_mask.contains(ServiceKind::Clipboard));
        assert!(extend_mask.contains(ServiceKind::Notifications));
    }

    #[test]
    fn extend_mode_respects_disabled_notifications_and_tray() {
        let mut cfg = Config::default();
        cfg.panels.notifications.enabled = false;
        cfg.bar.modules.tray.visible = false;
        let mask = resolve_service_mask(
            PresetMode::Extend,
            &ReplacedComponents::default(),
            &ServicePlan::default(),
            &cfg,
        );
        assert!(!mask.contains(ServiceKind::Notifications));
        assert!(!mask.contains(ServiceKind::Tray));
        assert!(mask.contains(ServiceKind::Audio));
        assert!(mask.contains(ServiceKind::Wifi));
    }
}

use std::collections::{BTreeSet, HashMap};

use crate::engine::lazy::ServicePlan;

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

/// Set of [`ServiceKind`] backends required by the active declarative XML widgets.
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

    /// Cold Start rule: only backends actually referenced by active XML widgets start at boot.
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

/// Resolves which optional backends must start for the active XML [`ServicePlan`].
pub fn resolve_service_mask(plan: &ServicePlan) -> ServiceMask {
    ServiceMask::from_plan(plan)
}

type StarterFn = Box<dyn FnMut()>;

/// Lazily spawns optional backend services once on demand and tracks active lifecycle
/// without ever restarting already-running services during hot-reloads.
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
    fn cold_start_activates_only_referenced_services_and_wakes_on_demand() {
        let log: Rc<RefCell<Vec<ServiceKind>>> = Rc::new(RefCell::new(Vec::new()));
        let mut mgr = ServiceManager::new();
        for kind in ServiceKind::ALL {
            let l = Rc::clone(&log);
            mgr.register(kind, move || l.borrow_mut().push(kind));
        }

        let mut plan = ServicePlan::default();
        plan.services.audio = true;
        plan.services.tray = true;

        let mask = resolve_service_mask(&plan);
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

        // Adding Bluetooth later wakes ONLY Bluetooth on demand.
        plan.services.bluetooth = true;
        let mask2 = resolve_service_mask(&plan);
        let started2 = mgr.ensure_mask(&mask2);
        assert_eq!(started2, vec![ServiceKind::Bluetooth]);
        assert!(mgr.is_active(ServiceKind::Bluetooth));
        assert_eq!(mgr.active_count(), 3);
    }
}

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::gio::{self, FileMonitorEvent, prelude::*};
use gtk4::glib;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrightnessState {
    pub available: bool,
    pub device: String,
    pub percent: u8,
    pub raw: u32,
    pub max: u32,
}

pub fn raw_to_percent(raw: u32, max: u32) -> u8 {
    if max == 0 {
        return 0;
    }
    ((u64::from(raw) * 100 + u64::from(max) / 2) / u64::from(max)).min(100) as u8
}

pub fn percent_to_raw(percent: u8, max: u32) -> u32 {
    if max == 0 {
        return 0;
    }
    let clamped = percent.clamp(1, 100);
    let raw = ((u64::from(clamped) * u64::from(max) + 50) / 100) as u32;
    raw.clamp(1, max)
}

pub fn step_percent_value(current: u8, delta: i8) -> u8 {
    (i16::from(current) + i16::from(delta)).clamp(1, 100) as u8
}

fn detect_backlight_device() -> Option<(String, PathBuf)> {
    let base = Path::new("/sys/class/backlight");
    let mut entries: Vec<(String, PathBuf)> = fs::read_dir(base)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            (path.join("brightness").is_file() && path.join("max_brightness").is_file())
                .then_some((name, path))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries.into_iter().next()
}

fn read_u32(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse::<u32>().ok()
}

fn read_state(device: &str, dir: &Path) -> BrightnessState {
    let Some(max) = read_u32(&dir.join("max_brightness")).filter(|&m| m > 0) else {
        return BrightnessState::default();
    };
    let raw = read_u32(&dir.join("brightness")).unwrap_or(0).min(max);
    BrightnessState {
        available: true,
        device: device.to_owned(),
        percent: raw_to_percent(raw, max),
        raw,
        max,
    }
}

struct BrightnessInner {
    device: Option<(String, PathBuf)>,
    state: BrightnessState,
    in_flight: bool,
    pending_raw: Option<u32>,
    started: bool,
    _monitor: Option<gio::FileMonitor>,
    on_change: Rc<dyn Fn(&BrightnessState)>,
}

/// Event-driven backlight controller using sysfs + `gio::FileMonitor` (`inotify`)
/// and `org.freedesktop.login1.Session.SetBrightness` over system D-Bus (no root or `brightnessctl`).
#[derive(Clone)]
pub struct BrightnessController {
    inner: Rc<RefCell<BrightnessInner>>,
}

impl BrightnessController {
    pub fn new_lazy(on_change: impl Fn(&BrightnessState) + 'static) -> Self {
        let on_change: Rc<dyn Fn(&BrightnessState)> = Rc::new(on_change);
        let inner = Rc::new(RefCell::new(BrightnessInner {
            device: None,
            state: BrightnessState::default(),
            in_flight: false,
            pending_raw: None,
            started: false,
            _monitor: None,
            on_change,
        }));
        Self { inner }
    }

    /// Probes sysfs backlight and attaches `gio::FileMonitor` once on demand.
    pub fn start(&self) {
        let on_change = {
            let mut guard = self.inner.borrow_mut();
            if guard.started {
                return;
            }
            guard.started = true;
            Rc::clone(&guard.on_change)
        };

        let device = detect_backlight_device();
        let state = match &device {
            Some((name, dir)) => read_state(name, dir),
            None => BrightnessState::default(),
        };
        {
            let mut guard = self.inner.borrow_mut();
            guard.device = device.clone();
            guard.state = state.clone();
        }

        if let Some((name, dir)) = device {
            let file = gio::File::for_path(dir.join("brightness"));
            if let Ok(monitor) =
                file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            {
                let inner_weak = Rc::downgrade(&self.inner);
                let name_cb = name.clone();
                let dir_cb = dir.clone();
                monitor.connect_changed(move |_, _, _, event| {
                    if !matches!(
                        event,
                        FileMonitorEvent::Changed | FileMonitorEvent::ChangesDoneHint
                    ) {
                        return;
                    }
                    let Some(inner_rc) = inner_weak.upgrade() else {
                        return;
                    };
                    let new_state = read_state(&name_cb, &dir_cb);
                    let cb = {
                        let Ok(mut guard) = inner_rc.try_borrow_mut() else {
                            return;
                        };
                        if guard.state == new_state {
                            return;
                        }
                        guard.state = new_state.clone();
                        Rc::clone(&guard.on_change)
                    };
                    cb(&new_state);
                });
                self.inner.borrow_mut()._monitor = Some(monitor);
            }
        }

        if state.available {
            on_change(&state);
        }
    }

    #[allow(dead_code)]
    pub fn state(&self) -> BrightnessState {
        self.inner.borrow().state.clone()
    }

    pub fn set_percent(&self, percent: u8) -> Option<u8> {
        let (device_name, dir, max) = {
            let guard = self.inner.borrow();
            let (name, dir) = guard.device.clone()?;
            (name, dir, guard.state.max)
        };
        let target_pct = percent.clamp(1, 100);
        let target_raw = percent_to_raw(target_pct, max);

        // Coalesce rapid slider updates: keep at most one SetBrightness D-Bus call in flight
        // and always flush the latest pending raw value once it finishes.
        let (updated, cb, should_spawn) = {
            let mut guard = self.inner.borrow_mut();
            guard.state.raw = target_raw;
            guard.state.percent = target_pct;
            if guard.in_flight {
                guard.pending_raw = Some(target_raw);
                (guard.state.clone(), Rc::clone(&guard.on_change), false)
            } else {
                guard.in_flight = true;
                guard.pending_raw = None;
                (guard.state.clone(), Rc::clone(&guard.on_change), true)
            }
        };
        cb(&updated);

        if should_spawn {
            let inner = Rc::clone(&self.inner);
            let brightness_path = dir.join("brightness");
            glib::spawn_future_local(async move {
                let mut current_raw = target_raw;
                loop {
                    let ok = set_via_logind(&device_name, current_raw).await;
                    if !ok {
                        let _ = fs::write(&brightness_path, current_raw.to_string());
                    }
                    let next = {
                        let mut guard = inner.borrow_mut();
                        if let Some(pending) = guard.pending_raw.take() {
                            Some(pending)
                        } else {
                            guard.in_flight = false;
                            None
                        }
                    };
                    match next {
                        Some(raw) => current_raw = raw,
                        None => break,
                    }
                }
            });
        }

        Some(target_pct)
    }

    pub fn step_percent(&self, delta: i8) -> Option<u8> {
        let current = {
            let guard = self.inner.borrow();
            if !guard.state.available {
                return None;
            }
            guard.state.percent
        };
        self.set_percent(step_percent_value(current, delta))
    }
}

async fn set_via_logind(device: &str, raw: u32) -> bool {
    let Ok(conn) = gio::bus_get_future(gio::BusType::System).await else {
        return false;
    };
    let params = ("backlight", device, raw).to_variant();
    conn.call_future(
        Some("org.freedesktop.login1"),
        "/org/freedesktop/login1/session/auto",
        "org.freedesktop.login1.Session",
        "SetBrightness",
        Some(&params),
        None,
        gio::DBusCallFlags::NONE,
        2000,
    )
    .await
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_brightness_percent_and_steps_safely() {
        assert_eq!(raw_to_percent(0, 1000), 0);
        assert_eq!(raw_to_percent(500, 1000), 50);
        assert_eq!(raw_to_percent(1000, 1000), 100);
        assert_eq!(percent_to_raw(50, 96000), 48000);
        assert_eq!(percent_to_raw(0, 96000), 960); // clamped to min 1%
        assert_eq!(step_percent_value(5, -10), 1);
        assert_eq!(step_percent_value(95, 10), 100);
    }
}

use std::cell::RefCell;
use std::collections::VecDeque;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;

use crate::engine::StateBus;
use crate::notifications::Notification;
use crate::wifi::WifiStatus;

/// Snapshot emitted by [`ClockTicker`] aligned strictly to minute (or second) boundaries.
#[derive(Debug, Clone)]
pub struct ClockSnapshot {
    pub time: String,
    pub date: String,
    pub seconds: i64,
    pub iso: String,
}

pub fn volume_icon_name(volume: u8, muted: bool) -> &'static str {
    if muted || volume == 0 {
        "audio-volume-muted-symbolic"
    } else if volume < 34 {
        "audio-volume-low-symbolic"
    } else if volume < 67 {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

pub fn wifi_signal_icon_name(signal: u8) -> &'static str {
    match signal {
        75..=100 => "network-wireless-signal-excellent-symbolic",
        50..=74 => "network-wireless-signal-good-symbolic",
        25..=49 => "network-wireless-signal-ok-symbolic",
        1..=24 => "network-wireless-signal-weak-symbolic",
        _ => "network-wireless-signal-none-symbolic",
    }
}

pub fn wifi_status_icon_name(status: &WifiStatus) -> &'static str {
    if !status.radio_enabled {
        "network-wireless-disabled-symbolic"
    } else if status.connected_ssid.is_some() {
        wifi_signal_icon_name(status.signal.unwrap_or(0))
    } else {
        "network-wireless-offline-symbolic"
    }
}

pub fn run_lock_command(cmd: &str) {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return;
    }
    let _ = Command::new("sh")
        .args(["-c", trimmed])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Computes seconds to wait until the next whole minute boundary (`1..=60`).
pub fn next_minute_delay_secs(second: i32) -> u32 {
    (60 - second.clamp(0, 59)).max(1) as u32
}

/// Headless clock driver aligned to the next minute boundary so idle CPU remains 0.0%.
///
/// Intentionally does **not** implement `Drop` to remove the shared timer: callers clone
/// this handle into `app.connect_shutdown` and explicitly invoke [`ClockTicker::shutdown`]
/// on exit so dropping the local handle in `build_ui` never freezes the clock.
#[derive(Clone)]
pub struct ClockTicker {
    timer_id: Rc<RefCell<Option<glib::SourceId>>>,
    stopped: Rc<std::cell::Cell<bool>>,
}

impl ClockTicker {
    pub fn start(bus: StateBus) -> Self {
        let timer_id = Rc::new(RefCell::new(None));
        let stopped = Rc::new(std::cell::Cell::new(false));
        let ticker = Self {
            timer_id: Rc::clone(&timer_id),
            stopped: Rc::clone(&stopped),
        };
        schedule_clock_tick(bus, timer_id, stopped);
        ticker
    }

    pub fn shutdown(&self) {
        self.stopped.set(true);
        if let Some(id) = self.timer_id.borrow_mut().take() {
            id.remove();
        }
    }

    #[cfg(test)]
    pub(crate) fn is_scheduled(&self) -> bool {
        self.timer_id.borrow().is_some()
    }
}

fn schedule_clock_tick(
    bus: StateBus,
    timer_slot: Rc<RefCell<Option<glib::SourceId>>>,
    stopped: Rc<std::cell::Cell<bool>>,
) {
    if stopped.get() {
        return;
    }
    let Ok(now) = glib::DateTime::now_local() else {
        return;
    };
    let time = now.format("%H:%M").map(|s| s.to_string()).unwrap_or_default();
    let date = now
        .format("%a, %d %b")
        .map(|s| s.to_string())
        .unwrap_or_default();
    let iso = now
        .format("%Y-%m-%dT%H:%M:%S")
        .map(|s| s.to_string())
        .unwrap_or_default();
    let snap = ClockSnapshot {
        time,
        date,
        seconds: i64::from(now.second().clamp(0, 59)),
        iso,
    };
    crate::engine::bridge::publish_clock(&bus, &snap);

    let delay_secs = next_minute_delay_secs(now.second());
    let slot_cb = Rc::clone(&timer_slot);
    let bus_cb = bus.clone();
    let stopped_cb = Rc::clone(&stopped);
    let src = glib::timeout_add_seconds_local_once(delay_secs, move || {
        if let Ok(mut g) = slot_cb.try_borrow_mut() {
            *g = None;
        }
        schedule_clock_tick(bus_cb, slot_cb, stopped_cb);
    });
    *timer_slot.borrow_mut() = Some(src);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsdKind {
    Volume,
    Mic,
    Brightness,
}

/// Headless OSD controller publishing `osd.{visible,icon,ratio,label}` to [`StateBus`]
/// with a single-shot auto-hide timer (zero GTK window allocated in Rust).
#[derive(Clone)]
pub struct OsdController {
    bus: StateBus,
    hide_source: Rc<RefCell<Option<glib::SourceId>>>,
    timeout_ms: Rc<RefCell<u32>>,
}

impl OsdController {
    pub fn new(bus: StateBus, timeout_ms: u32) -> Self {
        Self {
            bus,
            hide_source: Rc::new(RefCell::new(None)),
            timeout_ms: Rc::new(RefCell::new(timeout_ms.clamp(400, 5000))),
        }
    }

    pub fn set_timeout_ms(&self, ms: u32) {
        *self.timeout_ms.borrow_mut() = ms.clamp(400, 5000);
    }

    pub fn show(&self, kind: OsdKind, percent: u8, muted: bool) {
        let pct = percent.min(100);
        let (icon_name, value_text, fraction) = match kind {
            OsdKind::Volume => (
                volume_icon_name(pct, muted),
                if muted { "Bisu".to_owned() } else { format!("{pct}%") },
                if muted { 0.0 } else { f64::from(pct) / 100.0 },
            ),
            OsdKind::Mic => (
                if muted {
                    "microphone-sensitivity-muted-symbolic"
                } else {
                    "audio-input-microphone-symbolic"
                },
                if muted { "Bisu".to_owned() } else { format!("{pct}%") },
                if muted { 0.0 } else { f64::from(pct) / 100.0 },
            ),
            OsdKind::Brightness => (
                "display-brightness-symbolic",
                format!("{pct}%"),
                f64::from(pct) / 100.0,
            ),
        };
        let mode = match kind {
            _ if muted => "muted",
            OsdKind::Volume => "volume",
            OsdKind::Mic => "mic",
            OsdKind::Brightness => "brightness",
        };
        crate::engine::bridge::publish_osd(&self.bus, true, icon_name, fraction, &value_text, mode);

        if let Some(prev) = self.hide_source.borrow_mut().take() {
            prev.remove();
        }
        let timeout_ms = *self.timeout_ms.borrow();
        let bus_hide = self.bus.clone();
        let slot_hide = Rc::clone(&self.hide_source);
        let src =
            glib::timeout_add_local_once(Duration::from_millis(u64::from(timeout_ms)), move || {
                *slot_hide.borrow_mut() = None;
                bus_hide.set("osd.visible", false);
            });
        *self.hide_source.borrow_mut() = Some(src);
    }
}

const TOAST_EXIT_MS: u64 = 320;

struct ToastRecord {
    id: u32,
    notif: Notification,
    exiting: bool,
    timer: Option<glib::SourceId>,
    exit_timer: Option<glib::SourceId>,
}

/// Headless toast queue publishing `notifications.toasts` and `notifications.active_count`
/// to [`StateBus`], keeping dismissed toasts briefly in an `exiting` phase so `anim-out`
/// and per-card exit transitions play smoothly before the widget tree is torn down.
#[derive(Clone)]
pub struct ToastController {
    bus: StateBus,
    toasts: Rc<RefCell<VecDeque<ToastRecord>>>,
    default_timeout_ms: Rc<RefCell<u32>>,
    max_visible: usize,
}

impl ToastController {
    pub fn new(bus: StateBus, default_timeout_ms: u32) -> Self {
        let ctrl = Self {
            bus,
            toasts: Rc::new(RefCell::new(VecDeque::new())),
            default_timeout_ms: Rc::new(RefCell::new(default_timeout_ms.clamp(1000, 30_000))),
            max_visible: 4,
        };
        ctrl.publish();
        ctrl
    }

    pub fn set_default_timeout_ms(&self, ms: u32) {
        *self.default_timeout_ms.borrow_mut() = ms.clamp(1000, 30_000);
    }

    pub fn push(&self, notif: &Notification) {
        self.remove_immediate(notif.id);
        let default_ms = *self.default_timeout_ms.borrow();
        let timeout_ms = if notif.urgency >= 2 {
            0
        } else if notif.expire_timeout_ms > 0 {
            notif.expire_timeout_ms as u32
        } else {
            default_ms
        };

        let timer = if timeout_ms > 0 {
            let this = self.clone();
            let id = notif.id;
            Some(glib::timeout_add_local_once(
                Duration::from_millis(u64::from(timeout_ms)),
                move || {
                    this.remove(id);
                },
            ))
        } else {
            None
        };

        let evicted = {
            let mut g = self.toasts.borrow_mut();
            g.push_front(ToastRecord {
                id: notif.id,
                notif: notif.clone(),
                exiting: false,
                timer,
                exit_timer: None,
            });
            let mut dropped = Vec::new();
            while g.len() > self.max_visible {
                if let Some(old) = g.pop_back() {
                    dropped.push(old);
                }
            }
            dropped
        };
        for mut old in evicted {
            if let Some(t) = old.timer.take() {
                t.remove();
            }
            if let Some(t) = old.exit_timer.take() {
                t.remove();
            }
        }
        self.publish();
    }

    pub fn remove(&self, id: u32) {
        let should_publish = {
            let mut g = self.toasts.borrow_mut();
            let Some(rec) = g.iter_mut().find(|t| t.id == id) else {
                return;
            };
            if rec.exiting {
                return;
            }
            rec.exiting = true;
            if let Some(t) = rec.timer.take() {
                t.remove();
            }
            let this = self.clone();
            rec.exit_timer = Some(glib::timeout_add_local_once(
                Duration::from_millis(TOAST_EXIT_MS),
                move || {
                    this.remove_immediate(id);
                },
            ));
            true
        };
        if should_publish {
            self.publish();
        }
    }

    fn remove_immediate(&self, id: u32) {
        let removed = {
            let mut g = self.toasts.borrow_mut();
            let pos = g.iter().position(|t| t.id == id);
            pos.and_then(|idx| g.remove(idx))
        };
        if let Some(mut rec) = removed {
            if let Some(t) = rec.timer.take() {
                t.remove();
            }
            if let Some(t) = rec.exit_timer.take() {
                t.remove();
            }
            self.publish();
        }
    }

    fn publish(&self) {
        let items: Vec<(Notification, bool)> = self
            .toasts
            .borrow()
            .iter()
            .map(|r| (r.notif.clone(), r.exiting))
            .collect();
        crate::engine::bridge::publish_toasts_with_state(&self.bus, &items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_delay_until_next_minute_boundary() {
        assert_eq!(next_minute_delay_secs(0), 60);
        assert_eq!(next_minute_delay_secs(16), 44);
        assert_eq!(next_minute_delay_secs(59), 1);
        assert_eq!(next_minute_delay_secs(-5), 60);
        assert_eq!(next_minute_delay_secs(75), 1);
    }

    #[test]
    fn dropping_cloned_clock_ticker_keeps_timer_alive_until_shutdown() {
        let ctx = glib::MainContext::default();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let _guard = loop {
            match ctx.acquire() {
                Ok(g) => break g,
                Err(_) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("acquire main context: {e}"),
            }
        };
        let bus = StateBus::new();

        let ticker_for_shutdown = {
            let local_ticker = ClockTicker::start(bus.clone());
            assert!(local_ticker.is_scheduled());
            assert!(!bus.get("clock.iso").to_display_string().is_empty());
            assert!(!bus.get("clock.time").to_display_string().is_empty());
            local_ticker.clone()
        };

        // Original `local_ticker` was dropped (mirroring `build_ui()` returning).
        // The timer must STAY scheduled until explicit `shutdown()`.
        assert!(ticker_for_shutdown.is_scheduled());

        ticker_for_shutdown.shutdown();
        assert!(!ticker_for_shutdown.is_scheduled());
    }

    #[test]
    fn toast_controller_keeps_exiting_toast_before_removal() {
        let ctx = glib::MainContext::default();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let _guard = loop {
            match ctx.acquire() {
                Ok(g) => break g,
                Err(_) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("acquire main context: {e}"),
            }
        };

        let bus = StateBus::new();
        let ctrl = ToastController::new(bus.clone(), 5000);
        let mk = |id: u32| Notification {
            id,
            app_name: "test".to_owned(),
            app_icon: String::new(),
            summary: format!("Toast {id}"),
            body: String::new(),
            urgency: 1,
            expire_timeout_ms: 0,
            timestamp: 0,
            actions: vec![],
        };

        ctrl.push(&mk(1));
        ctrl.push(&mk(2));
        assert_eq!(bus.get("notifications.active_count"), crate::engine::Value::Int(2));

        ctrl.remove(1);
        assert_eq!(bus.get("notifications.active_count"), crate::engine::Value::Int(1));
        let list = bus.get("notifications.toasts");
        let items = list.as_list().unwrap();
        assert_eq!(items.len(), 2);
        let t1 = items
            .iter()
            .find(|v| v.get_dotted("id") == Some(&crate::engine::Value::Int(1)))
            .unwrap();
        assert_eq!(t1.get_dotted("exiting"), Some(&crate::engine::Value::Bool(true)));

        // Double dismiss is a no-op.
        ctrl.remove(1);
        assert_eq!(bus.get("notifications.active_count"), crate::engine::Value::Int(1));

        // Dismissing the last toast drops active_count to 0 while keeping it for anim-out.
        ctrl.remove(2);
        assert_eq!(bus.get("notifications.active_count"), crate::engine::Value::Int(0));
        assert_eq!(bus.get("notifications.toasts").as_list().unwrap().len(), 2);

        // Drain the main context past TOAST_EXIT_MS to confirm cleanup.
        let end = std::time::Instant::now() + Duration::from_millis(TOAST_EXIT_MS + 120);
        while std::time::Instant::now() < end && !bus.get("notifications.toasts").as_list().unwrap().is_empty() {
            let _ = ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(bus.get("notifications.toasts").as_list().unwrap().is_empty());
    }
}

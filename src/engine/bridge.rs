use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::atomic::Ordering;

use async_channel::Sender;
use gtk4::gio;
use gtk4::prelude::*;

use crate::audio::{AudioCommand, AudioState};
use crate::bluetooth::{BluetoothController, BluetoothState};
use crate::brightness::{BrightnessController, BrightnessState};
use crate::config::Config;
use crate::media::{MediaAction, MediaController, MediaState};
use crate::niri::{IpcMessage, NiriEvent, ScreenshotMode, Window, Workspace};
use crate::notifications::{Notification, NotificationDaemon};
use crate::power::{BatteryState, PowerController, PowerProfileState};
use crate::tray::TrayItem;
use crate::ui::clock::ClockSnapshot;
use crate::ui::control_center::volume_icon_name;
use crate::ui::osd::{OsdKind, OsdWindow};
use crate::ui::overlay::{OverlayCoordinator, OverlayId};
use crate::ui::wifi_panel::status_icon_name;
use crate::wifi::{WifiCommand, WifiHandle, WifiNetwork, WifiStatus};

use super::state_bus::StateBus;
use super::value::Value;

/// Populates baseline signal keys on startup so expressions evaluating before the first
/// backend event always read well-typed defaults instead of `Null`.
pub fn publish_defaults(bus: &StateBus) {
    bus.set("shell.version", env!("CARGO_PKG_VERSION"));
    bus.set("shell.preset", "pastel-bento");
    bus.set("overlay.active", "");

    bus.set("niri.workspaces", Value::List(Vec::new()));
    bus.set("niri.active_window", empty_window_map());
    bus.set("niri.active_window.title", "");
    bus.set("niri.active_window.app_id", "");

    bus.set("clock.time", "");
    bus.set("clock.date", "");
    bus.set("clock.seconds", 0i64);
    bus.set("clock.iso", "");

    publish_audio(bus, &AudioState::default());
    publish_brightness(bus, &BrightnessState::default());
    publish_wifi_status(bus, &WifiStatus::default());
    bus.set("wifi.networks", Value::List(Vec::new()));
    publish_bluetooth(bus, &BluetoothState::default());
    publish_battery(bus, &BatteryState::default());
    publish_power_profiles(bus, &PowerProfileState::default());
    publish_media(bus, &MediaState::default());
    publish_notifications(bus, 0, false, &[]);
    publish_tray(bus, &[]);
}

fn empty_window_map() -> Value {
    let mut map = BTreeMap::new();
    map.insert("id".to_owned(), Value::Null);
    map.insert("title".to_owned(), Value::from(""));
    map.insert("app_id".to_owned(), Value::from(""));
    Value::Map(map)
}

/// Non-destructive mirror of Niri IPC state publishing `niri.workspaces` and
/// `niri.active_window{,.title,.app_id}` into [`StateBus`].
#[derive(Default)]
pub struct NiriBusTracker {
    workspaces: Vec<Workspace>,
    windows: HashMap<u64, Window>,
    focused_window_id: Option<u64>,
}

impl NiriBusTracker {
    pub fn apply_message(&mut self, bus: &StateBus, msg: &IpcMessage) {
        match msg {
            IpcMessage::Disconnected => {
                self.workspaces.clear();
                self.windows.clear();
                self.focused_window_id = None;
                self.publish_workspaces(bus);
                self.publish_active_window(bus);
            }
            IpcMessage::Event(ev) => {
                let (ws_changed, win_changed) = self.apply_event(ev);
                if ws_changed {
                    self.publish_workspaces(bus);
                }
                if win_changed {
                    self.publish_active_window(bus);
                }
            }
        }
    }

    fn apply_event(&mut self, event: &NiriEvent) -> (bool, bool) {
        match event {
            NiriEvent::WorkspacesChanged { workspaces } => {
                self.workspaces = workspaces.clone();
                (true, false)
            }
            NiriEvent::WorkspaceUrgencyChanged { id, urgent } => {
                if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == *id) {
                    ws.is_urgent = *urgent;
                    (true, false)
                } else {
                    (false, false)
                }
            }
            NiriEvent::WorkspaceActivated { id, focused } => {
                let target_output = self
                    .workspaces
                    .iter()
                    .find(|w| w.id == *id)
                    .and_then(|w| w.output.clone());
                for ws in &mut self.workspaces {
                    if ws.output == target_output {
                        ws.is_active = ws.id == *id;
                    }
                    if *focused {
                        ws.is_focused = ws.id == *id;
                    }
                }
                (true, false)
            }
            NiriEvent::WorkspaceActiveWindowChanged {
                workspace_id,
                active_window_id,
            } => {
                if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == *workspace_id) {
                    ws.active_window_id = *active_window_id;
                    (true, false)
                } else {
                    (false, false)
                }
            }
            NiriEvent::WindowsChanged { windows } => {
                self.focused_window_id = windows.iter().find(|w| w.is_focused).map(|w| w.id);
                self.windows = windows.iter().cloned().map(|w| (w.id, w)).collect();
                (false, true)
            }
            NiriEvent::WindowOpenedOrChanged { window } => {
                if window.is_focused {
                    for existing in self.windows.values_mut() {
                        existing.is_focused = false;
                    }
                    self.focused_window_id = Some(window.id);
                } else if self.focused_window_id == Some(window.id) {
                    self.focused_window_id = None;
                }
                self.windows.insert(window.id, window.clone());
                (false, true)
            }
            NiriEvent::WindowClosed { id } => {
                let removed = self.windows.remove(id).is_some();
                if self.focused_window_id == Some(*id) {
                    self.focused_window_id = None;
                }
                (false, removed)
            }
            NiriEvent::WindowFocusChanged { id } => {
                self.focused_window_id = *id;
                for win in self.windows.values_mut() {
                    win.is_focused = Some(win.id) == *id;
                }
                (false, true)
            }
        }
    }

    fn publish_workspaces(&self, bus: &StateBus) {
        let mut sorted = self.workspaces.clone();
        sorted.sort_by(|a, b| a.output.cmp(&b.output).then_with(|| a.idx.cmp(&b.idx)));
        let list = sorted
            .into_iter()
            .map(|ws| {
                let mut m = BTreeMap::new();
                m.insert("id".to_owned(), Value::from(ws.id));
                m.insert("idx".to_owned(), Value::from(ws.idx));
                m.insert("name".to_owned(), Value::from(ws.name.unwrap_or_default()));
                m.insert("output".to_owned(), Value::from(ws.output.unwrap_or_default()));
                m.insert("is_active".to_owned(), Value::Bool(ws.is_active));
                m.insert("is_focused".to_owned(), Value::Bool(ws.is_focused));
                m.insert("is_urgent".to_owned(), Value::Bool(ws.is_urgent));
                Value::Map(m)
            })
            .collect();
        bus.set("niri.workspaces", Value::List(list));
    }

    fn publish_active_window(&self, bus: &StateBus) {
        let focused = self
            .focused_window_id
            .and_then(|id| self.windows.get(&id))
            .or_else(|| self.windows.values().find(|w| w.is_focused));

        let (id_val, title, app_id) = match focused {
            Some(win) => {
                let title = win
                    .title
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or(win.app_id.as_deref())
                    .unwrap_or("")
                    .to_owned();
                let app_id = win.app_id.clone().unwrap_or_default();
                (Value::from(win.id), title, app_id)
            }
            None => (Value::Null, String::new(), String::new()),
        };

        let mut map = BTreeMap::new();
        map.insert("id".to_owned(), id_val);
        map.insert("title".to_owned(), Value::from(title.clone()));
        map.insert("app_id".to_owned(), Value::from(app_id.clone()));

        bus.set("niri.active_window", Value::Map(map));
        bus.set("niri.active_window.title", title);
        bus.set("niri.active_window.app_id", app_id);
    }
}

pub fn publish_clock(bus: &StateBus, snap: &ClockSnapshot) {
    bus.set("clock.time", snap.time.as_str());
    bus.set("clock.date", snap.date.as_str());
    bus.set("clock.seconds", snap.seconds);
    bus.set("clock.iso", snap.iso.as_str());
}

pub fn publish_overlay(bus: &StateBus, active: Option<OverlayId>) {
    bus.set("overlay.active", active.map_or("", OverlayId::as_str));
}

pub fn publish_audio(bus: &StateBus, state: &AudioState) {
    bus.set("audio.available", state.available);
    bus.set("audio.volume", state.volume);
    bus.set("audio.muted", state.muted);
    bus.set("audio.icon", volume_icon_name(state.volume, state.muted));
    bus.set("audio.mic_volume", state.mic_volume);
    bus.set("audio.mic_muted", state.mic_muted);

    let sinks = state
        .sinks
        .iter()
        .map(|d| {
            let mut m = BTreeMap::new();
            m.insert("name".to_owned(), Value::from(d.name.as_str()));
            m.insert("description".to_owned(), Value::from(d.description.as_str()));
            m.insert("is_default".to_owned(), Value::Bool(d.is_default));
            Value::Map(m)
        })
        .collect();
    bus.set("audio.sinks", Value::List(sinks));

    let sources = state
        .sources
        .iter()
        .map(|d| {
            let mut m = BTreeMap::new();
            m.insert("name".to_owned(), Value::from(d.name.as_str()));
            m.insert("description".to_owned(), Value::from(d.description.as_str()));
            m.insert("is_default".to_owned(), Value::Bool(d.is_default));
            Value::Map(m)
        })
        .collect();
    bus.set("audio.sources", Value::List(sources));
}

pub fn publish_brightness(bus: &StateBus, state: &BrightnessState) {
    bus.set("brightness.available", state.available);
    bus.set("brightness.percent", state.percent);
    bus.set("brightness.icon", "display-brightness-symbolic");
}

pub fn publish_wifi_status(bus: &StateBus, status: &WifiStatus) {
    bus.set("wifi.enabled", status.radio_enabled);
    bus.set("wifi.connected", status.connected_ssid.is_some());
    bus.set(
        "wifi.ssid",
        status.connected_ssid.as_deref().unwrap_or(""),
    );
    bus.set("wifi.signal", status.signal.unwrap_or(0));
    bus.set("wifi.security", status.security.as_deref().unwrap_or(""));
    bus.set("wifi.device", status.device.as_deref().unwrap_or(""));
    bus.set("wifi.icon", status_icon_name(status));
}

pub fn publish_wifi_networks(bus: &StateBus, networks: &[WifiNetwork]) {
    let list = networks
        .iter()
        .map(|n| {
            let mut m = BTreeMap::new();
            m.insert("ssid".to_owned(), Value::from(n.ssid.as_str()));
            m.insert("signal".to_owned(), Value::from(n.signal));
            m.insert("security".to_owned(), Value::from(n.security.as_str()));
            m.insert("in_use".to_owned(), Value::Bool(n.in_use));
            m.insert("saved".to_owned(), Value::Bool(n.saved));
            m.insert("secured".to_owned(), Value::Bool(n.is_secured()));
            Value::Map(m)
        })
        .collect();
    bus.set("wifi.networks", Value::List(list));
}

pub fn publish_bluetooth(bus: &StateBus, state: &BluetoothState) {
    let connected_count = state.devices.iter().filter(|d| d.connected).count();
    bus.set("bluetooth.available", state.available);
    bus.set("bluetooth.powered", state.powered);
    bus.set("bluetooth.discovering", state.discovering);
    bus.set("bluetooth.connected_count", connected_count);

    let devices = state
        .devices
        .iter()
        .map(|d| {
            let mut m = BTreeMap::new();
            m.insert("path".to_owned(), Value::from(d.path.as_str()));
            m.insert("address".to_owned(), Value::from(d.address.as_str()));
            m.insert("name".to_owned(), Value::from(d.name.as_str()));
            m.insert("icon".to_owned(), Value::from(d.icon.as_str()));
            m.insert("paired".to_owned(), Value::Bool(d.paired));
            m.insert("connected".to_owned(), Value::Bool(d.connected));
            m.insert("trusted".to_owned(), Value::Bool(d.trusted));
            m.insert("battery".to_owned(), Value::from(d.battery));
            Value::Map(m)
        })
        .collect();
    bus.set("bluetooth.devices", Value::List(devices));
}

pub fn publish_battery(bus: &StateBus, bat: &BatteryState) {
    bus.set("power.present", bat.present);
    bus.set("power.battery_percent", bat.percent);
    bus.set("power.charging", bat.charging);
    bus.set("power.full", bat.full);
    bus.set("power.icon", bat.icon_name());
    bus.set("power.summary", bat.summary_text());
}

pub fn publish_power_profiles(bus: &StateBus, prof: &PowerProfileState) {
    bus.set("power.profiles_available", prof.available);
    bus.set("power.profile", prof.active.as_str());
    let list = prof
        .profiles
        .iter()
        .map(|p| Value::from(p.as_str()))
        .collect();
    bus.set("power.profiles", Value::List(list));
}

pub fn publish_media(bus: &StateBus, state: &MediaState) {
    bus.set("media.has_player", state.available);
    bus.set("media.playing", state.playing);
    bus.set("media.title", state.title.as_str());
    bus.set("media.artist", state.artist.as_str());
    bus.set("media.art_url", state.art_url.as_str());
    bus.set("media.player", state.player_name.as_str());
    bus.set("media.bus_name", state.bus_name.as_str());
}

pub fn publish_notifications(
    bus: &StateBus,
    unread: usize,
    dnd: bool,
    history: &[Notification],
) {
    bus.set("notifications.count", unread);
    bus.set("notifications.total", history.len());
    bus.set("notifications.dnd", dnd);

    let items = history
        .iter()
        .map(|n| {
            let mut m = BTreeMap::new();
            m.insert("id".to_owned(), Value::from(n.id));
            m.insert("app_name".to_owned(), Value::from(n.app_name.as_str()));
            m.insert("app_icon".to_owned(), Value::from(n.app_icon.as_str()));
            m.insert("summary".to_owned(), Value::from(n.summary.as_str()));
            m.insert("body".to_owned(), Value::from(n.body.as_str()));
            m.insert("urgency".to_owned(), Value::from(n.urgency));
            m.insert("timestamp".to_owned(), Value::from(n.timestamp));
            Value::Map(m)
        })
        .collect();
    bus.set("notifications.items", Value::List(items));
}

pub fn publish_tray(bus: &StateBus, items: &[TrayItem]) {
    let list = items
        .iter()
        .map(|it| {
            let mut m = BTreeMap::new();
            m.insert("id".to_owned(), Value::from(it.id.as_str()));
            m.insert("service".to_owned(), Value::from(it.service.as_str()));
            m.insert("title".to_owned(), Value::from(it.title.as_str()));
            m.insert("icon_name".to_owned(), Value::from(it.icon_name.as_str()));
            Value::Map(m)
        })
        .collect();
    bus.set("tray.items", Value::List(list));
}

/// Dependencies captured by built-in [`StateBus`] action handlers.
pub struct ActionDeps {
    pub bar_window: gtk4::ApplicationWindow,
    pub bar_height: Rc<dyn Fn() -> i32>,
    pub overlays: OverlayCoordinator,
    pub audio_tx: Sender<AudioCommand>,
    pub brightness: BrightnessController,
    pub wifi: Rc<WifiHandle>,
    pub bluetooth: BluetoothController,
    pub power: PowerController,
    pub media: MediaController,
    pub notifications: NotificationDaemon,
    pub osd: OsdWindow,
    pub config: Rc<RefCell<Config>>,
}

/// Registers the standard v2 `namespace.action(...)` catalog on [`StateBus`].
pub fn register_default_actions(bus: &StateBus, deps: ActionDeps) {
    // ── niri.* ──
    bus.register_action_checked("niri.focus_workspace", |args| {
        let id = args
            .first()
            .and_then(Value::as_i64)
            .filter(|&v| v >= 0)
            .ok_or_else(|| "niri.focus_workspace membutuhkan id workspace (angka)".to_owned())?;
        crate::niri::focus_workspace(id as u64);
        Ok(())
    });

    bus.register_action_checked("niri.screenshot", |args| {
        let mode_str = args
            .first()
            .and_then(Value::as_str)
            .unwrap_or("area")
            .to_lowercase();
        let mode = match mode_str.as_str() {
            "area" | "region" => ScreenshotMode::Area,
            "window" => ScreenshotMode::Window,
            "screen" | "fullscreen" => ScreenshotMode::Screen,
            other => {
                return Err(format!(
                    "mode screenshot tidak dikenal '{other}' (area | window | screen)"
                ));
            }
        };
        crate::niri::take_screenshot(mode);
        Ok(())
    });

    bus.register_action("niri.workspace_prev", |_| {
        crate::niri::focus_workspace_up();
    });

    bus.register_action("niri.workspace_next", |_| {
        crate::niri::focus_workspace_down();
    });

    bus.register_action("niri.quit", |_| {
        crate::niri::quit();
    });

    // ── overlay.* ──
    {
        let overlays = deps.overlays.clone();
        let bar_h = Rc::clone(&deps.bar_height);
        let bar_win = deps.bar_window.clone();
        bus.register_action_checked("overlay.toggle", move |args| {
            let name = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "overlay.toggle membutuhkan nama panel".to_owned())?;
            if name == "bar" {
                bar_win.set_visible(!bar_win.is_visible());
                return Ok(());
            }
            let id = OverlayId::from_name(name)
                .ok_or_else(|| format!("nama overlay tidak dikenal '{name}'"))?;
            overlays.toggle(id, bar_h());
            Ok(())
        });
    }
    {
        let overlays = deps.overlays.clone();
        let bar_h = Rc::clone(&deps.bar_height);
        bus.register_action_checked("overlay.open", move |args| {
            let name = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "overlay.open membutuhkan nama panel".to_owned())?;
            let id = OverlayId::from_name(name)
                .ok_or_else(|| format!("nama overlay tidak dikenal '{name}'"))?;
            overlays.open(id, bar_h());
            Ok(())
        });
    }
    {
        let overlays = deps.overlays.clone();
        bus.register_action("overlay.close", move |_| {
            overlays.close_active();
        });
    }

    // ── audio.* ──
    {
        let tx = deps.audio_tx.clone();
        bus.register_action_checked("audio.set_volume", move |args| {
            let v = args
                .first()
                .and_then(Value::as_i64)
                .ok_or_else(|| "audio.set_volume membutuhkan angka volume".to_owned())?;
            let _ = tx.send_blocking(AudioCommand::SetVolume(v.clamp(0, 150) as u8));
            Ok(())
        });
    }
    {
        let tx = deps.audio_tx.clone();
        bus.register_action_checked("audio.step", move |args| {
            let delta = args
                .first()
                .and_then(Value::as_i64)
                .ok_or_else(|| "audio.step membutuhkan angka delta".to_owned())?;
            let _ = tx.send_blocking(AudioCommand::StepVolume {
                delta: delta.clamp(-50, 50) as i8,
                show_osd: true,
            });
            Ok(())
        });
    }
    {
        let tx = deps.audio_tx.clone();
        bus.register_action("audio.toggle_mute", move |_| {
            let _ = tx.send_blocking(AudioCommand::ToggleMute { show_osd: true });
        });
    }
    {
        let tx = deps.audio_tx.clone();
        bus.register_action_checked("audio.set_mic_volume", move |args| {
            let v = args
                .first()
                .and_then(Value::as_i64)
                .ok_or_else(|| "audio.set_mic_volume membutuhkan angka volume".to_owned())?;
            let _ = tx.send_blocking(AudioCommand::SetMicVolume(v.clamp(0, 150) as u8));
            Ok(())
        });
    }
    {
        let tx = deps.audio_tx.clone();
        bus.register_action("audio.toggle_mic_mute", move |_| {
            let _ = tx.send_blocking(AudioCommand::ToggleMicMute { show_osd: true });
        });
    }
    {
        let tx = deps.audio_tx.clone();
        bus.register_action_checked("audio.set_sink", move |args| {
            let name = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "audio.set_sink membutuhkan nama sink".to_owned())?;
            let _ = tx.send_blocking(AudioCommand::SetDefaultSink(name.to_owned()));
            Ok(())
        });
    }
    {
        let tx = deps.audio_tx.clone();
        bus.register_action_checked("audio.set_source", move |args| {
            let name = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "audio.set_source membutuhkan nama source".to_owned())?;
            let _ = tx.send_blocking(AudioCommand::SetDefaultSource(name.to_owned()));
            Ok(())
        });
    }

    // ── brightness.* ──
    {
        let br = deps.brightness.clone();
        bus.register_action_checked("brightness.set", move |args| {
            let v = args
                .first()
                .and_then(Value::as_i64)
                .ok_or_else(|| "brightness.set membutuhkan angka 1..100".to_owned())?;
            br.set_percent(v.clamp(1, 100) as u8);
            Ok(())
        });
    }
    {
        let br = deps.brightness.clone();
        let osd = deps.osd.clone();
        bus.register_action_checked("brightness.step", move |args| {
            let delta = args
                .first()
                .and_then(Value::as_i64)
                .ok_or_else(|| "brightness.step membutuhkan angka delta".to_owned())?;
            if let Some(pct) = br.step_percent(delta.clamp(-100, 100) as i8) {
                osd.show(OsdKind::Brightness, pct, false);
            }
            Ok(())
        });
    }

    // ── wifi.* ──
    {
        let wifi = Rc::clone(&deps.wifi);
        let bus_w = bus.clone();
        bus.register_action("wifi.toggle", move |args| {
            let target = args
                .first()
                .map(Value::as_bool)
                .unwrap_or_else(|| !bus_w.get("wifi.enabled").as_bool());
            let _ = wifi.cmd_tx.send_blocking(WifiCommand::ToggleRadio(target));
        });
    }
    {
        let wifi = Rc::clone(&deps.wifi);
        bus.register_action("wifi.scan", move |_| {
            let gen_id = wifi.current_gen.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = wifi.cmd_tx.send_blocking(WifiCommand::Scan {
                force_rescan: true,
                generation: gen_id,
            });
        });
    }
    {
        let wifi = Rc::clone(&deps.wifi);
        bus.register_action_checked("wifi.connect", move |args| {
            let ssid = args
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "wifi.connect membutuhkan SSID".to_owned())?;
            let password = args
                .get(1)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let _ = wifi.cmd_tx.send_blocking(WifiCommand::Connect {
                ssid: ssid.to_owned(),
                password,
            });
            Ok(())
        });
    }
    {
        let wifi = Rc::clone(&deps.wifi);
        let bus_w = bus.clone();
        bus.register_action("wifi.disconnect", move |_| {
            let dev = bus_w.get("wifi.device").to_display_string();
            if !dev.is_empty() {
                let _ = wifi
                    .cmd_tx
                    .send_blocking(WifiCommand::Disconnect { device: dev });
            }
        });
    }
    {
        let wifi = Rc::clone(&deps.wifi);
        bus.register_action_checked("wifi.forget", move |args| {
            let ssid = args
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "wifi.forget membutuhkan SSID".to_owned())?;
            let _ = wifi
                .cmd_tx
                .send_blocking(WifiCommand::Forget { ssid: ssid.to_owned() });
            Ok(())
        });
    }

    // ── bluetooth.* ──
    {
        let bt = deps.bluetooth.clone();
        bus.register_action("bluetooth.toggle", move |args| {
            let next = args
                .first()
                .map(Value::as_bool)
                .unwrap_or_else(|| !bt.state().powered);
            bt.set_powered(next);
        });
    }
    {
        let bt = deps.bluetooth.clone();
        bus.register_action_checked("bluetooth.connect", move |args| {
            let key = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "bluetooth.connect membutuhkan alamat atau path perangkat".to_owned())?;
            let st = bt.state();
            if let Some(dev) = st
                .devices
                .iter()
                .find(|d| d.address.eq_ignore_ascii_case(key) || d.path == key)
            {
                bt.connect_device(dev.path.clone(), dev.paired);
                Ok(())
            } else {
                Err(format!("perangkat Bluetooth '{key}' tidak ditemukan"))
            }
        });
    }
    {
        let bt = deps.bluetooth.clone();
        bus.register_action_checked("bluetooth.disconnect", move |args| {
            let key = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| "bluetooth.disconnect membutuhkan alamat atau path perangkat".to_owned())?;
            let st = bt.state();
            if let Some(dev) = st
                .devices
                .iter()
                .find(|d| d.address.eq_ignore_ascii_case(key) || d.path == key)
            {
                bt.disconnect_device(dev.path.clone());
                Ok(())
            } else {
                Err(format!("perangkat Bluetooth '{key}' tidak ditemukan"))
            }
        });
    }

    // ── power.* ──
    {
        let pwr = deps.power.clone();
        bus.register_action_checked("power.set_profile", move |args| {
            let name = args
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "power.set_profile membutuhkan nama profil".to_owned())?;
            pwr.set_profile(name.to_owned());
            Ok(())
        });
    }

    // ── media.* ──
    {
        let media = deps.media.clone();
        bus.register_action("media.toggle", move |_| {
            media.action(MediaAction::PlayPause);
        });
    }
    {
        let media = deps.media.clone();
        bus.register_action("media.next", move |_| {
            media.action(MediaAction::Next);
        });
    }
    {
        let media = deps.media.clone();
        bus.register_action("media.prev", move |_| {
            media.action(MediaAction::Previous);
        });
    }

    // ── notifications.* ──
    {
        let notif = deps.notifications.clone();
        bus.register_action("notifications.toggle_dnd", move |args| {
            let next = args
                .first()
                .map(Value::as_bool)
                .unwrap_or_else(|| !notif.is_dnd());
            notif.set_dnd(next);
        });
    }
    {
        let notif = deps.notifications.clone();
        bus.register_action("notifications.clear_all", move |_| {
            notif.clear_all();
        });
    }
    {
        let notif = deps.notifications.clone();
        bus.register_action_checked("notifications.dismiss", move |args| {
            let id = args
                .first()
                .and_then(Value::as_i64)
                .filter(|&v| v > 0)
                .ok_or_else(|| "notifications.dismiss membutuhkan id notifikasi".to_owned())?;
            notif.dismiss(id as u32, 2);
            Ok(())
        });
    }

    // ── shell.* ──
    bus.register_action_checked("shell.spawn", |args| {
        let cmd = args
            .first()
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "shell.spawn membutuhkan perintah string".to_owned())?;
        // Use GLib Subprocess so GLib's child watch automatically reaps the child (zero zombies).
        gio::Subprocess::newv(
            &[
                std::ffi::OsStr::new("sh"),
                std::ffi::OsStr::new("-c"),
                std::ffi::OsStr::new(cmd),
            ],
            gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE,
        )
        .map_err(|err| format!("shell.spawn gagal: {err}"))?;
        Ok(())
    });

    {
        let cfg = Rc::clone(&deps.config);
        bus.register_action("shell.lock", move |_| {
            let cmd = cfg.borrow().session.lock_command.clone();
            crate::ui::session_panel::run_lock_command(&cmd);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::expr::{EvalScope, Expr};

    #[test]
    fn niri_tracker_publishes_sorted_workspaces_and_active_window_to_bus() {
        let bus = StateBus::new();
        publish_defaults(&bus);
        let mut tracker = NiriBusTracker::default();

        tracker.apply_message(
            &bus,
            &IpcMessage::Event(NiriEvent::WorkspacesChanged {
                workspaces: vec![
                    Workspace {
                        id: 20,
                        idx: 2,
                        name: Some("web".to_owned()),
                        output: Some("eDP-1".to_owned()),
                        is_urgent: false,
                        is_active: false,
                        is_focused: false,
                        active_window_id: None,
                    },
                    Workspace {
                        id: 10,
                        idx: 1,
                        name: Some("code".to_owned()),
                        output: Some("eDP-1".to_owned()),
                        is_urgent: false,
                        is_active: true,
                        is_focused: true,
                        active_window_id: Some(7),
                    },
                ],
            }),
        );

        tracker.apply_message(
            &bus,
            &IpcMessage::Event(NiriEvent::WindowsChanged {
                windows: vec![Window {
                    id: 7,
                    title: Some("ashell — Neovim".to_owned()),
                    app_id: Some("alacritty".to_owned()),
                    is_focused: true,
                }],
            }),
        );

        assert_eq!(
            Expr::parse("niri.workspaces.0.name")
                .unwrap()
                .eval(&bus, &EvalScope::empty())
                .unwrap(),
            Value::from("code")
        );
        assert_eq!(
            Expr::parse("niri.workspaces.0.is_focused")
                .unwrap()
                .eval(&bus, &EvalScope::empty())
                .unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            Expr::parse("niri.active_window.title | truncate(10)")
                .unwrap()
                .eval(&bus, &EvalScope::empty())
                .unwrap(),
            Value::from("ashell — …")
        );
    }

    #[test]
    fn backend_publishers_expose_dsl_expressions() {
        let bus = StateBus::new();
        publish_defaults(&bus);

        publish_audio(
            &bus,
            &AudioState {
                available: true,
                volume: 65,
                muted: false,
                mic_volume: 50,
                mic_muted: true,
                sinks: vec![],
                sources: vec![],
            },
        );
        publish_wifi_status(
            &bus,
            &WifiStatus {
                radio_enabled: true,
                connected_ssid: Some("CafeWifi".to_owned()),
                signal: Some(82),
                security: Some("WPA2".to_owned()),
                device: Some("wlan0".to_owned()),
            },
        );
        publish_media(
            &bus,
            &MediaState {
                available: true,
                bus_name: "org.mpris.MediaPlayer2.spotify".to_owned(),
                player_name: "Spotify".to_owned(),
                title: "Starlight".to_owned(),
                artist: "Muse".to_owned(),
                art_url: String::new(),
                playing: true,
            },
        );

        let scope = EvalScope::empty();
        assert_eq!(
            Expr::parse("audio.muted ? 'muted' : audio.volume + '%'")
                .unwrap()
                .eval(&bus, &scope)
                .unwrap(),
            Value::from("65%")
        );
        assert_eq!(
            Expr::parse("wifi.ssid | default('Offline')")
                .unwrap()
                .eval(&bus, &scope)
                .unwrap(),
            Value::from("CafeWifi")
        );
        assert_eq!(
            Expr::parse("media.playing ? 'pause' : 'play'")
                .unwrap()
                .eval(&bus, &scope)
                .unwrap(),
            Value::from("pause")
        );
    }
}

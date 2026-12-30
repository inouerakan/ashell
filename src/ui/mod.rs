pub mod bluetooth_panel;
pub mod clipboard_panel;
pub mod clock;
pub mod control_center;
pub mod css;
pub mod custom_modules;
pub mod launcher_panel;
pub mod notification_center;
pub mod notification_toast;
pub mod osd;
pub mod overlay;
pub mod screenshot_panel;
pub mod session_panel;
pub mod wallpaper_picker;
pub mod wifi_panel;
pub mod window_title;
pub mod workspaces;

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;

use crate::audio::AudioState;
use crate::config::{BarPosition, Config, PanelAnchor};
use crate::niri::{IpcMessage, NiriEvent, Window, Workspace};
use crate::power::BatteryState;
use crate::tray::{TrayHost, TrayItem};
use crate::ui::clock::ClockWidget;
use crate::ui::control_center::volume_icon_name;
use crate::ui::custom_modules::CustomModulesHost;
use crate::ui::overlay::OverlayId;
use crate::ui::wifi_panel::status_icon_name;
use crate::ui::window_title::WindowTitleWidget;
use crate::ui::workspaces::WorkspacesWidget;
use crate::wifi::WifiStatus;

#[derive(Default)]
struct BarState {
    workspaces: Vec<Workspace>,
    windows: HashMap<u64, Window>,
    focused_window_id: Option<u64>,
}

impl BarState {
    fn clear(&mut self) {
        self.workspaces.clear();
        self.windows.clear();
        self.focused_window_id = None;
    }

    fn apply(&mut self, event: NiriEvent) -> (bool, bool) {
        match event {
            NiriEvent::WorkspacesChanged { workspaces } => {
                self.workspaces = workspaces;
                (true, false)
            }
            NiriEvent::WorkspaceUrgencyChanged { id, urgent } => {
                if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == id) {
                    ws.is_urgent = urgent;
                    (true, false)
                } else {
                    (false, false)
                }
            }
            NiriEvent::WorkspaceActivated { id, focused } => {
                let target_output = self
                    .workspaces
                    .iter()
                    .find(|w| w.id == id)
                    .and_then(|w| w.output.clone());

                for ws in &mut self.workspaces {
                    if ws.output == target_output {
                        ws.is_active = ws.id == id;
                    }
                    if focused {
                        ws.is_focused = ws.id == id;
                    }
                }
                (true, false)
            }
            NiriEvent::WorkspaceActiveWindowChanged {
                workspace_id,
                active_window_id,
            } => {
                if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == workspace_id) {
                    ws.active_window_id = active_window_id;
                    (true, false)
                } else {
                    (false, false)
                }
            }
            NiriEvent::WindowsChanged { windows } => {
                self.focused_window_id = windows.iter().find(|w| w.is_focused).map(|w| w.id);
                self.windows = windows.into_iter().map(|w| (w.id, w)).collect();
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
                self.windows.insert(window.id, window);
                (false, true)
            }
            NiriEvent::WindowClosed { id } => {
                let removed = self.windows.remove(&id).is_some();
                if self.focused_window_id == Some(id) {
                    self.focused_window_id = None;
                }
                (false, removed)
            }
            NiriEvent::WindowFocusChanged { id } => {
                self.focused_window_id = id;
                for win in self.windows.values_mut() {
                    win.is_focused = Some(win.id) == id;
                }
                (false, true)
            }
        }
    }

    fn active_window_title_and_app(&self) -> (&str, &str) {
        let focused = self
            .focused_window_id
            .and_then(|id| self.windows.get(&id))
            .or_else(|| self.windows.values().find(|w| w.is_focused));

        let Some(window) = focused else {
            return ("", "");
        };

        let app_id = window.app_id.as_deref().unwrap_or("");
        let title = window
            .title
            .as_deref()
            .filter(|t| !t.is_empty())
            .or_else(|| (!app_id.is_empty()).then_some(app_id))
            .unwrap_or("");
        (title, app_id)
    }
}

pub struct BarCallbacks {
    pub on_toggle_wallpaper: Box<dyn Fn()>,
    pub on_toggle_screenshot: Box<dyn Fn()>,
    pub on_toggle_clipboard: Box<dyn Fn()>,
    pub on_toggle_notifications: Box<dyn Fn()>,
    pub on_toggle_control_center: Box<dyn Fn()>,
    pub on_toggle_wifi: Box<dyn Fn()>,
    pub on_toggle_bluetooth: Box<dyn Fn()>,
    pub on_toggle_session: Box<dyn Fn()>,
    pub on_toggle_overlay: Rc<dyn Fn(OverlayId)>,
    pub on_scroll_audio: Rc<dyn Fn(i8)>,
}

pub struct StatusBar {
    root: gtk4::CenterBox,
    left_box: gtk4::Box,
    center_box: gtk4::Box,
    right_box: gtk4::Box,
    wallpaper_trigger: gtk4::Button,
    tray_box: gtk4::Box,
    screenshot_trigger: gtk4::Button,
    clipboard_trigger: gtk4::Button,
    notif_wrap: gtk4::Overlay,
    notif_trigger: gtk4::Button,
    notif_dot: gtk4::Box,
    notif_count: gtk4::Label,
    wifi_wrap: gtk4::Overlay,
    wifi_trigger: gtk4::Button,
    wifi_icon: gtk4::Image,
    wifi_dot: gtk4::Box,
    wifi_ssid_label: gtk4::Label,
    audio_trigger: gtk4::Button,
    audio_trigger_icon: gtk4::Image,
    audio_trigger_label: gtk4::Label,
    battery_standalone: gtk4::Box,
    battery_standalone_icon: gtk4::Image,
    battery_standalone_label: gtk4::Label,
    bluetooth_trigger: gtk4::Button,
    power_trigger: gtk4::Button,
    qs_pill: gtk4::Box,
    qs_wifi_wrap: gtk4::Overlay,
    qs_wifi_icon: gtk4::Image,
    qs_wifi_dot: gtk4::Box,
    qs_wifi_ssid: gtk4::Label,
    qs_bt_icon: gtk4::Image,
    qs_audio_box: gtk4::Box,
    qs_audio_icon: gtk4::Image,
    qs_audio_label: gtk4::Label,
    qs_battery_box: gtk4::Box,
    qs_battery_icon: gtk4::Image,
    qs_battery_label: gtk4::Label,
    custom_modules: CustomModulesHost,
    workspaces: WorkspacesWidget,
    window_title: WindowTitleWidget,
    clock: ClockWidget,
    on_toggle_overlay: Rc<dyn Fn(OverlayId)>,
    scroll_audio_step: std::rc::Rc<std::cell::Cell<i8>>,
    show_window_title: bool,
    show_tray: bool,
    show_audio_icon: bool,
    show_audio_percent: bool,
    show_wifi_ssid: bool,
    show_battery: bool,
    show_battery_percent: bool,
    battery_low_threshold: u8,
    tray_icon_size: i32,
    tray_ignored_apps: Vec<String>,
    notif_show_count: bool,
    notif_show_dot: bool,
    notif_hide_when_dnd: bool,
    notif_in_layout: bool,
    last_unread: usize,
    last_dnd: bool,
    battery_present: bool,
    has_tray_items: bool,
    last_layout: (Vec<String>, Vec<String>, Vec<String>),
    state: BarState,
}

impl StatusBar {
    pub fn new(config: &Config, cb: BarCallbacks) -> Self {
        let BarCallbacks {
            on_toggle_wallpaper,
            on_toggle_screenshot,
            on_toggle_clipboard,
            on_toggle_notifications,
            on_toggle_control_center,
            on_toggle_wifi,
            on_toggle_bluetooth,
            on_toggle_session,
            on_toggle_overlay,
            on_scroll_audio,
        } = cb;

        let scroll_audio_step =
            Rc::new(std::cell::Cell::new(config.bar.modules.quick_settings.scroll_audio_step));

        let wallpaper_trigger = gtk4::Button::builder()
            .icon_name(&config.bar.modules.wallpaper_button.icon)
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text(&config.bar.modules.wallpaper_button.tooltip)
            .css_classes(["icon-btn", "wallpaper-trigger"])
            .build();
        wallpaper_trigger.connect_clicked(move |_| on_toggle_wallpaper());

        let tray_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(config.bar.modules.tray.spacing_px)
            .visible(false)
            .css_classes(["tray-box"])
            .build();

        let screenshot_trigger = gtk4::Button::builder()
            .icon_name("camera-photo-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Screenshot")
            .css_classes(["icon-btn", "bar-right-btn", "screenshot-trigger"])
            .build();
        screenshot_trigger.connect_clicked(move |_| on_toggle_screenshot());

        let clipboard_trigger = gtk4::Button::builder()
            .icon_name("edit-paste-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Clipboard")
            .css_classes(["icon-btn", "bar-right-btn", "clipboard-trigger"])
            .build();
        clipboard_trigger.connect_clicked(move |_| on_toggle_clipboard());

        // Notification Bell + unread coral dot / count badge
        let notif_trigger = gtk4::Button::builder()
            .icon_name("preferences-system-notifications-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Notifikasi")
            .css_classes(["icon-btn", "notif-trigger"])
            .build();
        notif_trigger.connect_clicked(move |_| on_toggle_notifications());

        let notif_dot = gtk4::Box::builder()
            .width_request(7)
            .height_request(7)
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .can_target(false)
            .visible(false)
            .css_classes(["notif-dot"])
            .build();

        let notif_count = gtk4::Label::builder()
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .can_target(false)
            .visible(false)
            .css_classes(["notif-count-badge"])
            .build();

        let notif_wrap = gtk4::Overlay::builder()
            .css_classes(["notif-trigger-wrap"])
            .child(&notif_trigger)
            .build();
        notif_wrap.add_overlay(&notif_dot);
        notif_wrap.add_overlay(&notif_count);

        // Standalone Wi-Fi trigger (used when `wifi` is in layout or `quick_settings.grouped` is false)
        let wifi_icon = gtk4::Image::builder()
            .icon_name("network-wireless-offline-symbolic")
            .pixel_size(15)
            .build();
        let wifi_ssid_label = gtk4::Label::builder()
            .visible(false)
            .css_classes(["wifi-ssid-label"])
            .build();
        let wifi_btn_content = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk4::Align::Center)
            .build();
        wifi_btn_content.append(&wifi_icon);
        wifi_btn_content.append(&wifi_ssid_label);
        let wifi_trigger = gtk4::Button::builder()
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Wi-Fi")
            .css_classes(["icon-btn", "wifi-trigger"])
            .child(&wifi_btn_content)
            .build();
        wifi_trigger.connect_clicked(move |_| on_toggle_wifi());

        let wifi_dot = gtk4::Box::builder()
            .width_request(7)
            .height_request(7)
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .can_target(false)
            .visible(false)
            .css_classes(["wifi-dot"])
            .build();

        let wifi_wrap = gtk4::Overlay::builder()
            .css_classes(["wifi-trigger-wrap"])
            .child(&wifi_trigger)
            .build();
        wifi_wrap.add_overlay(&wifi_dot);

        // Standalone Audio button (used when `quick_settings.grouped` is false)
        let audio_trigger_icon = gtk4::Image::builder()
            .icon_name("audio-volume-medium-symbolic")
            .pixel_size(15)
            .build();
        let audio_trigger_label = gtk4::Label::builder()
            .visible(false)
            .css_classes(["audio-pct"])
            .build();
        let audio_btn_content = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk4::Align::Center)
            .build();
        audio_btn_content.append(&audio_trigger_icon);
        audio_btn_content.append(&audio_trigger_label);
        let audio_trigger = gtk4::Button::builder()
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Audio")
            .css_classes(["icon-btn", "bar-right-btn", "audio-trigger"])
            .child(&audio_btn_content)
            .build();
        {
            let toggle_cc = Rc::clone(&on_toggle_overlay);
            audio_trigger.connect_clicked(move |_| toggle_cc(OverlayId::ControlCenter));
        }

        // Standalone Battery chip (used when `quick_settings.grouped` is false)
        let battery_standalone_icon = gtk4::Image::builder()
            .icon_name("battery-good-symbolic")
            .pixel_size(14)
            .build();
        let battery_standalone_label = gtk4::Label::builder()
            .label("100%")
            .css_classes(["battery-pct"])
            .build();
        let battery_standalone = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk4::Align::Center)
            .visible(false)
            .css_classes(["custom-module", "battery-chip"])
            .build();
        battery_standalone.append(&battery_standalone_icon);
        battery_standalone.append(&battery_standalone_label);

        // Optional standalone Bluetooth & Power buttons
        let bluetooth_trigger = gtk4::Button::builder()
            .icon_name("bluetooth-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Bluetooth")
            .css_classes(["icon-btn", "bar-right-btn", "bluetooth-trigger"])
            .build();
        bluetooth_trigger.connect_clicked(move |_| on_toggle_bluetooth());

        let power_trigger = gtk4::Button::builder()
            .icon_name("system-shutdown-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Menu Sesi & Daya")
            .css_classes(["icon-btn", "bar-right-btn", "power-trigger"])
            .build();
        power_trigger.connect_clicked(move |_| on_toggle_session());

        // Quick Settings Pill (grouped mode): Wi-Fi + Bluetooth + Audio + Battery
        let qs_wifi_icon = gtk4::Image::builder()
            .icon_name("network-wireless-offline-symbolic")
            .pixel_size(14)
            .build();
        let qs_wifi_dot = gtk4::Box::builder()
            .width_request(6)
            .height_request(6)
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .can_target(false)
            .visible(false)
            .css_classes(["wifi-dot"])
            .build();
        let qs_wifi_wrap = gtk4::Overlay::builder().child(&qs_wifi_icon).build();
        qs_wifi_wrap.add_overlay(&qs_wifi_dot);

        let qs_wifi_ssid = gtk4::Label::builder()
            .visible(false)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .max_width_chars(12)
            .css_classes(["wifi-ssid-label"])
            .build();

        let qs_bt_icon = gtk4::Image::builder()
            .icon_name("bluetooth-symbolic")
            .pixel_size(14)
            .visible(false)
            .build();

        let qs_audio_icon = gtk4::Image::builder()
            .icon_name("audio-volume-medium-symbolic")
            .pixel_size(14)
            .build();
        let qs_audio_label = gtk4::Label::builder()
            .visible(false)
            .css_classes(["battery-pct"])
            .build();
        let qs_audio_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(3)
            .valign(gtk4::Align::Center)
            .build();
        qs_audio_box.append(&qs_audio_icon);
        qs_audio_box.append(&qs_audio_label);

        let qs_battery_icon = gtk4::Image::builder()
            .icon_name("battery-good-symbolic")
            .pixel_size(14)
            .build();
        let qs_battery_label = gtk4::Label::builder()
            .label("100%")
            .css_classes(["battery-pct"])
            .build();
        let qs_battery_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(3)
            .valign(gtk4::Align::Center)
            .visible(false)
            .css_classes(["battery-chip"])
            .build();
        qs_battery_box.append(&qs_battery_icon);
        qs_battery_box.append(&qs_battery_label);

        let qs_pill = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .valign(gtk4::Align::Center)
            .tooltip_text("Control Center")
            .css_classes(["quick-settings-pill"])
            .build();
        qs_pill.set_cursor_from_name(Some("pointer"));
        qs_pill.append(&qs_wifi_wrap);
        qs_pill.append(&qs_wifi_ssid);
        qs_pill.append(&qs_bt_icon);
        qs_pill.append(&qs_audio_box);
        qs_pill.append(&qs_battery_box);
        {
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, _, _, _| on_toggle_control_center());
            qs_pill.add_controller(click);
        }
        // Attach scroll-wheel audio stepping on both grouped pill and standalone audio trigger.
        {
            let step_ref = Rc::clone(&scroll_audio_step);
            let on_scroll = Rc::clone(&on_scroll_audio);
            let scroll = gtk4::EventControllerScroll::new(
                gtk4::EventControllerScrollFlags::VERTICAL
                    | gtk4::EventControllerScrollFlags::DISCRETE,
            );
            scroll.connect_scroll(move |_, _, dy| {
                if dy == 0.0 {
                    return glib::Propagation::Proceed;
                }
                let step = step_ref.get();
                let delta = if dy < 0.0 { step } else { -step };
                on_scroll(delta);
                glib::Propagation::Stop
            });
            qs_pill.add_controller(scroll);
        }
        {
            let step_ref = Rc::clone(&scroll_audio_step);
            let scroll = gtk4::EventControllerScroll::new(
                gtk4::EventControllerScrollFlags::VERTICAL
                    | gtk4::EventControllerScrollFlags::DISCRETE,
            );
            scroll.connect_scroll(move |_, _, dy| {
                if dy == 0.0 {
                    return glib::Propagation::Proceed;
                }
                let step = step_ref.get();
                let delta = if dy < 0.0 { step } else { -step };
                on_scroll_audio(delta);
                glib::Propagation::Stop
            });
            audio_trigger.add_controller(scroll);
        }

        let custom_modules = CustomModulesHost::new();
        let workspaces = WorkspacesWidget::new(config);
        let window_title = WindowTitleWidget::new();
        let clock = ClockWidget::new(config.bar.modules.clock.clone());

        let left_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .valign(gtk4::Align::Center)
            .css_classes(["bar-left"])
            .build();
        let center_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .valign(gtk4::Align::Center)
            .css_classes(["bar-center"])
            .build();
        let right_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .valign(gtk4::Align::Center)
            .css_classes(["bar-right"])
            .build();

        let root = gtk4::CenterBox::builder()
            .css_classes(["bar"])
            .start_widget(&left_box)
            .center_widget(&center_box)
            .end_widget(&right_box)
            .build();

        let mut bar = Self {
            root,
            left_box,
            center_box,
            right_box,
            wallpaper_trigger,
            tray_box,
            screenshot_trigger,
            clipboard_trigger,
            notif_wrap,
            notif_trigger,
            notif_dot,
            notif_count,
            wifi_wrap,
            wifi_trigger,
            wifi_icon,
            wifi_dot,
            wifi_ssid_label,
            audio_trigger,
            audio_trigger_icon,
            audio_trigger_label,
            battery_standalone,
            battery_standalone_icon,
            battery_standalone_label,
            bluetooth_trigger,
            power_trigger,
            qs_pill,
            qs_wifi_wrap,
            qs_wifi_icon,
            qs_wifi_dot,
            qs_wifi_ssid,
            qs_bt_icon,
            qs_audio_box,
            qs_audio_icon,
            qs_audio_label,
            qs_battery_box,
            qs_battery_icon,
            qs_battery_label,
            custom_modules,
            workspaces,
            window_title,
            clock,
            on_toggle_overlay,
            scroll_audio_step,
            show_window_title: config.bar.modules.window_title.visible,
            show_tray: config.bar.modules.tray.visible,
            show_audio_icon: config.bar.modules.quick_settings.show_audio,
            show_audio_percent: config.bar.modules.quick_settings.show_audio_percent,
            show_wifi_ssid: config.bar.modules.quick_settings.show_wifi_ssid,
            show_battery: config.bar.modules.quick_settings.show_battery,
            show_battery_percent: config.bar.modules.quick_settings.show_battery_percent,
            battery_low_threshold: config.bar.modules.quick_settings.battery_low_threshold,
            tray_icon_size: config.bar.modules.tray.icon_size_px,
            tray_ignored_apps: config.bar.modules.tray.ignored_apps.clone(),
            notif_show_count: config.bar.modules.notification_badge.show_count,
            notif_show_dot: config.bar.modules.notification_badge.show_dot_when_unread,
            notif_hide_when_dnd: config.bar.modules.notification_badge.hide_when_dnd,
            notif_in_layout: false,
            last_unread: 0,
            last_dnd: false,
            battery_present: false,
            has_tray_items: false,
            last_layout: (Vec::new(), Vec::new(), Vec::new()),
            state: BarState::default(),
        };
        bar.apply_config(config);
        bar
    }

    pub fn apply_config(&mut self, config: &Config) {
        let bar = &config.bar;
        let mods = &bar.modules;
        let qs = &mods.quick_settings;

        self.root.set_height_request(bar.height_px);
        if bar.position == BarPosition::Bottom {
            self.root.add_css_class("bottom");
        } else {
            self.root.remove_css_class("bottom");
        }
        if bar.height_px <= 32 {
            self.root.add_css_class("compact");
        } else {
            self.root.remove_css_class("compact");
        }

        self.show_tray = mods.tray.visible;
        self.tray_icon_size = mods.tray.icon_size_px;
        self.tray_ignored_apps = mods
            .tray
            .ignored_apps
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        self.tray_box.set_spacing(mods.tray.spacing_px);

        self.show_audio_icon = qs.show_audio;
        self.show_audio_percent = qs.show_audio_percent;
        self.show_wifi_ssid = qs.show_wifi_ssid;
        self.show_battery = qs.show_battery;
        self.show_battery_percent = qs.show_battery_percent;
        self.battery_low_threshold = qs.battery_low_threshold;
        self.scroll_audio_step.set(qs.scroll_audio_step);

        self.notif_show_count = mods.notification_badge.show_count;
        self.notif_show_dot = mods.notification_badge.show_dot_when_unread;
        self.notif_hide_when_dnd = mods.notification_badge.hide_when_dnd;

        let icon_sz = config.geometry.icons.bar_icon_px;
        self.wifi_icon.set_pixel_size(icon_sz);
        self.audio_trigger_icon.set_pixel_size(icon_sz);
        self.qs_wifi_icon.set_pixel_size((icon_sz - 1).max(10));
        self.qs_bt_icon.set_pixel_size((icon_sz - 1).max(10));
        self.qs_audio_icon.set_pixel_size((icon_sz - 1).max(10));
        self.qs_battery_icon.set_pixel_size((icon_sz - 1).max(10));
        self.battery_standalone_icon
            .set_pixel_size((icon_sz - 1).max(10));

        self.wallpaper_trigger
            .set_icon_name(&mods.wallpaper_button.icon);
        set_button_icon_size(&self.wallpaper_trigger, icon_sz);
        set_button_icon_size(&self.screenshot_trigger, icon_sz);
        set_button_icon_size(&self.clipboard_trigger, icon_sz);
        set_button_icon_size(&self.notif_trigger, icon_sz);
        set_button_icon_size(&self.bluetooth_trigger, icon_sz);
        set_button_icon_size(&self.power_trigger, icon_sz);
        self.wallpaper_trigger
            .set_tooltip_text(Some(&mods.wallpaper_button.tooltip));
        self.wallpaper_trigger
            .set_visible(mods.wallpaper_button.visible);

        self.workspaces.widget().set_visible(mods.workspaces.visible);
        self.tray_box
            .set_visible(self.show_tray && self.has_tray_items);

        let right_has = |name: &str| bar.layout.right.iter().any(|s| s == name);
        let any_has = |name: &str| {
            bar.layout.left.iter().any(|s| s == name)
                || bar.layout.center.iter().any(|s| s == name)
                || right_has(name)
        };
        self.notif_in_layout = any_has("notifications");

        self.screenshot_trigger
            .set_visible(any_has("screenshot"));
        self.clipboard_trigger.set_visible(any_has("clipboard"));
        self.notif_wrap
            .set_visible(self.notif_in_layout && mods.notification_badge.visible);
        self.bluetooth_trigger
            .set_visible(any_has("bluetooth") || (!qs.grouped && qs.show_bluetooth));
        self.wifi_wrap
            .set_visible(any_has("wifi") || (!qs.grouped && qs.show_wifi));
        self.audio_trigger
            .set_visible(!qs.grouped && qs.show_audio);
        self.audio_trigger_label
            .set_visible(qs.show_audio_percent);
        self.battery_standalone
            .set_visible(!qs.grouped && qs.show_battery && self.battery_present);
        self.battery_standalone_label
            .set_visible(qs.show_battery_percent);
        self.power_trigger.set_visible(any_has("power"));

        self.qs_pill.set_visible(qs.grouped && any_has("quick_settings"));
        self.qs_wifi_wrap.set_visible(qs.show_wifi);
        self.qs_wifi_ssid.set_visible(qs.show_wifi_ssid && !self.qs_wifi_ssid.text().is_empty());
        self.qs_bt_icon.set_visible(qs.show_bluetooth);
        self.qs_audio_box.set_visible(qs.show_audio);
        self.qs_audio_label.set_visible(qs.show_audio_percent);
        self.qs_battery_box
            .set_visible(qs.show_battery && self.battery_present);
        self.qs_battery_label.set_visible(qs.show_battery_percent);

        self.clock.widget().set_visible(mods.clock.visible);
        self.clock.update_config(mods.clock.clone());
        let clock_click_cb = mods
            .clock
            .on_click_overlay
            .as_deref()
            .and_then(OverlayId::from_name)
            .map(|id| {
                let toggle = Rc::clone(&self.on_toggle_overlay);
                Rc::new(move || toggle(id)) as Rc<dyn Fn()>
            });
        self.clock.set_on_click(clock_click_cb);

        self.window_title.apply_config(&mods.window_title);
        self.show_window_title = mods.window_title.visible;
        if self.show_window_title {
            let (title, app_id) = self.state.active_window_title_and_app();
            self.window_title.update(title, app_id);
        } else {
            self.window_title.update("", "");
        }

        self.workspaces
            .set_config(config, &self.state.workspaces);
        self.custom_modules.apply(&config.custom_modules);

        // Repack bar slots dynamically when `bar.layout.{left,center,right}` changes.
        let mut effective_right = bar.layout.right.clone();
        if !qs.grouped {
            // When `quick_settings.grouped` is false, expand `quick_settings` into standalone items.
            if let Some(pos) = effective_right.iter().position(|s| s == "quick_settings") {
                effective_right.remove(pos);
                let mut offset = 0;
                for name in ["wifi", "bluetooth", "audio", "battery"] {
                    if !any_has(name) {
                        effective_right.insert(pos + offset, name.to_owned());
                        offset += 1;
                    }
                }
            }
        }
        let next_layout = (
            bar.layout.left.clone(),
            bar.layout.center.clone(),
            effective_right,
        );
        if self.last_layout != next_layout {
            self.repack_layout(&next_layout.0, &next_layout.1, &next_layout.2);
            self.last_layout = next_layout;
        }

        // Refresh notification badge presentation immediately after config changes.
        self.update_notifications_unread(self.last_unread, self.last_dnd);
    }

    fn module_widget(&self, name: &str) -> Option<gtk4::Widget> {
        let w: gtk4::Widget = match name {
            "wallpaper" => self.wallpaper_trigger.clone().upcast(),
            "workspaces" => self.workspaces.widget().clone().upcast(),
            "window_title" => self.window_title.widget().clone().upcast(),
            "tray" => self.tray_box.clone().upcast(),
            "screenshot" => self.screenshot_trigger.clone().upcast(),
            "clipboard" => self.clipboard_trigger.clone().upcast(),
            "notifications" => self.notif_wrap.clone().upcast(),
            "wifi" => self.wifi_wrap.clone().upcast(),
            "audio" => self.audio_trigger.clone().upcast(),
            "battery" => self.battery_standalone.clone().upcast(),
            "bluetooth" => self.bluetooth_trigger.clone().upcast(),
            "power" => self.power_trigger.clone().upcast(),
            "quick_settings" => self.qs_pill.clone().upcast(),
            "clock" => self.clock.widget().clone().upcast(),
            "custom_left" => self.custom_modules.left_widget().clone().upcast(),
            "custom_right" => self.custom_modules.right_widget().clone().upcast(),
            _ => return None,
        };
        Some(w)
    }

    fn repack_layout(&self, left: &[String], center: &[String], right: &[String]) {
        for container in [&self.left_box, &self.center_box, &self.right_box] {
            while let Some(child) = container.first_child() {
                container.remove(&child);
            }
        }
        let detach_and_append = |container: &gtk4::Box, names: &[String]| {
            for name in names {
                if let Some(widget) = self.module_widget(name) {
                    if let Some(parent) = widget.parent().and_then(|p| p.downcast::<gtk4::Box>().ok())
                    {
                        parent.remove(&widget);
                    }
                    container.append(&widget);
                }
            }
        };

        detach_and_append(&self.left_box, left);
        detach_and_append(&self.center_box, center);
        detach_and_append(&self.right_box, right);

        // Always keep user `custom_modules` mounted even if not explicitly listed in `layout`.
        let custom_l = self.custom_modules.left_widget();
        if custom_l.parent().is_none() {
            self.left_box.append(custom_l);
        }
        let custom_r = self.custom_modules.right_widget();
        if custom_r.parent().is_none() {
            self.right_box.prepend(custom_r);
        }
    }

    pub fn shutdown_custom_modules(&mut self) {
        self.custom_modules.shutdown();
    }

    pub fn widget(&self) -> &gtk4::CenterBox {
        &self.root
    }

    pub fn set_clock_listener(&self, cb: impl Fn(&clock::ClockSnapshot) + 'static) {
        self.clock.set_on_tick(cb);
    }

    pub fn set_wallpaper_open(&self, open: bool) {
        toggle_active(&self.wallpaper_trigger, open);
    }

    pub fn set_screenshot_open(&self, open: bool) {
        toggle_active(&self.screenshot_trigger, open);
    }

    pub fn set_clipboard_open(&self, open: bool) {
        toggle_active(&self.clipboard_trigger, open);
    }

    pub fn set_notifications_open(&self, open: bool) {
        toggle_active(&self.notif_trigger, open);
    }

    pub fn set_control_center_open(&self, open: bool) {
        toggle_active(&self.qs_pill, open);
    }

    pub fn set_wifi_open(&self, open: bool) {
        toggle_active(&self.wifi_trigger, open);
    }

    pub fn set_bluetooth_open(&self, open: bool) {
        toggle_active(&self.bluetooth_trigger, open);
    }

    pub fn set_session_open(&self, open: bool) {
        toggle_active(&self.power_trigger, open);
    }

    pub fn update_wifi_status(&self, status: &WifiStatus) {
        let icon_name = status_icon_name(status);
        self.wifi_icon.set_icon_name(Some(icon_name));
        self.qs_wifi_icon.set_icon_name(Some(icon_name));

        for dot in [&self.wifi_dot, &self.qs_wifi_dot] {
            dot.remove_css_class("connected");
            dot.remove_css_class("disconnected");
        }

        if !status.radio_enabled {
            self.wifi_trigger.add_css_class("disabled");
            self.wifi_dot.set_visible(false);
            self.qs_wifi_dot.set_visible(false);
            self.wifi_ssid_label.set_visible(false);
            self.qs_wifi_ssid.set_visible(false);
            self.wifi_trigger.set_tooltip_text(Some("Wi-Fi: Off"));
        } else if let Some(ssid) = &status.connected_ssid {
            self.wifi_trigger.remove_css_class("disabled");
            self.wifi_dot.add_css_class("connected");
            self.qs_wifi_dot.add_css_class("connected");
            self.wifi_dot.set_visible(true);
            self.qs_wifi_dot.set_visible(true);
            self.wifi_ssid_label.set_label(ssid);
            self.qs_wifi_ssid.set_label(ssid);
            self.wifi_ssid_label.set_visible(self.show_wifi_ssid);
            self.qs_wifi_ssid.set_visible(self.show_wifi_ssid);
            let tooltip = match status.signal {
                Some(sig) => format!("Wi-Fi: {ssid} ({sig}%)"),
                None => format!("Wi-Fi: {ssid}"),
            };
            self.wifi_trigger.set_tooltip_text(Some(&tooltip));
        } else {
            self.wifi_trigger.remove_css_class("disabled");
            self.wifi_dot.add_css_class("disconnected");
            self.qs_wifi_dot.add_css_class("disconnected");
            self.wifi_dot.set_visible(true);
            self.qs_wifi_dot.set_visible(true);
            self.wifi_ssid_label.set_visible(false);
            self.qs_wifi_ssid.set_visible(false);
            self.wifi_trigger
                .set_tooltip_text(Some("Wi-Fi: Not connected"));
        }
    }

    pub fn update_audio_status(&self, state: &AudioState) {
        let icon = volume_icon_name(state.volume, state.muted);
        self.qs_audio_icon.set_icon_name(Some(icon));
        self.audio_trigger_icon.set_icon_name(Some(icon));
        let pct_text = if state.muted {
            "M".to_owned()
        } else {
            format!("{}%", state.volume)
        };
        self.qs_audio_label.set_label(&pct_text);
        self.audio_trigger_label.set_label(&pct_text);
        self.qs_audio_label.set_visible(self.show_audio_percent);
        self.audio_trigger_label
            .set_visible(self.show_audio_percent);
        if state.muted {
            self.qs_audio_icon.add_css_class("muted");
            self.audio_trigger_icon.add_css_class("muted");
        } else {
            self.qs_audio_icon.remove_css_class("muted");
            self.audio_trigger_icon.remove_css_class("muted");
        }
    }

    pub fn update_battery_status(&mut self, state: &BatteryState) {
        self.battery_present = state.present;
        self.qs_battery_box
            .set_visible(self.show_battery && state.present);
        if !state.present {
            self.battery_standalone.set_visible(false);
            return;
        }
        let icon = state.icon_name();
        let pct_str = format!("{}%", state.percent);
        self.qs_battery_icon.set_icon_name(Some(icon));
        self.qs_battery_label.set_label(&pct_str);
        self.qs_battery_label.set_visible(self.show_battery_percent);
        self.battery_standalone_icon.set_icon_name(Some(icon));
        self.battery_standalone_label.set_label(&pct_str);
        self.battery_standalone_label
            .set_visible(self.show_battery_percent);

        for chip in [&self.qs_battery_box, &self.battery_standalone] {
            chip.remove_css_class("charging");
            chip.remove_css_class("low");
            if state.charging || state.full {
                chip.add_css_class("charging");
            } else if state.percent <= self.battery_low_threshold {
                chip.add_css_class("low");
            }
        }
    }

    pub fn update_notifications_unread(&mut self, unread: usize, dnd: bool) {
        self.last_unread = unread;
        self.last_dnd = dnd;
        let show_badge = !(self.notif_hide_when_dnd && dnd) && unread > 0;
        let show_dot = show_badge && self.notif_show_dot && !self.notif_show_count;
        let show_count = show_badge && self.notif_show_count;

        self.notif_dot.set_visible(show_dot);
        if show_count {
            self.notif_count.set_label(&unread.to_string());
            self.notif_count.set_visible(true);
        } else {
            self.notif_count.set_visible(false);
        }

        if dnd {
            self.notif_trigger
                .set_icon_name("notifications-disabled-symbolic");
            self.notif_trigger.add_css_class("dnd");
        } else {
            self.notif_trigger
                .set_icon_name("preferences-system-notifications-symbolic");
            self.notif_trigger.remove_css_class("dnd");
        }

        // When no standalone bell button is placed in `bar.layout`, surface unread badge on clock pill.
        if !self.notif_in_layout {
            self.clock
                .set_unread_badge(show_dot, show_count.then_some(unread));
        } else {
            self.clock.set_unread_badge(false, None);
        }
    }

    pub fn update_tray_items(&mut self, items: &[TrayItem], host: &TrayHost) {
        while let Some(child) = self.tray_box.first_child() {
            self.tray_box.remove(&child);
        }

        let visible_items: Vec<&TrayItem> = items
            .iter()
            .filter(|item| {
                let id_low = item.id.to_ascii_lowercase();
                let title_low = item.title.to_ascii_lowercase();
                !self
                    .tray_ignored_apps
                    .iter()
                    .any(|ign| id_low.contains(ign) || title_low.contains(ign))
            })
            .collect();

        self.has_tray_items = !visible_items.is_empty();
        self.tray_box
            .set_visible(self.show_tray && self.has_tray_items);

        for item in visible_items {
            let icon = build_tray_icon_image(item, self.tray_icon_size);
            let btn = gtk4::Button::builder()
                .can_focus(false)
                .focus_on_click(false)
                .tooltip_text(&item.tooltip)
                .css_classes(["icon-btn", "tray-btn"])
                .child(&icon)
                .build();

            let host_l = host.clone();
            let item_l = item.clone();
            btn.connect_clicked(move |_| {
                host_l.activate(&item_l);
            });

            if item.menu_path.is_some() {
                let host_r = host.clone();
                let item_r = item.clone();
                let btn_ref = btn.clone();
                let rclick = gtk4::GestureClick::builder().button(3).build();
                rclick.connect_released(move |_, _, _, _| {
                    let host_cb = host_r.clone();
                    let item_cb = item_r.clone();
                    let anchor = btn_ref.clone();
                    host_r.fetch_menu(&item_r, move |entries| {
                        if entries.is_empty() {
                            return;
                        }
                        show_tray_menu(&anchor, &host_cb, &item_cb, &entries);
                    });
                });
                btn.add_controller(rclick);
            }

            self.tray_box.append(&btn);
        }
    }

    pub fn handle_message(&mut self, msg: IpcMessage) {
        match msg {
            IpcMessage::Event(event) => {
                let (update_ws, update_title) = self.state.apply(event);
                if update_ws {
                    self.workspaces.update(&self.state.workspaces);
                }
                if update_title && self.show_window_title {
                    let (title, app_id) = self.state.active_window_title_and_app();
                    self.window_title.update(title, app_id);
                }
            }
            IpcMessage::Disconnected => {
                self.state.clear();
                self.workspaces.update(&self.state.workspaces);
                self.window_title.update("", "");
            }
        }
    }
}

fn build_tray_icon_image(item: &TrayItem, pixel_size: i32) -> gtk4::Image {
    let icon_theme = gdk::Display::default().map(|d| gtk4::IconTheme::for_display(&d));

    // 1. Direct absolute file path in IconName (used by many Electron/libappindicator apps)
    let name = item.icon_name.trim();
    if !name.is_empty() {
        let p = Path::new(name);
        if p.is_file() {
            let img = gtk4::Image::from_file(p);
            img.set_pixel_size(pixel_size);
            return img;
        }
    }

    // 2. Custom IconThemePath provided by the app (e.g. Spotify, Steam, Electron temp dir)
    if let Some(theme_dir) = item.icon_theme_path.as_deref().filter(|s| !s.is_empty()) {
        if !name.is_empty() {
            let base = Path::new(theme_dir);
            for candidate in [
                base.join(name),
                base.join(format!("{name}.png")),
                base.join(format!("{name}.svg")),
                base.join(format!("{name}.xpm")),
            ] {
                if candidate.is_file() {
                    let img = gtk4::Image::from_file(&candidate);
                    img.set_pixel_size(pixel_size);
                    return img;
                }
            }
        }
        if let Some(ref theme) = icon_theme {
            let existing = theme.search_path();
            if !existing.iter().any(|p| p == Path::new(theme_dir)) {
                theme.add_search_path(theme_dir);
            }
        }
    }

    // 3. System / app-augmented IconTheme match for IconName
    if !name.is_empty()
        && icon_theme
            .as_ref()
            .is_some_and(|theme| theme.has_icon(name))
    {
        return gtk4::Image::builder()
            .icon_name(name)
            .pixel_size(pixel_size)
            .build();
    }

    // 4. Embedded IconPixmap (raw ARGB32 -> RGBA8888 texture)
    if let Some(pixmap) = &item.icon_pixmap {
        let bytes = glib::Bytes::from(&pixmap.rgba);
        let stride = (pixmap.width as usize).saturating_mul(4);
        let tex = gdk::MemoryTexture::new(
            pixmap.width,
            pixmap.height,
            gdk::MemoryFormat::R8g8b8a8,
            &bytes,
            stride,
        );
        return gtk4::Image::builder()
            .paintable(&tex)
            .pixel_size(pixel_size)
            .build();
    }

    // 5. Fallback lookup by Id / Title in IconTheme (e.g. "spotify", "spotify-client")
    if let Some(ref theme) = icon_theme {
        let id_low = item.id.trim().to_lowercase();
        let title_low = item.title.trim().to_lowercase();
        for cand in [
            item.id.trim().to_owned(),
            id_low.clone(),
            format!("{id_low}-client"),
            title_low,
        ] {
            if !cand.is_empty() && theme.has_icon(&cand) {
                return gtk4::Image::builder()
                    .icon_name(&cand)
                    .pixel_size(pixel_size)
                    .build();
            }
        }
    }

    gtk4::Image::builder()
        .icon_name("application-x-executable-symbolic")
        .pixel_size(pixel_size)
        .build()
}

pub(crate) fn show_tray_menu(
    anchor: &impl IsA<gtk4::Widget>,
    host: &TrayHost,
    item: &TrayItem,
    entries: &[crate::tray::TrayMenuEntry],
) {
    let menu_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(2)
        .css_classes(["tray-menu-box"])
        .build();

    let popover = gtk4::Popover::builder()
        .has_arrow(false)
        .css_classes(["tray-popover"])
        .child(&menu_box)
        .build();
    popover.set_parent(anchor);

    for entry in entries {
        if entry.is_separator {
            let sep = gtk4::Separator::new(gtk4::Orientation::Horizontal);
            menu_box.append(&sep);
            continue;
        }
        let btn = gtk4::Button::builder()
            .label(&entry.label)
            .sensitive(entry.enabled)
            .can_focus(false)
            .focus_on_click(false)
            .css_classes(["tray-menu-item"])
            .build();
        if let Some(lbl) = btn.child().and_then(|w| w.downcast::<gtk4::Label>().ok()) {
            lbl.set_halign(gtk4::Align::Start);
            lbl.set_xalign(0.0);
        }
        let host_c = host.clone();
        let item_c = item.clone();
        let id = entry.id;
        let pop_c = popover.clone();
        btn.connect_clicked(move |_| {
            pop_c.popdown();
            host_c.click_menu_item(&item_c, id);
        });
        menu_box.append(&btn);
    }

    popover.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || {
            if p.parent().is_some() {
                p.unparent();
            }
        });
    });
    popover.popup();
}

pub(crate) fn set_fixed_scroll_height(scroll: &gtk4::ScrolledWindow, height: i32) {
    scroll.set_min_content_height(-1);
    scroll.set_max_content_height(height);
    scroll.set_min_content_height(height);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_anim_overlay_layout(
    anim_box: &crate::anim::AnimBox,
    card: &gtk4::Box,
    bar_position: BarPosition,
    anchor: PanelAnchor,
    width: i32,
    edge_margin_px: i32,
    gap_from_bar_px: i32,
    panel_anim: crate::anim::ResolvedPanelAnim,
) {
    // `.dropdown-card` has 12px left + 12px right CSS margin inside `anim_box`, so locking
    // `anim_box` to `width + 24` keeps the card at exact `config.panels.<panel>.width_px` px.
    card.set_width_request(width);
    anim_box.set_fixed_width(Some(width + 24));
    anim_box.set_halign(anchor.halign());
    anim_box.set_valign(anchor.valign());

    let (m_left, m_right, m_top, m_bottom) = if anchor.is_side_edge() {
        let ml = if anchor.is_left() { gap_from_bar_px } else { 0 };
        let mr = if anchor.is_right() { gap_from_bar_px } else { 0 };
        let mt = if anchor.valign() == gtk4::Align::Start {
            edge_margin_px
        } else {
            0
        };
        let mb = if anchor.valign() == gtk4::Align::End {
            edge_margin_px
        } else {
            0
        };
        (ml, mr, mt, mb)
    } else {
        let ml = if anchor.is_left() { edge_margin_px } else { 0 };
        let mr = if anchor.is_right() { edge_margin_px } else { 0 };
        let mt = if bar_position == BarPosition::Top && !anchor.is_bottom() {
            gap_from_bar_px
        } else {
            0
        };
        let mb = if bar_position == BarPosition::Bottom && anchor.is_bottom() {
            gap_from_bar_px
        } else {
            0
        };
        (ml, mr, mt, mb)
    };
    anim_box.set_margin_start(m_left);
    anim_box.set_margin_end(m_right);
    anim_box.set_margin_top(m_top);
    anim_box.set_margin_bottom(m_bottom);

    if anchor.is_side_edge() {
        card.remove_css_class("bottom");
        card.add_css_class("side");
    } else if bar_position == BarPosition::Bottom || anchor.is_bottom() {
        card.remove_css_class("side");
        card.add_css_class("bottom");
    } else {
        card.remove_css_class("side");
        card.remove_css_class("bottom");
    }
    anim_box.set_panel_anim(panel_anim);
}

fn set_button_icon_size(btn: &gtk4::Button, size: i32) {
    if let Some(img) = btn.child().and_then(|w| w.downcast::<gtk4::Image>().ok()) {
        img.set_pixel_size(size);
    }
}

fn toggle_active(widget: &impl IsA<gtk4::Widget>, active: bool) {
    if active {
        widget.add_css_class("active");
    } else {
        widget.remove_css_class("active");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(id: u64, idx: u8, output: &str, is_active: bool, is_focused: bool) -> Workspace {
        Workspace {
            id,
            idx,
            name: None,
            output: Some(output.to_owned()),
            is_urgent: false,
            is_active,
            is_focused,
            active_window_id: None,
        }
    }

    #[test]
    fn workspace_activation_scopes_active_per_output() {
        let mut state = BarState::default();
        state.apply(NiriEvent::WorkspacesChanged {
            workspaces: vec![
                ws(1, 1, "eDP-1", true, true),
                ws(2, 2, "eDP-1", false, false),
                ws(3, 1, "HDMI-A-1", true, false),
            ],
        });

        state.apply(NiriEvent::WorkspaceActivated {
            id: 2,
            focused: false,
        });

        assert!(!state.workspaces[0].is_active);
        assert!(state.workspaces[1].is_active);
        assert!(state.workspaces[2].is_active);
        assert!(state.workspaces[0].is_focused);
        assert!(!state.workspaces[1].is_focused);

        state.apply(NiriEvent::WorkspaceActivated {
            id: 3,
            focused: true,
        });

        assert!(state.workspaces[2].is_focused);
        assert!(!state.workspaces[0].is_focused);
    }

    #[test]
    fn active_window_title_fallback_and_close() {
        let mut state = BarState::default();
        state.apply(NiriEvent::WindowsChanged {
            windows: vec![
                Window {
                    id: 1,
                    title: Some("Editor".to_owned()),
                    app_id: Some("helix".to_owned()),
                    is_focused: true,
                },
                Window {
                    id: 2,
                    title: None,
                    app_id: Some("foot".to_owned()),
                    is_focused: false,
                },
            ],
        });
        assert_eq!(state.active_window_title_and_app(), ("Editor", "helix"));

        state.apply(NiriEvent::WindowFocusChanged { id: Some(2) });
        assert_eq!(state.active_window_title_and_app(), ("foot", "foot"));

        state.apply(NiriEvent::WindowClosed { id: 2 });
        assert_eq!(state.active_window_title_and_app(), ("", ""));
    }
}

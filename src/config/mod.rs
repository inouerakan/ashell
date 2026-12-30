pub mod bar;
pub mod panels;
pub mod preset;
pub mod theme;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use gtk4::gio::{self, FileMonitorEvent, prelude::*};
use serde::{Deserialize, Serialize};

pub use crate::anim::AnimationsConfig;
pub use bar::*;
pub use panels::*;
pub use preset::*;
pub use theme::*;

fn default_schema_version() -> u32 {
    2
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomModuleSide {
    Left,
    #[default]
    Right,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomModuleConfig {
    pub name: String,
    pub side: CustomModuleSide,
    pub icon: Option<String>,
    pub text: Option<String>,
    pub exec: Option<String>,
    pub on_click: Option<String>,
    pub on_right_click: Option<String>,
    pub stream: bool,
}

// Legacy v0.3 top-level structs accepted transparently on deserialize and migrated
// into `bar.modules.*` and `panels.*`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyClockConfig {
    time_format: Option<String>,
    date_format: Option<String>,
    show_date: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyWorkspacesConfig {
    hide_empty: Option<bool>,
    show_output_tooltip: Option<bool>,
    show_names: Option<bool>,
    scroll_to_switch: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyWallpaperConfig {
    pictures_dir: Option<String>,
    exclude_folders: Option<Vec<String>>,
    columns: Option<u32>,
    panel_width: Option<i32>,
    panel_max_height: Option<i32>,
    transition_type: Option<String>,
    transition_duration: Option<f64>,
    transition_fps: Option<u32>,
    restore_on_startup: Option<bool>,
    close_on_select: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyClipboardConfig {
    max_entries: Option<usize>,
    panel_width: Option<i32>,
    list_height: Option<i32>,
    close_on_select: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyWifiConfig {
    panel_width: Option<i32>,
    list_height: Option<i32>,
    auto_rescan_on_open: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyScreenshotConfig {
    panel_width: Option<i32>,
    capture_delay_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyControlCenterConfig {
    panel_width: Option<i32>,
    show_quick_tiles: Option<bool>,
    show_volume_slider: Option<bool>,
    show_mic_slider: Option<bool>,
    show_brightness_slider: Option<bool>,
    show_sink_switcher: Option<bool>,
    show_source_switcher: Option<bool>,
    show_battery_card: Option<bool>,
    show_power_profiles: Option<bool>,
    show_media_card: Option<bool>,
    show_session_button: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyBluetoothConfig {
    panel_width: Option<i32>,
    list_height: Option<i32>,
    auto_discover_on_open: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacySessionConfig {
    panel_width: Option<i32>,
    lock_command: Option<String>,
    suspend_command: Option<String>,
    reboot_command: Option<String>,
    shutdown_command: Option<String>,
    confirm_destructive: Option<bool>,
    show_lock: Option<bool>,
    show_suspend: Option<bool>,
    show_logout: Option<bool>,
    show_reboot: Option<bool>,
    show_shutdown: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyLauncherConfig {
    panel_width: Option<i32>,
    max_results: Option<usize>,
    max_height: Option<i32>,
    show_descriptions: Option<bool>,
    show_icons: Option<bool>,
    placeholder: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum LegacyToastPosition {
    TopRight,
    TopLeft,
    BottomRight,
    BottomLeft,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyNotificationsConfig {
    enabled: Option<bool>,
    panel_width: Option<i32>,
    list_height: Option<i32>,
    toast_width: Option<i32>,
    toast_position: Option<LegacyToastPosition>,
    toast_margin_x: Option<i32>,
    toast_margin_y: Option<i32>,
    default_timeout_ms: Option<u32>,
    max_toasts: Option<usize>,
    dnd_on_startup: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyTrayConfig {
    enabled: Option<bool>,
    icon_size: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct LegacyOsdConfig {
    enabled: Option<bool>,
    position: Option<BarPosition>,
    width: Option<i32>,
    margin: Option<i32>,
    timeout_ms: Option<u32>,
    volume_step: Option<i8>,
    brightness_step: Option<i8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(rename = "$schema_version", default = "default_schema_version")]
    pub schema_version: u32,
    pub preset: PresetSelectionConfig,
    pub typography: TypographyConfig,
    pub geometry: GeometryConfig,
    pub theme: ThemeConfig,
    pub bar: BarConfig,
    pub panels: PanelsConfig,
    pub animations: AnimationsConfig,
    pub custom_modules: Vec<CustomModuleConfig>,

    // Legacy v0.3 top-level blocks (migrated into `bar.modules` / `panels` by `sanitize()`).
    #[serde(rename = "clock", skip_serializing)]
    legacy_clock: Option<LegacyClockConfig>,
    #[serde(rename = "workspaces", skip_serializing)]
    legacy_workspaces: Option<LegacyWorkspacesConfig>,
    #[serde(rename = "wallpaper", skip_serializing)]
    legacy_wallpaper: Option<LegacyWallpaperConfig>,
    #[serde(rename = "clipboard", skip_serializing)]
    legacy_clipboard: Option<LegacyClipboardConfig>,
    #[serde(rename = "wifi", skip_serializing)]
    legacy_wifi: Option<LegacyWifiConfig>,
    #[serde(rename = "screenshot", skip_serializing)]
    legacy_screenshot: Option<LegacyScreenshotConfig>,
    #[serde(rename = "control_center", skip_serializing)]
    legacy_control_center: Option<LegacyControlCenterConfig>,
    #[serde(rename = "bluetooth", skip_serializing)]
    legacy_bluetooth: Option<LegacyBluetoothConfig>,
    #[serde(rename = "session", skip_serializing)]
    legacy_session: Option<LegacySessionConfig>,
    #[serde(rename = "launcher", skip_serializing)]
    legacy_launcher: Option<LegacyLauncherConfig>,
    #[serde(rename = "notifications", skip_serializing)]
    legacy_notifications: Option<LegacyNotificationsConfig>,
    #[serde(rename = "tray", skip_serializing)]
    legacy_tray: Option<LegacyTrayConfig>,
    #[serde(rename = "osd", skip_serializing)]
    legacy_osd: Option<LegacyOsdConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: default_schema_version(),
            preset: PresetSelectionConfig::default(),
            typography: TypographyConfig::default(),
            geometry: GeometryConfig::default(),
            theme: ThemeConfig::default(),
            bar: BarConfig::default(),
            panels: PanelsConfig::default(),
            animations: AnimationsConfig::default(),
            custom_modules: Vec::new(),
            legacy_clock: None,
            legacy_workspaces: None,
            legacy_wallpaper: None,
            legacy_clipboard: None,
            legacy_wifi: None,
            legacy_screenshot: None,
            legacy_control_center: None,
            legacy_bluetooth: None,
            legacy_session: None,
            legacy_launcher: None,
            legacy_notifications: None,
            legacy_tray: None,
            legacy_osd: None,
        }
    }
}

impl Config {
    /// Migrates v0.3 / v2.0 flat fields into their canonical v2.1 nested locations.
    fn migrate_legacy_fields(&mut self) {
        // Legacy `theme.*` fields -> `typography.*` / `geometry.radii.*`
        if let Some(family) = self.theme.font_family.take() {
            let cleaned = family.trim().replace('"', "");
            if !cleaned.is_empty() {
                self.typography.font_family = cleaned;
            }
        }
        if let Some(sz) = self.theme.font_size.take() {
            self.typography.sizes.bar_text_px = sz;
        }
        if let Some(pr) = self.theme.panel_radius.take() {
            self.geometry.radii.panel_card_px = pr;
        }
        if let Some(cr) = self.theme.card_radius.take() {
            self.geometry.radii.bento_card_px = cr;
        }
        if let Some(pill) = self.theme.pill_radius.take() {
            self.geometry.radii.pill_px = pill;
        }

        // Legacy `bar.*` flat fields -> `geometry.*` / `bar.floating.*` / `bar.modules.*` / `bar.layout.*`
        if let Some(px) = self.bar.padding_x.take() {
            self.geometry.spacing.bar_padding_x_px = px;
        }
        let mt = self.bar.margin_top.take();
        let mb = self.bar.margin_bottom.take();
        let ml = self.bar.margin_left.take();
        let mr = self.bar.margin_right.take();
        let fr = self.bar.floating_radius.take();
        if mt.is_some() || mb.is_some() || ml.is_some() || mr.is_some() || fr.is_some() {
            let top = mt.unwrap_or(0);
            let bottom = mb.unwrap_or(0);
            let left = ml.unwrap_or(0);
            let right = mr.unwrap_or(0);
            let rad = fr.unwrap_or(0);
            if top > 0 || bottom > 0 || left > 0 || right > 0 || rad > 0 {
                self.bar.floating.enabled = true;
                self.bar.floating.margin_top_px = top;
                self.bar.floating.margin_bottom_px = bottom;
                self.bar.floating.margin_left_px = left;
                self.bar.floating.margin_right_px = right;
                if rad > 0 {
                    self.bar.floating.radius_px = rad;
                }
            }
        }
        if let Some(isz) = self.bar.icon_size.take() {
            self.geometry.icons.bar_icon_px = isz;
        }
        if let Some(v) = self.bar.show_window_title.take() {
            self.bar.modules.window_title.visible = v;
        }
        if let Some(mc) = self.bar.window_title_max_chars.take() {
            self.bar.modules.window_title.max_chars = mc;
        }
        if let Some(v) = self.bar.show_wallpaper_button.take() {
            self.bar.modules.wallpaper_button.visible = v;
        }
        if let Some(v) = self.bar.show_workspaces.take() {
            self.bar.modules.workspaces.visible = v;
        }
        if let Some(v) = self.bar.show_tray.take() {
            self.bar.modules.tray.visible = v;
        }
        if let Some(v) = self.bar.show_quick_settings.take() {
            self.bar.modules.quick_settings.grouped = v;
        }
        if let Some(v) = self.bar.show_audio_icon.take() {
            self.bar.modules.quick_settings.show_audio = v;
        }
        if let Some(v) = self.bar.show_battery.take() {
            self.bar.modules.quick_settings.show_battery = v;
        }
        if let Some(v) = self.bar.show_battery_percent.take() {
            self.bar.modules.quick_settings.show_battery_percent = v;
        }
        if let Some(th) = self.bar.battery_low_threshold.take() {
            self.bar.modules.quick_settings.battery_low_threshold = th;
        }
        if let Some(v) = self.bar.show_clock.take() {
            self.bar.modules.clock.visible = v;
        }

        // Legacy button toggles mapped cleanly into `bar.layout.right` when explicitly specified.
        let right = &mut self.bar.layout.right;
        if let Some(v) = self.bar.show_screenshot_button.take() {
            toggle_layout_item(right, "screenshot", v, "clock");
        }
        if let Some(v) = self.bar.show_clipboard_button.take() {
            toggle_layout_item(right, "clipboard", v, "screenshot");
        }
        if let Some(v) = self.bar.show_notifications_button.take() {
            self.bar.modules.notification_badge.visible = v;
            toggle_layout_item(right, "notifications", v, "quick_settings");
        }
        if let Some(v) = self.bar.show_bluetooth_button.take() {
            toggle_layout_item(right, "bluetooth", v, "quick_settings");
        }
        if let Some(v) = self.bar.show_wifi_button.take() {
            toggle_layout_item(right, "wifi", v, "quick_settings");
        }
        if let Some(v) = self.bar.show_power_button.take() {
            toggle_layout_item(right, "power", v, "clock");
        }

        // Legacy top-level blocks
        if let Some(clk) = self.legacy_clock.take() {
            if let Some(v) = clk.time_format {
                self.bar.modules.clock.format_time = v;
            }
            if let Some(v) = clk.date_format {
                self.bar.modules.clock.format_date = v;
            }
            if let Some(v) = clk.show_date {
                self.bar.modules.clock.show_date = v;
            }
        }
        if let Some(ws) = self.legacy_workspaces.take() {
            if let Some(v) = ws.hide_empty {
                self.bar.modules.workspaces.show_empty = !v;
            }
            if let Some(v) = ws.show_output_tooltip {
                self.bar.modules.workspaces.show_output_tooltip = v;
            }
            if let Some(v) = ws.show_names {
                self.bar.modules.workspaces.display_mode = if v {
                    WorkspaceDisplayMode::Name
                } else {
                    WorkspaceDisplayMode::Number
                };
            }
            if let Some(v) = ws.scroll_to_switch {
                self.bar.modules.workspaces.scroll_switch = v;
            }
        }
        if let Some(wp) = self.legacy_wallpaper.take() {
            if let Some(v) = wp.pictures_dir {
                self.panels.wallpaper.pictures_dir = Some(v);
            }
            if let Some(v) = wp.exclude_folders {
                self.panels.wallpaper.excluded_folders = v;
            }
            if let Some(v) = wp.columns {
                self.panels.wallpaper.columns = v;
            }
            if let Some(v) = wp.panel_width {
                self.panels.wallpaper.width_px = v;
            }
            if let Some(v) = wp.panel_max_height {
                self.panels.wallpaper.max_height_px = v;
            }
            if let Some(v) = wp.transition_type {
                self.panels.wallpaper.awww_transition_type = v;
            }
            if let Some(v) = wp.transition_duration {
                self.panels.wallpaper.awww_transition_duration = v;
            }
            if let Some(v) = wp.transition_fps {
                self.panels.wallpaper.awww_transition_fps = v;
            }
            if let Some(v) = wp.restore_on_startup {
                self.panels.wallpaper.restore_on_startup = v;
            }
            if let Some(v) = wp.close_on_select {
                self.panels.wallpaper.close_on_select = v;
            }
        }
        if let Some(clip) = self.legacy_clipboard.take() {
            if let Some(v) = clip.max_entries {
                self.panels.clipboard.max_entries = v;
            }
            if let Some(v) = clip.panel_width {
                self.panels.clipboard.width_px = v;
            }
            if let Some(v) = clip.list_height {
                self.panels.clipboard.max_list_height_px = v;
            }
            if let Some(v) = clip.close_on_select {
                self.panels.clipboard.close_after_copy = v;
            }
        }
        if let Some(wifi) = self.legacy_wifi.take() {
            if let Some(v) = wifi.panel_width {
                self.panels.wifi.width_px = v;
            }
            if let Some(v) = wifi.list_height {
                self.panels.wifi.max_list_height_px = v;
            }
            if let Some(v) = wifi.auto_rescan_on_open {
                self.panels.wifi.auto_rescan_on_open = v;
            }
        }
        if let Some(shot) = self.legacy_screenshot.take() {
            if let Some(v) = shot.panel_width {
                self.panels.screenshot.width_px = v;
            }
            if let Some(v) = shot.capture_delay_ms {
                self.panels.screenshot.close_before_capture_delay_ms = v;
            }
        }
        if let Some(cc) = self.legacy_control_center.take() {
            if let Some(v) = cc.panel_width {
                self.panels.control_center.width_px = v;
            }
            if let Some(v) = cc.show_quick_tiles {
                self.panels.control_center.show_quick_tiles = v;
            }
            if let Some(v) = cc.show_volume_slider {
                self.panels.control_center.show_volume_slider = v;
            }
            if let Some(v) = cc.show_mic_slider {
                self.panels.control_center.show_mic_slider = v;
            }
            if let Some(v) = cc.show_brightness_slider {
                self.panels.control_center.show_brightness_slider = v;
            }
            if let Some(v) = cc.show_sink_switcher {
                self.panels.control_center.show_sink_switcher = v;
            }
            if let Some(v) = cc.show_source_switcher {
                self.panels.control_center.show_source_switcher = v;
            }
            if let Some(v) = cc.show_battery_card {
                self.panels.control_center.show_battery_card = v;
            }
            if let Some(v) = cc.show_power_profiles {
                self.panels.control_center.show_power_profiles = v;
            }
            if let Some(v) = cc.show_media_card {
                self.panels.control_center.show_media_card = v;
            }
            if let Some(v) = cc.show_session_button {
                self.panels.control_center.show_session_button = v;
            }
        }
        if let Some(bt) = self.legacy_bluetooth.take() {
            if let Some(v) = bt.panel_width {
                self.panels.bluetooth.width_px = v;
            }
            if let Some(v) = bt.list_height {
                self.panels.bluetooth.max_list_height_px = v;
            }
            if let Some(v) = bt.auto_discover_on_open {
                self.panels.bluetooth.auto_discovery_on_open = v;
            }
        }
        if let Some(sess) = self.legacy_session.take() {
            if let Some(v) = sess.panel_width {
                self.panels.session.width_px = v;
            }
            if let Some(v) = sess.lock_command {
                self.panels.session.lock_command = v;
            }
            if let Some(v) = sess.suspend_command {
                self.panels.session.suspend_command = v;
            }
            if let Some(v) = sess.reboot_command {
                self.panels.session.reboot_command = v;
            }
            if let Some(v) = sess.shutdown_command {
                self.panels.session.shutdown_command = v;
            }
            if let Some(v) = sess.confirm_destructive {
                self.panels.session.require_double_click_confirm = v;
            }
            if let Some(v) = sess.show_lock {
                self.panels.session.show_lock = v;
            }
            if let Some(v) = sess.show_suspend {
                self.panels.session.show_suspend = v;
            }
            if let Some(v) = sess.show_logout {
                self.panels.session.show_logout = v;
            }
            if let Some(v) = sess.show_reboot {
                self.panels.session.show_reboot = v;
            }
            if let Some(v) = sess.show_shutdown {
                self.panels.session.show_shutdown = v;
            }
        }
        if let Some(launch) = self.legacy_launcher.take() {
            if let Some(v) = launch.panel_width {
                self.panels.launcher.width_px = v;
            }
            if let Some(v) = launch.max_results {
                self.panels.launcher.max_results = v;
            }
            if let Some(v) = launch.max_height {
                self.panels.launcher.max_height_px = v;
            }
            if let Some(v) = launch.show_descriptions {
                self.panels.launcher.show_descriptions = v;
            }
            if let Some(v) = launch.show_icons {
                self.panels.launcher.show_icons = v;
            }
            if let Some(v) = launch.placeholder {
                self.panels.launcher.placeholder = v;
            }
        }
        if let Some(notif) = self.legacy_notifications.take() {
            if let Some(v) = notif.enabled {
                self.panels.notifications.enabled = v;
                self.panels.toasts.enabled = v;
            }
            if let Some(v) = notif.panel_width {
                self.panels.notifications.width_px = v;
            }
            if let Some(v) = notif.list_height {
                self.panels.notifications.max_list_height_px = v;
            }
            if let Some(v) = notif.toast_width {
                self.panels.toasts.width_px = v;
            }
            if let Some(pos) = notif.toast_position {
                self.panels.toasts.anchor = match pos {
                    LegacyToastPosition::TopRight => PanelAnchor::TopRight,
                    LegacyToastPosition::TopLeft => PanelAnchor::TopLeft,
                    LegacyToastPosition::BottomRight => PanelAnchor::BottomRight,
                    LegacyToastPosition::BottomLeft => PanelAnchor::BottomLeft,
                };
            }
            if let Some(v) = notif.toast_margin_x {
                self.panels.toasts.margin_right_px = v;
            }
            if let Some(v) = notif.toast_margin_y {
                self.panels.toasts.margin_top_px = v;
            }
            if let Some(v) = notif.default_timeout_ms {
                self.panels.toasts.default_timeout_ms = v;
            }
            if let Some(v) = notif.max_toasts {
                self.panels.toasts.max_visible = v;
            }
            if let Some(v) = notif.dnd_on_startup {
                self.panels.notifications.dnd_on_startup = v;
            }
        }
        if let Some(tray) = self.legacy_tray.take() {
            if let Some(v) = tray.enabled {
                self.bar.modules.tray.visible = v;
            }
            if let Some(v) = tray.icon_size {
                self.bar.modules.tray.icon_size_px = v;
                self.geometry.icons.tray_icon_px = v;
            }
        }
        if let Some(osd) = self.legacy_osd.take() {
            if let Some(v) = osd.enabled {
                self.panels.osd.enabled = v;
            }
            if let Some(v) = osd.position {
                self.panels.osd.anchor = match v {
                    BarPosition::Top => PanelAnchor::TopCenter,
                    BarPosition::Bottom => PanelAnchor::BottomCenter,
                };
            }
            if let Some(v) = osd.width {
                self.panels.osd.width_px = v;
            }
            if let Some(v) = osd.margin {
                self.panels.osd.margin_px = v;
            }
            if let Some(v) = osd.timeout_ms {
                self.panels.osd.timeout_ms = v;
            }
            if let Some(v) = osd.volume_step {
                self.panels.control_center.audio_step_percent = v;
            }
            if let Some(v) = osd.brightness_step {
                self.panels.control_center.brightness_step_percent = v;
            }
        }
    }

    pub fn sanitize(mut self) -> Self {
        self.migrate_legacy_fields();
        self.schema_version = 2;
        self.preset.sanitize();
        self.typography.sanitize();
        self.geometry.sanitize();
        self.theme.sanitize();
        self.bar.sanitize();
        self.panels.sanitize();
        self.animations = self.animations.sanitize();
        self
    }

    pub fn from_json_str(raw: &str) -> Result<Self, serde_json::Error> {
        let cfg: Self = serde_json::from_str(raw)?;
        Ok(cfg.sanitize())
    }

    pub fn to_pretty_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn load() -> Self {
        match resolve_config_path() {
            Some(path) => load_from_path(&path).unwrap_or_default(),
            None => Self::default(),
        }
    }
}

fn toggle_layout_item(list: &mut Vec<String>, item: &str, visible: bool, before_hint: &str) {
    let exists = list.iter().any(|s| s == item);
    if visible && !exists {
        if let Some(pos) = list.iter().position(|s| s == before_hint) {
            list.insert(pos, item.to_owned());
        } else {
            list.push(item.to_owned());
        }
    } else if !visible && exists {
        list.retain(|s| s != item);
    }
}

pub(crate) fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty())
    {
        return PathBuf::from(home).join(rest);
    }
    if raw == "~"
        && let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty())
    {
        return PathBuf::from(home);
    }
    PathBuf::from(raw)
}

pub fn resolve_config_path() -> Option<PathBuf> {
    let xdg_config = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let home = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let cwd = env::current_dir().ok();

    resolve_config_path_from(xdg_config.as_deref(), home.as_deref(), cwd.as_deref())
}

fn resolve_config_path_from(
    xdg_config: Option<&Path>,
    home: Option<&Path>,
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    let mut candidates = Vec::with_capacity(3);
    if let Some(dir) = xdg_config {
        candidates.push(dir.join("ashell/config.json"));
    }
    if let Some(dir) = home {
        candidates.push(dir.join(".config/ashell/config.json"));
    }
    if let Some(dir) = cwd {
        candidates.push(dir.join("config.json"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn preferred_watch_path() -> Option<PathBuf> {
    if let Some(existing) = resolve_config_path() {
        return Some(existing);
    }

    let xdg_dir = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(|v| PathBuf::from(v).join("ashell"));
    let home_dir = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|v| PathBuf::from(v).join(".config/ashell"));

    for dir in [xdg_dir, home_dir].into_iter().flatten() {
        if dir.is_dir() {
            return Some(dir.join("config.json"));
        }
    }
    None
}

fn load_from_path(path: &Path) -> Option<Config> {
    let content = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("ashell: gagal membaca {}: {err}", path.display());
            return None;
        }
    };
    // Editors that save in-place briefly truncate the file to 0 bytes before writing;
    // ignore the transient empty snapshot and wait for the follow-up write/ChangesDoneHint.
    if content.trim().is_empty() {
        return None;
    }
    match Config::from_json_str(&content) {
        Ok(cfg) => Some(cfg),
        Err(err) => {
            eprintln!("ashell: format {} tidak valid: {err}", path.display());
            None
        }
    }
}

/// Watches `config.json` via `gio::FileMonitor` (inotify) so edits reload live with zero polling.
/// If no `config.json` exists yet but `~/.config/ashell/` does, watches that directory so creating
/// `config.json` later applies immediately.
pub fn load_and_watch(on_change: impl Fn(Config) + 'static) -> Option<gio::FileMonitor> {
    let path = preferred_watch_path()?;
    eprintln!("ashell: config watched at {}", path.display());
    let parent = path.parent()?;
    let target_name = path.file_name()?.to_owned();
    let parent_file = gio::File::for_path(parent);

    let monitor = match parent_file
        .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
    {
        Ok(m) => m,
        Err(err) => {
            eprintln!(
                "ashell: config hot-reload disabled ({}): {err}",
                path.display()
            );
            return None;
        }
    };

    monitor.connect_changed(move |_monitor, file, other_file, event| {
        let matches = |f: &gio::File| f.basename().as_deref() == Some(Path::new(&target_name));
        let touches_target = matches(file) || other_file.is_some_and(matches);
        if !touches_target {
            return;
        }

        if matches!(
            event,
            FileMonitorEvent::ChangesDoneHint
                | FileMonitorEvent::Created
                | FileMonitorEvent::MovedIn
                | FileMonitorEvent::Renamed
        ) && path.is_file()
            && let Some(cfg) = load_from_path(&path)
        {
            on_change(cfg);
        }
    });

    Some(monitor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn legacy_v03_partial_json_migrates_and_sanitizes() {
        let raw = r##"{
            "preset": "catppuccin-soft",
            "theme": { "font_family": "\"Noto Sans\", sans-serif", "font_size": 99, "bar_opacity": 0.05, "panel_radius": 60, "colors": { "accent_sky": "#AABBCC" } },
            "bar": { "position": "bottom", "height": 999, "padding_x": 18, "margin_top": 6, "floating_radius": 100, "show_notifications_button": true, "show_wifi_button": true },
            "clock": { "time_format": "%H:%M:%S" },
            "workspaces": { "hide_empty": true, "show_names": true },
            "wallpaper": { "columns": 99, "transition_type": "invalid", "transition_duration": 9.0, "panel_width": 800 },
            "clipboard": { "max_entries": 2 },
            "notifications": { "toast_position": "bottom-left", "max_toasts": 20 },
            "tray": { "enabled": false, "icon_size": 14 },
            "osd": { "position": "top", "volume_step": 3 },
            "animations": { "enabled": false, "reveal_duration_ms": 250 }
        }"##;

        let cfg = Config::from_json_str(raw).unwrap();
        assert_eq!(cfg.preset.name.as_deref(), Some("catppuccin-soft"));
        assert_eq!(cfg.typography.font_family, "Noto Sans, sans-serif");
        assert_eq!(cfg.typography.sizes.bar_text_px, 32);
        assert_eq!(cfg.theme.bar_opacity, 0.1);
        assert_eq!(cfg.geometry.radii.panel_card_px, 48);
        assert_eq!(cfg.theme.colors.accent_sky, "#AABBCC");
        assert_eq!(cfg.theme.colors.bg_surface, "#F9F5F8");
        assert_eq!(cfg.bar.position, BarPosition::Bottom);
        assert_eq!(cfg.bar.height_px, 72);
        assert_eq!(cfg.geometry.spacing.bar_padding_x_px, 18);
        assert!(cfg.bar.floating.enabled);
        assert_eq!(cfg.bar.floating.margin_top_px, 6);
        assert_eq!(cfg.bar.floating.radius_px, 40);
        assert!(cfg.bar.modules.window_title.visible);
        assert!(cfg.bar.layout.right.iter().any(|s| s == "notifications"));
        assert!(cfg.bar.layout.right.iter().any(|s| s == "wifi"));
        assert!(!cfg.bar.modules.tray.visible);
        assert_eq!(cfg.bar.modules.tray.icon_size_px, 14);
        assert!(cfg.bar.modules.clock.needs_seconds());
        assert!(!cfg.bar.modules.workspaces.show_empty);
        assert_eq!(
            cfg.bar.modules.workspaces.display_mode,
            WorkspaceDisplayMode::Name
        );
        assert_eq!(cfg.panels.wallpaper.columns, 6);
        assert_eq!(cfg.panels.wallpaper.width_px, 800);
        assert_eq!(cfg.panels.wallpaper.awww_transition_type, "grow");
        assert_eq!(cfg.panels.wallpaper.awww_transition_duration, 5.0);
        assert_eq!(cfg.panels.clipboard.max_entries, 10);
        assert_eq!(cfg.panels.toasts.anchor, PanelAnchor::BottomLeft);
        assert_eq!(cfg.panels.toasts.max_visible, 8);
        assert_eq!(cfg.panels.osd.anchor, PanelAnchor::TopCenter);
        assert_eq!(cfg.panels.control_center.audio_step_percent, 3);
        assert_eq!(cfg.animations.effective_reveal_ms(), 0);

        // Serialized canonical dump omits legacy keys.
        let dumped = cfg.to_pretty_json().unwrap();
        assert!(!dumped.contains("\"clock\": {\n    \"time_format\""));
        assert!(dumped.contains("\"height_px\": 72"));
    }

    #[test]
    fn ultra_example_json_parses_cleanly_and_is_idempotent() {
        let raw = include_str!("../../docs/v2.1/config.ultra.example.json");
        let parsed: Config = serde_json::from_str(raw).unwrap();
        let sanitized = parsed.clone().sanitize();
        assert_eq!(parsed, sanitized);
        assert_eq!(sanitized.preset.name.as_deref(), Some("pastel-bento"));
        assert_eq!(sanitized.preset.mode, PresetMode::Extend);
        assert_eq!(sanitized.panels.launcher.top_offset_px, 96);
        assert_eq!(sanitized.panels.control_center.volume_max_percent, 120);
        assert_eq!(
            sanitized.bar.modules.clock.on_click_overlay.as_deref(),
            Some("notifications")
        );
        assert_eq!(sanitized.animations.stagger.offset_y_px, 10.0);
    }

    #[test]
    fn config_example_json_parses_cleanly() {
        let raw = include_str!("../../config.example.json");
        let parsed: Config = serde_json::from_str(raw).unwrap();
        let sanitized = parsed.clone().sanitize();
        assert_eq!(parsed, sanitized);
    }

    #[test]
    fn sanitize_clamps_extreme_v21_values() {
        let raw = r#"{
            "typography": { "scale": 9.0, "sizes": { "bar_text_px": 2, "osd_value_px": 200 }, "weights": { "bold": 50 } },
            "geometry": {
                "radii": { "panel_card_px": -5, "pill_px": 99999 },
                "borders": { "style": "wavy", "panel_width_px": 99 },
                "icons": { "tray_icon_px": 2 }
            },
            "theme": { "bar_opacity": 0.01, "panel_opacity": 5.0, "backdrop_dim_opacity": 0.99 },
            "bar": { "height_px": 5, "floating": { "enabled": true, "margin_top_px": 500, "radius_px": -2 } },
            "panels": {
                "wallpaper": { "width_px": 100, "columns": 20, "awww_transition_fps": 0 },
                "control_center": { "volume_max_percent": 250, "audio_step_percent": 0 },
                "toasts": { "default_timeout_ms": 100, "critical_timeout_ms": 50 },
                "osd": { "height_px": 4, "bar_height_px": 99 }
            },
            "animations": { "speed_multiplier": 99.0, "stagger": { "offset_y_px": 999.0 } }
        }"#;
        let cfg = Config::from_json_str(raw).unwrap();
        assert_eq!(cfg.typography.scale, 1.8);
        assert_eq!(cfg.typography.sizes.bar_text_px, 8);
        assert_eq!(cfg.typography.sizes.osd_value_px, 36);
        assert_eq!(cfg.typography.weights.bold, 100);
        assert_eq!(cfg.geometry.radii.panel_card_px, 0);
        assert_eq!(cfg.geometry.radii.pill_px, 9999);
        assert_eq!(cfg.geometry.borders.style, "solid");
        assert_eq!(cfg.geometry.borders.panel_width_px, 8);
        assert_eq!(cfg.geometry.icons.tray_icon_px, 10);
        assert_eq!(cfg.theme.bar_opacity, 0.1);
        assert_eq!(cfg.theme.panel_opacity, 1.0);
        assert_eq!(cfg.theme.backdrop_dim_opacity, 0.85);
        assert_eq!(cfg.bar.height_px, 22);
        assert_eq!(cfg.bar.floating.margin_top_px, 64);
        assert_eq!(cfg.bar.floating.radius_px, 0);
        assert_eq!(cfg.panels.wallpaper.width_px, 420);
        assert_eq!(cfg.panels.wallpaper.columns, 6);
        assert_eq!(cfg.panels.wallpaper.awww_transition_fps, 1);
        assert_eq!(cfg.panels.control_center.volume_max_percent, 150);
        assert_eq!(cfg.panels.control_center.audio_step_percent, 1);
        assert_eq!(cfg.panels.toasts.default_timeout_ms, 1000);
        assert_eq!(cfg.panels.toasts.critical_timeout_ms, 1000);
        assert_eq!(cfg.panels.osd.height_px, 28);
        assert_eq!(cfg.panels.osd.bar_height_px, 24);
        assert_eq!(cfg.animations.speed_multiplier, 4.0);
        assert_eq!(cfg.animations.stagger.offset_y_px, 64.0);
    }

    #[test]
    fn v03_config_without_v2_animations_fields_uses_smooth_defaults() {
        let minimal = Config::from_json_str("{}").unwrap();
        assert!(minimal.animations.enabled);
        assert!(!minimal.animations.reduce_motion);
        assert!(minimal.animations.spring_presets.contains_key("bento"));
        assert!(minimal.animations.spring_presets.contains_key("snappy"));
        assert!(minimal.animations.spring_presets.contains_key("bouncy"));
        assert!(minimal.animations.spring_presets.contains_key("silky"));

        let v2_partial = r##"{
            "animations": {
                "enabled": true,
                "reduce_motion": false,
                "speed_multiplier": 1.2,
                "reveal_duration_ms": 300,
                "panels": {
                    "control_center": {
                        "open": { "kind": "hinge-3d", "spring": "bento" },
                        "close": { "kind": "slide-edge", "spring": "snappy" }
                    }
                }
            }
        }"##;
        let cfg = Config::from_json_str(v2_partial).unwrap();
        let cc = cfg.animations.resolve_panel("control_center", false, 0.85);
        assert_eq!(cc.open.perspective, 900.0);
        assert!(cc.close.slide_edge.is_some());
    }

    #[test]
    fn resolves_config_path_in_priority_order() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ashell_cfg_test_{nanos}"));
        let xdg = root.join("xdg");
        let home = root.join("home");
        let cwd = root.join("cwd");

        assert_eq!(
            resolve_config_path_from(Some(&xdg), Some(&home), Some(&cwd)),
            None
        );

        let cwd_cfg = cwd.join("config.json");
        fs::create_dir_all(&cwd).unwrap();
        fs::write(&cwd_cfg, "{}").unwrap();
        assert_eq!(
            resolve_config_path_from(Some(&xdg), Some(&home), Some(&cwd)),
            Some(cwd_cfg)
        );

        let home_cfg = home.join(".config/ashell/config.json");
        fs::create_dir_all(home_cfg.parent().unwrap()).unwrap();
        fs::write(&home_cfg, "{}").unwrap();
        assert_eq!(
            resolve_config_path_from(Some(&xdg), Some(&home), Some(&cwd)),
            Some(home_cfg)
        );

        let xdg_cfg = xdg.join("ashell/config.json");
        fs::create_dir_all(xdg_cfg.parent().unwrap()).unwrap();
        fs::write(&xdg_cfg, "{}").unwrap();
        assert_eq!(
            resolve_config_path_from(Some(&xdg), Some(&home), Some(&cwd)),
            Some(xdg_cfg)
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_seconds_token_in_clock_format() {
        let def = ClockModuleConfig::default();
        assert!(!def.needs_seconds());
        let with_sec = ClockModuleConfig {
            format_time: "%H:%M:%S".to_owned(),
            ..def.clone()
        };
        assert!(with_sec.needs_seconds());
        let with_flag = ClockModuleConfig {
            show_seconds: true,
            ..def
        };
        assert!(with_flag.needs_seconds());
        assert_eq!(with_flag.effective_time_format(), "%H:%M:%S");
    }

    #[test]
    fn parses_complete_side_edge_panel_anchors() {
        let raw = r#"{
            "panels": {
                "control_center": { "anchor": "left-bottom" },
                "wifi": { "anchor": "right-top" },
                "osd": { "anchor": "left-center" },
                "toasts": { "anchor": "right-bottom" }
            }
        }"#;
        let cfg = Config::from_json_str(raw).unwrap();
        assert_eq!(cfg.panels.control_center.anchor, PanelAnchor::LeftBottom);
        assert!(cfg.panels.control_center.anchor.is_side_edge());
        assert!(cfg.panels.control_center.anchor.is_left());
        assert!(cfg.panels.control_center.anchor.is_bottom());
        assert_eq!(cfg.panels.wifi.anchor, PanelAnchor::RightTop);
        assert!(cfg.panels.wifi.anchor.is_right());
        assert_eq!(cfg.panels.osd.anchor, PanelAnchor::LeftCenter);
        assert_eq!(cfg.panels.osd.anchor.valign(), gtk4::Align::Center);
        assert_eq!(cfg.panels.toasts.anchor, PanelAnchor::RightBottom);
    }
}

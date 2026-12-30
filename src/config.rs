use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use gtk4::gio::{self, FileMonitorEvent, prelude::*};
use serde::Deserialize;

pub use crate::anim::AnimationsConfig;

const VALID_TRANSITIONS: &[&str] = &[
    "none", "simple", "fade", "left", "right", "top", "bottom", "wipe", "wave", "grow", "center",
    "any", "outer", "random",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BarPosition {
    #[default]
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToastPosition {
    #[default]
    TopRight,
    TopLeft,
    BottomRight,
    BottomLeft,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ThemeColorsConfig {
    pub bg_surface: String,
    pub bg_elevated: String,
    pub bg_subtle: String,
    pub bg_muted: String,
    pub border_hairline: String,
    pub border_strong: String,
    pub ink_primary: String,
    pub ink_secondary: String,
    pub ink_muted: String,
    pub accent_sky: String,
    pub accent_sky_hover: String,
    pub accent_sage: String,
    pub accent_sage_hover: String,
    pub accent_butter: String,
    pub accent_butter_hover: String,
    pub accent_peach: String,
    pub accent_coral: String,
    pub accent_lavender: String,
}

impl Default for ThemeColorsConfig {
    fn default() -> Self {
        Self {
            bg_surface: "#F9F5F8".to_owned(),
            bg_elevated: "#FFFFFF".to_owned(),
            bg_subtle: "#F2EEF1".to_owned(),
            bg_muted: "#E5E3E8".to_owned(),
            border_hairline: "rgba(28, 27, 31, 0.08)".to_owned(),
            border_strong: "rgba(28, 27, 31, 0.14)".to_owned(),
            ink_primary: "#1C1B1F".to_owned(),
            ink_secondary: "#6B6970".to_owned(),
            ink_muted: "#9D9BA2".to_owned(),
            accent_sky: "#B3D7E4".to_owned(),
            accent_sky_hover: "#A3CCDC".to_owned(),
            accent_sage: "#C2D6AE".to_owned(),
            accent_sage_hover: "#B3CA9C".to_owned(),
            accent_butter: "#E5DA8A".to_owned(),
            accent_butter_hover: "#DBD07A".to_owned(),
            accent_peach: "#F0BEA7".to_owned(),
            accent_coral: "#F2999B".to_owned(),
            accent_lavender: "#C5B8DE".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub font_family: String,
    pub font_size: i32,
    pub bar_opacity: f64,
    pub panel_opacity: f64,
    pub panel_radius: i32,
    pub card_radius: i32,
    pub pill_radius: i32,
    pub colors: ThemeColorsConfig,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            font_family: "\"Inter\", \"Plus Jakarta Sans\", \"Noto Sans\", sans-serif".to_owned(),
            font_size: 13,
            bar_opacity: 1.0,
            panel_opacity: 1.0,
            panel_radius: 24,
            card_radius: 16,
            pill_radius: 9999,
            colors: ThemeColorsConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    pub position: BarPosition,
    pub height: i32,
    pub padding_x: i32,
    pub margin_top: i32,
    pub margin_bottom: i32,
    pub margin_left: i32,
    pub margin_right: i32,
    pub floating_radius: i32,
    pub icon_size: i32,
    pub show_window_title: bool,
    pub window_title_max_chars: i32,
    pub show_wallpaper_button: bool,
    pub show_workspaces: bool,
    pub show_tray: bool,
    pub show_screenshot_button: bool,
    pub show_clipboard_button: bool,
    pub show_notifications_button: bool,
    pub show_quick_settings: bool,
    pub show_wifi_button: bool,
    pub show_audio_icon: bool,
    pub show_battery: bool,
    pub show_battery_percent: bool,
    pub battery_low_threshold: u8,
    pub show_bluetooth_button: bool,
    pub show_power_button: bool,
    pub show_clock: bool,
}

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            position: BarPosition::Top,
            height: 36,
            padding_x: 10,
            margin_top: 0,
            margin_bottom: 0,
            margin_left: 0,
            margin_right: 0,
            floating_radius: 0,
            icon_size: 15,
            show_window_title: true,
            window_title_max_chars: 64,
            show_wallpaper_button: true,
            show_workspaces: true,
            show_tray: true,
            show_screenshot_button: true,
            show_clipboard_button: true,
            show_notifications_button: true,
            show_quick_settings: true,
            show_wifi_button: false,
            show_audio_icon: true,
            show_battery: true,
            show_battery_percent: true,
            battery_low_threshold: 20,
            show_bluetooth_button: false,
            show_power_button: false,
            show_clock: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ClockConfig {
    pub time_format: String,
    pub date_format: String,
    pub show_date: bool,
}

impl Default for ClockConfig {
    fn default() -> Self {
        Self {
            time_format: "%H:%M".to_owned(),
            date_format: "%a, %d %b".to_owned(),
            show_date: true,
        }
    }
}

impl ClockConfig {
    pub fn needs_seconds(&self) -> bool {
        ["%S", "%T", "%X", "%r", "%s"]
            .iter()
            .any(|tok| self.time_format.contains(tok))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct WorkspacesConfig {
    pub hide_empty: bool,
    pub show_output_tooltip: bool,
    pub show_names: bool,
    pub scroll_to_switch: bool,
}

impl Default for WorkspacesConfig {
    fn default() -> Self {
        Self {
            hide_empty: false,
            show_output_tooltip: false,
            show_names: true,
            scroll_to_switch: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct WallpaperConfig {
    pub pictures_dir: Option<String>,
    pub exclude_folders: Vec<String>,
    pub columns: u32,
    pub panel_width: i32,
    pub panel_max_height: i32,
    pub transition_type: String,
    pub transition_duration: f64,
    pub transition_fps: u32,
    pub restore_on_startup: bool,
    pub close_on_select: bool,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            pictures_dir: None,
            exclude_folders: Vec::new(),
            columns: 3,
            panel_width: 720,
            panel_max_height: 440,
            transition_type: "grow".to_owned(),
            transition_duration: 0.6,
            transition_fps: 60,
            restore_on_startup: true,
            close_on_select: false,
        }
    }
}

impl WallpaperConfig {
    pub fn resolved_pictures_dir(&self) -> Option<PathBuf> {
        let raw = self.pictures_dir.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        let expanded = expand_tilde(raw);
        expanded.is_dir().then_some(expanded)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ClipboardConfig {
    pub max_entries: usize,
    pub panel_width: i32,
    pub list_height: i32,
    pub close_on_select: bool,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            max_entries: 50,
            panel_width: 380,
            list_height: 340,
            close_on_select: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct WifiConfig {
    pub panel_width: i32,
    pub list_height: i32,
    pub auto_rescan_on_open: bool,
}

impl Default for WifiConfig {
    fn default() -> Self {
        Self {
            panel_width: 360,
            list_height: 276,
            auto_rescan_on_open: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ScreenshotConfig {
    pub panel_width: i32,
    pub capture_delay_ms: u64,
}

impl Default for ScreenshotConfig {
    fn default() -> Self {
        Self {
            panel_width: 320,
            capture_delay_ms: 260,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ControlCenterConfig {
    pub panel_width: i32,
    pub show_quick_tiles: bool,
    pub show_volume_slider: bool,
    pub show_mic_slider: bool,
    pub show_brightness_slider: bool,
    pub show_sink_switcher: bool,
    pub show_source_switcher: bool,
    pub show_battery_card: bool,
    pub show_power_profiles: bool,
    pub show_media_card: bool,
    pub show_session_button: bool,
}

impl Default for ControlCenterConfig {
    fn default() -> Self {
        Self {
            panel_width: 380,
            show_quick_tiles: true,
            show_volume_slider: true,
            show_mic_slider: true,
            show_brightness_slider: true,
            show_sink_switcher: true,
            show_source_switcher: true,
            show_battery_card: true,
            show_power_profiles: true,
            show_media_card: true,
            show_session_button: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct BluetoothConfig {
    pub panel_width: i32,
    pub list_height: i32,
    pub auto_discover_on_open: bool,
}

impl Default for BluetoothConfig {
    fn default() -> Self {
        Self {
            panel_width: 360,
            list_height: 256,
            auto_discover_on_open: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SessionConfig {
    pub panel_width: i32,
    pub lock_command: String,
    pub suspend_command: String,
    pub reboot_command: String,
    pub shutdown_command: String,
    pub confirm_destructive: bool,
    pub show_lock: bool,
    pub show_suspend: bool,
    pub show_logout: bool,
    pub show_reboot: bool,
    pub show_shutdown: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            panel_width: 320,
            lock_command: "hyprlock".to_owned(),
            suspend_command: "systemctl suspend".to_owned(),
            reboot_command: "systemctl reboot".to_owned(),
            shutdown_command: "systemctl poweroff".to_owned(),
            confirm_destructive: true,
            show_lock: true,
            show_suspend: true,
            show_logout: true,
            show_reboot: true,
            show_shutdown: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub panel_width: i32,
    pub max_results: usize,
    pub max_height: i32,
    pub show_descriptions: bool,
    pub show_icons: bool,
    pub placeholder: String,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            panel_width: 520,
            max_results: 8,
            max_height: 420,
            show_descriptions: true,
            show_icons: true,
            placeholder: "Cari aplikasi...".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct NotificationsConfig {
    pub enabled: bool,
    pub panel_width: i32,
    pub list_height: i32,
    pub toast_width: i32,
    pub toast_position: ToastPosition,
    pub toast_margin_x: i32,
    pub toast_margin_y: i32,
    pub default_timeout_ms: u32,
    pub max_toasts: usize,
    pub dnd_on_startup: bool,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            panel_width: 380,
            list_height: 340,
            toast_width: 340,
            toast_position: ToastPosition::TopRight,
            toast_margin_x: 12,
            toast_margin_y: 10,
            default_timeout_ms: 5000,
            max_toasts: 3,
            dnd_on_startup: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct TrayConfig {
    pub enabled: bool,
    pub icon_size: i32,
}

impl Default for TrayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            icon_size: 15,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct OsdConfig {
    pub enabled: bool,
    pub position: BarPosition,
    pub width: i32,
    pub margin: i32,
    pub timeout_ms: u32,
    pub volume_step: i8,
    pub brightness_step: i8,
}

impl Default for OsdConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            position: BarPosition::Bottom,
            width: 248,
            margin: 36,
            timeout_ms: 1500,
            volume_step: 5,
            brightness_step: 5,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomModuleSide {
    Left,
    #[default]
    Right,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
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

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Optional active preset name under `~/.config/ashell/presets/<name>/`.
    /// When omitted, defaults to persisted preset state or embedded `pastel-bento`.
    pub preset: Option<String>,
    pub theme: ThemeConfig,
    pub bar: BarConfig,
    pub clock: ClockConfig,
    pub workspaces: WorkspacesConfig,
    pub wallpaper: WallpaperConfig,
    pub clipboard: ClipboardConfig,
    pub wifi: WifiConfig,
    pub screenshot: ScreenshotConfig,
    pub control_center: ControlCenterConfig,
    pub bluetooth: BluetoothConfig,
    pub session: SessionConfig,
    pub launcher: LauncherConfig,
    pub notifications: NotificationsConfig,
    pub tray: TrayConfig,
    pub osd: OsdConfig,
    pub animations: AnimationsConfig,
    pub custom_modules: Vec<CustomModuleConfig>,
}

impl Config {
    pub fn sanitize(mut self) -> Self {
        self.theme.font_size = self.theme.font_size.clamp(9, 24);
        if !self.theme.bar_opacity.is_finite() {
            self.theme.bar_opacity = 1.0;
        }
        self.theme.bar_opacity = self.theme.bar_opacity.clamp(0.2, 1.0);
        if !self.theme.panel_opacity.is_finite() {
            self.theme.panel_opacity = 1.0;
        }
        self.theme.panel_opacity = self.theme.panel_opacity.clamp(0.2, 1.0);
        self.theme.panel_radius = self.theme.panel_radius.clamp(0, 40);
        self.theme.card_radius = self.theme.card_radius.clamp(0, 32);
        self.theme.pill_radius = self.theme.pill_radius.clamp(0, 9999);

        self.bar.height = self.bar.height.clamp(24, 72);
        self.bar.padding_x = self.bar.padding_x.clamp(0, 48);
        self.bar.margin_top = self.bar.margin_top.clamp(0, 48);
        self.bar.margin_bottom = self.bar.margin_bottom.clamp(0, 48);
        self.bar.margin_left = self.bar.margin_left.clamp(0, 64);
        self.bar.margin_right = self.bar.margin_right.clamp(0, 64);
        self.bar.floating_radius = self.bar.floating_radius.clamp(0, 36);
        self.bar.icon_size = self.bar.icon_size.clamp(10, 24);
        self.bar.window_title_max_chars = self.bar.window_title_max_chars.clamp(12, 160);
        self.bar.battery_low_threshold = self.bar.battery_low_threshold.clamp(5, 50);

        if self.clock.time_format.trim().is_empty() {
            self.clock.time_format = "%H:%M".to_owned();
        }
        self.wallpaper.columns = self.wallpaper.columns.clamp(2, 6);
        self.wallpaper.panel_width = self.wallpaper.panel_width.clamp(420, 1400);
        self.wallpaper.panel_max_height = self.wallpaper.panel_max_height.clamp(220, 900);
        let tr = self.wallpaper.transition_type.trim().to_ascii_lowercase();
        self.wallpaper.transition_type = if VALID_TRANSITIONS.contains(&tr.as_str()) {
            tr
        } else {
            "grow".to_owned()
        };
        if !self.wallpaper.transition_duration.is_finite() {
            self.wallpaper.transition_duration = 0.6;
        }
        self.wallpaper.transition_duration = self.wallpaper.transition_duration.clamp(0.0, 5.0);
        self.wallpaper.transition_fps = self.wallpaper.transition_fps.clamp(1, 240);

        self.clipboard.max_entries = self.clipboard.max_entries.clamp(10, 500);
        self.clipboard.panel_width = self.clipboard.panel_width.clamp(300, 640);
        self.clipboard.list_height = self.clipboard.list_height.clamp(160, 720);

        self.wifi.panel_width = self.wifi.panel_width.clamp(300, 640);
        self.wifi.list_height = self.wifi.list_height.clamp(160, 720);

        self.screenshot.panel_width = self.screenshot.panel_width.clamp(260, 560);
        self.screenshot.capture_delay_ms = self.screenshot.capture_delay_ms.clamp(0, 2000);

        self.control_center.panel_width = self.control_center.panel_width.clamp(320, 560);

        self.bluetooth.panel_width = self.bluetooth.panel_width.clamp(300, 640);
        self.bluetooth.list_height = self.bluetooth.list_height.clamp(160, 720);

        self.session.panel_width = self.session.panel_width.clamp(260, 520);
        if self.session.lock_command.trim().is_empty() {
            self.session.lock_command = "hyprlock".to_owned();
        }
        if self.session.suspend_command.trim().is_empty() {
            self.session.suspend_command = "systemctl suspend".to_owned();
        }
        if self.session.reboot_command.trim().is_empty() {
            self.session.reboot_command = "systemctl reboot".to_owned();
        }
        if self.session.shutdown_command.trim().is_empty() {
            self.session.shutdown_command = "systemctl poweroff".to_owned();
        }

        self.launcher.panel_width = self.launcher.panel_width.clamp(380, 900);
        self.launcher.max_results = self.launcher.max_results.clamp(4, 24);
        self.launcher.max_height = self.launcher.max_height.clamp(200, 800);

        self.notifications.panel_width = self.notifications.panel_width.clamp(300, 640);
        self.notifications.list_height = self.notifications.list_height.clamp(160, 720);
        self.notifications.toast_width = self.notifications.toast_width.clamp(260, 520);
        self.notifications.toast_margin_x = self.notifications.toast_margin_x.clamp(0, 64);
        self.notifications.toast_margin_y = self.notifications.toast_margin_y.clamp(0, 64);
        self.notifications.default_timeout_ms =
            self.notifications.default_timeout_ms.clamp(1000, 30000);
        self.notifications.max_toasts = self.notifications.max_toasts.clamp(1, 6);

        self.tray.icon_size = self.tray.icon_size.clamp(10, 24);

        self.osd.width = self.osd.width.clamp(160, 480);
        self.osd.margin = self.osd.margin.clamp(0, 160);
        self.osd.timeout_ms = self.osd.timeout_ms.clamp(400, 5000);
        self.osd.volume_step = self.osd.volume_step.clamp(1, 25);
        self.osd.brightness_step = self.osd.brightness_step.clamp(1, 25);

        self.animations = self.animations.sanitize();
        self
    }

    pub fn load() -> Self {
        match resolve_config_path() {
            Some(path) => load_from_path(&path).unwrap_or_default(),
            None => Self::default(),
        }
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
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

fn resolve_config_path() -> Option<PathBuf> {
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
    match serde_json::from_str::<Config>(&content) {
        Ok(cfg) => Some(cfg.sanitize()),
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
    fn partial_json_overrides_only_specified_fields_and_sanitizes() {
        let raw = r##"{
            "theme": { "font_size": 99, "bar_opacity": 0.1, "colors": { "accent_sky": "#AABBCC" } },
            "bar": { "position": "bottom", "height": 999, "floating_radius": 100 },
            "clock": { "time_format": "%H:%M:%S" },
            "wallpaper": { "columns": 99, "transition_type": "invalid", "transition_duration": 9.0 },
            "clipboard": { "max_entries": 2 },
            "notifications": { "toast_position": "bottom-left" },
            "animations": { "enabled": false, "reveal_duration_ms": 250 }
        }"##;

        let cfg: Config = serde_json::from_str::<Config>(raw).unwrap().sanitize();
        assert_eq!(cfg.theme.font_size, 24);
        assert_eq!(cfg.theme.bar_opacity, 0.2);
        assert_eq!(cfg.theme.colors.accent_sky, "#AABBCC");
        assert_eq!(cfg.theme.colors.bg_surface, "#F9F5F8");
        assert_eq!(cfg.bar.position, BarPosition::Bottom);
        assert_eq!(cfg.bar.height, 72);
        assert_eq!(cfg.bar.floating_radius, 36);
        assert!(cfg.bar.show_window_title);
        assert!(cfg.clock.needs_seconds());
        assert_eq!(cfg.wallpaper.columns, 6);
        assert_eq!(cfg.wallpaper.transition_type, "grow");
        assert_eq!(cfg.wallpaper.transition_duration, 5.0);
        assert_eq!(cfg.clipboard.max_entries, 10);
        assert_eq!(cfg.notifications.toast_position, ToastPosition::BottomLeft);
        assert_eq!(cfg.animations.effective_reveal_ms(), 0);
    }

    #[test]
    fn config_example_json_parses_cleanly() {
        let raw = include_str!("../config.example.json");
        let parsed: Config = serde_json::from_str(raw).unwrap();
        let sanitized = parsed.clone().sanitize();
        assert_eq!(parsed, sanitized);
    }

    #[test]
    fn v03_config_without_v2_animations_fields_uses_smooth_defaults() {
        // v0.3 config with no animations block at all
        let minimal: Config = serde_json::from_str("{}").unwrap();
        let minimal = minimal.sanitize();
        assert!(minimal.animations.enabled);
        assert!(!minimal.animations.reduce_motion);
        assert!(minimal.animations.spring_presets.contains_key("bento"));
        assert!(minimal.animations.spring_presets.contains_key("snappy"));
        assert!(minimal.animations.spring_presets.contains_key("bouncy"));
        assert!(minimal.animations.spring_presets.contains_key("silky"));

        // v0.3 config with only reveal_duration_ms + v2 per-panel presets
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
        let cfg: Config = serde_json::from_str::<Config>(v2_partial)
            .unwrap()
            .sanitize();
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
        let def = ClockConfig::default();
        assert!(!def.needs_seconds());
        let with_sec = ClockConfig {
            time_format: "%H:%M:%S".to_owned(),
            ..def
        };
        assert!(with_sec.needs_seconds());
    }
}

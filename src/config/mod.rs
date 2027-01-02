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
    1
}
fn default_true() -> bool {
    true
}
fn default_lock_command() -> String {
    "hyprlock".to_owned()
}
fn default_wallpaper_dir() -> String {
    "~/Pictures/Wallpapers".to_owned()
}
fn default_wallpaper_excluded() -> Vec<String> {
    vec!["Screenshots".to_owned()]
}
fn default_awww_transition_type() -> String {
    "grow".to_owned()
}
fn default_awww_transition_fps() -> u32 {
    60
}
fn default_awww_transition_duration() -> f64 {
    0.85
}
fn default_clipboard_max_entries() -> usize {
    50
}
fn default_notification_max_history() -> usize {
    50
}
fn default_notification_timeout_ms() -> u32 {
    5000
}
fn default_audio_max_volume() -> u8 {
    120
}
fn default_step_percent() -> i8 {
    5
}
fn default_anim_speed() -> f64 {
    1.0
}
fn default_source_max_active() -> usize {
    32
}
fn default_image_max_cache_px() -> i32 {
    512
}

/// Canonical v0.6 behavior-only keys accepted at the top level of `config.json`.
pub const KNOWN_CONFIG_KEYS: &[&str] = &[
    "$schema_version",
    "lock_command",
    "wallpaper_dir",
    "wallpaper_excluded_folders",
    "awww_transition_type",
    "awww_transition_fps",
    "awww_transition_duration",
    "clipboard_max_entries",
    "clipboard_ignore_passwords",
    "notification_max_history",
    "notification_default_timeout_ms",
    "audio_max_volume_percent",
    "audio_step_percent",
    "brightness_step_percent",
    "reduce_motion",
    "animation_speed_multiplier",
    "power_saver_lite_anim",
    "fetch_remote_album_art",
    "source_max_active",
    "image_max_cache_px",
    "safe_mode_on_boot_error",
    "css_reset",
];

/// Legacy v0.3–v0.5 top-level visual/nested keys recognized for gentle migration.
const LEGACY_CONFIG_KEYS: &[&str] = &[
    "preset",
    "typography",
    "geometry",
    "theme",
    "bar",
    "panels",
    "animations",
    "custom_modules",
    "clock",
    "workspaces",
    "wallpaper",
    "clipboard",
    "wifi",
    "screenshot",
    "control_center",
    "bluetooth",
    "session",
    "launcher",
    "notifications",
    "tray",
    "osd",
];

const VALID_AWWW_TRANSITIONS: &[&str] = &[
    "none", "simple", "fade", "left", "right", "top", "bottom", "wipe", "wave", "grow", "center",
    "any", "outer", "random",
];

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

// Legacy v0.3–v0.5 compatibility deserialization structures (kept until Prompt 4 retires
// the hardcoded Rust UI; never serialized back into the thin v0.6 config dump).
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

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct LegacyVisualEnvelope {
    preset: Option<PresetSelectionConfig>,
    typography: Option<TypographyConfig>,
    geometry: Option<GeometryConfig>,
    theme: Option<ThemeConfig>,
    bar: Option<BarConfig>,
    panels: Option<PanelsConfig>,
    animations: Option<AnimationsConfig>,
    custom_modules: Option<Vec<CustomModuleConfig>>,
    clock: Option<LegacyClockConfig>,
    workspaces: Option<LegacyWorkspacesConfig>,
    wallpaper: Option<LegacyWallpaperConfig>,
    clipboard: Option<LegacyClipboardConfig>,
    wifi: Option<LegacyWifiConfig>,
    screenshot: Option<LegacyScreenshotConfig>,
    control_center: Option<LegacyControlCenterConfig>,
    bluetooth: Option<LegacyBluetoothConfig>,
    session: Option<LegacySessionConfig>,
    launcher: Option<LegacyLauncherConfig>,
    notifications: Option<LegacyNotificationsConfig>,
    tray: Option<LegacyTrayConfig>,
    osd: Option<LegacyOsdConfig>,
}

/// Thin v0.6 Cold Start configuration (`config.json`, behavior-only, 21 keys).
///
/// Visual tokens, layouts, bar position, and panel geometry live in `colors.css`,
/// `style.css`, and `widgets/*.xml`. Temporary `#[serde(skip)]` compatibility fields
/// remain populated until Prompt 4 retires the legacy hardcoded Rust UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(rename = "$schema_version", default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_lock_command")]
    pub lock_command: String,
    #[serde(default = "default_wallpaper_dir")]
    pub wallpaper_dir: String,
    #[serde(default = "default_wallpaper_excluded")]
    pub wallpaper_excluded_folders: Vec<String>,
    #[serde(default = "default_awww_transition_type")]
    pub awww_transition_type: String,
    #[serde(default = "default_awww_transition_fps")]
    pub awww_transition_fps: u32,
    #[serde(default = "default_awww_transition_duration")]
    pub awww_transition_duration: f64,
    #[serde(default = "default_clipboard_max_entries")]
    pub clipboard_max_entries: usize,
    #[serde(default = "default_true")]
    pub clipboard_ignore_passwords: bool,
    #[serde(default = "default_notification_max_history")]
    pub notification_max_history: usize,
    #[serde(default = "default_notification_timeout_ms")]
    pub notification_default_timeout_ms: u32,
    #[serde(default = "default_audio_max_volume")]
    pub audio_max_volume_percent: u8,
    #[serde(default = "default_step_percent")]
    pub audio_step_percent: i8,
    #[serde(default = "default_step_percent")]
    pub brightness_step_percent: i8,
    #[serde(default)]
    pub reduce_motion: bool,
    #[serde(default = "default_anim_speed")]
    pub animation_speed_multiplier: f64,
    #[serde(default = "default_true")]
    pub power_saver_lite_anim: bool,
    #[serde(default = "default_true")]
    pub fetch_remote_album_art: bool,
    #[serde(default = "default_source_max_active")]
    pub source_max_active: usize,
    #[serde(default = "default_image_max_cache_px")]
    pub image_max_cache_px: i32,
    #[serde(default = "default_true")]
    pub safe_mode_on_boot_error: bool,
    #[serde(default = "default_true")]
    pub css_reset: bool,

    // Temporary compatibility view for the pre-Tahap-4 native Rust UI (excluded from JSON dump).
    #[serde(skip)]
    pub has_legacy_visual_blocks: bool,
    #[serde(skip)]
    pub preset: PresetSelectionConfig,
    #[serde(skip)]
    pub typography: TypographyConfig,
    #[serde(skip)]
    pub geometry: GeometryConfig,
    #[serde(skip)]
    pub theme: ThemeConfig,
    #[serde(skip)]
    pub bar: BarConfig,
    #[serde(skip)]
    pub panels: PanelsConfig,
    #[serde(skip)]
    pub animations: AnimationsConfig,
    #[serde(skip)]
    pub custom_modules: Vec<CustomModuleConfig>,
}

/// Result returned by [`Config::parse_with_warnings`].
#[derive(Debug, Clone)]
pub struct ConfigLoadReport {
    pub config: Config,
    pub warnings: Vec<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub has_legacy_blocks: bool,
}

impl Default for Config {
    fn default() -> Self {
        let mut cfg = Self {
            schema_version: default_schema_version(),
            lock_command: default_lock_command(),
            wallpaper_dir: default_wallpaper_dir(),
            wallpaper_excluded_folders: default_wallpaper_excluded(),
            awww_transition_type: default_awww_transition_type(),
            awww_transition_fps: default_awww_transition_fps(),
            awww_transition_duration: default_awww_transition_duration(),
            clipboard_max_entries: default_clipboard_max_entries(),
            clipboard_ignore_passwords: true,
            notification_max_history: default_notification_max_history(),
            notification_default_timeout_ms: default_notification_timeout_ms(),
            audio_max_volume_percent: default_audio_max_volume(),
            audio_step_percent: default_step_percent(),
            brightness_step_percent: default_step_percent(),
            reduce_motion: false,
            animation_speed_multiplier: default_anim_speed(),
            power_saver_lite_anim: true,
            fetch_remote_album_art: true,
            source_max_active: default_source_max_active(),
            image_max_cache_px: default_image_max_cache_px(),
            safe_mode_on_boot_error: true,
            css_reset: true,
            has_legacy_visual_blocks: false,
            preset: PresetSelectionConfig::default(),
            typography: TypographyConfig::default(),
            geometry: GeometryConfig::default(),
            theme: ThemeConfig::default(),
            bar: BarConfig::default(),
            panels: PanelsConfig::default(),
            animations: AnimationsConfig::default(),
            custom_modules: Vec::new(),
        };
        cfg.sync_compat_from_thin();
        cfg
    }
}

impl Config {
    /// Parses `config.json` with non-fatal unknown-key warnings (plus closest typo suggestion)
    /// and gentle legacy migration when v0.3–v0.5 visual blocks are detected.
    pub fn parse_with_warnings(raw: &str) -> Result<ConfigLoadReport, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(raw)?;
        let mut warnings = Vec::new();
        let mut legacy_found = Vec::new();

        let obj = value.as_object();
        if let Some(map) = obj {
            for key in map.keys() {
                if KNOWN_CONFIG_KEYS.contains(&key.as_str()) {
                    continue;
                }
                if LEGACY_CONFIG_KEYS.contains(&key.as_str()) {
                    legacy_found.push(key.clone());
                    continue;
                }
                let hint = suggest_closest_key(key, KNOWN_CONFIG_KEYS)
                    .map(|s| format!(" — maksud Anda '{s}'?"))
                    .unwrap_or_default();
                warnings.push(format!("key tidak dikenal di config.json: '{key}'{hint}"));
            }
        }

        let mut cfg: Config = serde_json::from_value(value.clone())?;
        let has_legacy_blocks = !legacy_found.is_empty();
        cfg.has_legacy_visual_blocks = has_legacy_blocks;
        if has_legacy_blocks {
            legacy_found.sort();
            warnings.push(format!(
                "config.json memakai blok skema lama ({}). Di Cold Start v0.6, setelan visual dipindahkan ke colors.css, style.css, dan widgets/*.xml; field perilaku tetap dibaca otomatis.",
                legacy_found.join(", ")
            ));
            if let Ok(legacy) = serde_json::from_value::<LegacyVisualEnvelope>(value.clone()) {
                cfg.apply_legacy_envelope(legacy, obj);
            }
        }

        cfg = cfg.sanitize();
        Ok(ConfigLoadReport {
            config: cfg,
            warnings,
            has_legacy_blocks,
        })
    }

    /// Merges legacy v0.3–v0.5 blocks into compat fields and extracts behavior keys into the
    /// thin v0.6 struct whenever those keys were not explicitly set at the top level.
    fn apply_legacy_envelope(
        &mut self,
        env: LegacyVisualEnvelope,
        raw_obj: Option<&serde_json::Map<String, serde_json::Value>>,
    ) {
        let has_top = |k: &str| raw_obj.is_some_and(|m| m.contains_key(k));

        if let Some(p) = env.preset {
            self.preset = p;
        }
        if let Some(t) = env.typography {
            self.typography = t;
        }
        if let Some(g) = env.geometry {
            self.geometry = g;
        }
        if let Some(th) = env.theme {
            self.theme = th;
            self.migrate_legacy_theme_fields();
        }
        if let Some(b) = env.bar {
            self.bar = b;
            self.migrate_legacy_bar_fields();
        }
        if let Some(pan) = env.panels {
            if !has_top("lock_command") && !pan.session.lock_command.trim().is_empty() {
                self.lock_command = pan.session.lock_command.clone();
            }
            if !has_top("wallpaper_dir")
                && let Some(ref pdir) = pan.wallpaper.pictures_dir
                && !pdir.trim().is_empty()
            {
                self.wallpaper_dir = pdir.clone();
            }
            if !has_top("wallpaper_excluded_folders") {
                self.wallpaper_excluded_folders = pan.wallpaper.excluded_folders.clone();
            }
            if !has_top("awww_transition_type") {
                self.awww_transition_type = pan.wallpaper.awww_transition_type.clone();
            }
            if !has_top("awww_transition_fps") {
                self.awww_transition_fps = pan.wallpaper.awww_transition_fps;
            }
            if !has_top("awww_transition_duration") {
                self.awww_transition_duration = pan.wallpaper.awww_transition_duration;
            }
            if !has_top("clipboard_max_entries") {
                self.clipboard_max_entries = pan.clipboard.max_entries;
            }
            if !has_top("clipboard_ignore_passwords") {
                self.clipboard_ignore_passwords = pan.clipboard.ignore_password_managers;
            }
            if !has_top("notification_max_history") {
                self.notification_max_history = pan.notifications.max_history;
            }
            if !has_top("notification_default_timeout_ms") {
                self.notification_default_timeout_ms = pan.toasts.default_timeout_ms;
            }
            if !has_top("audio_max_volume_percent") {
                self.audio_max_volume_percent = pan.control_center.volume_max_percent;
            }
            if !has_top("audio_step_percent") {
                self.audio_step_percent = pan.control_center.audio_step_percent;
            }
            if !has_top("brightness_step_percent") {
                self.brightness_step_percent = pan.control_center.brightness_step_percent;
            }
            if !has_top("fetch_remote_album_art") {
                self.fetch_remote_album_art = pan.control_center.fetch_remote_album_art;
            }
            self.panels = pan;
        }
        if let Some(anim) = env.animations {
            if !has_top("reduce_motion") {
                self.reduce_motion = anim.reduce_motion;
            }
            if !has_top("animation_speed_multiplier") {
                self.animation_speed_multiplier = anim.speed_multiplier;
            }
            self.animations = anim;
        }
        if let Some(cm) = env.custom_modules {
            self.custom_modules = cm;
        }

        // Legacy v0.3 top-level blocks
        if let Some(clk) = env.clock {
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
        if let Some(ws) = env.workspaces {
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
        if let Some(wp) = env.wallpaper {
            if !has_top("wallpaper_dir")
                && let Some(v) = wp.pictures_dir
            {
                self.wallpaper_dir = v;
            }
            if !has_top("wallpaper_excluded_folders")
                && let Some(v) = wp.exclude_folders
            {
                self.wallpaper_excluded_folders = v;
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
            if !has_top("awww_transition_type")
                && let Some(v) = wp.transition_type
            {
                self.awww_transition_type = v;
            }
            if !has_top("awww_transition_duration")
                && let Some(v) = wp.transition_duration
            {
                self.awww_transition_duration = v;
            }
            if !has_top("awww_transition_fps")
                && let Some(v) = wp.transition_fps
            {
                self.awww_transition_fps = v;
            }
            if let Some(v) = wp.restore_on_startup {
                self.panels.wallpaper.restore_on_startup = v;
            }
            if let Some(v) = wp.close_on_select {
                self.panels.wallpaper.close_on_select = v;
            }
        }
        if let Some(clip) = env.clipboard {
            if !has_top("clipboard_max_entries")
                && let Some(v) = clip.max_entries
            {
                self.clipboard_max_entries = v;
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
        if let Some(wifi) = env.wifi {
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
        if let Some(shot) = env.screenshot {
            if let Some(v) = shot.panel_width {
                self.panels.screenshot.width_px = v;
            }
            if let Some(v) = shot.capture_delay_ms {
                self.panels.screenshot.close_before_capture_delay_ms = v;
            }
        }
        if let Some(cc) = env.control_center {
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
        if let Some(bt) = env.bluetooth {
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
        if let Some(sess) = env.session {
            if let Some(v) = sess.panel_width {
                self.panels.session.width_px = v;
            }
            if !has_top("lock_command")
                && let Some(v) = sess.lock_command
            {
                self.lock_command = v;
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
        if let Some(launch) = env.launcher {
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
        if let Some(notif) = env.notifications {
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
            if !has_top("notification_default_timeout_ms")
                && let Some(v) = notif.default_timeout_ms
            {
                self.notification_default_timeout_ms = v;
            }
            if let Some(v) = notif.max_toasts {
                self.panels.toasts.max_visible = v;
            }
            if let Some(v) = notif.dnd_on_startup {
                self.panels.notifications.dnd_on_startup = v;
            }
        }
        if let Some(tray) = env.tray {
            if let Some(v) = tray.enabled {
                self.bar.modules.tray.visible = v;
            }
            if let Some(v) = tray.icon_size {
                self.bar.modules.tray.icon_size_px = v;
                self.geometry.icons.tray_icon_px = v;
            }
        }
        if let Some(osd) = env.osd {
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
            if !has_top("audio_step_percent")
                && let Some(v) = osd.volume_step
            {
                self.audio_step_percent = v;
            }
            if !has_top("brightness_step_percent")
                && let Some(v) = osd.brightness_step
            {
                self.brightness_step_percent = v;
            }
        }
    }

    fn migrate_legacy_theme_fields(&mut self) {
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
    }

    fn migrate_legacy_bar_fields(&mut self) {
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
    }

    fn sync_compat_from_thin(&mut self) {
        self.panels.session.lock_command = self.lock_command.clone();
        self.panels.wallpaper.pictures_dir = Some(self.wallpaper_dir.clone());
        self.panels.wallpaper.excluded_folders = self.wallpaper_excluded_folders.clone();
        self.panels.wallpaper.awww_transition_type = self.awww_transition_type.clone();
        self.panels.wallpaper.awww_transition_fps = self.awww_transition_fps;
        self.panels.wallpaper.awww_transition_duration = self.awww_transition_duration;
        self.panels.clipboard.max_entries = self.clipboard_max_entries;
        self.panels.clipboard.ignore_password_managers = self.clipboard_ignore_passwords;
        self.panels.notifications.max_history = self.notification_max_history;
        self.panels.toasts.default_timeout_ms = self.notification_default_timeout_ms;
        self.panels.control_center.volume_max_percent = self.audio_max_volume_percent;
        self.panels.control_center.audio_step_percent = self.audio_step_percent;
        self.panels.control_center.brightness_step_percent = self.brightness_step_percent;
        self.panels.control_center.fetch_remote_album_art = self.fetch_remote_album_art;
        self.animations.reduce_motion = self.reduce_motion;
        self.animations.speed_multiplier = self.animation_speed_multiplier;
    }

    pub fn sanitize(mut self) -> Self {
        self.schema_version = 1;
        if self.lock_command.trim().is_empty() {
            self.lock_command = default_lock_command();
        }
        if self.wallpaper_dir.trim().is_empty() {
            self.wallpaper_dir = default_wallpaper_dir();
        }
        let trans = self.awww_transition_type.trim().to_ascii_lowercase();
        self.awww_transition_type = if VALID_AWWW_TRANSITIONS.contains(&trans.as_str()) {
            trans
        } else {
            default_awww_transition_type()
        };
        self.awww_transition_fps = self.awww_transition_fps.clamp(1, 240);
        if !self.awww_transition_duration.is_finite() {
            self.awww_transition_duration = default_awww_transition_duration();
        }
        self.awww_transition_duration = self.awww_transition_duration.clamp(0.0, 5.0);
        self.clipboard_max_entries = self.clipboard_max_entries.clamp(10, 500);
        self.notification_max_history = self.notification_max_history.clamp(10, 500);
        self.notification_default_timeout_ms =
            self.notification_default_timeout_ms.clamp(1000, 30_000);
        self.audio_max_volume_percent = self.audio_max_volume_percent.clamp(100, 150);
        self.audio_step_percent = self.audio_step_percent.clamp(1, 25);
        self.brightness_step_percent = self.brightness_step_percent.clamp(1, 25);
        if !self.animation_speed_multiplier.is_finite() {
            self.animation_speed_multiplier = 1.0;
        }
        self.animation_speed_multiplier = self.animation_speed_multiplier.clamp(0.25, 4.0);
        self.source_max_active = self.source_max_active.clamp(1, 128);
        self.image_max_cache_px = self.image_max_cache_px.clamp(64, 1024);

        self.sync_compat_from_thin();
        self.preset.sanitize();
        self.typography.sanitize();
        self.geometry.sanitize();
        self.theme.sanitize();
        self.bar.sanitize();
        self.panels.sanitize();
        self.animations = self.animations.sanitize();
        self
    }

    #[cfg(test)]
    pub fn from_json_str(raw: &str) -> Result<Self, serde_json::Error> {
        Ok(Self::parse_with_warnings(raw)?.config)
    }

    pub fn to_pretty_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn load() -> Self {
        let report = Self::load_with_report();
        for w in report.warnings {
            eprintln!("shellie: peringatan config: {w}");
        }
        report.config
    }

    pub fn load_with_report() -> ConfigLoadReport {
        match resolve_config_path() {
            Some(path) => load_report_from_path(&path).unwrap_or_else(|| ConfigLoadReport {
                config: Self::default(),
                warnings: Vec::new(),
                has_legacy_blocks: false,
            }),
            None => ConfigLoadReport {
                config: Self::default(),
                warnings: Vec::new(),
                has_legacy_blocks: false,
            },
        }
    }
}

pub(crate) fn suggest_closest_key<'a>(input: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let input_lc = input.to_ascii_lowercase();
    let max_dist = (input_lc.len() / 3).clamp(2, 4);
    let mut best: Option<(&'a str, usize)> = None;
    for &cand in candidates {
        let d = levenshtein(&input_lc, &cand.to_ascii_lowercase());
        if d <= max_dist && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((cand, d));
        }
    }
    best.map(|(k, _)| k)
}

pub(crate) fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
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

/// Resolves the primary user config directory (`$XDG_CONFIG_HOME/shellie` or `~/.config/shellie`).
pub fn user_config_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("shellie");
    }
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".config/shellie");
    }
    PathBuf::from("./.config/shellie")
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
        candidates.push(dir.join("shellie/config.json"));
    }
    if let Some(dir) = home {
        candidates.push(dir.join(".config/shellie/config.json"));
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
        .map(|v| PathBuf::from(v).join("shellie"));
    let home_dir = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|v| PathBuf::from(v).join(".config/shellie"));

    for dir in [xdg_dir, home_dir].into_iter().flatten() {
        if dir.is_dir() {
            return Some(dir.join("config.json"));
        }
    }
    None
}

fn load_report_from_path(path: &Path) -> Option<ConfigLoadReport> {
    let content = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) => {
            eprintln!("shellie: gagal membaca {}: {err}", path.display());
            return None;
        }
    };
    if content.trim().is_empty() {
        return None;
    }
    match Config::parse_with_warnings(&content) {
        Ok(report) => Some(report),
        Err(err) => {
            eprintln!("shellie: format {} tidak valid: {err}", path.display());
            None
        }
    }
}

/// Watches `config.json` via `gio::FileMonitor` (inotify) so edits reload live with zero polling.
pub fn load_and_watch(on_change: impl Fn(Config) + 'static) -> Option<gio::FileMonitor> {
    let path = preferred_watch_path()?;
    eprintln!("shellie: config watched at {}", path.display());
    let parent = path.parent()?;
    let target_name = path.file_name()?.to_owned();
    let parent_file = gio::File::for_path(parent);

    let monitor = match parent_file
        .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
    {
        Ok(m) => m,
        Err(err) => {
            eprintln!(
                "shellie: config hot-reload disabled ({}): {err}",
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
            && let Some(report) = load_report_from_path(&path)
        {
            for w in report.warnings {
                eprintln!("shellie: peringatan config: {w}");
            }
            on_change(report.config);
        }
    });

    Some(monitor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn thin_v06_template_config_parses_cleanly_with_zero_warnings() {
        let raw = include_str!("../../docs/v0.6/template/config.json");
        let report = Config::parse_with_warnings(raw).unwrap();
        assert!(report.warnings.is_empty(), "warnings: {:?}", report.warnings);
        assert!(!report.has_legacy_blocks);
        let dumped = report.config.to_pretty_json().unwrap();
        let reparsed = Config::parse_with_warnings(&dumped).unwrap();
        assert!(reparsed.warnings.is_empty());
        assert_eq!(report.config, reparsed.config);
        assert_eq!(reparsed.config.schema_version, 1);
        assert_eq!(reparsed.config.source_max_active, 32);
        assert_eq!(reparsed.config.image_max_cache_px, 512);
        assert!(reparsed.config.safe_mode_on_boot_error);
        assert!(reparsed.config.power_saver_lite_anim);
    }

    #[test]
    fn unknown_key_emits_non_fatal_warning_with_typo_suggestion() {
        let raw = r#"{
            "lock_comand": "swaylock",
            "clipbord_max_entries": 80,
            "totally_unrelated_xyz_field": true
        }"#;
        let report = Config::parse_with_warnings(raw).unwrap();
        assert_eq!(report.warnings.len(), 3);
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("lock_comand") && w.contains("lock_command"))
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("clipbord_max_entries") && w.contains("clipboard_max_entries"))
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("totally_unrelated_xyz_field"))
        );
    }

    #[test]
    fn sanitize_clamps_extreme_v06_values() {
        let raw = r#"{
            "awww_transition_type": "invalid",
            "awww_transition_fps": 0,
            "awww_transition_duration": 99.0,
            "clipboard_max_entries": 2,
            "notification_max_history": 9999,
            "notification_default_timeout_ms": 50,
            "audio_max_volume_percent": 250,
            "audio_step_percent": 0,
            "brightness_step_percent": 99,
            "animation_speed_multiplier": 20.0,
            "source_max_active": 0,
            "image_max_cache_px": 8000
        }"#;
        let cfg = Config::from_json_str(raw).unwrap();
        assert_eq!(cfg.awww_transition_type, "grow");
        assert_eq!(cfg.awww_transition_fps, 1);
        assert_eq!(cfg.awww_transition_duration, 5.0);
        assert_eq!(cfg.clipboard_max_entries, 10);
        assert_eq!(cfg.notification_max_history, 500);
        assert_eq!(cfg.notification_default_timeout_ms, 1000);
        assert_eq!(cfg.audio_max_volume_percent, 150);
        assert_eq!(cfg.audio_step_percent, 1);
        assert_eq!(cfg.brightness_step_percent, 25);
        assert_eq!(cfg.animation_speed_multiplier, 4.0);
        assert_eq!(cfg.source_max_active, 1);
        assert_eq!(cfg.image_max_cache_px, 1024);
    }

    #[test]
    fn legacy_v05_and_v03_json_migrates_softly_and_dumps_thin_only() {
        let raw = r##"{
            "preset": "catppuccin-soft",
            "theme": { "font_family": "\"Noto Sans\", sans-serif", "font_size": 99, "bar_opacity": 0.05, "panel_radius": 60, "colors": { "accent_sky": "#AABBCC" } },
            "bar": { "position": "bottom", "height": 999, "padding_x": 18, "margin_top": 6, "floating_radius": 100 },
            "panels": {
                "session": { "lock_command": "swaylock -f" },
                "control_center": { "volume_max_percent": 140, "audio_step_percent": 3 }
            },
            "clipboard": { "max_entries": 2 },
            "animations": { "reduce_motion": true, "speed_multiplier": 1.5 }
        }"##;

        let report = Config::parse_with_warnings(raw).unwrap();
        assert!(report.has_legacy_blocks);
        assert!(report.warnings.iter().any(|w| w.contains("Cold Start v0.6")));
        let cfg = report.config;
        assert_eq!(cfg.lock_command, "swaylock -f");
        assert_eq!(cfg.audio_max_volume_percent, 140);
        assert_eq!(cfg.audio_step_percent, 3);
        assert_eq!(cfg.clipboard_max_entries, 10);
        assert!(cfg.reduce_motion);
        assert_eq!(cfg.animation_speed_multiplier, 1.5);
        assert_eq!(cfg.preset.name.as_deref(), Some("catppuccin-soft"));
        assert_eq!(cfg.bar.position, BarPosition::Bottom);
        assert_eq!(cfg.bar.height_px, 72);

        // Serialized canonical dump contains ONLY thin v0.6 keys.
        let dumped = cfg.to_pretty_json().unwrap();
        let val: serde_json::Value = serde_json::from_str(&dumped).unwrap();
        let keys: Vec<&str> = val
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys.len(), KNOWN_CONFIG_KEYS.len());
        assert!(!dumped.contains("\"theme\""));
        assert!(!dumped.contains("\"panels\""));
    }

    #[test]
    fn config_example_json_parses_cleanly_and_is_thin() {
        let raw = include_str!("../../config.example.json");
        let report = Config::parse_with_warnings(raw).unwrap();
        assert!(report.warnings.is_empty());
        assert!(!report.has_legacy_blocks);
        assert!(report.config.css_reset);

        let disabled = Config::parse_with_warnings(r#"{"css_reset": false}"#).unwrap();
        assert!(!disabled.config.css_reset);
        assert!(disabled.warnings.is_empty());
    }

    #[test]
    fn resolves_config_path_in_priority_order() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("shellie_cfg_test_{nanos}"));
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

        let home_cfg = home.join(".config/shellie/config.json");
        fs::create_dir_all(home_cfg.parent().unwrap()).unwrap();
        fs::write(&home_cfg, "{}").unwrap();
        assert_eq!(
            resolve_config_path_from(Some(&xdg), Some(&home), Some(&cwd)),
            Some(home_cfg)
        );

        let xdg_cfg = xdg.join("shellie/config.json");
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

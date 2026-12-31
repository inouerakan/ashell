use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::expand_tilde;

const VALID_TRANSITIONS: &[&str] = &[
    "none", "simple", "fade", "left", "right", "top", "bottom", "wipe", "wave", "grow", "center",
    "any", "outer", "random",
];

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PanelAnchor {
    TopLeft,
    TopCenter,
    #[default]
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
    LeftTop,
    LeftCenter,
    LeftBottom,
    RightTop,
    RightCenter,
    RightBottom,
    Center,
}

#[allow(dead_code)]
impl PanelAnchor {
    pub fn origin_x(self) -> f32 {
        match self {
            Self::TopLeft | Self::BottomLeft | Self::LeftTop | Self::LeftCenter | Self::LeftBottom => 0.0,
            Self::TopCenter | Self::BottomCenter | Self::Center => 0.5,
            Self::TopRight
            | Self::BottomRight
            | Self::RightTop
            | Self::RightCenter
            | Self::RightBottom => 1.0,
        }
    }

    pub fn is_bottom(self) -> bool {
        matches!(
            self,
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight | Self::LeftBottom | Self::RightBottom
        )
    }

    pub fn is_right(self) -> bool {
        matches!(
            self,
            Self::TopRight | Self::BottomRight | Self::RightTop | Self::RightCenter | Self::RightBottom
        )
    }

    pub fn is_left(self) -> bool {
        matches!(
            self,
            Self::TopLeft | Self::BottomLeft | Self::LeftTop | Self::LeftCenter | Self::LeftBottom
        )
    }

    pub fn is_side_edge(self) -> bool {
        matches!(
            self,
            Self::LeftTop
                | Self::LeftCenter
                | Self::LeftBottom
                | Self::RightTop
                | Self::RightCenter
                | Self::RightBottom
        )
    }

    pub fn halign(self) -> gtk4::Align {
        match self {
            Self::TopLeft | Self::BottomLeft | Self::LeftTop | Self::LeftCenter | Self::LeftBottom => {
                gtk4::Align::Start
            }
            Self::TopCenter | Self::BottomCenter | Self::Center => gtk4::Align::Center,
            Self::TopRight
            | Self::BottomRight
            | Self::RightTop
            | Self::RightCenter
            | Self::RightBottom => gtk4::Align::End,
        }
    }

    pub fn valign(self) -> gtk4::Align {
        match self {
            Self::TopLeft | Self::TopCenter | Self::TopRight | Self::LeftTop | Self::RightTop => {
                gtk4::Align::Start
            }
            Self::Center | Self::LeftCenter | Self::RightCenter => gtk4::Align::Center,
            Self::BottomLeft
            | Self::BottomCenter
            | Self::BottomRight
            | Self::LeftBottom
            | Self::RightBottom => gtk4::Align::End,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelsCommonConfig {
    pub gap_from_bar_px: i32,
    pub edge_margin_px: i32,
    #[serde(default = "default_true")]
    pub close_on_backdrop_click: bool,
    #[serde(default = "default_true")]
    pub close_on_escape: bool,
}

impl Default for PanelsCommonConfig {
    fn default() -> Self {
        Self {
            gap_from_bar_px: 0,
            edge_margin_px: 12,
            close_on_backdrop_click: true,
            close_on_escape: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperPanelConfig {
    pub anchor: PanelAnchor,
    pub width_px: i32,
    pub max_height_px: i32,
    pub columns: u32,
    pub tile_width_px: i32,
    pub tile_height_px: i32,
    pub tile_gap_px: i32,
    #[serde(default = "default_true")]
    pub show_folder_tabs: bool,
    #[serde(default = "default_true")]
    pub show_active_badge: bool,
    pub pictures_dir: Option<String>,
    pub excluded_folders: Vec<String>,
    pub awww_transition_type: String,
    pub awww_transition_fps: u32,
    pub awww_transition_duration: f64,
    #[serde(default = "default_true", skip_serializing)]
    pub restore_on_startup: bool,
    #[serde(default, skip_serializing)]
    pub close_on_select: bool,
}

impl Default for WallpaperPanelConfig {
    fn default() -> Self {
        Self {
            anchor: PanelAnchor::TopCenter,
            width_px: 680,
            max_height_px: 460,
            columns: 3,
            tile_width_px: 196,
            tile_height_px: 110,
            tile_gap_px: 10,
            show_folder_tabs: true,
            show_active_badge: true,
            pictures_dir: None,
            excluded_folders: vec!["Screenshots".to_owned()],
            awww_transition_type: "grow".to_owned(),
            awww_transition_fps: 60,
            awww_transition_duration: 0.8,
            restore_on_startup: true,
            close_on_select: false,
        }
    }
}

impl WallpaperPanelConfig {
    pub fn resolved_pictures_dir(&self) -> Option<PathBuf> {
        let raw = self.pictures_dir.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        let expanded = expand_tilde(raw);
        expanded.is_dir().then_some(expanded)
    }

    #[allow(dead_code)]
    pub fn effective_thumb_height(&self) -> i32 {
        let cols = self.columns.max(1) as i32;
        let gap = self.tile_gap_px.max(0);
        let max_inner_w = (self.width_px - 34 - 4 - (cols - 1) * gap).max(cols * 80);
        let max_tile_w = (max_inner_w / cols - 14).max(64);
        let tile_w = self.tile_width_px.min(max_tile_w).max(64);
        let aspect_h = ((tile_w * 9) / 16).clamp(64, 240);
        self.tile_height_px.min(aspect_h).clamp(64, 240)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WifiPanelConfig {
    pub anchor: PanelAnchor,
    pub width_px: i32,
    pub max_list_height_px: i32,
    #[serde(default = "default_true")]
    pub show_hero_card: bool,
    #[serde(default = "default_true")]
    pub show_signal_percent: bool,
    #[serde(default = "default_true")]
    pub show_security_badge: bool,
    #[serde(default = "default_true")]
    pub show_saved_badge: bool,
    #[serde(default = "default_true")]
    pub auto_rescan_on_open: bool,
}

impl Default for WifiPanelConfig {
    fn default() -> Self {
        Self {
            anchor: PanelAnchor::TopRight,
            width_px: 360,
            max_list_height_px: 300,
            show_hero_card: true,
            show_signal_percent: true,
            show_security_badge: true,
            show_saved_badge: true,
            auto_rescan_on_open: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BluetoothPanelConfig {
    pub anchor: PanelAnchor,
    pub width_px: i32,
    pub max_list_height_px: i32,
    #[serde(default = "default_true")]
    pub auto_discovery_on_open: bool,
    #[serde(default = "default_true")]
    pub show_battery_badge: bool,
    #[serde(default = "default_true")]
    pub hide_unnamed_devices: bool,
}

impl Default for BluetoothPanelConfig {
    fn default() -> Self {
        Self {
            anchor: PanelAnchor::TopRight,
            width_px: 350,
            max_list_height_px: 300,
            auto_discovery_on_open: true,
            show_battery_badge: true,
            hide_unnamed_devices: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControlCenterPanelConfig {
    pub anchor: PanelAnchor,
    pub width_px: i32,
    pub sections_order: Vec<String>,
    #[serde(default = "default_true")]
    pub show_quick_tiles: bool,
    #[serde(default = "default_true")]
    pub show_volume_slider: bool,
    #[serde(default = "default_true")]
    pub show_mic_slider: bool,
    #[serde(default = "default_true")]
    pub show_brightness_slider: bool,
    #[serde(default = "default_true")]
    pub show_media_card: bool,
    #[serde(default = "default_true")]
    pub show_media_album_art: bool,
    #[serde(default = "default_true")]
    pub fetch_remote_album_art: bool,
    #[serde(default = "default_true")]
    pub show_power_profiles: bool,
    pub volume_max_percent: u8,
    pub audio_step_percent: i8,
    pub brightness_step_percent: i8,

    // Optional granular toggles inherited from v0.3
    #[serde(default = "default_true", skip_serializing)]
    pub show_sink_switcher: bool,
    #[serde(default = "default_true", skip_serializing)]
    pub show_source_switcher: bool,
    #[serde(default = "default_true", skip_serializing)]
    pub show_battery_card: bool,
    #[serde(default = "default_true", skip_serializing)]
    pub show_session_button: bool,
}

impl Default for ControlCenterPanelConfig {
    fn default() -> Self {
        Self {
            anchor: PanelAnchor::TopRight,
            width_px: 380,
            sections_order: vec![
                "quick_tiles".to_owned(),
                "sliders".to_owned(),
                "media".to_owned(),
                "power_profiles".to_owned(),
            ],
            show_quick_tiles: true,
            show_volume_slider: true,
            show_mic_slider: true,
            show_brightness_slider: true,
            show_media_card: true,
            show_media_album_art: true,
            fetch_remote_album_art: true,
            show_power_profiles: true,
            volume_max_percent: 120,
            audio_step_percent: 5,
            brightness_step_percent: 5,
            show_sink_switcher: true,
            show_source_switcher: true,
            show_battery_card: true,
            show_session_button: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardPanelConfig {
    pub anchor: PanelAnchor,
    pub width_px: i32,
    pub max_list_height_px: i32,
    pub max_entries: usize,
    #[serde(default = "default_true")]
    pub show_search_bar: bool,
    #[serde(default = "default_true")]
    pub close_after_copy: bool,
    pub preview_max_lines: i32,
    #[serde(default = "default_true")]
    pub ignore_password_managers: bool,
}

impl Default for ClipboardPanelConfig {
    fn default() -> Self {
        Self {
            anchor: PanelAnchor::TopRight,
            width_px: 380,
            max_list_height_px: 360,
            max_entries: 50,
            show_search_bar: true,
            close_after_copy: true,
            preview_max_lines: 2,
            ignore_password_managers: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenshotPanelConfig {
    pub anchor: PanelAnchor,
    pub width_px: i32,
    pub close_before_capture_delay_ms: u64,
    #[serde(default = "default_true")]
    pub show_area: bool,
    #[serde(default = "default_true")]
    pub show_window: bool,
    #[serde(default = "default_true")]
    pub show_screen: bool,
}

impl Default for ScreenshotPanelConfig {
    fn default() -> Self {
        Self {
            anchor: PanelAnchor::TopRight,
            width_px: 280,
            close_before_capture_delay_ms: 120,
            show_area: true,
            show_window: true,
            show_screen: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionPanelConfig {
    pub anchor: PanelAnchor,
    pub width_px: i32,
    #[serde(default = "default_true")]
    pub require_double_click_confirm: bool,
    pub confirm_timeout_ms: u32,
    pub lock_command: String,
    #[serde(default = "default_true")]
    pub show_lock: bool,
    #[serde(default = "default_true")]
    pub show_suspend: bool,
    #[serde(default = "default_true")]
    pub show_logout: bool,
    #[serde(default = "default_true")]
    pub show_reboot: bool,
    #[serde(default = "default_true")]
    pub show_shutdown: bool,

    #[serde(default = "default_suspend_cmd", skip_serializing)]
    pub suspend_command: String,
    #[serde(default = "default_reboot_cmd", skip_serializing)]
    pub reboot_command: String,
    #[serde(default = "default_shutdown_cmd", skip_serializing)]
    pub shutdown_command: String,
}

fn default_suspend_cmd() -> String {
    "systemctl suspend".to_owned()
}
fn default_reboot_cmd() -> String {
    "systemctl reboot".to_owned()
}
fn default_shutdown_cmd() -> String {
    "systemctl poweroff".to_owned()
}

impl Default for SessionPanelConfig {
    fn default() -> Self {
        Self {
            anchor: PanelAnchor::TopRight,
            width_px: 300,
            require_double_click_confirm: true,
            confirm_timeout_ms: 3500,
            lock_command: "hyprlock".to_owned(),
            show_lock: true,
            show_suspend: true,
            show_logout: true,
            show_reboot: true,
            show_shutdown: true,
            suspend_command: default_suspend_cmd(),
            reboot_command: default_reboot_cmd(),
            shutdown_command: default_shutdown_cmd(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherPanelConfig {
    pub anchor: PanelAnchor,
    pub top_offset_px: i32,
    pub width_px: i32,
    pub max_results: usize,
    pub icon_size_px: i32,
    #[serde(default = "default_true")]
    pub show_descriptions: bool,
    pub show_exec_hint: bool,
    #[serde(default = "default_true")]
    pub use_frecency: bool,
    pub placeholder: String,
    #[serde(default = "default_launcher_height", skip_serializing)]
    pub max_height_px: i32,
    #[serde(default = "default_true", skip_serializing)]
    pub show_icons: bool,
}

fn default_launcher_height() -> i32 {
    420
}

impl Default for LauncherPanelConfig {
    fn default() -> Self {
        Self {
            anchor: PanelAnchor::TopCenter,
            top_offset_px: 96,
            width_px: 540,
            max_results: 8,
            icon_size_px: 28,
            show_descriptions: true,
            show_exec_hint: false,
            use_frecency: true,
            placeholder: "Search applications...".to_owned(),
            max_height_px: 420,
            show_icons: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsPanelConfig {
    pub anchor: PanelAnchor,
    pub width_px: i32,
    pub max_list_height_px: i32,
    pub max_history: usize,
    #[serde(default = "default_true")]
    pub show_app_icon: bool,
    #[serde(default = "default_true")]
    pub show_timestamp: bool,
    #[serde(default = "default_true", skip_serializing)]
    pub enabled: bool,
    #[serde(default, skip_serializing)]
    pub dnd_on_startup: bool,
}

impl Default for NotificationsPanelConfig {
    fn default() -> Self {
        Self {
            anchor: PanelAnchor::TopRight,
            width_px: 380,
            max_list_height_px: 420,
            max_history: 50,
            show_app_icon: true,
            show_timestamp: true,
            enabled: true,
            dnd_on_startup: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToastsPanelConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub anchor: PanelAnchor,
    pub margin_top_px: i32,
    pub margin_right_px: i32,
    pub width_px: i32,
    pub max_visible: usize,
    pub default_timeout_ms: u32,
    pub critical_timeout_ms: u32,
    #[serde(default = "default_true")]
    pub pause_on_hover: bool,
}

impl Default for ToastsPanelConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            anchor: PanelAnchor::TopRight,
            margin_top_px: 12,
            margin_right_px: 12,
            width_px: 340,
            max_visible: 4,
            default_timeout_ms: 4500,
            critical_timeout_ms: 0,
            pause_on_hover: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OsdPanelConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub anchor: PanelAnchor,
    pub margin_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub timeout_ms: u32,
    #[serde(default = "default_true")]
    pub show_percentage: bool,
    pub bar_height_px: i32,
}

impl Default for OsdPanelConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            anchor: PanelAnchor::BottomCenter,
            margin_px: 48,
            width_px: 240,
            height_px: 46,
            timeout_ms: 1400,
            show_percentage: true,
            bar_height_px: 8,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelsConfig {
    pub common: PanelsCommonConfig,
    pub wallpaper: WallpaperPanelConfig,
    pub wifi: WifiPanelConfig,
    pub bluetooth: BluetoothPanelConfig,
    pub control_center: ControlCenterPanelConfig,
    pub clipboard: ClipboardPanelConfig,
    pub screenshot: ScreenshotPanelConfig,
    pub session: SessionPanelConfig,
    pub launcher: LauncherPanelConfig,
    pub notifications: NotificationsPanelConfig,
    pub toasts: ToastsPanelConfig,
    pub osd: OsdPanelConfig,
}

impl PanelsConfig {
    pub fn sanitize(&mut self) {
        self.common.gap_from_bar_px = self.common.gap_from_bar_px.clamp(0, 48);
        self.common.edge_margin_px = self.common.edge_margin_px.clamp(0, 64);

        let wp = &mut self.wallpaper;
        wp.width_px = wp.width_px.clamp(420, 1400);
        wp.max_height_px = wp.max_height_px.clamp(220, 900);
        wp.columns = wp.columns.clamp(2, 6);
        wp.tile_width_px = wp.tile_width_px.clamp(80, 480);
        wp.tile_height_px = wp.tile_height_px.clamp(60, 320);
        wp.tile_gap_px = wp.tile_gap_px.clamp(0, 32);
        let tr = wp.awww_transition_type.trim().to_ascii_lowercase();
        wp.awww_transition_type = if VALID_TRANSITIONS.contains(&tr.as_str()) {
            tr
        } else {
            "grow".to_owned()
        };
        if !wp.awww_transition_duration.is_finite() {
            wp.awww_transition_duration = 0.8;
        }
        wp.awww_transition_duration = wp.awww_transition_duration.clamp(0.0, 5.0);
        wp.awww_transition_fps = wp.awww_transition_fps.clamp(1, 240);

        self.wifi.width_px = self.wifi.width_px.clamp(280, 640);
        self.wifi.max_list_height_px = self.wifi.max_list_height_px.clamp(160, 720);

        self.bluetooth.width_px = self.bluetooth.width_px.clamp(280, 640);
        self.bluetooth.max_list_height_px = self.bluetooth.max_list_height_px.clamp(160, 720);

        let cc = &mut self.control_center;
        cc.width_px = cc.width_px.clamp(300, 580);
        cc.volume_max_percent = cc.volume_max_percent.clamp(100, 150);
        cc.audio_step_percent = cc.audio_step_percent.clamp(1, 25);
        cc.brightness_step_percent = cc.brightness_step_percent.clamp(1, 25);

        let clip = &mut self.clipboard;
        clip.width_px = clip.width_px.clamp(280, 640);
        clip.max_list_height_px = clip.max_list_height_px.clamp(160, 720);
        clip.max_entries = clip.max_entries.clamp(10, 500);
        clip.preview_max_lines = clip.preview_max_lines.clamp(1, 6);

        let shot = &mut self.screenshot;
        shot.width_px = shot.width_px.clamp(240, 560);
        shot.close_before_capture_delay_ms = shot.close_before_capture_delay_ms.clamp(0, 2000);

        let sess = &mut self.session;
        sess.width_px = sess.width_px.clamp(240, 520);
        sess.confirm_timeout_ms = sess.confirm_timeout_ms.clamp(500, 15000);
        if sess.lock_command.trim().is_empty() {
            sess.lock_command = "hyprlock".to_owned();
        }
        if sess.suspend_command.trim().is_empty() {
            sess.suspend_command = default_suspend_cmd();
        }
        if sess.reboot_command.trim().is_empty() {
            sess.reboot_command = default_reboot_cmd();
        }
        if sess.shutdown_command.trim().is_empty() {
            sess.shutdown_command = default_shutdown_cmd();
        }

        let launch = &mut self.launcher;
        launch.top_offset_px = launch.top_offset_px.clamp(0, 400);
        launch.width_px = launch.width_px.clamp(360, 900);
        launch.max_results = launch.max_results.clamp(3, 24);
        launch.icon_size_px = launch.icon_size_px.clamp(16, 48);
        launch.max_height_px = launch.max_height_px.clamp(200, 800);

        let notif = &mut self.notifications;
        notif.width_px = notif.width_px.clamp(280, 640);
        notif.max_list_height_px = notif.max_list_height_px.clamp(160, 720);
        notif.max_history = notif.max_history.clamp(10, 500);

        let toasts = &mut self.toasts;
        toasts.margin_top_px = toasts.margin_top_px.clamp(0, 96);
        toasts.margin_right_px = toasts.margin_right_px.clamp(0, 96);
        toasts.width_px = toasts.width_px.clamp(240, 540);
        toasts.max_visible = toasts.max_visible.clamp(1, 8);
        toasts.default_timeout_ms = toasts.default_timeout_ms.clamp(1000, 30000);
        if toasts.critical_timeout_ms > 0 {
            toasts.critical_timeout_ms = toasts.critical_timeout_ms.clamp(1000, 60000);
        }

        let osd = &mut self.osd;
        osd.margin_px = osd.margin_px.clamp(0, 200);
        osd.width_px = osd.width_px.clamp(160, 480);
        osd.height_px = osd.height_px.clamp(28, 120);
        osd.timeout_ms = osd.timeout_ms.clamp(400, 5000);
        osd.bar_height_px = osd.bar_height_px.clamp(2, 24);
    }
}

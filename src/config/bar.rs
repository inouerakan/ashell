use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BarPosition {
    #[default]
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceDisplayMode {
    #[default]
    Number,
    Dot,
    Name,
    Roman,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EllipsizeConfig {
    #[default]
    End,
    Middle,
    Start,
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ButtonShape {
    #[default]
    Circle,
    Pill,
    Rounded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FloatingConfig {
    pub enabled: bool,
    pub margin_top_px: i32,
    pub margin_bottom_px: i32,
    pub margin_left_px: i32,
    pub margin_right_px: i32,
    pub radius_px: i32,
}

impl Default for FloatingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            margin_top_px: 8,
            margin_bottom_px: 0,
            margin_left_px: 12,
            margin_right_px: 12,
            radius_px: 16,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarLayoutConfig {
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
}

impl Default for BarLayoutConfig {
    fn default() -> Self {
        Self {
            left: vec!["wallpaper".to_owned(), "workspaces".to_owned()],
            center: vec!["window_title".to_owned()],
            right: vec![
                "tray".to_owned(),
                "clipboard".to_owned(),
                "screenshot".to_owned(),
                "quick_settings".to_owned(),
                "clock".to_owned(),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperButtonConfig {
    #[serde(default = "default_true")]
    pub visible: bool,
    pub icon: String,
    pub shape: ButtonShape,
    pub tooltip: String,
}

impl Default for WallpaperButtonConfig {
    fn default() -> Self {
        Self {
            visible: true,
            icon: "preferences-desktop-wallpaper-symbolic".to_owned(),
            shape: ButtonShape::Circle,
            tooltip: "Wallpaper Picker".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacesModuleConfig {
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_true")]
    pub show_track_pill: bool,
    pub display_mode: WorkspaceDisplayMode,
    pub show_empty: bool,
    pub per_monitor: bool,
    #[serde(default = "default_true")]
    pub scroll_switch: bool,
    pub scroll_invert: bool,
    pub min_button_width_px: i32,
    pub button_padding_x_px: i32,
    pub active_width_px: i32,
    pub dot_size_px: i32,
    pub active_dot_width_px: i32,
    #[serde(default)]
    pub show_output_tooltip: bool,
}

impl Default for WorkspacesModuleConfig {
    fn default() -> Self {
        Self {
            visible: true,
            show_track_pill: true,
            display_mode: WorkspaceDisplayMode::Number,
            show_empty: false,
            per_monitor: false,
            scroll_switch: true,
            scroll_invert: false,
            min_button_width_px: 26,
            button_padding_x_px: 8,
            active_width_px: 34,
            dot_size_px: 7,
            active_dot_width_px: 20,
            show_output_tooltip: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowTitleModuleConfig {
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_true")]
    pub hide_when_empty: bool,
    pub empty_placeholder: String,
    pub max_chars: i32,
    pub ellipsize: EllipsizeConfig,
    pub show_app_id_prefix: bool,
    pub show_pill_background: bool,
}

impl Default for WindowTitleModuleConfig {
    fn default() -> Self {
        Self {
            visible: true,
            hide_when_empty: true,
            empty_placeholder: "Desktop".to_owned(),
            max_chars: 48,
            ellipsize: EllipsizeConfig::End,
            show_app_id_prefix: false,
            show_pill_background: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrayModuleConfig {
    #[serde(default = "default_true")]
    pub visible: bool,
    pub icon_size_px: i32,
    pub spacing_px: i32,
    #[serde(default = "default_true")]
    pub show_pill_background: bool,
    pub ignored_apps: Vec<String>,
}

impl Default for TrayModuleConfig {
    fn default() -> Self {
        Self {
            visible: true,
            icon_size_px: 16,
            spacing_px: 6,
            show_pill_background: true,
            ignored_apps: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickSettingsModuleConfig {
    #[serde(default = "default_true")]
    pub grouped: bool,
    #[serde(default = "default_true")]
    pub show_wifi: bool,
    #[serde(default = "default_true")]
    pub show_bluetooth: bool,
    #[serde(default = "default_true")]
    pub show_audio: bool,
    #[serde(default = "default_true")]
    pub show_battery: bool,
    #[serde(default = "default_true")]
    pub show_battery_percent: bool,
    pub show_audio_percent: bool,
    pub show_wifi_ssid: bool,
    pub scroll_audio_step: i8,
    pub battery_low_threshold: u8,
}

impl Default for QuickSettingsModuleConfig {
    fn default() -> Self {
        Self {
            grouped: true,
            show_wifi: true,
            show_bluetooth: true,
            show_audio: true,
            show_battery: true,
            show_battery_percent: true,
            show_audio_percent: false,
            show_wifi_ssid: false,
            scroll_audio_step: 5,
            battery_low_threshold: 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockModuleConfig {
    #[serde(default = "default_true")]
    pub visible: bool,
    pub format_time: String,
    pub format_date: String,
    pub show_seconds: bool,
    #[serde(default = "default_true")]
    pub show_date: bool,
    pub separator: String,
    #[serde(default = "default_true")]
    pub show_pill_background: bool,
    pub on_click_overlay: Option<String>,
}

impl Default for ClockModuleConfig {
    fn default() -> Self {
        Self {
            visible: true,
            format_time: "%H:%M".to_owned(),
            format_date: "%a, %d %b".to_owned(),
            show_seconds: false,
            show_date: true,
            separator: "  ".to_owned(),
            show_pill_background: true,
            on_click_overlay: Some("notifications".to_owned()),
        }
    }
}

impl ClockModuleConfig {
    #[allow(dead_code)]
    pub fn needs_seconds(&self) -> bool {
        self.show_seconds
            || ["%S", "%T", "%X", "%r", "%s"]
                .iter()
                .any(|tok| self.format_time.contains(tok))
    }

    #[allow(dead_code)]
    pub fn effective_time_format(&self) -> String {
        if self.show_seconds
            && !["%S", "%T", "%X", "%r", "%s"]
                .iter()
                .any(|tok| self.format_time.contains(tok))
        {
            format!("{}:%S", self.format_time)
        } else {
            self.format_time.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationBadgeModuleConfig {
    #[serde(default = "default_true")]
    pub visible: bool,
    pub show_count: bool,
    #[serde(default = "default_true")]
    pub show_dot_when_unread: bool,
    pub hide_when_dnd: bool,
}

impl Default for NotificationBadgeModuleConfig {
    fn default() -> Self {
        Self {
            visible: true,
            show_count: false,
            show_dot_when_unread: true,
            hide_when_dnd: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarModulesConfig {
    pub wallpaper_button: WallpaperButtonConfig,
    pub workspaces: WorkspacesModuleConfig,
    pub window_title: WindowTitleModuleConfig,
    pub tray: TrayModuleConfig,
    pub quick_settings: QuickSettingsModuleConfig,
    pub clock: ClockModuleConfig,
    pub notification_badge: NotificationBadgeModuleConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub position: BarPosition,
    #[serde(alias = "height")]
    pub height_px: i32,
    #[serde(default = "default_true")]
    pub exclusive_zone: bool,
    pub floating: FloatingConfig,
    pub layout: BarLayoutConfig,
    pub modules: BarModulesConfig,

    // Legacy v0.3 flat fields accepted on deserialize and migrated in `Config::migrate_legacy_fields`.
    #[serde(skip_serializing)]
    pub(crate) padding_x: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) margin_top: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) margin_bottom: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) margin_left: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) margin_right: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) floating_radius: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) icon_size: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) show_window_title: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) window_title_max_chars: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) show_wallpaper_button: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_workspaces: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_tray: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_screenshot_button: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_clipboard_button: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_notifications_button: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_quick_settings: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_wifi_button: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_audio_icon: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_battery: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_battery_percent: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) battery_low_threshold: Option<u8>,
    #[serde(skip_serializing)]
    pub(crate) show_bluetooth_button: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_power_button: Option<bool>,
    #[serde(skip_serializing)]
    pub(crate) show_clock: Option<bool>,
}

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            position: BarPosition::Top,
            height_px: 38,
            exclusive_zone: true,
            floating: FloatingConfig::default(),
            layout: BarLayoutConfig::default(),
            modules: BarModulesConfig::default(),
            padding_x: None,
            margin_top: None,
            margin_bottom: None,
            margin_left: None,
            margin_right: None,
            floating_radius: None,
            icon_size: None,
            show_window_title: None,
            window_title_max_chars: None,
            show_wallpaper_button: None,
            show_workspaces: None,
            show_tray: None,
            show_screenshot_button: None,
            show_clipboard_button: None,
            show_notifications_button: None,
            show_quick_settings: None,
            show_wifi_button: None,
            show_audio_icon: None,
            show_battery: None,
            show_battery_percent: None,
            battery_low_threshold: None,
            show_bluetooth_button: None,
            show_power_button: None,
            show_clock: None,
        }
    }
}

impl BarConfig {
    pub fn sanitize(&mut self) {
        self.height_px = self.height_px.clamp(22, 72);

        self.floating.margin_top_px = self.floating.margin_top_px.clamp(0, 64);
        self.floating.margin_bottom_px = self.floating.margin_bottom_px.clamp(0, 64);
        self.floating.margin_left_px = self.floating.margin_left_px.clamp(0, 96);
        self.floating.margin_right_px = self.floating.margin_right_px.clamp(0, 96);
        self.floating.radius_px = self.floating.radius_px.clamp(0, 40);

        let ws = &mut self.modules.workspaces;
        ws.min_button_width_px = ws.min_button_width_px.clamp(8, 80);
        ws.button_padding_x_px = ws.button_padding_x_px.clamp(0, 32);
        ws.active_width_px = ws.active_width_px.clamp(10, 120);
        ws.dot_size_px = ws.dot_size_px.clamp(4, 24);
        ws.active_dot_width_px = ws.active_dot_width_px.clamp(6, 48);

        let wt = &mut self.modules.window_title;
        wt.max_chars = wt.max_chars.clamp(8, 200);

        let tr = &mut self.modules.tray;
        tr.icon_size_px = tr.icon_size_px.clamp(10, 28);
        tr.spacing_px = tr.spacing_px.clamp(0, 24);

        let qs = &mut self.modules.quick_settings;
        qs.scroll_audio_step = qs.scroll_audio_step.clamp(1, 25);
        qs.battery_low_threshold = qs.battery_low_threshold.clamp(5, 50);

        let clk = &mut self.modules.clock;
        if clk.format_time.trim().is_empty() {
            clk.format_time = "%H:%M".to_owned();
        }
        if let Some(ov) = clk.on_click_overlay.take() {
            let trimmed = ov.trim();
            if !trimmed.is_empty() {
                clk.on_click_overlay = Some(trimmed.to_owned());
            }
        }

        if self.modules.wallpaper_button.icon.trim().is_empty() {
            self.modules.wallpaper_button.icon =
                "preferences-desktop-wallpaper-symbolic".to_owned();
        }
    }

    #[allow(dead_code)]
    pub fn effective_margins(&self) -> (i32, i32, i32, i32) {
        if self.floating.enabled {
            (
                self.floating.margin_top_px,
                self.floating.margin_bottom_px,
                self.floating.margin_left_px,
                self.floating.margin_right_px,
            )
        } else {
            (0, 0, 0, 0)
        }
    }
}

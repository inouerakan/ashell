use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TypographySizesConfig {
    pub bar_text_px: i32,
    pub bar_sub_px: i32,
    pub panel_title_px: i32,
    pub card_title_px: i32,
    pub card_body_px: i32,
    pub caption_px: i32,
    pub osd_value_px: i32,
}

impl Default for TypographySizesConfig {
    fn default() -> Self {
        Self {
            bar_text_px: 13,
            bar_sub_px: 11,
            panel_title_px: 16,
            card_title_px: 14,
            card_body_px: 12,
            caption_px: 11,
            osd_value_px: 14,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TypographyWeightsConfig {
    pub regular: u16,
    pub medium: u16,
    pub semibold: u16,
    pub bold: u16,
}

impl Default for TypographyWeightsConfig {
    fn default() -> Self {
        Self {
            regular: 400,
            medium: 500,
            semibold: 600,
            bold: 700,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TypographyConfig {
    pub font_family: String,
    pub mono_family: String,
    pub tabular_numbers: bool,
    pub scale: f64,
    pub sizes: TypographySizesConfig,
    pub weights: TypographyWeightsConfig,
}

impl Default for TypographyConfig {
    fn default() -> Self {
        Self {
            font_family: "Inter, Plus Jakarta Sans, Noto Sans, sans-serif".to_owned(),
            mono_family: "JetBrains Mono, monospace".to_owned(),
            tabular_numbers: true,
            scale: 1.0,
            sizes: TypographySizesConfig::default(),
            weights: TypographyWeightsConfig::default(),
        }
    }
}

impl TypographyConfig {
    pub fn sanitize(&mut self) {
        if self.font_family.trim().is_empty() {
            self.font_family = Self::default().font_family;
        }
        if self.mono_family.trim().is_empty() {
            self.mono_family = Self::default().mono_family;
        }
        if !self.scale.is_finite() {
            self.scale = 1.0;
        }
        self.scale = self.scale.clamp(0.7, 1.8);

        self.sizes.bar_text_px = self.sizes.bar_text_px.clamp(8, 32);
        self.sizes.bar_sub_px = self.sizes.bar_sub_px.clamp(8, 28);
        self.sizes.panel_title_px = self.sizes.panel_title_px.clamp(10, 36);
        self.sizes.card_title_px = self.sizes.card_title_px.clamp(9, 32);
        self.sizes.card_body_px = self.sizes.card_body_px.clamp(8, 28);
        self.sizes.caption_px = self.sizes.caption_px.clamp(8, 24);
        self.sizes.osd_value_px = self.sizes.osd_value_px.clamp(9, 36);

        self.weights.regular = self.weights.regular.clamp(100, 900);
        self.weights.medium = self.weights.medium.clamp(100, 900);
        self.weights.semibold = self.weights.semibold.clamp(100, 900);
        self.weights.bold = self.weights.bold.clamp(100, 900);
    }

    pub fn scaled_px(&self, base_px: i32) -> i32 {
        ((f64::from(base_px)) * self.scale)
            .round()
            .clamp(7.0, 48.0) as i32
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RadiiConfig {
    pub bar_px: i32,
    pub panel_card_px: i32,
    pub bento_card_px: i32,
    pub row_item_px: i32,
    pub input_px: i32,
    pub pill_px: i32,
    pub thumbnail_px: i32,
    pub tooltip_px: i32,
}

impl Default for RadiiConfig {
    fn default() -> Self {
        Self {
            bar_px: 0,
            panel_card_px: 24,
            bento_card_px: 16,
            row_item_px: 14,
            input_px: 12,
            pill_px: 9999,
            thumbnail_px: 14,
            tooltip_px: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpacingConfig {
    pub bar_padding_x_px: i32,
    pub bar_padding_y_px: i32,
    pub bar_item_gap_px: i32,
    pub panel_padding_px: i32,
    pub panel_section_gap_px: i32,
    pub card_padding_px: i32,
    pub row_padding_x_px: i32,
    pub row_padding_y_px: i32,
    pub row_gap_px: i32,
}

impl Default for SpacingConfig {
    fn default() -> Self {
        Self {
            bar_padding_x_px: 10,
            bar_padding_y_px: 4,
            bar_item_gap_px: 6,
            panel_padding_px: 16,
            panel_section_gap_px: 12,
            card_padding_px: 14,
            row_padding_x_px: 12,
            row_padding_y_px: 10,
            row_gap_px: 8,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BordersConfig {
    pub bar_width_px: i32,
    pub panel_width_px: i32,
    pub card_width_px: i32,
    pub active_ring_width_px: i32,
    pub style: String,
}

impl Default for BordersConfig {
    fn default() -> Self {
        Self {
            bar_width_px: 1,
            panel_width_px: 1,
            card_width_px: 1,
            active_ring_width_px: 2,
            style: "solid".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShadowsConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub panel_shadow: String,
    pub toast_shadow: String,
    pub osd_shadow: String,
}

impl Default for ShadowsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            panel_shadow: "0 8px 24px rgba(28, 27, 31, 0.08)".to_owned(),
            toast_shadow: "0 6px 18px rgba(28, 27, 31, 0.10)".to_owned(),
            osd_shadow: "0 6px 16px rgba(28, 27, 31, 0.10)".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IconSizesConfig {
    pub bar_icon_px: i32,
    pub bar_button_size_px: i32,
    pub panel_header_button_px: i32,
    pub panel_icon_px: i32,
    pub tray_icon_px: i32,
}

impl Default for IconSizesConfig {
    fn default() -> Self {
        Self {
            bar_icon_px: 15,
            bar_button_size_px: 28,
            panel_header_button_px: 34,
            panel_icon_px: 16,
            tray_icon_px: 16,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeometryConfig {
    pub radii: RadiiConfig,
    pub spacing: SpacingConfig,
    pub borders: BordersConfig,
    pub shadows: ShadowsConfig,
    pub icons: IconSizesConfig,
}

impl GeometryConfig {
    pub fn sanitize(&mut self) {
        self.radii.bar_px = self.radii.bar_px.clamp(0, 48);
        self.radii.panel_card_px = self.radii.panel_card_px.clamp(0, 48);
        self.radii.bento_card_px = self.radii.bento_card_px.clamp(0, 36);
        self.radii.row_item_px = self.radii.row_item_px.clamp(0, 32);
        self.radii.input_px = self.radii.input_px.clamp(0, 32);
        self.radii.pill_px = self.radii.pill_px.clamp(0, 9999);
        self.radii.thumbnail_px = self.radii.thumbnail_px.clamp(0, 32);
        self.radii.tooltip_px = self.radii.tooltip_px.clamp(0, 24);

        self.spacing.bar_padding_x_px = self.spacing.bar_padding_x_px.clamp(0, 64);
        self.spacing.bar_padding_y_px = self.spacing.bar_padding_y_px.clamp(0, 24);
        self.spacing.bar_item_gap_px = self.spacing.bar_item_gap_px.clamp(0, 32);
        self.spacing.panel_padding_px = self.spacing.panel_padding_px.clamp(0, 48);
        self.spacing.panel_section_gap_px = self.spacing.panel_section_gap_px.clamp(0, 36);
        self.spacing.card_padding_px = self.spacing.card_padding_px.clamp(0, 36);
        self.spacing.row_padding_x_px = self.spacing.row_padding_x_px.clamp(0, 36);
        self.spacing.row_padding_y_px = self.spacing.row_padding_y_px.clamp(0, 32);
        self.spacing.row_gap_px = self.spacing.row_gap_px.clamp(0, 28);

        self.borders.bar_width_px = self.borders.bar_width_px.clamp(0, 8);
        self.borders.panel_width_px = self.borders.panel_width_px.clamp(0, 8);
        self.borders.card_width_px = self.borders.card_width_px.clamp(0, 8);
        self.borders.active_ring_width_px = self.borders.active_ring_width_px.clamp(0, 8);
        let style = self.borders.style.trim().to_ascii_lowercase();
        self.borders.style = match style.as_str() {
            "none" | "solid" | "dashed" | "dotted" | "double" => style,
            _ => "solid".to_owned(),
        };

        self.icons.bar_icon_px = self.icons.bar_icon_px.clamp(10, 28);
        self.icons.bar_button_size_px = self.icons.bar_button_size_px.clamp(18, 48);
        self.icons.panel_header_button_px = self.icons.panel_header_button_px.clamp(22, 52);
        self.icons.panel_icon_px = self.icons.panel_icon_px.clamp(10, 36);
        self.icons.tray_icon_px = self.icons.tray_icon_px.clamp(10, 28);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
            border_strong: "rgba(28, 27, 31, 0.15)".to_owned(),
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarColorOverrides {
    pub bg: Option<String>,
    pub border_color: Option<String>,
    pub text_color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacesColorOverrides {
    pub track_bg: Option<String>,
    pub active_pill_bg: Option<String>,
    pub active_text: Option<String>,
    pub inactive_text: Option<String>,
    pub urgent_bg: Option<String>,
}

impl Default for WorkspacesColorOverrides {
    fn default() -> Self {
        Self {
            track_bg: None,
            active_pill_bg: None,
            active_text: None,
            inactive_text: None,
            urgent_bg: Some("#F2999B".to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowTitleColorOverrides {
    pub pill_bg: Option<String>,
    pub text_color: Option<String>,
}

impl Default for WindowTitleColorOverrides {
    fn default() -> Self {
        Self {
            pill_bg: Some("transparent".to_owned()),
            text_color: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockColorOverrides {
    pub pill_bg: Option<String>,
    pub date_color: Option<String>,
    pub time_color: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickSettingsColorOverrides {
    pub pill_bg: Option<String>,
    pub active_bg: Option<String>,
    pub icon_color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SlidersColorOverrides {
    pub track_bg: Option<String>,
    pub fill_volume: Option<String>,
    pub fill_mic: Option<String>,
    pub fill_brightness: Option<String>,
    pub knob_bg: Option<String>,
}

impl Default for SlidersColorOverrides {
    fn default() -> Self {
        Self {
            track_bg: None,
            fill_volume: Some("#B3D7E4".to_owned()),
            fill_mic: Some("#C5B8DE".to_owned()),
            fill_brightness: Some("#E5DA8A".to_owned()),
            knob_bg: Some("#FFFFFF".to_owned()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ComponentOverridesConfig {
    pub bar: BarColorOverrides,
    pub workspaces: WorkspacesColorOverrides,
    pub window_title: WindowTitleColorOverrides,
    pub clock: ClockColorOverrides,
    pub quick_settings: QuickSettingsColorOverrides,
    pub sliders: SlidersColorOverrides,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub bar_opacity: f64,
    pub panel_opacity: f64,
    pub backdrop_dim_opacity: f64,
    pub colors: ThemeColorsConfig,
    pub component_overrides: ComponentOverridesConfig,

    // Legacy v0.3 fields accepted on input and migrated into `typography` / `geometry.radii`.
    #[serde(skip_serializing)]
    pub(crate) font_family: Option<String>,
    #[serde(skip_serializing)]
    pub(crate) font_size: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) panel_radius: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) card_radius: Option<i32>,
    #[serde(skip_serializing)]
    pub(crate) pill_radius: Option<i32>,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            bar_opacity: 0.96,
            panel_opacity: 0.98,
            backdrop_dim_opacity: 0.12,
            colors: ThemeColorsConfig::default(),
            component_overrides: ComponentOverridesConfig::default(),
            font_family: None,
            font_size: None,
            panel_radius: None,
            card_radius: None,
            pill_radius: None,
        }
    }
}

impl ThemeConfig {
    pub fn sanitize(&mut self) {
        if !self.bar_opacity.is_finite() {
            self.bar_opacity = 0.96;
        }
        self.bar_opacity = self.bar_opacity.clamp(0.1, 1.0);

        if !self.panel_opacity.is_finite() {
            self.panel_opacity = 0.98;
        }
        self.panel_opacity = self.panel_opacity.clamp(0.1, 1.0);

        if !self.backdrop_dim_opacity.is_finite() {
            self.backdrop_dim_opacity = 0.12;
        }
        self.backdrop_dim_opacity = self.backdrop_dim_opacity.clamp(0.0, 0.85);
    }
}

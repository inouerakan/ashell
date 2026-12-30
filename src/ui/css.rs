use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use gtk4::gdk;
use gtk4::gio::{self, FileMonitorEvent, prelude::*};

use crate::config::{BarPosition, Config};

const DEFAULT_CSS: &str = include_str!("../../style.css");

/// Dynamic CSS provider layered above preset & base `style.css` (`PRIORITY_USER + 2`)
/// so theme colors, fonts, radii, opacities, and bar spacing hot-reload live from `config.json`.
#[derive(Clone)]
pub struct ThemeCss {
    provider: gtk4::CssProvider,
}

impl ThemeCss {
    pub fn new(config: &Config) -> Self {
        let provider = gtk4::CssProvider::new();
        provider.connect_parsing_error(|_provider, section, err| {
            eprintln!(
                "ashell: theme override CSS error at line {}: {}",
                section.start_location().lines() + 1,
                err
            );
        });

        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 2,
            );
        }

        let this = Self { provider };
        this.apply(config);
        this
    }

    pub fn apply(&self, config: &Config) {
        let css = build_theme_override_css(config);
        self.provider.load_from_string(&css);
    }
}

/// Optional preset stylesheet layer (`PRIORITY_USER + 1`), sitting cleanly between the
/// base `style.css` (`PRIORITY_USER`) and user `config.json` overrides (`PRIORITY_USER + 2`).
#[derive(Clone)]
pub struct PresetCss {
    provider: gtk4::CssProvider,
}

impl PresetCss {
    pub fn new() -> Self {
        let provider = gtk4::CssProvider::new();
        provider.connect_parsing_error(|_provider, section, err| {
            eprintln!(
                "ashell: preset CSS error at line {}: {}",
                section.start_location().lines() + 1,
                err
            );
        });

        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 1,
            );
        }

        Self { provider }
    }

    pub fn apply(&self, css: Option<&str>) {
        self.provider.load_from_string(css.unwrap_or(""));
    }
}

impl Default for PresetCss {
    fn default() -> Self {
        Self::new()
    }
}

fn sanitize_css_token(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains(';')
        || trimmed.contains('{')
        || trimmed.contains('}')
        || trimmed.contains('\n')
    {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn build_theme_override_css(config: &Config) -> String {
    let t = &config.theme;
    let c = &t.colors;
    let ov = &t.component_overrides;
    let ty = &config.typography;
    let g = &config.geometry;
    let r = &g.radii;
    let sp = &g.spacing;
    let bd = &g.borders;
    let sh = &g.shadows;
    let ic = &g.icons;
    let b = &config.bar;

    let bg_surface = sanitize_css_token(&c.bg_surface, "#F9F5F8");
    let bg_elevated = sanitize_css_token(&c.bg_elevated, "#FFFFFF");
    let bg_subtle = sanitize_css_token(&c.bg_subtle, "#F2EEF1");
    let bg_muted = sanitize_css_token(&c.bg_muted, "#E5E3E8");
    let border_hairline = sanitize_css_token(&c.border_hairline, "rgba(28, 27, 31, 0.08)");
    let border_strong = sanitize_css_token(&c.border_strong, "rgba(28, 27, 31, 0.15)");
    let ink_primary = sanitize_css_token(&c.ink_primary, "#1C1B1F");
    let ink_secondary = sanitize_css_token(&c.ink_secondary, "#6B6970");
    let ink_muted = sanitize_css_token(&c.ink_muted, "#9D9BA2");
    let accent_sky = sanitize_css_token(&c.accent_sky, "#B3D7E4");
    let accent_sky_hover = sanitize_css_token(&c.accent_sky_hover, "#A3CCDC");
    let accent_sage = sanitize_css_token(&c.accent_sage, "#C2D6AE");
    let accent_sage_hover = sanitize_css_token(&c.accent_sage_hover, "#B3CA9C");
    let accent_butter = sanitize_css_token(&c.accent_butter, "#E5DA8A");
    let accent_butter_hov = sanitize_css_token(&c.accent_butter_hover, "#DBD07A");
    let accent_peach = sanitize_css_token(&c.accent_peach, "#F0BEA7");
    let accent_coral = sanitize_css_token(&c.accent_coral, "#F2999B");
    let accent_lavender = sanitize_css_token(&c.accent_lavender, "#C5B8DE");

    let font_family = sanitize_css_token(
        &ty.font_family,
        "Inter, Plus Jakarta Sans, Noto Sans, sans-serif",
    );
    let mono_family = sanitize_css_token(&ty.mono_family, "JetBrains Mono, monospace");
    let tnum = if ty.tabular_numbers { "\"tnum\"" } else { "normal" };

    let sz_bar = ty.scaled_px(ty.sizes.bar_text_px);
    let sz_bar_sub = ty.scaled_px(ty.sizes.bar_sub_px);
    let sz_panel_title = ty.scaled_px(ty.sizes.panel_title_px);
    let sz_card_title = ty.scaled_px(ty.sizes.card_title_px);
    let sz_card_body = ty.scaled_px(ty.sizes.card_body_px);
    let sz_caption = ty.scaled_px(ty.sizes.caption_px);
    let sz_osd_value = ty.scaled_px(ty.sizes.osd_value_px);
    let wt_regular = ty.weights.regular;
    let wt_medium = ty.weights.medium;
    let wt_semibold = ty.weights.semibold;
    let wt_bold = ty.weights.bold;

    let border_style = sanitize_css_token(&bd.style, "solid");
    let bar_border_w = bd.bar_width_px;
    let panel_border_w = bd.panel_width_px;
    let card_border_w = bd.card_width_px;
    let active_ring_w = bd.active_ring_width_px;

    let panel_shadow = if sh.enabled {
        sanitize_css_token(&sh.panel_shadow, "0 8px 24px rgba(28, 27, 31, 0.08)")
    } else {
        "none".to_owned()
    };
    let toast_shadow = if sh.enabled {
        sanitize_css_token(&sh.toast_shadow, "0 6px 18px rgba(28, 27, 31, 0.10)")
    } else {
        "none".to_owned()
    };
    let osd_shadow = if sh.enabled {
        sanitize_css_token(&sh.osd_shadow, "0 6px 16px rgba(28, 27, 31, 0.10)")
    } else {
        "none".to_owned()
    };

    let pr = r.panel_card_px;
    let cr = r.bento_card_px;
    let row_r = r.row_item_px;
    let input_r = r.input_px;
    let pill = r.pill_px;
    let thumb_r = r.thumbnail_px;
    let tip_r = r.tooltip_px;

    let bar_radius = if b.floating.enabled {
        b.floating.radius_px
    } else {
        r.bar_px
    };

    let bar_bg = match ov.bar.bg.as_deref() {
        Some(raw) => sanitize_css_token(raw, &format!("alpha(@bg_surface, {:.3})", t.bar_opacity)),
        None => format!("alpha(@bg_surface, {:.3})", t.bar_opacity),
    };
    let bar_border_color = match ov.bar.border_color.as_deref() {
        Some(raw) => sanitize_css_token(raw, "@border_strong"),
        None => "@border_strong".to_owned(),
    };
    let bar_text_decl = match ov.bar.text_color.as_deref() {
        Some(raw) => format!("color: {};", sanitize_css_token(raw, "@ink_primary")),
        None => String::new(),
    };
    let bar_border_decl = if b.floating.enabled {
        format!("border: {bar_border_w}px {border_style} {bar_border_color};")
    } else if b.position == BarPosition::Bottom {
        format!("border: none; border-top: {bar_border_w}px {border_style} {bar_border_color};")
    } else if ov.bar.border_color.is_some() {
        format!("border: none; border-bottom: {bar_border_w}px {border_style} {bar_border_color};")
    } else {
        "border: none;".to_owned()
    };

    let dropdown_radius = if b.floating.enabled {
        format!("{pr}px")
    } else if b.position == BarPosition::Bottom {
        format!("{pr}px {pr}px 0 0")
    } else {
        format!("0 0 {pr}px {pr}px")
    };
    let dropdown_border_side = if b.floating.enabled {
        String::new()
    } else if b.position == BarPosition::Bottom {
        "border-bottom: none;".to_owned()
    } else {
        "border-top: none;".to_owned()
    };

    // Component color overrides
    let ws_track_bg = ov
        .workspaces
        .track_bg
        .as_deref()
        .map(|s| format!("background-color: {};", sanitize_css_token(s, "@bg_subtle")))
        .unwrap_or_default();
    let ws_active_pill = ov
        .workspaces
        .active_pill_bg
        .as_deref()
        .map(|s| sanitize_css_token(s, "@accent_sky"))
        .unwrap_or_else(|| "@accent_sky".to_owned());
    let ws_active_text = ov
        .workspaces
        .active_text
        .as_deref()
        .map(|s| format!("color: {};", sanitize_css_token(s, "@ink_primary")))
        .unwrap_or_default();
    let ws_inactive_text = ov
        .workspaces
        .inactive_text
        .as_deref()
        .map(|s| format!("color: {};", sanitize_css_token(s, "@ink_secondary")))
        .unwrap_or_default();
    let ws_urgent_bg = ov
        .workspaces
        .urgent_bg
        .as_deref()
        .map(|s| sanitize_css_token(s, "@accent_coral"))
        .unwrap_or_else(|| "@accent_coral".to_owned());

    let wt_pill_bg = if !b.modules.window_title.show_pill_background {
        "background-color: transparent;".to_owned()
    } else {
        let val = ov
            .window_title
            .pill_bg
            .as_deref()
            .map(|s| sanitize_css_token(s, "@bg_subtle"))
            .unwrap_or_else(|| "@bg_subtle".to_owned());
        format!("background-color: {val};")
    };
    let wt_text_color = ov
        .window_title
        .text_color
        .as_deref()
        .map(|s| format!("color: {};", sanitize_css_token(s, "@ink_primary")))
        .unwrap_or_default();

    let clk_pill_bg = if !b.modules.clock.show_pill_background {
        "background-color: transparent;".to_owned()
    } else {
        ov.clock
            .pill_bg
            .as_deref()
            .map(|s| format!("background-color: {};", sanitize_css_token(s, "@bg_subtle")))
            .unwrap_or_default()
    };
    let clk_date_color = ov
        .clock
        .date_color
        .as_deref()
        .map(|s| format!("color: {};", sanitize_css_token(s, "@ink_secondary")))
        .unwrap_or_default();
    let clk_time_color = ov
        .clock
        .time_color
        .as_deref()
        .map(|s| format!("color: {};", sanitize_css_token(s, "@ink_primary")))
        .unwrap_or_default();

    let qs_pill_bg = ov
        .quick_settings
        .pill_bg
        .as_deref()
        .map(|s| format!("background-color: {};", sanitize_css_token(s, "@bg_subtle")))
        .unwrap_or_default();
    let qs_active_bg = ov
        .quick_settings
        .active_bg
        .as_deref()
        .map(|s| format!("background-color: {};", sanitize_css_token(s, "@accent_butter")))
        .unwrap_or_default();
    let qs_icon_color = ov
        .quick_settings
        .icon_color
        .as_deref()
        .map(|s| format!("color: {};", sanitize_css_token(s, "@ink_primary")))
        .unwrap_or_default();

    let slider_track_bg = ov
        .sliders
        .track_bg
        .as_deref()
        .map(|s| sanitize_css_token(s, "@bg_muted"))
        .unwrap_or_else(|| "@bg_muted".to_owned());
    let fill_volume = ov
        .sliders
        .fill_volume
        .as_deref()
        .map(|s| sanitize_css_token(s, "@accent_sky"))
        .unwrap_or_else(|| "@accent_sky".to_owned());
    let fill_mic = ov
        .sliders
        .fill_mic
        .as_deref()
        .map(|s| sanitize_css_token(s, "@accent_lavender"))
        .unwrap_or_else(|| "@accent_lavender".to_owned());
    let fill_brightness = ov
        .sliders
        .fill_brightness
        .as_deref()
        .map(|s| sanitize_css_token(s, "@accent_butter"))
        .unwrap_or_else(|| "@accent_butter".to_owned());
    let slider_knob_bg = ov
        .sliders
        .knob_bg
        .as_deref()
        .map(|s| sanitize_css_token(s, "@bg_elevated"))
        .unwrap_or_else(|| "@bg_elevated".to_owned());

    let ws_cfg = &b.modules.workspaces;
    let ws_track_decl = if !ws_cfg.show_track_pill {
        "background-color: transparent; padding: 0;".to_owned()
    } else {
        ws_track_bg
    };
    let tray_pill_decl = if b.modules.tray.show_pill_background {
        format!(
            "background-color: @bg_subtle; border-radius: {pill}px; padding: 1px 4px;"
        )
    } else {
        "background-color: transparent; padding: 0;".to_owned()
    };

    let backdrop_dim = if t.backdrop_dim_opacity > 0.001 {
        format!(
            ".picker-backdrop {{ background-color: rgba(28, 27, 31, {:.3}); }}\n",
            t.backdrop_dim_opacity
        )
    } else {
        ".picker-backdrop { background-color: transparent; }\n".to_owned()
    };

    let no_anim = if !config.animations.enabled {
        "* { transition-duration: 0ms; }\n"
    } else {
        ""
    };

    let wp_tile_r = thumb_r.min(cr);
    let osd_bar_h = config.panels.osd.bar_height_px;
    let panel_pad = sp.panel_padding_px;
    let card_pad = sp.card_padding_px;
    let row_pad_x = sp.row_padding_x_px;
    let row_pad_y = sp.row_padding_y_px;
    let bar_pad_x = sp.bar_padding_x_px;
    let bar_gap = sp.bar_item_gap_px;
    let header_btn_sz = ic.panel_header_button_px;
    let bar_icon_sz = ic.bar_icon_px;
    // Clamp button size and vertical bar padding so configured `bar.height_px`
    // is actually respected instead of being inflated past compact heights.
    let bar_btn_sz = ic.bar_button_size_px.min((b.height_px - 4).max(18));
    let bar_pad_y = sp
        .bar_padding_y_px
        .min(((b.height_px - bar_btn_sz) / 2).max(0));

    let wp_btn_radius = match b.modules.wallpaper_button.shape {
        crate::config::ButtonShape::Circle | crate::config::ButtonShape::Pill => pill,
        crate::config::ButtonShape::Rounded => row_r.min(10),
    };

    format!(
        r#"@define-color bg_surface        {bg_surface};
@define-color bg_elevated       {bg_elevated};
@define-color bg_subtle         {bg_subtle};
@define-color bg_muted          {bg_muted};
@define-color border_hairline   {border_hairline};
@define-color border_strong     {border_strong};
@define-color ink_primary       {ink_primary};
@define-color ink_secondary     {ink_secondary};
@define-color ink_muted         {ink_muted};
@define-color accent_sky        {accent_sky};
@define-color accent_sky_hover  {accent_sky_hover};
@define-color accent_sage       {accent_sage};
@define-color accent_sage_hover {accent_sage_hover};
@define-color accent_butter     {accent_butter};
@define-color accent_butter_hov {accent_butter_hov};
@define-color accent_peach      {accent_peach};
@define-color accent_coral      {accent_coral};
@define-color accent_lavender   {accent_lavender};

window.ashell-window,
window.ashell-picker-window,
window.ashell-wifi-window,
window.ashell-clipboard-window,
window.ashell-screenshot-window,
window.ashell-control-center-window,
window.ashell-bluetooth-window,
window.ashell-session-window,
window.ashell-launcher-window,
window.ashell-notifications-window,
window.ashell-toast-window,
window.ashell-osd-window {{
  font-family: {font_family};
  font-size: {sz_bar}px;
  font-weight: {wt_medium};
}}

.mono,
.cc-slider-val,
.clock-time {{
  font-feature-settings: {tnum};
}}

code,
.launcher-exec-hint {{
  font-family: {mono_family};
  font-size: {sz_caption}px;
  color: @ink_muted;
}}

.bar {{
  background-color: {bar_bg};
  {bar_text_decl}
  padding: {bar_pad_y}px {bar_pad_x}px;
  border-radius: {bar_radius}px;
  {bar_border_decl}
}}

.bar-left > *,
.bar-right > * {{
  margin-left: 0;
  margin-right: {bar_gap}px;
}}

.bar-left > *:last-child,
.bar-right > *:last-child {{
  margin-right: 0;
}}

button.icon-btn {{
  min-width: {bar_btn_sz}px;
  min-height: {bar_btn_sz}px;
}}

.bar button.icon-btn image {{
  -gtk-icon-size: {bar_icon_sz}px;
}}

button.wallpaper-trigger {{
  border-radius: {wp_btn_radius}px;
}}

button.picker-close,
button.wifi-icon-btn,
button.clipboard-icon-btn,
button.screenshot-close,
button.cc-header-btn {{
  min-width: {header_btn_sz}px;
  min-height: {header_btn_sz}px;
}}

.workspaces {{
  {ws_track_decl}
  border-radius: {pill}px;
}}

sliding-indicator,
.sliding-indicator {{
  color: {ws_active_pill};
}}

button.workspace {{
  min-width: {ws_min_w}px;
  padding: 0 {ws_pad_x}px;
  font-size: {sz_bar}px;
  font-weight: {wt_medium};
  font-feature-settings: {tnum};
  border-radius: {pill}px;
  {ws_inactive_text}
}}

button.workspace.active,
button.workspace.focused {{
  background-color: {ws_active_pill};
  font-weight: {wt_bold};
  {ws_active_text}
}}

button.workspace.focused {{
  min-width: {ws_active_w}px;
}}

button.workspace.dot-mode {{
  min-width: {ws_dot_sz}px;
  min-height: {ws_dot_sz}px;
  padding: 0;
  background-color: alpha(@ink_muted, 0.45);
}}

button.workspace.dot-mode.occupied {{
  background-color: @ink_secondary;
}}

button.workspace.dot-mode.active,
button.workspace.dot-mode.focused {{
  min-width: {ws_active_dot_w}px;
  background-color: {ws_active_pill};
}}

button.workspace.urgent {{
  background-color: {ws_urgent_bg};
}}

.workspaces.has-sliding-indicator button.workspace.focused,
.workspaces.has-sliding-indicator button.workspace.focused:hover {{
  background-color: transparent;
}}

.window-title {{
  {wt_pill_bg}
  {wt_text_color}
  font-size: {sz_card_body}px;
  font-weight: {wt_medium};
  border-radius: {pill}px;
}}

.tray-box {{
  {tray_pill_decl}
}}

.clock-pill {{
  {clk_pill_bg}
  border-radius: {pill}px;
  font-feature-settings: {tnum};
}}

.clock-date {{
  font-size: {sz_bar_sub}px;
  font-weight: {wt_medium};
  {clk_date_color}
}}

.clock-time {{
  font-size: {sz_bar}px;
  font-weight: {wt_bold};
  {clk_time_color}
}}

.quick-settings-pill {{
  {qs_pill_bg}
  {qs_icon_color}
  border-radius: {pill}px;
}}

.quick-settings-pill.active {{
  {qs_active_bg}
}}

.notif-count-badge {{
  background-color: @accent_coral;
  color: @ink_primary;
  border-radius: {pill}px;
  padding: 0 4px;
  font-size: 9px;
  font-weight: {wt_bold};
  font-feature-settings: {tnum};
}}

.dropdown-card {{
  background-color: alpha(@bg_surface, {panel_opacity:.3});
  border: {panel_border_w}px {border_style} @border_strong;
  {dropdown_border_side}
  border-radius: {dropdown_radius};
  padding: {panel_pad}px;
  box-shadow: {panel_shadow};
}}

.toast-card {{
  background-color: alpha(@bg_surface, {panel_opacity:.3});
  border: {panel_border_w}px {border_style} @border_strong;
  border-radius: {cr}px;
  box-shadow: {toast_shadow};
}}

.osd-pill {{
  background-color: alpha(@bg_surface, {panel_opacity:.3});
  border: {panel_border_w}px {border_style} @border_strong;
  border-radius: {pill}px;
  box-shadow: {osd_shadow};
}}

.osd-value {{
  font-size: {sz_osd_value}px;
  font-weight: {wt_semibold};
  font-feature-settings: {tnum};
}}

progressbar.osd-bar trough,
progressbar.osd-bar progress {{
  min-height: {osd_bar_h}px;
  border-radius: {pill}px;
}}

.picker-title,
.wifi-title,
.clipboard-title,
.screenshot-title,
.cc-title {{
  font-size: {sz_panel_title}px;
  font-weight: {wt_bold};
}}

.cc-tile-title,
.wifi-hero-ssid,
.cc-bat-title,
.cc-media-title,
.launcher-app-name,
.toast-summary {{
  font-size: {sz_card_title}px;
  font-weight: {wt_semibold};
}}

.picker-meta,
.wifi-row-meta,
.clipboard-preview,
.toast-body {{
  font-size: {sz_card_body}px;
  font-weight: {wt_regular};
}}

.wifi-meta,
.wifi-hero-sub,
.clipboard-meta,
.clipboard-item-meta,
.screenshot-meta,
.cc-tile-sub,
.cc-bat-sub,
.cc-media-player,
.cc-media-artist,
.launcher-meta,
.launcher-app-desc,
.notif-age,
.wallpaper-name {{
  font-size: {sz_caption}px;
}}

.wifi-hero,
.cc-tile,
.cc-section,
.cc-media-card,
button.wallpaper-tile {{
  border-radius: {cr}px;
  border-width: {card_border_w}px;
}}

.cc-section,
.cc-media-card {{
  padding: {card_pad}px;
}}

.wifi-row,
.clipboard-row,
.screenshot-option,
.notif-row,
.launcher-row {{
  border-radius: {row_r}px;
  padding: {row_pad_y}px {row_pad_x}px;
}}

button.wallpaper-tile.active {{
  border-width: {active_ring_w}px;
}}

.wallpaper-thumb-wrap,
.clipboard-thumb-wrap,
.cc-media-art-wrap {{
  border-radius: {wp_tile_r}px;
}}

entry.wifi-password-entry,
entry.clipboard-search,
.launcher-search-row {{
  border-radius: {input_r}px;
}}

tooltip,
tooltip.background {{
  border-radius: {tip_r}px;
}}

scale.cc-slider trough {{
  background-color: {slider_track_bg};
}}

scale.cc-slider.vol highlight {{
  background-color: {fill_volume};
}}

scale.cc-slider.mic highlight {{
  background-color: {fill_mic};
}}

scale.cc-slider.brightness highlight {{
  background-color: {fill_brightness};
}}

scale.cc-slider slider {{
  background-color: {slider_knob_bg};
}}

.workspaces,
.window-title,
.clock-pill,
.quick-settings-pill,
.custom-module,
button.folder-chip,
button.cc-profile-btn,
button.cc-sink-chip {{
  border-radius: {pill}px;
}}

{backdrop_dim}{no_anim}"#,
        panel_opacity = t.panel_opacity,
        ws_min_w = ws_cfg.min_button_width_px,
        ws_pad_x = ws_cfg.button_padding_x_px,
        ws_active_w = ws_cfg.active_width_px,
        ws_dot_sz = ws_cfg.dot_size_px,
        ws_active_dot_w = ws_cfg.active_dot_width_px,
    )
}

/// Resolves `style.css` in order:
/// 1. `$XDG_CONFIG_HOME/ashell/style.css`
/// 2. `~/.config/ashell/style.css`
/// 3. `./style.css`
///
/// Returns `None` when none exist so the caller falls back to `DEFAULT_CSS`.
fn resolve_style_path() -> Option<PathBuf> {
    let xdg_config = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let home = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let cwd = env::current_dir().ok();

    resolve_style_path_from(xdg_config.as_deref(), home.as_deref(), cwd.as_deref())
}

fn resolve_style_path_from(
    xdg_config: Option<&Path>,
    home: Option<&Path>,
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    let mut candidates = Vec::with_capacity(3);
    if let Some(dir) = xdg_config {
        candidates.push(dir.join("ashell/style.css"));
    }
    if let Some(dir) = home {
        candidates.push(dir.join(".config/ashell/style.css"));
    }
    if let Some(dir) = cwd {
        candidates.push(dir.join("style.css"));
    }

    candidates.into_iter().find(|p| p.is_file())
}

fn reload_css(provider: &gtk4::CssProvider, path: &Path) {
    match fs::read_to_string(path) {
        Ok(css) => provider.load_from_string(&css),
        Err(err) => eprintln!("ashell: failed to read {}: {err}", path.display()),
    }
}

/// Loads `style.css` using the documented lookup order (falling back to embedded CSS)
/// and watches the resolved file's parent directory via `gio::FileMonitor` (inotify)
/// so edits — including atomic rename saves — hot-reload with zero polling.
///
/// The returned `FileMonitor` must be kept alive for as long as hot-reload is desired.
pub fn load_and_watch() -> Option<gio::FileMonitor> {
    let provider = gtk4::CssProvider::new();

    provider.connect_parsing_error(|_provider, section, err| {
        eprintln!(
            "ashell: CSS error at line {}: {}",
            section.start_location().lines() + 1,
            err
        );
    });

    let path = resolve_style_path();
    match &path {
        Some(p) => {
            eprintln!("ashell: style watched at {}", p.display());
            reload_css(&provider, p);
        }
        None => {
            eprintln!("ashell: style using embedded fallback");
            provider.load_from_string(DEFAULT_CSS);
        }
    }

    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_USER,
        );
    }

    let path = path?;
    let parent = path.parent()?;
    let target_name = path.file_name()?.to_owned();
    let parent_file = gio::File::for_path(parent);

    let monitor = match parent_file
        .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
    {
        Ok(m) => m,
        Err(err) => {
            eprintln!("ashell: CSS hot-reload disabled ({}): {err}", path.display());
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
            FileMonitorEvent::Changed
                | FileMonitorEvent::ChangesDoneHint
                | FileMonitorEvent::Created
                | FileMonitorEvent::MovedIn
                | FileMonitorEvent::Renamed
        ) && path.is_file()
        {
            reload_css(&provider, &path);
        }
    });

    Some(monitor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ashell_css_test_{name}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolves_style_path_in_priority_order() {
        let root = make_temp_dir("priority");
        let xdg = root.join("xdg");
        let home = root.join("home");
        let cwd = root.join("cwd");

        assert_eq!(
            resolve_style_path_from(Some(&xdg), Some(&home), Some(&cwd)),
            None
        );

        let cwd_css = cwd.join("style.css");
        fs::create_dir_all(&cwd).unwrap();
        fs::write(&cwd_css, "/* cwd */").unwrap();
        assert_eq!(
            resolve_style_path_from(Some(&xdg), Some(&home), Some(&cwd)),
            Some(cwd_css)
        );

        let home_css = home.join(".config/ashell/style.css");
        fs::create_dir_all(home_css.parent().unwrap()).unwrap();
        fs::write(&home_css, "/* home */").unwrap();
        assert_eq!(
            resolve_style_path_from(Some(&xdg), Some(&home), Some(&cwd)),
            Some(home_css)
        );

        let xdg_css = xdg.join("ashell/style.css");
        fs::create_dir_all(xdg_css.parent().unwrap()).unwrap();
        fs::write(&xdg_css, "/* xdg */").unwrap();
        assert_eq!(
            resolve_style_path_from(Some(&xdg), Some(&home), Some(&cwd)),
            Some(xdg_css)
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn generates_safe_theme_override_css() {
        let mut cfg = Config::default();
        cfg.theme.colors.bg_surface = "#111111; bad: x".to_owned();
        cfg.theme.colors.accent_sky = "#88CCEE".to_owned();
        cfg.theme.component_overrides.sliders.fill_mic = Some("#AABBCC".to_owned());
        cfg.bar.floating.enabled = true;
        cfg.bar.floating.radius_px = 18;
        cfg.typography.scale = 1.25;
        cfg.geometry.shadows.enabled = false;
        cfg.animations.enabled = false;
        let css = build_theme_override_css(&cfg);
        assert!(css.contains("@define-color bg_surface        #F9F5F8;"));
        assert!(css.contains("@define-color accent_sky        #88CCEE;"));
        assert!(css.contains("border-radius: 18px;"));
        assert!(css.contains("box-shadow: none;"));
        assert!(css.contains("scale.cc-slider.mic highlight"));
        assert!(css.contains("background-color: #AABBCC;"));
        assert!(css.contains("transition-duration: 0ms;"));
    }

    #[test]
    fn compact_bar_height_clamps_button_and_padding() {
        let mut cfg = Config::default();
        cfg.bar.height_px = 28;
        let css = build_theme_override_css(&cfg);
        assert!(css.contains("padding: 2px 10px;"));
        assert!(css.contains("min-width: 24px;\n  min-height: 24px;"));
        assert!(css.contains(".bar button.icon-btn image {\n  -gtk-icon-size: 15px;\n}"));
    }
}

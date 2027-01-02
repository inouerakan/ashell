use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk4::gdk;
use gtk4::gio::{self, FileMonitorEvent, prelude::*};
use gtk4::glib;
use gtk4::prelude::WidgetExt;

use crate::config::{BarPosition, Config};

const DEFAULT_CSS: &str = include_str!("../../style.css");
pub const MAX_CSS_IMPORT_DEPTH: usize = 4;
const CSS_RELOAD_DEBOUNCE_MS: u64 = 80;

/// Controlled lightweight baseline reset layered at `STYLE_PROVIDER_PRIORITY_APPLICATION - 1`
/// (above GTK/Adwaita defaults, strictly below user `style.css` at `PRIORITY_USER`).
/// Neutralizes unexpected chrome, shadows, outlines, and minimum sizes on common widgets
/// without interfering with the 12 Cold Start templates.
pub const BASELINE_RESET_CSS: &str = r#"button {
  background-image: none;
  background-color: transparent;
  border: none;
  box-shadow: none;
  outline: none;
  text-shadow: none;
  -gtk-icon-shadow: none;
  padding: 0;
  min-width: 0;
  min-height: 0;
}

entry {
  background-image: none;
  background-color: transparent;
  border: none;
  box-shadow: none;
  outline: none;
  min-height: 0;
}

listview,
listview > row {
  background-image: none;
  background-color: transparent;
  border: none;
  box-shadow: none;
  outline: none;
  padding: 0;
  min-height: 0;
}

popover,
popover > contents,
popover > arrow {
  background-image: none;
  background-color: transparent;
  border: none;
  box-shadow: none;
  outline: none;
}

button:focus,
button:focus-visible,
button:focus-within,
entry:focus,
entry:focus-within,
listview > row:focus,
*:focus,
*:focus-visible {
  outline-style: none;
  outline-width: 0;
  outline-color: transparent;
}
"#;

/// Maps 1-based line numbers of a flattened stylesheet back to `(source_file, source_line)`.
pub type CssLineMap = Vec<(PathBuf, usize)>;

fn map_css_location(
    line_map: Option<&CssLineMap>,
    fallback_label: &str,
    flat_line: usize,
) -> (String, usize) {
    if let Some(map) = line_map
        && flat_line >= 1
        && let Some((path, orig_line)) = map.get(flat_line - 1)
    {
        return (path.display().to_string(), *orig_line);
    }
    (fallback_label.to_owned(), flat_line.max(1))
}

fn format_css_parsing_error(
    line_map: Option<&CssLineMap>,
    fallback_label: &str,
    section: &gtk4::CssSection,
    err: &glib::Error,
) -> String {
    let loc = section.start_location();
    let flat_line = loc.lines() + 1;
    let col = loc.line_chars() + 1;
    let (file, orig_line) = map_css_location(line_map, fallback_label, flat_line);
    format!("{file}:{orig_line}:{col}: {err}")
}

fn is_fatal_gtk_css_error(err: &glib::Error) -> bool {
    err.matches(gtk4::CssParserError::Syntax) || err.matches(gtk4::CssParserError::Import)
}

/// Optional baseline CSS reset layer (`STYLE_PROVIDER_PRIORITY_APPLICATION - 1`),
/// toggled via `config.json` key `"css_reset"` (default `true`).
#[derive(Clone)]
pub struct BaselineResetCss {
    provider: gtk4::CssProvider,
}

impl BaselineResetCss {
    pub fn new(config: &Config) -> Self {
        let provider = gtk4::CssProvider::new();
        provider.connect_parsing_error(|_provider, section, err| {
            eprintln!(
                "shellie: baseline CSS reset error: {}",
                format_css_parsing_error(None, "<baseline-reset>", section, err)
            );
        });
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION.saturating_sub(1),
            );
        }
        let this = Self { provider };
        this.apply(config.css_reset);
        this
    }

    pub fn apply(&self, enabled: bool) {
        self.provider
            .load_from_string(if enabled { BASELINE_RESET_CSS } else { "" });
    }
}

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
                "shellie: theme override CSS error: {}",
                format_css_parsing_error(None, "<theme-override>", section, err)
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
        self.provider
            .load_from_string(&effective_theme_override_css(config));
    }
}

pub fn effective_theme_override_css(config: &Config) -> String {
    if !config.has_legacy_visual_blocks {
        String::new()
    } else {
        build_theme_override_css(config)
    }
}

struct PresetCssState {
    last_valid_css: String,
    source_label: String,
    line_map: Option<CssLineMap>,
    saw_fatal_error: bool,
}

/// Optional preset stylesheet layer (`PRIORITY_USER + 1`), sitting cleanly between the
/// base `style.css` (`PRIORITY_USER`) and user `config.json` overrides (`PRIORITY_USER + 2`).
#[derive(Clone)]
pub struct PresetCss {
    provider: gtk4::CssProvider,
    state: Rc<RefCell<PresetCssState>>,
}

impl PresetCss {
    pub fn new() -> Self {
        let provider = gtk4::CssProvider::new();
        let state = Rc::new(RefCell::new(PresetCssState {
            last_valid_css: String::new(),
            source_label: "<preset-css>".to_owned(),
            line_map: None,
            saw_fatal_error: false,
        }));
        let state_err = Rc::clone(&state);
        provider.connect_parsing_error(move |_provider, section, err| {
            let mut st = state_err.borrow_mut();
            let msg = format_css_parsing_error(
                st.line_map.as_ref(),
                &st.source_label,
                section,
                err,
            );
            eprintln!("shellie: preset CSS error: {msg}");
            if is_fatal_gtk_css_error(err) {
                st.saw_fatal_error = true;
            }
        });

        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 1,
            );
        }

        Self { provider, state }
    }

    pub fn apply(&self, css: Option<&str>) {
        self.apply_with_source(css, "<preset-css>", None);
    }

    pub fn apply_with_source(
        &self,
        css: Option<&str>,
        label: &str,
        line_map: Option<CssLineMap>,
    ) {
        let next = css.unwrap_or("");
        {
            let mut st = self.state.borrow_mut();
            st.source_label = label.to_owned();
            st.line_map = line_map;
            st.saw_fatal_error = false;
        }
        self.provider.load_from_string(next);
        let rollback = {
            let mut st = self.state.borrow_mut();
            if st.saw_fatal_error && !st.last_valid_css.is_empty() {
                st.saw_fatal_error = false;
                Some(st.last_valid_css.clone())
            } else {
                if !st.saw_fatal_error {
                    st.last_valid_css = next.to_owned();
                }
                st.saw_fatal_error = false;
                None
            }
        };
        if let Some(prev) = rollback {
            eprintln!(
                "shellie: menjaga preset CSS valid terakhir karena error sintaks pada {label}"
            );
            self.provider.load_from_string(&prev);
        }
    }
}

impl Default for PresetCss {
    fn default() -> Self {
        Self::new()
    }
}

/// Pure deduplicating table backing the single centralized inline `style="..."` `CssProvider`.
#[derive(Debug, Default)]
pub struct InlineStyleTable {
    entries: BTreeMap<String, (String, usize)>,
}

impl InlineStyleTable {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Normalizes a raw XML `style="..."` declaration block and returns `(class_name, decl)`.
    /// Rejects empty strings and declarations containing braces `{`/`}` so a single bad
    /// widget can never corrupt rules belonging to other widgets in the shared provider.
    pub fn normalize_and_hash(raw: &str) -> Result<Option<(String, String)>, String> {
        let trimmed = raw.trim().trim_matches(';').trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.contains('{') || trimmed.contains('}') {
            return Err("inline style tidak boleh mengandung '{' atau '}'".to_owned());
        }
        let collapsed = trimmed
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let normalized = collapsed.trim_end_matches(';').trim().to_owned();
        if normalized.is_empty() {
            return Ok(None);
        }
        let hash = fnv1a_64(normalized.as_bytes());
        Ok(Some((format!("shellie-s-{hash:016x}"), normalized)))
    }

    /// Registers a declaration block, deduplicating identical blocks via ref-counting.
    /// Returns `(class_name, changed)` where `changed` is `true` only when a new rule was added.
    pub fn acquire(&mut self, raw: &str) -> Result<Option<(String, bool)>, String> {
        let Some((cls, decl)) = Self::normalize_and_hash(raw)? else {
            return Ok(None);
        };
        if let Some((_, count)) = self.entries.get_mut(&cls) {
            *count = count.saturating_add(1);
            return Ok(Some((cls, false)));
        }
        self.entries.insert(cls.clone(), (decl, 1));
        Ok(Some((cls, true)))
    }

    /// Releases one reference to `class_name`. Returns `true` when the rule was removed (count -> 0).
    pub fn release(&mut self, class_name: &str) -> bool {
        let should_remove = if let Some((_, count)) = self.entries.get_mut(class_name) {
            *count = count.saturating_sub(1);
            *count == 0
        } else {
            return false;
        };
        if should_remove {
            self.entries.remove(class_name);
        }
        should_remove
    }

    pub fn build_stylesheet(&self) -> String {
        let mut out = String::new();
        for (cls, (decl, _)) in &self.entries {
            out.push('.');
            out.push_str(cls);
            out.push_str(" { ");
            out.push_str(decl);
            out.push_str("; }\n");
        }
        out
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

struct InlineStyleHub {
    table: InlineStyleTable,
    provider: Option<gtk4::CssProvider>,
}

impl InlineStyleHub {
    fn new() -> Self {
        Self {
            table: InlineStyleTable::new(),
            provider: None,
        }
    }

    fn ensure_provider(&mut self) -> Option<&gtk4::CssProvider> {
        if self.provider.is_none()
            && let Some(display) = gdk::Display::default()
        {
            let provider = gtk4::CssProvider::new();
            provider.connect_parsing_error(|_provider, section, err| {
                eprintln!(
                    "shellie: inline style CSS error: {}",
                    format_css_parsing_error(None, "<inline-style>", section, err)
                );
            });
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 3,
            );
            self.provider = Some(provider);
        }
        self.provider.as_ref()
    }

    fn flush(&mut self) {
        let css = self.table.build_stylesheet();
        if let Some(p) = self.ensure_provider() {
            p.load_from_string(&css);
        }
    }
}

thread_local! {
    static INLINE_STYLE_HUB: RefCell<InlineStyleHub> = RefCell::new(InlineStyleHub::new());
}

/// RAII handle keeping a deduplicated inline `style="..."` rule alive in the single shared
/// `CssProvider`. Dropping the last lease for a style removes its rule immediately (0 leaks).
#[derive(Debug)]
pub struct InlineStyleLease {
    class_name: String,
}

impl InlineStyleLease {
    pub fn class_name(&self) -> &str {
        &self.class_name
    }
}

impl Drop for InlineStyleLease {
    fn drop(&mut self) {
        INLINE_STYLE_HUB.with(|hub| {
            let mut h = hub.borrow_mut();
            if h.table.release(&self.class_name) {
                h.flush();
            }
        });
    }
}

/// Acquires a scoped, deduplicated CSS class for an inline XML `style="..."` block.
pub fn acquire_inline_style(raw: &str) -> Option<InlineStyleLease> {
    INLINE_STYLE_HUB.with(|hub| {
        let mut h = hub.borrow_mut();
        match h.table.acquire(raw) {
            Ok(Some((cls, changed))) => {
                if changed {
                    h.flush();
                }
                Some(InlineStyleLease { class_name: cls })
            }
            Ok(None) => None,
            Err(err) => {
                eprintln!("shellie: inline style diabaikan: {err}");
                None
            }
        }
    })
}

#[cfg(test)]
pub fn inline_style_count() -> usize {
    INLINE_STYLE_HUB.with(|hub| hub.borrow().table.len())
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

window.shellie-window,
window.shellie-picker-window,
window.shellie-wifi-window,
window.shellie-clipboard-window,
window.shellie-screenshot-window,
window.shellie-control-center-window,
window.shellie-bluetooth-window,
window.shellie-session-window,
window.shellie-launcher-window,
window.shellie-notifications-window,
window.shellie-toast-window,
window.shellie-osd-window {{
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
/// 1. `$XDG_CONFIG_HOME/shellie/style.css`
/// 2. `~/.config/shellie/style.css`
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
        candidates.push(dir.join("shellie/style.css"));
    }
    if let Some(dir) = home {
        candidates.push(dir.join(".config/shellie/style.css"));
    }
    if let Some(dir) = cwd {
        candidates.push(dir.join("style.css"));
    }

    candidates.into_iter().find(|p| p.is_file())
}

/// Bundled stylesheet produced by recursively resolving local `@import` directives.
#[derive(Debug, Clone, Default)]
pub struct ResolvedCssBundle {
    pub css: String,
    pub line_map: CssLineMap,
    pub files: Vec<PathBuf>,
    pub errors: Vec<String>,
    pub bg_surface: Option<String>,
}

/// Flattens local `@import` directives up to [`MAX_CSS_IMPORT_DEPTH`] with cycle protection.
/// External URLs (`http://`, `https://`, `data:`) and missing files record non-fatal errors
/// so the remaining stylesheet stays readable and the shell never panics.
pub fn resolve_css_imports(entry_path: &Path) -> ResolvedCssBundle {
    let mut bundle = ResolvedCssBundle::default();
    let mut stack = HashSet::new();
    let mut included = HashSet::new();
    let mut out = String::new();
    expand_css_file(entry_path, 0, &mut stack, &mut included, &mut bundle, &mut out);
    bundle.bg_surface = extract_define_color(&out, "bg_surface");
    bundle.css = out;
    bundle
}

fn push_mapped_str(
    out: &mut String,
    line_map: &mut CssLineMap,
    file: &Path,
    src_line: usize,
    text: &str,
) {
    if line_map.is_empty() {
        line_map.push((file.to_path_buf(), src_line));
    }
    let mut line = src_line;
    for ch in text.chars() {
        out.push(ch);
        if ch == '\n' {
            line += 1;
            line_map.push((file.to_path_buf(), line));
        }
    }
}

fn push_mapped_char(
    out: &mut String,
    line_map: &mut CssLineMap,
    file: &Path,
    src_line: usize,
    ch: char,
) {
    if line_map.is_empty() {
        line_map.push((file.to_path_buf(), src_line));
    }
    out.push(ch);
    if ch == '\n' {
        line_map.push((file.to_path_buf(), src_line + 1));
    }
}

fn canonical_or_clean(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn expand_css_file(
    path: &Path,
    depth: usize,
    stack: &mut HashSet<PathBuf>,
    included: &mut HashSet<PathBuf>,
    bundle: &mut ResolvedCssBundle,
    out: &mut String,
) {
    let key = canonical_or_clean(path);
    if !bundle.files.iter().any(|p| canonical_or_clean(p) == key) {
        bundle.files.push(path.to_path_buf());
    }
    if stack.contains(&key) {
        bundle.errors.push(format!(
            "{}: siklus @import CSS terdeteksi",
            path.display()
        ));
        return;
    }
    if included.contains(&key) {
        return;
    }
    let raw = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) => {
            bundle
                .errors
                .push(format!("gagal membaca {}: {err}", path.display()));
            return;
        }
    };
    if let Err(err) = crate::preset::validate_css_syntax(path, &raw) {
        bundle.errors.push(err);
    }

    stack.insert(key.clone());
    included.insert(key.clone());
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));

    let mut cursor = 0usize;
    let bytes = raw.as_bytes();
    let mut in_comment = false;
    let mut in_string: Option<u8> = None;
    let mut line = 1usize;

    while cursor < bytes.len() {
        let ch = bytes[cursor];
        if in_comment {
            if ch == b'*' && cursor + 1 < bytes.len() && bytes[cursor + 1] == b'/' {
                push_mapped_str(out, &mut bundle.line_map, path, line, "*/");
                cursor += 2;
                in_comment = false;
            } else {
                let c = raw[cursor..].chars().next().unwrap();
                push_mapped_char(out, &mut bundle.line_map, path, line, c);
                if c == '\n' {
                    line += 1;
                }
                cursor += c.len_utf8();
            }
            continue;
        }
        if let Some(q) = in_string {
            if ch == b'\\' && cursor + 1 < bytes.len() {
                let start = cursor;
                cursor += 1;
                let esc = raw[cursor..].chars().next().unwrap();
                if esc == '\n' {
                    line += 1;
                }
                cursor += esc.len_utf8();
                push_mapped_str(out, &mut bundle.line_map, path, line, &raw[start..cursor]);
                continue;
            }
            let c = raw[cursor..].chars().next().unwrap();
            push_mapped_char(out, &mut bundle.line_map, path, line, c);
            if c == '\n' {
                line += 1;
            }
            cursor += c.len_utf8();
            if ch == q {
                in_string = None;
            }
            continue;
        }
        if ch == b'/' && cursor + 1 < bytes.len() && bytes[cursor + 1] == b'*' {
            push_mapped_str(out, &mut bundle.line_map, path, line, "/*");
            cursor += 2;
            in_comment = true;
            continue;
        }
        if ch == b'"' || ch == b'\'' {
            in_string = Some(ch);
            push_mapped_char(out, &mut bundle.line_map, path, line, ch as char);
            cursor += 1;
            continue;
        }
        if ch == b'@'
            && let Some((target, consumed, newlines)) = parse_at_import(&raw[cursor..])
        {
            let import_line = line;
            line += newlines;
            cursor += consumed;
            let trimmed = target.trim();
            if trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.starts_with("data:")
            {
                bundle.errors.push(format!(
                    "{}:{import_line}: @import CSS eksternal tidak didukung ('{trimmed}')",
                    path.display()
                ));
                continue;
            }
            if depth >= MAX_CSS_IMPORT_DEPTH {
                bundle.errors.push(format!(
                    "{}:{import_line}: kedalaman @import CSS melebihi batas maksimal {MAX_CSS_IMPORT_DEPTH} ('{trimmed}')",
                    path.display()
                ));
                continue;
            }
            let target_path = {
                let p = Path::new(trimmed);
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    base_dir.join(p)
                }
            };
            if !target_path.is_file() {
                let tk = canonical_or_clean(&target_path);
                if !bundle.files.iter().any(|p| canonical_or_clean(p) == tk) {
                    bundle.files.push(target_path.clone());
                }
                bundle.errors.push(format!(
                    "{}:{import_line}: file @import CSS tidak ditemukan: {}",
                    path.display(),
                    target_path.display()
                ));
                continue;
            }
            push_mapped_str(
                out,
                &mut bundle.line_map,
                path,
                import_line,
                &format!("\n/* @import {} */\n", target_path.display()),
            );
            // Reset line map anchor for the very first line of the imported file.
            if let Some(last) = bundle.line_map.last_mut() {
                *last = (target_path.clone(), 1);
            }
            expand_css_file(&target_path, depth + 1, stack, included, bundle, out);
            push_mapped_char(out, &mut bundle.line_map, path, line, '\n');
            if let Some(last) = bundle.line_map.last_mut() {
                *last = (path.to_path_buf(), line);
            }
            continue;
        }
        let c = raw[cursor..].chars().next().unwrap();
        push_mapped_char(out, &mut bundle.line_map, path, line, c);
        if c == '\n' {
            line += 1;
        }
        cursor += c.len_utf8();
    }

    stack.remove(&key);
}

/// Parses `@import url("foo.css");`, `@import url('foo.css');`, `@import url(foo.css);`,
/// `@import "foo.css";`, or `@import 'foo.css';`. Returns `(target, consumed_bytes, newlines)`.
fn parse_at_import(slice: &str) -> Option<(String, usize, usize)> {
    let lower_prefix = slice.get(..7)?;
    if !lower_prefix.eq_ignore_ascii_case("@import") {
        return None;
    }
    let after_kw = slice.get(7..)?;
    if !after_kw.starts_with(|c: char| c.is_ascii_whitespace()) {
        return None;
    }
    let ws_len = after_kw.len() - after_kw.trim_start().len();
    let rest = &after_kw[ws_len..];
    let mut consumed = 7 + ws_len;
    let (target, tail) = if let Some(url_rest) = rest
        .get(..4)
        .filter(|p| p.eq_ignore_ascii_case("url("))
        .and_then(|_| rest.get(4..))
    {
        let close = url_rest.find(')')?;
        let inner = url_rest[..close].trim();
        let unquoted = strip_css_quotes(inner);
        consumed += 4 + close + 1;
        (unquoted, &url_rest[close + 1..])
    } else if rest.starts_with('"') || rest.starts_with('\'') {
        let q = rest.chars().next()?;
        let inner = &rest[q.len_utf8()..];
        let close = inner.find(q)?;
        consumed += q.len_utf8() + close + q.len_utf8();
        (inner[..close].to_owned(), &inner[close + q.len_utf8()..])
    } else {
        return None;
    };

    let semi_idx = tail.find(';')?;
    consumed += semi_idx + 1;
    let newlines = slice[..consumed].bytes().filter(|&b| b == b'\n').count();
    Some((target, consumed, newlines))
}

fn strip_css_quotes(raw: &str) -> String {
    let t = raw.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"'))
            || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_owned()
    } else {
        t.to_owned()
    }
}

/// Extracts the last `@define-color <name> <value>;` value outside CSS comments.
pub fn extract_define_color(css: &str, name: &str) -> Option<String> {
    let mut result = None;
    let mut in_comment = false;
    let mut chars = css.chars().peekable();
    let mut line_buf = String::new();

    let flush = |line: &str, out: &mut Option<String>| {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("@define-color") {
            let mut parts = rest.split_whitespace();
            if let Some(tok) = parts.next()
                && tok == name
            {
                let value = parts.collect::<Vec<_>>().join(" ");
                let cleaned = value.trim_end_matches(';').trim();
                if !cleaned.is_empty() {
                    *out = Some(cleaned.to_owned());
                }
            }
        }
    };

    while let Some(ch) = chars.next() {
        if in_comment {
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                in_comment = false;
            }
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            in_comment = true;
            continue;
        }
        if ch == ';' || ch == '\n' {
            flush(&line_buf, &mut result);
            line_buf.clear();
        } else {
            line_buf.push(ch);
        }
    }
    flush(&line_buf, &mut result);
    result
}

/// Computes WCAG relative luminance `[0.0, 1.0]` for `#RGB`, `#RRGGBB`, `#RRGGBBAA`,
/// `rgb(r, g, b)`, or `rgba(r, g, b, a)`.
pub fn parse_css_color_luminance(raw: &str) -> Option<f64> {
    let s = raw.trim();
    let (r, g, b) = if let Some(hex) = s.strip_prefix('#') {
        match hex.len() {
            3 | 4 => {
                let mut it = hex.chars();
                let rh = u8::from_str_radix(&it.next()?.to_string().repeat(2), 16).ok()?;
                let gh = u8::from_str_radix(&it.next()?.to_string().repeat(2), 16).ok()?;
                let bh = u8::from_str_radix(&it.next()?.to_string().repeat(2), 16).ok()?;
                (rh, gh, bh)
            }
            6 | 8 => {
                let rh = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let gh = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let bh = u8::from_str_radix(&hex[4..6], 16).ok()?;
                (rh, gh, bh)
            }
            _ => return None,
        }
    } else {
        let inner = s
            .strip_prefix("rgba(")
            .or_else(|| s.strip_prefix("rgb("))
            .and_then(|t| t.strip_suffix(')'))?;
        let mut nums = inner.split([',', '/']).map(|p| p.trim().parse::<f64>().ok());
        let rf = nums.next()??.clamp(0.0, 255.0) as u8;
        let gf = nums.next()??.clamp(0.0, 255.0) as u8;
        let bf = nums.next()??.clamp(0.0, 255.0) as u8;
        (rf, gf, bf)
    };

    let lin = |c: u8| {
        let v = f64::from(c) / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    Some(0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b))
}

/// Queries `xdg-desktop-portal` `org.freedesktop.appearance color-scheme` (`1` = dark, `2` = light),
/// returning `None` if unavailable or `0` (no preference).
fn query_portal_prefers_dark() -> Option<bool> {
    let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let res = conn
        .call_sync(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
            "Read",
            Some(&("org.freedesktop.appearance", "color-scheme").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            250,
            gio::Cancellable::NONE,
        )
        .ok()?;
    // Portal returns `(v)` wrapping `u32` (occasionally nested `(vv)` depending on portal build).
    let outer = res.child_value(0);
    let inner = outer.as_variant().unwrap_or(outer);
    let val = inner.as_variant().unwrap_or(inner);
    match val.get::<u32>() {
        Some(1) => Some(true),
        Some(2) => Some(false),
        _ => None,
    }
}

/// Resolves effective dark-mode state from:
/// 1. `xdg-desktop-portal` `color-scheme`
/// 2. GTK `gtk-application-prefer-dark-theme`
/// 3. Relative luminance `< 0.5` of `@bg_surface` from `colors.css`
pub fn detect_system_prefers_dark(portal_override: Option<bool>, bg_surface: Option<&str>) -> bool {
    if let Some(p) = portal_override.or_else(query_portal_prefers_dark) {
        return p;
    }
    if let Some(settings) = gtk4::Settings::default()
        && settings.is_gtk_application_prefer_dark_theme()
    {
        return true;
    }
    if let Some(lum) = bg_surface.and_then(parse_css_color_luminance) {
        return lum < 0.5;
    }
    false
}

/// Active D-Bus subscription watching `xdg-desktop-portal` `color-scheme` changes (0 polling).
pub struct PortalColorSchemeWatcher {
    _sub: gio::SignalSubscription,
}

pub fn watch_portal_color_scheme(
    on_change: impl Fn(Option<bool>) + 'static,
) -> Option<PortalColorSchemeWatcher> {
    let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let cb = Rc::new(on_change);
    let sub = conn.subscribe_to_signal(
        Some("org.freedesktop.portal.Desktop"),
        Some("org.freedesktop.portal.Settings"),
        Some("SettingChanged"),
        Some("/org/freedesktop/portal/desktop"),
        Some("org.freedesktop.appearance"),
        gio::DBusSignalFlags::NONE,
        move |sig| {
            let ns: String = sig.parameters.child_value(0).get().unwrap_or_default();
            let key: String = sig.parameters.child_value(1).get().unwrap_or_default();
            if ns == "org.freedesktop.appearance" && key == "color-scheme" {
                let raw = sig.parameters.child_value(2);
                let val = raw.as_variant().unwrap_or(raw);
                let next = match val.get::<u32>() {
                    Some(1) => Some(true),
                    Some(2) => Some(false),
                    _ => None,
                };
                cb(next);
            }
        },
    );
    Some(PortalColorSchemeWatcher { _sub: sub })
}

/// Applies root state classes (`.dark`/`.light`, `.power-saver`, `.reduce-motion`) to a window.
pub fn apply_root_state_classes(
    window: &gtk4::ApplicationWindow,
    dark: bool,
    power_saver: bool,
    reduce_motion: bool,
) {
    if dark {
        window.add_css_class("dark");
        window.remove_css_class("light");
    } else {
        window.add_css_class("light");
        window.remove_css_class("dark");
    }
    if power_saver {
        window.add_css_class("power-saver");
    } else {
        window.remove_css_class("power-saver");
    }
    if reduce_motion {
        window.add_css_class("reduce-motion");
    } else {
        window.remove_css_class("reduce-motion");
    }
}

struct CssWatcherInner {
    entry_path: PathBuf,
    provider: Option<gtk4::CssProvider>,
    last_valid_css: String,
    line_map: Rc<RefCell<Option<CssLineMap>>>,
    saw_fatal_error: Rc<Cell<bool>>,
    watched_files: HashSet<PathBuf>,
    watched_dirs: HashSet<PathBuf>,
    monitors: Vec<gio::FileMonitor>,
    debounce_id: Option<glib::SourceId>,
    on_bg_surface: Rc<dyn Fn(Option<String>)>,
}

/// Keeps recursive `@import` `gio::FileMonitor` instances alive so saving `style.css` or any
/// imported file (such as `colors.css`) triggers debounced zero-polling hot-reload.
#[derive(Clone)]
pub struct CssWatcher {
    inner: Rc<RefCell<CssWatcherInner>>,
}

impl CssWatcher {
    fn reload_and_resync(&self, is_initial: bool) {
        let (entry_path, provider, line_map_rc, fatal_rc, on_bg) = {
            let g = self.inner.borrow();
            (
                g.entry_path.clone(),
                g.provider.clone(),
                Rc::clone(&g.line_map),
                Rc::clone(&g.saw_fatal_error),
                Rc::clone(&g.on_bg_surface),
            )
        };

        let bundle = resolve_css_imports(&entry_path);
        for err in &bundle.errors {
            eprintln!("shellie: CSS error: {err}");
        }

        let has_fatal_syntax = !bundle.errors.is_empty()
            && crate::preset::validate_css_syntax(&entry_path, &bundle.css).is_err();

        if !is_initial && has_fatal_syntax {
            eprintln!(
                "shellie: menjaga CSS valid terakhir karena error sintaks pada {}",
                entry_path.display()
            );
        } else {
            let prev_valid = self.inner.borrow().last_valid_css.clone();
            let prev_map = line_map_rc.borrow().clone();
            *line_map_rc.borrow_mut() = Some(bundle.line_map.clone());
            fatal_rc.set(false);
            if let Some(ref p) = provider {
                p.load_from_string(&bundle.css);
            }
            if !is_initial && fatal_rc.get() && !prev_valid.is_empty() {
                fatal_rc.set(false);
                *line_map_rc.borrow_mut() = prev_map;
                eprintln!(
                    "shellie: menjaga CSS valid terakhir karena GTK CSS error pada {}",
                    entry_path.display()
                );
                if let Some(ref p) = provider {
                    p.load_from_string(&prev_valid);
                }
            } else {
                fatal_rc.set(false);
                self.inner.borrow_mut().last_valid_css = bundle.css;
                on_bg(bundle.bg_surface);
            }
        }

        // Always keep watching every referenced file (even if currently missing/invalid) so
        // fixing or creating `colors.css` immediately triggers hot-reload.
        let mut next_files = HashSet::new();
        let mut next_dirs = HashSet::new();
        for f in bundle.files {
            if let Some(parent) = f.parent() {
                next_dirs.insert(parent.to_path_buf());
            }
            next_files.insert(canonical_or_clean(&f));
        }

        let new_dirs: Vec<PathBuf> = {
            let mut g = self.inner.borrow_mut();
            g.watched_files = next_files;
            let to_add: Vec<PathBuf> = next_dirs
                .difference(&g.watched_dirs)
                .cloned()
                .collect();
            for d in &to_add {
                g.watched_dirs.insert(d.clone());
            }
            to_add
        };

        for dir in new_dirs {
            if !dir.is_dir() {
                continue;
            }
            let parent_file = gio::File::for_path(&dir);
            let Ok(monitor) =
                parent_file.monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
            else {
                eprintln!("shellie: CSS hot-reload disabled ({})", dir.display());
                continue;
            };
            let watcher = self.clone();
            monitor.connect_changed(move |_, file, other_file, event| {
                if !matches!(
                    event,
                    FileMonitorEvent::Changed
                        | FileMonitorEvent::ChangesDoneHint
                        | FileMonitorEvent::Created
                        | FileMonitorEvent::MovedIn
                        | FileMonitorEvent::Renamed
                ) {
                    return;
                }
                let matches = |f: &gio::File| {
                    f.path().is_some_and(|p| {
                        let c = canonical_or_clean(&p);
                        watcher.inner.borrow().watched_files.contains(&c)
                    })
                };
                if matches(file) || other_file.is_some_and(matches) {
                    watcher.schedule_reload();
                }
            });
            self.inner.borrow_mut().monitors.push(monitor);
        }
    }

    fn schedule_reload(&self) {
        let prev = self.inner.borrow_mut().debounce_id.take();
        if let Some(id) = prev {
            id.remove();
        }
        let watcher = self.clone();
        let id = glib::timeout_add_local_once(
            Duration::from_millis(CSS_RELOAD_DEBOUNCE_MS),
            move || {
                watcher.inner.borrow_mut().debounce_id = None;
                watcher.reload_and_resync(false);
            },
        );
        self.inner.borrow_mut().debounce_id = Some(id);
    }

    #[allow(dead_code)]
    pub fn watched_file_count(&self) -> usize {
        self.inner.borrow().watched_files.len()
    }
}

/// Loads `style.css` using the documented lookup order, resolves recursive `@import`
/// directives (e.g. `colors.css`), and watches every resolved file via `gio::FileMonitor`
/// with zero polling. Errors never panic and broken hot-reloads keep the last valid CSS.
pub fn load_and_watch(
    on_bg_surface: impl Fn(Option<String>) + 'static,
) -> Option<CssWatcher> {
    let provider = gtk4::CssProvider::new();
    let line_map: Rc<RefCell<Option<CssLineMap>>> = Rc::new(RefCell::new(None));
    let saw_fatal_error = Rc::new(Cell::new(false));
    let fallback_label = resolve_style_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<embedded-style.css>".to_owned());

    let lm_err = Rc::clone(&line_map);
    let fatal_err = Rc::clone(&saw_fatal_error);
    let label_err = fallback_label.clone();
    provider.connect_parsing_error(move |_provider, section, err| {
        let lm = lm_err.borrow();
        let msg = format_css_parsing_error(lm.as_ref(), &label_err, section, err);
        eprintln!("shellie: CSS error: {msg}");
        if is_fatal_gtk_css_error(err) {
            fatal_err.set(true);
        }
    });

    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_USER,
        );
    }

    let Some(path) = resolve_style_path() else {
        eprintln!("shellie: style using embedded fallback");
        provider.load_from_string(DEFAULT_CSS);
        on_bg_surface(extract_define_color(DEFAULT_CSS, "bg_surface"));
        return None;
    };

    eprintln!("shellie: style watched at {}", path.display());
    let watcher = CssWatcher {
        inner: Rc::new(RefCell::new(CssWatcherInner {
            entry_path: path,
            provider: Some(provider),
            last_valid_css: String::new(),
            line_map,
            saw_fatal_error,
            watched_files: HashSet::new(),
            watched_dirs: HashSet::new(),
            monitors: Vec::new(),
            debounce_id: None,
            on_bg_surface: Rc::new(on_bg_surface),
        })),
    };
    watcher.reload_and_resync(true);
    Some(watcher)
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
        let dir = std::env::temp_dir().join(format!("shellie_css_test_{name}_{nanos}"));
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

        let home_css = home.join(".config/shellie/style.css");
        fs::create_dir_all(home_css.parent().unwrap()).unwrap();
        fs::write(&home_css, "/* home */").unwrap();
        assert_eq!(
            resolve_style_path_from(Some(&xdg), Some(&home), Some(&cwd)),
            Some(home_css)
        );

        let xdg_css = xdg.join("shellie/style.css");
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
        let mut cfg = Config {
            has_legacy_visual_blocks: true,
            ..Config::default()
        };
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
        let mut cfg = Config {
            has_legacy_visual_blocks: true,
            ..Config::default()
        };
        cfg.bar.height_px = 28;
        let css = build_theme_override_css(&cfg);
        assert!(css.contains("padding: 2px 10px;"));
        assert!(css.contains("min-width: 24px;\n  min-height: 24px;"));
        assert!(css.contains(".bar button.icon-btn image {\n  -gtk-icon-size: 15px;\n}"));
    }

    #[test]
    fn resolves_recursive_css_imports_with_cycle_and_depth_guards() {
        let root = make_temp_dir("imports");
        fs::write(
            root.join("colors.css"),
            "@define-color bg_surface #1F1E24;\n@define-color accent_sky #B3D7E4;\n",
        )
        .unwrap();
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("a.css"), "@import url(\"../colors.css\");\n.a { color: @accent_sky; }\n").unwrap();
        fs::write(
            root.join("style.css"),
            "/* @import url(\"ignored.css\"); */\n@import url(\"colors.css\");\n@import \"sub/a.css\";\n.root { background-color: @bg_surface; }\n",
        )
        .unwrap();

        let bundle = resolve_css_imports(&root.join("style.css"));
        assert!(bundle.errors.is_empty(), "errors: {:?}", bundle.errors);
        assert!(bundle.css.contains("@define-color bg_surface #1F1E24;"));
        assert!(bundle.css.contains(".a { color: @accent_sky; }"));
        assert!(!bundle.css.contains("ignored.css\n"));
        assert_eq!(bundle.bg_surface.as_deref(), Some("#1F1E24"));
        // colors.css should be deduplicated in output (appears once) while still watched.
        assert_eq!(
            bundle.css.matches("@define-color bg_surface").count(),
            1
        );
        assert_eq!(bundle.files.len(), 3);

        // Cycle detection: cyc_a <-> cyc_b
        fs::write(root.join("cyc_a.css"), "@import url(\"cyc_b.css\");").unwrap();
        fs::write(root.join("cyc_b.css"), "@import url(\"cyc_a.css\");").unwrap();
        let cyc = resolve_css_imports(&root.join("cyc_a.css"));
        assert!(cyc.errors.iter().any(|e| e.contains("siklus")), "{:?}", cyc.errors);

        // Depth cap: 0 -> 1 -> 2 -> 3 -> 4 -> 5 (depth 5 rejected)
        for i in 0..=5 {
            let content = if i < 5 {
                format!("@import url(\"d{}.css\");\n.d{i} {{ }}\n", i + 1)
            } else {
                ".d5 { }\n".to_owned()
            };
            fs::write(root.join(format!("d{i}.css")), content).unwrap();
        }
        let deep = resolve_css_imports(&root.join("d0.css"));
        assert!(deep.errors.iter().any(|e| e.contains("batas maksimal 4")), "{:?}", deep.errors);

        // Missing import is reported cleanly without panic
        fs::write(root.join("miss.css"), "@import url(\"nope.css\");\n.ok { }\n").unwrap();
        let miss = resolve_css_imports(&root.join("miss.css"));
        assert!(miss.errors.iter().any(|e| e.contains("tidak ditemukan")));
        assert!(miss.css.contains(".ok { }"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_css_color_luminance_and_resolves_dark_fallback() {
        let dark_lum = parse_css_color_luminance("#1F1E24").unwrap();
        let light_lum = parse_css_color_luminance("#F9F5F8").unwrap();
        let rgb_lum = parse_css_color_luminance("rgba(255, 255, 255, 0.9)").unwrap();
        let short_lum = parse_css_color_luminance("#000").unwrap();
        assert!(dark_lum < 0.5);
        assert!(light_lum > 0.5);
        assert!(rgb_lum > 0.9);
        assert!(short_lum < 0.01);
        assert!(detect_system_prefers_dark(Some(true), Some("#FFFFFF")));
        assert!(!detect_system_prefers_dark(Some(false), Some("#000000")));

        // Thin v0.6 config must NOT generate PRIORITY_USER + 2 overrides that stomp on colors.css.
        let thin_cfg = Config::default();
        assert!(!thin_cfg.has_legacy_visual_blocks);
        assert!(effective_theme_override_css(&thin_cfg).is_empty());
    }

    #[test]
    fn hot_reloads_colors_css_and_keeps_valid_css_on_error() {
        let root = make_temp_dir("hotreload");
        let colors_path = root.join("colors.css");
        let style_path = root.join("style.css");
        fs::write(&colors_path, "@define-color bg_surface #F9F5F8;\n").unwrap();
        fs::write(
            &style_path,
            "@import url(\"colors.css\");\n.bar-surface { background-color: @bg_surface; }\n",
        )
        .unwrap();

        let ctx = glib::MainContext::default();
        let _guard = ctx.acquire().expect("acquire main context");
        let seen: Rc<RefCell<Vec<Option<String>>>> = Rc::new(RefCell::new(Vec::new()));
        let seen_cb = Rc::clone(&seen);
        let watcher = CssWatcher {
            inner: Rc::new(RefCell::new(CssWatcherInner {
                entry_path: style_path.clone(),
                provider: None,
                last_valid_css: String::new(),
                line_map: Rc::new(RefCell::new(None)),
                saw_fatal_error: Rc::new(Cell::new(false)),
                watched_files: HashSet::new(),
                watched_dirs: HashSet::new(),
                monitors: Vec::new(),
                debounce_id: None,
                on_bg_surface: Rc::new(move |bg| seen_cb.borrow_mut().push(bg)),
            })),
        };
        watcher.reload_and_resync(true);
        assert_eq!(seen.borrow().as_slice(), &[Some("#F9F5F8".to_owned())]);
        assert_eq!(watcher.watched_file_count(), 2);

        // Save updated colors.css -> recursive watcher must reload without restarting.
        fs::write(&colors_path, "@define-color bg_surface #1F1E24;\n").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while seen.borrow().len() < 2 && std::time::Instant::now() < deadline {
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            seen.borrow().last().cloned().flatten().as_deref(),
            Some("#1F1E24"),
            "seen updates: {:?}",
            *seen.borrow()
        );
        assert!(
            watcher
                .inner
                .borrow()
                .last_valid_css
                .contains("#1F1E24")
        );

        // Write broken colors.css (unclosed brace) -> must keep last valid CSS (#1F1E24).
        fs::write(&colors_path, "@define-color bg_surface #000000;\n.broken {\n").unwrap();
        let wait_broken = std::time::Instant::now() + Duration::from_millis(280);
        while std::time::Instant::now() < wait_broken {
            ctx.iteration(false);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            watcher
                .inner
                .borrow()
                .last_valid_css
                .contains("#1F1E24"),
            "broken CSS must preserve last valid stylesheet"
        );
        assert_eq!(seen.borrow().len(), 2, "broken CSS must not emit theme switch");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn inline_style_table_deduplicates_guards_braces_and_frees_on_release() {
        let mut table = InlineStyleTable::new();
        let (cls_a, ch1) = table
            .acquire("background-color: @bg_elevated;\n  padding: 8px;")
            .unwrap()
            .unwrap();
        assert!(ch1);
        assert!(cls_a.starts_with("shellie-s-"));

        // Whitespace / trailing semicolon variants deduplicate to the exact same class.
        let (cls_b, ch2) = table
            .acquire("  background-color: @bg_elevated; padding: 8px  ")
            .unwrap()
            .unwrap();
        assert!(!ch2);
        assert_eq!(cls_a, cls_b);
        assert_eq!(table.len(), 1);

        // Brace injection is rejected cleanly so other widgets remain protected.
        assert!(table.acquire("color: red; } * { opacity: 0").is_err());
        assert!(table.acquire("   ;  ").unwrap().is_none());

        let css = table.build_stylesheet();
        assert!(css.contains(&format!(".{cls_a} {{ background-color: @bg_elevated; padding: 8px; }}")));

        // First release keeps rule alive because refcount is still 1; second removes it (0 leak).
        assert!(!table.release(&cls_a));
        assert_eq!(table.len(), 1);
        assert!(table.release(&cls_b));
        assert!(table.is_empty());

        // Test RAII global leases release cleanly back to 0.
        let before = inline_style_count();
        {
            let l1 = acquire_inline_style("border-radius: 12px; padding: 6px;").unwrap();
            let l2 = acquire_inline_style("border-radius: 12px; padding: 6px").unwrap();
            assert_eq!(l1.class_name(), l2.class_name());
            assert_eq!(inline_style_count(), before + 1);
        }
        assert_eq!(inline_style_count(), before);
    }

    #[test]
    fn baseline_reset_and_import_line_map_cover_expected_selectors_and_files() {
        for sel in ["button", "entry", "listview", "row", "popover"] {
            assert!(BASELINE_RESET_CSS.contains(sel), "missing reset selector: {sel}");
        }

        let root = make_temp_dir("linemap");
        let colors = root.join("colors.css");
        let style = root.join("style.css");
        fs::write(&colors, "@define-color bg #111;\n@define-color fg #eee;\n").unwrap();
        fs::write(&style, "@import url(\"colors.css\");\n.a {\n  color: @fg;\n}\n").unwrap();
        let bundle = resolve_css_imports(&style);
        assert!(bundle.errors.is_empty());
        let a_line_idx = bundle
            .css
            .lines()
            .position(|l| l.contains("color: @fg"))
            .unwrap();
        let (mapped_path, mapped_line) = map_css_location(Some(&bundle.line_map), "fallback", a_line_idx + 1);
        assert!(mapped_path.ends_with("style.css"), "got {mapped_path}");
        assert_eq!(mapped_line, 3);
        let _ = fs::remove_dir_all(&root);
    }
}

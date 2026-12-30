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
    let b = &config.bar;

    let bg_surface = sanitize_css_token(&c.bg_surface, "#F9F5F8");
    let bg_elevated = sanitize_css_token(&c.bg_elevated, "#FFFFFF");
    let bg_subtle = sanitize_css_token(&c.bg_subtle, "#F2EEF1");
    let bg_muted = sanitize_css_token(&c.bg_muted, "#E5E3E8");
    let border_hairline = sanitize_css_token(&c.border_hairline, "rgba(28, 27, 31, 0.08)");
    let border_strong = sanitize_css_token(&c.border_strong, "rgba(28, 27, 31, 0.14)");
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
        &t.font_family,
        "\"Inter\", \"Plus Jakarta Sans\", \"Noto Sans\", sans-serif",
    );

    let bar_pad_y = if b.height <= 32 { 1 } else { 2 };
    let pr = t.panel_radius;
    let cr = t.card_radius;
    let pill = t.pill_radius;

    let dropdown_radius = if b.floating_radius > 0 {
        format!("{pr}px")
    } else if b.position == BarPosition::Bottom {
        format!("{pr}px {pr}px 0 0")
    } else {
        format!("0 0 {pr}px {pr}px")
    };

    let floating_bar_border = if b.floating_radius > 0 {
        "border: 1px solid @border_strong;"
    } else {
        ""
    };

    let no_anim = if !config.animations.enabled {
        "* { transition-duration: 0ms; }\n"
    } else {
        ""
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
  font-size: {font_size}px;
}}

.bar {{
  background-color: alpha(@bg_surface, {bar_opacity:.3});
  padding: {bar_pad_y}px {pad_x}px;
  border-radius: {floating_radius}px;
  {floating_bar_border}
}}

.dropdown-card {{
  background-color: alpha(@bg_surface, {panel_opacity:.3});
  border-radius: {dropdown_radius};
}}

.toast-card,
.osd-pill {{
  background-color: alpha(@bg_surface, {panel_opacity:.3});
}}

.wifi-hero,
.wifi-row,
.clipboard-row,
.screenshot-option,
.cc-tile,
.cc-section,
.cc-media-card,
.notif-row,
button.wallpaper-tile {{
  border-radius: {cr}px;
}}

.workspaces,
.window-title,
.clock-pill,
.quick-settings-pill,
.custom-module,
button.workspace,
button.folder-chip,
button.cc-profile-btn,
button.cc-sink-chip {{
  border-radius: {pill}px;
}}

{no_anim}"#,
        font_size = t.font_size,
        bar_opacity = t.bar_opacity,
        pad_x = b.padding_x,
        floating_radius = b.floating_radius,
        panel_opacity = t.panel_opacity,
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
        cfg.animations.enabled = false;
        let css = build_theme_override_css(&cfg);
        assert!(css.contains("@define-color bg_surface        #F9F5F8;"));
        assert!(css.contains("@define-color accent_sky        #88CCEE;"));
        assert!(css.contains("transition-duration: 0ms;"));
    }
}

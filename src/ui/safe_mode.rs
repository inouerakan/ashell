use std::cell::RefCell;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;

use gtk4::gdk;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

/// Hardcoded high-contrast CSS for the emergency Safe-Mode ribbon.
/// Layered at `STYLE_PROVIDER_PRIORITY_USER + 100` so it stays completely readable
/// even when the user's `colors.css` or `style.css` is missing or broken.
const SAFE_MODE_CSS: &str = r#"
window.shellie-safe-mode-window {
  background-color: transparent;
}

.shellie-safe-mode-bar {
  background-color: #1E1A1D;
  color: #ECEFF4;
  border-bottom: 2px solid #F2999B;
  padding: 6px 14px;
  font-family: sans-serif;
  font-size: 12px;
}

.shellie-safe-mode-badge {
  background-color: #F2999B;
  color: #1C1B1F;
  border-radius: 9999px;
  padding: 2px 8px;
  font-weight: 700;
  font-size: 11px;
}

.shellie-safe-mode-msg {
  color: #ECEFF4;
  font-family: monospace;
  font-size: 12px;
}

button.shellie-safe-mode-btn {
  all: unset;
  background-color: #3B3E44;
  color: #ECEFF4;
  border: 1px solid rgba(236, 239, 244, 0.25);
  border-radius: 8px;
  padding: 3px 10px;
  font-size: 11px;
  font-weight: 600;
}

button.shellie-safe-mode-btn:hover {
  background-color: #4C5058;
}

button.shellie-safe-mode-btn.primary {
  background-color: #B3D7E4;
  color: #1C1B1F;
  border-color: transparent;
}

button.shellie-safe-mode-btn.primary:hover {
  background-color: #A3CCDC;
}
"#;

/// Returns `$XDG_RUNTIME_DIR/shellie-boot-error.log` (or `/tmp/shellie-boot-error-<uid>.log`).
pub fn boot_error_log_path() -> PathBuf {
    if let Some(rt) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(rt).join("shellie-boot-error.log");
    }
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/shellie-boot-error-{uid}.log"))
}

/// Decides whether emergency Safe-Mode should appear on cold boot:
/// active only when enabled, there were widget files to load, errors occurred,
/// and ZERO declarative windows managed to mount.
pub fn should_enter_safe_mode(
    safe_mode_enabled: bool,
    widget_file_count: usize,
    error_count: usize,
    mounted_window_count: usize,
) -> bool {
    safe_mode_enabled && widget_file_count > 0 && error_count > 0 && mounted_window_count == 0
}

pub fn format_safe_mode_summary(errors: &[String]) -> String {
    let first = errors
        .first()
        .map(|s| s.lines().next().unwrap_or(s.as_str()).trim())
        .unwrap_or("gagal memuat widget");
    let extra = errors.len().saturating_sub(1);
    if extra > 0 {
        format!("{first} (+{extra} error lain)")
    } else {
        first.to_owned()
    }
}

pub fn write_boot_error_log(path: &Path, errors: &[String]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("gagal membuat direktori log {}: {err}", parent.display()))?;
    }
    let mut text = String::from("shellie cold-boot error log\n===========================\n\n");
    for (idx, err) in errors.iter().enumerate() {
        text.push_str(&format!("[{}] {err}\n", idx + 1));
    }
    fs::write(path, text)
        .map_err(|err| format!("gagal menulis log {}: {err}", path.display()))
}

struct SafeModeInner {
    window: gtk4::ApplicationWindow,
    msg_label: gtk4::Label,
    _provider: gtk4::CssProvider,
}

/// Minimal hardcoded top emergency ribbon shown when cold boot fails across all `widgets/*.xml`.
#[derive(Clone)]
pub struct SafeModeBar {
    inner: Rc<RefCell<Option<SafeModeInner>>>,
}

impl SafeModeBar {
    pub fn show(
        app: &gtk4::Application,
        errors: &[String],
        on_reload: impl Fn() + 'static,
    ) -> Self {
        let log_path = boot_error_log_path();
        if let Err(err) = write_boot_error_log(&log_path, errors) {
            eprintln!("shellie: {err}");
        }

        let provider = gtk4::CssProvider::new();
        provider.load_from_string(SAFE_MODE_CSS);
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 100,
            );
        }

        let badge = gtk4::Label::builder()
            .label("SAFE MODE")
            .valign(gtk4::Align::Center)
            .css_classes(["shellie-safe-mode-badge"])
            .build();

        let msg_label = gtk4::Label::builder()
            .label(format_safe_mode_summary(errors))
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .valign(gtk4::Align::Center)
            .css_classes(["shellie-safe-mode-msg"])
            .build();

        let reload_btn = gtk4::Button::builder()
            .label("Reload")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .css_classes(["shellie-safe-mode-btn", "primary"])
            .build();
        reload_btn.connect_clicked(move |_| on_reload());

        let open_log_btn = gtk4::Button::builder()
            .label("Open Log")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text(log_path.display().to_string())
            .css_classes(["shellie-safe-mode-btn"])
            .build();
        let log_for_click = log_path.clone();
        open_log_btn.connect_clicked(move |_| {
            let _ = Command::new("xdg-open")
                .arg(&log_for_click)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        });

        let bar = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(10)
            .css_classes(["shellie-safe-mode-bar"])
            .build();
        bar.append(&badge);
        bar.append(&msg_label);
        bar.append(&reload_btn);
        bar.append(&open_log_btn);

        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("shellie-safe-mode")
            .css_classes(["shellie-safe-mode-window"])
            .child(&bar)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("shellie-safe-mode"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_keyboard_mode(KeyboardMode::None);
        window.auto_exclusive_zone_enable();
        window.present();

        Self {
            inner: Rc::new(RefCell::new(Some(SafeModeInner {
                window,
                msg_label,
                _provider: provider,
            }))),
        }
    }

    pub fn update_errors(&self, errors: &[String]) {
        let log_path = boot_error_log_path();
        let _ = write_boot_error_log(&log_path, errors);
        if let Some(inner) = self.inner.borrow().as_ref() {
            inner.msg_label.set_text(&format_safe_mode_summary(errors));
        }
    }

    pub fn dismiss(&self) {
        if let Some(inner) = self.inner.borrow_mut().take() {
            inner.window.set_exclusive_zone(0);
            inner.window.set_visible(false);
            inner.window.close();
        }
    }

    #[allow(dead_code)]
    pub fn is_active(&self) -> bool {
        self.inner.borrow().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_mode_trigger_and_log_formatting() {
        assert!(should_enter_safe_mode(true, 1, 1, 0));
        assert!(!should_enter_safe_mode(false, 1, 1, 0));
        assert!(!should_enter_safe_mode(true, 0, 1, 0));
        assert!(!should_enter_safe_mode(true, 2, 0, 0));
        assert!(!should_enter_safe_mode(true, 2, 1, 1));

        let summary = format_safe_mode_summary(&[
            "bar.xml:4:2: XML tidak valid".to_owned(),
            "wifi.xml:9:1: tag tidak dikenal".to_owned(),
        ]);
        assert!(summary.contains("bar.xml:4:2"));
        assert!(summary.contains("+1 error lain"));
    }
}

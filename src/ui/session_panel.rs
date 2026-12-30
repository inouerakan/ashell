use std::cell::RefCell;
use std::process::{Command, Stdio};
use std::rc::Rc;

use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::Config;

const REVEAL_DURATION_MS: u32 = 220;
const CARD_WIDTH: i32 = 320;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionAction {
    Lock,
    Suspend,
    Logout,
    Reboot,
    Shutdown,
}

impl SessionAction {
    fn needs_confirm(self) -> bool {
        matches!(self, Self::Logout | Self::Reboot | Self::Shutdown)
    }
}

struct ActionRow {
    action: SessionAction,
    row: gtk4::Box,
    desc: gtk4::Label,
    default_desc: &'static str,
}

struct SessionPanelInner {
    window: gtk4::ApplicationWindow,
    revealer: gtk4::Revealer,
    card: gtk4::Box,
    rows: Vec<ActionRow>,
    pending_confirm: Option<SessionAction>,
    confirm_destructive: bool,
    lock_command: String,
    suspend_command: String,
    reboot_command: String,
    shutdown_command: String,
    is_open: bool,
    on_open_changed: Rc<dyn Fn(bool)>,
}

/// Executes the user-configured screen locker command in a detached child process.
pub fn run_lock_command(cmd: &str) {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return;
    }
    let _ = Command::new("sh")
        .args(["-c", trimmed])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Soft Pastel Bento Session & Power menu with lightweight 2-click confirmation
/// for destructive actions (Logout, Reboot, Shutdown).
#[derive(Clone)]
pub struct SessionPanel {
    inner: Rc<RefCell<SessionPanelInner>>,
}

impl SessionPanel {
    pub fn new(app: &gtk4::Application, on_open_changed: impl Fn(bool) + 'static) -> Self {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .width_request(CARD_WIDTH)
            .css_classes(["dropdown-card", "session-panel"])
            .build();

        let header = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["screenshot-header"])
            .build();

        let title_col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();

        let title = gtk4::Label::builder()
            .label("Sesi & Daya")
            .halign(gtk4::Align::Start)
            .css_classes(["screenshot-title"])
            .build();

        let meta = gtk4::Label::builder()
            .label("Kontrol sesi Niri dan daya sistem")
            .halign(gtk4::Align::Start)
            .css_classes(["screenshot-meta"])
            .build();

        title_col.append(&title);
        title_col.append(&meta);

        let close_btn = gtk4::Button::builder()
            .icon_name("window-close-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text("Tutup (Esc)")
            .css_classes(["icon-btn", "screenshot-close"])
            .build();

        header.append(&title_col);
        header.append(&close_btn);
        card.append(&header);

        let options = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .build();

        let revealer = gtk4::Revealer::builder()
            .transition_type(gtk4::RevealerTransitionType::SlideDown)
            .transition_duration(REVEAL_DURATION_MS)
            .reveal_child(false)
            .hexpand(true)
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .margin_end(10)
            .child(&card)
            .build();

        let backdrop = gtk4::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .css_classes(["picker-backdrop"])
            .build();
        backdrop.append(&revealer);

        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("ashell-session")
            .css_classes(["ashell-session-window"])
            .child(&backdrop)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-session"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let inner = Rc::new(RefCell::new(SessionPanelInner {
            window: window.clone(),
            revealer: revealer.clone(),
            card: card.clone(),
            rows: Vec::new(),
            pending_confirm: None,
            confirm_destructive: true,
            lock_command: "hyprlock".to_owned(),
            suspend_command: "systemctl suspend".to_owned(),
            reboot_command: "systemctl reboot".to_owned(),
            shutdown_command: "systemctl poweroff".to_owned(),
            is_open: false,
            on_open_changed: Rc::new(on_open_changed),
        }));

        let panel = Self { inner };

        let specs = [
            (
                "Kunci Layar",
                "Jalankan screen locker",
                "system-lock-screen-symbolic",
                "lock",
                SessionAction::Lock,
            ),
            (
                "Tidur (Suspend)",
                "Masuk mode hemat daya",
                "weather-clear-night-symbolic",
                "suspend",
                SessionAction::Suspend,
            ),
            (
                "Keluar Sesi",
                "Tutup sesi compositor Niri",
                "system-log-out-symbolic",
                "logout",
                SessionAction::Logout,
            ),
            (
                "Muat Ulang",
                "Restart komputer",
                "system-reboot-symbolic",
                "reboot",
                SessionAction::Reboot,
            ),
            (
                "Matikan",
                "Matikan komputer",
                "system-shutdown-symbolic",
                "shutdown",
                SessionAction::Shutdown,
            ),
        ];

        for (label, default_desc, icon_name, accent_class, action) in specs {
            let (row, desc_lbl) = build_session_row(label, default_desc, icon_name, accent_class);
            let p_click = panel.clone();
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                p_click.handle_action_click(action);
            });
            row.add_controller(click);
            options.append(&row);
            panel.inner.borrow_mut().rows.push(ActionRow {
                action,
                row,
                desc: desc_lbl,
                default_desc,
            });
        }
        card.append(&options);

        let inner_weak = Rc::downgrade(&panel.inner);
        revealer.connect_child_revealed_notify(move |rev| {
            let Some(rc) = inner_weak.upgrade() else {
                return;
            };
            let win = {
                let Ok(guard) = rc.try_borrow() else {
                    return;
                };
                if rev.is_child_revealed() || guard.is_open {
                    return;
                }
                guard.window.clone()
            };
            win.set_keyboard_mode(KeyboardMode::None);
            win.set_visible(false);
        });

        let panel_close = panel.clone();
        close_btn.connect_clicked(move |_| panel_close.close());

        let click_outside = gtk4::GestureClick::new();
        let panel_bg = panel.clone();
        let card_ref = card.clone();
        let backdrop_ref = backdrop.clone();
        click_outside.connect_pressed(move |_, _, x, y| {
            let inside = card_ref
                .compute_bounds(&backdrop_ref)
                .is_some_and(|b| b.contains_point(&graphene::Point::new(x as f32, y as f32)));
            if !inside {
                panel_bg.close();
            }
        });
        backdrop.add_controller(click_outside);

        let key_ctrl = gtk4::EventControllerKey::new();
        let panel_key = panel.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                panel_key.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(key_ctrl);

        panel
    }

    pub fn apply_config(&self, config: &Config) {
        let (revealer, card, row_vis) = {
            let mut guard = self.inner.borrow_mut();
            guard.confirm_destructive = config.session.confirm_destructive;
            guard.lock_command = config.session.lock_command.clone();
            guard.suspend_command = config.session.suspend_command.clone();
            guard.reboot_command = config.session.reboot_command.clone();
            guard.shutdown_command = config.session.shutdown_command.clone();
            let vis: Vec<(gtk4::Box, bool)> = guard
                .rows
                .iter()
                .map(|r| {
                    let show = match r.action {
                        SessionAction::Lock => config.session.show_lock,
                        SessionAction::Suspend => config.session.show_suspend,
                        SessionAction::Logout => config.session.show_logout,
                        SessionAction::Reboot => config.session.show_reboot,
                        SessionAction::Shutdown => config.session.show_shutdown,
                    };
                    (r.row.clone(), show)
                })
                .collect();
            (guard.revealer.clone(), guard.card.clone(), vis)
        };
        for (row, show) in row_vis {
            row.set_visible(show);
        }
        crate::ui::apply_overlay_layout(
            &revealer,
            &card,
            config.bar.position,
            config.session.panel_width,
            config.animations.effective_reveal_ms(),
        );
    }

    pub fn open(&self, _bar_height: i32) {
        self.reset_confirm();
        let (window, revealer, card, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if inner.is_open {
                return;
            }
            inner.is_open = true;
            (
                inner.window.clone(),
                inner.revealer.clone(),
                inner.card.clone(),
                Rc::clone(&inner.on_open_changed),
            )
        };

        revealer.set_margin_top(0);
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_visible(true);
        on_open_changed(true);

        let inner_weak = Rc::downgrade(&self.inner);
        glib::idle_add_local_once(move || {
            let Some(rc) = inner_weak.upgrade() else {
                return;
            };
            if rc.borrow().is_open {
                card.add_css_class("open");
                revealer.set_reveal_child(true);
            }
        });
    }

    pub fn close(&self) {
        self.reset_confirm();
        let (window, revealer, card, on_open_changed, was_revealed) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.is_open {
                return;
            }
            inner.is_open = false;
            let was_rev = inner.revealer.is_child_revealed();
            (
                inner.window.clone(),
                inner.revealer.clone(),
                inner.card.clone(),
                Rc::clone(&inner.on_open_changed),
                was_rev,
            )
        };

        on_open_changed(false);
        card.remove_css_class("open");
        revealer.set_reveal_child(false);
        if !was_revealed {
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_visible(false);
        }
    }

    fn reset_confirm(&self) {
        let rows: Vec<(gtk4::Box, gtk4::Label, &'static str)> = {
            let mut guard = self.inner.borrow_mut();
            guard.pending_confirm = None;
            guard
                .rows
                .iter()
                .map(|r| (r.row.clone(), r.desc.clone(), r.default_desc))
                .collect()
        };
        for (row, desc, default_desc) in rows {
            row.remove_css_class("confirming");
            desc.set_label(default_desc);
        }
    }

    fn handle_action_click(&self, action: SessionAction) {
        let (execute_now, cmd_str, rows_update) = {
            let mut guard = self.inner.borrow_mut();
            if guard.confirm_destructive
                && action.needs_confirm()
                && guard.pending_confirm != Some(action)
            {
                guard.pending_confirm = Some(action);
                let updates: Vec<(gtk4::Box, gtk4::Label, &'static str, bool)> = guard
                    .rows
                    .iter()
                    .map(|r| {
                        (
                            r.row.clone(),
                            r.desc.clone(),
                            r.default_desc,
                            r.action == action,
                        )
                    })
                    .collect();
                (false, String::new(), updates)
            } else {
                guard.pending_confirm = None;
                let cmd = match action {
                    SessionAction::Lock => guard.lock_command.clone(),
                    SessionAction::Suspend => guard.suspend_command.clone(),
                    SessionAction::Reboot => guard.reboot_command.clone(),
                    SessionAction::Shutdown => guard.shutdown_command.clone(),
                    SessionAction::Logout => String::new(),
                };
                (true, cmd, Vec::new())
            }
        };

        if !execute_now {
            for (row, desc, default_desc, is_target) in rows_update {
                if is_target {
                    row.add_css_class("confirming");
                    desc.set_label("Klik sekali lagi untuk konfirmasi");
                } else {
                    row.remove_css_class("confirming");
                    desc.set_label(default_desc);
                }
            }
            return;
        }

        self.close();
        match action {
            SessionAction::Lock => run_lock_command(&cmd_str),
            SessionAction::Logout => crate::niri::quit(),
            SessionAction::Suspend | SessionAction::Reboot | SessionAction::Shutdown => {
                run_shell_command(&cmd_str);
            }
        }
    }
}

fn run_shell_command(cmd: &str) {
    let cmd = cmd.trim().to_owned();
    if cmd.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let _ = Command::new("sh")
            .args(["-c", &cmd])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

fn build_session_row(
    label: &str,
    desc: &str,
    icon_name: &str,
    accent_class: &str,
) -> (gtk4::Box, gtk4::Label) {
    let icon_chip = gtk4::Box::builder()
        .width_request(36)
        .height_request(36)
        .hexpand(false)
        .vexpand(false)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::Center)
        .css_classes(["session-icon-chip", accent_class])
        .build();
    let icon = gtk4::Image::builder()
        .icon_name(icon_name)
        .pixel_size(16)
        .width_request(36)
        .height_request(36)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    icon_chip.append(&icon);

    let text_col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(2)
        .hexpand(true)
        .halign(gtk4::Align::Fill)
        .valign(gtk4::Align::Center)
        .build();

    let title_lbl = gtk4::Label::builder()
        .label(label)
        .hexpand(true)
        .halign(gtk4::Align::Start)
        .xalign(0.0)
        .css_classes(["screenshot-option-title"])
        .build();

    let desc_lbl = gtk4::Label::builder()
        .label(desc)
        .hexpand(true)
        .halign(gtk4::Align::Start)
        .xalign(0.0)
        .css_classes(["screenshot-option-desc"])
        .build();

    text_col.append(&title_lbl);
    text_col.append(&desc_lbl);

    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .hexpand(true)
        .halign(gtk4::Align::Fill)
        .css_classes(["screenshot-option", "session-option"])
        .build();
    row.set_cursor_from_name(Some("pointer"));
    row.append(&icon_chip);
    row.append(&text_col);
    (row, desc_lbl)
}

use std::cell::RefCell;
use std::process::{Command, Stdio};
use std::rc::Rc;

use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::AnimBox;
use crate::config::{BarPosition, Config};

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
    anim_box: AnimBox,
    card: gtk4::Box,
    rows: Vec<ActionRow>,
    pending_confirm: Option<SessionAction>,
    confirm_timer: Option<glib::SourceId>,
    confirm_destructive: bool,
    confirm_timeout_ms: u32,
    close_on_backdrop_click: bool,
    close_on_escape: bool,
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
            .css_classes(["dropdown-card", "session-panel", "anim-managed"])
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

        let anim_box = AnimBox::new();
        anim_box.set_hexpand(true);
        anim_box.set_halign(gtk4::Align::End);
        anim_box.set_valign(gtk4::Align::Start);
        anim_box.set_margin_end(10);
        anim_box.set_child(Some(&card));

        let backdrop = gtk4::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .css_classes(["picker-backdrop"])
            .build();
        backdrop.append(&anim_box);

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
            anim_box: anim_box.clone(),
            card: card.clone(),
            rows: Vec::new(),
            pending_confirm: None,
            confirm_timer: None,
            confirm_destructive: true,
            confirm_timeout_ms: 3500,
            close_on_backdrop_click: true,
            close_on_escape: true,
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
        anim_box.set_on_closed(move || {
            let Some(rc) = inner_weak.upgrade() else {
                return;
            };
            let win = {
                let Ok(guard) = rc.try_borrow() else {
                    return;
                };
                if guard.is_open {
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
            if !panel_bg.inner.borrow().close_on_backdrop_click {
                return;
            }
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
            if key == gdk::Key::Escape && panel_key.inner.borrow().close_on_escape {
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
        let sess = &config.panels.session;
        let common = &config.panels.common;
        let (anim_box, card, row_vis) = {
            let mut guard = self.inner.borrow_mut();
            guard.confirm_destructive = sess.require_double_click_confirm;
            guard.confirm_timeout_ms = sess.confirm_timeout_ms;
            guard.close_on_backdrop_click = common.close_on_backdrop_click;
            guard.close_on_escape = common.close_on_escape;
            guard.lock_command = sess.lock_command.clone();
            guard.suspend_command = sess.suspend_command.clone();
            guard.reboot_command = sess.reboot_command.clone();
            guard.shutdown_command = sess.shutdown_command.clone();
            let vis: Vec<(gtk4::Box, bool)> = guard
                .rows
                .iter()
                .map(|r| {
                    let show = match r.action {
                        SessionAction::Lock => sess.show_lock,
                        SessionAction::Suspend => sess.show_suspend,
                        SessionAction::Logout => sess.show_logout,
                        SessionAction::Reboot => sess.show_reboot,
                        SessionAction::Shutdown => sess.show_shutdown,
                    };
                    (r.row.clone(), show)
                })
                .collect();
            (guard.anim_box.clone(), guard.card.clone(), vis)
        };
        for (row, show) in row_vis {
            row.set_visible(show);
        }
        let panel_anim = config.animations.resolve_panel(
            "session",
            config.bar.position == BarPosition::Bottom || sess.anchor.is_bottom(),
            sess.anchor.origin_x(),
        );
        crate::ui::apply_anim_overlay_layout(
            &anim_box,
            &card,
            config.bar.position,
            sess.anchor,
            sess.width_px,
            common.edge_margin_px,
            common.gap_from_bar_px,
            panel_anim,
        );
    }

    pub fn open(&self, _bar_height: i32) {
        self.reset_confirm();
        let (window, anim_box, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if inner.is_open {
                return;
            }
            inner.is_open = true;
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                Rc::clone(&inner.on_open_changed),
            )
        };

        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_visible(true);
        on_open_changed(true);
        anim_box.open();
    }

    pub fn close(&self) {
        self.reset_confirm();
        let (window, anim_box, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.is_open {
                return;
            }
            inner.is_open = false;
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                Rc::clone(&inner.on_open_changed),
            )
        };

        window.set_keyboard_mode(KeyboardMode::None);
        on_open_changed(false);
        anim_box.close();
    }

    fn reset_confirm(&self) {
        let rows: Vec<(gtk4::Box, gtk4::Label, &'static str)> = {
            let mut guard = self.inner.borrow_mut();
            guard.pending_confirm = None;
            if let Some(src) = guard.confirm_timer.take() {
                src.remove();
            }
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
            let timeout_ms = {
                let mut guard = self.inner.borrow_mut();
                if let Some(prev) = guard.confirm_timer.take() {
                    prev.remove();
                }
                guard.confirm_timeout_ms
            };
            let weak_self = Rc::downgrade(&self.inner);
            let panel_reset = self.clone();
            let src = glib::timeout_add_local_once(
                std::time::Duration::from_millis(u64::from(timeout_ms)),
                move || {
                    if let Some(rc) = weak_self.upgrade() {
                        if let Ok(mut g) = rc.try_borrow_mut() {
                            g.confirm_timer = None;
                        }
                        panel_reset.reset_confirm();
                    }
                },
            );
            self.inner.borrow_mut().confirm_timer = Some(src);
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

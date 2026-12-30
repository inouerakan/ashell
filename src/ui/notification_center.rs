use std::cell::RefCell;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::AnimBox;
use crate::config::{BarPosition, Config};
use crate::notifications::{Notification, NotificationDaemon};

const CARD_WIDTH: i32 = 380;
const LIST_HEIGHT: i32 = 340;

struct NotifCenterInner {
    window: gtk4::ApplicationWindow,
    anim_box: AnimBox,
    card: gtk4::Box,
    meta_label: gtk4::Label,
    dnd_btn: gtk4::Button,
    list_scroll: gtk4::ScrolledWindow,
    list_box: gtk4::Box,
    daemon: NotificationDaemon,
    show_app_icon: bool,
    show_timestamp: bool,
    close_on_backdrop_click: bool,
    close_on_escape: bool,
    is_open: bool,
    on_open_changed: Rc<dyn Fn(bool)>,
}

/// Top-slide Soft Pastel Bento Notification Center with DND toggle and history list.
#[derive(Clone)]
pub struct NotificationCenterPanel {
    inner: Rc<RefCell<NotifCenterInner>>,
}

impl NotificationCenterPanel {
    pub fn new(
        app: &gtk4::Application,
        daemon: NotificationDaemon,
        on_open_changed: impl Fn(bool) + 'static,
    ) -> Self {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .width_request(CARD_WIDTH)
            .css_classes(["dropdown-card", "notif-panel", "anim-managed"])
            .build();

        let header = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .css_classes(["wifi-header"])
            .build();

        let title_col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();

        let title = gtk4::Label::builder()
            .label("Notifikasi")
            .halign(gtk4::Align::Start)
            .css_classes(["wifi-title"])
            .build();

        let meta_label = gtk4::Label::builder()
            .label("Belum ada notifikasi")
            .halign(gtk4::Align::Start)
            .css_classes(["wifi-meta"])
            .build();

        title_col.append(&title);
        title_col.append(&meta_label);

        let dnd_btn = gtk4::Button::builder()
            .label("DND")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text("Jangan Ganggu (Do Not Disturb)")
            .css_classes(["notif-dnd"])
            .build();

        let clear_btn = gtk4::Button::builder()
            .icon_name("user-trash-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text("Hapus semua notifikasi")
            .css_classes(["icon-btn", "wifi-icon-btn"])
            .build();

        let close_btn = gtk4::Button::builder()
            .icon_name("window-close-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text("Tutup (Esc)")
            .css_classes(["icon-btn", "wifi-icon-btn"])
            .build();

        header.append(&title_col);
        header.append(&dnd_btn);
        header.append(&clear_btn);
        header.append(&close_btn);
        card.append(&header);

        let list_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .css_classes(["notif-list"])
            .build();

        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .min_content_height(LIST_HEIGHT)
            .max_content_height(LIST_HEIGHT)
            .propagate_natural_height(false)
            .css_classes(["wifi-scroll"])
            .child(&list_box)
            .build();
        card.append(&scroll);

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
            .title("ashell-notifications")
            .css_classes(["ashell-notifications-window"])
            .child(&backdrop)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-notifications"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let inner = Rc::new(RefCell::new(NotifCenterInner {
            window: window.clone(),
            anim_box: anim_box.clone(),
            card: card.clone(),
            meta_label,
            dnd_btn: dnd_btn.clone(),
            list_scroll: scroll,
            list_box,
            daemon: daemon.clone(),
            show_app_icon: true,
            show_timestamp: true,
            close_on_backdrop_click: true,
            close_on_escape: true,
            is_open: false,
            on_open_changed: Rc::new(on_open_changed),
        }));

        let panel = Self { inner };

        {
            let d = daemon.clone();
            dnd_btn.connect_clicked(move |_| {
                let next = !d.is_dnd();
                d.set_dnd(next);
            });
        }
        {
            let d = daemon;
            clear_btn.connect_clicked(move |_| {
                d.clear_all();
            });
        }

        let inner_weak = Rc::downgrade(&panel.inner);
        anim_box.set_on_closed(move || {
            let Some(rc) = inner_weak.upgrade() else {
                return;
            };
            let (win, list_box) = {
                let Ok(guard) = rc.try_borrow() else {
                    return;
                };
                if guard.is_open {
                    return;
                }
                (guard.window.clone(), guard.list_box.clone())
            };
            clear_box(&list_box);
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
        let n = &config.panels.notifications;
        let common = &config.panels.common;
        let (anim_box, card, list_scroll) = {
            let mut guard = self.inner.borrow_mut();
            guard.show_app_icon = n.show_app_icon;
            guard.show_timestamp = n.show_timestamp;
            guard.close_on_backdrop_click = common.close_on_backdrop_click;
            guard.close_on_escape = common.close_on_escape;
            (
                guard.anim_box.clone(),
                guard.card.clone(),
                guard.list_scroll.clone(),
            )
        };
        let panel_anim = config.animations.resolve_panel(
            "notifications",
            config.bar.position == BarPosition::Bottom || n.anchor.is_bottom(),
            n.anchor.origin_x(),
        );
        crate::ui::apply_anim_overlay_layout(
            &anim_box,
            &card,
            config.bar.position,
            n.anchor,
            n.width_px,
            common.edge_margin_px,
            common.gap_from_bar_px,
            panel_anim,
        );
        crate::ui::set_fixed_scroll_height(&list_scroll, n.max_list_height_px);
    }

    pub fn open(&self, _bar_height: i32) {
        let (window, anim_box, daemon, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if inner.is_open {
                return;
            }
            inner.is_open = true;
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                inner.daemon.clone(),
                Rc::clone(&inner.on_open_changed),
            )
        };

        daemon.mark_all_read();
        self.refresh();

        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_visible(true);
        on_open_changed(true);
        anim_box.open();
    }

    pub fn close(&self) {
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

    pub fn refresh_if_open(&self) {
        if self.inner.borrow().is_open {
            self.refresh();
        }
    }

    fn refresh(&self) {
        let (meta_label, dnd_btn, list_box, daemon, show_app_icon, show_timestamp) = {
            let guard = self.inner.borrow();
            (
                guard.meta_label.clone(),
                guard.dnd_btn.clone(),
                guard.list_box.clone(),
                guard.daemon.clone(),
                guard.show_app_icon,
                guard.show_timestamp,
            )
        };

        let dnd = daemon.is_dnd();
        if dnd {
            dnd_btn.add_css_class("on");
        } else {
            dnd_btn.remove_css_class("on");
        }

        let items = daemon.history();
        if items.is_empty() {
            meta_label.set_label(if dnd {
                "Jangan Ganggu aktif"
            } else {
                "Belum ada notifikasi"
            });
        } else {
            let suffix = if dnd { " · DND" } else { "" };
            meta_label.set_label(&format!("{} notifikasi{suffix}", items.len()));
        }

        clear_box(&list_box);
        if items.is_empty() {
            let empty = gtk4::Label::builder()
                .label("Kotak notifikasi kosong")
                .css_classes(["wifi-empty"])
                .build();
            list_box.append(&empty);
            return;
        }

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());

        for notif in &items {
            list_box.append(&build_history_row(
                notif,
                now,
                show_app_icon,
                show_timestamp,
                daemon.clone(),
            ));
        }
    }
}

fn build_history_row(
    notif: &Notification,
    now: u64,
    show_app_icon: bool,
    show_timestamp: bool,
    daemon: NotificationDaemon,
) -> gtk4::Box {
    let mut classes = vec!["notif-row"];
    if notif.urgency >= 2 {
        classes.push("critical");
    }

    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(4)
        .css_classes(classes)
        .build();

    let top = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .build();

    let app_lbl = gtk4::Label::builder()
        .label(if notif.app_name.trim().is_empty() {
            "Notifikasi"
        } else {
            &notif.app_name
        })
        .hexpand(true)
        .halign(gtk4::Align::Start)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .css_classes(["toast-app"])
        .build();

    let age_lbl = gtk4::Label::builder()
        .label(format_relative_age(now, notif.timestamp))
        .css_classes(["notif-age"])
        .build();

    let del_btn = gtk4::Button::builder()
        .icon_name("window-close-symbolic")
        .can_focus(false)
        .focus_on_click(false)
        .css_classes(["icon-btn", "toast-close"])
        .build();
    {
        let d = daemon.clone();
        let id = notif.id;
        del_btn.connect_clicked(move |_| d.dismiss(id, 2));
    }

    if show_app_icon {
        let icon_name = if notif.app_icon.trim().is_empty() {
            "preferences-system-notifications-symbolic"
        } else {
            &notif.app_icon
        };
        let icon = gtk4::Image::builder()
            .icon_name(icon_name)
            .pixel_size(14)
            .valign(gtk4::Align::Center)
            .build();
        top.append(&icon);
    }
    top.append(&app_lbl);
    if show_timestamp {
        top.append(&age_lbl);
    }
    top.append(&del_btn);
    row.append(&top);

    if !notif.summary.trim().is_empty() {
        let sum = gtk4::Label::builder()
            .label(&notif.summary)
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .wrap(true)
            .lines(2)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["toast-summary"])
            .build();
        row.append(&sum);
    }

    if !notif.body.trim().is_empty() {
        let body = gtk4::Label::builder()
            .label(&notif.body)
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .wrap(true)
            .lines(3)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["toast-body"])
            .build();
        row.append(&body);
    }

    if !notif.actions.is_empty() {
        let actions_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .css_classes(["toast-actions"])
            .build();
        for (key, label) in notif.actions.iter().take(3) {
            let btn = gtk4::Button::builder()
                .label(label)
                .can_focus(false)
                .focus_on_click(false)
                .css_classes(["toast-action-btn"])
                .build();
            let d = daemon.clone();
            let id = notif.id;
            let k = key.clone();
            btn.connect_clicked(move |_| d.invoke_action(id, k.clone()));
            actions_row.append(&btn);
        }
        row.append(&actions_row);
    }

    row
}

fn format_relative_age(now: u64, ts: u64) -> String {
    let diff = now.saturating_sub(ts);
    if diff < 60 {
        "baru saja".to_owned()
    } else if diff < 3600 {
        format!("{}m", diff / 60)
    } else if diff < 86400 {
        format!("{}j", diff / 3600)
    } else {
        format!("{}h", diff / 86400)
    }
}

fn clear_box(container: &gtk4::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

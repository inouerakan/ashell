use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::{AnimBox, ResolvedPanelAnim};
use crate::config::{Config, ToastPosition};
use crate::notifications::{Notification, NotificationDaemon};

struct ToastEntry {
    id: u32,
    anim_box: AnimBox,
    timer: Option<glib::SourceId>,
    closing: bool,
}

struct ToastHostInner {
    window: gtk4::ApplicationWindow,
    stack_box: gtk4::Box,
    toasts: VecDeque<ToastEntry>,
    daemon: NotificationDaemon,
    toast_anim: ResolvedPanelAnim,
    toast_width: i32,
    default_timeout_ms: u32,
    max_toasts: usize,
}

/// Floating corner toast popups for incoming D-Bus notifications, with per-toast
/// [`AnimBox`] spring entrance/exit and automatic Wayland surface unmap when empty.
#[derive(Clone)]
pub struct NotificationToastHost {
    inner: Rc<RefCell<ToastHostInner>>,
}

impl NotificationToastHost {
    pub fn new(app: &gtk4::Application, daemon: NotificationDaemon) -> Self {
        let stack_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .css_classes(["toast-stack"])
            .build();

        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("ashell-toast")
            .can_focus(false)
            .css_classes(["ashell-toast-window"])
            .child(&stack_box)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-toast"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Right, true);
        window.set_margin(Edge::Top, 10);
        window.set_margin(Edge::Right, 12);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        Self {
            inner: Rc::new(RefCell::new(ToastHostInner {
                window,
                stack_box,
                toasts: VecDeque::new(),
                daemon,
                toast_anim: ResolvedPanelAnim::default(),
                toast_width: 340,
                default_timeout_ms: 5000,
                max_toasts: 3,
            })),
        }
    }

    pub fn apply_config(&self, config: &Config) {
        let (from_right, from_bottom) = match config.notifications.toast_position {
            ToastPosition::TopRight => (true, false),
            ToastPosition::TopLeft => (false, false),
            ToastPosition::BottomRight => (true, true),
            ToastPosition::BottomLeft => (false, true),
        };
        let toast_anim = config.animations.resolve_toast(from_right, from_bottom);

        let (window, existing_boxes) = {
            let mut guard = self.inner.borrow_mut();
            guard.toast_width = config.notifications.toast_width;
            guard.default_timeout_ms = config.notifications.default_timeout_ms;
            guard.max_toasts = config.notifications.max_toasts;
            guard.toast_anim = toast_anim.clone();
            let boxes: Vec<AnimBox> = guard.toasts.iter().map(|t| t.anim_box.clone()).collect();
            (guard.window.clone(), boxes)
        };
        for ab in existing_boxes {
            ab.set_panel_anim(toast_anim.clone());
        }

        let mx = config.notifications.toast_margin_x;
        let my = config.notifications.toast_margin_y;
        match config.notifications.toast_position {
            ToastPosition::TopRight => {
                window.set_anchor(Edge::Top, true);
                window.set_anchor(Edge::Bottom, false);
                window.set_anchor(Edge::Right, true);
                window.set_anchor(Edge::Left, false);
                window.set_margin(Edge::Top, my);
                window.set_margin(Edge::Bottom, 0);
                window.set_margin(Edge::Right, mx);
                window.set_margin(Edge::Left, 0);
            }
            ToastPosition::TopLeft => {
                window.set_anchor(Edge::Top, true);
                window.set_anchor(Edge::Bottom, false);
                window.set_anchor(Edge::Left, true);
                window.set_anchor(Edge::Right, false);
                window.set_margin(Edge::Top, my);
                window.set_margin(Edge::Bottom, 0);
                window.set_margin(Edge::Left, mx);
                window.set_margin(Edge::Right, 0);
            }
            ToastPosition::BottomRight => {
                window.set_anchor(Edge::Bottom, true);
                window.set_anchor(Edge::Top, false);
                window.set_anchor(Edge::Right, true);
                window.set_anchor(Edge::Left, false);
                window.set_margin(Edge::Bottom, my);
                window.set_margin(Edge::Top, 0);
                window.set_margin(Edge::Right, mx);
                window.set_margin(Edge::Left, 0);
            }
            ToastPosition::BottomLeft => {
                window.set_anchor(Edge::Bottom, true);
                window.set_anchor(Edge::Top, false);
                window.set_anchor(Edge::Left, true);
                window.set_anchor(Edge::Right, false);
                window.set_margin(Edge::Bottom, my);
                window.set_margin(Edge::Top, 0);
                window.set_margin(Edge::Left, mx);
                window.set_margin(Edge::Right, 0);
            }
        }
    }

    pub fn push(&self, notif: &Notification) {
        self.remove_toast_immediate(notif.id);

        let (window, stack_box, daemon, width, default_ms, max_toasts, toast_anim) = {
            let guard = self.inner.borrow();
            (
                guard.window.clone(),
                guard.stack_box.clone(),
                guard.daemon.clone(),
                guard.toast_width,
                guard.default_timeout_ms,
                guard.max_toasts,
                guard.toast_anim.clone(),
            )
        };

        let card = build_toast_card(notif, width, self.clone(), daemon);
        let anim_box = AnimBox::new();
        anim_box.set_panel_anim(toast_anim);
        anim_box.set_child(Some(&card));

        {
            let host_done = self.clone();
            let toast_id = notif.id;
            let anim_ref = anim_box.clone();
            anim_box.set_on_closed(move || {
                host_done.finalize_closed_toast(toast_id, &anim_ref);
            });
        }

        stack_box.prepend(&anim_box);

        let timeout_ms = if notif.urgency >= 2 {
            0
        } else if notif.expire_timeout_ms > 0 {
            notif.expire_timeout_ms as u32
        } else {
            default_ms
        };

        let timer = if timeout_ms > 0 {
            let host = self.clone();
            let id = notif.id;
            Some(glib::timeout_add_local_once(
                Duration::from_millis(u64::from(timeout_ms)),
                move || {
                    host.on_toast_timeout(id);
                },
            ))
        } else {
            None
        };

        let evicted = {
            let mut guard = self.inner.borrow_mut();
            guard.toasts.push_front(ToastEntry {
                id: notif.id,
                anim_box: anim_box.clone(),
                timer,
                closing: false,
            });
            let mut drop_list = Vec::new();
            while guard.toasts.len() > max_toasts {
                if let Some(old) = guard.toasts.pop_back() {
                    drop_list.push(old);
                }
            }
            drop_list
        };

        for mut old in evicted {
            if let Some(t) = old.timer.take() {
                t.remove();
            }
            stack_box.remove(&old.anim_box);
        }

        window.set_visible(true);
        anim_box.open();
    }

    /// Called when a toast's one-shot expiration timer fires (GLib has already removed the source).
    fn on_toast_timeout(&self, id: u32) {
        let to_close = {
            let mut guard = self.inner.borrow_mut();
            if let Some(entry) = guard.toasts.iter_mut().find(|t| t.id == id && !t.closing) {
                entry.timer = None;
                entry.closing = true;
                Some(entry.anim_box.clone())
            } else {
                None
            }
        };

        if let Some(anim) = to_close {
            anim.close();
        }
    }

    /// Animates the toast out smoothly before detaching it from the stack.
    pub fn remove_toast(&self, id: u32) {
        let to_close = {
            let mut guard = self.inner.borrow_mut();
            if let Some(entry) = guard.toasts.iter_mut().find(|t| t.id == id && !t.closing) {
                entry.closing = true;
                if let Some(timer) = entry.timer.take() {
                    timer.remove();
                }
                Some(entry.anim_box.clone())
            } else {
                None
            }
        };

        if let Some(anim) = to_close {
            anim.close();
        }
    }

    fn remove_toast_immediate(&self, id: u32) {
        let (window, stack_box, removed, now_empty) = {
            let mut guard = self.inner.borrow_mut();
            let pos = guard.toasts.iter().position(|t| t.id == id);
            let removed = pos.and_then(|idx| guard.toasts.remove(idx));
            (
                guard.window.clone(),
                guard.stack_box.clone(),
                removed,
                guard.toasts.is_empty(),
            )
        };

        if let Some(mut entry) = removed {
            if let Some(timer) = entry.timer.take() {
                timer.remove();
            }
            stack_box.remove(&entry.anim_box);
        }
        if now_empty {
            window.set_visible(false);
        }
    }

    fn finalize_closed_toast(&self, id: u32, anim_box: &AnimBox) {
        let (window, stack_box, removed, now_empty) = {
            let mut guard = self.inner.borrow_mut();
            let pos = guard
                .toasts
                .iter()
                .position(|t| t.id == id && t.anim_box == *anim_box);
            let removed = pos.and_then(|idx| guard.toasts.remove(idx));
            (
                guard.window.clone(),
                guard.stack_box.clone(),
                removed,
                guard.toasts.is_empty(),
            )
        };

        if let Some(mut entry) = removed {
            if let Some(timer) = entry.timer.take() {
                timer.remove();
            }
            stack_box.remove(&entry.anim_box);
        }
        if now_empty {
            window.set_visible(false);
        }
    }
}

fn build_toast_card(
    notif: &Notification,
    width: i32,
    host: NotificationToastHost,
    daemon: NotificationDaemon,
) -> gtk4::Box {
    let mut classes = vec!["toast-card"];
    if notif.urgency >= 2 {
        classes.push("critical");
    }

    let card = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(6)
        .width_request(width)
        .css_classes(classes)
        .build();

    let header = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();

    let icon_name = if notif.app_icon.trim().is_empty() {
        "preferences-system-notifications-symbolic"
    } else {
        &notif.app_icon
    };
    let icon = gtk4::Image::builder()
        .icon_name(icon_name)
        .pixel_size(16)
        .valign(gtk4::Align::Center)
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

    let close_btn = gtk4::Button::builder()
        .icon_name("window-close-symbolic")
        .can_focus(false)
        .focus_on_click(false)
        .valign(gtk4::Align::Center)
        .css_classes(["icon-btn", "toast-close"])
        .build();
    {
        let h = host.clone();
        let d = daemon.clone();
        let id = notif.id;
        close_btn.connect_clicked(move |_| {
            h.remove_toast(id);
            d.dismiss(id, 2);
        });
    }

    header.append(&icon);
    header.append(&app_lbl);
    header.append(&close_btn);
    card.append(&header);

    if !notif.summary.trim().is_empty() {
        let sum_lbl = gtk4::Label::builder()
            .label(&notif.summary)
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .wrap(true)
            .lines(2)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["toast-summary"])
            .build();
        card.append(&sum_lbl);
    }

    if !notif.body.trim().is_empty() {
        let body_lbl = gtk4::Label::builder()
            .label(&notif.body)
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .wrap(true)
            .lines(3)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["toast-body"])
            .build();
        card.append(&body_lbl);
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
            let h = host.clone();
            let d = daemon.clone();
            let id = notif.id;
            let action_key = key.clone();
            btn.connect_clicked(move |_| {
                h.remove_toast(id);
                d.invoke_action(id, action_key.clone());
            });
            actions_row.append(&btn);
        }
        card.append(&actions_row);
    }

    card
}

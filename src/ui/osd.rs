use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::config::{BarPosition, Config};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsdKind {
    Volume,
    Mic,
    Brightness,
}

struct OsdInner {
    window: gtk4::ApplicationWindow,
    revealer: gtk4::Revealer,
    pill: gtk4::Box,
    icon: gtk4::Image,
    label: gtk4::Label,
    bar: gtk4::ProgressBar,
    pct_label: gtk4::Label,
    hide_source: Option<glib::SourceId>,
    enabled: bool,
    timeout_ms: u32,
    is_shown: bool,
}

/// Click-through floating OSD pill for volume, microphone, and brightness changes.
#[derive(Clone)]
pub struct OsdWindow {
    inner: Rc<RefCell<OsdInner>>,
}

impl OsdWindow {
    pub fn new(app: &gtk4::Application) -> Self {
        let icon = gtk4::Image::builder()
            .icon_name("audio-volume-high-symbolic")
            .pixel_size(18)
            .width_request(30)
            .height_request(30)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();

        let icon_chip = gtk4::Box::builder()
            .width_request(30)
            .height_request(30)
            .hexpand(false)
            .vexpand(false)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .css_classes(["osd-icon-chip"])
            .build();
        icon_chip.append(&icon);

        let label = gtk4::Label::builder()
            .label("Volume")
            .halign(gtk4::Align::Start)
            .css_classes(["osd-title"])
            .build();

        let pct_label = gtk4::Label::builder()
            .label("50%")
            .halign(gtk4::Align::End)
            .css_classes(["osd-value"])
            .build();

        let top_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .hexpand(true)
            .build();
        label.set_hexpand(true);
        top_row.append(&label);
        top_row.append(&pct_label);

        let bar = gtk4::ProgressBar::builder()
            .fraction(0.5)
            .hexpand(true)
            .css_classes(["osd-bar"])
            .build();

        let col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(5)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        col.append(&top_row);
        col.append(&bar);

        let pill = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(12)
            .width_request(248)
            .can_target(false)
            .css_classes(["osd-pill"])
            .build();
        pill.append(&icon_chip);
        pill.append(&col);

        let revealer = gtk4::Revealer::builder()
            .transition_type(gtk4::RevealerTransitionType::Crossfade)
            .transition_duration(140)
            .reveal_child(false)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::End)
            .can_target(false)
            .child(&pill)
            .build();

        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("ashell-osd")
            .can_focus(false)
            .can_target(false)
            .css_classes(["ashell-osd-window"])
            .child(&revealer)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-osd"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Top, false);
        window.set_margin(Edge::Bottom, 36);
        window.set_margin(Edge::Top, 0);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let inner = Rc::new(RefCell::new(OsdInner {
            window: window.clone(),
            revealer: revealer.clone(),
            pill,
            icon,
            label,
            bar,
            pct_label,
            hide_source: None,
            enabled: true,
            timeout_ms: 1500,
            is_shown: false,
        }));

        let inner_weak = Rc::downgrade(&inner);
        revealer.connect_child_revealed_notify(move |rev| {
            let Some(rc) = inner_weak.upgrade() else {
                return;
            };
            let win = {
                let Ok(guard) = rc.try_borrow() else {
                    return;
                };
                if rev.is_child_revealed() || guard.is_shown {
                    return;
                }
                guard.window.clone()
            };
            win.set_visible(false);
        });

        Self { inner }
    }

    pub fn apply_config(&self, config: &Config) {
        let (window, revealer, pill) = {
            let mut guard = self.inner.borrow_mut();
            guard.enabled = config.osd.enabled;
            guard.timeout_ms = config.osd.timeout_ms;
            (
                guard.window.clone(),
                guard.revealer.clone(),
                guard.pill.clone(),
            )
        };
        pill.set_width_request(config.osd.width);
        revealer.set_transition_duration(if config.animations.enabled { 140 } else { 0 });
        match config.osd.position {
            BarPosition::Top => {
                window.set_anchor(Edge::Top, true);
                window.set_anchor(Edge::Bottom, false);
                window.set_margin(Edge::Top, config.osd.margin);
                window.set_margin(Edge::Bottom, 0);
                revealer.set_valign(gtk4::Align::Start);
            }
            BarPosition::Bottom => {
                window.set_anchor(Edge::Top, false);
                window.set_anchor(Edge::Bottom, true);
                window.set_margin(Edge::Top, 0);
                window.set_margin(Edge::Bottom, config.osd.margin);
                revealer.set_valign(gtk4::Align::End);
            }
        }
        if !config.osd.enabled {
            window.set_visible(false);
        }
    }

    pub fn show(&self, kind: OsdKind, percent: u8, muted: bool) {
        if !self.inner.borrow().enabled {
            return;
        }
        let pct = percent.min(100);
        let (icon_name, title_text, value_text, fraction, accent_class) = match kind {
            OsdKind::Volume => {
                let icon = if muted || pct == 0 {
                    "audio-volume-muted-symbolic"
                } else if pct < 34 {
                    "audio-volume-low-symbolic"
                } else if pct < 67 {
                    "audio-volume-medium-symbolic"
                } else {
                    "audio-volume-high-symbolic"
                };
                let val = if muted {
                    "Bisu".to_owned()
                } else {
                    format!("{pct}%")
                };
                let frac = if muted { 0.0 } else { f64::from(pct) / 100.0 };
                let cls = if muted { "muted" } else { "volume" };
                (icon, "Volume", val, frac, cls)
            }
            OsdKind::Mic => {
                let icon = if muted {
                    "microphone-sensitivity-muted-symbolic"
                } else {
                    "audio-input-microphone-symbolic"
                };
                let val = if muted {
                    "Bisu".to_owned()
                } else {
                    format!("{pct}%")
                };
                let frac = if muted { 0.0 } else { f64::from(pct) / 100.0 };
                let cls = if muted { "muted" } else { "mic" };
                (icon, "Mikrofon", val, frac, cls)
            }
            OsdKind::Brightness => (
                "display-brightness-symbolic",
                "Kecerahan",
                format!("{pct}%"),
                f64::from(pct) / 100.0,
                "brightness",
            ),
        };

        let (window, revealer, pill, icon, label, bar, pct_label, timeout_ms) = {
            let mut guard = self.inner.borrow_mut();
            if let Some(src) = guard.hide_source.take() {
                src.remove();
            }
            guard.is_shown = true;
            (
                guard.window.clone(),
                guard.revealer.clone(),
                guard.pill.clone(),
                guard.icon.clone(),
                guard.label.clone(),
                guard.bar.clone(),
                guard.pct_label.clone(),
                guard.timeout_ms,
            )
        };

        icon.set_icon_name(Some(icon_name));
        label.set_label(title_text);
        pct_label.set_label(&value_text);
        bar.set_fraction(fraction);
        for c in ["volume", "mic", "brightness", "muted"] {
            pill.remove_css_class(c);
        }
        pill.add_css_class(accent_class);

        window.set_visible(true);
        revealer.set_reveal_child(true);

        let inner_weak = Rc::downgrade(&self.inner);
        let src = glib::timeout_add_local_once(Duration::from_millis(u64::from(timeout_ms)), move || {
            let Some(rc) = inner_weak.upgrade() else {
                return;
            };
            let (rev, win, was_revealed) = {
                let Ok(mut guard) = rc.try_borrow_mut() else {
                    return;
                };
                guard.hide_source = None;
                guard.is_shown = false;
                let was_rev = guard.revealer.is_child_revealed();
                (guard.revealer.clone(), guard.window.clone(), was_rev)
            };
            rev.set_reveal_child(false);
            if !was_revealed {
                win.set_visible(false);
            }
        });
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.hide_source = Some(src);
        }
    }
}

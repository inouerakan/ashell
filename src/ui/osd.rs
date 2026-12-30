use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::AnimBox;
use crate::config::{Config, PanelAnchor};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsdKind {
    Volume,
    Mic,
    Brightness,
}

struct OsdInner {
    window: gtk4::ApplicationWindow,
    anim_box: AnimBox,
    pill: gtk4::Box,
    icon: gtk4::Image,
    label: gtk4::Label,
    bar: gtk4::ProgressBar,
    pct_label: gtk4::Label,
    hide_source: Option<glib::SourceId>,
    enabled: bool,
    suppressed: bool,
    timeout_ms: u32,
    is_shown: bool,
}

/// Click-through floating OSD pill for volume, microphone, and brightness changes,
/// animated via [`AnimBox`] with snappy spring physics and zero idle CPU.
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

        let anim_box = AnimBox::new();
        anim_box.set_halign(gtk4::Align::Center);
        anim_box.set_valign(gtk4::Align::End);
        anim_box.set_can_target(false);
        anim_box.set_child(Some(&pill));

        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("ashell-osd")
            .can_focus(false)
            .can_target(false)
            .css_classes(["ashell-osd-window"])
            .child(&anim_box)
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
            anim_box: anim_box.clone(),
            pill,
            icon,
            label,
            bar,
            pct_label,
            hide_source: None,
            enabled: true,
            suppressed: false,
            timeout_ms: 1500,
            is_shown: false,
        }));

        let inner_weak = Rc::downgrade(&inner);
        anim_box.set_on_closed(move || {
            let Some(rc) = inner_weak.upgrade() else {
                return;
            };
            let win = {
                let Ok(guard) = rc.try_borrow() else {
                    return;
                };
                if guard.is_shown {
                    return;
                }
                guard.window.clone()
            };
            win.set_visible(false);
        });

        Self { inner }
    }

    pub fn set_suppressed(&self, suppressed: bool) {
        let win = {
            let mut guard = self.inner.borrow_mut();
            guard.suppressed = suppressed;
            if suppressed {
                guard.is_shown = false;
                if let Some(src) = guard.hide_source.take() {
                    src.remove();
                }
            }
            suppressed.then(|| guard.window.clone())
        };
        if let Some(w) = win {
            w.set_visible(false);
        }
    }

    pub fn apply_config(&self, config: &Config) {
        let osd = &config.panels.osd;
        let (window, anim_box, pill, pct_label) = {
            let mut guard = self.inner.borrow_mut();
            guard.enabled = osd.enabled;
            guard.timeout_ms = osd.timeout_ms;
            (
                guard.window.clone(),
                guard.anim_box.clone(),
                guard.pill.clone(),
                guard.pct_label.clone(),
            )
        };
        pill.set_width_request(osd.width_px);
        pill.set_height_request(osd.height_px);
        pct_label.set_visible(osd.show_percentage);
        let at_bottom = osd.anchor.is_bottom();
        anim_box.set_panel_anim(config.animations.resolve_osd(at_bottom));

        window.set_anchor(Edge::Top, false);
        window.set_anchor(Edge::Bottom, false);
        window.set_anchor(Edge::Left, false);
        window.set_anchor(Edge::Right, false);
        window.set_margin(Edge::Top, 0);
        window.set_margin(Edge::Bottom, 0);
        window.set_margin(Edge::Left, 0);
        window.set_margin(Edge::Right, 0);

        match osd.anchor {
            PanelAnchor::TopLeft => {
                window.set_anchor(Edge::Top, true);
                window.set_anchor(Edge::Left, true);
                window.set_margin(Edge::Top, osd.margin_px);
                window.set_margin(Edge::Left, osd.margin_px);
            }
            PanelAnchor::TopCenter => {
                window.set_anchor(Edge::Top, true);
                window.set_margin(Edge::Top, osd.margin_px);
            }
            PanelAnchor::TopRight => {
                window.set_anchor(Edge::Top, true);
                window.set_anchor(Edge::Right, true);
                window.set_margin(Edge::Top, osd.margin_px);
                window.set_margin(Edge::Right, osd.margin_px);
            }
            PanelAnchor::BottomLeft => {
                window.set_anchor(Edge::Bottom, true);
                window.set_anchor(Edge::Left, true);
                window.set_margin(Edge::Bottom, osd.margin_px);
                window.set_margin(Edge::Left, osd.margin_px);
            }
            PanelAnchor::BottomCenter => {
                window.set_anchor(Edge::Bottom, true);
                window.set_margin(Edge::Bottom, osd.margin_px);
            }
            PanelAnchor::BottomRight => {
                window.set_anchor(Edge::Bottom, true);
                window.set_anchor(Edge::Right, true);
                window.set_margin(Edge::Bottom, osd.margin_px);
                window.set_margin(Edge::Right, osd.margin_px);
            }
            PanelAnchor::LeftTop => {
                window.set_anchor(Edge::Left, true);
                window.set_anchor(Edge::Top, true);
                window.set_margin(Edge::Left, osd.margin_px);
                window.set_margin(Edge::Top, osd.margin_px);
            }
            PanelAnchor::LeftCenter => {
                window.set_anchor(Edge::Left, true);
                window.set_margin(Edge::Left, osd.margin_px);
            }
            PanelAnchor::LeftBottom => {
                window.set_anchor(Edge::Left, true);
                window.set_anchor(Edge::Bottom, true);
                window.set_margin(Edge::Left, osd.margin_px);
                window.set_margin(Edge::Bottom, osd.margin_px);
            }
            PanelAnchor::RightTop => {
                window.set_anchor(Edge::Right, true);
                window.set_anchor(Edge::Top, true);
                window.set_margin(Edge::Right, osd.margin_px);
                window.set_margin(Edge::Top, osd.margin_px);
            }
            PanelAnchor::RightCenter => {
                window.set_anchor(Edge::Right, true);
                window.set_margin(Edge::Right, osd.margin_px);
            }
            PanelAnchor::RightBottom => {
                window.set_anchor(Edge::Right, true);
                window.set_anchor(Edge::Bottom, true);
                window.set_margin(Edge::Right, osd.margin_px);
                window.set_margin(Edge::Bottom, osd.margin_px);
            }
            PanelAnchor::Center => {}
        }
        anim_box.set_valign(osd.anchor.valign());
        anim_box.set_halign(osd.anchor.halign());
        if !osd.enabled {
            window.set_visible(false);
        }
    }

    pub fn show(&self, kind: OsdKind, percent: u8, muted: bool) {
        {
            let guard = self.inner.borrow();
            if !guard.enabled || guard.suppressed {
                return;
            }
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

        let (window, anim_box, pill, icon, label, bar, pct_label, timeout_ms) = {
            let mut guard = self.inner.borrow_mut();
            if let Some(src) = guard.hide_source.take() {
                src.remove();
            }
            guard.is_shown = true;
            (
                guard.window.clone(),
                guard.anim_box.clone(),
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
        anim_box.open();

        let inner_weak = Rc::downgrade(&self.inner);
        let src =
            glib::timeout_add_local_once(Duration::from_millis(u64::from(timeout_ms)), move || {
                let Some(rc) = inner_weak.upgrade() else {
                    return;
                };
                let anim = {
                    let Ok(mut guard) = rc.try_borrow_mut() else {
                        return;
                    };
                    guard.hide_source = None;
                    guard.is_shown = false;
                    guard.anim_box.clone()
                };
                anim.close();
            });
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.hide_source = Some(src);
        }
    }
}

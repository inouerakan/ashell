use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::niri::{ScreenshotMode, take_screenshot};

const REVEAL_DURATION_MS: u32 = 220;
const CAPTURE_DELAY_MS: u64 = 260;
const CARD_WIDTH: i32 = 320;

struct ScreenshotPanelInner {
    window: gtk4::ApplicationWindow,
    revealer: gtk4::Revealer,
    card: gtk4::Box,
    capture_delay_ms: u64,
    is_open: bool,
    on_open_changed: Rc<dyn Fn(bool)>,
}

#[derive(Clone)]
pub struct ScreenshotPanel {
    inner: Rc<RefCell<ScreenshotPanelInner>>,
}

impl ScreenshotPanel {
    pub fn new(app: &gtk4::Application, on_open_changed: impl Fn(bool) + 'static) -> Self {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .width_request(CARD_WIDTH)
            .css_classes(["dropdown-card", "screenshot-panel"])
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
            .label("Screenshot")
            .halign(gtk4::Align::Start)
            .css_classes(["screenshot-title"])
            .build();

        let meta = gtk4::Label::builder()
            .label("Salin ke clipboard & simpan ke disk")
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
            .title("ashell-screenshot")
            .css_classes(["ashell-screenshot-window"])
            .child(&backdrop)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-screenshot"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let inner = Rc::new(RefCell::new(ScreenshotPanelInner {
            window: window.clone(),
            revealer: revealer.clone(),
            card: card.clone(),
            capture_delay_ms: CAPTURE_DELAY_MS,
            is_open: false,
            on_open_changed: Rc::new(on_open_changed),
        }));

        let panel = Self { inner };

        let specs = [
            (
                "Area Pilihan",
                "Pilih area, jendela, atau layar",
                "selection-mode-symbolic",
                "area",
                ScreenshotMode::Area,
            ),
            (
                "Window Aktif",
                "Tangkap jendela yang sedang fokus",
                "focus-windows-symbolic",
                "window",
                ScreenshotMode::Window,
            ),
            (
                "Full Screen",
                "Tangkap seluruh layar aktif",
                "video-display-symbolic",
                "screen",
                ScreenshotMode::Screen,
            ),
        ];

        for (label, desc, icon_name, accent_class, mode) in specs {
            let row = build_option(label, desc, icon_name, accent_class);
            let panel_clone = panel.clone();
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                let delay = panel_clone.inner.borrow().capture_delay_ms;
                panel_clone.close();
                // Wait for the overlay exit animation to hide the dropdown before capturing.
                glib::timeout_add_local_once(Duration::from_millis(delay), move || {
                    take_screenshot(mode);
                });
            });
            row.add_controller(click);
            options.append(&row);
        }
        card.append(&options);

        let inner_weak = Rc::downgrade(&panel.inner);
        revealer.connect_child_revealed_notify(move |rev| {
            let Some(inner) = inner_weak.upgrade() else {
                return;
            };
            let window = {
                let Ok(guard) = inner.try_borrow() else {
                    return;
                };
                if rev.is_child_revealed() || guard.is_open {
                    return;
                }
                guard.window.clone()
            };
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_visible(false);
        });

        let panel_for_close = panel.clone();
        close_btn.connect_clicked(move |_| {
            panel_for_close.close();
        });

        let click_outside = gtk4::GestureClick::new();
        let panel_for_backdrop = panel.clone();
        let card_ref = card.clone();
        let backdrop_ref = backdrop.clone();
        click_outside.connect_pressed(move |_, _, x, y| {
            let inside_card = card_ref
                .compute_bounds(&backdrop_ref)
                .is_some_and(|bounds| bounds.contains_point(&graphene::Point::new(x as f32, y as f32)));
            if !inside_card {
                panel_for_backdrop.close();
            }
        });
        backdrop.add_controller(click_outside);

        let key_ctrl = gtk4::EventControllerKey::new();
        let panel_for_key = panel.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                panel_for_key.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(key_ctrl);

        panel
    }

    pub fn apply_config(&self, config: &crate::config::Config) {
        let (revealer, card) = {
            let mut guard = self.inner.borrow_mut();
            guard.capture_delay_ms = config.screenshot.capture_delay_ms;
            (guard.revealer.clone(), guard.card.clone())
        };
        crate::ui::apply_overlay_layout(
            &revealer,
            &card,
            config.bar.position,
            config.screenshot.panel_width,
            config.animations.effective_reveal_ms(),
        );
    }

    pub fn open(&self, _bar_height: i32) {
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

        // Exclusive zone = 0 already positions this overlay flush beneath the top bar.
        revealer.set_margin_top(0);
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_visible(true);
        on_open_changed(true);

        let inner_weak = Rc::downgrade(&self.inner);
        glib::idle_add_local_once(move || {
            let Some(inner) = inner_weak.upgrade() else {
                return;
            };
            if inner.borrow().is_open {
                card.add_css_class("open");
                revealer.set_reveal_child(true);
            }
        });
    }

    pub fn close(&self) {
        let (window, revealer, card, on_open_changed, was_revealed) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.is_open {
                return;
            }
            inner.is_open = false;
            let was_revealed = inner.revealer.is_child_revealed();
            (
                inner.window.clone(),
                inner.revealer.clone(),
                inner.card.clone(),
                Rc::clone(&inner.on_open_changed),
                was_revealed,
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
}

fn build_option(label: &str, desc: &str, icon_name: &str, accent_class: &str) -> gtk4::Box {
    let icon_chip = gtk4::Box::builder()
        .width_request(36)
        .height_request(36)
        .hexpand(false)
        .vexpand(false)
        .valign(gtk4::Align::Center)
        .halign(gtk4::Align::Center)
        .css_classes(["screenshot-icon-chip", accent_class])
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
        .css_classes(["screenshot-option"])
        .build();
    row.set_cursor_from_name(Some("pointer"));
    row.append(&icon_chip);
    row.append(&text_col);
    row
}

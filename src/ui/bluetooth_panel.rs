use std::cell::RefCell;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::AnimBox;
use crate::bluetooth::{BluetoothController, BluetoothDevice, BluetoothState};
use crate::config::{BarPosition, Config};

const CARD_WIDTH: i32 = 360;
const LIST_HEIGHT: i32 = 256;
const DEFERRED_CLEAR_SECS: u32 = 3;

struct BluetoothPanelInner {
    window: gtk4::ApplicationWindow,
    anim_box: AnimBox,
    card: gtk4::Box,
    meta_label: gtk4::Label,
    toggle_btn: gtk4::Button,
    error_label: gtk4::Label,
    hero_box: gtk4::Box,
    hero_title: gtk4::Label,
    hero_sub: gtk4::Label,
    hero_disconnect_btn: gtk4::Button,
    list_scroll: gtk4::ScrolledWindow,
    list_box: gtk4::Box,
    controller: BluetoothController,
    state: BluetoothState,
    rendered_state: Option<BluetoothState>,
    auto_discover_on_open: bool,
    show_battery_badge: bool,
    hide_unnamed_devices: bool,
    close_on_backdrop_click: bool,
    close_on_escape: bool,
    cleanup_source: Option<glib::SourceId>,
    is_open: bool,
    on_open_changed: Rc<dyn Fn(bool)>,
}

/// Top-slide Soft Pastel Bento Bluetooth panel.
/// Starts BlueZ discovery only while open and clears list widgets when closed.
#[derive(Clone)]
pub struct BluetoothPanel {
    inner: Rc<RefCell<BluetoothPanelInner>>,
}

impl BluetoothPanel {
    pub fn new(
        app: &gtk4::Application,
        controller: BluetoothController,
        on_open_changed: impl Fn(bool) + 'static,
    ) -> Self {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .width_request(CARD_WIDTH)
            .css_classes(["dropdown-card", "bluetooth-panel", "anim-managed"])
            .build();

        // Header
        let header = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["wifi-header"])
            .build();

        let title_col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();

        let title = gtk4::Label::builder()
            .label("Bluetooth")
            .halign(gtk4::Align::Start)
            .css_classes(["wifi-title"])
            .build();

        let meta_label = gtk4::Label::builder()
            .label("Memeriksa adaptor...")
            .halign(gtk4::Align::Start)
            .css_classes(["wifi-meta"])
            .build();

        title_col.append(&title);
        title_col.append(&meta_label);

        let toggle_btn = gtk4::Button::builder()
            .label("OFF")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .css_classes(["wifi-toggle", "off"])
            .build();

        let scan_btn = gtk4::Button::builder()
            .icon_name("view-refresh-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text("Pindai perangkat")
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
        header.append(&toggle_btn);
        header.append(&scan_btn);
        header.append(&close_btn);
        card.append(&header);

        let error_label = gtk4::Label::builder()
            .visible(false)
            .wrap(true)
            .xalign(0.0)
            .css_classes(["wifi-error"])
            .build();
        card.append(&error_label);

        // Hero card
        let hero_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(10)
            .css_classes(["wifi-hero", "bt-hero"])
            .build();

        let hero_chip = gtk4::Box::builder()
            .width_request(36)
            .height_request(36)
            .hexpand(false)
            .vexpand(false)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .css_classes(["wifi-hero-icon-chip"])
            .build();
        let hero_icon = gtk4::Image::builder()
            .icon_name("bluetooth-symbolic")
            .pixel_size(16)
            .width_request(36)
            .height_request(36)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();
        hero_chip.append(&hero_icon);

        let hero_text = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        let hero_title = gtk4::Label::builder()
            .label("Tidak terhubung")
            .halign(gtk4::Align::Start)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["wifi-hero-ssid"])
            .build();
        let hero_sub = gtk4::Label::builder()
            .label("Pilih perangkat di bawah")
            .halign(gtk4::Align::Start)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["wifi-hero-sub"])
            .build();
        hero_text.append(&hero_title);
        hero_text.append(&hero_sub);

        let hero_disconnect_btn = gtk4::Button::builder()
            .label("Putus")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .visible(false)
            .css_classes(["wifi-disconnect-btn"])
            .build();

        hero_box.append(&hero_chip);
        hero_box.append(&hero_text);
        hero_box.append(&hero_disconnect_btn);
        card.append(&hero_box);

        // Device list scroll
        let list_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(6)
            .css_classes(["wifi-list"])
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
            .title("ashell-bluetooth")
            .css_classes(["ashell-bluetooth-window"])
            .child(&backdrop)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-bluetooth"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let initial_state = controller.state();
        let inner = Rc::new(RefCell::new(BluetoothPanelInner {
            window: window.clone(),
            anim_box: anim_box.clone(),
            card: card.clone(),
            meta_label,
            toggle_btn: toggle_btn.clone(),
            error_label,
            hero_box,
            hero_title,
            hero_sub,
            hero_disconnect_btn: hero_disconnect_btn.clone(),
            list_scroll: scroll,
            list_box,
            controller,
            state: initial_state,
            rendered_state: None,
            auto_discover_on_open: true,
            show_battery_badge: true,
            hide_unnamed_devices: true,
            close_on_backdrop_click: true,
            close_on_escape: true,
            cleanup_source: None,
            is_open: false,
            on_open_changed: Rc::new(on_open_changed),
        }));

        let panel = Self { inner };

        {
            let p = panel.clone();
            toggle_btn.connect_clicked(move |_| {
                let (ctrl, target) = {
                    let guard = p.inner.borrow();
                    (guard.controller.clone(), !guard.state.powered)
                };
                ctrl.set_powered(target);
            });
        }

        {
            let p = panel.clone();
            scan_btn.connect_clicked(move |_| {
                let ctrl = p.inner.borrow().controller.clone();
                ctrl.set_discovery(true);
                ctrl.refresh();
            });
        }

        {
            let p = panel.clone();
            hero_disconnect_btn.connect_clicked(move |_| {
                let (ctrl, path) = {
                    let guard = p.inner.borrow();
                    let connected_path = guard
                        .state
                        .devices
                        .iter()
                        .find(|d| d.connected)
                        .map(|d| d.path.clone());
                    (guard.controller.clone(), connected_path)
                };
                if let Some(path) = path {
                    ctrl.disconnect_device(path);
                }
            });
        }

        let inner_weak = Rc::downgrade(&panel.inner);
        anim_box.set_on_closed(move || {
            let Some(rc) = inner_weak.upgrade() else {
                return;
            };
            let win = {
                let Ok(mut guard) = rc.try_borrow_mut() else {
                    return;
                };
                if guard.is_open {
                    return;
                }
                if let Some(prev) = guard.cleanup_source.take() {
                    prev.remove();
                }
                let weak_clear = Rc::downgrade(&rc);
                let src = glib::timeout_add_seconds_local_once(DEFERRED_CLEAR_SECS, move || {
                    if let Some(inner_rc) = weak_clear.upgrade() {
                        let list_box = {
                            let Ok(mut g) = inner_rc.try_borrow_mut() else {
                                return;
                            };
                            g.cleanup_source = None;
                            if g.is_open {
                                return;
                            }
                            g.rendered_state = None;
                            g.list_box.clone()
                        };
                        clear_box(&list_box);
                    }
                });
                guard.cleanup_source = Some(src);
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
        let bt = &config.panels.bluetooth;
        let common = &config.panels.common;
        let (anim_box, card, list_scroll) = {
            let mut guard = self.inner.borrow_mut();
            guard.auto_discover_on_open = bt.auto_discovery_on_open;
            guard.show_battery_badge = bt.show_battery_badge;
            guard.hide_unnamed_devices = bt.hide_unnamed_devices;
            guard.close_on_backdrop_click = common.close_on_backdrop_click;
            guard.close_on_escape = common.close_on_escape;
            guard.rendered_state = None;
            (
                guard.anim_box.clone(),
                guard.card.clone(),
                guard.list_scroll.clone(),
            )
        };
        let panel_anim = config.animations.resolve_panel(
            "bluetooth",
            config.bar.position == BarPosition::Bottom || bt.anchor.is_bottom(),
            bt.anchor.origin_x(),
        );
        crate::ui::apply_anim_overlay_layout(
            &anim_box,
            &card,
            config.bar.position,
            bt.anchor,
            bt.width_px,
            common.edge_margin_px,
            common.gap_from_bar_px,
            panel_anim,
        );
        crate::ui::set_fixed_scroll_height(&list_scroll, bt.max_list_height_px);
    }

    pub fn open(&self, _bar_height: i32) {
        let (window, anim_box, on_open_changed, ctrl, err_lbl, auto_disc) = {
            let mut inner = self.inner.borrow_mut();
            if inner.is_open {
                return;
            }
            inner.is_open = true;
            if let Some(src) = inner.cleanup_source.take() {
                src.remove();
            }
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                Rc::clone(&inner.on_open_changed),
                inner.controller.clone(),
                inner.error_label.clone(),
                inner.auto_discover_on_open,
            )
        };

        err_lbl.set_visible(false);
        self.render();
        ctrl.refresh();
        if auto_disc {
            ctrl.set_discovery(true);
        }

        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_visible(true);
        on_open_changed(true);
        anim_box.open();
    }

    pub fn close(&self) {
        let (window, anim_box, on_open_changed, ctrl) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.is_open {
                return;
            }
            inner.is_open = false;
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                Rc::clone(&inner.on_open_changed),
                inner.controller.clone(),
            )
        };

        ctrl.set_discovery(false);
        window.set_keyboard_mode(KeyboardMode::None);
        on_open_changed(false);
        anim_box.close();
    }

    pub fn update_state(&self, state: &BluetoothState) {
        let is_open = {
            let mut guard = self.inner.borrow_mut();
            guard.state = state.clone();
            guard.is_open
        };
        if is_open {
            self.render();
        }
    }

    pub fn show_error(&self, msg: String) {
        let err = self.inner.borrow().error_label.clone();
        err.set_label(&msg);
        err.set_visible(true);
    }

    fn render(&self) {
        let (
            state,
            meta,
            toggle_btn,
            hero_box,
            hero_title,
            hero_sub,
            hero_disc,
            list_box,
            ctrl,
            should_rebuild_list,
        ) = {
            let mut guard = self.inner.borrow_mut();
            let rebuild = guard.rendered_state.as_ref() != Some(&guard.state);
            if rebuild {
                guard.rendered_state = Some(guard.state.clone());
            }
            (
                guard.state.clone(),
                guard.meta_label.clone(),
                guard.toggle_btn.clone(),
                guard.hero_box.clone(),
                guard.hero_title.clone(),
                guard.hero_sub.clone(),
                guard.hero_disconnect_btn.clone(),
                guard.list_box.clone(),
                guard.controller.clone(),
                rebuild,
            )
        };

        if !state.available {
            meta.set_label("Adaptor tidak ditemukan");
            toggle_btn.set_label("OFF");
            toggle_btn.remove_css_class("on");
            toggle_btn.add_css_class("off");
            hero_box.remove_css_class("connected");
            hero_title.set_label("Bluetooth tidak tersedia");
            hero_sub.set_label("Pastikan layanan bluetooth aktif");
            hero_disc.set_visible(false);
        } else if !state.powered {
            meta.set_label("Bluetooth dimatikan");
            toggle_btn.set_label("OFF");
            toggle_btn.remove_css_class("on");
            toggle_btn.add_css_class("off");
            hero_box.remove_css_class("connected");
            hero_title.set_label("Bluetooth Off");
            hero_sub.set_label("Aktifkan untuk memindai perangkat");
            hero_disc.set_visible(false);
        } else {
            toggle_btn.set_label("ON");
            toggle_btn.add_css_class("on");
            toggle_btn.remove_css_class("off");
            let scan_suffix = if state.discovering { " · memindai..." } else { "" };
            meta.set_label(&format!("{} perangkat{scan_suffix}", state.devices.len()));

            if let Some(conn_dev) = state.devices.iter().find(|d| d.connected) {
                hero_box.add_css_class("connected");
                hero_title.set_label(&conn_dev.name);
                let sub = match conn_dev.battery {
                    Some(b) => format!("Terhubung · Baterai {b}%"),
                    None => "Terhubung".to_owned(),
                };
                hero_sub.set_label(&sub);
                hero_disc.set_visible(true);
            } else {
                hero_box.remove_css_class("connected");
                hero_title.set_label("Tidak terhubung");
                hero_sub.set_label("Pilih perangkat di bawah");
                hero_disc.set_visible(false);
            }
        }

        if !should_rebuild_list {
            return;
        }

        clear_box(&list_box);
        if !state.available || !state.powered {
            let empty = gtk4::Label::builder()
                .label(if state.available {
                    "Nyalakan Bluetooth untuk melihat perangkat"
                } else {
                    "Adaptor Bluetooth tidak terdeteksi"
                })
                .css_classes(["wifi-empty"])
                .build();
            list_box.append(&empty);
            return;
        }

        let (show_bat, hide_unnamed) = {
            let guard = self.inner.borrow();
            (guard.show_battery_badge, guard.hide_unnamed_devices)
        };
        let remaining: Vec<&BluetoothDevice> = state
            .devices
            .iter()
            .filter(|d| !hide_unnamed || !d.name.trim().is_empty())
            .collect();
        if remaining.is_empty() {
            let empty = gtk4::Label::builder()
                .label("Memindai perangkat sekitar...")
                .css_classes(["wifi-empty"])
                .build();
            list_box.append(&empty);
            return;
        }

        for dev in remaining {
            let row = build_device_row(dev, ctrl.clone(), show_bat);
            list_box.append(&row);
        }
    }
}

fn build_device_row(
    dev: &BluetoothDevice,
    ctrl: BluetoothController,
    show_battery: bool,
) -> gtk4::Box {
    let icon_chip = gtk4::Box::builder()
        .width_request(36)
        .height_request(36)
        .hexpand(false)
        .vexpand(false)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .css_classes(["wifi-signal-chip"])
        .build();
    let icon = gtk4::Image::builder()
        .icon_name(if dev.icon.is_empty() {
            "bluetooth-symbolic"
        } else {
            &dev.icon
        })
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

    let name_lbl = gtk4::Label::builder()
        .label(&dev.name)
        .hexpand(true)
        .halign(gtk4::Align::Start)
        .xalign(0.0)
        .width_chars(0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .css_classes(["wifi-row-ssid"])
        .build();

    let mut meta_parts = Vec::new();
    if dev.connected {
        meta_parts.push("Terhubung".to_owned());
    } else if dev.paired {
        meta_parts.push("Tersimpan".to_owned());
    } else {
        meta_parts.push("Tersedia".to_owned());
    }
    if show_battery && let Some(bat) = dev.battery {
        meta_parts.push(format!("{bat}%"));
    }
    let meta_lbl = gtk4::Label::builder()
        .label(meta_parts.join(" · "))
        .hexpand(true)
        .halign(gtk4::Align::Start)
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .css_classes(["wifi-row-meta"])
        .build();

    text_col.append(&name_lbl);
    text_col.append(&meta_lbl);

    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(10)
        .hexpand(true)
        .css_classes(if dev.connected {
            vec!["wifi-row", "bt-row", "connected"]
        } else {
            vec!["wifi-row", "bt-row"]
        })
        .build();
    row.set_cursor_from_name(Some("pointer"));
    row.append(&icon_chip);
    row.append(&text_col);

    if dev.paired {
        let remove_btn = gtk4::Button::builder()
            .icon_name("user-trash-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text("Lupakan perangkat")
            .css_classes(["wifi-forget-btn"])
            .build();
        let ctrl_rem = ctrl.clone();
        let path_rem = dev.path.clone();
        remove_btn.connect_clicked(move |_| {
            ctrl_rem.remove_device(path_rem.clone());
        });
        row.append(&remove_btn);
    }

    let click = gtk4::GestureClick::new();
    let path = dev.path.clone();
    let connected = dev.connected;
    let paired = dev.paired;
    click.connect_released(move |_, _, _, _| {
        if connected {
            ctrl.disconnect_device(path.clone());
        } else {
            ctrl.connect_device(path.clone(), paired);
        }
    });
    row.add_controller(click);

    row
}

fn clear_box(container: &gtk4::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

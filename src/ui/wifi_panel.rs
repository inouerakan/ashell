use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::{AnimBox, AnimationsConfig, StaggerController};
use crate::config::BarPosition;
use crate::wifi::{WifiCommand, WifiEvent, WifiHandle, WifiNetwork, WifiStatus};

const PASSWORD_REVEAL_MS: u32 = 180;
const DEFERRED_CLEAR_SECS: u32 = 3;
const CARD_WIDTH: i32 = 360;

pub fn signal_icon_name(signal: u8) -> &'static str {
    match signal {
        75..=100 => "network-wireless-signal-excellent-symbolic",
        50..=74 => "network-wireless-signal-good-symbolic",
        25..=49 => "network-wireless-signal-ok-symbolic",
        1..=24 => "network-wireless-signal-weak-symbolic",
        _ => "network-wireless-signal-none-symbolic",
    }
}

pub fn status_icon_name(status: &WifiStatus) -> &'static str {
    if !status.radio_enabled {
        "network-wireless-disabled-symbolic"
    } else if status.connected_ssid.is_some() {
        signal_icon_name(status.signal.unwrap_or(0))
    } else {
        "network-wireless-offline-symbolic"
    }
}

struct OpenPassword {
    ssid: String,
    revealer: gtk4::Revealer,
}

struct WifiPanelInner {
    window: gtk4::ApplicationWindow,
    anim_box: AnimBox,
    card: gtk4::Box,
    meta_label: gtk4::Label,
    radio_btn: gtk4::Button,
    refresh_btn: gtk4::Button,
    error_label: gtk4::Label,
    hero_box: gtk4::Box,
    list_scroll: gtk4::ScrolledWindow,
    list_box: gtk4::Box,
    empty_label: gtk4::Label,
    stagger: StaggerController,
    anim_cfg: AnimationsConfig,
    stagger_pending: bool,
    status: WifiStatus,
    networks: Vec<WifiNetwork>,
    connecting_ssid: Option<String>,
    open_password: Option<OpenPassword>,
    cmd_tx: async_channel::Sender<WifiCommand>,
    current_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    active_gen: u64,
    auto_rescan_on_open: bool,
    show_hero_card: bool,
    show_signal_percent: bool,
    show_security_badge: bool,
    show_saved_badge: bool,
    close_on_backdrop_click: bool,
    close_on_escape: bool,
    cleanup_source: Option<glib::SourceId>,
    is_open: bool,
    on_open_changed: Rc<dyn Fn(bool)>,
}

#[derive(Clone)]
pub struct WifiPanel {
    inner: Rc<RefCell<WifiPanelInner>>,
}

impl WifiPanel {
    pub fn new(
        app: &gtk4::Application,
        handle: &WifiHandle,
        on_open_changed: impl Fn(bool) + 'static,
    ) -> Self {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .width_request(CARD_WIDTH)
            .css_classes(["dropdown-card", "wifi-panel", "anim-managed"])
            .build();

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
            .label("Wi-Fi")
            .halign(gtk4::Align::Start)
            .css_classes(["wifi-title"])
            .build();

        let meta_label = gtk4::Label::builder()
            .halign(gtk4::Align::Start)
            .ellipsize(EllipsizeMode::End)
            .css_classes(["wifi-meta"])
            .build();

        title_col.append(&title);
        title_col.append(&meta_label);

        let radio_btn = gtk4::Button::builder()
            .label("OFF")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text("Nyalakan / matikan Wi-Fi")
            .css_classes(["wifi-toggle", "off"])
            .build();

        let refresh_btn = gtk4::Button::builder()
            .icon_name("view-refresh-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text("Rescan jaringan")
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
        header.append(&radio_btn);
        header.append(&refresh_btn);
        header.append(&close_btn);

        let error_label = gtk4::Label::builder()
            .halign(gtk4::Align::Fill)
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .css_classes(["wifi-error"])
            .build();

        let hero_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(10)
            .hexpand(true)
            .halign(gtk4::Align::Fill)
            .css_classes(["wifi-hero"])
            .build();

        let list_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .css_classes(["wifi-list"])
            .build();

        let list_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .propagate_natural_height(true)
            .min_content_height(250)
            .max_content_height(250)
            .css_classes(["wifi-scroll"])
            .child(&list_box)
            .build();

        let empty_label = gtk4::Label::builder()
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .wrap(true)
            .visible(false)
            .css_classes(["wifi-empty"])
            .build();

        card.append(&header);
        card.append(&error_label);
        card.append(&hero_box);
        card.append(&list_scroll);
        card.append(&empty_label);

        let anim_box = AnimBox::new();
        anim_box.set_cache_on_open(false);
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
            .title("ashell-wifi")
            .css_classes(["ashell-wifi-window"])
            .child(&backdrop)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-wifi"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let inner = Rc::new(RefCell::new(WifiPanelInner {
            window: window.clone(),
            anim_box: anim_box.clone(),
            card: card.clone(),
            meta_label,
            radio_btn: radio_btn.clone(),
            refresh_btn: refresh_btn.clone(),
            error_label,
            hero_box,
            list_scroll,
            list_box,
            empty_label,
            stagger: StaggerController::new(),
            anim_cfg: AnimationsConfig::default(),
            stagger_pending: false,
            status: WifiStatus::default(),
            networks: Vec::new(),
            connecting_ssid: None,
            open_password: None,
            cmd_tx: handle.cmd_tx.clone(),
            current_gen: std::sync::Arc::clone(&handle.current_gen),
            active_gen: 0,
            auto_rescan_on_open: false,
            show_hero_card: true,
            show_signal_percent: true,
            show_security_badge: true,
            show_saved_badge: true,
            close_on_backdrop_click: true,
            close_on_escape: true,
            cleanup_source: None,
            is_open: false,
            on_open_changed: Rc::new(on_open_changed),
        }));

        let panel = Self { inner };
        panel.render_hero();

        // Hide overlay immediately once exit spring settles; defer freeing network row
        // widgets by 3s so rapid open/close toggles avoid synchronous widget destruction spikes.
        let inner_weak = Rc::downgrade(&panel.inner);
        anim_box.set_on_closed(move || {
            let Some(inner) = inner_weak.upgrade() else {
                return;
            };
            let window = {
                let Ok(mut guard) = inner.try_borrow_mut() else {
                    return;
                };
                if guard.is_open {
                    return;
                }
                guard.stagger.cancel();
                if let Some(prev) = guard.cleanup_source.take() {
                    prev.remove();
                }
                let weak_clear = Rc::downgrade(&inner);
                let src = glib::timeout_add_seconds_local_once(DEFERRED_CLEAR_SECS, move || {
                    if let Some(rc) = weak_clear.upgrade()
                        && let Ok(mut g) = rc.try_borrow_mut()
                    {
                        g.cleanup_source = None;
                        if !g.is_open {
                            clear_network_widgets(&mut g);
                        }
                    }
                });
                guard.cleanup_source = Some(src);
                guard.window.clone()
            };
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_visible(false);
        });

        let panel_for_radio = panel.clone();
        radio_btn.connect_clicked(move |_| {
            let target = !panel_for_radio.inner.borrow().status.radio_enabled;
            let mut guard = panel_for_radio.inner.borrow_mut();
            guard.error_label.set_visible(false);
            guard.current_gen.fetch_add(1, Ordering::Relaxed);
            if !target {
                guard.networks.clear();
                guard.connecting_ssid = None;
                guard.open_password = None;
                clear_network_widgets(&mut guard);
            }
            let _ = guard.cmd_tx.send_blocking(WifiCommand::ToggleRadio(target));
        });

        let panel_for_refresh = panel.clone();
        refresh_btn.connect_clicked(move |_| {
            panel_for_refresh.request_scan(true);
        });

        let panel_for_close = panel.clone();
        close_btn.connect_clicked(move |_| {
            panel_for_close.close();
        });

        // Clicking outside the dropdown card dismisses the panel.
        let click_outside = gtk4::GestureClick::new();
        let panel_for_backdrop = panel.clone();
        let card_ref = card.clone();
        let backdrop_ref = backdrop.clone();
        click_outside.connect_pressed(move |_, _, x, y| {
            if !panel_for_backdrop.inner.borrow().close_on_backdrop_click {
                return;
            }
            let inside_card = card_ref
                .compute_bounds(&backdrop_ref)
                .is_some_and(|bounds| bounds.contains_point(&graphene::Point::new(x as f32, y as f32)));
            if !inside_card {
                panel_for_backdrop.close();
            }
        });
        backdrop.add_controller(click_outside);

        // Escape cancels an open inline password entry first, otherwise closes the panel.
        let key_ctrl = gtk4::EventControllerKey::new();
        let panel_for_key = panel.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                if !panel_for_key.collapse_password() {
                    if !panel_for_key.inner.borrow().close_on_escape {
                        return glib::Propagation::Proceed;
                    }
                    panel_for_key.close();
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(key_ctrl);

        panel
    }

    pub fn apply_config(&self, config: &crate::config::Config) {
        let w = &config.panels.wifi;
        let common = &config.panels.common;
        let (anim_box, card, hero_box, list_scroll) = {
            let mut guard = self.inner.borrow_mut();
            guard.auto_rescan_on_open = w.auto_rescan_on_open;
            guard.show_hero_card = w.show_hero_card;
            guard.show_signal_percent = w.show_signal_percent;
            guard.show_security_badge = w.show_security_badge;
            guard.show_saved_badge = w.show_saved_badge;
            guard.close_on_backdrop_click = common.close_on_backdrop_click;
            guard.close_on_escape = common.close_on_escape;
            guard.anim_cfg = config.animations.clone();
            (
                guard.anim_box.clone(),
                guard.card.clone(),
                guard.hero_box.clone(),
                guard.list_scroll.clone(),
            )
        };
        hero_box.set_visible(w.show_hero_card);
        let panel_anim = config.animations.resolve_panel(
            "wifi",
            config.bar.position == BarPosition::Bottom || w.anchor.is_bottom(),
            w.anchor.origin_x(),
        );
        crate::ui::apply_anim_overlay_layout(
            &anim_box,
            &card,
            config.bar.position,
            w.anchor,
            w.width_px,
            common.edge_margin_px,
            common.gap_from_bar_px,
            panel_anim,
        );
        crate::ui::set_fixed_scroll_height(&list_scroll, w.max_list_height_px);
    }

    pub fn open(&self, _bar_height: i32) {
        let (window, anim_box, should_scan, auto_rescan, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if inner.is_open {
                return;
            }
            inner.is_open = true;
            inner.stagger_pending = true;
            inner.error_label.set_visible(false);
            if let Some(src) = inner.cleanup_source.take() {
                src.remove();
            }
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                inner.status.radio_enabled,
                inner.auto_rescan_on_open,
                Rc::clone(&inner.on_open_changed),
            )
        };

        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_visible(true);
        on_open_changed(true);

        self.render_hero();
        if should_scan {
            self.request_scan(auto_rescan);
        } else {
            self.render_networks();
        }
        anim_box.open();
    }

    pub fn close(&self) {
        let (window, anim_box, stagger, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.is_open {
                return;
            }
            inner.is_open = false;
            inner.stagger_pending = false;
            inner.current_gen.fetch_add(1, Ordering::Relaxed);
            inner.open_password = None;
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                inner.stagger.clone(),
                Rc::clone(&inner.on_open_changed),
            )
        };

        stagger.cancel();
        window.set_keyboard_mode(KeyboardMode::None);
        on_open_changed(false);
        anim_box.close();
    }

    pub fn handle_event(&self, event: WifiEvent) {
        match event {
            WifiEvent::StatusChanged(status) => self.on_status_changed(status),
            WifiEvent::ScanStarted { generation } => {
                let inner = self.inner.borrow();
                if inner.is_open && generation == inner.active_gen {
                    inner.meta_label.set_text("Scanning…");
                }
            }
            WifiEvent::NetworksUpdated {
                generation,
                networks,
                is_final,
            } => {
                let should_render = {
                    let mut inner = self.inner.borrow_mut();
                    if !inner.is_open || generation != inner.active_gen {
                        return;
                    }
                    let changed = inner.networks != networks;
                    if changed {
                        inner.networks = networks;
                    }
                    let visible_count = inner.networks.iter().filter(|n| !n.in_use).count();
                    if is_final {
                        inner
                            .meta_label
                            .set_text(&format!("{visible_count} networks"));
                    } else {
                        inner
                            .meta_label
                            .set_text(&format!("{visible_count} networks · refreshing…"));
                    }
                    changed || inner.list_box.first_child().is_none()
                };
                if should_render {
                    self.render_networks();
                }
            }
            WifiEvent::ActionResult { ok, ssid, message } => {
                let refresh_after;
                {
                    let mut inner = self.inner.borrow_mut();
                    if inner.connecting_ssid.as_deref() == ssid.as_deref() || ssid.is_none() {
                        inner.connecting_ssid = None;
                    }
                    if ok {
                        inner.error_label.set_visible(false);
                        inner.open_password = None;
                        refresh_after = inner.is_open && inner.status.radio_enabled;
                    } else {
                        if let Some(msg) = message {
                            inner.error_label.set_text(&msg);
                            inner.error_label.set_visible(true);
                        }
                        refresh_after = false;
                    }
                }
                if refresh_after {
                    self.request_scan(false);
                } else if self.inner.borrow().is_open {
                    self.render_networks();
                }
            }
        }
    }

    fn on_status_changed(&self, status: WifiStatus) {
        let (was_enabled, is_open) = {
            let mut inner = self.inner.borrow_mut();
            let prev = inner.status.radio_enabled;
            inner.status = status;
            if !inner.status.radio_enabled {
                inner.networks.clear();
                inner.connecting_ssid = None;
                inner.open_password = None;
                inner.meta_label.set_text("Radio off");
            }
            (prev, inner.is_open)
        };

        self.render_hero();
        if is_open {
            if !was_enabled && self.inner.borrow().status.radio_enabled {
                self.request_scan(true);
            } else {
                self.render_networks();
            }
        }
    }

    fn request_scan(&self, force_rescan: bool) {
        let mut inner = self.inner.borrow_mut();
        if !inner.status.radio_enabled {
            inner.meta_label.set_text("Radio off");
            return;
        }
        let next_gen = inner.current_gen.fetch_add(1, Ordering::Relaxed) + 1;
        inner.active_gen = next_gen;
        inner.error_label.set_visible(false);
        let _ = inner.cmd_tx.send_blocking(WifiCommand::Scan {
            force_rescan,
            generation: next_gen,
        });
    }

    fn collapse_password(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        if let Some(open) = inner.open_password.take() {
            open.revealer.set_reveal_child(false);
            true
        } else {
            false
        }
    }

    fn render_hero(&self) {
        let inner = self.inner.borrow();

        if inner.status.radio_enabled {
            inner.radio_btn.set_label("ON");
            inner.radio_btn.remove_css_class("off");
            inner.radio_btn.add_css_class("on");
            inner.refresh_btn.set_sensitive(true);
        } else {
            inner.radio_btn.set_label("OFF");
            inner.radio_btn.remove_css_class("on");
            inner.radio_btn.add_css_class("off");
            inner.refresh_btn.set_sensitive(false);
        }

        while let Some(child) = inner.hero_box.first_child() {
            inner.hero_box.remove(&child);
        }

        let icon_chip = gtk4::Box::builder()
            .width_request(36)
            .height_request(36)
            .hexpand(false)
            .vexpand(false)
            .valign(gtk4::Align::Center)
            .halign(gtk4::Align::Center)
            .css_classes(["wifi-hero-icon-chip"])
            .build();
        let icon = gtk4::Image::builder()
            .icon_name(status_icon_name(&inner.status))
            .pixel_size(16)
            .width_request(36)
            .height_request(36)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();
        icon_chip.append(&icon);

        let text_col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .halign(gtk4::Align::Fill)
            .valign(gtk4::Align::Center)
            .spacing(2)
            .build();

        if let Some(ssid) = inner.status.connected_ssid.clone() {
            inner.hero_box.add_css_class("connected");

            let ssid_label = gtk4::Label::builder()
                .label(&ssid)
                .halign(gtk4::Align::Start)
                .xalign(0.0)
                .width_chars(0)
                .ellipsize(EllipsizeMode::End)
                .css_classes(["wifi-hero-ssid"])
                .build();

            let mut parts = vec!["Connected".to_owned()];
            if let Some(sig) = inner.status.signal {
                parts.push(format!("{sig}%"));
            }
            if let Some(sec) = &inner.status.security {
                parts.push(sec.clone());
            }
            let sub_label = gtk4::Label::builder()
                .label(parts.join(" • "))
                .halign(gtk4::Align::Start)
                .xalign(0.0)
                .width_chars(0)
                .ellipsize(EllipsizeMode::End)
                .css_classes(["wifi-hero-sub"])
                .build();

            text_col.append(&ssid_label);
            text_col.append(&sub_label);

            inner.hero_box.append(&icon_chip);
            inner.hero_box.append(&text_col);

            if let Some(device) = inner.status.device.clone() {
                let actions = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Horizontal)
                    .spacing(6)
                    .valign(gtk4::Align::Center)
                    .build();

                let disconnect_btn = gtk4::Button::builder()
                    .label("Disconnect")
                    .can_focus(false)
                    .focus_on_click(false)
                    .valign(gtk4::Align::Center)
                    .css_classes(["wifi-disconnect-btn"])
                    .build();

                let cmd_tx = inner.cmd_tx.clone();
                disconnect_btn.connect_clicked(move |_| {
                    let _ = cmd_tx.send_blocking(WifiCommand::Disconnect {
                        device: device.clone(),
                    });
                });
                actions.append(&disconnect_btn);

                let forget_btn = gtk4::Button::builder()
                    .icon_name("edit-delete-symbolic")
                    .can_focus(false)
                    .focus_on_click(false)
                    .valign(gtk4::Align::Center)
                    .tooltip_text("Lupakan jaringan")
                    .css_classes(["wifi-hero-forget-btn"])
                    .build();

                let cmd_tx_forget = inner.cmd_tx.clone();
                let ssid_forget = ssid.clone();
                forget_btn.connect_clicked(move |_| {
                    let _ = cmd_tx_forget.send_blocking(WifiCommand::Forget {
                        ssid: ssid_forget.clone(),
                    });
                });
                actions.append(&forget_btn);

                inner.hero_box.append(&actions);
            }
        } else {
            inner.hero_box.remove_css_class("connected");

            let (headline, sub) = if inner.status.radio_enabled {
                ("Not connected", "Pilih jaringan di bawah untuk terhubung")
            } else {
                ("Wi-Fi is turned off", "Tekan tombol ON untuk memindai")
            };

            let headline_label = gtk4::Label::builder()
                .label(headline)
                .halign(gtk4::Align::Start)
                .xalign(0.0)
                .ellipsize(EllipsizeMode::End)
                .css_classes(["wifi-hero-ssid"])
                .build();
            let sub_label = gtk4::Label::builder()
                .label(sub)
                .halign(gtk4::Align::Start)
                .xalign(0.0)
                .ellipsize(EllipsizeMode::End)
                .css_classes(["wifi-hero-sub"])
                .build();

            text_col.append(&headline_label);
            text_col.append(&sub_label);

            inner.hero_box.append(&icon_chip);
            inner.hero_box.append(&text_col);
        }
    }

    fn render_networks(&self) {
        let mut inner = self.inner.borrow_mut();
        while let Some(child) = inner.list_box.first_child() {
            inner.list_box.remove(&child);
        }

        let open_pw_ssid = inner.open_password.as_ref().map(|p| p.ssid.clone());
        inner.open_password = None;

        if !inner.status.radio_enabled {
            inner.list_scroll.set_visible(false);
            inner.empty_label.set_visible(false);
            return;
        }

        let connected_ssid = inner.status.connected_ssid.clone();
        let candidates: Vec<WifiNetwork> = inner
            .networks
            .iter()
            .filter(|n| !n.in_use && connected_ssid.as_deref() != Some(n.ssid.as_str()))
            .cloned()
            .collect();

        if candidates.is_empty() {
            inner.list_scroll.set_visible(false);
            inner.empty_label.set_text("Tidak ada jaringan Wi-Fi lain");
            inner.empty_label.set_visible(true);
            return;
        }

        inner.empty_label.set_visible(false);
        inner.list_scroll.set_visible(true);

        let connecting_ssid = inner.connecting_ssid.clone();
        let should_stagger = inner.stagger_pending;
        inner.stagger_pending = false;
        let stagger_ctrl = inner.stagger.clone();
        let anim_cfg = inner.anim_cfg.clone();
        let item_anim = anim_cfg.resolve_stagger_item();
        let mut restored_password: Option<OpenPassword> = None;
        let mut staggered_boxes: Vec<AnimBox> = Vec::new();

        for (idx, net) in candidates.into_iter().enumerate() {
            let is_connecting = connecting_ssid.as_deref() == Some(net.ssid.as_str());
            let (row_widget, maybe_pw) = self.build_network_row(
                &net,
                is_connecting,
                open_pw_ssid.as_deref() == Some(net.ssid.as_str()),
            );
            if let Some(pw) = maybe_pw {
                restored_password = Some(pw);
            }
            if should_stagger && idx < anim_cfg.stagger.max_items {
                let ab = AnimBox::new();
                ab.set_panel_anim(item_anim.clone());
                ab.set_child(Some(&row_widget));
                inner.list_box.append(&ab);
                staggered_boxes.push(ab);
            } else {
                inner.list_box.append(&row_widget);
            }
        }

        inner.open_password = restored_password;
        drop(inner);

        if !staggered_boxes.is_empty() {
            stagger_ctrl.reveal(
                &staggered_boxes,
                &anim_cfg.stagger,
                anim_cfg.enabled,
                anim_cfg.reduce_motion,
            );
        }
    }

    fn build_network_row(
        &self,
        net: &WifiNetwork,
        is_connecting: bool,
        expand_password: bool,
    ) -> (gtk4::Box, Option<OpenPassword>) {
        let wrap = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(6)
            .css_classes(["wifi-row-wrap"])
            .build();

        let content = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(10)
            .hexpand(true)
            .halign(gtk4::Align::Fill)
            .build();

        let signal_chip = gtk4::Box::builder()
            .width_request(36)
            .height_request(36)
            .hexpand(false)
            .vexpand(false)
            .valign(gtk4::Align::Center)
            .halign(gtk4::Align::Center)
            .css_classes(["wifi-signal-chip"])
            .build();
        let signal_icon = gtk4::Image::builder()
            .icon_name(signal_icon_name(net.signal))
            .pixel_size(16)
            .width_request(36)
            .height_request(36)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();
        signal_chip.append(&signal_icon);

        let text_col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .halign(gtk4::Align::Fill)
            .valign(gtk4::Align::Center)
            .spacing(2)
            .build();

        let ssid_lbl = gtk4::Label::builder()
            .label(&net.ssid)
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .ellipsize(EllipsizeMode::End)
            .css_classes(["wifi-row-ssid"])
            .build();

        let (show_signal, show_sec, show_saved) = {
            let inner = self.inner.borrow();
            (
                inner.show_signal_percent,
                inner.show_security_badge,
                inner.show_saved_badge,
            )
        };
        let sec_text = if net.is_secured() {
            net.security.as_str()
        } else {
            "Open"
        };
        let meta_text = if is_connecting {
            "Connecting…".to_owned()
        } else {
            let mut parts = Vec::new();
            if show_sec {
                parts.push(sec_text.to_owned());
            }
            if show_signal {
                parts.push(format!("{}%", net.signal));
            }
            parts.join(" • ")
        };
        let meta_lbl = gtk4::Label::builder()
            .label(&meta_text)
            .visible(!meta_text.is_empty())
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .ellipsize(EllipsizeMode::End)
            .css_classes(["wifi-row-meta"])
            .build();

        text_col.append(&ssid_lbl);
        text_col.append(&meta_lbl);

        content.append(&signal_chip);
        content.append(&text_col);

        if net.saved && show_saved {
            let saved_badge = gtk4::Label::builder()
                .label("Saved")
                .valign(gtk4::Align::Center)
                .css_classes(["wifi-saved-badge"])
                .build();
            content.append(&saved_badge);
        } else if net.is_secured() && show_sec {
            let lock_icon = gtk4::Image::builder()
                .icon_name("changes-prevent-symbolic")
                .pixel_size(14)
                .valign(gtk4::Align::Center)
                .css_classes(["wifi-lock-icon"])
                .build();
            content.append(&lock_icon);
        }

        let row_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .hexpand(true)
            .halign(gtk4::Align::Fill)
            .css_classes(["wifi-row"])
            .build();
        row_box.set_cursor_from_name(Some("pointer"));
        row_box.append(&content);
        if is_connecting {
            row_box.add_css_class("connecting");
        }

        if net.saved {
            let row_line = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Horizontal)
                .spacing(6)
                .build();
            row_line.append(&row_box);

            let forget_btn = gtk4::Button::builder()
                .icon_name("edit-delete-symbolic")
                .can_focus(false)
                .focus_on_click(false)
                .valign(gtk4::Align::Center)
                .tooltip_text("Lupakan jaringan")
                .css_classes(["wifi-forget-btn"])
                .build();

            let panel = self.clone();
            let ssid = net.ssid.clone();
            forget_btn.connect_clicked(move |_| {
                panel.forget_network(ssid.clone());
            });
            row_line.append(&forget_btn);
            wrap.append(&row_line);
        } else {
            wrap.append(&row_box);
        }

        let needs_password = net.is_secured() && !net.saved;
        if !needs_password {
            let panel = self.clone();
            let ssid = net.ssid.clone();
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                panel.start_connect(ssid.clone(), None);
            });
            row_box.add_controller(click);
            return (wrap, None);
        }

        let pw_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["wifi-password-box"])
            .build();

        let pw_entry = gtk4::PasswordEntry::builder()
            .hexpand(true)
            .show_peek_icon(true)
            .placeholder_text("Password")
            .css_classes(["wifi-password-entry"])
            .build();

        let connect_btn = gtk4::Button::builder()
            .label("Connect")
            .can_focus(false)
            .focus_on_click(false)
            .css_classes(["wifi-connect-btn"])
            .build();

        pw_box.append(&pw_entry);
        pw_box.append(&connect_btn);

        let pw_revealer = gtk4::Revealer::builder()
            .transition_type(gtk4::RevealerTransitionType::SlideDown)
            .transition_duration(PASSWORD_REVEAL_MS)
            .reveal_child(expand_password)
            .child(&pw_box)
            .build();
        wrap.append(&pw_revealer);

        {
            let panel = self.clone();
            let ssid = net.ssid.clone();
            let rev = pw_revealer.clone();
            let entry = pw_entry.clone();
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                panel.toggle_password_row(ssid.clone(), rev.clone(), entry.clone());
            });
            row_box.add_controller(click);
        }

        {
            let panel = self.clone();
            let ssid = net.ssid.clone();
            let entry = pw_entry.clone();
            connect_btn.connect_clicked(move |_| {
                let pw = entry.text().to_string();
                if !pw.is_empty() {
                    panel.start_connect(ssid.clone(), Some(pw));
                }
            });
        }

        {
            let panel = self.clone();
            let ssid = net.ssid.clone();
            pw_entry.connect_activate(move |entry| {
                let pw = entry.text().to_string();
                if !pw.is_empty() {
                    panel.start_connect(ssid.clone(), Some(pw));
                }
            });
        }

        let maybe_open = expand_password.then(|| OpenPassword {
            ssid: net.ssid.clone(),
            revealer: pw_revealer,
        });
        (wrap, maybe_open)
    }

    fn toggle_password_row(
        &self,
        ssid: String,
        revealer: gtk4::Revealer,
        entry: gtk4::PasswordEntry,
    ) {
        let (prev_revealer, should_open) = {
            let mut inner = self.inner.borrow_mut();
            if let Some(prev) = inner.open_password.take() {
                if prev.ssid == ssid {
                    (Some(prev.revealer), false)
                } else {
                    inner.open_password = Some(OpenPassword {
                        ssid,
                        revealer: revealer.clone(),
                    });
                    (Some(prev.revealer), true)
                }
            } else {
                inner.open_password = Some(OpenPassword {
                    ssid,
                    revealer: revealer.clone(),
                });
                (None, true)
            }
        };

        if let Some(prev) = prev_revealer {
            prev.set_reveal_child(false);
        }
        if should_open {
            revealer.set_reveal_child(true);
            entry.grab_focus();
        }
    }

    fn start_connect(&self, ssid: String, password: Option<String>) {
        let mut inner = self.inner.borrow_mut();
        inner.error_label.set_visible(false);
        inner.connecting_ssid = Some(ssid.clone());
        let _ = inner
            .cmd_tx
            .send_blocking(WifiCommand::Connect { ssid, password });
        drop(inner);
        self.render_networks();
    }

    fn forget_network(&self, ssid: String) {
        let inner = self.inner.borrow();
        inner.error_label.set_visible(false);
        let _ = inner.cmd_tx.send_blocking(WifiCommand::Forget { ssid });
    }
}

fn clear_network_widgets(inner: &mut WifiPanelInner) {
    while let Some(child) = inner.list_box.first_child() {
        inner.list_box.remove(&child);
    }
    inner.open_password = None;
    inner.networks.clear();
    inner.connecting_ssid = None;
}

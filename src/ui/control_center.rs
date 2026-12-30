use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use async_channel::Sender;
use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::{AnimBox, AnimationsConfig, StaggerController};
use crate::audio::{AudioCommand, AudioState};
use crate::bluetooth::BluetoothState;
use crate::brightness::{BrightnessController, BrightnessState};
use crate::config::{BarPosition, Config};
use crate::media::{MediaAction, MediaController, MediaState};
use crate::power::{BatteryState, PowerController, PowerProfileState};
use crate::wifi::WifiStatus;

const CARD_WIDTH: i32 = 380;
const MEDIA_ART_SIZE: i32 = 42;
const SLIDER_THROTTLE_MS: u64 = 45;
const SLIDER_COOLDOWN_MS: u64 = 400;

/// Prevents slider thumb snap-back during pointer drag and throttles outgoing backend writes.
struct SliderSync {
    pressed: Cell<bool>,
    cooldown_until: Cell<Option<Instant>>,
    last_sent: Cell<Option<u8>>,
    pending: Cell<Option<u8>>,
    throttle_active: Cell<bool>,
}

impl SliderSync {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            pressed: Cell::new(false),
            cooldown_until: Cell::new(None),
            last_sent: Cell::new(None),
            pending: Cell::new(None),
            throttle_active: Cell::new(false),
        })
    }

    fn attach_drag_guard(self: &Rc<Self>, scale: &gtk4::Scale) {
        let gesture = gtk4::GestureClick::new();
        gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let s_press = Rc::clone(self);
        gesture.connect_pressed(move |_, _, _, _| {
            s_press.pressed.set(true);
            s_press.bump_cooldown();
        });
        let s_rel = Rc::clone(self);
        gesture.connect_released(move |_, _, _, _| {
            s_rel.pressed.set(false);
            s_rel.bump_cooldown();
        });
        let s_stop = Rc::clone(self);
        gesture.connect_stopped(move |_| {
            s_stop.pressed.set(false);
            s_stop.bump_cooldown();
        });
        scale.add_controller(gesture);
    }

    fn bump_cooldown(&self) {
        self.cooldown_until
            .set(Some(Instant::now() + Duration::from_millis(SLIDER_COOLDOWN_MS)));
    }

    fn is_user_active(&self) -> bool {
        self.pressed.get()
            || self
                .cooldown_until
                .get()
                .is_some_and(|until| Instant::now() < until)
    }

    fn on_user_value(self: &Rc<Self>, val: u8, send: Rc<dyn Fn(u8)>) {
        self.bump_cooldown();
        if self.last_sent.get() == Some(val) && self.pending.get().is_none() {
            return;
        }
        if !self.throttle_active.get() {
            self.last_sent.set(Some(val));
            self.pending.set(None);
            self.throttle_active.set(true);
            send(val);

            let sync = Rc::clone(self);
            glib::timeout_add_local_once(Duration::from_millis(SLIDER_THROTTLE_MS), move || {
                sync.throttle_active.set(false);
                if let Some(next_val) = sync.pending.take()
                    && sync.last_sent.get() != Some(next_val)
                {
                    sync.on_user_value(next_val, send);
                }
            });
        } else {
            self.pending.set(Some(val));
        }
    }
}

pub fn volume_icon_name(volume: u8, muted: bool) -> &'static str {
    if muted || volume == 0 {
        "audio-volume-muted-symbolic"
    } else if volume < 34 {
        "audio-volume-low-symbolic"
    } else if volume < 67 {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

struct ControlCenterInner {
    window: gtk4::ApplicationWindow,
    anim_box: AnimBox,
    card: gtk4::Box,
    is_open: bool,
    on_open_changed: Rc<dyn Fn(bool)>,
    updating_ui: Rc<Cell<bool>>,

    // Header & quick tiles
    power_btn: gtk4::Button,
    tiles_wrap: AnimBox,
    wifi_tile: gtk4::Box,
    wifi_tile_sub: gtk4::Label,
    bt_tile: gtk4::Box,
    bt_tile_sub: gtk4::Label,

    // Audio output
    sliders_wrap: AnimBox,
    vol_row: gtk4::Box,
    vol_mute_btn: gtk4::Button,
    vol_scale: gtk4::Scale,
    vol_pct: gtk4::Label,
    vol_sync: Rc<SliderSync>,
    sinks_box: gtk4::Box,
    last_sinks: Vec<(String, String, bool)>,

    // Mic
    mic_row: gtk4::Box,
    mic_mute_btn: gtk4::Button,
    mic_scale: gtk4::Scale,
    mic_pct: gtk4::Label,
    mic_sync: Rc<SliderSync>,
    sources_box: gtk4::Box,
    last_sources: Vec<(String, String, bool)>,

    // Brightness
    bright_row: gtk4::Box,
    bright_scale: gtk4::Scale,
    bright_pct: gtk4::Label,
    bright_sync: Rc<SliderSync>,
    brightness_available: bool,

    // Battery & power profiles
    power_wrap: AnimBox,
    battery_row: gtk4::Box,
    battery_icon: gtk4::Image,
    battery_pct: gtk4::Label,
    battery_sub: gtk4::Label,
    profiles_row: gtk4::Box,
    profile_buttons: Vec<(String, gtk4::Button)>,
    battery_present: bool,
    profiles_available: bool,

    // Media MPRIS
    media_wrap: AnimBox,
    media_available: bool,
    media_art_wrap: gtk4::Box,
    media_art: gtk4::Image,
    last_art_path: String,
    media_player: gtk4::Label,
    media_title: gtk4::Label,
    media_artist: gtk4::Label,
    media_play_btn: gtk4::Button,

    stagger: StaggerController,
    anim_cfg: AnimationsConfig,
    cc_cfg: crate::config::ControlCenterPanelConfig,
    close_on_backdrop_click: bool,
    close_on_escape: bool,
    last_sections_order: Vec<String>,
    audio_tx: Sender<AudioCommand>,
}

/// Soft Pastel Bento Control Center overlay combining quick toggles, sliders,
/// power profiles, battery status, and MPRIS media controls.
#[derive(Clone)]
pub struct ControlCenterPanel {
    inner: Rc<RefCell<ControlCenterInner>>,
}

impl ControlCenterPanel {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        app: &gtk4::Application,
        audio_tx: Sender<AudioCommand>,
        brightness: BrightnessController,
        power: PowerController,
        media: MediaController,
        on_open_wifi: impl Fn() + 'static,
        on_open_bluetooth: impl Fn() + 'static,
        on_open_session: impl Fn() + 'static,
        on_open_changed: impl Fn(bool) + 'static,
    ) -> Self {
        let updating_ui = Rc::new(Cell::new(false));

        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(10)
            .width_request(CARD_WIDTH)
            .css_classes(["dropdown-card", "control-center", "anim-managed"])
            .build();

        // Header
        let header = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["cc-header"])
            .build();

        let title = gtk4::Label::builder()
            .label("Control Center")
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .css_classes(["cc-title"])
            .build();

        let power_btn = gtk4::Button::builder()
            .icon_name("system-shutdown-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Menu Sesi & Daya")
            .css_classes(["icon-btn", "cc-header-btn"])
            .build();
        power_btn.connect_clicked(move |_| on_open_session());

        let close_btn = gtk4::Button::builder()
            .icon_name("window-close-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Tutup (Esc)")
            .css_classes(["icon-btn", "cc-header-btn"])
            .build();

        header.append(&title);
        header.append(&power_btn);
        header.append(&close_btn);
        card.append(&header);

        // Quick Tiles (Wi-Fi & Bluetooth)
        let tiles_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .homogeneous(true)
            .build();

        let (wifi_tile, wifi_tile_sub) = build_quick_tile(
            "network-wireless-signal-good-symbolic",
            "Wi-Fi",
            "Memeriksa...",
        );
        {
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, _, _, _| on_open_wifi());
            wifi_tile.add_controller(click);
        }

        let (bt_tile, bt_tile_sub) = build_quick_tile("bluetooth-symbolic", "Bluetooth", "Off");
        {
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, _, _, _| on_open_bluetooth());
            bt_tile.add_controller(click);
        }

        tiles_row.append(&wifi_tile);
        tiles_row.append(&bt_tile);
        let tiles_wrap = AnimBox::new();
        tiles_wrap.set_child(Some(&tiles_row));
        card.append(&tiles_wrap);

        // Sliders Bento Card (Volume, Mic, Brightness)
        let sliders_card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .css_classes(["cc-section"])
            .build();

        let vol_sync = SliderSync::new();
        let (vol_row, vol_mute_btn, vol_scale, vol_pct) =
            build_slider_row("audio-volume-high-symbolic", "Volume Output", 0.0, 100.0);
        vol_scale.add_css_class("vol");
        vol_sync.attach_drag_guard(&vol_scale);
        {
            let tx = audio_tx.clone();
            vol_mute_btn.connect_clicked(move |_| {
                let _ = tx.send_blocking(AudioCommand::ToggleMute { show_osd: false });
            });
        }
        {
            let tx = audio_tx.clone();
            let send_fn: Rc<dyn Fn(u8)> = Rc::new(move |val| {
                let _ = tx.send_blocking(AudioCommand::SetVolume(val));
            });
            let guard_flag = Rc::clone(&updating_ui);
            let sync = Rc::clone(&vol_sync);
            let pct_lbl = vol_pct.clone();
            vol_scale.connect_value_changed(move |scale| {
                if guard_flag.get() {
                    return;
                }
                let val = scale.value().round().clamp(0.0, 150.0) as u8;
                pct_lbl.set_label(&format!("{val}%"));
                sync.on_user_value(val, Rc::clone(&send_fn));
            });
        }
        sliders_card.append(&vol_row);

        let sinks_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .visible(false)
            .css_classes(["cc-sinks-row"])
            .build();
        sliders_card.append(&sinks_box);

        let mic_sync = SliderSync::new();
        let (mic_row, mic_mute_btn, mic_scale, mic_pct) =
            build_slider_row("audio-input-microphone-symbolic", "Mikrofon", 0.0, 100.0);
        mic_scale.add_css_class("mic");
        mic_sync.attach_drag_guard(&mic_scale);
        {
            let tx = audio_tx.clone();
            mic_mute_btn.connect_clicked(move |_| {
                let _ = tx.send_blocking(AudioCommand::ToggleMicMute { show_osd: false });
            });
        }
        {
            let tx = audio_tx.clone();
            let send_fn: Rc<dyn Fn(u8)> = Rc::new(move |val| {
                let _ = tx.send_blocking(AudioCommand::SetMicVolume(val));
            });
            let guard_flag = Rc::clone(&updating_ui);
            let sync = Rc::clone(&mic_sync);
            let pct_lbl = mic_pct.clone();
            mic_scale.connect_value_changed(move |scale| {
                if guard_flag.get() {
                    return;
                }
                let val = scale.value().round().clamp(0.0, 150.0) as u8;
                pct_lbl.set_label(&format!("{val}%"));
                sync.on_user_value(val, Rc::clone(&send_fn));
            });
        }
        sliders_card.append(&mic_row);

        let sources_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .visible(false)
            .css_classes(["cc-sinks-row"])
            .build();
        sliders_card.append(&sources_box);

        let bright_sync = SliderSync::new();
        let (bright_row, _bright_btn, bright_scale, bright_pct) =
            build_slider_row("display-brightness-symbolic", "Kecerahan Layar", 1.0, 100.0);
        bright_scale.add_css_class("brightness");
        bright_row.set_visible(false);
        bright_sync.attach_drag_guard(&bright_scale);
        {
            let b_ctrl = brightness.clone();
            let send_fn: Rc<dyn Fn(u8)> = Rc::new(move |val| {
                let _ = b_ctrl.set_percent(val);
            });
            let guard_flag = Rc::clone(&updating_ui);
            let sync = Rc::clone(&bright_sync);
            let pct_lbl = bright_pct.clone();
            bright_scale.connect_value_changed(move |scale| {
                if guard_flag.get() {
                    return;
                }
                let val = scale.value().round().clamp(1.0, 100.0) as u8;
                pct_lbl.set_label(&format!("{val}%"));
                sync.on_user_value(val, Rc::clone(&send_fn));
            });
        }
        sliders_card.append(&bright_row);
        let sliders_wrap = AnimBox::new();
        sliders_wrap.set_child(Some(&sliders_card));
        card.append(&sliders_wrap);

        // Battery & Power Profiles Bento Card
        let power_card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .css_classes(["cc-section"])
            .build();

        let battery_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(10)
            .visible(false)
            .build();

        let bat_chip = gtk4::Box::builder()
            .width_request(32)
            .height_request(32)
            .hexpand(false)
            .vexpand(false)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .css_classes(["cc-icon-chip"])
            .build();
        let battery_icon = gtk4::Image::builder()
            .icon_name("battery-good-symbolic")
            .pixel_size(16)
            .width_request(32)
            .height_request(32)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();
        bat_chip.append(&battery_icon);

        let bat_text = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(1)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        let battery_pct = gtk4::Label::builder()
            .label("100%")
            .halign(gtk4::Align::Start)
            .css_classes(["cc-bat-title"])
            .build();
        let battery_sub = gtk4::Label::builder()
            .label("")
            .halign(gtk4::Align::Start)
            .css_classes(["cc-bat-sub"])
            .build();
        bat_text.append(&battery_pct);
        bat_text.append(&battery_sub);

        battery_row.append(&bat_chip);
        battery_row.append(&bat_text);
        power_card.append(&battery_row);

        let profiles_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .homogeneous(true)
            .visible(false)
            .build();

        let mut profile_buttons = Vec::new();
        for (id, label) in [
            ("power-saver", "Hemat"),
            ("balanced", "Seimbang"),
            ("performance", "Performa"),
        ] {
            let btn = gtk4::Button::builder()
                .label(label)
                .can_focus(false)
                .focus_on_click(false)
                .css_classes(["cc-profile-btn"])
                .build();
            let p_ctrl = power.clone();
            let id_owned = id.to_owned();
            btn.connect_clicked(move |_| {
                p_ctrl.set_profile(id_owned.clone());
            });
            profiles_row.append(&btn);
            profile_buttons.push((id.to_owned(), btn));
        }
        power_card.append(&profiles_row);
        let power_wrap = AnimBox::new();
        power_wrap.set_visible(false);
        power_wrap.set_child(Some(&power_card));
        card.append(&power_wrap);

        // Media MPRIS Card
        let media_card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(10)
            .css_classes(["cc-media-card"])
            .build();

        let media_art_wrap = gtk4::Box::builder()
            .overflow(gtk4::Overflow::Hidden)
            .width_request(MEDIA_ART_SIZE)
            .height_request(MEDIA_ART_SIZE)
            .hexpand(false)
            .vexpand(false)
            .halign(gtk4::Align::Start)
            .valign(gtk4::Align::Center)
            .visible(false)
            .css_classes(["cc-media-art-wrap"])
            .build();
        let media_art = gtk4::Image::builder()
            .pixel_size(MEDIA_ART_SIZE)
            .width_request(MEDIA_ART_SIZE)
            .height_request(MEDIA_ART_SIZE)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();
        media_art_wrap.append(&media_art);
        media_card.append(&media_art_wrap);

        let media_text = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(2)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        let media_player = gtk4::Label::builder()
            .label("Media")
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["cc-media-player"])
            .build();
        let media_title = gtk4::Label::builder()
            .label("")
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["cc-media-title"])
            .build();
        let media_artist = gtk4::Label::builder()
            .label("")
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["cc-media-artist"])
            .build();
        media_text.append(&media_player);
        media_text.append(&media_title);
        media_text.append(&media_artist);

        let media_controls = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(4)
            .valign(gtk4::Align::Center)
            .build();

        let prev_btn = gtk4::Button::builder()
            .icon_name("media-skip-backward-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .css_classes(["icon-btn", "cc-media-btn"])
            .build();
        let media_play_btn = gtk4::Button::builder()
            .icon_name("media-playback-start-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .css_classes(["icon-btn", "cc-media-btn", "cc-media-play"])
            .build();
        let next_btn = gtk4::Button::builder()
            .icon_name("media-skip-forward-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .css_classes(["icon-btn", "cc-media-btn"])
            .build();

        {
            let m = media.clone();
            prev_btn.connect_clicked(move |_| m.action(MediaAction::Previous));
        }
        {
            let m = media.clone();
            media_play_btn.connect_clicked(move |_| m.action(MediaAction::PlayPause));
        }
        {
            let m = media;
            next_btn.connect_clicked(move |_| m.action(MediaAction::Next));
        }

        media_controls.append(&prev_btn);
        media_controls.append(&media_play_btn);
        media_controls.append(&next_btn);
        media_card.append(&media_text);
        media_card.append(&media_controls);
        let media_wrap = AnimBox::new();
        media_wrap.set_visible(false);
        media_wrap.set_child(Some(&media_card));
        card.append(&media_wrap);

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
            .title("ashell-control-center")
            .css_classes(["ashell-control-center-window"])
            .child(&backdrop)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-control-center"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let inner = Rc::new(RefCell::new(ControlCenterInner {
            window: window.clone(),
            anim_box: anim_box.clone(),
            card: card.clone(),
            is_open: false,
            on_open_changed: Rc::new(on_open_changed),
            updating_ui,
            power_btn,
            tiles_wrap,
            wifi_tile,
            wifi_tile_sub,
            bt_tile,
            bt_tile_sub,
            sliders_wrap,
            vol_row,
            vol_mute_btn,
            vol_scale,
            vol_pct,
            vol_sync,
            sinks_box,
            last_sinks: Vec::new(),
            mic_row,
            mic_mute_btn,
            mic_scale,
            mic_pct,
            mic_sync,
            sources_box,
            last_sources: Vec::new(),
            bright_row,
            bright_scale,
            bright_pct,
            bright_sync,
            brightness_available: false,
            power_wrap,
            battery_row,
            battery_icon,
            battery_pct,
            battery_sub,
            profiles_row,
            profile_buttons,
            battery_present: false,
            profiles_available: false,
            media_wrap,
            media_available: false,
            media_art_wrap,
            media_art,
            last_art_path: String::new(),
            media_player,
            media_title,
            media_artist,
            media_play_btn,
            stagger: StaggerController::new(),
            anim_cfg: AnimationsConfig::default(),
            cc_cfg: crate::config::ControlCenterPanelConfig::default(),
            close_on_backdrop_click: true,
            close_on_escape: true,
            last_sections_order: Vec::new(),
            audio_tx,
        }));

        let panel = Self { inner };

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
        let cc = &config.panels.control_center;
        let common = &config.panels.common;
        let (
            anim_box,
            card,
            power_btn,
            tiles_wrap,
            sliders_wrap,
            vol_row,
            vol_scale,
            mic_row,
            bright_row,
            sinks_box,
            sources_box,
            power_wrap,
            battery_row,
            profiles_row,
            media_wrap,
            has_sinks,
            has_sources,
            bright_avail,
            bat_present,
            prof_avail,
            media_avail,
            reorder_sections,
        ) = {
            let mut guard = self.inner.borrow_mut();
            guard.cc_cfg = cc.clone();
            guard.anim_cfg = config.animations.clone();
            guard.close_on_backdrop_click = common.close_on_backdrop_click;
            guard.close_on_escape = common.close_on_escape;
            let reorder = guard.last_sections_order != cc.sections_order;
            if reorder {
                guard.last_sections_order = cc.sections_order.clone();
            }
            (
                guard.anim_box.clone(),
                guard.card.clone(),
                guard.power_btn.clone(),
                guard.tiles_wrap.clone(),
                guard.sliders_wrap.clone(),
                guard.vol_row.clone(),
                guard.vol_scale.clone(),
                guard.mic_row.clone(),
                guard.bright_row.clone(),
                guard.sinks_box.clone(),
                guard.sources_box.clone(),
                guard.power_wrap.clone(),
                guard.battery_row.clone(),
                guard.profiles_row.clone(),
                guard.media_wrap.clone(),
                guard.last_sinks.len() > 1,
                guard.last_sources.len() > 1,
                guard.brightness_available,
                guard.battery_present,
                guard.profiles_available,
                guard.media_available,
                reorder,
            )
        };
        let item_anim = config.animations.resolve_stagger_item();
        for w in [&tiles_wrap, &sliders_wrap, &power_wrap, &media_wrap] {
            w.set_panel_anim(item_anim.clone());
        }

        vol_scale.set_range(0.0, f64::from(cc.volume_max_percent));
        power_btn.set_visible(cc.show_session_button);
        tiles_wrap.set_visible(cc.show_quick_tiles);
        vol_row.set_visible(cc.show_volume_slider);
        mic_row.set_visible(cc.show_mic_slider);
        let show_bright = cc.show_brightness_slider && bright_avail;
        bright_row.set_visible(show_bright);
        sinks_box.set_visible(cc.show_sink_switcher && cc.show_volume_slider && has_sinks);
        sources_box.set_visible(cc.show_source_switcher && cc.show_mic_slider && has_sources);
        sliders_wrap.set_visible(cc.show_volume_slider || cc.show_mic_slider || show_bright);
        let show_bat = cc.show_battery_card && bat_present;
        let show_prof = cc.show_power_profiles && prof_avail;
        battery_row.set_visible(show_bat);
        profiles_row.set_visible(show_prof);
        power_wrap.set_visible(show_bat || show_prof);
        media_wrap.set_visible(cc.show_media_card && media_avail);

        if reorder_sections {
            let order_list = if cc.sections_order.is_empty() {
                vec![
                    "quick_tiles".to_owned(),
                    "sliders".to_owned(),
                    "power_profiles".to_owned(),
                    "media".to_owned(),
                ]
            } else {
                cc.sections_order.clone()
            };
            let lookup = |name: &str| -> Option<&AnimBox> {
                match name {
                    "quick_tiles" => Some(&tiles_wrap),
                    "sliders" => Some(&sliders_wrap),
                    "power_profiles" | "battery" => Some(&power_wrap),
                    "media" => Some(&media_wrap),
                    _ => None,
                }
            };
            for sec in &order_list {
                if let Some(w) = lookup(sec) {
                    card.reorder_child_after(w, card.last_child().as_ref());
                }
            }
        }

        let panel_anim = config.animations.resolve_panel(
            "control_center",
            config.bar.position == BarPosition::Bottom || cc.anchor.is_bottom(),
            cc.anchor.origin_x(),
        );
        crate::ui::apply_anim_overlay_layout(
            &anim_box,
            &card,
            config.bar.position,
            cc.anchor,
            cc.width_px,
            common.edge_margin_px,
            common.gap_from_bar_px,
            panel_anim,
        );
    }

    pub fn open(&self, _bar_height: i32) {
        let (window, anim_box, stagger, anim_cfg, wraps, on_open_changed, audio_tx) = {
            let mut inner = self.inner.borrow_mut();
            if inner.is_open {
                return;
            }
            inner.is_open = true;
            let wraps = [
                inner.tiles_wrap.clone(),
                inner.sliders_wrap.clone(),
                inner.power_wrap.clone(),
                inner.media_wrap.clone(),
            ];
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                inner.stagger.clone(),
                inner.anim_cfg.clone(),
                wraps,
                Rc::clone(&inner.on_open_changed),
                inner.audio_tx.clone(),
            )
        };

        let _ = audio_tx.send_blocking(AudioCommand::Refresh);
        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_visible(true);
        on_open_changed(true);
        anim_box.open();

        let visible_wraps: Vec<AnimBox> = wraps
            .into_iter()
            .filter(|w| w.is_visible())
            .collect();
        stagger.reveal(
            &visible_wraps,
            &anim_cfg.stagger,
            anim_cfg.enabled,
            anim_cfg.reduce_motion,
        );
    }

    pub fn close(&self) {
        let (window, anim_box, stagger, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.is_open {
                return;
            }
            inner.is_open = false;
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

    pub fn update_wifi(&self, status: &WifiStatus) {
        let (tile, sub) = {
            let guard = self.inner.borrow();
            (guard.wifi_tile.clone(), guard.wifi_tile_sub.clone())
        };
        if !status.radio_enabled {
            tile.remove_css_class("active");
            sub.set_label("Off");
        } else if let Some(ssid) = &status.connected_ssid {
            tile.add_css_class("active");
            sub.set_label(ssid);
        } else {
            tile.remove_css_class("active");
            sub.set_label("Tidak terhubung");
        }
    }

    pub fn update_bluetooth(&self, state: &BluetoothState) {
        let (tile, sub) = {
            let guard = self.inner.borrow();
            (guard.bt_tile.clone(), guard.bt_tile_sub.clone())
        };
        if !state.available {
            tile.remove_css_class("active");
            sub.set_label("Tidak tersedia");
        } else if !state.powered {
            tile.remove_css_class("active");
            sub.set_label("Off");
        } else {
            tile.add_css_class("active");
            let connected: Vec<&str> = state
                .devices
                .iter()
                .filter(|d| d.connected)
                .map(|d| d.name.as_str())
                .collect();
            if let Some(first) = connected.first() {
                if connected.len() == 1 {
                    sub.set_label(first);
                } else {
                    sub.set_label(&format!("{} perangkat", connected.len()));
                }
            } else {
                sub.set_label("On");
            }
        }
    }

    pub fn update_audio(&self, state: &AudioState) {
        let (
            flag,
            vol_btn,
            vol_scale,
            vol_pct,
            vol_sync,
            mic_btn,
            mic_scale,
            mic_pct,
            mic_sync,
            sinks_box,
            sources_box,
            audio_tx,
            sinks_changed,
            sources_changed,
        ) = {
            let mut guard = self.inner.borrow_mut();
            let next_sinks: Vec<(String, String, bool)> = state
                .sinks
                .iter()
                .map(|s| (s.name.clone(), s.description.clone(), s.is_default))
                .collect();
            let s_changed = guard.last_sinks != next_sinks;
            if s_changed {
                guard.last_sinks = next_sinks;
            }
            let next_sources: Vec<(String, String, bool)> = state
                .sources
                .iter()
                .map(|s| (s.name.clone(), s.description.clone(), s.is_default))
                .collect();
            let src_changed = guard.last_sources != next_sources;
            if src_changed {
                guard.last_sources = next_sources;
            }
            (
                Rc::clone(&guard.updating_ui),
                guard.vol_mute_btn.clone(),
                guard.vol_scale.clone(),
                guard.vol_pct.clone(),
                Rc::clone(&guard.vol_sync),
                guard.mic_mute_btn.clone(),
                guard.mic_scale.clone(),
                guard.mic_pct.clone(),
                Rc::clone(&guard.mic_sync),
                guard.sinks_box.clone(),
                guard.sources_box.clone(),
                guard.audio_tx.clone(),
                s_changed,
                src_changed,
            )
        };

        flag.set(true);
        vol_btn.set_icon_name(volume_icon_name(state.volume, state.muted));
        if state.muted {
            vol_btn.add_css_class("muted");
        } else {
            vol_btn.remove_css_class("muted");
        }
        if !vol_sync.is_user_active() {
            vol_scale.set_value(f64::from(state.volume));
            vol_pct.set_label(&if state.muted {
                "Bisu".to_owned()
            } else {
                format!("{}%", state.volume)
            });
        }

        mic_btn.set_icon_name(if state.mic_muted {
            "microphone-sensitivity-muted-symbolic"
        } else {
            "audio-input-microphone-symbolic"
        });
        if state.mic_muted {
            mic_btn.add_css_class("muted");
        } else {
            mic_btn.remove_css_class("muted");
        }
        if !mic_sync.is_user_active() {
            mic_scale.set_value(f64::from(state.mic_volume));
            mic_pct.set_label(&if state.mic_muted {
                "Bisu".to_owned()
            } else {
                format!("{}%", state.mic_volume)
            });
        }
        flag.set(false);

        if sinks_changed {
            while let Some(child) = sinks_box.first_child() {
                sinks_box.remove(&child);
            }
            if state.sinks.len() > 1 {
                for sink in state.sinks.iter().take(4) {
                    let btn = gtk4::Button::builder()
                        .label(&sink.description)
                        .can_focus(false)
                        .focus_on_click(false)
                        .tooltip_text(&sink.description)
                        .css_classes(if sink.is_default {
                            vec!["cc-sink-chip", "active"]
                        } else {
                            vec!["cc-sink-chip"]
                        })
                        .build();
                    if let Some(lbl) = btn.child().and_then(|w| w.downcast::<gtk4::Label>().ok()) {
                        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                        lbl.set_max_width_chars(16);
                    }
                    let tx = audio_tx.clone();
                    let name = sink.name.clone();
                    btn.connect_clicked(move |_| {
                        let _ = tx.send_blocking(AudioCommand::SetDefaultSink(name.clone()));
                    });
                    sinks_box.append(&btn);
                }
                sinks_box.set_visible(
                    self.inner.borrow().cc_cfg.show_sink_switcher
                        && self.inner.borrow().cc_cfg.show_volume_slider,
                );
            } else {
                sinks_box.set_visible(false);
            }
        }

        if sources_changed {
            while let Some(child) = sources_box.first_child() {
                sources_box.remove(&child);
            }
            if state.sources.len() > 1 {
                for src in state.sources.iter().take(4) {
                    let btn = gtk4::Button::builder()
                        .label(&src.description)
                        .can_focus(false)
                        .focus_on_click(false)
                        .tooltip_text(&src.description)
                        .css_classes(if src.is_default {
                            vec!["cc-sink-chip", "active"]
                        } else {
                            vec!["cc-sink-chip"]
                        })
                        .build();
                    if let Some(lbl) = btn.child().and_then(|w| w.downcast::<gtk4::Label>().ok()) {
                        lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                        lbl.set_max_width_chars(16);
                    }
                    let tx = audio_tx.clone();
                    let name = src.name.clone();
                    btn.connect_clicked(move |_| {
                        let _ = tx.send_blocking(AudioCommand::SetDefaultSource(name.clone()));
                    });
                    sources_box.append(&btn);
                }
                sources_box.set_visible(
                    self.inner.borrow().cc_cfg.show_source_switcher
                        && self.inner.borrow().cc_cfg.show_mic_slider,
                );
            } else {
                sources_box.set_visible(false);
            }
        }
    }

    pub fn update_brightness(&self, state: &BrightnessState) {
        let (flag, sliders_wrap, row, scale, pct, sync, show_bright, show_any_slider) = {
            let mut guard = self.inner.borrow_mut();
            guard.brightness_available = state.available;
            let show_b = guard.cc_cfg.show_brightness_slider && state.available;
            let show_any =
                guard.cc_cfg.show_volume_slider || guard.cc_cfg.show_mic_slider || show_b;
            (
                Rc::clone(&guard.updating_ui),
                guard.sliders_wrap.clone(),
                guard.bright_row.clone(),
                guard.bright_scale.clone(),
                guard.bright_pct.clone(),
                Rc::clone(&guard.bright_sync),
                show_b,
                show_any,
            )
        };
        row.set_visible(show_bright);
        sliders_wrap.set_visible(show_any_slider);
        if !state.available || sync.is_user_active() {
            return;
        }
        flag.set(true);
        scale.set_value(f64::from(state.percent));
        pct.set_label(&format!("{}%", state.percent));
        flag.set(false);
    }

    pub fn update_battery(&self, state: &BatteryState) {
        let (wrap, row, icon, pct, sub, show_bat, show_card) = {
            let mut guard = self.inner.borrow_mut();
            guard.battery_present = state.present;
            let sb = guard.cc_cfg.show_battery_card && guard.battery_present;
            let sp = guard.cc_cfg.show_power_profiles && guard.profiles_available;
            (
                guard.power_wrap.clone(),
                guard.battery_row.clone(),
                guard.battery_icon.clone(),
                guard.battery_pct.clone(),
                guard.battery_sub.clone(),
                sb,
                sb || sp,
            )
        };
        row.set_visible(show_bat);
        let was_visible = wrap.is_visible();
        wrap.set_visible(show_card);
        if show_card && !was_visible {
            wrap.open();
        }
        if state.present {
            icon.set_icon_name(Some(state.icon_name()));
            pct.set_label(&format!("Baterai {}%", state.percent));
            sub.set_label(&state.summary_text());
        }
    }

    pub fn update_power_profiles(&self, state: &PowerProfileState) {
        let (wrap, row, buttons, show_prof, show_card) = {
            let mut guard = self.inner.borrow_mut();
            guard.profiles_available = state.available;
            let sb = guard.cc_cfg.show_battery_card && guard.battery_present;
            let sp = guard.cc_cfg.show_power_profiles && guard.profiles_available;
            (
                guard.power_wrap.clone(),
                guard.profiles_row.clone(),
                guard.profile_buttons.clone(),
                sp,
                sb || sp,
            )
        };
        row.set_visible(show_prof);
        let was_visible = wrap.is_visible();
        wrap.set_visible(show_card);
        if show_card && !was_visible {
            wrap.open();
        }
        if !state.available {
            return;
        }
        for (id, btn) in buttons {
            let supported = state.profiles.iter().any(|p| p == &id);
            btn.set_visible(supported);
            if state.active == id {
                btn.add_css_class("active");
            } else {
                btn.remove_css_class("active");
            }
        }
    }

    pub fn update_media(&self, state: &MediaState) {
        let (wrap, art_wrap, art_pic, player, title, artist, play_btn, show_card, show_art, art_changed) = {
            let mut guard = self.inner.borrow_mut();
            guard.media_available = state.available;
            let sc = guard.cc_cfg.show_media_card && state.available;
            let sa = guard.cc_cfg.show_media_album_art
                && !state.art_url.is_empty()
                && std::path::Path::new(&state.art_url).is_file();
            let changed = guard.last_art_path != state.art_url;
            if changed {
                guard.last_art_path = state.art_url.clone();
            }
            (
                guard.media_wrap.clone(),
                guard.media_art_wrap.clone(),
                guard.media_art.clone(),
                guard.media_player.clone(),
                guard.media_title.clone(),
                guard.media_artist.clone(),
                guard.media_play_btn.clone(),
                sc,
                sa,
                changed,
            )
        };
        let was_visible = wrap.is_visible();
        wrap.set_visible(show_card);
        if show_card && !was_visible {
            wrap.open();
        }
        if !state.available {
            return;
        }
        if show_art {
            if art_changed || art_pic.paintable().is_none() {
                if let Some(tex) =
                    load_square_cover_texture(std::path::Path::new(&state.art_url), MEDIA_ART_SIZE)
                {
                    art_pic.set_paintable(Some(&tex));
                    art_wrap.set_visible(true);
                } else {
                    art_pic.set_paintable(None::<&gdk::Paintable>);
                    art_wrap.set_visible(false);
                }
            } else {
                art_wrap.set_visible(true);
            }
        } else {
            art_wrap.set_visible(false);
            if art_changed {
                art_pic.set_paintable(None::<&gdk::Paintable>);
            }
        }
        player.set_label(&state.player_name);
        let title_text = if state.title.is_empty() {
            "Tidak ada media diputar"
        } else {
            &state.title
        };
        title.set_label(title_text);
        artist.set_label(&state.artist);
        artist.set_visible(!state.artist.is_empty());
        play_btn.set_icon_name(if state.playing {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        });
    }
}

fn build_quick_tile(icon_name: &str, title: &str, subtitle: &str) -> (gtk4::Box, gtk4::Label) {
    let chip = gtk4::Box::builder()
        .width_request(34)
        .height_request(34)
        .hexpand(false)
        .vexpand(false)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .css_classes(["cc-tile-chip"])
        .build();
    let icon = gtk4::Image::builder()
        .icon_name(icon_name)
        .pixel_size(16)
        .width_request(34)
        .height_request(34)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    chip.append(&icon);

    let text_col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(1)
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .build();

    let title_lbl = gtk4::Label::builder()
        .label(title)
        .halign(gtk4::Align::Start)
        .xalign(0.0)
        .css_classes(["cc-tile-title"])
        .build();

    let sub_lbl = gtk4::Label::builder()
        .label(subtitle)
        .halign(gtk4::Align::Start)
        .xalign(0.0)
        .width_chars(0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .css_classes(["cc-tile-sub"])
        .build();

    text_col.append(&title_lbl);
    text_col.append(&sub_lbl);

    let chevron = gtk4::Image::builder()
        .icon_name("go-next-symbolic")
        .pixel_size(14)
        .valign(gtk4::Align::Center)
        .css_classes(["cc-tile-chevron"])
        .build();

    let tile = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(10)
        .hexpand(true)
        .css_classes(["cc-tile"])
        .build();
    tile.set_cursor_from_name(Some("pointer"));
    tile.append(&chip);
    tile.append(&text_col);
    tile.append(&chevron);

    (tile, sub_lbl)
}

fn build_slider_row(
    icon_name: &str,
    tooltip: &str,
    min: f64,
    max: f64,
) -> (gtk4::Box, gtk4::Button, gtk4::Scale, gtk4::Label) {
    let btn = gtk4::Button::builder()
        .icon_name(icon_name)
        .can_focus(false)
        .focus_on_click(false)
        .tooltip_text(tooltip)
        .valign(gtk4::Align::Center)
        .css_classes(["icon-btn", "cc-slider-btn"])
        .build();

    let scale = gtk4::Scale::with_range(gtk4::Orientation::Horizontal, min, max, 1.0);
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.set_valign(gtk4::Align::Center);
    scale.add_css_class("cc-slider");

    let pct = gtk4::Label::builder()
        .label("0%")
        .width_chars(4)
        .xalign(1.0)
        .valign(gtk4::Align::Center)
        .css_classes(["cc-slider-val"])
        .build();

    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .hexpand(true)
        .css_classes(["cc-slider-row"])
        .build();
    row.append(&btn);
    row.append(&scale);
    row.append(&pct);

    (row, btn, scale, pct)
}

fn load_square_cover_texture(path: &std::path::Path, size_px: i32) -> Option<gdk::Texture> {
    let target = (size_px * 2).max(16);
    let (_, orig_w, orig_h) = gtk4::gdk_pixbuf::Pixbuf::file_info(path)?;
    if orig_w <= 0 || orig_h <= 0 {
        return None;
    }
    let scale = f64::from(target) / f64::from(orig_w.min(orig_h));
    let max_dim = f64::from(target * 4);
    let scaled_w = (f64::from(orig_w) * scale).round().clamp(1.0, max_dim) as i32;
    let scaled_h = (f64::from(orig_h) * scale).round().clamp(1.0, max_dim) as i32;
    let pixbuf =
        gtk4::gdk_pixbuf::Pixbuf::from_file_at_scale(path, scaled_w, scaled_h, true).ok()?;
    let pw = pixbuf.width();
    let ph = pixbuf.height();
    let side = pw.min(ph);
    if side <= 0 {
        return None;
    }
    let cropped = if pw == ph {
        pixbuf
    } else {
        pixbuf.new_subpixbuf((pw - side) / 2, (ph - side) / 2, side, side)
    };
    Some(gdk::Texture::for_pixbuf(&cropped))
}

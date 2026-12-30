use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::AnimBox;
use crate::config::{BarPosition, Config};
use crate::launcher::{self, AppEntry};

const CARD_WIDTH: i32 = 520;
const APPS_CACHE_TTL: Duration = Duration::from_secs(60);
const DEFERRED_CLEAR_SECS: u32 = 3;

struct LauncherInner {
    window: gtk4::ApplicationWindow,
    anim_box: AnimBox,
    card: gtk4::Box,
    search_entry: gtk4::Entry,
    list_scroll: gtk4::ScrolledWindow,
    list_box: gtk4::Box,
    meta_label: gtk4::Label,
    apps: Vec<AppEntry>,
    apps_loaded_at: Option<Instant>,
    frecency: HashMap<String, u32>,
    filtered: Vec<usize>,
    row_widgets: Vec<gtk4::Box>,
    selected_idx: usize,
    max_results: usize,
    icon_size_px: i32,
    show_descriptions: bool,
    show_exec_hint: bool,
    use_frecency: bool,
    show_icons: bool,
    close_on_backdrop_click: bool,
    close_on_escape: bool,
    cleanup_source: Option<glib::SourceId>,
    is_open: bool,
    on_open_changed: Rc<dyn Fn(bool)>,
}

/// Centered Soft Pastel Bento application launcher powered by `gio::AppInfo`
/// with fuzzy matching, keyboard navigation, and frecency ranking.
#[derive(Clone)]
pub struct LauncherPanel {
    inner: Rc<RefCell<LauncherInner>>,
}

impl LauncherPanel {
    pub fn new(app: &gtk4::Application, on_open_changed: impl Fn(bool) + 'static) -> Self {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(10)
            .width_request(CARD_WIDTH)
            .css_classes(["dropdown-card", "launcher-panel", "anim-managed"])
            .build();

        let search_row = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["launcher-search-row"])
            .build();

        let search_icon = gtk4::Image::builder()
            .icon_name("system-search-symbolic")
            .pixel_size(16)
            .css_classes(["launcher-search-icon"])
            .build();

        let search_entry = gtk4::Entry::builder()
            .placeholder_text("Cari aplikasi...")
            .hexpand(true)
            .css_classes(["launcher-search"])
            .build();

        let meta_label = gtk4::Label::builder()
            .label("")
            .valign(gtk4::Align::Center)
            .css_classes(["launcher-meta"])
            .build();

        search_row.append(&search_icon);
        search_row.append(&search_entry);
        search_row.append(&meta_label);
        card.append(&search_row);

        let list_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(6)
            .css_classes(["launcher-list"])
            .build();

        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .max_content_height(420)
            .propagate_natural_height(true)
            .css_classes(["wifi-scroll"])
            .child(&list_box)
            .build();
        card.append(&scroll);

        let anim_box = AnimBox::new();
        anim_box.set_hexpand(true);
        anim_box.set_halign(gtk4::Align::Center);
        anim_box.set_valign(gtk4::Align::Start);
        anim_box.set_child(Some(&card));

        let backdrop = gtk4::Box::builder()
            .hexpand(true)
            .vexpand(true)
            .css_classes(["picker-backdrop"])
            .build();
        backdrop.append(&anim_box);

        let window = gtk4::ApplicationWindow::builder()
            .application(app)
            .title("ashell-launcher")
            .css_classes(["ashell-launcher-window"])
            .child(&backdrop)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-launcher"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let inner = Rc::new(RefCell::new(LauncherInner {
            window: window.clone(),
            anim_box: anim_box.clone(),
            card: card.clone(),
            search_entry: search_entry.clone(),
            list_scroll: scroll,
            list_box,
            meta_label,
            apps: Vec::new(),
            apps_loaded_at: None,
            frecency: HashMap::new(),
            filtered: Vec::new(),
            row_widgets: Vec::new(),
            selected_idx: 0,
            max_results: 8,
            icon_size_px: 28,
            show_descriptions: true,
            show_exec_hint: false,
            use_frecency: true,
            show_icons: true,
            close_on_backdrop_click: true,
            close_on_escape: true,
            cleanup_source: None,
            is_open: false,
            on_open_changed: Rc::new(on_open_changed),
        }));

        let panel = Self { inner };

        {
            let p = panel.clone();
            search_entry.connect_changed(move |entry| {
                let query = entry.text().to_string();
                p.rebuild_results(&query);
            });
        }

        {
            let p = panel.clone();
            search_entry.connect_activate(move |_| {
                p.launch_selected();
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
                            g.filtered.clear();
                            g.row_widgets.clear();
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
        key_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let panel_key = panel.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                if !panel_key.inner.borrow().close_on_escape {
                    return glib::Propagation::Proceed;
                }
                panel_key.close();
                glib::Propagation::Stop
            }
            gdk::Key::Down | gdk::Key::Tab => {
                panel_key.move_selection(1);
                glib::Propagation::Stop
            }
            gdk::Key::Up | gdk::Key::ISO_Left_Tab => {
                panel_key.move_selection(-1);
                glib::Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                panel_key.launch_selected();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        window.add_controller(key_ctrl);

        panel
    }

    pub fn apply_config(&self, config: &Config) {
        let l = &config.panels.launcher;
        let common = &config.panels.common;
        let (anim_box, card, list_scroll, search_entry) = {
            let mut guard = self.inner.borrow_mut();
            guard.max_results = l.max_results;
            guard.icon_size_px = l.icon_size_px;
            guard.show_descriptions = l.show_descriptions;
            guard.show_exec_hint = l.show_exec_hint;
            guard.use_frecency = l.use_frecency;
            guard.show_icons = l.show_icons;
            guard.close_on_backdrop_click = common.close_on_backdrop_click;
            guard.close_on_escape = common.close_on_escape;
            (
                guard.anim_box.clone(),
                guard.card.clone(),
                guard.list_scroll.clone(),
                guard.search_entry.clone(),
            )
        };
        list_scroll.set_max_content_height(l.max_height_px);
        search_entry.set_placeholder_text(Some(&l.placeholder));
        let panel_anim = config.animations.resolve_panel(
            "launcher",
            config.bar.position == BarPosition::Bottom || l.anchor.is_bottom(),
            l.anchor.origin_x(),
        );
        crate::ui::apply_anim_overlay_layout(
            &anim_box,
            &card,
            config.bar.position,
            l.anchor,
            l.width_px,
            common.edge_margin_px,
            l.top_offset_px,
            panel_anim,
        );
    }

    pub fn open(&self, _bar_height: i32) {
        let needs_apps_reload = {
            let inner = self.inner.borrow();
            inner.apps.is_empty()
                || inner
                    .apps_loaded_at
                    .is_none_or(|t| t.elapsed() > APPS_CACHE_TTL)
        };
        let apps_opt = needs_apps_reload.then(launcher::load_apps);
        let frecency = launcher::load_frecency();

        let (window, anim_box, entry, needs_rebuild, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if inner.is_open {
                return;
            }
            inner.is_open = true;
            if let Some(src) = inner.cleanup_source.take() {
                src.remove();
            }
            if let Some(apps) = apps_opt {
                inner.apps = apps;
                inner.apps_loaded_at = Some(Instant::now());
            }
            inner.frecency = frecency;
            inner.selected_idx = 0;
            let needs_rebuild = needs_apps_reload || inner.row_widgets.is_empty() || !inner.search_entry.text().is_empty();
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                inner.search_entry.clone(),
                needs_rebuild,
                Rc::clone(&inner.on_open_changed),
            )
        };

        if !entry.text().is_empty() {
            entry.set_text("");
        }
        if needs_rebuild {
            self.rebuild_results("");
        }

        window.set_keyboard_mode(KeyboardMode::Exclusive);
        window.set_visible(true);
        on_open_changed(true);
        anim_box.open();

        let inner_weak = Rc::downgrade(&self.inner);
        glib::idle_add_local_once(move || {
            let Some(rc) = inner_weak.upgrade() else {
                return;
            };
            if rc.try_borrow().is_ok_and(|g| g.is_open) {
                entry.grab_focus();
            }
        });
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

    fn rebuild_results(&self, query: &str) {
        let (
            list_box,
            meta_label,
            matches,
            show_desc,
            show_exec_hint,
            show_icons,
            icon_size_px,
            entries_to_render,
        ) = {
            let Ok(mut guard) = self.inner.try_borrow_mut() else {
                return;
            };
            if !guard.is_open {
                return;
            }

            let use_frecency = guard.use_frecency;
            let mut scored: Vec<(usize, i32, u32)> = guard
                .apps
                .iter()
                .enumerate()
                .filter_map(|(idx, app)| {
                    let score = launcher::fuzzy_score(query, &app.name, &app.description)?;
                    let freq = if use_frecency {
                        guard.frecency.get(&app.id).copied().unwrap_or(0)
                    } else {
                        0
                    };
                    Some((idx, score, freq))
                })
                .collect();

            scored.sort_by(|a, b| {
                b.1.cmp(&a.1)
                    .then_with(|| b.2.cmp(&a.2))
                    .then_with(|| {
                        guard.apps[a.0]
                            .name
                            .to_lowercase()
                            .cmp(&guard.apps[b.0].name.to_lowercase())
                    })
            });

            let total_matches = scored.len();
            scored.truncate(guard.max_results);
            guard.filtered = scored.iter().map(|(i, _, _)| *i).collect();
            guard.selected_idx = 0;
            guard.row_widgets.clear();

            let entries: Vec<(usize, AppEntry)> = guard
                .filtered
                .iter()
                .enumerate()
                .map(|(row_pos, &app_idx)| (row_pos, guard.apps[app_idx].clone()))
                .collect();

            (
                guard.list_box.clone(),
                guard.meta_label.clone(),
                total_matches,
                guard.show_descriptions,
                guard.show_exec_hint,
                guard.show_icons,
                guard.icon_size_px,
                entries,
            )
        };

        meta_label.set_label(&format!("{matches}"));
        clear_box(&list_box);

        if entries_to_render.is_empty() {
            let empty = gtk4::Label::builder()
                .label("Aplikasi tidak ditemukan")
                .css_classes(["wifi-empty"])
                .build();
            list_box.append(&empty);
            return;
        }

        let mut built_rows = Vec::with_capacity(entries_to_render.len());
        for (row_pos, entry) in entries_to_render {
            let row = build_app_row(
                &entry,
                row_pos == 0,
                show_desc,
                show_exec_hint,
                show_icons,
                icon_size_px,
            );
            let p_click = self.clone();
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                p_click.launch_index(row_pos);
            });
            row.add_controller(click);
            list_box.append(&row);
            built_rows.push(row);
        }

        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.row_widgets = built_rows;
        }
    }

    fn move_selection(&self, delta: isize) {
        let rows_and_sel = {
            let Ok(mut guard) = self.inner.try_borrow_mut() else {
                return;
            };
            let len = guard.row_widgets.len();
            if len == 0 {
                return;
            }
            let next = (guard.selected_idx as isize + delta).rem_euclid(len as isize) as usize;
            guard.selected_idx = next;
            (guard.row_widgets.clone(), next)
        };

        for (i, row) in rows_and_sel.0.iter().enumerate() {
            if i == rows_and_sel.1 {
                row.add_css_class("selected");
            } else {
                row.remove_css_class("selected");
            }
        }
    }

    fn launch_selected(&self) {
        let sel = self.inner.try_borrow().map_or(0, |g| g.selected_idx);
        self.launch_index(sel);
    }

    fn launch_index(&self, row_pos: usize) {
        let (entry, frecency_snapshot) = {
            let Ok(mut guard) = self.inner.try_borrow_mut() else {
                return;
            };
            let Some(&app_idx) = guard.filtered.get(row_pos) else {
                return;
            };
            let Some(app) = guard.apps.get(app_idx).cloned() else {
                return;
            };
            let count = guard.frecency.entry(app.id.clone()).or_insert(0);
            *count = count.saturating_add(1);
            (app, guard.frecency.clone())
        };

        self.close();
        if let Err(err) = launcher::launch_app(&entry) {
            eprintln!("ashell: {err}");
        }
        std::thread::spawn(move || {
            let _ = launcher::save_frecency(&frecency_snapshot);
        });
    }
}

fn build_app_row(
    entry: &AppEntry,
    selected: bool,
    show_desc: bool,
    show_exec_hint: bool,
    show_icons: bool,
    icon_size_px: i32,
) -> gtk4::Box {
    let text_col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(2)
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .build();

    let name_lbl = gtk4::Label::builder()
        .label(&entry.name)
        .hexpand(true)
        .halign(gtk4::Align::Start)
        .xalign(0.0)
        .width_chars(0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .css_classes(["launcher-app-name"])
        .build();
    text_col.append(&name_lbl);

    if show_desc && !entry.description.trim().is_empty() {
        let desc_lbl = gtk4::Label::builder()
            .label(&entry.description)
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["launcher-app-desc"])
            .build();
        text_col.append(&desc_lbl);
    }

    if show_exec_hint {
        let exec_lbl = gtk4::Label::builder()
            .label(&entry.id)
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .width_chars(0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["launcher-exec-hint"])
            .build();
        text_col.append(&exec_lbl);
    }

    let row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(12)
        .hexpand(true)
        .css_classes(if selected {
            vec!["launcher-row", "selected"]
        } else {
            vec!["launcher-row"]
        })
        .build();
    row.set_cursor_from_name(Some("pointer"));
    if show_icons {
        let chip_sz = (icon_size_px + 12).max(28);
        let icon_chip = gtk4::Box::builder()
            .width_request(chip_sz)
            .height_request(chip_sz)
            .hexpand(false)
            .vexpand(false)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .css_classes(["launcher-icon-chip"])
            .build();

        let icon = match &entry.icon {
            Some(gicon) => gtk4::Image::builder()
                .gicon(gicon)
                .pixel_size(icon_size_px)
                .width_request(chip_sz)
                .height_request(chip_sz)
                .halign(gtk4::Align::Center)
                .valign(gtk4::Align::Center)
                .build(),
            None => gtk4::Image::builder()
                .icon_name("application-x-executable-symbolic")
                .pixel_size(icon_size_px)
                .width_request(chip_sz)
                .height_request(chip_sz)
                .halign(gtk4::Align::Center)
                .valign(gtk4::Align::Center)
                .build(),
        };
        icon_chip.append(&icon);
        row.append(&icon_chip);
    }
    row.append(&text_col);
    row
}

fn clear_box(container: &gtk4::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

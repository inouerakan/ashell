use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::AnimBox;
use crate::clipboard::{ClipboardCommand, ClipboardContent, ClipboardEntry, ClipboardEvent};
use crate::config::BarPosition;

const CARD_WIDTH: i32 = 380;
const THUMB_WIDTH: i32 = 72;
const THUMB_HEIGHT: i32 = 46;
const DEFERRED_CLEAR_SECS: u32 = 3;

struct ClipboardPanelInner {
    window: gtk4::ApplicationWindow,
    anim_box: AnimBox,
    card: gtk4::Box,
    meta_label: gtk4::Label,
    clear_btn: gtk4::Button,
    error_label: gtk4::Label,
    search_entry: gtk4::SearchEntry,
    list_scroll: gtk4::ScrolledWindow,
    list_box: gtk4::Box,
    empty_label: gtk4::Label,
    entries: Vec<ClipboardEntry>,
    // Bounded cache of tiny 72x46 thumbnail textures (pruned whenever entries change)
    // so reopening Clipboard never re-decodes full PNG screenshots on the UI thread.
    thumb_cache: HashMap<u64, gdk::Texture>,
    cmd_tx: async_channel::Sender<ClipboardCommand>,
    has_loaded: bool,
    list_dirty: bool,
    suppress_search: bool,
    cleanup_source: Option<glib::SourceId>,
    close_on_select: bool,
    preview_max_lines: i32,
    close_on_backdrop_click: bool,
    close_on_escape: bool,
    is_open: bool,
    on_open_changed: Rc<dyn Fn(bool)>,
}

#[derive(Clone)]
pub struct ClipboardPanel {
    inner: Rc<RefCell<ClipboardPanelInner>>,
}

impl ClipboardPanel {
    pub fn new(
        app: &gtk4::Application,
        cmd_tx: async_channel::Sender<ClipboardCommand>,
        on_open_changed: impl Fn(bool) + 'static,
    ) -> Self {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .width_request(CARD_WIDTH)
            .css_classes(["dropdown-card", "clipboard-panel", "anim-managed"])
            .build();

        let header = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["clipboard-header"])
            .build();

        let title_col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();

        let title = gtk4::Label::builder()
            .label("Clipboard")
            .halign(gtk4::Align::Start)
            .css_classes(["clipboard-title"])
            .build();

        let meta_label = gtk4::Label::builder()
            .halign(gtk4::Align::Start)
            .css_classes(["clipboard-meta"])
            .build();

        title_col.append(&title);
        title_col.append(&meta_label);

        let clear_btn = gtk4::Button::builder()
            .icon_name("edit-clear-all-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text("Hapus semua riwayat")
            .css_classes(["icon-btn", "clipboard-icon-btn"])
            .build();

        let close_btn = gtk4::Button::builder()
            .icon_name("window-close-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .valign(gtk4::Align::Center)
            .tooltip_text("Tutup (Esc)")
            .css_classes(["icon-btn", "clipboard-icon-btn"])
            .build();

        header.append(&title_col);
        header.append(&clear_btn);
        header.append(&close_btn);

        let error_label = gtk4::Label::builder()
            .halign(gtk4::Align::Fill)
            .xalign(0.0)
            .wrap(true)
            .visible(false)
            .css_classes(["clipboard-error"])
            .build();

        let search_entry = gtk4::SearchEntry::builder()
            .placeholder_text("Cari riwayat clipboard…")
            .css_classes(["clipboard-search"])
            .build();

        let list_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(8)
            .css_classes(["clipboard-list"])
            .build();

        let list_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(360)
            .css_classes(["clipboard-scroll"])
            .child(&list_box)
            .build();

        let empty_label = gtk4::Label::builder()
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .wrap(true)
            .visible(false)
            .css_classes(["clipboard-empty"])
            .build();

        card.append(&header);
        card.append(&error_label);
        card.append(&search_entry);
        card.append(&list_scroll);
        card.append(&empty_label);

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
            .title("ashell-clipboard")
            .css_classes(["ashell-clipboard-window"])
            .child(&backdrop)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-clipboard"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let inner = Rc::new(RefCell::new(ClipboardPanelInner {
            window: window.clone(),
            anim_box: anim_box.clone(),
            card: card.clone(),
            meta_label,
            clear_btn: clear_btn.clone(),
            error_label,
            search_entry: search_entry.clone(),
            list_scroll,
            list_box,
            empty_label,
            entries: Vec::new(),
            thumb_cache: HashMap::new(),
            cmd_tx,
            has_loaded: false,
            list_dirty: true,
            suppress_search: false,
            cleanup_source: None,
            close_on_select: true,
            preview_max_lines: 2,
            close_on_backdrop_click: true,
            close_on_escape: true,
            is_open: false,
            on_open_changed: Rc::new(on_open_changed),
        }));

        let panel = Self { inner };

        // Hide immediately once exit spring settles; defer widget clearing for 3s so rapid
        // spam toggling reuses the already-built list & GPU textures with zero stutter.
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
                if let Some(prev) = guard.cleanup_source.take() {
                    prev.remove();
                }
                let weak_clear = Rc::downgrade(&inner);
                let src = glib::timeout_add_seconds_local_once(DEFERRED_CLEAR_SECS, move || {
                    if let Some(rc) = weak_clear.upgrade() {
                        let search_to_clear = {
                            let Ok(mut g) = rc.try_borrow_mut() else {
                                return;
                            };
                            g.cleanup_source = None;
                            if g.is_open {
                                return;
                            }
                            clear_list_widgets(&g.list_box);
                            g.list_dirty = true;
                            g.suppress_search = true;
                            g.search_entry.clone()
                        };
                        search_to_clear.set_text("");
                        if let Ok(mut g) = rc.try_borrow_mut() {
                            g.suppress_search = false;
                        }
                    }
                });
                guard.cleanup_source = Some(src);
                guard.window.clone()
            };
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_visible(false);
        });

        let panel_for_clear = panel.clone();
        clear_btn.connect_clicked(move |_| {
            let guard = panel_for_clear.inner.borrow();
            let _ = guard.cmd_tx.send_blocking(ClipboardCommand::ClearAll);
        });

        let panel_for_close = panel.clone();
        close_btn.connect_clicked(move |_| {
            panel_for_close.close();
        });

        let panel_for_search = panel.clone();
        search_entry.connect_search_changed(move |_| {
            let should_render = panel_for_search
                .inner
                .try_borrow()
                .is_ok_and(|g| g.is_open && !g.suppress_search);
            if should_render {
                panel_for_search.render_list();
            }
        });

        // Pressing Enter in search copies the first matching entry and closes.
        let panel_for_activate = panel.clone();
        search_entry.connect_activate(move |_| {
            panel_for_activate.copy_first_match();
        });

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

        let key_ctrl = gtk4::EventControllerKey::new();
        let panel_for_key = panel.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape && panel_for_key.inner.borrow().close_on_escape {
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
        let clip = &config.panels.clipboard;
        let common = &config.panels.common;
        let (anim_box, card, list_scroll, search_entry) = {
            let mut guard = self.inner.borrow_mut();
            guard.close_on_select = clip.close_after_copy;
            guard.preview_max_lines = clip.preview_max_lines;
            guard.close_on_backdrop_click = common.close_on_backdrop_click;
            guard.close_on_escape = common.close_on_escape;
            guard.list_dirty = true;
            (
                guard.anim_box.clone(),
                guard.card.clone(),
                guard.list_scroll.clone(),
                guard.search_entry.clone(),
            )
        };
        search_entry.set_visible(clip.show_search_bar);
        let panel_anim = config.animations.resolve_panel(
            "clipboard",
            config.bar.position == BarPosition::Bottom || clip.anchor.is_bottom(),
            clip.anchor.origin_x(),
        );
        crate::ui::apply_anim_overlay_layout(
            &anim_box,
            &card,
            config.bar.position,
            clip.anchor,
            clip.width_px,
            common.edge_margin_px,
            common.gap_from_bar_px,
            panel_anim,
        );
        list_scroll.set_max_content_height(clip.max_list_height_px);
    }

    pub fn open(&self, _bar_height: i32) {
        let (window, anim_box, search_entry, cmd_tx, needs_refresh, needs_render, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if inner.is_open {
                return;
            }
            inner.is_open = true;
            inner.error_label.set_visible(false);
            if let Some(src) = inner.cleanup_source.take() {
                src.remove();
            }
            // Only ask the worker for a snapshot on the very first open; subsequent copies
            // arrive automatically via the event-driven `wl-paste --watch` monitor.
            let needs_refresh = !inner.has_loaded;
            let needs_render = inner.list_dirty || inner.list_box.first_child().is_none();
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                inner.search_entry.clone(),
                inner.cmd_tx.clone(),
                needs_refresh,
                needs_render,
                Rc::clone(&inner.on_open_changed),
            )
        };

        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_visible(true);
        on_open_changed(true);
        if needs_refresh {
            let _ = cmd_tx.send_blocking(ClipboardCommand::Refresh);
        }

        if needs_render {
            self.render_list();
        }
        anim_box.open();

        let inner_weak = Rc::downgrade(&self.inner);
        glib::idle_add_local_once(move || {
            let Some(inner) = inner_weak.upgrade() else {
                return;
            };
            if inner.try_borrow().is_ok_and(|g| g.is_open) {
                search_entry.grab_focus();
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

    pub fn handle_event(&self, event: ClipboardEvent) {
        match event {
            ClipboardEvent::HistoryUpdated(entries) => {
                let should_render = {
                    let mut inner = self.inner.borrow_mut();
                    inner.has_loaded = true;
                    let changed = inner.entries != entries;
                    if changed {
                        inner
                            .thumb_cache
                            .retain(|id, _| entries.iter().any(|e| e.id == *id));
                        inner.entries = entries;
                        inner.list_dirty = true;
                    }
                    inner.is_open && (changed || inner.list_dirty || inner.list_box.first_child().is_none())
                };
                if should_render {
                    self.render_list();
                }
            }
            ClipboardEvent::Copied => {
                let close = self.inner.borrow().close_on_select;
                if close {
                    self.close();
                }
            }
            ClipboardEvent::ActionError(message) => {
                let inner = self.inner.borrow();
                inner.error_label.set_text(&message);
                inner.error_label.set_visible(true);
            }
        }
    }

    fn copy_first_match(&self) {
        let inner = self.inner.borrow();
        let query = inner.search_entry.text().to_string().to_lowercase();
        let found = inner
            .entries
            .iter()
            .find(|e| entry_matches(e, &query))
            .map(|e| e.id);
        if let Some(id) = found {
            let _ = inner.cmd_tx.send_blocking(ClipboardCommand::CopyEntry(id));
        }
    }

    fn render_list(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.list_dirty = false;
        clear_list_widgets(&inner.list_box);

        let total = inner.entries.len();
        inner.clear_btn.set_sensitive(total > 0);
        inner.meta_label.set_text(&format!("{total} items"));

        let query = inner.search_entry.text().to_string().to_lowercase();
        let filtered: Vec<ClipboardEntry> = inner
            .entries
            .iter()
            .filter(|e| entry_matches(e, &query))
            .cloned()
            .collect();

        if filtered.is_empty() {
            inner.list_scroll.set_visible(false);
            let msg = if total == 0 {
                "Riwayat clipboard masih kosong"
            } else {
                "Tidak ada hasil yang cocok"
            };
            inner.empty_label.set_text(msg);
            inner.empty_label.set_visible(true);
            return;
        }

        inner.empty_label.set_visible(false);
        inner.list_scroll.set_visible(true);

        let cmd_tx = inner.cmd_tx.clone();
        let max_lines = inner.preview_max_lines;
        for entry in &filtered {
            let texture = if let ClipboardContent::Image { path, .. } = &entry.content {
                if let Some(cached) = inner.thumb_cache.get(&entry.id) {
                    Some(cached.clone())
                } else if let Ok(pixbuf) = gtk4::gdk_pixbuf::Pixbuf::from_file_at_scale(
                    path,
                    THUMB_WIDTH,
                    THUMB_HEIGHT,
                    true,
                ) {
                    let tex = gdk::Texture::for_pixbuf(&pixbuf);
                    inner.thumb_cache.insert(entry.id, tex.clone());
                    Some(tex)
                } else {
                    None
                }
            } else {
                None
            };
            let row = build_entry_row(entry, texture, max_lines, cmd_tx.clone());
            inner.list_box.append(&row);
        }
    }
}

fn entry_matches(entry: &ClipboardEntry, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    match &entry.content {
        ClipboardContent::Text { text } => text.to_lowercase().contains(query_lower),
        ClipboardContent::Image { mime, .. } => {
            "image gambar screenshot png webp jpg".contains(query_lower)
                || mime.to_lowercase().contains(query_lower)
        }
    }
}

fn build_entry_row(
    entry: &ClipboardEntry,
    texture: Option<gdk::Texture>,
    preview_max_lines: i32,
    cmd_tx: async_channel::Sender<ClipboardCommand>,
) -> gtk4::Box {
    let wrap = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(6)
        .css_classes(["clipboard-row"])
        .build();

    let content_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(10)
        .hexpand(true)
        .halign(gtk4::Align::Fill)
        .valign(gtk4::Align::Center)
        .build();

    match &entry.content {
        ClipboardContent::Text { text } => {
            let icon_chip = gtk4::Box::builder()
                .width_request(30)
                .height_request(30)
                .hexpand(false)
                .vexpand(false)
                .valign(gtk4::Align::Center)
                .halign(gtk4::Align::Center)
                .css_classes(["clipboard-icon-chip"])
                .build();
            let icon = gtk4::Image::builder()
                .icon_name("edit-copy-symbolic")
                .pixel_size(14)
                .width_request(30)
                .height_request(30)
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

            let preview = single_line_preview(text);
            let preview_lbl = gtk4::Label::builder()
                .label(&preview)
                .halign(gtk4::Align::Start)
                .xalign(0.0)
                .width_chars(0)
                .ellipsize(EllipsizeMode::End)
                .single_line_mode(preview_max_lines <= 1)
                .wrap(preview_max_lines > 1)
                .lines(preview_max_lines.max(1))
                .css_classes(["clipboard-preview"])
                .build();

            let meta_lbl = gtk4::Label::builder()
                .label(format!("Text • {} chars", text.chars().count()))
                .halign(gtk4::Align::Start)
                .xalign(0.0)
                .css_classes(["clipboard-item-meta"])
                .build();

            text_col.append(&preview_lbl);
            text_col.append(&meta_lbl);
            content_box.append(&icon_chip);
            content_box.append(&text_col);
        }
        ClipboardContent::Image { mime, bytes, .. } => {
            let thumb_wrap = gtk4::Box::builder()
                .overflow(gtk4::Overflow::Hidden)
                .halign(gtk4::Align::Start)
                .valign(gtk4::Align::Center)
                .width_request(THUMB_WIDTH)
                .height_request(THUMB_HEIGHT)
                .css_classes(["clipboard-thumb-wrap"])
                .build();
            let picture = gtk4::Picture::builder()
                .content_fit(gtk4::ContentFit::Cover)
                .can_shrink(true)
                .hexpand(false)
                .vexpand(false)
                .width_request(THUMB_WIDTH)
                .height_request(THUMB_HEIGHT)
                .build();
            if let Some(tex) = texture {
                picture.set_paintable(Some(&tex));
            }
            thumb_wrap.append(&picture);

            let text_col = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(2)
                .hexpand(true)
                .halign(gtk4::Align::Fill)
                .valign(gtk4::Align::Center)
                .build();

            let kind = mime
                .split('/')
                .nth(1)
                .unwrap_or("img")
                .to_ascii_uppercase();
            let preview_lbl = gtk4::Label::builder()
                .label(format!("Image ({kind})"))
                .halign(gtk4::Align::Start)
                .xalign(0.0)
                .css_classes(["clipboard-preview"])
                .build();
            let meta_lbl = gtk4::Label::builder()
                .label(format_bytes(*bytes))
                .halign(gtk4::Align::Start)
                .xalign(0.0)
                .css_classes(["clipboard-item-meta"])
                .build();

            text_col.append(&preview_lbl);
            text_col.append(&meta_lbl);
            content_box.append(&thumb_wrap);
            content_box.append(&text_col);
        }
    }

    let copy_area = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .hexpand(true)
        .halign(gtk4::Align::Fill)
        .tooltip_text("Salin ke clipboard")
        .css_classes(["clipboard-copy-btn"])
        .build();
    copy_area.set_cursor_from_name(Some("pointer"));
    copy_area.append(&content_box);

    let id = entry.id;
    let tx_copy = cmd_tx.clone();
    let click = gtk4::GestureClick::new();
    click.connect_released(move |_, _, _, _| {
        let _ = tx_copy.send_blocking(ClipboardCommand::CopyEntry(id));
    });
    copy_area.add_controller(click);

    let delete_btn = gtk4::Button::builder()
        .icon_name("edit-delete-symbolic")
        .can_focus(false)
        .focus_on_click(false)
        .valign(gtk4::Align::Center)
        .tooltip_text("Hapus item")
        .css_classes(["clipboard-delete-btn"])
        .build();

    delete_btn.connect_clicked(move |_| {
        let _ = cmd_tx.send_blocking(ClipboardCommand::DeleteEntry(id));
    });

    wrap.append(&copy_area);
    wrap.append(&delete_btn);
    wrap
}

fn single_line_preview(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", bytes / 1024)
    } else {
        format!("{bytes} B")
    }
}

fn clear_list_widgets(list_box: &gtk4::Box) {
    while let Some(child) = list_box.first_child() {
        list_box.remove(&child);
    }
}

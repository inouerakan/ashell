use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use gtk4::gdk;
use gtk4::glib;
use gtk4::graphene;
use gtk4::pango::EllipsizeMode;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use crate::anim::{AnimBox, SlidingIndicator, SpringParams};
use crate::config::BarPosition;
use crate::wallpaper::{
    PickerCommand, PickerEvent, WallpaperEntry, WallpaperFolder, WallpaperState, WorkerHandle,
};

const STACK_FADE_MS: u32 = 180;
const DEFERRED_CLEAR_SECS: u32 = 3;
const THUMB_FLUSH_BATCH: usize = 3;
const CARD_WIDTH: i32 = 720;
const DEFAULT_THUMB_HEIGHT: i32 = 112;

struct GridPage {
    flow: gtk4::FlowBox,
    tiles: HashMap<PathBuf, (gtk4::Picture, gtk4::Button, gtk4::Label)>,
}

impl GridPage {
    fn new() -> Self {
        let flow = gtk4::FlowBox::builder()
            .min_children_per_line(3)
            .max_children_per_line(3)
            .column_spacing(10)
            .row_spacing(10)
            .homogeneous(true)
            .hexpand(true)
            .selection_mode(gtk4::SelectionMode::None)
            .valign(gtk4::Align::Start)
            .css_classes(["wallpaper-grid"])
            .build();

        Self {
            flow,
            tiles: HashMap::new(),
        }
    }

    fn clear(&mut self) {
        while let Some(child) = self.flow.first_child() {
            self.flow.remove(&child);
        }
        self.tiles.clear();
    }
}

struct PickerInner {
    window: gtk4::ApplicationWindow,
    anim_box: AnimBox,
    card: gtk4::Box,
    meta_label: gtk4::Label,
    error_label: gtk4::Label,
    folder_scroll: gtk4::ScrolledWindow,
    folder_indicator: SlidingIndicator,
    folder_box: gtk4::Box,
    folder_buttons: HashMap<PathBuf, gtk4::Button>,
    stack: gtk4::Stack,
    scrolls: [gtk4::ScrolledWindow; 2],
    pages: [GridPage; 2],
    active_page: usize,
    empty_label: gtk4::Label,
    worker: WorkerHandle,
    state: WallpaperState,
    selected_folder: Option<PathBuf>,
    active_gen: u64,
    folders_gen: u64,
    stack_fade_ms: u32,
    thumb_height: i32,
    show_active_badge: bool,
    close_on_backdrop_click: bool,
    close_on_escape: bool,
    pending_thumbs: Vec<(u64, PathBuf, PathBuf)>,
    thumb_flush_scheduled: bool,
    expected_thumbs: usize,
    applied_thumbs: usize,
    cleanup_source: Option<glib::SourceId>,
    close_on_select: bool,
    is_open: bool,
    on_open_changed: Rc<dyn Fn(bool)>,
}

#[derive(Clone)]
pub struct WallpaperPicker {
    inner: Rc<RefCell<PickerInner>>,
}

impl WallpaperPicker {
    pub fn new(
        app: &gtk4::Application,
        worker: WorkerHandle,
        initial_state: WallpaperState,
        on_open_changed: impl Fn(bool) + 'static,
    ) -> Self {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .width_request(CARD_WIDTH)
            .css_classes(["dropdown-card", "picker-card", "wallpaper-picker", "anim-managed"])
            .build();

        let header = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["picker-header"])
            .build();

        let title = gtk4::Label::builder()
            .label("Wallpaper")
            .halign(gtk4::Align::Start)
            .css_classes(["picker-title"])
            .build();

        let meta_label = gtk4::Label::builder()
            .hexpand(true)
            .halign(gtk4::Align::Start)
            .ellipsize(EllipsizeMode::End)
            .css_classes(["picker-meta"])
            .build();

        let close_btn = gtk4::Button::builder()
            .icon_name("window-close-symbolic")
            .can_focus(false)
            .focus_on_click(false)
            .tooltip_text("Tutup (Esc)")
            .css_classes(["icon-btn", "picker-close"])
            .build();

        header.append(&title);
        header.append(&meta_label);
        header.append(&close_btn);

        let error_label = gtk4::Label::builder()
            .halign(gtk4::Align::Start)
            .wrap(true)
            .visible(false)
            .css_classes(["picker-error"])
            .build();

        let folder_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .spacing(6)
            .css_classes(["picker-folders"])
            .build();

        let folder_indicator = SlidingIndicator::new();
        folder_indicator.set_child(Some(&folder_box));

        let folder_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Automatic)
            .vscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .css_classes(["picker-folders-scroll"])
            .child(&folder_indicator)
            .build();

        let page_a = GridPage::new();
        let page_b = GridPage::new();

        let stack = gtk4::Stack::builder()
            .transition_type(gtk4::StackTransitionType::Crossfade)
            .transition_duration(STACK_FADE_MS)
            .vhomogeneous(false)
            .css_classes(["picker-stack"])
            .build();

        let scroll_a = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(332)
            .css_classes(["picker-scroll"])
            .child(&page_a.flow)
            .build();

        let scroll_b = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(332)
            .css_classes(["picker-scroll"])
            .child(&page_b.flow)
            .build();

        let empty_label = gtk4::Label::builder()
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .wrap(true)
            .css_classes(["picker-empty"])
            .build();

        stack.add_named(&scroll_a, Some("grid-0"));
        stack.add_named(&scroll_b, Some("grid-1"));
        stack.add_named(&empty_label, Some("empty"));

        card.append(&header);
        card.append(&error_label);
        card.append(&folder_scroll);
        card.append(&stack);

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
            .title("ashell-wallpaper-picker")
            .css_classes(["ashell-picker-window"])
            .child(&backdrop)
            .build();

        window.init_layer_shell();
        window.set_namespace(Some("ashell-picker"));
        window.set_layer(Layer::Overlay);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_exclusive_zone(0);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_visible(false);

        let selected_folder = initial_state.last_folder.clone();
        let inner = Rc::new(RefCell::new(PickerInner {
            window: window.clone(),
            anim_box: anim_box.clone(),
            card: card.clone(),
            meta_label,
            error_label,
            folder_scroll,
            folder_indicator,
            folder_box,
            folder_buttons: HashMap::new(),
            stack: stack.clone(),
            scrolls: [scroll_a, scroll_b],
            pages: [page_a, page_b],
            active_page: 0,
            empty_label,
            worker,
            state: initial_state,
            selected_folder,
            active_gen: 0,
            folders_gen: 0,
            stack_fade_ms: STACK_FADE_MS,
            thumb_height: DEFAULT_THUMB_HEIGHT,
            show_active_badge: true,
            close_on_backdrop_click: true,
            close_on_escape: true,
            pending_thumbs: Vec::new(),
            thumb_flush_scheduled: false,
            expected_thumbs: 0,
            applied_thumbs: 0,
            cleanup_source: None,
            close_on_select: false,
            is_open: false,
            on_open_changed: Rc::new(on_open_changed),
        }));

        let picker = Self { inner };

        // Flush queued thumbnail decodes once the opening spring finishes so JPEG decode
        // and GPU texture upload never stall the 144Hz open animation.
        {
            let p_open = picker.clone();
            anim_box.set_on_opened(move || {
                p_open.schedule_thumb_flush();
            });
        }

        // Free the previous folder's widgets and decoded textures right after crossfade completes.
        let inner_weak_stack = Rc::downgrade(&picker.inner);
        stack.connect_transition_running_notify(move |st| {
            if st.is_transition_running() {
                return;
            }
            if let Some(inner) = inner_weak_stack.upgrade()
                && let Ok(mut guard) = inner.try_borrow_mut()
            {
                let inactive = 1 - guard.active_page;
                guard.pages[inactive].clear();
            }
        });

        // Hide the overlay immediately once the exit spring settles, and defer freeing tile
        // widgets/textures for 3s so rapid spam toggling stays instant without re-decoding JPEGs.
        let inner_weak = Rc::downgrade(&picker.inner);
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
                guard.pending_thumbs.clear();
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
                            g.pages[0].clear();
                            g.pages[1].clear();
                            g.folder_buttons.clear();
                            while let Some(ch) = g.folder_box.first_child() {
                                g.folder_box.remove(&ch);
                            }
                            g.folder_indicator.reset();
                        }
                    }
                });
                guard.cleanup_source = Some(src);
                guard.window.clone()
            };
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_visible(false);
        });

        let picker_for_close = picker.clone();
        close_btn.connect_clicked(move |_| {
            picker_for_close.close();
        });

        // Clicking outside the dropdown card dismisses the picker.
        let click_outside = gtk4::GestureClick::new();
        let picker_for_backdrop = picker.clone();
        let card_ref = card.clone();
        let backdrop_ref = backdrop.clone();
        click_outside.connect_pressed(move |_, _, x, y| {
            if !picker_for_backdrop.inner.borrow().close_on_backdrop_click {
                return;
            }
            let inside_card = card_ref
                .compute_bounds(&backdrop_ref)
                .is_some_and(|bounds| bounds.contains_point(&graphene::Point::new(x as f32, y as f32)));
            if !inside_card {
                picker_for_backdrop.close();
            }
        });
        backdrop.add_controller(click_outside);

        // Pressing Escape dismisses the picker cleanly.
        let key_ctrl = gtk4::EventControllerKey::new();
        let picker_for_key = picker.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape && picker_for_key.inner.borrow().close_on_escape {
                picker_for_key.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(key_ctrl);

        picker
    }

    pub fn apply_config(&self, config: &crate::config::Config) {
        let wp = &config.panels.wallpaper;
        let common = &config.panels.common;
        let (anim_box, card, flows, scrolls, stack, folder_scroll, folder_indicator, folder_box) = {
            let mut guard = self.inner.borrow_mut();
            guard.close_on_select = wp.close_on_select;
            guard.show_active_badge = wp.show_active_badge;
            guard.close_on_backdrop_click = common.close_on_backdrop_click;
            guard.close_on_escape = common.close_on_escape;
            (
                guard.anim_box.clone(),
                guard.card.clone(),
                [guard.pages[0].flow.clone(), guard.pages[1].flow.clone()],
                [guard.scrolls[0].clone(), guard.scrolls[1].clone()],
                guard.stack.clone(),
                guard.folder_scroll.clone(),
                guard.folder_indicator.clone(),
                guard.folder_box.clone(),
            )
        };
        folder_scroll.set_visible(wp.show_folder_tabs);
        let thumb_height = wp.effective_thumb_height();

        let fade_ms = config.animations.effective_reveal_ms().min(STACK_FADE_MS);
        {
            let mut guard = self.inner.borrow_mut();
            guard.stack_fade_ms = fade_ms;
            guard.thumb_height = thumb_height;
            let active_path = guard.state.current_wallpaper.clone();
            for page in &guard.pages {
                for (path, (pic, _, badge)) in &page.tiles {
                    pic.set_size_request(-1, thumb_height);
                    badge.set_visible(
                        wp.show_active_badge && active_path.as_deref() == Some(path.as_path()),
                    );
                }
            }
        }
        stack.set_transition_duration(fade_ms);
        let panel_anim = config.animations.resolve_panel(
            "wallpaper",
            config.bar.position == BarPosition::Bottom || wp.anchor.is_bottom(),
            wp.anchor.origin_x(),
        );
        crate::ui::apply_anim_overlay_layout(
            &anim_box,
            &card,
            config.bar.position,
            wp.anchor,
            wp.width_px,
            common.edge_margin_px,
            common.gap_from_bar_px,
            panel_anim,
        );
        for flow in flows {
            flow.set_min_children_per_line(wp.columns);
            flow.set_max_children_per_line(wp.columns);
            flow.set_column_spacing(wp.tile_gap_px.max(0) as u32);
            flow.set_row_spacing(wp.tile_gap_px.max(0) as u32);
        }
        for scroll in scrolls {
            scroll.set_max_content_height(wp.max_height_px);
        }

        let ind_enabled = config.animations.enabled
            && !config.animations.reduce_motion
            && config.animations.workspace_indicator.enabled;
        let spring = config.animations.resolve_spring(
            Some(&config.animations.workspace_indicator.spring),
            SpringParams::snappy(),
        );
        folder_indicator.configure(
            ind_enabled,
            spring,
            config.animations.workspace_indicator.stretch,
            config.animations.speed_multiplier,
            config.geometry.radii.pill_px,
        );
        toggle_class(&folder_box, "has-sliding-indicator", ind_enabled);
    }

    pub fn open(&self, _bar_height: i32) {
        let (window, anim_box, cmd_tx, refresh_gen, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if inner.is_open {
                return;
            }
            inner.is_open = true;
            inner.error_label.set_visible(false);
            if let Some(src) = inner.cleanup_source.take() {
                src.remove();
            }
            // Reuse warm tiles immediately if reopened within the deferred cleanup window
            // and all thumbnails in the active folder have already been applied.
            let has_warm_grid = !inner.folder_buttons.is_empty()
                && !inner.pages[inner.active_page].tiles.is_empty()
                && inner.applied_thumbs >= inner.expected_thumbs;
            let refresh_gen = if has_warm_grid {
                None
            } else {
                let gen_id = inner.worker.current_gen.fetch_add(1, Ordering::Relaxed) + 1;
                inner.folders_gen = gen_id;
                inner.active_gen = gen_id;
                Some(gen_id)
            };
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                inner.worker.cmd_tx.clone(),
                refresh_gen,
                std::rc::Rc::clone(&inner.on_open_changed),
            )
        };

        window.set_keyboard_mode(KeyboardMode::OnDemand);
        window.set_visible(true);
        on_open_changed(true);
        if let Some(generation) = refresh_gen {
            let _ = cmd_tx.send_blocking(PickerCommand::RefreshFolders { generation });
        }
        anim_box.open();
    }

    pub fn close(&self) {
        let (window, anim_box, on_open_changed) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.is_open {
                return;
            }
            inner.is_open = false;
            inner.worker.current_gen.fetch_add(1, Ordering::Relaxed);
            (
                inner.window.clone(),
                inner.anim_box.clone(),
                std::rc::Rc::clone(&inner.on_open_changed),
            )
        };

        window.set_keyboard_mode(KeyboardMode::None);
        on_open_changed(false);
        anim_box.close();
    }

    pub fn handle_event(&self, event: PickerEvent) {
        match event {
            PickerEvent::FoldersLoaded {
                generation,
                pictures_dir,
                folders,
            } => self.on_folders_loaded(generation, pictures_dir, folders),
            PickerEvent::FolderImagesLoaded {
                generation,
                folder,
                entries,
            } => self.on_folder_images_loaded(generation, folder, entries),
            PickerEvent::ThumbnailReady {
                generation,
                path,
                thumb_path,
            } => self.on_thumbnail_ready(generation, path, thumb_path),
            PickerEvent::WallpaperApplied { path } => self.on_wallpaper_applied(path),
            PickerEvent::ApplyError { message } => self.on_apply_error(message),
        }
    }

    fn select_folder(&self, folder: PathBuf) {
        let (indicator, target_btn) = {
            let mut inner = self.inner.borrow_mut();
            let mut chosen: Option<gtk4::Button> = None;
            for (path, btn) in &inner.folder_buttons {
                let is_sel = path == &folder;
                toggle_class(btn, "selected", is_sel);
                if is_sel {
                    chosen = Some(btn.clone());
                }
            }

            inner.selected_folder = Some(folder.clone());
            inner.state.last_folder = Some(folder.clone());
            if let Err(err) = inner.state.save() {
                eprintln!("ashell: gagal menyimpan state wallpaper: {err}");
            }

            let next_gen = inner.worker.current_gen.fetch_add(1, Ordering::Relaxed) + 1;
            inner.active_gen = next_gen;
            let _ = inner.worker.cmd_tx.send_blocking(PickerCommand::LoadFolder {
                generation: next_gen,
                folder,
            });
            (inner.folder_indicator.clone(), chosen)
        };
        indicator.set_target(target_btn.as_ref(), false);
    }

    fn on_folders_loaded(
        &self,
        generation: u64,
        pictures_dir: Option<PathBuf>,
        folders: Vec<WallpaperFolder>,
    ) {
        let folder_to_load: Option<PathBuf>;
        let (indicator, selected_btn) = {
            let mut inner = self.inner.borrow_mut();
            if !inner.is_open || generation != inner.folders_gen {
                return;
            }
            while let Some(child) = inner.folder_box.first_child() {
                inner.folder_box.remove(&child);
            }
            inner.folder_buttons.clear();
            inner.folder_indicator.reset();

            if folders.is_empty() {
                let message = match pictures_dir {
                    Some(dir) => format!("Belum ada folder di {}", dir.display()),
                    None => "Folder Pictures tidak ditemukan".to_owned(),
                };
                inner.meta_label.set_text("");
                inner.empty_label.set_text(&message);
                inner.stack.set_visible_child_name("empty");
                return;
            }

            let target = inner
                .selected_folder
                .as_ref()
                .filter(|sel| folders.iter().any(|f| &f.path == *sel))
                .cloned()
                .unwrap_or_else(|| folders[0].path.clone());

            let mut target_btn = None;
            for folder in &folders {
                let chip_content = gtk4::Box::builder()
                    .orientation(gtk4::Orientation::Horizontal)
                    .spacing(6)
                    .build();
                let name_lbl = gtk4::Label::builder()
                    .label(&folder.name)
                    .css_classes(["folder-chip-name"])
                    .build();
                let count_lbl = gtk4::Label::builder()
                    .label(folder.image_count.to_string())
                    .css_classes(["folder-chip-count"])
                    .build();
                chip_content.append(&name_lbl);
                chip_content.append(&count_lbl);

                let button = gtk4::Button::builder()
                    .can_focus(false)
                    .focus_on_click(false)
                    .css_classes(["folder-chip"])
                    .child(&chip_content)
                    .build();

                if folder.path == target {
                    button.add_css_class("selected");
                    target_btn = Some(button.clone());
                }

                let picker_clone = self.clone();
                let path_clone = folder.path.clone();
                button.connect_clicked(move |_| {
                    picker_clone.select_folder(path_clone.clone());
                });

                inner.folder_box.append(&button);
                inner.folder_buttons.insert(folder.path.clone(), button);
            }

            inner.selected_folder = Some(target.clone());
            folder_to_load = Some(target);
            (inner.folder_indicator.clone(), target_btn)
        };
        indicator.set_target(selected_btn.as_ref(), true);

        if let Some(folder) = folder_to_load {
            let mut inner = self.inner.borrow_mut();
            let next_gen = inner.worker.current_gen.fetch_add(1, Ordering::Relaxed) + 1;
            inner.active_gen = next_gen;
            let _ = inner.worker.cmd_tx.send_blocking(PickerCommand::LoadFolder {
                generation: next_gen,
                folder,
            });
        }
    }

    fn on_folder_images_loaded(
        &self,
        generation: u64,
        folder: PathBuf,
        entries: Vec<WallpaperEntry>,
    ) {
        let mut inner = self.inner.borrow_mut();
        if generation != inner.active_gen {
            return;
        }

        let folder_name = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Pictures".to_owned());

        if entries.is_empty() {
            inner.meta_label.set_text(&format!("{folder_name} · 0 gambar"));
            inner
                .empty_label
                .set_text("Belum ada gambar di folder ini");
            inner.stack.set_visible_child_name("empty");
            return;
        }

        inner
            .meta_label
            .set_text(&format!("{folder_name} · {} gambar", entries.len()));

        let next_page = 1 - inner.active_page;
        let had_visible_grid = !inner.pages[inner.active_page].tiles.is_empty();
        let current_wallpaper = inner.state.current_wallpaper.clone();
        let cmd_tx = inner.worker.cmd_tx.clone();
        let error_label = inner.error_label.clone();
        let thumb_height = inner.thumb_height;

        inner.pending_thumbs.clear();
        inner.expected_thumbs = entries.len();
        inner.applied_thumbs = 0;
        inner.pages[next_page].clear();

        for entry in entries {
            let is_active = current_wallpaper.as_deref() == Some(entry.path.as_path());
            let (button, picture, active_badge) = build_tile(
                &entry,
                is_active,
                thumb_height,
                cmd_tx.clone(),
                error_label.clone(),
            );
            active_badge.set_visible(is_active && inner.show_active_badge);
            inner.pages[next_page].flow.insert(&button, -1);
            inner.pages[next_page]
                .tiles
                .insert(entry.path, (picture, button, active_badge));
        }

        inner.active_page = next_page;
        // Skip Stack crossfade on initial open so GPU never double-blends Stack + AnimBox.
        if had_visible_grid && !inner.anim_box.is_animating() {
            inner.stack.set_transition_duration(inner.stack_fade_ms);
        } else {
            inner.stack.set_transition_duration(0);
        }
        let page_name = if next_page == 0 { "grid-0" } else { "grid-1" };
        inner.stack.set_visible_child_name(page_name);
        if inner.stack.transition_duration() == 0 {
            inner.pages[1 - next_page].clear();
        }
    }

    fn on_thumbnail_ready(&self, generation: u64, path: PathBuf, thumb_path: PathBuf) {
        let should_flush = {
            let mut inner = self.inner.borrow_mut();
            if !inner.is_open || generation != inner.active_gen {
                return;
            }
            inner.pending_thumbs.push((generation, path, thumb_path));
            !inner.anim_box.is_animating() && !inner.thumb_flush_scheduled
        };
        if should_flush {
            self.schedule_thumb_flush();
        }
    }

    fn schedule_thumb_flush(&self) {
        {
            let mut inner = self.inner.borrow_mut();
            if inner.thumb_flush_scheduled || inner.pending_thumbs.is_empty() || !inner.is_open {
                return;
            }
            inner.thumb_flush_scheduled = true;
        }

        let picker = self.clone();
        glib::idle_add_local_once(move || {
            let (batch, still_pending) = {
                let mut inner = picker.inner.borrow_mut();
                inner.thumb_flush_scheduled = false;
                if !inner.is_open || inner.anim_box.is_animating() {
                    return;
                }
                let take = inner.pending_thumbs.len().min(THUMB_FLUSH_BATCH);
                let batch: Vec<_> = inner.pending_thumbs.drain(..take).collect();
                (batch, !inner.pending_thumbs.is_empty())
            };

            {
                let mut inner = picker.inner.borrow_mut();
                let active_gen = inner.active_gen;
                let active_page = inner.active_page;
                for (generation, path, thumb_path) in batch {
                    if generation != active_gen {
                        continue;
                    }
                    if let Some((picture, _, _)) = inner.pages[active_page].tiles.get(&path) {
                        picture.set_filename(Some(&thumb_path));
                        inner.applied_thumbs = inner.applied_thumbs.saturating_add(1);
                    }
                }
            }

            if still_pending {
                picker.schedule_thumb_flush();
            }
        });
    }

    fn on_wallpaper_applied(&self, path: PathBuf) {
        let should_close = {
            let mut inner = self.inner.borrow_mut();
            inner.error_label.set_visible(false);
            inner.state.current_wallpaper = Some(path.clone());
            if let Err(err) = inner.state.save() {
                eprintln!("ashell: gagal menyimpan state wallpaper: {err}");
            }
            let show_badge = inner.show_active_badge;
            for page in &inner.pages {
                for (entry_path, (_, button, badge)) in &page.tiles {
                    let is_active = entry_path == &path;
                    toggle_class(button, "active", is_active);
                    badge.set_visible(is_active && show_badge);
                }
            }
            inner.close_on_select && inner.is_open
        };
        if should_close {
            self.close();
        }
    }

    fn on_apply_error(&self, message: String) {
        let inner = self.inner.borrow();
        inner.error_label.set_text(&message);
        inner.error_label.set_visible(true);
    }
}

fn build_tile(
    entry: &WallpaperEntry,
    is_active: bool,
    thumb_height: i32,
    cmd_tx: async_channel::Sender<PickerCommand>,
    error_label: gtk4::Label,
) -> (gtk4::Button, gtk4::Picture, gtk4::Label) {
    let thumb_wrap = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .overflow(gtk4::Overflow::Hidden)
        .css_classes(["wallpaper-thumb-wrap"])
        .build();

    let picture = gtk4::Picture::builder()
        .content_fit(gtk4::ContentFit::Cover)
        .can_shrink(true)
        .hexpand(true)
        .height_request(thumb_height)
        .css_classes(["wallpaper-thumb"])
        .build();
    thumb_wrap.append(&picture);

    let active_badge = gtk4::Label::builder()
        .label("Active")
        .halign(gtk4::Align::End)
        .valign(gtk4::Align::Start)
        .margin_top(6)
        .margin_end(6)
        .visible(is_active)
        .css_classes(["wallpaper-active-badge"])
        .build();

    let thumb_overlay = gtk4::Overlay::builder().child(&thumb_wrap).build();
    thumb_overlay.add_overlay(&active_badge);

    let name_label = gtk4::Label::builder()
        .label(&entry.name)
        .single_line_mode(true)
        .width_chars(0)
        .ellipsize(EllipsizeMode::End)
        .halign(gtk4::Align::Start)
        .css_classes(["wallpaper-name"])
        .build();

    let content = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(5)
        .build();
    content.append(&thumb_overlay);
    content.append(&name_label);

    let button = gtk4::Button::builder()
        .can_focus(false)
        .focus_on_click(false)
        .tooltip_text(entry.path.to_string_lossy().as_ref())
        .css_classes(["wallpaper-tile"])
        .child(&content)
        .build();

    if is_active {
        button.add_css_class("active");
    }

    let path = entry.path.clone();
    button.connect_clicked(move |_| {
        error_label.set_visible(false);
        let _ = cmd_tx.send_blocking(PickerCommand::ApplyWallpaper {
            path: path.clone(),
            report_error: true,
        });
    });

    (button, picture, active_badge)
}

fn toggle_class(widget: &impl IsA<gtk4::Widget>, class: &str, enabled: bool) {
    if enabled {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

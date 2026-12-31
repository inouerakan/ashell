use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;

use async_channel::Sender;

use crate::clipboard::{ClipboardCommand, ClipboardContent, ClipboardEntry};
use crate::launcher::{self, AppEntry};
use crate::services::ServiceKind;
use crate::ui::overlay::OverlayCoordinator;
use crate::wallpaper::{PickerCommand, WallpaperEntry, WallpaperFolder, WorkerHandle};
use crate::wifi::{WifiCommand, WifiEvent, WifiHandle};

use super::state_bus::StateBus;
use super::value::Value;

const LAUNCHER_MAX_RESULTS: usize = 20;

// ─── 1. Headless App Launcher Controller ─────────────────────────────────────

#[derive(Default)]
struct LauncherState {
    loaded: bool,
    apps: Vec<AppEntry>,
    frecency: HashMap<String, u32>,
    query: String,
    selected_index: usize,
    filtered_ids: Vec<String>,
}

#[derive(Clone)]
pub struct LauncherController {
    bus: StateBus,
    overlays: OverlayCoordinator,
    inner: Rc<RefCell<LauncherState>>,
}

impl LauncherController {
    pub fn new(bus: StateBus, overlays: OverlayCoordinator) -> Self {
        let ctrl = Self {
            bus,
            overlays,
            inner: Rc::new(RefCell::new(LauncherState::default())),
        };
        ctrl.bus.set("launcher.query", "");
        ctrl.bus.set("launcher.selected_index", 0i64);
        ctrl.bus.set("launcher.results", Value::List(Vec::new()));
        ctrl
    }

    pub fn ensure_loaded(&self) {
        let needs_load = !self.inner.borrow().loaded;
        if needs_load {
            let apps = launcher::load_apps();
            let frecency = launcher::load_frecency();
            {
                let mut g = self.inner.borrow_mut();
                g.apps = apps;
                g.frecency = frecency;
                g.loaded = true;
            }
            self.recompute();
        }
    }

    pub fn set_query(&self, query: &str) {
        self.ensure_loaded();
        {
            let mut g = self.inner.borrow_mut();
            g.query = query.to_owned();
            g.selected_index = 0;
        }
        self.recompute();
    }

    pub fn move_selection(&self, delta: i64) {
        let next = {
            let mut g = self.inner.borrow_mut();
            let len = g.filtered_ids.len();
            if len == 0 {
                g.selected_index = 0;
                0
            } else {
                let cur = g.selected_index as i64;
                let idx = (cur + delta).rem_euclid(len as i64) as usize;
                g.selected_index = idx;
                idx
            }
        };
        self.bus.set("launcher.selected_index", next as i64);
    }

    pub fn launch_selected(&self) -> Result<(), String> {
        self.ensure_loaded();
        let id = {
            let g = self.inner.borrow();
            g.filtered_ids.get(g.selected_index).cloned()
        };
        match id {
            Some(app_id) => self.launch(&app_id),
            None => Ok(()),
        }
    }

    pub fn launch(&self, id: &str) -> Result<(), String> {
        self.ensure_loaded();
        let (entry, frecency_snapshot) = {
            let mut g = self.inner.borrow_mut();
            let Some(app) = g.apps.iter().find(|a| a.id == id).cloned() else {
                return Err(format!("aplikasi '{id}' tidak ditemukan"));
            };
            *g.frecency.entry(app.id.clone()).or_insert(0) += 1;
            (app, g.frecency.clone())
        };
        launcher::launch_app(&entry)?;
        let _ = launcher::save_frecency(&frecency_snapshot);
        self.overlays.close_active();
        Ok(())
    }

    fn recompute(&self) {
        let (query, selected, ids, results) = {
            let mut g = self.inner.borrow_mut();
            let mut scored: Vec<(i32, &AppEntry)> = g
                .apps
                .iter()
                .filter_map(|app| {
                    let score = launcher::fuzzy_score(&g.query, &app.name, &app.description)?;
                    let boost = g.frecency.get(&app.id).copied().unwrap_or(0).min(50) as i32 * 4;
                    Some((score + boost, app))
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase())));
            scored.truncate(LAUNCHER_MAX_RESULTS);

            let mut ids = Vec::with_capacity(scored.len());
            let mut vals = Vec::with_capacity(scored.len());
            for (idx, (_, app)) in scored.into_iter().enumerate() {
                ids.push(app.id.clone());
                let mut m = BTreeMap::new();
                m.insert("id".to_owned(), Value::from(app.id.as_str()));
                m.insert("name".to_owned(), Value::from(app.name.as_str()));
                m.insert("description".to_owned(), Value::from(app.description.as_str()));
                let icon_name = app
                    .icon
                    .as_ref()
                    .map(|ic| gtk4::gio::prelude::IconExt::to_string(ic).map(|s| s.to_string()).unwrap_or_default())
                    .unwrap_or_default();
                m.insert("icon_name".to_owned(), Value::from(icon_name));
                m.insert("index".to_owned(), Value::from(idx as i64));
                vals.push(Value::Map(m));
            }
            if g.selected_index >= ids.len() {
                g.selected_index = 0;
            }
            let sel = g.selected_index;
            let q = g.query.clone();
            g.filtered_ids = ids.clone();
            (q, sel, ids, Value::List(vals))
        };
        let _ = ids;
        self.bus.set("launcher.query", query);
        self.bus.set("launcher.selected_index", selected as i64);
        self.bus.set("launcher.results", results);
    }

    pub fn register_actions(&self) {
        let c1 = self.clone();
        self.bus.register_action("launcher.set_query", move |args| {
            let q = args.first().map(Value::to_display_string).unwrap_or_default();
            c1.set_query(&q);
        });
        let c2 = self.clone();
        self.bus.register_action("launcher.move_selection", move |args| {
            let delta = args.first().and_then(Value::as_i64).unwrap_or(1);
            c2.move_selection(delta);
        });
        let c3 = self.clone();
        self.bus.register_action_checked("launcher.launch_selected", move |_| {
            c3.launch_selected()
        });
        let c4 = self.clone();
        self.bus.register_action_checked("launcher.launch", move |args| {
            let id = args
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "launcher.launch membutuhkan id aplikasi".to_owned())?;
            c4.launch(id)
        });
    }
}

// ─── 2. Headless Clipboard Controller ────────────────────────────────────────

#[derive(Default)]
struct ClipboardCtrlState {
    query: String,
    entries: Vec<ClipboardEntry>,
}

fn parse_u64_id(val: &Value) -> Option<u64> {
    match val {
        Value::String(s) => s.trim().parse::<u64>().ok(),
        Value::Int(i) if *i >= 0 => Some(*i as u64),
        _ => None,
    }
}

fn image_subtype_label(mime: &str) -> String {
    let raw = mime.strip_prefix("image/").unwrap_or(mime);
    let clean = raw.split(';').next().unwrap_or(raw).trim();
    if clean.is_empty() {
        "IMG".to_owned()
    } else {
        clean.to_ascii_uppercase()
    }
}

#[derive(Clone)]
pub struct ClipboardController {
    bus: StateBus,
    cmd_tx: Sender<ClipboardCommand>,
    ensure_service: Rc<dyn Fn(ServiceKind)>,
    overlays: OverlayCoordinator,
    inner: Rc<RefCell<ClipboardCtrlState>>,
}

impl ClipboardController {
    pub fn new(
        bus: StateBus,
        cmd_tx: Sender<ClipboardCommand>,
        ensure_service: Rc<dyn Fn(ServiceKind)>,
        overlays: OverlayCoordinator,
    ) -> Self {
        let ctrl = Self {
            bus,
            cmd_tx,
            ensure_service,
            overlays,
            inner: Rc::new(RefCell::new(ClipboardCtrlState::default())),
        };
        ctrl.bus.set("clipboard.query", "");
        ctrl.bus.set("clipboard.items", Value::List(Vec::new()));
        ctrl
    }

    pub fn refresh(&self) {
        (self.ensure_service)(ServiceKind::Clipboard);
        let _ = self.cmd_tx.send_blocking(ClipboardCommand::Refresh);
    }

    pub fn update_entries(&self, entries: Vec<ClipboardEntry>) {
        self.inner.borrow_mut().entries = entries;
        self.publish();
    }

    pub fn set_query(&self, query: &str) {
        self.inner.borrow_mut().query = query.to_owned();
        self.publish();
    }

    fn publish(&self) {
        let (query, items) = {
            let g = self.inner.borrow();
            let q = g.query.trim().to_lowercase();
            let list: Vec<Value> = g
                .entries
                .iter()
                .filter(|e| {
                    if q.is_empty() {
                        return true;
                    }
                    match &e.content {
                        ClipboardContent::Text { text } => text.to_lowercase().contains(&q),
                        ClipboardContent::Image { mime, .. } => {
                            mime.to_lowercase().contains(&q) || "image gambar".contains(&q)
                        }
                    }
                })
                .map(|e| {
                    let mut m = BTreeMap::new();
                    // Store 64-bit FNV-1a IDs as strings so values > i64::MAX never lose precision.
                    m.insert("id".to_owned(), Value::from(e.id.to_string()));
                    m.insert("timestamp".to_owned(), Value::from(e.copied_at));
                    match &e.content {
                        ClipboardContent::Text { text } => {
                            let preview = text
                                .lines()
                                .map(str::trim)
                                .filter(|l| !l.is_empty())
                                .collect::<Vec<_>>()
                                .join(" ");
                            let char_count = text.chars().count();
                            m.insert("title".to_owned(), Value::from(preview.as_str()));
                            m.insert("preview".to_owned(), Value::from(preview));
                            m.insert(
                                "meta".to_owned(),
                                Value::from(format!("Text • {char_count} chars")),
                            );
                            m.insert("kind".to_owned(), Value::from("text"));
                            m.insert("is_image".to_owned(), Value::Bool(false));
                            m.insert("image_path".to_owned(), Value::from(""));
                        }
                        ClipboardContent::Image { path, mime, bytes } => {
                            let kb = (bytes / 1024).max(1);
                            let subtype = image_subtype_label(mime);
                            m.insert(
                                "title".to_owned(),
                                Value::from(format!("Image ({subtype})")),
                            );
                            m.insert(
                                "preview".to_owned(),
                                Value::from(format!("Gambar ({mime}, {kb} KB)")),
                            );
                            m.insert("meta".to_owned(), Value::from(format!("{kb} KB")));
                            m.insert("kind".to_owned(), Value::from("image"));
                            m.insert("is_image".to_owned(), Value::Bool(true));
                            m.insert(
                                "image_path".to_owned(),
                                Value::from(path.to_string_lossy().into_owned()),
                            );
                        }
                    }
                    Value::Map(m)
                })
                .collect();
            (g.query.clone(), Value::List(list))
        };
        self.bus.set("clipboard.query", query);
        self.bus.set("clipboard.items", items);
    }

    pub fn register_actions(&self) {
        let c1 = self.clone();
        self.bus.register_action("clipboard.set_query", move |args| {
            let q = args.first().map(Value::to_display_string).unwrap_or_default();
            c1.set_query(&q);
        });
        let c2 = self.clone();
        self.bus.register_action_checked("clipboard.copy", move |args| {
            let id = args
                .first()
                .and_then(parse_u64_id)
                .ok_or_else(|| "clipboard.copy membutuhkan id item".to_owned())?;
            (c2.ensure_service)(ServiceKind::Clipboard);
            let _ = c2.cmd_tx.send_blocking(ClipboardCommand::CopyEntry(id));
            c2.overlays.close_active();
            Ok(())
        });
        let c3 = self.clone();
        self.bus.register_action_checked("clipboard.delete", move |args| {
            let id = args
                .first()
                .and_then(parse_u64_id)
                .ok_or_else(|| "clipboard.delete membutuhkan id item".to_owned())?;
            (c3.ensure_service)(ServiceKind::Clipboard);
            let _ = c3.cmd_tx.send_blocking(ClipboardCommand::DeleteEntry(id));
            Ok(())
        });
        let c4 = self.clone();
        self.bus.register_action("clipboard.clear", move |_| {
            (c4.ensure_service)(ServiceKind::Clipboard);
            let _ = c4.cmd_tx.send_blocking(ClipboardCommand::ClearAll);
        });
    }
}

// ─── 3. Headless Wallpaper Controller ────────────────────────────────────────

#[derive(Default)]
struct WallpaperCtrlState {
    folders: Vec<WallpaperFolder>,
    active_folder: String,
    active_path: String,
    items: Vec<WallpaperEntry>,
    thumbs: HashMap<PathBuf, PathBuf>,
}

#[derive(Clone)]
pub struct WallpaperController {
    bus: StateBus,
    worker: Rc<WorkerHandle>,
    ensure_service: Rc<dyn Fn(ServiceKind)>,
    inner: Rc<RefCell<WallpaperCtrlState>>,
}

impl WallpaperController {
    pub fn new(
        bus: StateBus,
        worker: Rc<WorkerHandle>,
        ensure_service: Rc<dyn Fn(ServiceKind)>,
        initial_active: Option<&Path>,
    ) -> Self {
        let active_path = initial_active
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ctrl = Self {
            bus,
            worker,
            ensure_service,
            inner: Rc::new(RefCell::new(WallpaperCtrlState {
                active_path: active_path.clone(),
                ..WallpaperCtrlState::default()
            })),
        };
        ctrl.bus.set("wallpaper.folders", Value::List(Vec::new()));
        ctrl.bus.set("wallpaper.active_folder", "");
        ctrl.bus.set("wallpaper.active_count", 0i64);
        ctrl.bus.set("wallpaper.active_path", active_path);
        ctrl.bus.set("wallpaper.items", Value::List(Vec::new()));
        ctrl
    }

    pub fn refresh_folders(&self) {
        (self.ensure_service)(ServiceKind::Wallpaper);
        let gen_id = self.worker.current_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self
            .worker
            .cmd_tx
            .send_blocking(PickerCommand::RefreshFolders { generation: gen_id });
    }

    pub fn set_folders(&self, folders: Vec<WallpaperFolder>) {
        let initial_folder = {
            let mut g = self.inner.borrow_mut();
            g.folders = folders;
            let first_opt = g.folders.first().map(|f| (f.name.clone(), f.path.clone()));
            if g.active_folder.is_empty()
                && let Some((name, path)) = first_opt
            {
                g.active_folder = name;
                Some(path)
            } else {
                None
            }
        };
        self.publish_folders();
        if let Some(folder) = initial_folder {
            let gen_id = self.worker.current_gen.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = self
                .worker
                .cmd_tx
                .send_blocking(PickerCommand::LoadFolder { generation: gen_id, folder });
        }
    }

    pub fn set_folder_images(&self, folder: &Path, entries: Vec<WallpaperEntry>) {
        {
            let mut g = self.inner.borrow_mut();
            if let Some(name) = folder.file_name().and_then(|s| s.to_str()) {
                g.active_folder = name.to_owned();
            }
            g.items = entries;
        }
        self.publish_folders();
        self.publish_items();
    }

    pub fn set_thumbnail(&self, path: &Path, thumb: &Path) {
        self.inner
            .borrow_mut()
            .thumbs
            .insert(path.to_path_buf(), thumb.to_path_buf());
        self.publish_items();
    }

    pub fn set_active_wallpaper(&self, path: &Path) {
        let s = path.to_string_lossy().into_owned();
        self.inner.borrow_mut().active_path = s.clone();
        self.bus.set("wallpaper.active_path", s);
        self.publish_items();
    }

    fn publish_folders(&self) {
        let (active, list) = {
            let g = self.inner.borrow();
            let list: Vec<Value> = g
                .folders
                .iter()
                .map(|f| {
                    let mut m = BTreeMap::new();
                    m.insert("name".to_owned(), Value::from(f.name.as_str()));
                    m.insert("count".to_owned(), Value::from(f.image_count));
                    m.insert("active".to_owned(), Value::Bool(f.name == g.active_folder));
                    Value::Map(m)
                })
                .collect();
            (g.active_folder.clone(), Value::List(list))
        };
        self.bus.set("wallpaper.active_folder", active);
        self.bus.set("wallpaper.folders", list);
    }

    fn publish_items(&self) {
        let (count, list) = {
            let g = self.inner.borrow();
            let vals: Vec<Value> = g
                .items
                .iter()
                .map(|e| {
                    let path_s = e.path.to_string_lossy().into_owned();
                    let thumb_s = g
                        .thumbs
                        .get(&e.path)
                        .map(|t| t.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let mut m = BTreeMap::new();
                    m.insert("path".to_owned(), Value::from(path_s.as_str()));
                    m.insert("name".to_owned(), Value::from(e.name.as_str()));
                    m.insert("thumb_path".to_owned(), Value::from(thumb_s));
                    m.insert("is_active".to_owned(), Value::Bool(path_s == g.active_path));
                    Value::Map(m)
                })
                .collect();
            (vals.len(), Value::List(vals))
        };
        self.bus.set("wallpaper.active_count", count);
        self.bus.set("wallpaper.items", list);
    }

    pub fn register_actions(&self) {
        let c1 = self.clone();
        self.bus.register_action_checked("wallpaper.set_folder", move |args| {
            let name = args
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "wallpaper.set_folder membutuhkan nama folder".to_owned())?;
            (c1.ensure_service)(ServiceKind::Wallpaper);
            let folder_path = {
                let mut g = c1.inner.borrow_mut();
                g.active_folder = name.to_owned();
                g.folders
                    .iter()
                    .find(|f| f.name == name)
                    .map(|f| f.path.clone())
            };
            c1.publish_folders();
            let gen_id = c1.worker.current_gen.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some(folder) = folder_path {
                let _ = c1
                    .worker
                    .cmd_tx
                    .send_blocking(PickerCommand::LoadFolder { generation: gen_id, folder });
            } else {
                let _ = c1
                    .worker
                    .cmd_tx
                    .send_blocking(PickerCommand::RefreshFolders { generation: gen_id });
            }
            Ok(())
        });

        let c2 = self.clone();
        self.bus.register_action_checked("wallpaper.apply", move |args| {
            let raw = args
                .first()
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "wallpaper.apply membutuhkan path gambar".to_owned())?;
            let path = PathBuf::from(raw);
            (c2.ensure_service)(ServiceKind::Wallpaper);
            let _ = c2.worker.cmd_tx.send_blocking(PickerCommand::ApplyWallpaper {
                path,
                report_error: true,
            });
            Ok(())
        });
    }
}

// ─── 4. Wi-Fi Headless Helpers (Password-Safe Handoff) ───────────────────────

pub fn publish_wifi_event(bus: &StateBus, event: &WifiEvent) {
    match event {
        WifiEvent::StatusChanged(status) => {
            super::bridge::publish_wifi_status(bus, status);
            if status.connected_ssid.is_some() {
                bus.set("wifi.connecting_ssid", "");
                bus.set("wifi.error", "");
            }
        }
        WifiEvent::NetworksUpdated { networks, .. } => {
            super::bridge::publish_wifi_networks(bus, networks);
        }
        WifiEvent::ActionResult { ok, message, .. } => {
            bus.set("wifi.connecting_ssid", "");
            if *ok {
                bus.set("wifi.error", "");
            } else {
                bus.set("wifi.error", message.as_deref().unwrap_or("gagal menyambungkan Wi-Fi"));
            }
        }
        WifiEvent::ScanStarted { .. } => {}
    }
}

/// Dispatches `wifi.connect(ssid[, password])` straight into the background `WifiHandle`
/// channel WITHOUT ever writing the password into `StateBus` or `shellie inspect`.
pub fn dispatch_wifi_connect(bus: &StateBus, wifi: &WifiHandle, args: &[Value]) -> Result<(), String> {
    let ssid = args
        .first()
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "wifi.connect membutuhkan SSID".to_owned())?;
    let password = args
        .get(1)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    bus.set("wifi.connecting_ssid", ssid);
    bus.set("wifi.error", "");
    let _ = wifi.cmd_tx.send_blocking(WifiCommand::Connect {
        ssid: ssid.to_owned(),
        password,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::ClipboardContent;

    #[test]
    fn wifi_connect_never_leaks_password_to_state_bus() {
        let bus = StateBus::new();
        let (wifi, _rx) = crate::wifi::create_wifi_lazy();
        let secret = "SuperSecretPassphrase!987";

        dispatch_wifi_connect(&bus, &wifi, &[Value::from("HomeWiFi"), Value::from(secret)])
            .unwrap();

        assert_eq!(bus.get("wifi.connecting_ssid"), Value::from("HomeWiFi"));
        assert_eq!(bus.get("wifi.error"), Value::from(""));

        for (k, v) in bus.snapshot() {
            assert!(
                !k.contains("password") && !v.to_display_string().contains(secret),
                "password leaked into StateBus key '{k}'"
            );
        }
    }

    #[test]
    fn clipboard_controller_filters_and_exposes_spec_fields() {
        let bus = StateBus::new();
        let (tx, rx) = async_channel::unbounded();
        let ov = OverlayCoordinator::new();
        let ctrl = ClipboardController::new(bus.clone(), tx, Rc::new(|_| {}), ov);
        ctrl.register_actions();

        ctrl.update_entries(vec![
            ClipboardEntry {
                id: 1,
                content: ClipboardContent::Text {
                    text: "hello\nworld".to_owned(),
                },
                copied_at: 100,
            },
            ClipboardEntry {
                id: 2,
                content: ClipboardContent::Image {
                    path: PathBuf::from("/tmp/shot.png"),
                    mime: "image/png".to_owned(),
                    bytes: 4096,
                },
                copied_at: 200,
            },
        ]);

        assert_eq!(bus.get("clipboard.items").as_list().unwrap().len(), 2);
        bus.dispatch("clipboard.set_query", &[Value::from("hello")]).unwrap();
        let filtered = bus.get("clipboard.items");
        let list = filtered.as_list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].get_dotted("preview"), Some(&Value::from("hello world")));
        assert_eq!(list[0].get_dotted("is_image"), Some(&Value::Bool(false)));

        bus.dispatch("clipboard.copy", &[Value::Int(1)]).unwrap();
        assert!(matches!(rx.try_recv().unwrap(), ClipboardCommand::CopyEntry(1)));
    }

    #[test]
    fn clipboard_controller_preserves_u64_ids_above_i64_max() {
        let bus = StateBus::new();
        let (tx, rx) = async_channel::unbounded();
        let ov = OverlayCoordinator::new();
        let ctrl = ClipboardController::new(bus.clone(), tx, Rc::new(|_| {}), ov);
        ctrl.register_actions();

        let big_id: u64 = 10_782_484_708_718_447_193;
        assert!(big_id > i64::MAX as u64);

        ctrl.update_entries(vec![ClipboardEntry {
            id: big_id,
            content: ClipboardContent::Image {
                path: PathBuf::from("/tmp/big.png"),
                mime: "image/png".to_owned(),
                bytes: 39 * 1024,
            },
            copied_at: 300,
        }]);

        let items = bus.get("clipboard.items");
        let first = &items.as_list().unwrap()[0];
        let id_val = first.get_dotted("id").unwrap().clone();
        assert_eq!(id_val, Value::from(big_id.to_string()));
        assert_eq!(first.get_dotted("title"), Some(&Value::from("Image (PNG)")));
        assert_eq!(first.get_dotted("meta"), Some(&Value::from("39 KB")));

        bus.dispatch("clipboard.copy", std::slice::from_ref(&id_val))
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            ClipboardCommand::CopyEntry(id) if id == big_id
        ));

        bus.dispatch("clipboard.delete", &[id_val]).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            ClipboardCommand::DeleteEntry(id) if id == big_id
        ));
    }

    #[test]
    fn wallpaper_controller_publishes_folders_and_items() {
        let bus = StateBus::new();
        let (worker, _lazy, _ev_rx) = crate::wallpaper::create_worker_lazy(Default::default());
        let worker = Rc::new(worker);
        let ctrl = WallpaperController::new(bus.clone(), worker, Rc::new(|_| {}), None);
        ctrl.set_folders(vec![WallpaperFolder {
            name: "Anime".to_owned(),
            path: PathBuf::from("/pics/Anime"),
            image_count: 2,
        }]);
        ctrl.set_folder_images(
            Path::new("/pics/Anime"),
            vec![WallpaperEntry {
                name: "sky.png".to_owned(),
                path: PathBuf::from("/pics/Anime/sky.png"),
            }],
        );
        ctrl.set_thumbnail(
            Path::new("/pics/Anime/sky.png"),
            Path::new("/cache/sky_thumb.png"),
        );
        ctrl.set_active_wallpaper(Path::new("/pics/Anime/sky.png"));

        assert_eq!(bus.get("wallpaper.active_folder"), Value::from("Anime"));
        assert_eq!(bus.get("wallpaper.active_count"), Value::Int(1));
        let folders = bus.get("wallpaper.folders");
        assert_eq!(
            folders.as_list().unwrap()[0].get_dotted("count"),
            Some(&Value::Int(2))
        );
        let items = bus.get("wallpaper.items");
        let first = &items.as_list().unwrap()[0];
        assert_eq!(first.get_dotted("thumb_path"), Some(&Value::from("/cache/sky_thumb.png")));
        assert_eq!(first.get_dotted("is_active"), Some(&Value::Bool(true)));
    }
}

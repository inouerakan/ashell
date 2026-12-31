pub mod types;

use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::gdk::{self, prelude::TextureExt};
use gtk4::gio::{self, prelude::*};
use gtk4::glib;

pub use types::{TrayItem, TrayMenuEntry, TrayPixmap};

const WATCHER_BUS: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
const DBUSMENU_IFACE: &str = "com.canonical.dbusmenu";

const WATCHER_XML: &str = r#"
<node>
  <interface name="org.kde.StatusNotifierWatcher">
    <method name="RegisterStatusNotifierItem">
      <arg type="s" name="service" direction="in"/>
    </method>
    <method name="RegisterStatusNotifierHost">
      <arg type="s" name="service" direction="in"/>
    </method>
    <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
    <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
    <property name="ProtocolVersion" type="i" access="read"/>
    <signal name="StatusNotifierItemRegistered">
      <arg type="s" name="service"/>
    </signal>
    <signal name="StatusNotifierItemUnregistered">
      <arg type="s" name="service"/>
    </signal>
    <signal name="StatusNotifierHostRegistered"/>
  </interface>
</node>
"#;

type TrayChangeCb = Rc<dyn Fn(&[TrayItem])>;

struct TrayInner {
    conn: Option<gio::DBusConnection>,
    _owner_id: Option<gio::OwnerId>,
    _reg_id: Option<gio::RegistrationId>,
    _subs: Vec<gio::SignalSubscription>,
    items: HashMap<String, TrayItem>,
    pixmap_files: HashMap<String, PathBuf>,
    on_change: TrayChangeCb,
}

/// Lightweight `org.kde.StatusNotifierWatcher` + `StatusNotifierItem` host on the GTK4 main loop.
#[derive(Clone)]
pub struct TrayHost {
    inner: Rc<RefCell<TrayInner>>,
}

impl TrayHost {
    pub fn new(enabled: bool, on_change: impl Fn(&[TrayItem]) + 'static) -> Self {
        let inner = Rc::new(RefCell::new(TrayInner {
            conn: None,
            _owner_id: None,
            _reg_id: None,
            _subs: Vec::new(),
            items: HashMap::new(),
            pixmap_files: HashMap::new(),
            on_change: Rc::new(on_change),
        }));

        let host = Self { inner };
        if enabled {
            host.start();
        }
        host
    }

    pub fn start(&self) {
        if self.inner.borrow()._owner_id.is_some() {
            return;
        }
        let Ok(node_info) = gio::DBusNodeInfo::for_xml(WATCHER_XML) else {
            return;
        };
        let Some(iface_info) = node_info.lookup_interface(WATCHER_BUS) else {
            return;
        };

        let host_acq = self.clone();
        let owner_id = gio::bus_own_name(
            gio::BusType::Session,
            WATCHER_BUS,
            gio::BusNameOwnerFlags::NONE,
            move |conn, _| {
                let h_call = host_acq.clone();
                let h_prop = host_acq.clone();
                let reg = conn
                    .register_object(WATCHER_PATH, &iface_info)
                    .method_call(move |_c, sender, _p, _i, method, params, invocation| {
                        h_call.handle_watcher_call(sender, method, &params, invocation);
                    })
                    .property(move |_c, _s, _p, _i, prop| h_prop.handle_watcher_prop(prop));

                if let Ok(reg_id) = reg.build() {
                    let h_name = host_acq.clone();
                    let sub1 = conn.subscribe_to_signal(
                        Some("org.freedesktop.DBus"),
                        Some("org.freedesktop.DBus"),
                        Some("NameOwnerChanged"),
                        Some("/org/freedesktop/DBus"),
                        None,
                        gio::DBusSignalFlags::NONE,
                        move |sig| {
                            let name = sig
                                .parameters
                                .child_value(0)
                                .get::<String>()
                                .unwrap_or_default();
                            let new_owner = sig
                                .parameters
                                .child_value(2)
                                .get::<String>()
                                .unwrap_or_default();
                            if new_owner.is_empty() {
                                h_name.remove_by_bus(&name);
                            }
                        },
                    );

                    let h_icon = host_acq.clone();
                    let sub2 = conn.subscribe_to_signal(
                        None,
                        Some(ITEM_IFACE),
                        Some("NewIcon"),
                        None,
                        None,
                        gio::DBusSignalFlags::NONE,
                        move |sig| {
                            if !sig.sender_name.is_empty() && !sig.object_path.is_empty() {
                                h_icon.fetch_item(
                                    sig.sender_name.to_owned(),
                                    sig.object_path.to_owned(),
                                );
                            }
                        },
                    );

                    let _ = conn.emit_signal(
                        None,
                        WATCHER_PATH,
                        WATCHER_BUS,
                        "StatusNotifierHostRegistered",
                        None,
                    );

                    let mut guard = host_acq.inner.borrow_mut();
                    guard.conn = Some(conn);
                    guard._reg_id = Some(reg_id);
                    guard._subs = vec![sub1, sub2];
                }
            },
            |_, _| {},
            |_, name| {
                eprintln!(
                    "shellie: nama D-Bus {name} sudah dimiliki proses lain; system tray native dilewati"
                );
            },
        );

        self.inner.borrow_mut()._owner_id = Some(owner_id);
    }

    pub fn shutdown(&self) {
        let files: Vec<PathBuf> = {
            let mut guard = self.inner.borrow_mut();
            guard._subs.clear();
            guard._owner_id.take();
            guard._reg_id.take();
            guard.conn.take();
            guard.items.clear();
            guard.pixmap_files.drain().map(|(_, p)| p).collect()
        };
        for p in files {
            let _ = fs::remove_file(p);
        }
        let dir = tray_runtime_dir();
        if dir.is_dir() {
            let _ = fs::remove_dir(&dir);
        }
    }

    pub fn find_item(&self, key: &str) -> Option<TrayItem> {
        let guard = self.inner.borrow();
        guard
            .items
            .values()
            .find(|it| it.id == key || it.service == key || it.bus_name == key)
            .or_else(|| {
                guard
                    .items
                    .values()
                    .find(|it| it.id.eq_ignore_ascii_case(key))
            })
            .cloned()
    }

    pub fn activate(&self, item: &TrayItem) {
        let Some(conn) = self.inner.borrow().conn.clone() else {
            return;
        };
        let bus = item.bus_name.clone();
        let path = item.object_path.clone();
        glib::spawn_future_local(async move {
            let params = (0i32, 0i32).to_variant();
            let _ = conn
                .call_future(
                    Some(&bus),
                    &path,
                    ITEM_IFACE,
                    "Activate",
                    Some(&params),
                    None,
                    gio::DBusCallFlags::NONE,
                    1500,
                )
                .await;
        });
    }

    pub fn secondary_activate(&self, item: &TrayItem) {
        let Some(conn) = self.inner.borrow().conn.clone() else {
            return;
        };
        let bus = item.bus_name.clone();
        let path = item.object_path.clone();
        glib::spawn_future_local(async move {
            let params = (0i32, 0i32).to_variant();
            let _ = conn
                .call_future(
                    Some(&bus),
                    &path,
                    ITEM_IFACE,
                    "SecondaryActivate",
                    Some(&params),
                    None,
                    gio::DBusCallFlags::NONE,
                    1500,
                )
                .await;
        });
    }

    pub fn fetch_menu(&self, item: &TrayItem, on_ready: impl Fn(Vec<TrayMenuEntry>) + 'static) {
        let Some(conn) = self.inner.borrow().conn.clone() else {
            return;
        };
        let Some(menu_path) = item.menu_path.clone() else {
            return;
        };
        let bus = item.bus_name.clone();
        glib::spawn_future_local(async move {
            let props: Vec<&str> = vec!["label", "enabled", "type", "visible"];
            let params = (0i32, 1i32, props).to_variant();
            let Ok(reply) = conn
                .call_future(
                    Some(&bus),
                    &menu_path,
                    DBUSMENU_IFACE,
                    "GetLayout",
                    Some(&params),
                    None,
                    gio::DBusCallFlags::NONE,
                    1500,
                )
                .await
            else {
                return;
            };
            let layout = reply.child_value(1);
            let entries = parse_dbusmenu_layout(&layout);
            on_ready(entries);
        });
    }

    pub fn click_menu_item(&self, item: &TrayItem, menu_id: i32) {
        let Some(conn) = self.inner.borrow().conn.clone() else {
            return;
        };
        let Some(menu_path) = item.menu_path.clone() else {
            return;
        };
        let bus = item.bus_name.clone();
        glib::spawn_future_local(async move {
            let params = (menu_id, "clicked", "".to_variant(), 0u32).to_variant();
            let _ = conn
                .call_future(
                    Some(&bus),
                    &menu_path,
                    DBUSMENU_IFACE,
                    "Event",
                    Some(&params),
                    None,
                    gio::DBusCallFlags::NONE,
                    1500,
                )
                .await;
        });
    }

    fn handle_watcher_call(
        &self,
        sender: Option<&str>,
        method: &str,
        params: &glib::Variant,
        invocation: gio::DBusMethodInvocation,
    ) {
        match method {
            "RegisterStatusNotifierItem" => {
                let raw = params.child_value(0).get::<String>().unwrap_or_default();
                let (bus_name, object_path) = if raw.starts_with('/') {
                    (sender.unwrap_or_default().to_owned(), raw)
                } else {
                    (raw, "/StatusNotifierItem".to_owned())
                };
                invocation.return_value(None);
                if !bus_name.is_empty() {
                    let service = format!("{bus_name}{object_path}");
                    if let Some(conn) = self.inner.borrow().conn.clone() {
                        let _ = conn.emit_signal(
                            None,
                            WATCHER_PATH,
                            WATCHER_BUS,
                            "StatusNotifierItemRegistered",
                            Some(&(service,).to_variant()),
                        );
                    }
                    self.fetch_item(bus_name, object_path);
                }
            }
            "RegisterStatusNotifierHost" => {
                invocation.return_value(None);
            }
            _ => {
                invocation.return_value(None);
            }
        }
    }

    fn handle_watcher_prop(&self, prop: &str) -> glib::Variant {
        match prop {
            "RegisteredStatusNotifierItems" => {
                let list: Vec<String> = self.inner.borrow().items.keys().cloned().collect();
                list.to_variant()
            }
            "IsStatusNotifierHostRegistered" => true.to_variant(),
            "ProtocolVersion" => 0i32.to_variant(),
            _ => "".to_variant(),
        }
    }

    fn fetch_item(&self, bus_name: String, object_path: String) {
        let host = self.clone();
        glib::spawn_future_local(async move {
            let Some(conn) = host.inner.borrow().conn.clone() else {
                return;
            };
            let params = (ITEM_IFACE,).to_variant();
            let Ok(reply) = conn
                .call_future(
                    Some(&bus_name),
                    &object_path,
                    "org.freedesktop.DBus.Properties",
                    "GetAll",
                    Some(&params),
                    None,
                    gio::DBusCallFlags::NONE,
                    1500,
                )
                .await
            else {
                return;
            };

            let item = parse_sni_properties(bus_name, object_path, &reply.child_value(0));
            host.upsert_item(item);
        });
    }

    fn upsert_item(&self, mut item: TrayItem) {
        let (old_file, list, cb) = {
            let mut guard = self.inner.borrow_mut();
            let mut old_file = None;
            if let Some(ref pixmap) = item.icon_pixmap
                && let Some(path) = write_pixmap_png(&item.id, &item.service, pixmap)
            {
                item.icon_path = Some(path.display().to_string());
                if let Some(prev) = guard.pixmap_files.insert(item.service.clone(), path.clone())
                    && prev != path
                {
                    old_file = Some(prev);
                }
            } else if item.icon_path.is_none() {
                old_file = guard.pixmap_files.remove(&item.service);
            }
            guard.items.insert(item.service.clone(), item);
            let mut list: Vec<TrayItem> = guard.items.values().cloned().collect();
            list.sort_by_key(|a| a.title.to_lowercase());
            (old_file, list, Rc::clone(&guard.on_change))
        };
        if let Some(p) = old_file {
            let _ = fs::remove_file(p);
        }
        cb(&list);
    }

    fn remove_by_bus(&self, bus_name: &str) {
        let (removed, old_files, list, conn, cb) = {
            let mut guard = self.inner.borrow_mut();
            let keys: Vec<String> = guard
                .items
                .iter()
                .filter(|(_, item)| item.bus_name == bus_name)
                .map(|(k, _)| k.clone())
                .collect();
            if keys.is_empty() {
                return;
            }
            let mut old_files = Vec::new();
            for k in &keys {
                guard.items.remove(k);
                if let Some(p) = guard.pixmap_files.remove(k) {
                    old_files.push(p);
                }
            }
            let mut list: Vec<TrayItem> = guard.items.values().cloned().collect();
            list.sort_by_key(|a| a.title.to_lowercase());
            (
                keys,
                old_files,
                list,
                guard.conn.clone(),
                Rc::clone(&guard.on_change),
            )
        };
        for p in old_files {
            let _ = fs::remove_file(p);
        }
        if let Some(conn) = conn {
            for svc in removed {
                let _ = conn.emit_signal(
                    None,
                    WATCHER_PATH,
                    WATCHER_BUS,
                    "StatusNotifierItemUnregistered",
                    Some(&(svc,).to_variant()),
                );
            }
        }
        cb(&list);
    }
}

fn parse_sni_properties(bus_name: String, object_path: String, dict: &glib::Variant) -> TrayItem {
    let mut id = String::new();
    let mut title = String::new();
    let mut icon_name = String::new();
    let mut icon_theme_path: Option<String> = None;
    let mut icon_pixmap: Option<TrayPixmap> = None;
    let mut tooltip = String::new();
    let mut menu_path: Option<String> = None;

    for i in 0..dict.n_children() {
        let entry = dict.child_value(i);
        if entry.n_children() < 2 {
            continue;
        }
        let key = entry.child_value(0).get::<String>().unwrap_or_default();
        let val_raw = entry.child_value(1);
        let val = if val_raw.is_type(glib::VariantTy::VARIANT) {
            let Some(inner) = val_raw.as_variant() else {
                continue;
            };
            inner
        } else {
            val_raw
        };

        match key.as_str() {
            "Id" => id = val.get::<String>().unwrap_or_default(),
            "Title" => title = val.get::<String>().unwrap_or_default(),
            "IconName" => icon_name = val.get::<String>().unwrap_or_default(),
            "IconThemePath" => {
                let p = val.get::<String>().unwrap_or_default();
                if !p.trim().is_empty() {
                    icon_theme_path = Some(p);
                }
            }
            "IconPixmap" => {
                icon_pixmap = parse_best_pixmap(&val);
            }
            "Menu" => {
                let p = val.get::<String>().unwrap_or_default();
                if !p.is_empty() && p != "/" {
                    menu_path = Some(p);
                }
            }
            "ToolTip" if val.n_children() >= 3 => {
                let tt = val.child_value(2).get::<String>().unwrap_or_default();
                if !tt.is_empty() {
                    tooltip = tt;
                }
            }
            _ => {}
        }
    }

    let display_title = if !title.is_empty() {
        title
    } else if !id.is_empty() {
        id.clone()
    } else {
        bus_name.clone()
    };

    if tooltip.is_empty() {
        tooltip = display_title.clone();
    }

    let icon_path = resolve_local_icon_path(&icon_name, icon_theme_path.as_deref());
    let service = format!("{bus_name}{object_path}");
    TrayItem {
        service,
        bus_name,
        object_path,
        id,
        title: display_title,
        icon_name,
        icon_theme_path,
        icon_pixmap,
        icon_path,
        tooltip,
        menu_path,
    }
}

fn tray_runtime_dir() -> PathBuf {
    if let Some(runtime) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(runtime).join("shellie-tray");
    }
    PathBuf::from(format!("/tmp/shellie-tray-{}", unsafe { libc::geteuid() }))
}

pub fn sanitize_tray_filename(id: &str, fallback: &str) -> String {
    let raw = if id.trim().is_empty() { fallback } else { id.trim() };
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "tray-item".to_owned()
    } else {
        clean
    }
}

fn resolve_local_icon_path(icon_name: &str, theme_dir: Option<&str>) -> Option<String> {
    let trimmed = icon_name.trim();
    if !trimmed.is_empty() {
        let p = Path::new(trimmed);
        if p.is_file() {
            return Some(p.display().to_string());
        }
        if let Some(dir) = theme_dir.filter(|s| !s.trim().is_empty()) {
            let base = Path::new(dir);
            for cand in [
                base.join(trimmed),
                base.join(format!("{trimmed}.png")),
                base.join(format!("{trimmed}.svg")),
                base.join(format!("{trimmed}.xpm")),
            ] {
                if cand.is_file() {
                    return Some(cand.display().to_string());
                }
            }
        }
    }
    None
}

fn write_pixmap_png(id: &str, service: &str, pixmap: &TrayPixmap) -> Option<PathBuf> {
    let dir = tray_runtime_dir();
    fs::create_dir_all(&dir).ok()?;
    let stem = sanitize_tray_filename(id, service);
    let path = dir.join(format!("{stem}.png"));
    let bytes = glib::Bytes::from(&pixmap.rgba);
    let stride = (pixmap.width as usize).saturating_mul(4);
    let tex = gdk::MemoryTexture::new(
        pixmap.width,
        pixmap.height,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        stride,
    );
    tex.save_to_png(&path).ok()?;
    Some(path)
}

/// Converts a StatusNotifierItem `IconPixmap` (`a(iiay)` in big-endian ARGB32)
/// to the best-sized `TrayPixmap` in RGBA8888 format.
pub fn parse_best_pixmap(arr: &glib::Variant) -> Option<TrayPixmap> {
    let mut best: Option<(i32, i32, Vec<u8>)> = None;

    for i in 0..arr.n_children() {
        let item = arr.child_value(i);
        if item.n_children() < 3 {
            continue;
        }
        let w = item.child_value(0).get::<i32>().unwrap_or(0);
        let h = item.child_value(1).get::<i32>().unwrap_or(0);
        if w <= 0 || h <= 0 || w > 512 || h > 512 {
            continue;
        }
        let expected_len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
        let bytes_var = item.child_value(2);
        let raw_bytes: Vec<u8> = if let Some(b) = bytes_var.get::<Vec<u8>>() {
            b
        } else {
            let n = bytes_var.n_children();
            let mut buf = Vec::with_capacity(n);
            for j in 0..n {
                if let Some(byte) = bytes_var.child_value(j).get::<u8>() {
                    buf.push(byte);
                }
            }
            buf
        };

        if raw_bytes.len() != expected_len {
            continue;
        }

        // Prefer sizes closest to 32..64px (or the largest available if all are smaller).
        let replace = match &best {
            None => true,
            Some((bw, bh, _)) => {
                let best_max = (*bw).max(*bh);
                let cur_max = w.max(h);
                if best_max < 32 {
                    cur_max > best_max
                } else if cur_max >= 32 {
                    cur_max < best_max
                } else {
                    false
                }
            }
        };
        if replace {
            best = Some((w, h, raw_bytes));
        }
    }

    best.map(|(width, height, argb)| TrayPixmap {
        width,
        height,
        rgba: argb_to_rgba(&argb),
    })
}

/// Converts network-byte-order ARGB32 (`[A, R, G, B]`) to RGBA8888 (`[R, G, B, A]`).
pub fn argb_to_rgba(argb: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(argb.len());
    for &[a, r, g, b] in argb.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[r, g, b, a]);
    }
    rgba
}

pub fn parse_dbusmenu_layout(root: &glib::Variant) -> Vec<TrayMenuEntry> {
    if root.n_children() < 3 {
        return Vec::new();
    }
    let children = root.child_value(2);
    let mut entries = Vec::new();

    for i in 0..children.n_children() {
        let Some(node) = children.child_value(i).as_variant() else {
            continue;
        };
        if node.n_children() < 2 {
            continue;
        }
        let id = node.child_value(0).get::<i32>().unwrap_or(0);
        let props = node.child_value(1);
        let mut label = String::new();
        let mut enabled = true;
        let mut visible = true;
        let mut is_separator = false;

        for j in 0..props.n_children() {
            let pe = props.child_value(j);
            if pe.n_children() < 2 {
                continue;
            }
            let k = pe.child_value(0).get::<String>().unwrap_or_default();
            let Some(v) = pe.child_value(1).as_variant() else {
                continue;
            };
            match k.as_str() {
                "label" => label = v.get::<String>().unwrap_or_default().replace('_', ""),
                "enabled" => enabled = v.get::<bool>().unwrap_or(true),
                "visible" => visible = v.get::<bool>().unwrap_or(true),
                "type" => is_separator = v.get::<String>().as_deref() == Some("separator"),
                _ => {}
            }
        }

        if visible && (is_separator || !label.trim().is_empty()) {
            entries.push(TrayMenuEntry {
                id,
                label,
                enabled,
                is_separator,
            });
        }
    }

    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_argb32_pixmap_to_rgba8888_and_selects_best_size() {
        assert_eq!(argb_to_rgba(&[0xFF, 0x11, 0x22, 0x33]), vec![0x11, 0x22, 0x33, 0xFF]);

        let small: (i32, i32, Vec<u8>) = (1, 1, vec![0x80, 0x10, 0x20, 0x30]);
        let larger: (i32, i32, Vec<u8>) = (2, 2, [0xFF, 0xAA, 0xBB, 0xCC].repeat(4));
        let arr = vec![small, larger].to_variant();

        let best = parse_best_pixmap(&arr).unwrap();
        assert_eq!(best.width, 2);
        assert_eq!(best.height, 2);
        assert_eq!(&best.rgba[0..4], &[0xAA, 0xBB, 0xCC, 0xFF]);
    }

    #[test]
    fn sanitizes_tray_pixmap_filename_safely() {
        assert_eq!(sanitize_tray_filename("../spotify:1", "svc"), "___spotify_1");
        assert_eq!(sanitize_tray_filename("", "org.kde.StatusNotifierItem/1"), "org_kde_StatusNotifierItem_1");
    }
}

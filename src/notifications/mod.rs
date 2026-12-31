pub mod types;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk4::gio::{self, prelude::*};
use gtk4::glib;

pub use types::Notification;

const NOTIF_BUS: &str = "org.freedesktop.Notifications";
const NOTIF_PATH: &str = "/org/freedesktop/Notifications";
const MAX_HISTORY: usize = 50;

const INTROSPECTION_XML: &str = r#"
<node>
  <interface name="org.freedesktop.Notifications">
    <method name="GetCapabilities">
      <arg type="as" name="capabilities" direction="out"/>
    </method>
    <method name="Notify">
      <arg type="s" name="app_name" direction="in"/>
      <arg type="u" name="replaces_id" direction="in"/>
      <arg type="s" name="app_icon" direction="in"/>
      <arg type="s" name="summary" direction="in"/>
      <arg type="s" name="body" direction="in"/>
      <arg type="as" name="actions" direction="in"/>
      <arg type="a{sv}" name="hints" direction="in"/>
      <arg type="i" name="expire_timeout" direction="in"/>
      <arg type="u" name="id" direction="out"/>
    </method>
    <method name="CloseNotification">
      <arg type="u" name="id" direction="in"/>
    </method>
    <method name="GetServerInformation">
      <arg type="s" name="name" direction="out"/>
      <arg type="s" name="vendor" direction="out"/>
      <arg type="s" name="version" direction="out"/>
      <arg type="s" name="spec_version" direction="out"/>
    </method>
    <signal name="NotificationClosed">
      <arg type="u" name="id"/>
      <arg type="u" name="reason"/>
    </signal>
    <signal name="ActionInvoked">
      <arg type="u" name="id"/>
      <arg type="s" name="action_key"/>
    </signal>
  </interface>
</node>
"#;

#[derive(Debug, Clone)]
pub enum NotifEvent {
    Received {
        notif: Notification,
        show_toast: bool,
        unread: usize,
    },
    Closed {
        id: u32,
        unread: usize,
    },
    HistoryChanged {
        unread: usize,
    },
}

struct DaemonInner {
    conn: Option<gio::DBusConnection>,
    _owner_id: Option<gio::OwnerId>,
    _reg_id: Option<gio::RegistrationId>,
    next_id: u32,
    history: Vec<Notification>,
    unread: usize,
    dnd: bool,
    on_event: Rc<dyn Fn(NotifEvent)>,
}

/// Native `org.freedesktop.Notifications` D-Bus daemon directly on the GTK4 main loop
/// (0 extra threads, 0 polling, graceful fallback when another daemon owns the bus name).
#[derive(Clone)]
pub struct NotificationDaemon {
    inner: Rc<RefCell<DaemonInner>>,
}

impl NotificationDaemon {
    pub fn new(enabled: bool, on_event: impl Fn(NotifEvent) + 'static) -> Self {
        let inner = Rc::new(RefCell::new(DaemonInner {
            conn: None,
            _owner_id: None,
            _reg_id: None,
            next_id: 1,
            history: Vec::new(),
            unread: 0,
            dnd: false,
            on_event: Rc::new(on_event),
        }));

        let daemon = Self { inner };
        if enabled {
            daemon.start();
        }
        daemon
    }

    pub fn start(&self) {
        if self.inner.borrow()._owner_id.is_some() {
            return;
        }
        let Ok(node_info) = gio::DBusNodeInfo::for_xml(INTROSPECTION_XML) else {
            eprintln!("shellie: gagal parse XML org.freedesktop.Notifications");
            return;
        };
        let Some(iface_info) = node_info.lookup_interface(NOTIF_BUS) else {
            return;
        };

        let d_acq = self.clone();
        let owner_id = gio::bus_own_name(
            gio::BusType::Session,
            NOTIF_BUS,
            gio::BusNameOwnerFlags::NONE,
            move |conn, _| {
                let d_call = d_acq.clone();
                let reg = conn.register_object(NOTIF_PATH, &iface_info).method_call(
                    move |_conn, _sender, _path, _iface, method, params, invocation| {
                        d_call.handle_method(method, &params, invocation);
                    },
                );
                match reg.build() {
                    Ok(reg_id) => {
                        let mut guard = d_acq.inner.borrow_mut();
                        guard.conn = Some(conn);
                        guard._reg_id = Some(reg_id);
                    }
                    Err(err) => {
                        eprintln!("shellie: gagal mendaftarkan object notifications: {err}");
                    }
                }
            },
            |_, _| {},
            |_, name| {
                eprintln!(
                    "shellie: nama D-Bus {name} sudah dimiliki daemon lain; notifikasi native tidak aktif"
                );
            },
        );

        self.inner.borrow_mut()._owner_id = Some(owner_id);
    }

    pub fn history(&self) -> Vec<Notification> {
        self.inner.borrow().history.clone()
    }

    pub fn is_dnd(&self) -> bool {
        self.inner.borrow().dnd
    }

    pub fn set_dnd(&self, dnd: bool) {
        let (unread, cb) = {
            let mut guard = self.inner.borrow_mut();
            guard.dnd = dnd;
            (guard.unread, Rc::clone(&guard.on_event))
        };
        cb(NotifEvent::HistoryChanged { unread });
    }

    pub fn mark_all_read(&self) {
        let cb = {
            let mut guard = self.inner.borrow_mut();
            if guard.unread == 0 {
                return;
            }
            guard.unread = 0;
            Rc::clone(&guard.on_event)
        };
        cb(NotifEvent::HistoryChanged { unread: 0 });
    }

    pub fn dismiss(&self, id: u32, reason: u32) {
        let (conn, unread, cb) = {
            let mut guard = self.inner.borrow_mut();
            guard.history.retain(|n| n.id != id);
            guard.unread = guard.unread.min(guard.history.len());
            (
                guard.conn.clone(),
                guard.unread,
                Rc::clone(&guard.on_event),
            )
        };
        if let Some(conn) = conn {
            let _ = conn.emit_signal(
                None,
                NOTIF_PATH,
                NOTIF_BUS,
                "NotificationClosed",
                Some(&(id, reason).to_variant()),
            );
        }
        cb(NotifEvent::Closed { id, unread });
    }

    #[allow(dead_code)]
    pub fn invoke_action(&self, id: u32, action_key: String) {
        let conn = self.inner.borrow().conn.clone();
        if let Some(conn) = conn {
            let _ = conn.emit_signal(
                None,
                NOTIF_PATH,
                NOTIF_BUS,
                "ActionInvoked",
                Some(&(id, action_key).to_variant()),
            );
        }
        self.dismiss(id, 2);
    }

    pub fn clear_all(&self) {
        let (ids, conn, cb) = {
            let mut guard = self.inner.borrow_mut();
            let ids: Vec<u32> = guard.history.drain(..).map(|n| n.id).collect();
            guard.unread = 0;
            (ids, guard.conn.clone(), Rc::clone(&guard.on_event))
        };
        if let Some(conn) = conn {
            for id in ids {
                let _ = conn.emit_signal(
                    None,
                    NOTIF_PATH,
                    NOTIF_BUS,
                    "NotificationClosed",
                    Some(&(id, 2u32).to_variant()),
                );
            }
        }
        cb(NotifEvent::HistoryChanged { unread: 0 });
    }

    fn handle_method(
        &self,
        method: &str,
        params: &glib::Variant,
        invocation: gio::DBusMethodInvocation,
    ) {
        match method {
            "GetCapabilities" => {
                let caps: Vec<&str> = vec!["body", "actions", "icon-static"];
                invocation.return_value(Some(&(caps,).to_variant()));
            }
            "GetServerInformation" => {
                invocation.return_value(Some(
                    &("shellie", "shellie", env!("CARGO_PKG_VERSION"), "1.2").to_variant(),
                ));
            }
            "CloseNotification" => {
                let id = params.child_value(0).get::<u32>().unwrap_or(0);
                invocation.return_value(None);
                if id != 0 {
                    self.dismiss(id, 3);
                }
            }
            "Notify" => {
                let app_name = params.child_value(0).get::<String>().unwrap_or_default();
                let replaces_id = params.child_value(1).get::<u32>().unwrap_or(0);
                let app_icon = params.child_value(2).get::<String>().unwrap_or_default();
                let summary = params.child_value(3).get::<String>().unwrap_or_default();
                let body_raw = params.child_value(4).get::<String>().unwrap_or_default();
                let actions_var = params.child_value(5);
                let hints_var = params.child_value(6);
                let expire_timeout_ms = params.child_value(7).get::<i32>().unwrap_or(-1);

                let mut actions = Vec::new();
                let count = actions_var.n_children();
                let mut i = 0;
                while i + 1 < count {
                    let key = actions_var.child_value(i).get::<String>().unwrap_or_default();
                    let label = actions_var
                        .child_value(i + 1)
                        .get::<String>()
                        .unwrap_or_default();
                    if !key.is_empty() && !label.is_empty() {
                        actions.push((key, label));
                    }
                    i += 2;
                }

                let mut urgency = 1u8;
                for j in 0..hints_var.n_children() {
                    let entry = hints_var.child_value(j);
                    if entry.n_children() >= 2
                        && entry.child_value(0).get::<String>().as_deref() == Some("urgency")
                        && let Some(val) = entry.child_value(1).as_variant().and_then(|v| v.get::<u8>())
                    {
                        urgency = val;
                    }
                }

                let (notif, show_toast, unread, cb) = {
                    let mut guard = self.inner.borrow_mut();
                    let id = if replaces_id != 0 {
                        replaces_id
                    } else {
                        let id = guard.next_id;
                        guard.next_id = guard.next_id.wrapping_add(1).max(1);
                        id
                    };

                    let timestamp = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());

                    let notif = Notification {
                        id,
                        app_name,
                        app_icon,
                        summary,
                        body: types::sanitize_body(&body_raw),
                        urgency,
                        expire_timeout_ms,
                        timestamp,
                        actions,
                    };

                    guard.history.retain(|n| n.id != id);
                    guard.history.insert(0, notif.clone());
                    if guard.history.len() > MAX_HISTORY {
                        guard.history.truncate(MAX_HISTORY);
                    }
                    guard.unread = (guard.unread + 1).min(MAX_HISTORY);
                    let show_toast = !guard.dnd || urgency >= 2;
                    (notif, show_toast, guard.unread, Rc::clone(&guard.on_event))
                };

                invocation.return_value(Some(&(notif.id,).to_variant()));
                cb(NotifEvent::Received {
                    notif,
                    show_toast,
                    unread,
                });
            }
            _ => {
                invocation.return_value(None);
            }
        }
    }
}

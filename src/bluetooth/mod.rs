pub mod types;

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::gio::{self, prelude::*};
use gtk4::glib;

pub use types::{BluetoothDevice, BluetoothState};

const BLUEZ_BUS: &str = "org.bluez";
const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
const DEVICE_IFACE: &str = "org.bluez.Device1";
const BATTERY_IFACE: &str = "org.bluez.Battery1";

struct BluetoothInner {
    conn: Option<gio::DBusConnection>,
    _subs: Vec<gio::SignalSubscription>,
    state: BluetoothState,
    on_change: Rc<dyn Fn(&BluetoothState)>,
    on_error: Rc<dyn Fn(String)>,
}

/// Pure `org.bluez` D-Bus controller on the GTK4 main loop (0 threads, 0 polling).
/// Discovery is strictly on-demand while the Bluetooth panel is open.
#[derive(Clone)]
pub struct BluetoothController {
    inner: Rc<RefCell<BluetoothInner>>,
}

impl BluetoothController {
    pub fn new_lazy(
        on_change: impl Fn(&BluetoothState) + 'static,
        on_error: impl Fn(String) + 'static,
    ) -> Self {
        let inner = Rc::new(RefCell::new(BluetoothInner {
            conn: None,
            _subs: Vec::new(),
            state: BluetoothState::default(),
            on_change: Rc::new(on_change),
            on_error: Rc::new(on_error),
        }));
        Self { inner }
    }

    pub fn start(&self) {
        if self.inner.borrow().conn.is_some() || !self.inner.borrow()._subs.is_empty() {
            return;
        }
        let ctrl_init = self.clone();
        glib::spawn_future_local(async move {
            let Ok(conn) = gio::bus_get_future(gio::BusType::System).await else {
                return;
            };

            let ctrl_props = ctrl_init.clone();
            let sub1 = conn.subscribe_to_signal(
                Some(BLUEZ_BUS),
                Some("org.freedesktop.DBus.Properties"),
                Some("PropertiesChanged"),
                None,
                None,
                gio::DBusSignalFlags::NONE,
                move |_| {
                    ctrl_props.refresh();
                },
            );

            let ctrl_added = ctrl_init.clone();
            let sub2 = conn.subscribe_to_signal(
                Some(BLUEZ_BUS),
                Some("org.freedesktop.DBus.ObjectManager"),
                Some("InterfacesAdded"),
                Some("/"),
                None,
                gio::DBusSignalFlags::NONE,
                move |_| {
                    ctrl_added.refresh();
                },
            );

            let ctrl_removed = ctrl_init.clone();
            let sub3 = conn.subscribe_to_signal(
                Some(BLUEZ_BUS),
                Some("org.freedesktop.DBus.ObjectManager"),
                Some("InterfacesRemoved"),
                Some("/"),
                None,
                gio::DBusSignalFlags::NONE,
                move |_| {
                    ctrl_removed.refresh();
                },
            );

            {
                let mut guard = ctrl_init.inner.borrow_mut();
                guard.conn = Some(conn);
                guard._subs = vec![sub1, sub2, sub3];
            }

            ctrl_init.refresh();
        });
    }

    pub fn state(&self) -> BluetoothState {
        self.inner.borrow().state.clone()
    }

    pub fn refresh(&self) {
        let ctrl = self.clone();
        glib::spawn_future_local(async move {
            let Some(conn) = ctrl.inner.borrow().conn.clone() else {
                return;
            };
            let Ok(reply) = conn
                .call_future(
                    Some(BLUEZ_BUS),
                    "/",
                    "org.freedesktop.DBus.ObjectManager",
                    "GetManagedObjects",
                    None,
                    None,
                    gio::DBusCallFlags::NONE,
                    2000,
                )
                .await
            else {
                return;
            };

            let next = parse_managed_objects(&reply.child_value(0));
            let cb = {
                let mut guard = ctrl.inner.borrow_mut();
                if guard.state == next {
                    return;
                }
                guard.state = next.clone();
                Rc::clone(&guard.on_change)
            };
            cb(&next);
        });
    }

    pub fn set_powered(&self, powered: bool) {
        let (conn, adapter, on_error) = {
            let guard = self.inner.borrow();
            (
                guard.conn.clone(),
                guard.state.adapter_path.clone(),
                Rc::clone(&guard.on_error),
            )
        };
        let (Some(conn), Some(adapter)) = (conn, adapter) else {
            return;
        };
        let ctrl = self.clone();
        glib::spawn_future_local(async move {
            let params = (ADAPTER_IFACE, "Powered", powered.to_variant()).to_variant();
            if let Err(err) = conn
                .call_future(
                    Some(BLUEZ_BUS),
                    &adapter,
                    "org.freedesktop.DBus.Properties",
                    "Set",
                    Some(&params),
                    None,
                    gio::DBusCallFlags::NONE,
                    2500,
                )
                .await
            {
                on_error(format!("Gagal mengubah Bluetooth: {err}"));
            } else {
                ctrl.refresh();
            }
        });
    }

    #[allow(dead_code)]
    pub fn set_discovery(&self, start: bool) {
        let (conn, adapter, powered) = {
            let guard = self.inner.borrow();
            (
                guard.conn.clone(),
                guard.state.adapter_path.clone(),
                guard.state.powered,
            )
        };
        let (Some(conn), Some(adapter)) = (conn, adapter) else {
            return;
        };
        if start && !powered {
            return;
        }
        let method = if start {
            "StartDiscovery"
        } else {
            "StopDiscovery"
        };
        glib::spawn_future_local(async move {
            let _ = conn
                .call_future(
                    Some(BLUEZ_BUS),
                    &adapter,
                    ADAPTER_IFACE,
                    method,
                    None,
                    None,
                    gio::DBusCallFlags::NONE,
                    2000,
                )
                .await;
        });
    }

    pub fn connect_device(&self, path: String, paired: bool) {
        let (conn, on_error) = {
            let guard = self.inner.borrow();
            (guard.conn.clone(), Rc::clone(&guard.on_error))
        };
        let Some(conn) = conn else {
            return;
        };
        let ctrl = self.clone();
        glib::spawn_future_local(async move {
            if !paired {
                let _ = conn
                    .call_future(
                        Some(BLUEZ_BUS),
                        &path,
                        DEVICE_IFACE,
                        "Pair",
                        None,
                        None,
                        gio::DBusCallFlags::NONE,
                        15000,
                    )
                    .await;
                let trust = (DEVICE_IFACE, "Trusted", true.to_variant()).to_variant();
                let _ = conn
                    .call_future(
                        Some(BLUEZ_BUS),
                        &path,
                        "org.freedesktop.DBus.Properties",
                        "Set",
                        Some(&trust),
                        None,
                        gio::DBusCallFlags::NONE,
                        2000,
                    )
                    .await;
            }
            if let Err(err) = conn
                .call_future(
                    Some(BLUEZ_BUS),
                    &path,
                    DEVICE_IFACE,
                    "Connect",
                    None,
                    None,
                    gio::DBusCallFlags::NONE,
                    12000,
                )
                .await
            {
                on_error(format!("Gagal menghubungkan perangkat: {err}"));
            }
            ctrl.refresh();
        });
    }

    pub fn disconnect_device(&self, path: String) {
        let (conn, on_error) = {
            let guard = self.inner.borrow();
            (guard.conn.clone(), Rc::clone(&guard.on_error))
        };
        let Some(conn) = conn else {
            return;
        };
        let ctrl = self.clone();
        glib::spawn_future_local(async move {
            if let Err(err) = conn
                .call_future(
                    Some(BLUEZ_BUS),
                    &path,
                    DEVICE_IFACE,
                    "Disconnect",
                    None,
                    None,
                    gio::DBusCallFlags::NONE,
                    5000,
                )
                .await
            {
                on_error(format!("Gagal memutuskan perangkat: {err}"));
            }
            ctrl.refresh();
        });
    }

    #[allow(dead_code)]
    pub fn remove_device(&self, device_path: String) {
        let (conn, adapter, on_error) = {
            let guard = self.inner.borrow();
            (
                guard.conn.clone(),
                guard.state.adapter_path.clone(),
                Rc::clone(&guard.on_error),
            )
        };
        let (Some(conn), Some(adapter)) = (conn, adapter) else {
            return;
        };
        let ctrl = self.clone();
        glib::spawn_future_local(async move {
            let Ok(obj_path) = glib::variant::ObjectPath::try_from(device_path.as_str()) else {
                return;
            };
            let params = (obj_path,).to_variant();
            if let Err(err) = conn
                .call_future(
                    Some(BLUEZ_BUS),
                    &adapter,
                    ADAPTER_IFACE,
                    "RemoveDevice",
                    Some(&params),
                    None,
                    gio::DBusCallFlags::NONE,
                    5000,
                )
                .await
            {
                on_error(format!("Gagal menghapus perangkat: {err}"));
            }
            ctrl.refresh();
        });
    }
}

fn variant_dict_lookup(dict: &glib::Variant, key: &str) -> Option<glib::Variant> {
    for i in 0..dict.n_children() {
        let entry = dict.child_value(i);
        if entry.n_children() >= 2 && entry.child_value(0).get::<String>().as_deref() == Some(key) {
            let v = entry.child_value(1);
            if v.is_type(glib::VariantTy::VARIANT) {
                return v.as_variant();
            }
            return Some(v);
        }
    }
    None
}

fn parse_managed_objects(objects: &glib::Variant) -> BluetoothState {
    let mut state = BluetoothState::default();

    for i in 0..objects.n_children() {
        let obj_entry = objects.child_value(i);
        if obj_entry.n_children() < 2 {
            continue;
        }
        let path = obj_entry.child_value(0).get::<String>().unwrap_or_default();
        let ifaces = obj_entry.child_value(1);

        if let Some(adapter_props) = variant_dict_lookup(&ifaces, ADAPTER_IFACE)
            && state.adapter_path.is_none()
        {
            state.available = true;
            state.adapter_path = Some(path.clone());
            state.powered = variant_dict_lookup(&adapter_props, "Powered")
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false);
            state.discovering = variant_dict_lookup(&adapter_props, "Discovering")
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false);
        }

        if let Some(dev_props) = variant_dict_lookup(&ifaces, DEVICE_IFACE) {
            let address = variant_dict_lookup(&dev_props, "Address")
                .and_then(|v| v.get::<String>())
                .unwrap_or_default();
            let alias = variant_dict_lookup(&dev_props, "Alias")
                .and_then(|v| v.get::<String>())
                .unwrap_or_default();
            let name = variant_dict_lookup(&dev_props, "Name")
                .and_then(|v| v.get::<String>())
                .unwrap_or_default();
            let display_name = if !name.trim().is_empty() {
                name
            } else if !alias.trim().is_empty() && alias != address {
                alias
            } else {
                continue; // skip unnamed anonymous BLE beacons
            };

            let icon = variant_dict_lookup(&dev_props, "Icon")
                .and_then(|v| v.get::<String>())
                .unwrap_or_else(|| "bluetooth-symbolic".to_owned());
            let paired = variant_dict_lookup(&dev_props, "Paired")
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false);
            let connected = variant_dict_lookup(&dev_props, "Connected")
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false);
            let trusted = variant_dict_lookup(&dev_props, "Trusted")
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false);
            let battery = variant_dict_lookup(&ifaces, BATTERY_IFACE)
                .and_then(|bp| variant_dict_lookup(&bp, "Percentage"))
                .and_then(|v| v.get::<u8>());

            state.devices.push(BluetoothDevice {
                path,
                address,
                name: display_name,
                icon,
                paired,
                connected,
                trusted,
                battery,
            });
        }
    }

    types::sort_devices(&mut state.devices);
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_dict_lookup_handles_nested_dict_without_variant_unwrap() {
        use gtk4::glib::variant::ToVariant;
        use std::collections::HashMap;

        let mut props = HashMap::new();
        props.insert("Powered", true.to_variant());
        let mut ifaces = HashMap::new();
        ifaces.insert(ADAPTER_IFACE, props);
        let root = ifaces.to_variant();

        let adapter_props = variant_dict_lookup(&root, ADAPTER_IFACE).unwrap();
        let powered = variant_dict_lookup(&adapter_props, "Powered")
            .and_then(|v| v.get::<bool>());
        assert_eq!(powered, Some(true));
    }

    #[test]
    fn sorts_bluetooth_connected_then_paired_then_name() {
        let mut list = vec![
            BluetoothDevice {
                path: "/1".into(),
                address: "AA".into(),
                name: "Zeta".into(),
                icon: String::new(),
                paired: false,
                connected: false,
                trusted: false,
                battery: None,
            },
            BluetoothDevice {
                path: "/2".into(),
                address: "BB".into(),
                name: "Beta".into(),
                icon: String::new(),
                paired: true,
                connected: false,
                trusted: true,
                battery: None,
            },
            BluetoothDevice {
                path: "/3".into(),
                address: "CC".into(),
                name: "Gamma".into(),
                icon: String::new(),
                paired: true,
                connected: true,
                trusted: true,
                battery: Some(80),
            },
        ];
        types::sort_devices(&mut list);
        assert_eq!(list[0].name, "Gamma");
        assert_eq!(list[1].name, "Beta");
        assert_eq!(list[2].name, "Zeta");
    }
}

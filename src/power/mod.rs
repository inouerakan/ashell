use std::cell::RefCell;
use std::rc::Rc;

use gtk4::gio::{self, prelude::*};
use gtk4::glib;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatteryState {
    pub present: bool,
    pub percent: u8,
    pub charging: bool,
    pub full: bool,
    pub time_to_empty: i64,
    pub time_to_full: i64,
}

impl BatteryState {
    pub fn icon_name(&self) -> &'static str {
        if self.full {
            return "battery-full-charged-symbolic";
        }
        match (self.charging, self.percent) {
            (true, 90..=100) => "battery-full-charging-symbolic",
            (true, 55..=89) => "battery-good-charging-symbolic",
            (true, 20..=54) => "battery-low-charging-symbolic",
            (true, _) => "battery-caution-charging-symbolic",
            (false, 90..=100) => "battery-full-symbolic",
            (false, 55..=89) => "battery-good-symbolic",
            (false, 20..=54) => "battery-low-symbolic",
            (false, 10..=19) => "battery-caution-symbolic",
            (false, _) => "battery-empty-symbolic",
        }
    }

    pub fn summary_text(&self) -> String {
        if self.full {
            return "Penuh".to_owned();
        }
        if self.charging {
            if self.time_to_full > 60 {
                format!("Mengisi · {} lagi", format_duration_hm(self.time_to_full))
            } else {
                "Mengisi daya".to_owned()
            }
        } else if self.time_to_empty > 60 {
            format!("Tersisa {}", format_duration_hm(self.time_to_empty))
        } else {
            "Baterai aktif".to_owned()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PowerProfileState {
    pub available: bool,
    pub active: String,
    pub profiles: Vec<String>,
}

pub fn format_duration_hm(secs: i64) -> String {
    if secs <= 0 {
        return "0m".to_owned();
    }
    let total_mins = (secs + 30) / 60;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours > 0 && mins > 0 {
        format!("{hours}j {mins}m")
    } else if hours > 0 {
        format!("{hours}j")
    } else {
        format!("{mins}m")
    }
}

fn read_battery_proxy(proxy: &gio::DBusProxy) -> BatteryState {
    let present = proxy
        .cached_property("IsPresent")
        .and_then(|v| v.get::<bool>())
        .unwrap_or(false);
    let dev_type = proxy
        .cached_property("Type")
        .and_then(|v| v.get::<u32>())
        .unwrap_or(0);
    // UPower Device Type 2 = Battery
    if !present || (dev_type != 0 && dev_type != 2) {
        return BatteryState::default();
    }

    let percent = proxy
        .cached_property("Percentage")
        .and_then(|v| v.get::<f64>())
        .map_or(0, |p| p.round().clamp(0.0, 100.0) as u8);
    // UPower State: 1=Charging, 2=Discharging, 4=FullyCharged, 5=PendingCharge
    let state = proxy
        .cached_property("State")
        .and_then(|v| v.get::<u32>())
        .unwrap_or(0);
    let time_to_empty = proxy
        .cached_property("TimeToEmpty")
        .and_then(|v| v.get::<i64>())
        .unwrap_or(0);
    let time_to_full = proxy
        .cached_property("TimeToFull")
        .and_then(|v| v.get::<i64>())
        .unwrap_or(0);

    BatteryState {
        present: true,
        percent,
        charging: state == 1 || state == 5,
        full: state == 4,
        time_to_empty,
        time_to_full,
    }
}

fn read_profiles_proxy(proxy: &gio::DBusProxy) -> PowerProfileState {
    let Some(active) = proxy
        .cached_property("ActiveProfile")
        .and_then(|v| v.get::<String>())
    else {
        return PowerProfileState::default();
    };

    let mut profiles = Vec::new();
    if let Some(arr) = proxy.cached_property("Profiles") {
        for i in 0..arr.n_children() {
            let dict = arr.child_value(i);
            for j in 0..dict.n_children() {
                let entry = dict.child_value(j);
                if entry.n_children() >= 2
                    && entry.child_value(0).get::<String>().as_deref() == Some("Profile")
                    && let Some(val) = entry.child_value(1).as_variant().and_then(|v| v.get::<String>())
                {
                    profiles.push(val);
                }
            }
        }
    }
    if profiles.is_empty() {
        profiles = vec![
            "power-saver".to_owned(),
            "balanced".to_owned(),
            "performance".to_owned(),
        ];
    }

    PowerProfileState {
        available: true,
        active,
        profiles,
    }
}

struct PowerInner {
    battery: BatteryState,
    profiles: PowerProfileState,
    started: bool,
    on_battery: Rc<dyn Fn(&BatteryState)>,
    on_profiles: Rc<dyn Fn(&PowerProfileState)>,
    _upower_proxy: Option<gio::DBusProxy>,
    profiles_proxy: Option<gio::DBusProxy>,
    profiles_bus: (&'static str, &'static str, &'static str),
}

/// Pure D-Bus power & battery controller on the GTK4 main loop (0 threads, 0 polling).
#[derive(Clone)]
pub struct PowerController {
    inner: Rc<RefCell<PowerInner>>,
}

impl PowerController {
    pub fn new_lazy(
        on_battery: impl Fn(&BatteryState) + 'static,
        on_profiles: impl Fn(&PowerProfileState) + 'static,
    ) -> Self {
        let inner = Rc::new(RefCell::new(PowerInner {
            battery: BatteryState::default(),
            profiles: PowerProfileState::default(),
            started: false,
            on_battery: Rc::new(on_battery),
            on_profiles: Rc::new(on_profiles),
            _upower_proxy: None,
            profiles_proxy: None,
            profiles_bus: (
                "org.freedesktop.UPower.PowerProfiles",
                "/org/freedesktop/UPower/PowerProfiles",
                "org.freedesktop.UPower.PowerProfiles",
            ),
        }));
        Self { inner }
    }

    pub fn start(&self) {
        let (on_battery, on_profiles) = {
            let mut guard = self.inner.borrow_mut();
            if guard.started {
                return;
            }
            guard.started = true;
            (Rc::clone(&guard.on_battery), Rc::clone(&guard.on_profiles))
        };
        let inner = Rc::clone(&self.inner);

        // Connect to UPower DisplayDevice asynchronously.
        let inner_bat = Rc::clone(&inner);
        let cb_bat = Rc::clone(&on_battery);
        glib::spawn_future_local(async move {
            let Ok(proxy) = gio::DBusProxy::for_bus_future(
                gio::BusType::System,
                gio::DBusProxyFlags::NONE,
                None,
                "org.freedesktop.UPower",
                "/org/freedesktop/UPower/devices/DisplayDevice",
                "org.freedesktop.UPower.Device",
            )
            .await
            else {
                return;
            };

            let state = read_battery_proxy(&proxy);
            inner_bat.borrow_mut().battery = state.clone();
            cb_bat(&state);

            let (tx, rx) = async_channel::unbounded::<BatteryState>();
            proxy.connect_g_properties_changed(move |p, _, _| {
                let _ = tx.send_blocking(read_battery_proxy(p));
            });

            inner_bat.borrow_mut()._upower_proxy = Some(proxy);

            while let Ok(next) = rx.recv().await {
                let changed = {
                    let mut guard = inner_bat.borrow_mut();
                    if guard.battery == next {
                        false
                    } else {
                        guard.battery = next.clone();
                        true
                    }
                };
                if changed {
                    cb_bat(&next);
                }
            }
        });

        // Connect to power-profiles-daemon (tries modern UPower name first, then legacy hadess).
        let inner_prof = Rc::clone(&inner);
        let cb_prof = Rc::clone(&on_profiles);
        glib::spawn_future_local(async move {
            let candidates = [
                (
                    "org.freedesktop.UPower.PowerProfiles",
                    "/org/freedesktop/UPower/PowerProfiles",
                    "org.freedesktop.UPower.PowerProfiles",
                ),
                (
                    "net.hadess.PowerProfiles",
                    "/net/hadess/PowerProfiles",
                    "net.hadess.PowerProfiles",
                ),
            ];

            for (bus, path, iface) in candidates {
                if let Ok(proxy) = gio::DBusProxy::for_bus_future(
                    gio::BusType::System,
                    gio::DBusProxyFlags::NONE,
                    None,
                    bus,
                    path,
                    iface,
                )
                .await
                {
                    let state = read_profiles_proxy(&proxy);
                    if !state.available {
                        continue;
                    }
                    {
                        let mut guard = inner_prof.borrow_mut();
                        guard.profiles = state.clone();
                        guard.profiles_bus = (bus, path, iface);
                    }
                    cb_prof(&state);

                    let (tx, rx) = async_channel::unbounded::<PowerProfileState>();
                    proxy.connect_g_properties_changed(move |p, _, _| {
                        let _ = tx.send_blocking(read_profiles_proxy(p));
                    });

                    inner_prof.borrow_mut().profiles_proxy = Some(proxy);

                    while let Ok(next) = rx.recv().await {
                        let changed = {
                            let mut guard = inner_prof.borrow_mut();
                            if guard.profiles == next {
                                false
                            } else {
                                guard.profiles = next.clone();
                                true
                            }
                        };
                        if changed {
                            cb_prof(&next);
                        }
                    }
                    return;
                }
            }
        });
    }

    pub fn set_profile(&self, profile: String) {
        let (bus, path, iface) = self.inner.borrow().profiles_bus;
        glib::spawn_future_local(async move {
            let Ok(conn) = gio::bus_get_future(gio::BusType::System).await else {
                return;
            };
            let params = (iface, "ActiveProfile", profile.to_variant()).to_variant();
            let _ = conn
                .call_future(
                    Some(bus),
                    path,
                    "org.freedesktop.DBus.Properties",
                    "Set",
                    Some(&params),
                    None,
                    gio::DBusCallFlags::NONE,
                    2000,
                )
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_battery_duration_cleanly() {
        assert_eq!(format_duration_hm(0), "0m");
        assert_eq!(format_duration_hm(2700), "45m");
        assert_eq!(format_duration_hm(7200), "2j");
        assert_eq!(format_duration_hm(8100), "2j 15m");
    }

    #[test]
    fn picks_battery_icon_and_summary() {
        let charging = BatteryState {
            present: true,
            percent: 72,
            charging: true,
            full: false,
            time_to_empty: 0,
            time_to_full: 3600,
        };
        assert_eq!(charging.icon_name(), "battery-good-charging-symbolic");
        assert_eq!(charging.summary_text(), "Mengisi · 1j lagi");
    }
}

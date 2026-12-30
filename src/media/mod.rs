use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::gio::{self, prelude::*};
use gtk4::glib;

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const MPRIS_PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaState {
    pub available: bool,
    pub bus_name: String,
    pub player_name: String,
    pub title: String,
    pub artist: String,
    pub art_url: String,
    pub playing: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum MediaAction {
    PlayPause,
    Next,
    Previous,
}

struct MediaInner {
    conn: Option<gio::DBusConnection>,
    _subs: Vec<gio::SignalSubscription>,
    players: HashMap<String, MediaState>,
    active_bus: Option<String>,
    on_change: Rc<dyn Fn(&MediaState)>,
}

/// Pure session D-Bus MPRIS media controller on the GTK4 main loop (0 threads, 0 polling).
#[derive(Clone)]
pub struct MediaController {
    inner: Rc<RefCell<MediaInner>>,
}

impl MediaController {
    pub fn new(on_change: impl Fn(&MediaState) + 'static) -> Self {
        let inner = Rc::new(RefCell::new(MediaInner {
            conn: None,
            _subs: Vec::new(),
            players: HashMap::new(),
            active_bus: None,
            on_change: Rc::new(on_change),
        }));

        let ctrl = Self { inner };
        let ctrl_init = ctrl.clone();
        glib::spawn_future_local(async move {
            let Ok(conn) = gio::bus_get_future(gio::BusType::Session).await else {
                return;
            };

            // Watch MPRIS players appearing/disappearing.
            let ctrl_name = ctrl_init.clone();
            let sub1 = conn.subscribe_to_signal(
                Some("org.freedesktop.DBus"),
                Some("org.freedesktop.DBus"),
                Some("NameOwnerChanged"),
                Some("/org/freedesktop/DBus"),
                None,
                gio::DBusSignalFlags::NONE,
                move |sig| {
                    let Some(name) = sig.parameters.child_value(0).get::<String>() else {
                        return;
                    };
                    if !name.starts_with(MPRIS_PREFIX) {
                        return;
                    }
                    let new_owner = sig
                        .parameters
                        .child_value(2)
                        .get::<String>()
                        .unwrap_or_default();
                    if new_owner.is_empty() {
                        ctrl_name.remove_player(&name);
                    } else {
                        ctrl_name.fetch_player(name);
                    }
                },
            );

            // Watch playback status & metadata changes on any MPRIS player.
            let ctrl_prop = ctrl_init.clone();
            let sub2 = conn.subscribe_to_signal(
                None,
                Some("org.freedesktop.DBus.Properties"),
                Some("PropertiesChanged"),
                Some(MPRIS_PATH),
                Some(MPRIS_PLAYER_IFACE),
                gio::DBusSignalFlags::NONE,
                move |sig| {
                    if !sig.sender_name.is_empty() {
                        ctrl_prop.refresh_all_players();
                    }
                },
            );

            {
                let mut guard = ctrl_init.inner.borrow_mut();
                guard.conn = Some(conn);
                guard._subs = vec![sub1, sub2];
            }

            ctrl_init.discover_players().await;
        });

        ctrl
    }

    pub fn action(&self, action: MediaAction) {
        let (conn, bus) = {
            let guard = self.inner.borrow();
            (guard.conn.clone(), guard.active_bus.clone())
        };
        let (Some(conn), Some(bus)) = (conn, bus) else {
            return;
        };
        let method = match action {
            MediaAction::PlayPause => "PlayPause",
            MediaAction::Next => "Next",
            MediaAction::Previous => "Previous",
        };
        glib::spawn_future_local(async move {
            let _ = conn
                .call_future(
                    Some(&bus),
                    MPRIS_PATH,
                    MPRIS_PLAYER_IFACE,
                    method,
                    None,
                    None,
                    gio::DBusCallFlags::NONE,
                    1500,
                )
                .await;
        });
    }

    async fn discover_players(&self) {
        let Some(conn) = self.inner.borrow().conn.clone() else {
            return;
        };
        let Ok(reply) = conn
            .call_future(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "ListNames",
                None,
                None,
                gio::DBusCallFlags::NONE,
                1500,
            )
            .await
        else {
            return;
        };

        let names_var = reply.child_value(0);
        for i in 0..names_var.n_children() {
            if let Some(name) = names_var.child_value(i).get::<String>()
                && name.starts_with(MPRIS_PREFIX)
            {
                self.fetch_player(name);
            }
        }
    }

    fn refresh_all_players(&self) {
        let names: Vec<String> = self.inner.borrow().players.keys().cloned().collect();
        if names.is_empty() {
            let ctrl = self.clone();
            glib::spawn_future_local(async move {
                ctrl.discover_players().await;
            });
            return;
        }
        for name in names {
            self.fetch_player(name);
        }
    }

    fn fetch_player(&self, bus_name: String) {
        let ctrl = self.clone();
        glib::spawn_future_local(async move {
            let Some(conn) = ctrl.inner.borrow().conn.clone() else {
                return;
            };
            let params = (MPRIS_PLAYER_IFACE,).to_variant();
            let Ok(reply) = conn
                .call_future(
                    Some(&bus_name),
                    MPRIS_PATH,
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

            let state = parse_mpris_properties(&bus_name, &reply.child_value(0));
            ctrl.upsert_player(state);
        });
    }

    fn upsert_player(&self, state: MediaState) {
        let (emit_state, cb) = {
            let mut guard = self.inner.borrow_mut();
            guard.players.insert(state.bus_name.clone(), state);
            let chosen = pick_active_player(&guard.players);
            guard.active_bus = chosen.as_ref().map(|s| s.bus_name.clone());
            (chosen.unwrap_or_default(), Rc::clone(&guard.on_change))
        };
        cb(&emit_state);
    }

    fn remove_player(&self, bus_name: &str) {
        let (emit_state, cb) = {
            let mut guard = self.inner.borrow_mut();
            if guard.players.remove(bus_name).is_none() {
                return;
            }
            let chosen = pick_active_player(&guard.players);
            guard.active_bus = chosen.as_ref().map(|s| s.bus_name.clone());
            (chosen.unwrap_or_default(), Rc::clone(&guard.on_change))
        };
        cb(&emit_state);
    }
}

fn pick_active_player(players: &HashMap<String, MediaState>) -> Option<MediaState> {
    let mut list: Vec<&MediaState> = players.values().collect();
    list.sort_by(|a, b| {
        b.playing
            .cmp(&a.playing)
            .then_with(|| (!b.title.is_empty()).cmp(&(!a.title.is_empty())))
            .then_with(|| a.bus_name.cmp(&b.bus_name))
    });
    list.into_iter().next().cloned()
}

pub fn pretty_player_name(bus_name: &str) -> String {
    let raw = bus_name
        .strip_prefix(MPRIS_PREFIX)
        .unwrap_or(bus_name)
        .split('.')
        .next()
        .unwrap_or("Player");
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Player".to_owned(),
    }
}

fn parse_mpris_properties(bus_name: &str, dict: &glib::Variant) -> MediaState {
    let mut playing = false;
    let mut title = String::new();
    let mut artist = String::new();
    let mut art_url = String::new();

    for i in 0..dict.n_children() {
        let entry = dict.child_value(i);
        if entry.n_children() < 2 {
            continue;
        }
        let key = entry.child_value(0).get::<String>().unwrap_or_default();
        let Some(val) = entry.child_value(1).as_variant() else {
            continue;
        };
        match key.as_str() {
            "PlaybackStatus" => {
                playing = val.get::<String>().as_deref() == Some("Playing");
            }
            "Metadata" => {
                for j in 0..val.n_children() {
                    let meta = val.child_value(j);
                    if meta.n_children() < 2 {
                        continue;
                    }
                    let mk = meta.child_value(0).get::<String>().unwrap_or_default();
                    let Some(mv) = meta.child_value(1).as_variant() else {
                        continue;
                    };
                    if mk == "xesam:title" {
                        title = mv.get::<String>().unwrap_or_default();
                    } else if mk == "mpris:artUrl" {
                        art_url = mv.get::<String>().unwrap_or_default();
                    } else if mk == "xesam:artist" {
                        let mut parts = Vec::new();
                        for k in 0..mv.n_children() {
                            if let Some(a) = mv.child_value(k).get::<String>()
                                && !a.trim().is_empty()
                            {
                                parts.push(a);
                            }
                        }
                        artist = parts.join(", ");
                    }
                }
            }
            _ => {}
        }
    }

    MediaState {
        available: true,
        bus_name: bus_name.to_owned(),
        player_name: pretty_player_name(bus_name),
        title,
        artist,
        art_url,
        playing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_mpris_bus_name_and_prefers_playing_player() {
        assert_eq!(pretty_player_name("org.mpris.MediaPlayer2.spotify"), "Spotify");
        assert_eq!(
            pretty_player_name("org.mpris.MediaPlayer2.chromium.instance123"),
            "Chromium"
        );

        let mut map = HashMap::new();
        map.insert(
            "a".to_owned(),
            MediaState {
                available: true,
                bus_name: "a".to_owned(),
                player_name: "A".to_owned(),
                title: "Paused".to_owned(),
                artist: String::new(),
                art_url: String::new(),
                playing: false,
            },
        );
        map.insert(
            "b".to_owned(),
            MediaState {
                available: true,
                bus_name: "b".to_owned(),
                player_name: "B".to_owned(),
                title: "Playing".to_owned(),
                artist: String::new(),
                art_url: String::new(),
                playing: true,
            },
        );
        assert_eq!(pick_active_player(&map).unwrap().bus_name, "b");
    }
}

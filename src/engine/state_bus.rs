#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gtk4::glib;

use super::value::Value;

/// Opaque handle returned by [`StateBus::subscribe`] to cleanly detach a listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubscriptionId(u64);

pub type SubscriberFn = Rc<dyn Fn(&Value)>;
pub type AnySubscriberFn = Rc<dyn Fn(&str, &Value)>;
pub type ActionFn = Rc<dyn Fn(&[Value]) -> Result<(), String>>;
type PendingKeyNotifies = Vec<(SubscriberFn, Value)>;
type PendingAnyNotifies = Vec<(AnySubscriberFn, String, Value)>;

/// Single-thread registry mapping action names (e.g. `"audio.step"`, `"overlay.toggle"`)
/// to native Rust handlers without `Arc<Mutex>`.
#[derive(Clone, Default)]
pub struct ActionRegistry {
    handlers: Rc<RefCell<HashMap<String, ActionFn>>>,
}

impl ActionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an infallible action handler. Replaces any prior handler with the same name.
    pub fn register(&self, name: impl Into<String>, handler: impl Fn(&[Value]) + 'static) {
        self.register_checked(name, move |args| {
            handler(args);
            Ok(())
        });
    }

    /// Registers a fallible action handler that can report invalid arguments cleanly.
    pub fn register_checked(
        &self,
        name: impl Into<String>,
        handler: impl Fn(&[Value]) -> Result<(), String> + 'static,
    ) {
        let prev = self
            .handlers
            .borrow_mut()
            .insert(name.into(), Rc::new(handler));
        drop(prev);
    }

    pub fn unregister(&self, name: &str) -> bool {
        let removed = self.handlers.borrow_mut().remove(name);
        let existed = removed.is_some();
        drop(removed);
        existed
    }

    pub fn has_action(&self, name: &str) -> bool {
        self.handlers.borrow().contains_key(name)
    }

    /// Invokes a registered action by name. Never holds the `RefCell` borrow across the callback
    /// so actions can safely mutate [`StateBus`] or trigger nested actions.
    pub fn dispatch(&self, name: &str, args: &[Value]) -> Result<(), String> {
        let handler = self.handlers.borrow().get(name).cloned();
        match handler {
            Some(cb) => cb(args),
            None => Err(format!("aksi tidak dikenal: '{name}'")),
        }
    }

    pub fn action_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.handlers.borrow().keys().cloned().collect();
        names.sort();
        names
    }
}

struct SubscriptionEntry {
    id: SubscriptionId,
    callback: SubscriberFn,
}

struct AnySubscriptionEntry {
    id: SubscriptionId,
    callback: AnySubscriberFn,
}

#[derive(Default)]
struct StateBusInner {
    values: HashMap<String, Value>,
    subscribers: HashMap<String, Vec<SubscriptionEntry>>,
    any_subscribers: Vec<AnySubscriptionEntry>,
    id_to_key: HashMap<SubscriptionId, String>,
    next_id: u64,
    // Frame-coalescing queue: deduplicates multiple UI callbacks scheduled in the same tick.
    next_coalesce_id: u64,
    pending_coalesced_order: Vec<u64>,
    pending_coalesced_set: HashSet<u64>,
    pending_coalesced_cbs: HashMap<u64, Rc<dyn Fn()>>,
    flush_scheduled: bool,
    flush_source: Option<glib::SourceId>,
}

/// Fine-grained reactive signal store + [`ActionRegistry`] living strictly on the GTK4 main
/// thread (`Rc<RefCell<_>>`, zero `Arc<Mutex>`, zero Virtual DOM).
///
/// Subscribers are only notified when a key's value actually changes (`old != new`),
/// and borrows are always released before callbacks run so re-entrant updates are safe.
#[derive(Clone, Default)]
pub struct StateBus {
    inner: Rc<RefCell<StateBusInner>>,
    actions: ActionRegistry,
}

impl StateBus {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn actions(&self) -> &ActionRegistry {
        &self.actions
    }

    pub fn register_action(&self, name: impl Into<String>, handler: impl Fn(&[Value]) + 'static) {
        self.actions.register(name, handler);
    }

    pub fn register_action_checked(
        &self,
        name: impl Into<String>,
        handler: impl Fn(&[Value]) -> Result<(), String> + 'static,
    ) {
        self.actions.register_checked(name, handler);
    }

    pub fn dispatch(&self, name: &str, args: &[Value]) -> Result<(), String> {
        self.actions.dispatch(name, args)
    }

    /// Reads a key from the store. Checks exact key first (`O(1)`), then falls back to
    /// resolving nested `Map`/`List` paths against the longest matching prefix key
    /// (e.g. `"source.weather.temp"` resolved inside `"source.weather"`).
    pub fn get(&self, path: &str) -> Value {
        let guard = self.inner.borrow();
        if let Some(val) = guard.values.get(path) {
            return val.clone();
        }
        resolve_nested_from_map(&guard.values, path).unwrap_or(Value::Null)
    }

    /// Updates a signal key and notifies direct subscribers (plus any descendant path subscribers
    /// when updating a `Value::Map`) strictly if the value changed. Returns `true` if updated.
    pub fn set(&self, key: impl Into<String>, value: impl Into<Value>) -> bool {
        let key = key.into();
        let new_val = value.into();

        let (pending, any_pending): (PendingKeyNotifies, PendingAnyNotifies) = {
            let mut guard = self.inner.borrow_mut();
            let old_val = guard.values.get(&key);
            if old_val == Some(&new_val) {
                return false;
            }
            let old_cloned = old_val.cloned();

            let mut to_notify = Vec::new();
            if let Some(entries) = guard.subscribers.get(&key) {
                for entry in entries {
                    to_notify.push((Rc::clone(&entry.callback), new_val.clone()));
                }
            }

            if matches!(new_val, Value::Map(_) | Value::List(_))
                || matches!(old_cloned, Some(Value::Map(_) | Value::List(_)))
            {
                let prefix = format!("{key}.");
                for (sub_key, entries) in &guard.subscribers {
                    if let Some(rest) = sub_key.strip_prefix(&prefix) {
                        if guard.values.contains_key(sub_key) {
                            continue;
                        }
                        let old_sub = old_cloned
                            .as_ref()
                            .and_then(|v| v.get_dotted(rest))
                            .cloned()
                            .unwrap_or(Value::Null);
                        let new_sub = new_val.get_dotted(rest).cloned().unwrap_or(Value::Null);
                        if old_sub != new_sub {
                            for entry in entries {
                                to_notify.push((Rc::clone(&entry.callback), new_sub.clone()));
                            }
                        }
                    }
                }
            }

            let any_notify: Vec<(AnySubscriberFn, String, Value)> = guard
                .any_subscribers
                .iter()
                .map(|e| (Rc::clone(&e.callback), key.clone(), new_val.clone()))
                .collect();

            guard.values.insert(key, new_val);
            (to_notify, any_notify)
        };

        for (cb, val) in pending {
            cb(&val);
        }
        for (cb, k, val) in any_pending {
            cb(&k, &val);
        }
        true
    }

    /// Removes a key (equivalent to resetting to `Value::Null` for subscribers).
    pub fn remove(&self, key: &str) -> bool {
        let pending: Vec<SubscriberFn> = {
            let mut guard = self.inner.borrow_mut();
            let Some(old) = guard.values.remove(key) else {
                return false;
            };
            if old.is_null() {
                return false;
            }
            guard
                .subscribers
                .get(key)
                .map(|entries| entries.iter().map(|e| Rc::clone(&e.callback)).collect())
                .unwrap_or_default()
        };

        for cb in pending {
            cb(&Value::Null);
        }
        true
    }

    /// Subscribes to changes on a single exact key. The callback is NOT invoked immediately;
    /// it fires only when the key's value actually changes.
    pub fn subscribe(
        &self,
        key: impl Into<String>,
        callback: impl Fn(&Value) + 'static,
    ) -> SubscriptionId {
        let key = key.into();
        let mut guard = self.inner.borrow_mut();
        guard.next_id = guard.next_id.wrapping_add(1).max(1);
        let id = SubscriptionId(guard.next_id);
        guard
            .subscribers
            .entry(key.clone())
            .or_default()
            .push(SubscriptionEntry {
                id,
                callback: Rc::new(callback),
            });
        guard.id_to_key.insert(id, key);
        id
    }

    /// Subscribes one callback to a set of keys (typically from `Expr::referenced_keys()`).
    pub fn subscribe_many<I, S>(
        &self,
        keys: I,
        callback: impl Fn() + 'static,
    ) -> Vec<SubscriptionId>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let cb: Rc<dyn Fn()> = Rc::new(callback);
        let mut ids = Vec::new();
        for key in keys {
            let cb_clone = Rc::clone(&cb);
            ids.push(self.subscribe(key, move |_| cb_clone()));
        }
        ids
    }

    /// Subscribes one callback to multiple keys with **frame coalescing**: when several
    /// referenced signals mutate in the same tick (e.g. startup or wake from suspend),
    /// `callback` runs at most once during the next main-loop idle pass.
    pub fn subscribe_many_coalesced<I, S>(
        &self,
        keys: I,
        callback: impl Fn() + 'static,
    ) -> Vec<SubscriptionId>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let coalesce_id = {
            let mut guard = self.inner.borrow_mut();
            guard.next_coalesce_id = guard.next_coalesce_id.wrapping_add(1).max(1);
            guard.next_coalesce_id
        };
        let cb: Rc<dyn Fn()> = Rc::new(callback);
        let mut ids = Vec::new();
        for key in keys {
            let bus_ref = self.clone();
            let cb_clone = Rc::clone(&cb);
            ids.push(self.subscribe(key, move |_| {
                bus_ref.enqueue_coalesced(coalesce_id, Rc::clone(&cb_clone));
            }));
        }
        ids
    }

    fn enqueue_coalesced(&self, coalesce_id: u64, cb: Rc<dyn Fn()>) {
        let should_schedule = {
            let mut guard = self.inner.borrow_mut();
            if guard.pending_coalesced_set.insert(coalesce_id) {
                guard.pending_coalesced_order.push(coalesce_id);
                guard.pending_coalesced_cbs.insert(coalesce_id, cb);
            }
            if !guard.flush_scheduled {
                guard.flush_scheduled = true;
                true
            } else {
                false
            }
        };

        if should_schedule {
            let bus_flush = self.clone();
            let src_id = glib::idle_add_local_once(move || {
                bus_flush.inner.borrow_mut().flush_source = None;
                bus_flush.flush_coalesced();
            });
            self.inner.borrow_mut().flush_source = Some(src_id);
        }
    }

    /// Runs all queued frame-coalesced callbacks immediately (deduplicated per subscriber).
    pub fn flush_coalesced(&self) -> usize {
        let (batch, leftover_cbs, pending_src) = {
            let mut guard = self.inner.borrow_mut();
            guard.flush_scheduled = false;
            let src = guard.flush_source.take();
            guard.pending_coalesced_set.clear();
            let order = std::mem::take(&mut guard.pending_coalesced_order);
            let mut cbs = std::mem::take(&mut guard.pending_coalesced_cbs);
            let batch = order
                .into_iter()
                .filter_map(|id| cbs.remove(&id))
                .collect::<Vec<_>>();
            (batch, cbs, src)
        };
        drop(leftover_cbs);
        if let Some(src) = pending_src {
            src.remove();
        }
        let count = batch.len();
        for cb in batch {
            cb();
        }
        count
    }

    pub fn pending_coalesced_count(&self) -> usize {
        self.inner.borrow().pending_coalesced_order.len()
    }

    /// Subscribes to ALL key changes (used by `shellie inspect --watch`).
    pub fn subscribe_any(&self, callback: impl Fn(&str, &Value) + 'static) -> SubscriptionId {
        let mut guard = self.inner.borrow_mut();
        guard.next_id = guard.next_id.wrapping_add(1).max(1);
        let id = SubscriptionId(guard.next_id);
        guard.any_subscribers.push(AnySubscriptionEntry {
            id,
            callback: Rc::new(callback),
        });
        id
    }

    /// Detaches a single subscription by ID (supports both key-specific and wildcard subscriptions).
    /// Removed callback closures are dropped strictly after releasing `RefCell`'s mutable borrow
    /// so nested `SubscriptionGroup::drop()` calls can unsubscribe safely without panicking.
    pub fn unsubscribe(&self, id: SubscriptionId) -> bool {
        let (removed_keyed, removed_any): (Option<SubscriptionEntry>, Option<AnySubscriptionEntry>) =
        {
            let mut guard = self.inner.borrow_mut();
            if let Some(key) = guard.id_to_key.remove(&id) {
                let mut extracted = None;
                let mut remove_bucket = false;
                if let Some(entries) = guard.subscribers.get_mut(&key) {
                    if let Some(idx) = entries.iter().position(|e| e.id == id) {
                        extracted = Some(entries.remove(idx));
                    }
                    remove_bucket = entries.is_empty();
                }
                if remove_bucket {
                    guard.subscribers.remove(&key);
                }
                (extracted, None)
            } else {
                let extracted = guard
                    .any_subscribers
                    .iter()
                    .position(|e| e.id == id)
                    .map(|idx| guard.any_subscribers.remove(idx));
                (None, extracted)
            }
        };
        let existed = removed_keyed.is_some() || removed_any.is_some();
        drop(removed_keyed);
        drop(removed_any);
        existed
    }

    pub fn unsubscribe_all(&self, ids: &[SubscriptionId]) {
        if ids.is_empty() {
            return;
        }
        let (removed_keyed, removed_any): (Vec<SubscriptionEntry>, Vec<AnySubscriptionEntry>) = {
            let mut guard = self.inner.borrow_mut();
            let mut keyed = Vec::new();
            let mut any = Vec::new();
            for &id in ids {
                if let Some(key) = guard.id_to_key.remove(&id) {
                    let mut remove_bucket = false;
                    if let Some(entries) = guard.subscribers.get_mut(&key) {
                        if let Some(idx) = entries.iter().position(|e| e.id == id) {
                            keyed.push(entries.remove(idx));
                        }
                        remove_bucket = entries.is_empty();
                    }
                    if remove_bucket {
                        guard.subscribers.remove(&key);
                    }
                } else if let Some(idx) = guard.any_subscribers.iter().position(|e| e.id == id) {
                    any.push(guard.any_subscribers.remove(idx));
                }
            }
            (keyed, any)
        };
        drop(removed_keyed);
        drop(removed_any);
    }

    pub fn subscriber_count(&self) -> usize {
        let guard = self.inner.borrow();
        guard.id_to_key.len() + guard.any_subscribers.len()
    }

    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.inner.borrow().values.keys().cloned().collect();
        keys.sort();
        keys
    }

    /// Returns a sorted snapshot of every `(key, Value)` pair currently stored in `StateBus`.
    pub fn snapshot(&self) -> Vec<(String, Value)> {
        let guard = self.inner.borrow();
        let mut pairs: Vec<(String, Value)> = guard
            .values
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        pairs
    }
}

fn resolve_nested_from_map(values: &HashMap<String, Value>, path: &str) -> Option<Value> {
    let mut split_at = path.len();
    while let Some(dot) = path[..split_at].rfind('.') {
        let prefix = &path[..dot];
        let rest = &path[dot + 1..];
        if let Some(root) = values.get(prefix) {
            return root.get_dotted(rest).cloned();
        }
        split_at = dot;
    }
    None
}

/// RAII group that automatically unsubscribes all registered [`SubscriptionId`]s when dropped
/// (useful when unmounting dynamic `<for>` rows, lazy overlays, or reloading templates).
pub struct SubscriptionGroup {
    bus: StateBus,
    ids: Vec<SubscriptionId>,
}

impl SubscriptionGroup {
    pub fn new(bus: StateBus) -> Self {
        Self {
            bus,
            ids: Vec::new(),
        }
    }

    pub fn push(&mut self, id: SubscriptionId) {
        self.ids.push(id);
    }

    pub fn extend(&mut self, ids: impl IntoIterator<Item = SubscriptionId>) {
        self.ids.extend(ids);
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn clear(&mut self) {
        self.bus.unsubscribe_all(&self.ids);
        self.ids.clear();
    }
}

impl Drop for SubscriptionGroup {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::BTreeMap;

    #[test]
    fn notifies_subscribers_only_when_value_changes() {
        let bus = StateBus::new();
        let hits = Rc::new(Cell::new(0usize));
        let last = Rc::new(RefCell::new(Value::Null));

        let hits_cb = Rc::clone(&hits);
        let last_cb = Rc::clone(&last);
        let sub_id = bus.subscribe("audio.volume", move |val| {
            hits_cb.set(hits_cb.get() + 1);
            *last_cb.borrow_mut() = val.clone();
        });

        assert!(bus.set("audio.volume", 50i64));
        assert_eq!(hits.get(), 1);
        assert_eq!(*last.borrow(), Value::Int(50));

        assert!(!bus.set("audio.volume", 50i64));
        assert_eq!(hits.get(), 1);

        assert!(bus.set("clock.time", "17:00"));
        assert_eq!(hits.get(), 1);

        assert!(bus.set("audio.volume", 75i64));
        assert_eq!(hits.get(), 2);
        assert_eq!(*last.borrow(), Value::Int(75));

        assert!(bus.unsubscribe(sub_id));
        assert!(!bus.unsubscribe(sub_id));
        assert_eq!(bus.subscriber_count(), 0);

        assert!(bus.set("audio.volume", 80i64));
        assert_eq!(hits.get(), 2);
    }

    #[test]
    fn frame_coalescing_deduplicates_multi_key_updates() {
        let ctx = gtk4::glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let _guard = loop {
            match ctx.acquire() {
                Ok(g) => break g,
                Err(_) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("acquire main context: {e}"),
            }
        };

        let bus = StateBus::new();
        let hits = Rc::new(Cell::new(0usize));
        let hits_cb = Rc::clone(&hits);
        let ids = bus.subscribe_many_coalesced(["media.title", "media.artist", "media.playing"], move || {
            hits_cb.set(hits_cb.get() + 1);
        });
        assert_eq!(ids.len(), 3);

        bus.set("media.title", "Song A");
        bus.set("media.artist", "Artist A");
        bus.set("media.playing", true);
        assert_eq!(bus.pending_coalesced_count(), 1);
        assert_eq!(hits.get(), 0);

        assert_eq!(bus.flush_coalesced(), 1);
        assert_eq!(hits.get(), 1);
        assert_eq!(bus.pending_coalesced_count(), 0);

        bus.unsubscribe_all(&ids);
        assert_eq!(bus.subscriber_count(), 0);
    }

    #[test]
    fn supports_reentrant_set_and_action_dispatch_without_borrow_panic() {
        let bus = StateBus::new();
        let observed = Rc::new(RefCell::new(Vec::new()));

        let bus_for_sub = bus.clone();
        bus.subscribe("audio.volume", move |val| {
            let muted = val.as_i64().unwrap_or(0) == 0;
            bus_for_sub.set("audio.muted", muted);
        });

        let obs_cb = Rc::clone(&observed);
        bus.subscribe("audio.muted", move |val| {
            obs_cb.borrow_mut().push(val.as_bool());
        });

        let bus_for_action = bus.clone();
        bus.register_action("audio.set_volume", move |args| {
            if let Some(v) = args.first().and_then(Value::as_i64) {
                bus_for_action.set("audio.volume", v.clamp(0, 150));
            }
        });

        bus.dispatch("audio.set_volume", &[Value::Int(0)]).unwrap();
        bus.dispatch("audio.set_volume", &[Value::Int(40)]).unwrap();
        assert_eq!(*observed.borrow(), vec![true, false]);
        assert_eq!(bus.get("audio.volume"), Value::Int(40));
        assert!(bus.dispatch("unknown.action", &[]).is_err());
    }

    #[test]
    fn resolves_and_notifies_nested_map_paths_fine_grained() {
        let bus = StateBus::new();
        let temp_hits = Rc::new(Cell::new(0usize));
        let hum_hits = Rc::new(Cell::new(0usize));

        let t_cb = Rc::clone(&temp_hits);
        bus.subscribe("source.weather.temp", move |_| t_cb.set(t_cb.get() + 1));
        let h_cb = Rc::clone(&hum_hits);
        bus.subscribe("source.weather.humidity", move |_| h_cb.set(h_cb.get() + 1));

        let mut map = BTreeMap::new();
        map.insert("temp".to_owned(), Value::Int(28));
        map.insert("humidity".to_owned(), Value::Int(70));
        bus.set("source.weather", Value::Map(map.clone()));

        assert_eq!(bus.get("source.weather.temp"), Value::Int(28));
        assert_eq!(temp_hits.get(), 1);
        assert_eq!(hum_hits.get(), 1);

        map.insert("humidity".to_owned(), Value::Int(75));
        bus.set("source.weather", Value::Map(map));
        assert_eq!(temp_hits.get(), 1);
        assert_eq!(hum_hits.get(), 2);
    }

    #[test]
    fn subscription_group_cleans_up_on_drop() {
        let bus = StateBus::new();
        {
            let mut group = SubscriptionGroup::new(bus.clone());
            group.push(bus.subscribe("x", |_| {}));
            group.extend(bus.subscribe_many(["a", "b", "c"], || {}));
            assert_eq!(bus.subscriber_count(), 4);
        }
        assert_eq!(bus.subscriber_count(), 0);
    }

    #[test]
    fn supports_remove_keys_and_action_registry_introspection() {
        let bus = StateBus::new();
        let removed_to_null = Rc::new(Cell::new(false));
        let flag = Rc::clone(&removed_to_null);
        bus.subscribe("temp.flag", move |v| {
            if v.is_null() {
                flag.set(true);
            }
        });

        bus.set("temp.flag", true);
        bus.set("alpha.key", 1i64);
        assert_eq!(bus.keys(), vec!["alpha.key".to_owned(), "temp.flag".to_owned()]);
        assert!(bus.remove("temp.flag"));
        assert!(!bus.remove("temp.flag"));
        assert!(removed_to_null.get());

        let reg = ActionRegistry::new();
        reg.register("b.act", |_| {});
        reg.register("a.act", |_| {});
        assert!(reg.has_action("a.act"));
        assert_eq!(reg.action_names(), vec!["a.act".to_owned(), "b.act".to_owned()]);
        assert!(reg.unregister("a.act"));
        assert!(!reg.has_action("a.act"));
        assert!(bus.actions().action_names().is_empty());
    }

    #[test]
    fn unsubscribe_allows_reentrant_subscription_group_drop() {
        let bus = StateBus::new();
        let mut inner_group = SubscriptionGroup::new(bus.clone());
        let inner_id = bus.subscribe("nested.key", |_| {});
        inner_group.push(inner_id);

        // Hold `inner_group` inside the outer callback so dropping the outer
        // SubscriptionEntry triggers `SubscriptionGroup::drop()` -> `bus.unsubscribe()`.
        let outer_id = bus.subscribe("outer.key", move |_| {
            let _keep_alive = &inner_group;
        });

        assert_eq!(bus.subscriber_count(), 2);
        assert!(bus.unsubscribe(outer_id));
        assert_eq!(bus.subscriber_count(), 0);

        // Also cover `unsubscribe_all` path.
        let mut g2 = SubscriptionGroup::new(bus.clone());
        g2.push(bus.subscribe("nested.two", |_| {}));
        let outer2 = bus.subscribe("outer.two", move |_| {
            let _keep_alive = &g2;
        });
        assert_eq!(bus.subscriber_count(), 2);
        bus.unsubscribe_all(&[outer2]);
        assert_eq!(bus.subscriber_count(), 0);
    }
}

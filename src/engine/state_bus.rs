#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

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
        self.handlers
            .borrow_mut()
            .insert(name.into(), Rc::new(handler));
    }

    pub fn unregister(&self, name: &str) -> bool {
        self.handlers.borrow_mut().remove(name).is_some()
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

            // If storing or replacing a structured Value::Map/List (e.g. `source.weather` or
            // `niri.active_window`), notify any fine-grained subscribers on descendant paths
            // whose resolved sub-value changed (unless shadowed by an explicit leaf key).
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

    /// Subscribes to ALL key changes (used by `ashell inspect --watch`).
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
    pub fn unsubscribe(&self, id: SubscriptionId) -> bool {
        let mut guard = self.inner.borrow_mut();
        if let Some(key) = guard.id_to_key.remove(&id) {
            let mut remove_bucket = false;
            let mut removed = false;
            if let Some(entries) = guard.subscribers.get_mut(&key) {
                let before = entries.len();
                entries.retain(|e| e.id != id);
                removed = entries.len() < before;
                remove_bucket = entries.is_empty();
            }
            if remove_bucket {
                guard.subscribers.remove(&key);
            }
            return removed;
        }
        let before = guard.any_subscribers.len();
        guard.any_subscribers.retain(|e| e.id != id);
        guard.any_subscribers.len() < before
    }

    pub fn unsubscribe_all(&self, ids: &[SubscriptionId]) {
        for &id in ids {
            self.unsubscribe(id);
        }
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
/// (useful when unmounting dynamic `<for>` rows or reloading templates).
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

        // Same value -> no callback invocation.
        assert!(!bus.set("audio.volume", 50i64));
        assert_eq!(hits.get(), 1);

        // Unrelated key -> no callback invocation.
        assert!(bus.set("clock.time", "17:00"));
        assert_eq!(hits.get(), 1);

        // Changed value -> fires again.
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

        // Only humidity changes -> temp subscriber must NOT re-fire!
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
}

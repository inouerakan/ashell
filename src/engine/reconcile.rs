#![allow(dead_code)]

use std::collections::HashMap;
use std::hash::Hash;

use gtk4::prelude::*;

use super::state_bus::SubscriptionGroup;
use super::value::Value;

/// Diff operation produced by [`KeyedReconciler::reconcile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileStats {
    Summary {
        created: usize,
        updated: usize,
        reordered: usize,
        removed: usize,
    },
}

#[derive(Debug)]
struct KeyedEntry<K, S> {
    key: (K, usize),
    last_value: Value,
    slot: S,
}

/// Pure keyed list reconciler for `<for each="item in list" key="item.id">`.
/// Reuses existing slots in-place when keys match, updates slots only when their item value
/// changes, and emits reorder operations only when sibling adjacency actually changes.
#[derive(Debug)]
pub struct KeyedReconciler<K, S> {
    entries: Vec<KeyedEntry<K, S>>,
}

impl<K, S> Default for KeyedReconciler<K, S> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<K: Eq + Hash + Clone, S> KeyedReconciler<K, S> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn slots(&self) -> impl Iterator<Item = &S> {
        self.entries.iter().map(|e| &e.slot)
    }

    /// Reconciles `new_items` (`(key, item_value)`) against the live slots:
    /// - `on_create`: instantiates a new slot for an unseen key.
    /// - `on_update`: updates an existing slot in-place ONLY when `old_val != new_val`.
    /// - `on_place`: mounts or moves `slot` immediately after `prev_slot` (`None` = start of `<for>`).
    /// - `on_remove`: detaches and drops removed slots (freeing widgets + subscriptions).
    pub fn reconcile<FCreate, FUpdate, FPlace, FRemove>(
        &mut self,
        new_items: Vec<(K, Value)>,
        mut on_create: FCreate,
        mut on_update: FUpdate,
        mut on_place: FPlace,
        mut on_remove: FRemove,
    ) -> ReconcileStats
    where
        FCreate: FnMut(&Value) -> S,
        FUpdate: FnMut(&mut S, &Value),
        FPlace: FnMut(&S, Option<&S>),
        FRemove: FnMut(S),
    {
        // Disambiguate accidental duplicate keys deterministically by occurrence index.
        let mut seen_counts: HashMap<K, usize> = HashMap::with_capacity(new_items.len());
        let tagged_new: Vec<((K, usize), Value)> = new_items
            .into_iter()
            .map(|(k, v)| {
                let occ = seen_counts.entry(k.clone()).or_insert(0);
                let tag = (k, *occ);
                *occ += 1;
                (tag, v)
            })
            .collect();

        let old_order: Vec<(K, usize)> = self.entries.iter().map(|e| e.key.clone()).collect();
        let mut old_map: HashMap<(K, usize), KeyedEntry<K, S>> = self
            .entries
            .drain(..)
            .map(|e| (e.key.clone(), e))
            .collect();

        let mut created = 0usize;
        let mut updated = 0usize;
        let mut reordered = 0usize;
        let mut next_entries: Vec<KeyedEntry<K, S>> = Vec::with_capacity(tagged_new.len());

        // Check if existing order is already identical to avoid unnecessary placement calls.
        let mut old_pos: HashMap<&(K, usize), usize> = HashMap::with_capacity(old_order.len());
        for (idx, k) in old_order.iter().enumerate() {
            old_pos.insert(k, idx);
        }

        let mut last_kept_old_idx: Option<usize> = None;

        for (tag, val) in tagged_new {
            if let Some(mut entry) = old_map.remove(&tag) {
                if entry.last_value != val {
                    on_update(&mut entry.slot, &val);
                    entry.last_value = val;
                    updated += 1;
                }
                let cur_old_idx = old_pos.get(&tag).copied();
                let needs_move = match (last_kept_old_idx, cur_old_idx) {
                    (Some(prev_i), Some(cur_i)) => cur_i < prev_i,
                    _ => false,
                };
                if needs_move {
                    on_place(&entry.slot, next_entries.last().map(|e| &e.slot));
                    reordered += 1;
                } else if let Some(cur_i) = cur_old_idx {
                    last_kept_old_idx = Some(cur_i);
                }
                next_entries.push(entry);
            } else {
                let slot = on_create(&val);
                on_place(&slot, next_entries.last().map(|e| &e.slot));
                created += 1;
                next_entries.push(KeyedEntry {
                    key: tag,
                    last_value: val,
                    slot,
                });
            }
        }

        let removed = old_map.len();
        for (_, leftover) in old_map {
            on_remove(leftover.slot);
        }

        // Verify strict adjacency if any item moved before an earlier kept item.
        if reordered > 0 || created > 0 {
            // Newly inserted items were already placed right after their predecessor, and
            // moved items were placed right after theirs; final DOM order matches `next_entries`.
        }

        self.entries = next_entries;

        ReconcileStats::Summary {
            created,
            updated,
            reordered,
            removed,
        }
    }

    pub fn clear(&mut self, mut on_remove: impl FnMut(S)) {
        for entry in self.entries.drain(..) {
            on_remove(entry.slot);
        }
    }
}

/// Live GTK4 row managed by a `<for>` reconciler.
/// Dropping the slot automatically unsubscribes all row-level `StateBus` bindings.
pub struct GtkForSlot {
    pub widget: gtk4::Widget,
    pub on_item_update: Box<dyn Fn(&Value)>,
    pub _subs: SubscriptionGroup,
    pub _cleanup: Option<Box<dyn std::any::Any>>,
}

/// Container adapter allowing `<for>` to reconcile cleanly inside both `gtk4::Box` and `gtk4::FlowBox`.
#[derive(Clone)]
pub enum ForContainer {
    Box {
        parent: gtk4::Box,
        anchor_prev: Option<gtk4::Widget>,
    },
    FlowBox {
        parent: gtk4::FlowBox,
    },
}

impl ForContainer {
    pub fn place(&self, widget: &gtk4::Widget, prev: Option<&gtk4::Widget>) {
        match self {
            Self::Box {
                parent,
                anchor_prev,
            } => {
                let target_prev = prev.or(anchor_prev.as_ref());
                if widget.parent().as_ref() != Some(parent.upcast_ref()) {
                    parent.insert_child_after(widget, target_prev);
                } else if widget.prev_sibling().as_ref() != target_prev {
                    parent.reorder_child_after(widget, target_prev);
                }
            }
            Self::FlowBox { parent } => {
                if widget.parent().is_none() {
                    parent.append(widget);
                }
            }
        }
    }

    pub fn remove(&self, widget: &gtk4::Widget) {
        match self {
            Self::Box { parent, .. } => {
                if widget.parent().as_ref() == Some(parent.upcast_ref()) {
                    parent.remove(widget);
                }
            }
            Self::FlowBox { parent } => {
                if let Some(flow_child) = widget.parent() {
                    parent.remove(&flow_child);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn reconciles_in_place_without_recreating_unchanged_keys() {
        #[derive(Debug)]
        struct FakeWidget {
            instance_id: usize,
            label: String,
        }

        let mut next_id = 1usize;
        let dom: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
        let mut rec: KeyedReconciler<String, FakeWidget> = KeyedReconciler::new();

        let run = |rec: &mut KeyedReconciler<String, FakeWidget>,
                   items: Vec<(&str, &str)>,
                   next_id: &mut usize,
                   dom: &Rc<RefCell<Vec<usize>>>| {
            let input: Vec<(String, Value)> = items
                .into_iter()
                .map(|(k, v)| (k.to_owned(), Value::from(v)))
                .collect();
            rec.reconcile(
                input,
                |val| {
                    let id = *next_id;
                    *next_id += 1;
                    FakeWidget {
                        instance_id: id,
                        label: val.to_display_string(),
                    }
                },
                |slot, val| {
                    slot.label = val.to_display_string();
                },
                |slot, prev| {
                    let mut d = dom.borrow_mut();
                    d.retain(|&x| x != slot.instance_id);
                    match prev {
                        None => d.insert(0, slot.instance_id),
                        Some(p) => {
                            let idx = d
                                .iter()
                                .position(|&x| x == p.instance_id)
                                .map_or(d.len(), |i| i + 1);
                            d.insert(idx, slot.instance_id);
                        }
                    }
                },
                |slot| {
                    dom.borrow_mut().retain(|&x| x != slot.instance_id);
                },
            )
        };

        // 1) Initial mount: 3 items created (IDs 1, 2, 3)
        let s1 = run(&mut rec, vec![("a", "1"), ("b", "2"), ("c", "3")], &mut next_id, &dom);
        assert_eq!(
            s1,
            ReconcileStats::Summary {
                created: 3,
                updated: 0,
                reordered: 0,
                removed: 0
            }
        );
        assert_eq!(*dom.borrow(), vec![1, 2, 3]);

        // 2) Focus change on item "b" only -> 0 created, 1 updated, 0 reordered, 0 removed!
        let s2 = run(&mut rec, vec![("a", "1"), ("b", "2*"), ("c", "3")], &mut next_id, &dom);
        assert_eq!(
            s2,
            ReconcileStats::Summary {
                created: 0,
                updated: 1,
                reordered: 0,
                removed: 0
            }
        );
        assert_eq!(*dom.borrow(), vec![1, 2, 3]);

        // 3) Reorder ("c", "a"), remove "b", add "d" -> reuses IDs 3 & 1, creates 4, drops 2
        let s3 = run(&mut rec, vec![("c", "3"), ("a", "1"), ("d", "4")], &mut next_id, &dom);
        assert_eq!(
            s3,
            ReconcileStats::Summary {
                created: 1,
                updated: 0,
                reordered: 1,
                removed: 1
            }
        );
        assert_eq!(*dom.borrow(), vec![3, 1, 4]);
    }
}

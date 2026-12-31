#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;

use super::{AnimBox, StaggerConfig};

type TimerSlot = Rc<RefCell<Option<glib::SourceId>>>;

/// Orchestrates staggered Bento entrance cascades with a `Cell<u64>` generation guard
/// and per-timer cleared `SourceId` slots so neither already-fired nor cancelled timers
/// can ever double-remove a GLib source.
#[derive(Clone, Default)]
pub struct StaggerController {
    generation: Rc<Cell<u64>>,
    pending_timers: Rc<RefCell<Vec<TimerSlot>>>,
}

impl StaggerController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancels all still-pending staggered reveal timers immediately.
    pub fn cancel(&self) {
        self.generation
            .set(self.generation.get().wrapping_add(1));
        let slots: Vec<TimerSlot> = {
            let Ok(mut timers) = self.pending_timers.try_borrow_mut() else {
                return;
            };
            timers.drain(..).collect()
        };
        for slot in slots {
            if let Ok(mut guard) = slot.try_borrow_mut()
                && let Some(src) = guard.take()
            {
                src.remove();
            }
        }
    }

    /// Reveals a sequence of [`AnimBox`] cards with staggered timing (`delay_ms` apart)
    /// up to `cfg.max_items`. Items beyond `max_items` reveal together with the last slot
    /// so long lists stay responsive.
    pub fn reveal(
        &self,
        items: &[AnimBox],
        cfg: &StaggerConfig,
        anim_enabled: bool,
        reduce_motion: bool,
    ) {
        self.cancel();
        if items.is_empty() {
            return;
        }

        if !anim_enabled || reduce_motion || !cfg.enabled || cfg.delay_ms == 0 || cfg.max_items == 0
        {
            for item in items {
                item.open();
            }
            return;
        }

        let current_gen = self.generation.get();
        let cap = cfg.max_items;
        let delay = u64::from(cfg.delay_ms);

        for (idx, item) in items.iter().enumerate() {
            item.snap_closed();
            let slot_idx = idx.min(cap.saturating_sub(1));
            let wait_ms = (slot_idx as u64).saturating_mul(delay);

            if wait_ms == 0 {
                item.open();
                continue;
            }

            let timer_slot: TimerSlot = Rc::new(RefCell::new(None));
            let slot_cb = Rc::clone(&timer_slot);
            let gen_ref = Rc::clone(&self.generation);
            let item_clone = item.clone();
            let src = glib::timeout_add_local_once(Duration::from_millis(wait_ms), move || {
                // GLib automatically removes one-shot sources before running the callback;
                // clear the slot immediately so `cancel()` never calls `SourceId::remove()` on it.
                if let Ok(mut guard) = slot_cb.try_borrow_mut() {
                    *guard = None;
                }
                if gen_ref.get() == current_gen {
                    item_clone.open();
                }
            });
            *timer_slot.borrow_mut() = Some(src);
            if let Ok(mut timers) = self.pending_timers.try_borrow_mut() {
                timers.push(timer_slot);
            }
        }
    }

    #[cfg(test)]
    fn generation_value(&self) -> u64 {
        self.generation.get()
    }
}

/// Computes per-item stagger delay schedule (in milliseconds) for testing & inspection.
#[cfg(test)]
pub fn compute_stagger_delays(count: usize, delay_ms: u32, max_items: usize) -> Vec<u64> {
    if max_items == 0 || delay_ms == 0 {
        return vec![0; count];
    }
    (0..count)
        .map(|i| (i.min(max_items - 1) as u64) * u64::from(delay_ms))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_stagger_delays_at_max_items() {
        let delays = compute_stagger_delays(10, 22, 8);
        assert_eq!(delays, vec![0, 22, 44, 66, 88, 110, 132, 154, 154, 154]);
    }

    #[test]
    fn cancel_advances_generation_to_invalidate_inflight_callbacks() {
        let ctrl = StaggerController::new();
        let g0 = ctrl.generation_value();
        ctrl.cancel();
        let g1 = ctrl.generation_value();
        assert_ne!(g0, g1);
    }
}

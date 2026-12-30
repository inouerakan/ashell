use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use crate::config::ClockConfig;

struct ClockState {
    config: ClockConfig,
    timer_id: Option<glib::SourceId>,
}

pub struct ClockWidget {
    container: gtk4::Box,
    date_label: gtk4::Label,
    time_label: gtk4::Label,
    state: Rc<RefCell<ClockState>>,
}

impl ClockWidget {
    pub fn new(config: ClockConfig) -> Self {
        let container = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .css_classes(["clock", "clock-pill"])
            .build();

        let date_label = gtk4::Label::builder()
            .css_classes(["clock-date"])
            .build();

        let time_label = gtk4::Label::builder()
            .css_classes(["clock-time"])
            .build();

        container.append(&date_label);
        container.append(&time_label);

        let state = Rc::new(RefCell::new(ClockState {
            config,
            timer_id: None,
        }));

        schedule_tick(
            container.downgrade(),
            date_label.clone(),
            time_label.clone(),
            Rc::clone(&state),
        );

        Self {
            container,
            date_label,
            time_label,
            state,
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    pub fn update_config(&self, config: ClockConfig) {
        if let Some(source_id) = self.state.borrow_mut().timer_id.take() {
            source_id.remove();
        }
        self.state.borrow_mut().config = config;
        schedule_tick(
            self.container.downgrade(),
            self.date_label.clone(),
            self.time_label.clone(),
            Rc::clone(&self.state),
        );
    }
}

/// Updates labels immediately and schedules a single-shot timer aligned to the next minute
/// boundary (or next second when `time_format` includes seconds) so idle wakeups stay minimal.
fn schedule_tick(
    weak_container: glib::WeakRef<gtk4::Box>,
    date_label: gtk4::Label,
    time_label: gtk4::Label,
    state: Rc<RefCell<ClockState>>,
) {
    let Ok(now) = glib::DateTime::now_local() else {
        eprintln!("ashell: failed to read local time");
        return;
    };

    let (time_fmt, date_fmt, show_date, needs_seconds) = {
        let guard = state.borrow();
        (
            guard.config.time_format.clone(),
            guard.config.date_format.clone(),
            guard.config.show_date,
            guard.config.needs_seconds(),
        )
    };

    let show_date_label = show_date && !date_fmt.trim().is_empty();
    date_label.set_visible(show_date_label);
    if show_date_label && let Ok(date) = now.format(&date_fmt) {
        date_label.set_text(&date);
    }
    if let Ok(time) = now.format(&time_fmt) {
        time_label.set_text(&time);
    }

    let delay_secs = if needs_seconds {
        1
    } else {
        (60 - now.second().clamp(0, 59)).max(1) as u32
    };

    let state_for_cb = Rc::clone(&state);
    let source_id = glib::timeout_add_seconds_local_once(delay_secs, move || {
        if let Ok(mut guard) = state_for_cb.try_borrow_mut() {
            guard.timer_id = None;
        }
        if weak_container.upgrade().is_some() {
            schedule_tick(weak_container, date_label, time_label, state_for_cb);
        }
    });

    state.borrow_mut().timer_id = Some(source_id);
}

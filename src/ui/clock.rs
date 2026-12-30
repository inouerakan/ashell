use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use crate::config::ClockConfig;

#[derive(Debug, Clone)]
pub struct ClockSnapshot {
    pub time: String,
    pub date: String,
    pub seconds: i64,
    pub iso: String,
}

type ClockTickCb = Rc<dyn Fn(&ClockSnapshot)>;

struct ClockState {
    config: ClockConfig,
    timer_id: Option<glib::SourceId>,
    on_tick: Option<ClockTickCb>,
    last_snapshot: Option<ClockSnapshot>,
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
            on_tick: None,
            last_snapshot: None,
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

    /// Registers a listener invoked on every aligned clock tick (and immediately with the
    /// latest snapshot) without adding a duplicate timer.
    pub fn set_on_tick(&self, cb: impl Fn(&ClockSnapshot) + 'static) {
        let cb: ClockTickCb = Rc::new(cb);
        let latest = {
            let mut guard = self.state.borrow_mut();
            guard.on_tick = Some(Rc::clone(&cb));
            guard.last_snapshot.clone()
        };
        if let Some(snap) = latest {
            cb(&snap);
        }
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
    let date_text = if !date_fmt.trim().is_empty() {
        now.format(&date_fmt).map(|s| s.to_string()).unwrap_or_default()
    } else {
        String::new()
    };
    if show_date_label {
        date_label.set_text(&date_text);
    }
    let time_text = now.format(&time_fmt).map(|s| s.to_string()).unwrap_or_default();
    if !time_text.is_empty() {
        time_label.set_text(&time_text);
    }

    let snapshot = ClockSnapshot {
        time: time_text,
        date: date_text,
        seconds: i64::from(now.second().clamp(0, 59)),
        iso: now
            .format("%Y-%m-%dT%H:%M:%S")
            .map(|s| s.to_string())
            .unwrap_or_default(),
    };
    let on_tick = {
        let mut guard = state.borrow_mut();
        guard.last_snapshot = Some(snapshot.clone());
        guard.on_tick.clone()
    };
    if let Some(cb) = on_tick {
        cb(&snapshot);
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

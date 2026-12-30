use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use crate::config::ClockModuleConfig;

#[derive(Debug, Clone)]
pub struct ClockSnapshot {
    pub time: String,
    pub date: String,
    pub seconds: i64,
    pub iso: String,
}

type ClockTickCb = Rc<dyn Fn(&ClockSnapshot)>;

struct ClockState {
    config: ClockModuleConfig,
    timer_id: Option<glib::SourceId>,
    on_tick: Option<ClockTickCb>,
    on_click: Option<Rc<dyn Fn()>>,
    last_snapshot: Option<ClockSnapshot>,
}

pub struct ClockWidget {
    container: gtk4::Box,
    date_label: gtk4::Label,
    sep_label: gtk4::Label,
    time_label: gtk4::Label,
    badge_dot: gtk4::Box,
    badge_count: gtk4::Label,
    state: Rc<RefCell<ClockState>>,
}

impl ClockWidget {
    pub fn new(config: ClockModuleConfig) -> Self {
        let container = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .valign(gtk4::Align::Center)
            .css_classes(["clock", "clock-pill"])
            .build();

        let date_label = gtk4::Label::builder()
            .css_classes(["clock-date"])
            .build();

        let sep_label = gtk4::Label::builder()
            .css_classes(["clock-sep"])
            .build();

        let time_label = gtk4::Label::builder()
            .css_classes(["clock-time"])
            .build();

        let badge_dot = gtk4::Box::builder()
            .width_request(6)
            .height_request(6)
            .valign(gtk4::Align::Center)
            .margin_start(6)
            .visible(false)
            .css_classes(["notif-dot"])
            .build();

        let badge_count = gtk4::Label::builder()
            .margin_start(6)
            .visible(false)
            .css_classes(["notif-count-badge"])
            .build();

        container.append(&date_label);
        container.append(&sep_label);
        container.append(&time_label);
        container.append(&badge_dot);
        container.append(&badge_count);

        let state = Rc::new(RefCell::new(ClockState {
            config,
            timer_id: None,
            on_tick: None,
            on_click: None,
            last_snapshot: None,
        }));

        {
            let st_click = Rc::clone(&state);
            let click = gtk4::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                let cb = st_click.borrow().on_click.clone();
                if let Some(f) = cb {
                    f();
                }
            });
            container.add_controller(click);
        }

        schedule_tick(
            container.downgrade(),
            date_label.clone(),
            sep_label.clone(),
            time_label.clone(),
            Rc::clone(&state),
        );

        Self {
            container,
            date_label,
            sep_label,
            time_label,
            badge_dot,
            badge_count,
            state,
        }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.container
    }

    pub fn set_on_click(&self, cb: Option<Rc<dyn Fn()>>) {
        let has_cb = cb.is_some();
        self.state.borrow_mut().on_click = cb;
        self.container
            .set_cursor_from_name(has_cb.then_some("pointer"));
    }

    pub fn set_unread_badge(&self, show_dot: bool, count: Option<usize>) {
        self.badge_dot.set_visible(show_dot);
        if let Some(n) = count.filter(|&c| c > 0) {
            self.badge_count.set_label(&n.to_string());
            self.badge_count.set_visible(true);
        } else {
            self.badge_count.set_visible(false);
        }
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

    pub fn update_config(&self, config: ClockModuleConfig) {
        if let Some(source_id) = self.state.borrow_mut().timer_id.take() {
            source_id.remove();
        }
        self.state.borrow_mut().config = config;
        schedule_tick(
            self.container.downgrade(),
            self.date_label.clone(),
            self.sep_label.clone(),
            self.time_label.clone(),
            Rc::clone(&self.state),
        );
    }
}

/// Updates labels immediately and schedules a single-shot timer aligned to the next minute
/// boundary (or next second when `show_seconds` / `%S` is enabled) so idle wakeups stay minimal.
fn schedule_tick(
    weak_container: glib::WeakRef<gtk4::Box>,
    date_label: gtk4::Label,
    sep_label: gtk4::Label,
    time_label: gtk4::Label,
    state: Rc<RefCell<ClockState>>,
) {
    let Ok(now) = glib::DateTime::now_local() else {
        eprintln!("ashell: failed to read local time");
        return;
    };

    let (time_fmt, date_fmt, show_date, separator, needs_seconds) = {
        let guard = state.borrow();
        (
            guard.config.effective_time_format(),
            guard.config.format_date.clone(),
            guard.config.show_date,
            guard.config.separator.clone(),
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
        sep_label.set_text(&separator);
        sep_label.set_visible(!separator.is_empty());
    } else {
        sep_label.set_visible(false);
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
            schedule_tick(
                weak_container,
                date_label,
                sep_label,
                time_label,
                state_for_cb,
            );
        }
    });

    state.borrow_mut().timer_id = Some(source_id);
}

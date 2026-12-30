use gtk4::glib;
use gtk4::prelude::*;

pub struct ClockWidget {
    container: gtk4::Box,
}

impl ClockWidget {
    pub fn new() -> Self {
        let container = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Horizontal)
            .css_classes(["clock"])
            .build();

        let date_label = gtk4::Label::builder()
            .css_classes(["clock-date"])
            .build();

        let time_label = gtk4::Label::builder()
            .css_classes(["clock-time"])
            .build();

        container.append(&date_label);
        container.append(&time_label);

        schedule_tick(container.downgrade(), date_label, time_label);

        Self { container }
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.container
    }
}

/// Updates labels immediately and schedules a single-shot timer aligned to the next minute
/// boundary so the HH:MM clock wakes up only once per minute.
fn schedule_tick(
    weak_container: glib::WeakRef<gtk4::Box>,
    date_label: gtk4::Label,
    time_label: gtk4::Label,
) {
    let Ok(now) = glib::DateTime::now_local() else {
        eprintln!("ashell: failed to read local time");
        return;
    };

    if let Ok(date) = now.format("%a, %d %b") {
        date_label.set_text(&date);
    }
    if let Ok(time) = now.format("%H:%M") {
        time_label.set_text(&time);
    }

    let delay_secs = (60 - now.second().clamp(0, 59)).max(1) as u32;
    glib::timeout_add_seconds_local_once(delay_secs, move || {
        if weak_container.upgrade().is_some() {
            schedule_tick(weak_container, date_label, time_label);
        }
    });
}

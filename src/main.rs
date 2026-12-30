mod niri;
mod ui;
mod wallpaper;

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

const APP_ID: &str = "com.ashell.bar";

fn main() -> glib::ExitCode {
    let app = gtk4::Application::builder()
        .application_id(APP_ID)
        .build();

    app.connect_activate(build_ui);
    app.run()
}

fn build_ui(app: &gtk4::Application) {
    if let Some(existing) = app.active_window() {
        existing.present();
        return;
    }

    let css_monitor = ui::css::load_and_watch();
    let (wp_worker, wp_rx) = wallpaper::spawn_worker();
    let wp_state = wallpaper::WallpaperState::load();

    // Restore the last selected wallpaper in the background without blocking startup.
    if let Some(path) = wp_state.current_wallpaper.clone().filter(|p| p.is_file()) {
        let _ = wp_worker
            .cmd_tx
            .send_blocking(wallpaper::PickerCommand::ApplyWallpaper {
                path,
                report_error: false,
            });
    }

    let bar_cell: Rc<RefCell<Option<ui::StatusBar>>> = Rc::new(RefCell::new(None));
    let bar_for_open = Rc::clone(&bar_cell);

    let picker = ui::wallpaper_picker::WallpaperPicker::new(app, wp_worker, wp_state, move |open| {
        if let Some(bar) = bar_for_open.borrow().as_ref() {
            bar.set_wallpaper_open(open);
        }
    });

    let picker_for_trigger = picker.clone();
    let bar_for_trigger = Rc::clone(&bar_cell);
    let bar = ui::StatusBar::new(move || {
        let bar_height = bar_for_trigger
            .borrow()
            .as_ref()
            .map_or(0, |b| b.widget().height());
        picker_for_trigger.toggle(bar_height);
    });

    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title("ashell")
        .css_classes(["ashell-window"])
        .child(bar.widget())
        .build();

    // Configure layer-shell before the window is realized/presented.
    window.init_layer_shell();
    window.set_namespace(Some("ashell"));
    window.set_layer(Layer::Top);
    window.set_anchor(Edge::Top, true);
    window.set_anchor(Edge::Left, true);
    window.set_anchor(Edge::Right, true);
    window.set_anchor(Edge::Bottom, false);
    window.set_keyboard_mode(KeyboardMode::None);
    window.auto_exclusive_zone_enable();

    *bar_cell.borrow_mut() = Some(bar);

    let (tx, rx) = async_channel::unbounded();
    niri::spawn_event_stream(tx);

    let bar_for_niri = Rc::clone(&bar_cell);
    glib::spawn_future_local(async move {
        // Keep the CSS FileMonitor alive for the lifetime of the UI event loop.
        let _css_monitor = css_monitor;
        while let Ok(msg) = rx.recv().await {
            if let Some(bar) = bar_for_niri.borrow_mut().as_mut() {
                bar.handle_message(msg);
            }
        }
    });

    let picker_for_events = picker.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = wp_rx.recv().await {
            picker_for_events.handle_event(event);
        }
    });

    window.present();
}

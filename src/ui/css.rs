use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use gtk4::gdk;
use gtk4::gio::{self, FileMonitorEvent, prelude::*};

/// Resolves `style.css` preferring the current working directory during development,
/// falling back to the repository root baked at compile time.
fn resolve_style_path() -> PathBuf {
    let cwd_style = PathBuf::from("style.css");
    if cwd_style.exists() {
        return env::current_dir()
            .map(|dir| dir.join("style.css"))
            .unwrap_or(cwd_style);
    }

    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/style.css"))
}

fn reload_css(provider: &gtk4::CssProvider, path: &Path) {
    match fs::read_to_string(path) {
        Ok(css) => provider.load_from_string(&css),
        Err(err) => eprintln!("ashell: failed to read {}: {err}", path.display()),
    }
}

/// Loads `style.css` and watches its parent directory with `gio::FileMonitor` (inotify)
/// so edits — including atomic rename saves — hot-reload on the GTK main loop with zero polling.
///
/// The returned `FileMonitor` must be kept alive for as long as hot-reload is desired.
pub fn load_and_watch() -> Option<gio::FileMonitor> {
    let path = resolve_style_path();
    let provider = gtk4::CssProvider::new();

    provider.connect_parsing_error(|_provider, section, err| {
        eprintln!(
            "ashell: CSS error at line {}: {}",
            section.start_location().lines() + 1,
            err
        );
    });

    reload_css(&provider, &path);

    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_USER,
        );
    }

    let parent = path.parent()?;
    let target_name = path.file_name()?.to_owned();
    let parent_file = gio::File::for_path(parent);

    let monitor = match parent_file.monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("ashell: CSS hot-reload disabled ({}): {err}", path.display());
            return None;
        }
    };

    monitor.connect_changed(move |_monitor, file, other_file, event| {
        let matches = |f: &gio::File| f.basename().as_deref() == Some(Path::new(&target_name));
        let touches_target = matches(file) || other_file.is_some_and(matches);
        if !touches_target {
            return;
        }

        if matches!(
            event,
            FileMonitorEvent::Changed
                | FileMonitorEvent::ChangesDoneHint
                | FileMonitorEvent::Created
                | FileMonitorEvent::MovedIn
                | FileMonitorEvent::Renamed
        ) && path.exists()
        {
            reload_css(&provider, &path);
        }
    });

    Some(monitor)
}

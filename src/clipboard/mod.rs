pub mod store;
pub mod types;

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use async_channel::{Receiver, Sender};

pub use types::{ClipboardCommand, ClipboardContent, ClipboardEntry, ClipboardEvent};

const MONITOR_RETRY_INITIAL: Duration = Duration::from_millis(500);
const MONITOR_RETRY_MAX: Duration = Duration::from_secs(5);

type ClipboardLazyState = (Receiver<ClipboardCommand>, Sender<ClipboardEvent>, usize);

pub struct ClipboardHandle {
    pub cmd_tx: Sender<ClipboardCommand>,
    stopping: Arc<AtomicBool>,
    monitor_child: Arc<Mutex<Option<Child>>>,
    started: AtomicBool,
    lazy_state: Mutex<Option<ClipboardLazyState>>,
}

impl ClipboardHandle {
    /// Spawns `clipboard-worker` and `clipboard-monitor` once on demand.
    pub fn start(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some((cmd_rx, ev_tx, initial_max_entries)) =
            self.lazy_state.lock().ok().and_then(|mut g| g.take())
        else {
            return;
        };

        let worker_tx = ev_tx.clone();
        if let Err(err) = thread::Builder::new()
            .name("clipboard-worker".into())
            .spawn(move || run_worker(cmd_rx, worker_tx, initial_max_entries))
        {
            eprintln!("shellie: gagal spawn clipboard-worker: {err}");
        }

        let mon_cmd_tx = self.cmd_tx.clone();
        let mon_stop = Arc::clone(&self.stopping);
        let mon_child = Arc::clone(&self.monitor_child);
        if let Err(err) = thread::Builder::new()
            .name("clipboard-monitor".into())
            .spawn(move || run_monitor(mon_cmd_tx, mon_stop, mon_child))
        {
            eprintln!("shellie: gagal spawn clipboard-monitor: {err}");
        }
    }

    /// Terminates the `wl-paste --watch` child process cleanly to avoid orphaned/zombie processes.
    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        reap_child(&self.monitor_child);
    }
}

impl Drop for ClipboardHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Allocates the clipboard handle and channel without spawning threads or `wl-paste --watch`.
pub fn create_clipboard_lazy(initial_max_entries: usize) -> (ClipboardHandle, Receiver<ClipboardEvent>) {
    let (cmd_tx, cmd_rx) = async_channel::unbounded();
    let (ev_tx, ev_rx) = async_channel::unbounded();
    (
        ClipboardHandle {
            cmd_tx,
            stopping: Arc::new(AtomicBool::new(false)),
            monitor_child: Arc::new(Mutex::new(None)),
            started: AtomicBool::new(false),
            lazy_state: Mutex::new(Some((cmd_rx, ev_tx, initial_max_entries))),
        },
        ev_rx,
    )
}

fn reap_child(monitor_child: &Mutex<Option<Child>>) {
    if let Ok(mut guard) = monitor_child.lock()
        && let Some(mut child) = guard.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn run_monitor(
    cmd_tx: Sender<ClipboardCommand>,
    stopping: Arc<AtomicBool>,
    monitor_child: Arc<Mutex<Option<Child>>>,
) {
    let mut backoff = MONITOR_RETRY_INITIAL;

    while !stopping.load(Ordering::SeqCst) {
        let mut cmd = Command::new("wl-paste");
        cmd.args(["--watch", "echo", "1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        crate::util::process::set_parent_death_signal(&mut cmd);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                eprintln!("shellie: gagal menjalankan wl-paste --watch: {err}");
                if stopping.load(Ordering::SeqCst) || cmd_tx.is_closed() {
                    return;
                }
                thread::sleep(backoff);
                backoff = (backoff * 2).min(MONITOR_RETRY_MAX);
                continue;
            }
        };

        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return;
        };

        if let Ok(mut guard) = monitor_child.lock() {
            if stopping.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            *guard = Some(child);
        }

        backoff = MONITOR_RETRY_INITIAL;
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();

        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if stopping.load(Ordering::SeqCst) {
                        break;
                    }
                    if cmd_tx.send_blocking(ClipboardCommand::Capture).is_err() {
                        reap_child(&monitor_child);
                        return;
                    }
                }
            }
        }

        reap_child(&monitor_child);

        if stopping.load(Ordering::SeqCst) || cmd_tx.is_closed() {
            return;
        }
        thread::sleep(backoff);
        backoff = (backoff * 2).min(MONITOR_RETRY_MAX);
    }
}

fn run_worker(
    cmd_rx: Receiver<ClipboardCommand>,
    ev_tx: Sender<ClipboardEvent>,
    mut max_entries: usize,
) {
    let mut history = store::load_history();
    let initial_evicted = store::truncate_entries(&mut history, max_entries);
    for img in initial_evicted {
        store::remove_image_if_unused(&img, &history);
    }
    if let Some(cache_dir) = store::image_cache_dir() {
        let swept = store::sweep_orphan_images(&cache_dir, &history);
        if swept > 0 {
            eprintln!("shellie: membersihkan {swept} file gambar clipboard yatim");
        }
    }

    while let Ok(cmd) = cmd_rx.recv_blocking() {
        match cmd {
            ClipboardCommand::UpdateMaxEntries(new_max) => {
                max_entries = new_max;
                let evicted = store::truncate_entries(&mut history, max_entries);
                if !evicted.is_empty() {
                    for img in evicted {
                        store::remove_image_if_unused(&img, &history);
                    }
                    if let Err(err) = store::save_history(&history) {
                        eprintln!("shellie: gagal menyimpan clipboard history: {err}");
                    }
                    if ev_tx
                        .send_blocking(ClipboardEvent::HistoryUpdated(history.clone()))
                        .is_err()
                    {
                        return;
                    }
                }
            }
            ClipboardCommand::Capture => {
                let Some(entry) = store::capture_current_clipboard() else {
                    continue;
                };
                let (changed, evicted_images) =
                    store::insert_entry(&mut history, entry, max_entries);
                if changed {
                    for img in evicted_images {
                        store::remove_image_if_unused(&img, &history);
                    }
                    if let Err(err) = store::save_history(&history) {
                        eprintln!("shellie: gagal menyimpan clipboard history: {err}");
                    }
                    if ev_tx
                        .send_blocking(ClipboardEvent::HistoryUpdated(history.clone()))
                        .is_err()
                    {
                        return;
                    }
                }
            }
            ClipboardCommand::Refresh => {
                if ev_tx
                    .send_blocking(ClipboardEvent::HistoryUpdated(history.clone()))
                    .is_err()
                {
                    return;
                }
            }
            ClipboardCommand::CopyEntry(id) => {
                let Some(entry) = history.iter().find(|e| e.id == id).cloned() else {
                    continue;
                };
                match store::copy_entry(&entry) {
                    Ok(()) => {
                        if ev_tx.send_blocking(ClipboardEvent::Copied).is_err() {
                            return;
                        }
                    }
                    Err(msg) => {
                        if ev_tx
                            .send_blocking(ClipboardEvent::ActionError(msg))
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            ClipboardCommand::DeleteEntry(id) => {
                let (removed, img_path) = store::remove_entry(&mut history, id);
                if removed {
                    if let Some(img) = img_path {
                        store::remove_image_if_unused(&img, &history);
                    }
                    if let Err(err) = store::save_history(&history) {
                        eprintln!("shellie: gagal menyimpan clipboard history: {err}");
                    }
                    if ev_tx
                        .send_blocking(ClipboardEvent::HistoryUpdated(history.clone()))
                        .is_err()
                    {
                        return;
                    }
                }
            }
            ClipboardCommand::ClearAll => {
                let images: Vec<_> = history
                    .drain(..)
                    .filter_map(|e| match e.content {
                        ClipboardContent::Image { path, .. } => Some(path),
                        ClipboardContent::Text { .. } => None,
                    })
                    .collect();
                for img in images {
                    let _ = std::fs::remove_file(img);
                }
                if let Some(cache_dir) = store::image_cache_dir() {
                    let _ = store::sweep_orphan_images(&cache_dir, &history);
                }
                if let Err(err) = store::save_history(&history) {
                    eprintln!("shellie: gagal menyimpan clipboard history: {err}");
                }
                if ev_tx
                    .send_blocking(ClipboardEvent::HistoryUpdated(Vec::new()))
                    .is_err()
                {
                    return;
                }
            }
        }
    }
}

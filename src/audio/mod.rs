pub mod pactl;
pub mod types;

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use async_channel::{Receiver, Sender};

pub use types::{AudioCommand, AudioEvent, AudioOsdKind, AudioState};

const MONITOR_DEBOUNCE: Duration = Duration::from_millis(60);
const MONITOR_RETRY_INITIAL: Duration = Duration::from_millis(500);
const MONITOR_RETRY_MAX: Duration = Duration::from_secs(5);

pub struct AudioHandle {
    pub cmd_tx: Sender<AudioCommand>,
    stopping: Arc<AtomicBool>,
    monitor_child: Arc<Mutex<Option<Child>>>,
    started: AtomicBool,
    lazy_state: Mutex<Option<(Receiver<AudioCommand>, Sender<AudioEvent>)>>,
}

impl AudioHandle {
    /// Spawns `audio-worker` and `audio-monitor` once on demand (no-op if already started).
    pub fn start(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some((cmd_rx, ev_tx)) = self.lazy_state.lock().ok().and_then(|mut g| g.take()) else {
            return;
        };

        let worker_tx = ev_tx.clone();
        if let Err(err) = thread::Builder::new()
            .name("audio-worker".into())
            .spawn(move || run_worker(cmd_rx, worker_tx))
        {
            eprintln!("shellie: gagal spawn audio-worker: {err}");
        }

        let mon_stop = Arc::clone(&self.stopping);
        let mon_child = Arc::clone(&self.monitor_child);
        if let Err(err) = thread::Builder::new()
            .name("audio-monitor".into())
            .spawn(move || run_monitor(ev_tx, mon_stop, mon_child))
        {
            eprintln!("shellie: gagal spawn audio-monitor: {err}");
        }
    }

    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        reap_child(&self.monitor_child);
    }
}

impl Drop for AudioHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Allocates the audio handle and channel without spawning threads or `pactl subscribe`.
pub fn create_audio_lazy() -> (AudioHandle, Receiver<AudioEvent>) {
    let (cmd_tx, cmd_rx) = async_channel::unbounded();
    let (ev_tx, ev_rx) = async_channel::unbounded();
    (
        AudioHandle {
            cmd_tx,
            stopping: Arc::new(AtomicBool::new(false)),
            monitor_child: Arc::new(Mutex::new(None)),
            started: AtomicBool::new(false),
            lazy_state: Mutex::new(Some((cmd_rx, ev_tx))),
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
    ev_tx: Sender<AudioEvent>,
    stopping: Arc<AtomicBool>,
    monitor_child: Arc<Mutex<Option<Child>>>,
) {
    let mut last = pactl::query_state();
    if ev_tx
        .send_blocking(AudioEvent::StateChanged(last.clone()))
        .is_err()
    {
        return;
    }

    let mut backoff = MONITOR_RETRY_INITIAL;

    while !stopping.load(Ordering::SeqCst) {
        let mut cmd = Command::new("pactl");
        cmd.arg("subscribe")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        crate::util::process::set_parent_death_signal(&mut cmd);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                eprintln!("shellie: gagal menjalankan pactl subscribe: {err}");
                if stopping.load(Ordering::SeqCst) || ev_tx.is_closed() {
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
                    if pactl::is_relevant_subscribe_line(&line) {
                        thread::sleep(MONITOR_DEBOUNCE);
                        if stopping.load(Ordering::SeqCst) {
                            break;
                        }
                        let state = pactl::query_state();
                        if state != last {
                            last = state.clone();
                            if ev_tx.send_blocking(AudioEvent::StateChanged(state)).is_err() {
                                reap_child(&monitor_child);
                                return;
                            }
                        }
                    }
                }
            }
        }

        reap_child(&monitor_child);

        if stopping.load(Ordering::SeqCst) || ev_tx.is_closed() {
            return;
        }
        thread::sleep(backoff);
        backoff = (backoff * 2).min(MONITOR_RETRY_MAX);
    }
}

fn run_worker(cmd_rx: Receiver<AudioCommand>, ev_tx: Sender<AudioEvent>) {
    let mut queued: Option<AudioCommand> = None;

    loop {
        let mut cmd = match queued.take() {
            Some(c) => c,
            None => match cmd_rx.recv_blocking() {
                Ok(c) => c,
                Err(_) => return,
            },
        };

        // Coalesce back-to-back slider SetVolume / SetMicVolume commands so dragging
        // never builds up a backlog of stale pactl calls.
        match &mut cmd {
            AudioCommand::SetVolume(v) => {
                while let Ok(next) = cmd_rx.try_recv() {
                    if let AudioCommand::SetVolume(nv) = next {
                        *v = nv;
                    } else {
                        queued = Some(next);
                        break;
                    }
                }
            }
            AudioCommand::SetMicVolume(v) => {
                while let Ok(next) = cmd_rx.try_recv() {
                    if let AudioCommand::SetMicVolume(nv) = next {
                        *v = nv;
                    } else {
                        queued = Some(next);
                        break;
                    }
                }
            }
            _ => {}
        }

        let osd_request = match cmd {
            AudioCommand::Refresh => None,
            AudioCommand::SetVolume(v) => {
                pactl::set_volume(v);
                None
            }
            AudioCommand::StepVolume { delta, show_osd } => {
                pactl::step_volume(delta);
                show_osd.then_some(AudioOsdKind::Output)
            }
            AudioCommand::ToggleMute { show_osd } => {
                pactl::toggle_mute();
                show_osd.then_some(AudioOsdKind::Output)
            }
            AudioCommand::SetMicVolume(v) => {
                pactl::set_mic_volume(v);
                None
            }
            AudioCommand::ToggleMicMute { show_osd } => {
                pactl::toggle_mic_mute();
                show_osd.then_some(AudioOsdKind::Mic)
            }
            AudioCommand::SetDefaultSink(name) => {
                pactl::set_default_sink(&name);
                None
            }
            AudioCommand::SetDefaultSource(name) => {
                pactl::set_default_source(&name);
                None
            }
        };

        // If another command is already waiting and no OSD needs immediate feedback,
        // skip the intermediate query_state() round-trip.
        if osd_request.is_none() && (queued.is_some() || !cmd_rx.is_empty()) {
            continue;
        }

        let state = pactl::query_state();
        if let Some(kind) = osd_request {
            let (value, muted) = match kind {
                AudioOsdKind::Output => (state.volume, state.muted),
                AudioOsdKind::Mic => (state.mic_volume, state.mic_muted),
            };
            if ev_tx
                .send_blocking(AudioEvent::OsdNotify { kind, value, muted })
                .is_err()
            {
                return;
            }
        }
        if ev_tx.send_blocking(AudioEvent::StateChanged(state)).is_err() {
            return;
        }
    }
}

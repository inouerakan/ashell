pub mod nmcli;
pub mod types;

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use async_channel::{Receiver, Sender};

pub use types::{WifiCommand, WifiEvent, WifiNetwork, WifiStatus};

const MONITOR_DEBOUNCE: Duration = Duration::from_millis(300);
const MONITOR_RETRY_INITIAL: Duration = Duration::from_millis(500);
const MONITOR_RETRY_MAX: Duration = Duration::from_secs(5);

pub struct WifiHandle {
    pub cmd_tx: Sender<WifiCommand>,
    pub current_gen: Arc<AtomicU64>,
    stopping: Arc<AtomicBool>,
    monitor_child: Arc<Mutex<Option<Child>>>,
    started: AtomicBool,
    lazy_state: Mutex<Option<(Receiver<WifiCommand>, Sender<WifiEvent>)>>,
}

impl WifiHandle {
    /// Spawns `wifi-worker` and `wifi-monitor` once on demand (no-op if already started).
    pub fn start(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some((cmd_rx, ev_tx)) = self.lazy_state.lock().ok().and_then(|mut g| g.take()) else {
            return;
        };

        let worker_gen = Arc::clone(&self.current_gen);
        let worker_tx = ev_tx.clone();
        if let Err(err) = thread::Builder::new()
            .name("wifi-worker".into())
            .spawn(move || run_worker(cmd_rx, worker_tx, worker_gen))
        {
            eprintln!("shellie: gagal spawn wifi-worker: {err}");
        }

        let mon_stop = Arc::clone(&self.stopping);
        let mon_child = Arc::clone(&self.monitor_child);
        if let Err(err) = thread::Builder::new()
            .name("wifi-monitor".into())
            .spawn(move || run_monitor(ev_tx, mon_stop, mon_child))
        {
            eprintln!("shellie: gagal spawn wifi-monitor: {err}");
        }
    }

    /// Terminates the `nmcli monitor` child process cleanly to prevent orphaned/zombie processes.
    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.monitor_child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for WifiHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Allocates the Wi-Fi handle and channel without spawning threads or `nmcli monitor`.
/// Call [`WifiHandle::start`] (via `ServiceManager`) to activate it lazily.
pub fn create_wifi_lazy() -> (WifiHandle, Receiver<WifiEvent>) {
    let (cmd_tx, cmd_rx) = async_channel::unbounded();
    let (ev_tx, ev_rx) = async_channel::unbounded();
    (
        WifiHandle {
            cmd_tx,
            current_gen: Arc::new(AtomicU64::new(0)),
            stopping: Arc::new(AtomicBool::new(false)),
            monitor_child: Arc::new(Mutex::new(None)),
            started: AtomicBool::new(false),
            lazy_state: Mutex::new(Some((cmd_rx, ev_tx))),
        },
        ev_rx,
    )
}

fn run_monitor(
    ev_tx: Sender<WifiEvent>,
    stopping: Arc<AtomicBool>,
    monitor_child: Arc<Mutex<Option<Child>>>,
) {
    let mut last_status = nmcli::query_status();
    if ev_tx
        .send_blocking(WifiEvent::StatusChanged(last_status.clone()))
        .is_err()
    {
        return;
    }

    let mut backoff = MONITOR_RETRY_INITIAL;

    while !stopping.load(Ordering::SeqCst) {
        let mut cmd = Command::new("nmcli");
        cmd.arg("monitor")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        crate::util::process::set_parent_death_signal(&mut cmd);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                eprintln!("shellie: gagal menjalankan nmcli monitor: {err}");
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

        {
            if let Ok(mut guard) = monitor_child.lock() {
                if stopping.load(Ordering::SeqCst) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
                *guard = Some(child);
            }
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
                    if nmcli::is_relevant_monitor_event(&line) {
                        thread::sleep(MONITOR_DEBOUNCE);
                        if stopping.load(Ordering::SeqCst) {
                            break;
                        }
                        let status = nmcli::query_status();
                        if status != last_status {
                            last_status = status.clone();
                            if ev_tx.send_blocking(WifiEvent::StatusChanged(status)).is_err() {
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

fn reap_child(monitor_child: &Mutex<Option<Child>>) {
    if let Ok(mut guard) = monitor_child.lock()
        && let Some(mut child) = guard.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn run_worker(
    cmd_rx: Receiver<WifiCommand>,
    ev_tx: Sender<WifiEvent>,
    current_gen: Arc<AtomicU64>,
) {
    while let Ok(cmd) = cmd_rx.recv_blocking() {
        match cmd {
            WifiCommand::Scan {
                force_rescan,
                generation,
            } => {
                if current_gen.load(Ordering::Relaxed) != generation {
                    continue;
                }
                if ev_tx
                    .send_blocking(WifiEvent::ScanStarted { generation })
                    .is_err()
                {
                    return;
                }

                // Stage 1: instant cached results (--rescan no).
                match nmcli::list_networks(false) {
                    Ok(networks) => {
                        if current_gen.load(Ordering::Relaxed) != generation {
                            continue;
                        }
                        if ev_tx
                            .send_blocking(WifiEvent::NetworksUpdated {
                                generation,
                                networks,
                                is_final: !force_rescan,
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(message) => {
                        if current_gen.load(Ordering::Relaxed) == generation
                            && ev_tx
                                .send_blocking(WifiEvent::ActionResult {
                                    ok: false,
                                    ssid: None,
                                    message: Some(message),
                                })
                                .is_err()
                        {
                            return;
                        }
                    }
                }

                if !force_rescan || current_gen.load(Ordering::Relaxed) != generation {
                    continue;
                }

                // Stage 2: on-demand hardware rescan (--rescan yes).
                match nmcli::list_networks(true) {
                    Ok(networks) => {
                        if current_gen.load(Ordering::Relaxed) != generation {
                            continue;
                        }
                        if ev_tx
                            .send_blocking(WifiEvent::NetworksUpdated {
                                generation,
                                networks,
                                is_final: true,
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(message) => {
                        if current_gen.load(Ordering::Relaxed) == generation
                            && ev_tx
                                .send_blocking(WifiEvent::ActionResult {
                                    ok: false,
                                    ssid: None,
                                    message: Some(message),
                                })
                                .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            WifiCommand::ToggleRadio(enabled) => {
                let res = nmcli::toggle_radio(enabled);
                if let Err(message) = res
                    && ev_tx
                        .send_blocking(WifiEvent::ActionResult {
                            ok: false,
                            ssid: None,
                            message: Some(message),
                        })
                        .is_err()
                {
                    return;
                }
                let status = nmcli::query_status();
                if ev_tx.send_blocking(WifiEvent::StatusChanged(status)).is_err() {
                    return;
                }
            }
            WifiCommand::Connect { ssid, password } => {
                let result = nmcli::connect_network(&ssid, password.as_deref());
                let event = match result {
                    Ok(()) => WifiEvent::ActionResult {
                        ok: true,
                        ssid: Some(ssid),
                        message: None,
                    },
                    Err(message) => WifiEvent::ActionResult {
                        ok: false,
                        ssid: Some(ssid),
                        message: Some(message),
                    },
                };
                if ev_tx.send_blocking(event).is_err() {
                    return;
                }
                let status = nmcli::query_status();
                if ev_tx.send_blocking(WifiEvent::StatusChanged(status)).is_err() {
                    return;
                }
            }
            WifiCommand::Disconnect { device } => {
                let result = nmcli::disconnect_device(&device);
                let event = match result {
                    Ok(()) => WifiEvent::ActionResult {
                        ok: true,
                        ssid: None,
                        message: None,
                    },
                    Err(message) => WifiEvent::ActionResult {
                        ok: false,
                        ssid: None,
                        message: Some(message),
                    },
                };
                if ev_tx.send_blocking(event).is_err() {
                    return;
                }
                let status = nmcli::query_status();
                if ev_tx.send_blocking(WifiEvent::StatusChanged(status)).is_err() {
                    return;
                }
            }
            WifiCommand::Forget { ssid } => {
                let result = nmcli::forget_network(&ssid);
                let event = match result {
                    Ok(()) => WifiEvent::ActionResult {
                        ok: true,
                        ssid: Some(ssid),
                        message: None,
                    },
                    Err(message) => WifiEvent::ActionResult {
                        ok: false,
                        ssid: Some(ssid),
                        message: Some(message),
                    },
                };
                if ev_tx.send_blocking(event).is_err() {
                    return;
                }
                let status = nmcli::query_status();
                if ev_tx.send_blocking(WifiEvent::StatusChanged(status)).is_err() {
                    return;
                }
            }
        }
    }
}

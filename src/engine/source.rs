#![allow(dead_code)]

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use gtk4::glib;

use super::state_bus::StateBus;
use super::template::{SourceDef, SourceFormat, SourceKind};
use super::value::Value;

const STREAM_RETRY_INITIAL: Duration = Duration::from_millis(500);
const STREAM_RETRY_MAX: Duration = Duration::from_secs(5);

struct StreamHandle {
    stopping: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl StreamHandle {
    fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        reap_child(&self.child);
    }
}

struct TimerHandle {
    cancelled: Rc<RefCell<bool>>,
    source_id: Rc<RefCell<Option<glib::SourceId>>>,
}

impl TimerHandle {
    fn shutdown(&self) {
        *self.cancelled.borrow_mut() = true;
        if let Some(id) = self.source_id.borrow_mut().take() {
            id.remove();
        }
    }
}

/// Manages custom `<source>` definitions (`exec` intervals and `exec-stream` daemons)
/// publishing directly into `StateBus` under `source.<name>` with `PR_SET_PDEATHSIG(SIGTERM)`
/// and deterministic process reaping on reload or shutdown.
#[derive(Default)]
pub struct SourceManager {
    streams: Vec<StreamHandle>,
    timers: Vec<TimerHandle>,
}

impl SourceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn_all(&mut self, sources: &[SourceDef], bus: &StateBus) {
        for def in sources {
            self.spawn_one(def, bus);
        }
    }

    pub fn spawn_one(&mut self, def: &SourceDef, bus: &StateBus) {
        // Initialize key cleanly so expressions can evaluate before first output arrives.
        let key = format!("source.{}", def.name);
        if bus.get(&key).is_null() {
            bus.set(key.clone(), "");
        }

        match &def.kind {
            SourceKind::ExecStream { cmd } => {
                let handle = spawn_stream_source(def.name.clone(), cmd.clone(), def.format, bus.clone());
                self.streams.push(handle);
            }
            SourceKind::Exec { cmd, interval_secs } => {
                let handle = spawn_interval_source(
                    def.name.clone(),
                    cmd.clone(),
                    (*interval_secs).max(1),
                    def.format,
                    bus.clone(),
                );
                self.timers.push(handle);
            }
        }
    }

    /// Stops all timers and kills/reaps every `exec-stream` child process cleanly (zero zombies).
    pub fn shutdown(&mut self) {
        for timer in self.timers.drain(..) {
            timer.shutdown();
        }
        for stream in self.streams.drain(..) {
            stream.shutdown();
        }
    }
}

impl Drop for SourceManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Parses one stdout payload from a `<source>` according to its declared `format`.
pub fn parse_source_payload(raw: &str, format: SourceFormat) -> Value {
    let trimmed = raw.trim();
    match format {
        SourceFormat::Text => Value::String(trimmed.to_owned()),
        SourceFormat::Json => match serde_json::from_str::<serde_json::Value>(trimmed) {
            Ok(json) => Value::from_json(&json),
            Err(_) => Value::String(trimmed.to_owned()),
        },
    }
}

fn reap_child(slot: &Mutex<Option<Child>>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(mut child) = guard.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn spawn_stream_source(
    name: String,
    cmd_str: String,
    format: SourceFormat,
    bus: StateBus,
) -> StreamHandle {
    let stopping = Arc::new(AtomicBool::new(false));
    let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let (tx, rx) = async_channel::unbounded::<Value>();

    let stop_bg = Arc::clone(&stopping);
    let slot_bg = Arc::clone(&child_slot);
    let key = format!("source.{name}");
    let thread_name = format!("src-{name}");

    if let Err(err) = thread::Builder::new().name(thread_name).spawn(move || {
        let mut backoff = STREAM_RETRY_INITIAL;
        while !stop_bg.load(Ordering::SeqCst) {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", &cmd_str])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            crate::util::process::set_parent_death_signal(&mut cmd);

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("ashell: gagal menjalankan <source name=\"{name}\">: {err}");
                    if stop_bg.load(Ordering::SeqCst) || tx.is_closed() {
                        return;
                    }
                    thread::sleep(backoff);
                    backoff = (backoff * 2).min(STREAM_RETRY_MAX);
                    continue;
                }
            };

            let Some(stdout) = child.stdout.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return;
            };

            if let Ok(mut guard) = slot_bg.lock() {
                *guard = Some(child);
            }
            backoff = STREAM_RETRY_INITIAL;

            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        let val = parse_source_payload(&line, format);
                        if tx.send_blocking(val).is_err() {
                            reap_child(&slot_bg);
                            return;
                        }
                    }
                    Err(_) => break,
                }
            }

            reap_child(&slot_bg);
            if stop_bg.load(Ordering::SeqCst) || tx.is_closed() {
                return;
            }
            thread::sleep(backoff);
            backoff = (backoff * 2).min(STREAM_RETRY_MAX);
        }
    }) {
        eprintln!("ashell: gagal spawn thread source: {err}");
    }

    glib::spawn_future_local(async move {
        while let Ok(val) = rx.recv().await {
            bus.set(key.clone(), val);
        }
    });

    StreamHandle {
        stopping,
        child: child_slot,
    }
}

fn spawn_interval_source(
    name: String,
    cmd_str: String,
    interval_secs: u64,
    format: SourceFormat,
    bus: StateBus,
) -> TimerHandle {
    let cancelled = Rc::new(RefCell::new(false));
    let source_id: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));

    run_once_and_reschedule(
        name,
        cmd_str,
        interval_secs,
        format,
        bus,
        Rc::clone(&cancelled),
        Rc::clone(&source_id),
    );

    TimerHandle {
        cancelled,
        source_id,
    }
}

fn run_once_and_reschedule(
    name: String,
    cmd_str: String,
    interval_secs: u64,
    format: SourceFormat,
    bus: StateBus,
    cancelled: Rc<RefCell<bool>>,
    source_id: Rc<RefCell<Option<glib::SourceId>>>,
) {
    if *cancelled.borrow() {
        return;
    }

    let (tx, rx) = async_channel::bounded::<Option<Value>>(1);
    let cmd_bg = cmd_str.clone();
    let _ = thread::Builder::new()
        .name(format!("src-once-{name}"))
        .spawn(move || {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", &cmd_bg])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            crate::util::process::set_parent_death_signal(&mut cmd);

            let parsed = cmd
                .output()
                .ok()
                .map(|out| parse_source_payload(&String::from_utf8_lossy(&out.stdout), format));
            let _ = tx.send_blocking(parsed);
        });

    let key = format!("source.{name}");
    let cancel_ui = Rc::clone(&cancelled);
    let sid_ui = Rc::clone(&source_id);
    glib::spawn_future_local(async move {
        if let Ok(Some(val)) = rx.recv().await
            && !*cancel_ui.borrow()
        {
            bus.set(key, val);
        }
        if *cancel_ui.borrow() {
            return;
        }
        let sid_fire = Rc::clone(&sid_ui);
        let cancel_fire = Rc::clone(&cancel_ui);
        let next_id = glib::timeout_add_seconds_local_once(
            interval_secs.clamp(1, u32::MAX as u64) as u32,
            move || {
                // Always clear slot BEFORE rescheduling so shutdown never removes a fired SourceId.
                *sid_fire.borrow_mut() = None;
                run_once_and_reschedule(
                    name,
                    cmd_str,
                    interval_secs,
                    format,
                    bus,
                    cancel_fire,
                    sid_fire,
                );
            },
        );
        *sid_ui.borrow_mut() = Some(next_id);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_and_json_source_payloads_safely() {
        assert_eq!(
            parse_source_payload("  42 \n", SourceFormat::Text),
            Value::from("42")
        );

        let json_val = parse_source_payload(
            r#"{"temp": 27.5, "cond": "Cerah", "active": true}"#,
            SourceFormat::Json,
        );
        assert_eq!(json_val.get_dotted("temp"), Some(&Value::Float(27.5)));
        assert_eq!(json_val.get_dotted("cond"), Some(&Value::from("Cerah")));
        assert_eq!(json_val.get_dotted("active"), Some(&Value::Bool(true)));

        // Malformed JSON falls back cleanly to plain string without panicking.
        assert_eq!(
            parse_source_payload("not-json", SourceFormat::Json),
            Value::from("not-json")
        );
    }

    #[test]
    fn spawns_and_reaps_child_with_pdeathsig_cleanly() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", r#"echo '{"temp": 26, "unit": "C"}'"#])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        crate::util::process::set_parent_death_signal(&mut cmd);

        let out = cmd.output().expect("spawn sh with PDEATHSIG");
        assert!(out.status.success());
        let val = parse_source_payload(&String::from_utf8_lossy(&out.stdout), SourceFormat::Json);
        assert_eq!(val.get_dotted("temp"), Some(&Value::Int(26)));
        assert_eq!(val.get_dotted("unit"), Some(&Value::from("C")));
    }
}

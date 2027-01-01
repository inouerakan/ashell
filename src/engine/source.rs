#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use gtk4::glib;

use super::state_bus::{StateBus, SubscriptionId};
use super::template::{SourceDef, SourceFormat, SourceKind};
use super::value::Value;

pub const MAX_SOURCE_LINE_BYTES: usize = 64 * 1024;
pub const SOURCE_EXEC_TIMEOUT: Duration = Duration::from_secs(5);
pub const STREAM_THROTTLE_NORMAL_MS: u64 = 33; // ~30 Hz
pub const STREAM_THROTTLE_POWER_SAVER_MS: u64 = 66; // ~15 Hz
const STREAM_RETRY_INITIAL: Duration = Duration::from_millis(500);
const STREAM_RETRY_MAX: Duration = Duration::from_secs(5);

/// Live telemetry snapshot exposed to `shellie inspect --perf`.
#[derive(Debug, Clone)]
pub struct SourcePerfSnapshot {
    pub name: String,
    pub kind: &'static str,
    pub active: bool,
    pub updates_last_10s: usize,
    pub last_exec_ms: u64,
    pub throttled_count: u64,
    pub truncated_lines: u64,
}

#[derive(Default)]
struct PerfCounters {
    recent_updates: RefCell<VecDeque<Instant>>,
    last_exec_ms: Cell<u64>,
    throttled_count: Cell<u64>,
    truncated_lines: Arc<AtomicU64>,
    active: Cell<bool>,
}

impl PerfCounters {
    fn record_update(&self) {
        let now = Instant::now();
        let mut q = self.recent_updates.borrow_mut();
        q.push_back(now);
        while q
            .front()
            .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(10))
        {
            q.pop_front();
        }
    }

    fn updates_10s(&self) -> usize {
        let now = Instant::now();
        let mut q = self.recent_updates.borrow_mut();
        while q
            .front()
            .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(10))
        {
            q.pop_front();
        }
        q.len()
    }
}

trait ManagedSource {
    fn name(&self) -> &str;
    fn start(&self);
    fn pause(&self);
    fn refresh(&self) {}
    fn shutdown(&self);
    fn snapshot(&self) -> SourcePerfSnapshot;
}

struct StreamSource {
    name: String,
    cmd_str: String,
    format: SourceFormat,
    bus: StateBus,
    stopping: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    child: Arc<Mutex<Option<Child>>>,
    throttle_id: Rc<RefCell<Option<glib::SourceId>>>,
    pending_val: Rc<RefCell<Option<Value>>>,
    last_flush: Rc<Cell<Option<Instant>>>,
    perf: Rc<PerfCounters>,
}

impl ManagedSource for StreamSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn start(&self) {
        if self.perf.active.replace(true) {
            return;
        }
        let stopping = Arc::new(AtomicBool::new(false));
        if let Ok(mut slot) = self.stopping.lock() {
            *slot = Some(Arc::clone(&stopping));
        }

        let (tx, rx) = async_channel::unbounded::<Value>();
        let stop_bg = Arc::clone(&stopping);
        let child_slot = Arc::clone(&self.child);
        let truncated_bg = Arc::clone(&self.perf.truncated_lines);
        let cmd_str = self.cmd_str.clone();
        let name = self.name.clone();
        let format = self.format;

        if let Err(err) = thread::Builder::new()
            .name(format!("src-{name}"))
            .spawn(move || {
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
                            eprintln!("shellie: gagal menjalankan <source name=\"{name}\">: {err}");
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

                    if let Ok(mut guard) = child_slot.lock() {
                        *guard = Some(child);
                    }
                    backoff = STREAM_RETRY_INITIAL;

                    let mut reader = BufReader::new(stdout);
                    loop {
                        match read_line_bounded(&mut reader, MAX_SOURCE_LINE_BYTES) {
                            Ok(None) => break,
                            Ok(Some((line, was_truncated))) => {
                                if was_truncated {
                                    truncated_bg.fetch_add(1, Ordering::Relaxed);
                                    eprintln!(
                                        "shellie: peringatan <source name=\"{name}\">: baris stdout > 64 KB dipotong"
                                    );
                                }
                                let val = parse_source_payload(&line, format);
                                if tx.send_blocking(val).is_err() {
                                    reap_child(&child_slot);
                                    return;
                                }
                            }
                            Err(_) => break,
                        }
                    }

                    reap_child(&child_slot);
                    if stop_bg.load(Ordering::SeqCst) || tx.is_closed() {
                        return;
                    }
                    thread::sleep(backoff);
                    backoff = (backoff * 2).min(STREAM_RETRY_MAX);
                }
            })
        {
            eprintln!("shellie: gagal spawn thread source: {err}");
            self.perf.active.set(false);
            return;
        }

        let bus = self.bus.clone();
        let key = format!("source.{}", self.name);
        let perf = Rc::clone(&self.perf);
        let pending = Rc::clone(&self.pending_val);
        let throttle_id = Rc::clone(&self.throttle_id);
        let last_flush = Rc::clone(&self.last_flush);

        glib::spawn_future_local(async move {
            while let Ok(val) = rx.recv().await {
                if !perf.active.get() {
                    continue;
                }
                let interval = stream_throttle_interval(&bus);
                let now = Instant::now();
                let ready = last_flush
                    .get()
                    .is_none_or(|prev| now.duration_since(prev) >= interval);
                if ready && throttle_id.borrow().is_none() {
                    last_flush.set(Some(now));
                    perf.record_update();
                    bus.set(key.clone(), val);
                } else {
                    if pending.borrow().is_some() {
                        perf.throttled_count.set(perf.throttled_count.get() + 1);
                    }
                    *pending.borrow_mut() = Some(val);
                    if throttle_id.borrow().is_none() {
                        let wait = last_flush
                            .get()
                            .map(|prev| interval.saturating_sub(now.duration_since(prev)))
                            .unwrap_or(interval)
                            .max(Duration::from_millis(1));
                        let tid_slot = Rc::clone(&throttle_id);
                        let pending_cb = Rc::clone(&pending);
                        let last_cb = Rc::clone(&last_flush);
                        let perf_cb = Rc::clone(&perf);
                        let bus_cb = bus.clone();
                        let key_cb = key.clone();
                        let sid = glib::timeout_add_local_once(wait, move || {
                            *tid_slot.borrow_mut() = None;
                            if let Some(next_val) = pending_cb.borrow_mut().take()
                                && perf_cb.active.get()
                            {
                                last_cb.set(Some(Instant::now()));
                                perf_cb.record_update();
                                bus_cb.set(key_cb, next_val);
                            }
                        });
                        *throttle_id.borrow_mut() = Some(sid);
                    }
                }
            }
        });
    }

    fn pause(&self) {
        self.perf.active.set(false);
        if let Ok(mut slot) = self.stopping.lock()
            && let Some(flag) = slot.take()
        {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(id) = self.throttle_id.borrow_mut().take() {
            id.remove();
        }
        *self.pending_val.borrow_mut() = None;
        reap_child(&self.child);
    }

    fn shutdown(&self) {
        self.pause();
    }

    fn snapshot(&self) -> SourcePerfSnapshot {
        SourcePerfSnapshot {
            name: self.name.clone(),
            kind: "exec-stream",
            active: self.perf.active.get(),
            updates_last_10s: self.perf.updates_10s(),
            last_exec_ms: self.perf.last_exec_ms.get(),
            throttled_count: self.perf.throttled_count.get(),
            truncated_lines: self.perf.truncated_lines.load(Ordering::Relaxed),
        }
    }
}

struct IntervalSource {
    name: String,
    cmd_str: String,
    interval_ms: u64,
    timeout_ms: u64,
    format: SourceFormat,
    bus: StateBus,
    in_flight: Rc<Cell<bool>>,
    source_id: Rc<RefCell<Option<glib::SourceId>>>,
    perf: Rc<PerfCounters>,
}

impl IntervalSource {
    fn schedule_next(&self) {
        if !self.perf.active.get() || self.source_id.borrow().is_some() {
            return;
        }
        let sid_slot = Rc::clone(&self.source_id);
        let perf = Rc::clone(&self.perf);
        let in_flight = Rc::clone(&self.in_flight);
        let name = self.name.clone();
        let cmd_str = self.cmd_str.clone();
        let format = self.format;
        let bus = self.bus.clone();
        let interval_ms = self.interval_ms;
        let timeout_ms = self.timeout_ms;

        let next_id = glib::timeout_add_local_once(Duration::from_millis(interval_ms), move || {
            *sid_slot.borrow_mut() = None;
            if !perf.active.get() {
                return;
            }
            fire_interval_once(
                name,
                cmd_str,
                interval_ms,
                timeout_ms,
                format,
                bus,
                in_flight,
                sid_slot,
                perf,
                false,
            );
        });
        *self.source_id.borrow_mut() = Some(next_id);
    }
}

#[allow(clippy::too_many_arguments)]
fn fire_interval_once(
    name: String,
    cmd_str: String,
    interval_ms: u64,
    timeout_ms: u64,
    format: SourceFormat,
    bus: StateBus,
    in_flight: Rc<Cell<bool>>,
    source_id: Rc<RefCell<Option<glib::SourceId>>>,
    perf: Rc<PerfCounters>,
    manual_refresh: bool,
) {
    if !manual_refresh && !perf.active.get() {
        return;
    }
    // Single-in-flight fuse: never pile up overlapping shell commands.
    if in_flight.replace(true) {
        perf.throttled_count.set(perf.throttled_count.get() + 1);
        return;
    }

    let timeout = Duration::from_millis(timeout_ms.clamp(100, 60_000));
    let (tx, rx) = async_channel::bounded::<(Option<Value>, u64, bool)>(1);
    let cmd_bg = cmd_str.clone();
    let name_bg = name.clone();
    let _ = thread::Builder::new()
        .name(format!("src-once-{name}"))
        .spawn(move || {
            let started = Instant::now();
            let (out, was_truncated) = run_cmd_with_timeout(&cmd_bg, timeout, &name_bg);
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let parsed = out.map(|text| parse_source_payload(&text, format));
            let _ = tx.send_blocking((parsed, elapsed_ms, was_truncated));
        });

    let key = format!("source.{name}");
    glib::spawn_future_local(async move {
        if let Ok((opt_val, elapsed_ms, was_truncated)) = rx.recv().await {
            in_flight.set(false);
            perf.last_exec_ms.set(elapsed_ms);
            if was_truncated {
                perf.truncated_lines.fetch_add(1, Ordering::Relaxed);
            }
            if (perf.active.get() || manual_refresh)
                && let Some(val) = opt_val
            {
                perf.record_update();
                bus.set(key, val);
            }
        } else {
            in_flight.set(false);
        }

        if perf.active.get() && source_id.borrow().is_none() {
            let sid_slot = Rc::clone(&source_id);
            let perf_next = Rc::clone(&perf);
            let in_flight_next = Rc::clone(&in_flight);
            let next_id =
                glib::timeout_add_local_once(Duration::from_millis(interval_ms), move || {
                    *sid_slot.borrow_mut() = None;
                    fire_interval_once(
                        name,
                        cmd_str,
                        interval_ms,
                        timeout_ms,
                        format,
                        bus,
                        in_flight_next,
                        sid_slot,
                        perf_next,
                        false,
                    );
                });
            *source_id.borrow_mut() = Some(next_id);
        }
    });
}

impl ManagedSource for IntervalSource {
    fn name(&self) -> &str {
        &self.name
    }

    fn start(&self) {
        if self.perf.active.replace(true) {
            return;
        }
        fire_interval_once(
            self.name.clone(),
            self.cmd_str.clone(),
            self.interval_ms,
            self.timeout_ms,
            self.format,
            self.bus.clone(),
            Rc::clone(&self.in_flight),
            Rc::clone(&self.source_id),
            Rc::clone(&self.perf),
            false,
        );
    }

    fn refresh(&self) {
        if let Some(id) = self.source_id.borrow_mut().take() {
            id.remove();
        }
        fire_interval_once(
            self.name.clone(),
            self.cmd_str.clone(),
            self.interval_ms,
            self.timeout_ms,
            self.format,
            self.bus.clone(),
            Rc::clone(&self.in_flight),
            Rc::clone(&self.source_id),
            Rc::clone(&self.perf),
            true,
        );
    }

    fn pause(&self) {
        self.perf.active.set(false);
        if let Some(id) = self.source_id.borrow_mut().take() {
            id.remove();
        }
    }

    fn shutdown(&self) {
        self.pause();
    }

    fn snapshot(&self) -> SourcePerfSnapshot {
        SourcePerfSnapshot {
            name: self.name.clone(),
            kind: "exec",
            active: self.perf.active.get(),
            updates_last_10s: self.perf.updates_10s(),
            last_exec_ms: self.perf.last_exec_ms.get(),
            throttled_count: self.perf.throttled_count.get(),
            truncated_lines: self.perf.truncated_lines.load(Ordering::Relaxed),
        }
    }
}

/// Manages custom `<source>` definitions with full Safety Fuses:
/// - interval minimum `1s` (unless `allow-high-freq="true"`)
/// - single-in-flight + `5s` timeout
/// - automatic pause when parent overlay closes
/// - stdout throttling (`~30 Hz` normal / `~15 Hz` power-saver) & `64 KB` line cap
/// - `config.source_max_active` cap & `PR_SET_PDEATHSIG(SIGTERM)` reaping.
#[derive(Default)]
pub struct SourceManager {
    sources: Vec<Rc<dyn ManagedSource>>,
    overlay_subs: Vec<SubscriptionId>,
    bus: Option<StateBus>,
}

impl SourceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn_all(&mut self, sources: &[SourceDef], bus: &StateBus) {
        self.spawn_all_with_limit(sources, bus, 32);
    }

    pub fn spawn_all_with_limit(
        &mut self,
        sources: &[SourceDef],
        bus: &StateBus,
        max_active: usize,
    ) {
        self.bus = Some(bus.clone());
        let cap = max_active.max(1);
        for def in sources {
            if self.sources.len() >= cap {
                eprintln!(
                    "shellie: peringatan sekring <source name=\"{}\"> dilewati (melebihi batas source_max_active={cap})",
                    def.name
                );
                continue;
            }
            self.spawn_one(def, bus);
        }
    }

    pub fn spawn_one(&mut self, def: &SourceDef, bus: &StateBus) {
        self.bus = Some(bus.clone());
        let key = format!("source.{}", def.name);
        if bus.get(&key).is_null() {
            bus.set(key, "");
        }

        let managed: Rc<dyn ManagedSource> = match &def.kind {
            SourceKind::ExecStream { cmd } => Rc::new(StreamSource {
                name: def.name.clone(),
                cmd_str: cmd.clone(),
                format: def.format,
                bus: bus.clone(),
                stopping: Arc::new(Mutex::new(None)),
                child: Arc::new(Mutex::new(None)),
                throttle_id: Rc::new(RefCell::new(None)),
                pending_val: Rc::new(RefCell::new(None)),
                last_flush: Rc::new(Cell::new(None)),
                perf: Rc::new(PerfCounters::default()),
            }),
            SourceKind::Exec {
                cmd,
                interval_ms,
                allow_high_freq,
            } => {
                let effective_ms = if *allow_high_freq {
                    (*interval_ms).max(100)
                } else {
                    (*interval_ms).max(1000)
                };
                Rc::new(IntervalSource {
                    name: def.name.clone(),
                    cmd_str: cmd.clone(),
                    interval_ms: effective_ms,
                    timeout_ms: def.timeout_ms,
                    format: def.format,
                    bus: bus.clone(),
                    in_flight: Rc::new(Cell::new(false)),
                    source_id: Rc::new(RefCell::new(None)),
                    perf: Rc::new(PerfCounters::default()),
                })
            }
        };

        if let Some(ref owner) = def.owner_overlay {
            let active_now = bus.get("overlay.active").as_str() == Some(owner.as_str());
            if active_now {
                managed.start();
            }
            let target_owner = owner.clone();
            let src_ref = Rc::clone(&managed);
            let sub_id = bus.subscribe("overlay.active", move |val| {
                if val.as_str() == Some(target_owner.as_str()) {
                    src_ref.start();
                } else {
                    src_ref.pause();
                }
            });
            self.overlay_subs.push(sub_id);
        } else {
            managed.start();
        }

        self.sources.push(managed);
    }

    /// Immediately triggers a refresh on the `<source name="...">` matching `name`,
    /// honoring single-in-flight and timeout guards. Returns `false` if not found.
    pub fn refresh(&self, name: &str) -> bool {
        let mut matched = false;
        for src in &self.sources {
            if src.name() == name {
                src.refresh();
                matched = true;
            }
        }
        matched
    }

    pub fn perf_snapshots(&self) -> Vec<SourcePerfSnapshot> {
        self.sources.iter().map(|s| s.snapshot()).collect()
    }

    /// Stops all timers, unsubscribes overlay listeners, and kills/reaps every child process.
    pub fn shutdown(&mut self) {
        if let Some(bus) = self.bus.take() {
            bus.unsubscribe_all(&self.overlay_subs);
        }
        self.overlay_subs.clear();
        for src in self.sources.drain(..) {
            src.shutdown();
        }
    }
}

impl Drop for SourceManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Computes effective stream throttle interval (`~30 Hz` normal, `~15 Hz` in `power-saver`).
pub fn stream_throttle_interval(bus: &StateBus) -> Duration {
    if bus.get("power.profile").as_str() == Some("power-saver") {
        Duration::from_millis(STREAM_THROTTLE_POWER_SAVER_MS)
    } else {
        Duration::from_millis(STREAM_THROTTLE_NORMAL_MS)
    }
}

/// Reads a single newline-terminated line up to `max_bytes`. Any bytes beyond `max_bytes`
/// up to the next `\n` are discarded safely so hostile/buggy streams cannot OOM the shell.
pub fn read_line_bounded<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<(String, bool)>> {
    let mut buf = Vec::with_capacity(256.min(max_bytes));
    let mut truncated = false;
    let mut saw_any = false;

    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            break;
        }
        saw_any = true;
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let chunk = &available[..=nl_pos];
            if !truncated {
                let remaining = max_bytes.saturating_sub(buf.len());
                if chunk.len() <= remaining {
                    buf.extend_from_slice(chunk);
                } else {
                    buf.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                }
            }
            reader.consume(nl_pos + 1);
            break;
        }
        let len = available.len();
        if !truncated {
            let remaining = max_bytes.saturating_sub(buf.len());
            if len <= remaining {
                buf.extend_from_slice(available);
            } else {
                buf.extend_from_slice(&available[..remaining]);
                truncated = true;
            }
        }
        reader.consume(len);
    }

    if !saw_any {
        return Ok(None);
    }
    Ok(Some((
        String::from_utf8_lossy(&buf).into_owned(),
        truncated,
    )))
}

/// Runs a short-lived `<source exec="...">` command with a hard timeout and bounded stdout read.
fn run_cmd_with_timeout(cmd_str: &str, timeout: Duration, name: &str) -> (Option<String>, bool) {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", cmd_str])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::util::process::set_parent_death_signal(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return (None, false),
    };

    let stdout_handle = child.stdout.take().map(|mut out| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let mut limited = (&mut out).take((MAX_SOURCE_LINE_BYTES as u64) + 1);
            let _ = limited.read_to_end(&mut buf);
            let truncated = buf.len() > MAX_SOURCE_LINE_BYTES;
            if truncated {
                buf.truncate(MAX_SOURCE_LINE_BYTES);
            }
            (String::from_utf8_lossy(&buf).into_owned(), truncated)
        })
    });

    let start = Instant::now();
    let timed_out = loop {
        match child.try_wait() {
            Ok(Some(_)) => break false,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    break true;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break true;
            }
        }
    };

    if timed_out {
        eprintln!(
            "shellie: peringatan <source name=\"{name}\"> melewati timeout {}s (dihentikan)",
            timeout.as_secs()
        );
        return (None, false);
    }

    match stdout_handle.and_then(|h| h.join().ok()) {
        Some((text, trunc)) => (Some(text), trunc),
        None => (None, false),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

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

        assert_eq!(
            parse_source_payload("not-json", SourceFormat::Json),
            Value::from("not-json")
        );
    }

    #[test]
    fn bounded_line_reader_truncates_oversized_lines_cleanly() {
        let mut payload = vec![b'a'; 100];
        payload.push(b'\n');
        payload.extend_from_slice(b"next\n");
        let mut reader = BufReader::new(Cursor::new(payload));

        let (first, trunc1) = read_line_bounded(&mut reader, 32).unwrap().unwrap();
        assert!(trunc1);
        assert_eq!(first.len(), 32);

        let (second, trunc2) = read_line_bounded(&mut reader, 32).unwrap().unwrap();
        assert!(!trunc2);
        assert_eq!(second, "next\n");
        assert!(read_line_bounded(&mut reader, 32).unwrap().is_none());
    }

    #[test]
    fn throttle_interval_slows_down_in_power_saver() {
        let bus = StateBus::new();
        assert_eq!(
            stream_throttle_interval(&bus),
            Duration::from_millis(STREAM_THROTTLE_NORMAL_MS)
        );
        bus.set("power.profile", "power-saver");
        assert_eq!(
            stream_throttle_interval(&bus),
            Duration::from_millis(STREAM_THROTTLE_POWER_SAVER_MS)
        );
    }

    #[test]
    fn command_timeout_kills_hung_subprocess() {
        let start = Instant::now();
        let (out, trunc) = run_cmd_with_timeout("sleep 5", Duration::from_millis(120), "hung");
        assert!(out.is_none());
        assert!(!trunc);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn spawns_and_reaps_child_with_pdeathsig_cleanly() {
        let (out, trunc) = run_cmd_with_timeout(
            r#"echo '{"temp": 26, "unit": "C"}'"#,
            Duration::from_secs(2),
            "ok",
        );
        assert!(!trunc);
        let val = parse_source_payload(&out.unwrap(), SourceFormat::Json);
        assert_eq!(val.get_dotted("temp"), Some(&Value::Int(26)));
        assert_eq!(val.get_dotted("unit"), Some(&Value::from("C")));
    }

    #[test]
    fn source_refresh_runs_once_respects_single_in_flight_and_ignores_missing() {
        let ctx = glib::MainContext::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        let _guard = loop {
            match ctx.acquire() {
                Ok(g) => break g,
                Err(_) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("acquire main context: {e}"),
            }
        };

        let bus = StateBus::new();
        let mut mgr = SourceManager::new();
        mgr.spawn_all(
            &[SourceDef {
                name: "ping".to_owned(),
                kind: SourceKind::Exec {
                    cmd: "echo ok-refresh".to_owned(),
                    interval_ms: 3_600_000,
                    allow_high_freq: false,
                },
                format: SourceFormat::Text,
                timeout_ms: 2000,
                owner_overlay: Some("hidden-ov".to_owned()),
                pos: super::super::template::SourcePos::new("test.xml", 1, 1),
            }],
            &bus,
        );

        assert!(!mgr.refresh("missing"));
        assert!(mgr.refresh("ping"));
        // Calling refresh again immediately while first run is in flight must be throttled safely.
        assert!(mgr.refresh("ping"));

        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end && bus.get("source.ping") != Value::from("ok-refresh") {
            let _ = ctx.iteration(false);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(bus.get("source.ping"), Value::from("ok-refresh"));
        mgr.shutdown();
    }
}

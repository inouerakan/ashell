use std::cell::RefCell;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::gio::{self, prelude::*};
use gtk4::glib;

use super::state_bus::{StateBus, SubscriptionId};

/// Resolves the runtime Unix domain socket path for `shellie inspect [--watch]`.
pub fn inspect_socket_path() -> PathBuf {
    if let Some(rt) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(rt).join("shellie-inspect.sock");
    }
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/shellie-inspect-{uid}.sock"))
}

pub type PerfReportFn = Rc<dyn Fn() -> String>;
pub type TreeReportFn = Rc<dyn Fn(Option<&str>) -> String>;

/// Event-driven Unix domain socket server running natively on the GTK4 main loop via
/// `gio::SocketService` (0 extra threads, 0 polling, 0% idle CPU) powering
/// `shellie inspect`, `shellie inspect --watch`, `shellie inspect --perf`, and `shellie inspect --tree`.
pub struct InspectServer {
    path: PathBuf,
    service: gio::SocketService,
    bus: StateBus,
    active_subs: Rc<RefCell<Vec<SubscriptionId>>>,
}

impl InspectServer {
    #[allow(dead_code)]
    pub fn start_with_perf(bus: StateBus, perf_fn: Option<PerfReportFn>) -> Option<Self> {
        Self::start_with_reporters(bus, perf_fn, None)
    }

    pub fn start_with_reporters(
        bus: StateBus,
        perf_fn: Option<PerfReportFn>,
        tree_fn: Option<TreeReportFn>,
    ) -> Option<Self> {
        let path = inspect_socket_path();
        if path.exists() {
            let _ = fs::remove_file(&path);
        }

        let service = gio::SocketService::new();
        let addr = gio::UnixSocketAddress::new(&path);
        if let Err(err) = service.add_address(
            &addr,
            gio::SocketType::Stream,
            gio::SocketProtocol::Default,
            None::<&glib::Object>,
        ) {
            eprintln!(
                "shellie: gagal membuka socket inspect {}: {err}",
                path.display()
            );
            return None;
        }
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));

        let active_subs: Rc<RefCell<Vec<SubscriptionId>>> = Rc::new(RefCell::new(Vec::new()));
        let bus_cb = bus.clone();
        let subs_cb = Rc::clone(&active_subs);

        service.connect_incoming(move |_, conn, _| {
            let conn = conn.clone();
            let bus = bus_cb.clone();
            let subs = Rc::clone(&subs_cb);
            let perf = perf_fn.clone();
            let tree = tree_fn.clone();
            glib::spawn_future_local(async move {
                handle_connection(conn, bus, subs, perf, tree).await;
            });
            true
        });

        service.start();

        Some(Self {
            path,
            service,
            bus,
            active_subs,
        })
    }

    pub fn shutdown(&mut self) {
        self.service.stop();
        self.service.close();
        for id in self.active_subs.borrow_mut().drain(..) {
            self.bus.unsubscribe(id);
        }
        if self.path.exists() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl Drop for InspectServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn handle_connection(
    conn: gio::SocketConnection,
    bus: StateBus,
    active_subs: Rc<RefCell<Vec<SubscriptionId>>>,
    perf_fn: Option<PerfReportFn>,
    tree_fn: Option<TreeReportFn>,
) {
    let input = gio::DataInputStream::new(&conn.input_stream());
    let output = conn.output_stream();

    let cmd = match input.read_line_utf8_future(glib::Priority::DEFAULT).await {
        Ok(Some(line)) => line.trim().to_owned(),
        _ => return,
    };

    if cmd == "PERF" {
        let report = perf_fn
            .as_ref()
            .map_or_else(|| "perf reporter belum aktif\n".to_owned(), |f| f());
        let _ = output
            .write_all_future(report.into_bytes(), glib::Priority::DEFAULT)
            .await;
        let _ = conn.close_future(glib::Priority::DEFAULT).await;
        return;
    }

    if cmd == "TREE" || cmd.starts_with("TREE ") {
        let filter = cmd.strip_prefix("TREE ").map(str::trim).filter(|s| !s.is_empty());
        let report = tree_fn
            .as_ref()
            .map_or_else(|| "tree inspector belum aktif\n".to_owned(), |f| f(filter));
        let _ = output
            .write_all_future(report.into_bytes(), glib::Priority::DEFAULT)
            .await;
        let _ = conn.close_future(glib::Priority::DEFAULT).await;
        return;
    }

    let mut initial = String::new();
    for (k, v) in bus.snapshot() {
        initial.push_str(&format!("{k} = {v}\n"));
    }
    if output
        .write_all_future(initial.into_bytes(), glib::Priority::DEFAULT)
        .await
        .is_err()
    {
        return;
    }

    if cmd != "WATCH" {
        let _ = conn.close_future(glib::Priority::DEFAULT).await;
        return;
    }

    let (tx, rx) = async_channel::unbounded::<String>();
    let sub_id = bus.subscribe_any(move |key, val| {
        let ts = glib::DateTime::now_local()
            .ok()
            .and_then(|dt| dt.format("%H:%M:%S").ok())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "--:--:--".to_owned());
        let _ = tx.send_blocking(format!("[{ts}] {key} = {val}\n"));
    });
    active_subs.borrow_mut().push(sub_id);

    // Watch for client disconnect (HUP/EOF) so `Ctrl+C` cleans up immediately even while idle.
    let rx_close = rx.clone();
    let socket = conn.socket();
    glib::spawn_future_local(async move {
        let _ = gio::prelude::SocketExtManual::create_source_future(
            &socket,
            glib::IOCondition::HUP | glib::IOCondition::ERR | glib::IOCondition::IN,
            None::<&gio::Cancellable>,
            glib::Priority::DEFAULT,
        )
        .await;
        rx_close.close();
    });

    while let Ok(line) = rx.recv().await {
        if output
            .write_all_future(line.into_bytes(), glib::Priority::DEFAULT)
            .await
            .is_err()
        {
            break;
        }
    }

    bus.unsubscribe(sub_id);
    active_subs.borrow_mut().retain(|&id| id != sub_id);
    let _ = conn.close_future(glib::Priority::DEFAULT).await;
}

/// CLI client for `shellie inspect`, `shellie inspect --watch`, and `shellie inspect --perf`.
pub fn run_inspect_cli(watch: bool) -> glib::ExitCode {
    run_inspect_mode(if watch { "WATCH" } else { "SNAPSHOT" })
}

pub fn run_inspect_perf_cli() -> glib::ExitCode {
    run_inspect_mode("PERF")
}

pub fn run_inspect_tree_cli(window: Option<&str>) -> glib::ExitCode {
    match window.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => run_inspect_mode(&format!("TREE {name}")),
        None => run_inspect_mode("TREE"),
    }
}

fn run_inspect_mode(mode: &str) -> glib::ExitCode {
    let path = inspect_socket_path();
    let mut stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(_) => {
            eprintln!(
                "shellie: instance belum berjalan (socket {} tidak aktif)",
                path.display()
            );
            return glib::ExitCode::FAILURE;
        }
    };

    let req = format!("{mode}\n");
    if let Err(err) = stream
        .write_all(req.as_bytes())
        .and_then(|()| stream.flush())
    {
        eprintln!("shellie: gagal mengirim perintah inspect: {err}");
        return glib::ExitCode::FAILURE;
    }

    let reader = BufReader::new(stream);
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in reader.lines() {
        match line {
            Ok(text) => {
                if writeln!(out, "{text}").is_err() || out.flush().is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    glib::ExitCode::SUCCESS
}

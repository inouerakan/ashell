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

/// Resolves the runtime Unix domain socket path for `ashell inspect [--watch]`.
pub fn inspect_socket_path() -> PathBuf {
    if let Some(rt) = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(rt).join("ashell-inspect.sock");
    }
    let uid = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/ashell-inspect-{uid}.sock"))
}

/// Event-driven Unix domain socket server running natively on the GTK4 main loop via
/// `gio::SocketService` (0 extra threads, 0 polling, 0% idle CPU) powering
/// `ashell inspect` and `ashell inspect --watch`.
pub struct InspectServer {
    path: PathBuf,
    service: gio::SocketService,
    bus: StateBus,
    active_subs: Rc<RefCell<Vec<SubscriptionId>>>,
}

impl InspectServer {
    pub fn start(bus: StateBus) -> Option<Self> {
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
                "ashell: gagal membuka socket inspect {}: {err}",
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
            glib::spawn_future_local(async move {
                handle_connection(conn, bus, subs).await;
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
) {
    let input = gio::DataInputStream::new(&conn.input_stream());
    let output = conn.output_stream();

    let cmd = match input.read_line_utf8_future(glib::Priority::DEFAULT).await {
        Ok(Some(line)) => line.trim().to_owned(),
        _ => return,
    };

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

/// CLI client for `ashell inspect` / `ashell inspect --watch`.
pub fn run_inspect_cli(watch: bool) -> glib::ExitCode {
    let path = inspect_socket_path();
    let mut stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(_) => {
            eprintln!(
                "ashell: instance belum berjalan (socket {} tidak aktif)",
                path.display()
            );
            return glib::ExitCode::FAILURE;
        }
    };

    let req = if watch {
        b"WATCH\n".as_slice()
    } else {
        b"SNAPSHOT\n".as_slice()
    };
    if let Err(err) = stream.write_all(req).and_then(|()| stream.flush()) {
        eprintln!("ashell: gagal mengirim perintah inspect: {err}");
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

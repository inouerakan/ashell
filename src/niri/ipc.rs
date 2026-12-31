use std::env;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::Duration;

use async_channel::Sender;
use serde_json::{Value, json};

use crate::niri::types::{IpcMessage, parse_event};

const INITIAL_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(2);
const ACTION_TIMEOUT: Duration = Duration::from_millis(250);

/// Spawns a lightweight blocking thread reading Niri's `$NIRI_SOCKET` event stream.
/// Because `read_line` blocks in the kernel, idle CPU usage is effectively 0%.
pub fn spawn_event_stream(tx: Sender<IpcMessage>) {
    let result = thread::Builder::new()
        .name("niri-ipc".into())
        .spawn(move || run_event_loop(tx));

    if let Err(err) = result {
        eprintln!("shellie: failed to spawn niri-ipc thread: {err}");
    }
}

fn run_event_loop(tx: Sender<IpcMessage>) {
    let mut backoff = INITIAL_BACKOFF;

    loop {
        let Some(socket_path) = env::var_os("NIRI_SOCKET") else {
            eprintln!("shellie: NIRI_SOCKET is not set; retrying...");
            if tx.send_blocking(IpcMessage::Disconnected).is_err() {
                return;
            }
            thread::sleep(MAX_BACKOFF);
            continue;
        };

        let mut stream = match UnixStream::connect(&socket_path) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("shellie: failed to connect to NIRI_SOCKET: {err}");
                if tx.send_blocking(IpcMessage::Disconnected).is_err() {
                    return;
                }
                thread::sleep(backoff);
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }
        };

        if let Err(err) = stream.write_all(b"\"EventStream\"\n").and_then(|()| stream.flush()) {
            eprintln!("shellie: failed to request EventStream: {err}");
            thread::sleep(backoff);
            backoff = (backoff * 2).min(MAX_BACKOFF);
            continue;
        }

        let mut reader = BufReader::new(stream);
        let mut line = String::new();

        match reader.read_line(&mut line) {
            Ok(0) => {
                eprintln!("shellie: NIRI_SOCKET closed during EventStream handshake");
                thread::sleep(backoff);
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }
            Ok(_) => match serde_json::from_str::<Value>(&line) {
                Ok(v) if v.get("Ok").is_some() => {
                    backoff = INITIAL_BACKOFF;
                }
                Ok(v) => {
                    eprintln!("shellie: unexpected EventStream reply: {v}");
                    thread::sleep(backoff);
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                    continue;
                }
                Err(err) => {
                    eprintln!("shellie: invalid EventStream handshake JSON: {err}");
                    thread::sleep(backoff);
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                    continue;
                }
            },
            Err(err) => {
                eprintln!("shellie: error reading EventStream handshake: {err}");
                thread::sleep(backoff);
                backoff = (backoff * 2).min(MAX_BACKOFF);
                continue;
            }
        }

        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    eprintln!("shellie: NIRI_SOCKET stream ended; reconnecting...");
                    if tx.send_blocking(IpcMessage::Disconnected).is_err() {
                        return;
                    }
                    break;
                }
                Ok(_) => match parse_event(&line) {
                    Ok(Some(event)) => {
                        if tx.send_blocking(IpcMessage::Event(event)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        eprintln!("shellie: failed to parse Niri event: {err}");
                    }
                },
                Err(err) => {
                    eprintln!("shellie: error reading from NIRI_SOCKET: {err}");
                    if tx.send_blocking(IpcMessage::Disconnected).is_err() {
                        return;
                    }
                    break;
                }
            }
        }

        thread::sleep(backoff);
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

#[derive(Debug, Clone, Copy)]
pub enum ScreenshotMode {
    Area,
    Window,
    Screen,
}

fn send_action(payload: Value, label: &str) {
    let Some(socket_path) = env::var_os("NIRI_SOCKET") else {
        eprintln!("shellie: cannot send {label}, NIRI_SOCKET is not set");
        return;
    };

    let Ok(mut stream) = UnixStream::connect(&socket_path) else {
        eprintln!("shellie: failed to connect to NIRI_SOCKET for {label}");
        return;
    };

    let _ = stream.set_write_timeout(Some(ACTION_TIMEOUT));
    let _ = stream.set_read_timeout(Some(ACTION_TIMEOUT));

    if let Ok(mut encoded) = serde_json::to_vec(&payload) {
        encoded.push(b'\n');
        if let Err(err) = stream.write_all(&encoded).and_then(|()| stream.flush()) {
            eprintln!("shellie: failed to send {label} action: {err}");
            return;
        }

        let mut reader = BufReader::new(stream);
        let mut reply = String::new();
        if let Err(err) = reader.read_line(&mut reply) {
            eprintln!("shellie: failed to read {label} reply: {err}");
        }
    }
}

/// Sends a one-shot `FocusWorkspace` action over a separate short-lived socket connection
/// so the read-only `EventStream` socket stays uninterrupted.
pub fn focus_workspace(workspace_id: u64) {
    let payload = json!({
        "Action": {
            "FocusWorkspace": {
                "reference": { "Id": workspace_id }
            }
        }
    });
    send_action(payload, "FocusWorkspace");
}

pub fn focus_workspace_up() {
    send_action(json!({ "Action": { "FocusWorkspaceUp": {} } }), "FocusWorkspaceUp");
}

pub fn focus_workspace_down() {
    send_action(
        json!({ "Action": { "FocusWorkspaceDown": {} } }),
        "FocusWorkspaceDown",
    );
}

/// Triggers Niri's native screenshot actions (copies to clipboard and saves per `screenshot-path`).
pub fn take_screenshot(mode: ScreenshotMode) {
    let (payload, label) = match mode {
        ScreenshotMode::Area => (
            json!({ "Action": { "Screenshot": { "show_pointer": true } } }),
            "Screenshot",
        ),
        ScreenshotMode::Window => (
            json!({
                "Action": {
                    "ScreenshotWindow": {
                        "id": null,
                        "write_to_disk": true,
                        "show_pointer": false
                    }
                }
            }),
            "ScreenshotWindow",
        ),
        ScreenshotMode::Screen => (
            json!({
                "Action": {
                    "ScreenshotScreen": {
                        "write_to_disk": true,
                        "show_pointer": true
                    }
                }
            }),
            "ScreenshotScreen",
        ),
    };
    send_action(payload, label);
}

/// Logs out of the current Niri session via native IPC.
pub fn quit() {
    send_action(
        json!({ "Action": { "Quit": { "skip_confirmation": true } } }),
        "Quit",
    );
}

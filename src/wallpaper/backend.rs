use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{io, thread};

const DAEMON_POLL_ATTEMPTS: u32 = 12;
const DAEMON_POLL_DELAY: Duration = Duration::from_millis(100);

fn daemon_ready() -> Result<bool, io::Error> {
    let status = Command::new("awww")
        .arg("query")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(status.success())
}

fn ensure_daemon() -> Result<(), String> {
    match daemon_ready() {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err("awww belum terpasang (sudo pacman -S awww)".to_owned());
        }
        Err(err) => return Err(format!("gagal menjalankan awww query: {err}")),
    }

    // Launch detached via `sh` and immediately reap `sh` so `awww-daemon` is
    // reparented to PID 1 and can never remain a zombie child of `shellie`.
    let status = Command::new("sh")
        .args(["-c", "awww-daemon </dev/null >/dev/null 2>&1 &"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|err| format!("gagal menjalankan awww-daemon: {err}"))?;

    if !status.success() {
        return Err(format!("gagal menjalankan awww-daemon (status {status})"));
    }

    for _ in 0..DAEMON_POLL_ATTEMPTS {
        thread::sleep(DAEMON_POLL_DELAY);
        if matches!(daemon_ready(), Ok(true)) {
            return Ok(());
        }
    }

    Err("awww-daemon tidak merespons tepat waktu".to_owned())
}

/// Applies `path` to all connected monitors via `awww img` with configured transition settings.
pub fn apply_wallpaper(
    path: &Path,
    transition_type: &str,
    transition_duration: f64,
    transition_fps: u32,
) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("file tidak ditemukan: {}", path.display()));
    }

    ensure_daemon()?;

    let duration_arg = format!("{transition_duration:.2}");
    let fps_arg = transition_fps.to_string();

    let output = Command::new("awww")
        .arg("img")
        .arg(path)
        .args([
            "--transition-type",
            transition_type,
            "--transition-duration",
            &duration_arg,
            "--transition-fps",
            &fps_arg,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                "awww belum terpasang (sudo pacman -S awww)".to_owned()
            } else {
                format!("gagal menjalankan awww img: {err}")
            }
        })?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr.trim();
        if msg.is_empty() {
            Err(format!("awww img gagal (status {})", output.status))
        } else {
            Err(msg.to_owned())
        }
    }
}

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

    Command::new("awww-daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                "awww-daemon belum terpasang (sudo pacman -S awww)".to_owned()
            } else {
                format!("gagal menjalankan awww-daemon: {err}")
            }
        })?;

    for _ in 0..DAEMON_POLL_ATTEMPTS {
        thread::sleep(DAEMON_POLL_DELAY);
        if matches!(daemon_ready(), Ok(true)) {
            return Ok(());
        }
    }

    Err("awww-daemon tidak merespons tepat waktu".to_owned())
}

/// Applies `path` to all connected monitors via `awww img` with a smooth transition.
pub fn apply_wallpaper(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("file tidak ditemukan: {}", path.display()));
    }

    ensure_daemon()?;

    let output = Command::new("awww")
        .arg("img")
        .arg(path)
        .args([
            "--transition-type",
            "grow",
            "--transition-duration",
            "0.6",
            "--transition-fps",
            "60",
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

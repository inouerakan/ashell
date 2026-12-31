use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::SystemTime;

use async_channel::{Receiver, Sender};

pub const MAX_CACHED_ART_FILES: usize = 20;
const MAX_ART_BYTES: &str = "5242880";
const CURL_CONNECT_TIMEOUT_SECS: &str = "3";
const CURL_MAX_TIME_SECS: &str = "6";
const CURL_MAX_REDIRS: &str = "3";

#[derive(Debug, Clone)]
pub struct ArtCacheEvent {
    pub generation: u64,
    pub raw_url: String,
    pub local_path: PathBuf,
}

/// Returns true only when `url` uses an explicit `http://` or `https://` scheme with a
/// non-empty host and no control characters/whitespace (rejecting `file://`, `ftp://`, etc.).
pub fn is_remote_art_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !host.starts_with(':')
}

/// Resolves `~/.cache/shellie/art` (honoring `$XDG_CACHE_HOME`).
pub fn art_cache_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("shellie/art");
    }
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".cache/shellie/art");
    }
    std::env::temp_dir().join("shellie-art-cache")
}

/// Computes a deterministic 64-bit FNV-1a hex digest for cache filenames (zero extra crates).
pub fn fnv1a_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Removes oldest cached `*.img` files by modification time so at most `max_files` remain.
pub fn prune_cache(dir: &Path, max_files: usize) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut files: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("img"))
        })
        .map(|p| {
            let mtime = fs::metadata(&p)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (p, mtime)
        })
        .collect();

    if files.len() <= max_files {
        return 0;
    }

    // Sort newest first; delete everything past `max_files`.
    files.sort_by_key(|a| std::cmp::Reverse(a.1));
    let mut removed = 0usize;
    for (path, _) in files.into_iter().skip(max_files) {
        if fs::remove_file(path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Looks up an already-cached remote art URL on disk without spawning `curl`.
pub fn cached_art_path(dir: &Path, raw_url: &str) -> Option<PathBuf> {
    let path = dir.join(format!("{}.img", fnv1a_hex(raw_url.trim())));
    if path.is_file()
        && fs::metadata(&path).is_ok_and(|m| m.len() > 0)
    {
        Some(path)
    } else {
        None
    }
}

type ArtWorkerChannels = (Receiver<(u64, String)>, Sender<ArtCacheEvent>);

/// Lightweight lazy worker that fetches remote album art using `curl` (no `reqwest`/`openssl`)
/// with an `AtomicU64` generation guard so rapid track skips cancel stale downloads cleanly.
pub struct ArtCacheWorker {
    cmd_tx: Sender<(u64, String)>,
    current_gen: Arc<AtomicU64>,
    started: AtomicBool,
    rx_slot: std::sync::Mutex<Option<ArtWorkerChannels>>,
    ev_rx: std::sync::Mutex<Option<Receiver<ArtCacheEvent>>>,
}

impl ArtCacheWorker {
    pub fn new_lazy() -> Self {
        let (cmd_tx, cmd_rx) = async_channel::unbounded();
        let (ev_tx, ev_rx) = async_channel::unbounded();
        Self {
            cmd_tx,
            current_gen: Arc::new(AtomicU64::new(0)),
            started: AtomicBool::new(false),
            rx_slot: std::sync::Mutex::new(Some((cmd_rx, ev_tx))),
            ev_rx: std::sync::Mutex::new(Some(ev_rx)),
        }
    }

    pub fn take_event_receiver(&self) -> Option<Receiver<ArtCacheEvent>> {
        self.ev_rx.lock().ok().and_then(|mut g| g.take())
    }

    pub fn current_generation(&self) -> u64 {
        self.current_gen.load(Ordering::Relaxed)
    }

    pub fn cancel_pending(&self) {
        self.current_gen.fetch_add(1, Ordering::Relaxed);
    }

    pub fn request(&self, raw_url: String) -> u64 {
        self.ensure_started();
        let gen_id = self.current_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.cmd_tx.send_blocking((gen_id, raw_url));
        gen_id
    }

    fn ensure_started(&self) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some((cmd_rx, ev_tx)) = self.rx_slot.lock().ok().and_then(|mut g| g.take()) else {
            return;
        };
        let gen_ref = Arc::clone(&self.current_gen);
        let cache_dir = art_cache_dir();
        if let Err(err) = thread::Builder::new()
            .name("media-art-worker".into())
            .spawn(move || run_worker(cmd_rx, ev_tx, gen_ref, cache_dir))
        {
            eprintln!("shellie: gagal spawn media-art-worker: {err}");
        }
    }
}

fn run_worker(
    cmd_rx: Receiver<(u64, String)>,
    ev_tx: Sender<ArtCacheEvent>,
    current_gen: Arc<AtomicU64>,
    cache_dir: PathBuf,
) {
    while let Ok((generation, raw_url)) = cmd_rx.recv_blocking() {
        if current_gen.load(Ordering::Relaxed) != generation {
            continue;
        }
        let trimmed = raw_url.trim();
        if !is_remote_art_url(trimmed) {
            continue;
        }
        if let Some(existing) = cached_art_path(&cache_dir, trimmed) {
            if ev_tx
                .send_blocking(ArtCacheEvent {
                    generation,
                    raw_url,
                    local_path: existing,
                })
                .is_err()
            {
                return;
            }
            continue;
        }

        if fs::create_dir_all(&cache_dir).is_err() {
            continue;
        }

        let hash = fnv1a_hex(trimmed);
        let final_path = cache_dir.join(format!("{hash}.img"));
        let tmp_path = cache_dir.join(format!("{hash}.{generation}.tmp"));

        let status = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--max-redirs",
                CURL_MAX_REDIRS,
                "--proto",
                "=https,http",
                "--proto-redir",
                "=https,http",
                "--connect-timeout",
                CURL_CONNECT_TIMEOUT_SECS,
                "--max-time",
                CURL_MAX_TIME_SECS,
                "--max-filesize",
                MAX_ART_BYTES,
                "-o",
            ])
            .arg(&tmp_path)
            .arg("--")
            .arg(trimmed)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        let ok = status.is_ok_and(|s| s.success())
            && fs::metadata(&tmp_path).is_ok_and(|m| m.len() > 0);
        if !ok || current_gen.load(Ordering::Relaxed) != generation {
            let _ = fs::remove_file(&tmp_path);
            continue;
        }

        if fs::rename(&tmp_path, &final_path).is_err() {
            let _ = fs::remove_file(&tmp_path);
            continue;
        }
        let _ = prune_cache(&cache_dir, MAX_CACHED_ART_FILES);

        if ev_tx
            .send_blocking(ArtCacheEvent {
                generation,
                raw_url,
                local_path: final_path,
            })
            .is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn hashes_remote_urls_and_evicts_oldest_cache_files() {
        assert!(is_remote_art_url("https://i.scdn.co/image/abc"));
        assert!(is_remote_art_url("http://example.com/cover.png"));
        assert!(is_remote_art_url("HTTPS://cdn.example.com/art.jpg"));
        assert!(!is_remote_art_url("file:///tmp/cover.png"));
        assert!(!is_remote_art_url("ftp://example.com/cover.png"));
        assert!(!is_remote_art_url("javascript:alert(1)"));
        assert!(!is_remote_art_url("https://"));
        assert!(!is_remote_art_url("http:///no-host.png"));
        assert!(!is_remote_art_url("https://example.com/a\n-o"));
        assert_eq!(fnv1a_hex("https://a"), fnv1a_hex("https://a"));
        assert_ne!(fnv1a_hex("https://a"), fnv1a_hex("https://b"));

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("shellie_art_cache_test_{nanos}"));
        fs::create_dir_all(&dir).unwrap();

        for i in 0..25u64 {
            let p = dir.join(format!("art_{i:02}.img"));
            fs::write(&p, b"img").unwrap();
            let file = fs::File::options().write(true).open(&p).unwrap();
            let mtime = UNIX_EPOCH + Duration::from_secs(1_700_000_000 + i * 10);
            let _ = file.set_modified(mtime);
        }

        let removed = prune_cache(&dir, MAX_CACHED_ART_FILES);
        assert_eq!(removed, 5);
        assert!(!dir.join("art_00.img").exists());
        assert!(!dir.join("art_04.img").exists());
        assert!(dir.join("art_05.img").exists());
        assert!(dir.join("art_24.img").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}

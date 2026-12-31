use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs, io};

use crate::clipboard::types::{ClipboardContent, ClipboardEntry};

pub const MAX_ENTRIES: usize = 50;
pub const MAX_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MimeChoice {
    Image(&'static str),
    Text(&'static str),
}

pub fn state_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("shellie/clipboard.json"))
}

pub fn image_cache_dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("shellie/clipboard"))
}

pub fn fnv1a_64(tag: u8, bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let prime: u64 = 0x0100_0000_01b3;
    hash ^= u64::from(tag);
    hash = hash.wrapping_mul(prime);
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(prime);
    }
    hash
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Picks the preferred clipboard MIME type, returning `None` for password manager hints
/// or unsupported selections.
pub fn select_mime_kind(types_output: &str) -> Option<MimeChoice> {
    let types: Vec<&str> = types_output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    if types
        .iter()
        .any(|t| t.eq_ignore_ascii_case("x-kde-passwordManagerHint"))
    {
        return None;
    }

    for img in ["image/png", "image/webp", "image/jpeg"] {
        if types.contains(&img) {
            return Some(MimeChoice::Image(img));
        }
    }

    for txt in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] {
        if types.iter().any(|t| t.eq_ignore_ascii_case(txt)) {
            return Some(MimeChoice::Text(txt));
        }
    }

    if types
        .iter()
        .any(|t| t.to_ascii_lowercase().starts_with("text/plain;"))
    {
        return Some(MimeChoice::Text("text/plain"));
    }

    None
}

pub fn load_history() -> Vec<ClipboardEntry> {
    let Some(path) = state_path() else {
        return Vec::new();
    };
    load_history_from(&path)
}

pub fn load_history_from(path: &Path) -> Vec<ClipboardEntry> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let entries: Vec<ClipboardEntry> = serde_json::from_str(&raw).unwrap_or_default();
    entries
        .into_iter()
        .filter(|e| match &e.content {
            ClipboardContent::Text { text } => !text.trim().is_empty(),
            ClipboardContent::Image { path, .. } => path.is_file(),
        })
        .take(MAX_ENTRIES)
        .collect()
}

pub fn save_history(entries: &[ClipboardEntry]) -> io::Result<()> {
    let Some(path) = state_path() else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "HOME / XDG_STATE_HOME not set",
        ));
    };
    save_history_to(&path, entries)
}

pub fn save_history_to(path: &Path, entries: &[ClipboardEntry]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string(entries)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Inserts `entry` at the front of `entries`, deduplicating by `id` and capping at `max_entries`.
/// Returns `(changed, evicted_image_paths)`.
pub fn insert_entry(
    entries: &mut Vec<ClipboardEntry>,
    entry: ClipboardEntry,
    max_entries: usize,
) -> (bool, Vec<PathBuf>) {
    if entries.first().is_some_and(|head| head.id == entry.id) {
        return (false, Vec::new());
    }

    entries.retain(|existing| existing.id != entry.id);
    entries.insert(0, entry);

    let evicted_images = truncate_entries(entries, max_entries);
    (true, evicted_images)
}

pub fn truncate_entries(entries: &mut Vec<ClipboardEntry>, max_entries: usize) -> Vec<PathBuf> {
    let mut evicted_images = Vec::new();
    if entries.len() > max_entries {
        for dropped in entries.drain(max_entries..) {
            if let ClipboardContent::Image { path, .. } = dropped.content {
                evicted_images.push(path);
            }
        }
    }
    evicted_images
}

pub fn remove_entry(entries: &mut Vec<ClipboardEntry>, id: u64) -> (bool, Option<PathBuf>) {
    let Some(pos) = entries.iter().position(|e| e.id == id) else {
        return (false, None);
    };
    let removed = entries.remove(pos);
    let img_path = match removed.content {
        ClipboardContent::Image { path, .. } => Some(path),
        ClipboardContent::Text { .. } => None,
    };
    (true, img_path)
}

fn image_ext(mime: &str) -> &'static str {
    match mime {
        "image/webp" => "webp",
        "image/jpeg" => "jpg",
        _ => "png",
    }
}

/// Reads the current Wayland selection via `wl-paste` (non-blocking, bounded size).
pub fn capture_current_clipboard() -> Option<ClipboardEntry> {
    let types_out = Command::new("wl-paste")
        .arg("--list-types")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !types_out.status.success() {
        return None;
    }

    let types_str = String::from_utf8_lossy(&types_out.stdout);
    let choice = select_mime_kind(&types_str)?;

    match choice {
        MimeChoice::Text(mime) => {
            let out = Command::new("wl-paste")
                .args(["--no-newline", "--type", mime])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success() && !o.stdout.is_empty())
                .or_else(|| {
                    Command::new("wl-paste")
                        .arg("--no-newline")
                        .stdin(Stdio::null())
                        .stderr(Stdio::null())
                        .output()
                        .ok()
                })?;
            if !out.status.success() || out.stdout.is_empty() || out.stdout.len() > MAX_TEXT_BYTES {
                return None;
            }
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            if text.trim().is_empty() {
                return None;
            }
            let id = fnv1a_64(1, text.as_bytes());
            Some(ClipboardEntry {
                id,
                content: ClipboardContent::Text { text },
                copied_at: now_unix_secs(),
            })
        }
        MimeChoice::Image(mime) => {
            let out = Command::new("wl-paste")
                .args(["--no-newline", "--type", mime])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            if !out.status.success()
                || out.stdout.is_empty()
                || out.stdout.len() > MAX_IMAGE_BYTES
            {
                return None;
            }
            let cache_dir = image_cache_dir()?;
            fs::create_dir_all(&cache_dir).ok()?;

            let id = fnv1a_64(2, &out.stdout);
            let ext = image_ext(mime);
            let path = cache_dir.join(format!("{id:016x}.{ext}"));
            if !path.is_file() {
                let tmp = cache_dir.join(format!("{id:016x}.tmp.{ext}"));
                fs::write(&tmp, &out.stdout).ok()?;
                fs::rename(&tmp, &path).ok()?;
            }
            let bytes = out.stdout.len() as u64;
            Some(ClipboardEntry {
                id,
                content: ClipboardContent::Image {
                    path,
                    mime: mime.to_owned(),
                    bytes,
                },
                copied_at: now_unix_secs(),
            })
        }
    }
}

pub fn copy_entry(entry: &ClipboardEntry) -> Result<(), String> {
    let (mime, data): (&str, Vec<u8>) = match &entry.content {
        ClipboardContent::Text { text } => ("text/plain;charset=utf-8", text.as_bytes().to_vec()),
        ClipboardContent::Image { path, mime, .. } => {
            let bytes =
                fs::read(path).map_err(|err| format!("gagal membaca cache gambar: {err}"))?;
            (mime.as_str(), bytes)
        }
    };

    let mut child = Command::new("wl-copy")
        .args(["--type", mime])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("gagal menjalankan wl-copy: {err}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(&data)
            .map_err(|err| format!("gagal menulis ke wl-copy: {err}"))?;
    }

    // Do not pipe stdout/stderr: `wl-copy` forks a background daemon that inherits
    // open output FDs, so `wait_with_output()` would deadlock until overwritten.
    let status = child
        .wait()
        .map_err(|err| format!("gagal menunggu wl-copy: {err}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy gagal (status {status})"))
    }
}

pub fn remove_image_if_unused(path: &Path, remaining: &[ClipboardEntry]) {
    let still_used = remaining.iter().any(|e| match &e.content {
        ClipboardContent::Image { path: p, .. } => p == path,
        ClipboardContent::Text { .. } => false,
    });
    if !still_used {
        let _ = fs::remove_file(path);
    }
}

/// Removes any cached image files (or leftover `.tmp` files) inside `cache_dir`
/// that are no longer referenced by any entry in `entries`.
pub fn sweep_orphan_images(cache_dir: &Path, entries: &[ClipboardEntry]) -> usize {
    let Ok(read_dir) = fs::read_dir(cache_dir) else {
        return 0;
    };
    let live_names: std::collections::HashSet<std::ffi::OsString> = entries
        .iter()
        .filter_map(|e| match &e.content {
            ClipboardContent::Image { path, .. } => path.file_name().map(ToOwned::to_owned),
            ClipboardContent::Text { .. } => None,
        })
        .collect();

    let mut removed = 0usize;
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_live = path
            .file_name()
            .is_some_and(|name| live_names.contains(name));
        if !is_live && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_entry(text: &str) -> ClipboardEntry {
        ClipboardEntry {
            id: fnv1a_64(1, text.as_bytes()),
            content: ClipboardContent::Text {
                text: text.to_owned(),
            },
            copied_at: 1,
        }
    }

    #[test]
    fn skips_password_manager_hint_and_prefers_image() {
        assert_eq!(
            select_mime_kind("text/plain\nx-kde-passwordManagerHint\n"),
            None
        );
        assert_eq!(
            select_mime_kind("text/plain\nimage/png\n"),
            Some(MimeChoice::Image("image/png"))
        );
        assert_eq!(
            select_mime_kind("text/html\ntext/plain;charset=utf-8\n"),
            Some(MimeChoice::Text("text/plain;charset=utf-8"))
        );
        assert_eq!(
            select_mime_kind("text/html\ntext/plain; charset=utf-8\n"),
            Some(MimeChoice::Text("text/plain"))
        );
        assert_eq!(select_mime_kind("application/octet-stream\n"), None);
    }

    #[test]
    fn deduplicates_moves_to_front_and_caps_history() {
        let mut history = Vec::new();
        assert!(insert_entry(&mut history, text_entry("one"), MAX_ENTRIES).0);
        assert!(insert_entry(&mut history, text_entry("two"), MAX_ENTRIES).0);
        // Re-inserting head is a no-op.
        assert!(!insert_entry(&mut history, text_entry("two"), MAX_ENTRIES).0);
        // Re-inserting older item moves it to front without duplicating.
        assert!(insert_entry(&mut history, text_entry("one"), MAX_ENTRIES).0);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].id, fnv1a_64(1, b"one"));

        for i in 0..(MAX_ENTRIES + 5) {
            insert_entry(
                &mut history,
                text_entry(&format!("item-{i}")),
                MAX_ENTRIES,
            );
        }
        assert_eq!(history.len(), MAX_ENTRIES);
    }

    #[test]
    fn round_trips_clipboard_history_file() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("shellie_clip_test_{nanos}.json"));

        let entries = vec![text_entry("hello")];
        save_history_to(&path, &entries).unwrap();
        assert_eq!(load_history_from(&path), entries);

        fs::write(&path, "invalid json").unwrap();
        assert!(load_history_from(&path).is_empty());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn sweeps_orphan_and_temp_clipboard_images_safely() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("shellie_clip_sweep_{nanos}"));
        fs::create_dir_all(&dir).unwrap();

        let kept = dir.join("kept.png");
        let orphan = dir.join("orphan.png");
        let leftover_tmp = dir.join("abc.tmp.png");
        fs::write(&kept, b"png").unwrap();
        fs::write(&orphan, b"old").unwrap();
        fs::write(&leftover_tmp, b"tmp").unwrap();

        let entries = vec![
            text_entry("hello"),
            ClipboardEntry {
                id: 42,
                content: ClipboardContent::Image {
                    path: kept.clone(),
                    mime: "image/png".to_owned(),
                    bytes: 3,
                },
                copied_at: 1,
            },
        ];

        let removed = sweep_orphan_images(&dir, &entries);
        assert_eq!(removed, 2);
        assert!(kept.exists());
        assert!(!orphan.exists());
        assert!(!leftover_tmp.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}

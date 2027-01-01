use std::cell::RefCell;
use std::collections::VecDeque;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk4::gdk;
use gtk4::glib;

const MAX_RAM_ENTRIES: usize = 32;
pub const MAX_THUMB_DISK_FILES: usize = 250;
pub const MAX_THUMB_DISK_BYTES: u64 = 64 * 1024 * 1024;

/// Resolves `~/.cache/shellie/thumbs` (honoring `$XDG_CACHE_HOME`).
pub fn thumbs_cache_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("shellie/thumbs");
    }
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".cache/shellie/thumbs");
    }
    std::env::temp_dir().join("shellie-thumbs")
}

/// Resolves `~/.cache/shellie/thumbs/images` for downsampled `<image>` thumbnails.
pub fn thumbs_images_dir() -> PathBuf {
    thumbs_cache_dir().join("images")
}

/// Resolves `~/.cache/shellie/thumbs/wallpaper` for cropped wallpaper thumbnails.
pub fn thumbs_wallpaper_dir() -> PathBuf {
    thumbs_cache_dir().join("wallpaper")
}

/// Safely cleans up the legacy `~/.cache/shellie/thumbnails` directory without ever erroring.
pub fn cleanup_legacy_thumbnails_dir(legacy_dir: &Path) {
    if !legacy_dir.is_dir() {
        return;
    }
    if let Ok(entries) = fs::read_dir(legacy_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            let is_legacy_thumb = p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("tmp"));
            if is_legacy_thumb {
                let _ = fs::remove_file(p);
            }
        }
    }
    // Only succeeds if the directory is now empty; preserves any unexpected user files safely.
    let _ = fs::remove_dir(legacy_dir);
}

/// Recursively evicts oldest thumbnail files by `mtime` under `root` so the cache stays
/// within both `max_files` and `max_bytes` (ignoring `*.tmp` in-flight writes).
pub fn prune_disk_cache(root: &Path, max_files: usize, max_bytes: u64) -> usize {
    let mut files: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    collect_cache_files(root, &mut files);

    let mut total_bytes: u64 = files.iter().map(|(_, _, sz)| *sz).sum();
    if files.len() <= max_files && total_bytes <= max_bytes {
        return 0;
    }

    // Sort oldest first by modification time.
    files.sort_by_key(|a| a.1);
    let mut remaining = files.len();
    let mut removed = 0usize;

    for (path, _, size) in files {
        if remaining <= max_files && total_bytes <= max_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            remaining = remaining.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(size);
            removed += 1;
        }
    }
    removed
}

fn collect_cache_files(dir: &Path, out: &mut Vec<(PathBuf, SystemTime, u64)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_cache_files(&path, out);
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let is_tmp = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("tmp"));
        if is_tmp {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        out.push((path, mtime, meta.len()));
    }
}

/// Computes the clamped target pixel dimension for auto-downsampling `<image>` sources.
/// Small UI icons (`<= 64px`, such as tray icons) are oversampled to at least `2x` / `32px`
/// so they stay razor-sharp under both `1.0x` and fractional (`1.25x`/`1.5x`) scaling.
pub fn clamped_target_px(
    req_w: i32,
    req_h: i32,
    scale_factor: i32,
    max_cache_px: i32,
) -> (i32, i32) {
    let cap = max_cache_px.clamp(64, 1024);
    let is_small_icon = req_w > 0 && req_h > 0 && req_w <= 64 && req_h <= 64;
    let scale = if is_small_icon {
        scale_factor.max(2)
    } else {
        scale_factor.max(1)
    };
    let min_dim = if is_small_icon { 32 } else { 1 };
    let tw = if req_w > 0 {
        req_w.saturating_mul(scale).clamp(min_dim, cap)
    } else {
        cap
    };
    let th = if req_h > 0 {
        req_h.saturating_mul(scale).clamp(min_dim, cap)
    } else {
        cap
    };
    (tw, th)
}

/// Deterministic FNV-1a cache key incorporating path, file size, mtime, and target dimensions.
pub fn thumb_cache_key(path: &Path, target_w: i32, target_h: i32) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x100000001b3);
    };

    feed(path.to_string_lossy().as_bytes());
    if let Ok(meta) = fs::metadata(path) {
        feed(&meta.len().to_le_bytes());
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        feed(&mtime.to_le_bytes());
    }
    feed(&target_w.to_le_bytes());
    feed(&target_h.to_le_bytes());
    hash
}

/// Bounded in-memory LRU cache holding decoded, downsampled `gdk::Texture` thumbnails.
pub struct LruTextureCache<V> {
    cap: usize,
    entries: VecDeque<(u64, V)>,
}

impl<V: Clone> LruTextureCache<V> {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            entries: VecDeque::with_capacity(cap.max(1)),
        }
    }

    pub fn get(&mut self, key: u64) -> Option<V> {
        let pos = self.entries.iter().position(|(k, _)| *k == key)?;
        let entry = self.entries.remove(pos)?;
        let val = entry.1.clone();
        self.entries.push_back(entry);
        Some(val)
    }

    pub fn insert(&mut self, key: u64, value: V) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            self.entries.remove(pos);
        }
        while self.entries.len() >= self.cap {
            self.entries.pop_front();
        }
        self.entries.push_back((key, value));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

thread_local! {
    static RAM_CACHE: RefCell<LruTextureCache<gdk::Texture>> =
        RefCell::new(LruTextureCache::new(MAX_RAM_ENTRIES));
}

struct DecodedImage {
    width: i32,
    height: i32,
    rowstride: i32,
    has_alpha: bool,
    bytes: Vec<u8>,
}

/// Parameters for [`load_downsampled_texture`].
pub struct ImageLoadRequest {
    pub path: PathBuf,
    pub req_w: i32,
    pub req_h: i32,
    pub scale_factor: i32,
    pub max_cache_px: i32,
    pub gen_guard: Arc<AtomicU64>,
    pub expected_gen: u64,
}

/// Asynchronously loads an `<image>` source into a downsampled `gdk::Texture`, honoring:
/// - `max_cache_px` hard ceiling
/// - `~/.cache/shellie/thumbs/images/<hash>.png` disk cache (with `mtime` + size eviction)
/// - bounded LRU RAM cache (32 entries)
/// - `AtomicU64` generation guard so closing a panel or changing `src` cancels stale results.
pub fn load_downsampled_texture(
    req: ImageLoadRequest,
    on_ready: impl Fn(Option<gdk::Texture>) + 'static,
) {
    let ImageLoadRequest {
        path,
        req_w,
        req_h,
        scale_factor,
        max_cache_px,
        gen_guard,
        expected_gen,
    } = req;
    let (tw, th) = clamped_target_px(req_w, req_h, scale_factor, max_cache_px);
    let key = thumb_cache_key(&path, tw, th);

    if let Some(cached) = RAM_CACHE.with(|c| c.borrow_mut().get(key)) {
        if gen_guard.load(Ordering::Acquire) == expected_gen {
            on_ready(Some(cached));
        }
        return;
    }

    let (tx, rx) = async_channel::bounded::<Option<DecodedImage>>(1);
    let gen_bg = Arc::clone(&gen_guard);
    let _ = thread::Builder::new()
        .name("img-thumb".to_owned())
        .spawn(move || {
            if gen_bg.load(Ordering::Acquire) != expected_gen {
                return;
            }
            let decoded = decode_or_read_disk_thumb(&path, key, tw, th);
            if gen_bg.load(Ordering::Acquire) == expected_gen {
                let _ = tx.send_blocking(decoded);
            }
        });

    glib::spawn_future_local(async move {
        let Ok(opt) = rx.recv().await else {
            return;
        };
        if gen_guard.load(Ordering::Acquire) != expected_gen {
            return;
        }
        let Some(img) = opt else {
            on_ready(None);
            return;
        };
        let format = if img.has_alpha {
            gdk::MemoryFormat::R8g8b8a8
        } else {
            gdk::MemoryFormat::R8g8b8
        };
        let gbytes = glib::Bytes::from_owned(img.bytes);
        let tex = gdk::MemoryTexture::new(
            img.width,
            img.height,
            format,
            &gbytes,
            img.rowstride.max(1) as usize,
        );
        let upcast: gdk::Texture = tex.into();
        RAM_CACHE.with(|c| c.borrow_mut().insert(key, upcast.clone()));
        on_ready(Some(upcast));
    });
}

fn decode_or_read_disk_thumb(
    src_path: &Path,
    key: u64,
    tw: i32,
    th: i32,
) -> Option<DecodedImage> {
    let cache_root = thumbs_cache_dir();
    let cache_dir = thumbs_images_dir();
    let filename = format!("{key:016x}.png");
    let cache_file = cache_dir.join(&filename);
    let legacy_file = cache_root.join(&filename);

    let pixbuf = if cache_file.is_file() {
        gtk4::gdk_pixbuf::Pixbuf::from_file(&cache_file).ok()
    } else if legacy_file.is_file() {
        gtk4::gdk_pixbuf::Pixbuf::from_file(&legacy_file).ok()
    } else {
        let pb = gtk4::gdk_pixbuf::Pixbuf::from_file_at_scale(src_path, tw, th, true).ok()?;
        if fs::create_dir_all(&cache_dir).is_ok() {
            let tmp = cache_dir.join(format!("{key:016x}.tmp"));
            if pb.savev(&tmp, "png", &[]).is_ok() {
                if fs::rename(&tmp, &cache_file).is_ok() {
                    let _ = prune_disk_cache(
                        &cache_root,
                        MAX_THUMB_DISK_FILES,
                        MAX_THUMB_DISK_BYTES,
                    );
                } else {
                    let _ = fs::remove_file(&tmp);
                }
            } else {
                let _ = fs::remove_file(&tmp);
            }
        }
        Some(pb)
    }?;

    let width = pixbuf.width();
    let height = pixbuf.height();
    let rowstride = pixbuf.rowstride();
    let has_alpha = pixbuf.has_alpha();
    if width <= 0 || height <= 0 {
        return None;
    }
    let bytes = pixbuf.read_pixel_bytes().to_vec();
    Some(DecodedImage {
        width,
        height,
        rowstride,
        has_alpha,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_image_dimensions_and_honors_hidpi_cap() {
        assert_eq!(clamped_target_px(48, 48, 2, 512), (96, 96));
        assert_eq!(clamped_target_px(4000, 3000, 2, 512), (512, 512));
        assert_eq!(clamped_target_px(-1, -1, 1, 512), (512, 512));
        assert_eq!(clamped_target_px(200, 100, 1, 32), (64, 64));
    }

    #[test]
    fn lru_cache_evicts_least_recently_used_entry() {
        let mut cache = LruTextureCache::new(2);
        cache.insert(1, "a");
        cache.insert(2, "b");
        assert_eq!(cache.get(1), Some("a")); // 1 becomes MRU, 2 is LRU
        cache.insert(3, "c"); // evicts 2
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(2), None);
        assert_eq!(cache.get(1), Some("a"));
        assert_eq!(cache.get(3), Some("c"));
    }

    #[test]
    fn disk_thumb_cache_prunes_oldest_across_subfolders_by_count_and_bytes() {
        use std::time::Duration;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("shellie_thumb_prune_{nanos}"));
        let wp_dir = root.join("wallpaper");
        let img_dir = root.join("images");
        fs::create_dir_all(&wp_dir).unwrap();
        fs::create_dir_all(&img_dir).unwrap();

        for i in 0..6u64 {
            let p = if i % 2 == 0 {
                wp_dir.join(format!("wp_{i}.jpg"))
            } else {
                img_dir.join(format!("im_{i}.png"))
            };
            fs::write(&p, vec![0u8; 100]).unwrap();
            let f = fs::File::options().write(true).open(&p).unwrap();
            let _ = f.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + i * 10));
        }

        // In-flight `.tmp` files must be ignored by pruning.
        let tmp = img_dir.join("pending.tmp");
        fs::write(&tmp, vec![0u8; 500]).unwrap();

        let removed = prune_disk_cache(&root, 4, 300);
        assert_eq!(removed, 3);
        assert!(!wp_dir.join("wp_0.jpg").exists());
        assert!(!img_dir.join("im_1.png").exists());
        assert!(!wp_dir.join("wp_2.jpg").exists());
        assert!(img_dir.join("im_3.png").exists());
        assert!(wp_dir.join("wp_4.jpg").exists());
        assert!(img_dir.join("im_5.png").exists());
        assert!(tmp.exists());

        // Legacy directory cleanup removes generated jpgs & empty dir safely without errors.
        let legacy = std::env::temp_dir().join(format!("shellie_legacy_thumbs_{nanos}"));
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("old.jpg"), b"old").unwrap();
        cleanup_legacy_thumbnails_dir(&legacy);
        assert!(!legacy.exists());
        // Missing dir is a safe no-op.
        cleanup_legacy_thumbnails_dir(&legacy);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn thumb_cache_key_invalidates_on_mtime_or_size_change() {
        use std::time::Duration;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("shellie_img_key_{nanos}.png"));
        let fixed_mtime = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        fs::write(&path, b"1234").unwrap();
        let f = fs::File::options().write(true).open(&path).unwrap();
        let _ = f.set_modified(fixed_mtime);
        let k_base = thumb_cache_key(&path, 64, 64);
        assert_eq!(k_base, thumb_cache_key(&path, 64, 64));

        // Same path, same size, newer mtime -> cache key must change.
        let _ = f.set_modified(fixed_mtime + Duration::from_secs(1));
        let k_mtime = thumb_cache_key(&path, 64, 64);
        assert_ne!(k_base, k_mtime);

        // Same path, same mtime, different file size -> cache key must change.
        fs::write(&path, b"12345678").unwrap();
        let f2 = fs::File::options().write(true).open(&path).unwrap();
        let _ = f2.set_modified(fixed_mtime);
        let k_size = thumb_cache_key(&path, 64, 64);
        assert_ne!(k_base, k_size);
        assert_ne!(k_mtime, k_size);

        // Different target size -> cache key must change.
        assert_ne!(k_size, thumb_cache_key(&path, 128, 128));

        let _ = fs::remove_file(&path);
    }
}

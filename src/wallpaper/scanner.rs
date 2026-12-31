use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;
use std::{env, fs, io};

const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "avif", "jxl", "bmp"];
const THUMB_SPEC: &str = "320x180";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperFolder {
    pub name: String,
    pub path: PathBuf,
    pub image_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperEntry {
    pub name: String,
    pub path: PathBuf,
}

pub fn pictures_dir() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("XDG_PICTURES_DIR").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return Some(path);
        }
    }

    let home = PathBuf::from(env::var_os("HOME")?);
    let config_home = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));

    if let Ok(content) = fs::read_to_string(config_home.join("user-dirs.dirs"))
        && let Some(path) = parse_xdg_pictures_dir(&content, &home)
        && path.is_dir()
    {
        return Some(path);
    }

    let fallback = home.join("Pictures");
    fallback.is_dir().then_some(fallback)
}

fn parse_xdg_pictures_dir(content: &str, home: &Path) -> Option<PathBuf> {
    for line in content.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("XDG_PICTURES_DIR=") else {
            continue;
        };
        let value = rest.trim().trim_matches('"');
        if value.is_empty() {
            return None;
        }
        if let Some(rel) = value.strip_prefix("$HOME/") {
            return Some(home.join(rel));
        }
        if value == "$HOME" {
            return Some(home.to_path_buf());
        }
        return Some(PathBuf::from(value));
    }
    None
}

pub fn cache_dir() -> Option<PathBuf> {
    Some(crate::engine::image_cache::thumbs_wallpaper_dir())
}

pub fn legacy_cache_dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("shellie/thumbnails"))
}

pub fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| IMAGE_EXTENSIONS.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed)))
}

pub fn scan_folders(root: &Path, exclude_folders: &[String]) -> Vec<WallpaperFolder> {
    let Ok(read_dir) = fs::read_dir(root) else {
        return Vec::new();
    };

    let mut folders = Vec::new();
    let mut root_image_count = 0usize;

    for entry in read_dir.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }

        if file_type.is_dir() || (file_type.is_symlink() && path.is_dir()) {
            if exclude_folders
                .iter()
                .any(|ex| ex.eq_ignore_ascii_case(&name))
            {
                continue;
            }
            let image_count = count_images(&path);
            folders.push(WallpaperFolder {
                name,
                path,
                image_count,
            });
        } else if (file_type.is_file() || (file_type.is_symlink() && path.is_file()))
            && is_supported_image(&path)
        {
            root_image_count += 1;
        }
    }

    folders.sort_by_key(|f| f.name.to_lowercase());

    if root_image_count > 0 {
        folders.insert(
            0,
            WallpaperFolder {
                name: root
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Pictures".to_owned()),
                path: root.to_path_buf(),
                image_count: root_image_count,
            },
        );
    }

    folders
}

fn count_images(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            let path = e.path();
            path.is_file() && is_supported_image(&path)
        })
        .count()
}

pub fn scan_images(folder: &Path) -> Vec<WallpaperEntry> {
    let Ok(read_dir) = fs::read_dir(folder) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_file() || !is_supported_image(&path) {
            continue;
        }
        let name = path
            .file_stem()
            .or_else(|| path.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        entries.push(WallpaperEntry { name, path });
    }

    entries.sort_by_key(|e| e.name.to_lowercase());
    entries
}

pub fn thumbnail_cache_path(cache_root: &Path, source: &Path) -> io::Result<PathBuf> {
    let meta = fs::metadata(source)?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0u64, |d| d.as_secs());
    let hash = fnv1a_key(source, meta.len(), modified);
    Ok(cache_root.join(format!("{hash:016x}.jpg")))
}

fn fnv1a_key(path: &Path, len: u64, modified_secs: u64) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let prime: u64 = 0x0100_0000_01b3;

    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(prime);
        }
    };

    feed(path.as_os_str().as_encoded_bytes());
    feed(&[0xff]);
    feed(&len.to_le_bytes());
    feed(&modified_secs.to_le_bytes());
    hash
}

/// Returns the cached thumbnail path if it already exists on disk without invoking `magick`.
pub fn existing_thumbnail(cache_root: &Path, source: &Path) -> Option<PathBuf> {
    let dest = thumbnail_cache_path(cache_root, source).ok()?;
    dest.is_file().then_some(dest)
}

/// Generates a cropped `320x180` JPEG thumbnail via `magick` and stores it atomically in cache.
pub fn ensure_thumbnail(cache_root: &Path, source: &Path) -> Result<PathBuf, String> {
    let dest = thumbnail_cache_path(cache_root, source)
        .map_err(|err| format!("gagal membaca metadata {}: {err}", source.display()))?;

    if dest.is_file() {
        return Ok(dest);
    }

    fs::create_dir_all(cache_root)
        .map_err(|err| format!("gagal membuat direktori cache: {err}"))?;

    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let source_arg = if matches!(ext.as_deref(), Some("gif" | "webp")) {
        format!("{}[0]", source.display())
    } else {
        source.display().to_string()
    };

    let tmp_name = format!(
        "{}.tmp.{}.jpg",
        dest.file_stem().and_then(|s| s.to_str()).unwrap_or("thumb"),
        std::process::id()
    );
    let tmp_path = cache_root.join(tmp_name);
    let resize_arg = format!("{THUMB_SPEC}^");

    let status = Command::new("magick")
        .arg(&source_arg)
        .args([
            "-auto-orient",
            "-thumbnail",
            &resize_arg,
            "-gravity",
            "center",
            "-extent",
            THUMB_SPEC,
            "-quality",
            "82",
            "-strip",
        ])
        .arg(&tmp_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|err| format!("gagal menjalankan magick: {err}"))?;

    if !status.success() {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("magick gagal memproses {}", source.display()));
    }

    fs::rename(&tmp_path, &dest).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        format!("gagal menyimpan thumbnail: {err}")
    })?;

    let _ = crate::engine::image_cache::prune_disk_cache(
        &crate::engine::image_cache::thumbs_cache_dir(),
        crate::engine::image_cache::MAX_THUMB_DISK_FILES,
        crate::engine::image_cache::MAX_THUMB_DISK_BYTES,
    );

    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("shellie_scan_test_{name}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn scans_subfolders_sorted_and_ignores_hidden_and_videos() {
        let root = make_temp_dir("folders");
        fs::create_dir_all(root.join("Zelda")).unwrap();
        fs::create_dir_all(root.join("anime")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::write(root.join("Zelda/link.PNG"), b"fake").unwrap();
        fs::write(root.join("Zelda/clip.mp4"), b"fake").unwrap();
        fs::write(root.join("anime/a.webp"), b"fake").unwrap();
        fs::write(root.join("anime/b.jpg"), b"fake").unwrap();
        fs::write(root.join("note.txt"), b"hello").unwrap();

        let folders = scan_folders(&root, &[]);
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0].name, "anime");
        assert_eq!(folders[0].image_count, 2);
        assert_eq!(folders[1].name, "Zelda");
        assert_eq!(folders[1].image_count, 1);

        let filtered = scan_folders(&root, &["zelda".to_owned()]);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "anime");

        let zelda_images = scan_images(&root.join("Zelda"));
        assert_eq!(zelda_images.len(), 1);
        assert_eq!(zelda_images[0].name, "link");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn includes_root_folder_only_when_it_contains_images() {
        let root = make_temp_dir("root_imgs");
        fs::create_dir_all(root.join("Wallpapers")).unwrap();
        fs::write(root.join("hero.jpg"), b"fake").unwrap();

        let folders = scan_folders(&root, &[]);
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0].path, root);
        assert_eq!(folders[0].image_count, 1);
        assert_eq!(folders[1].name, "Wallpapers");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_xdg_pictures_dir() {
        let home = Path::new("/home/rakkun");
        let content = r#"
# comment
XDG_DESKTOP_DIR="$HOME/Desktop"
XDG_PICTURES_DIR="$HOME/Gambar"
"#;
        assert_eq!(
            parse_xdg_pictures_dir(content, home),
            Some(PathBuf::from("/home/rakkun/Gambar"))
        );
    }

    #[test]
    fn thumbnail_key_changes_with_size_or_mtime() {
        let p = Path::new("/tmp/a.png");
        let k1 = fnv1a_key(p, 100, 1000);
        let k2 = fnv1a_key(p, 101, 1000);
        let k3 = fnv1a_key(p, 100, 1001);
        assert_ne!(k1, k2);
        assert_ne!(k1, k3);
        assert_eq!(k1, fnv1a_key(p, 100, 1000));
    }
}

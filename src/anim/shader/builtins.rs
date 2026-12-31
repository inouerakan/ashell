use std::cell::RefCell;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use gtk4::gio::{self, FileMonitorEvent, prelude::*};

thread_local! {
    /// Active preset's `shaders/` directory checked ahead of global user shader folders.
    static ACTIVE_PRESET_SHADER_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Sets (or clears) the active preset's `shaders/` directory on the UI thread.
pub fn set_preset_shader_dir(dir: Option<PathBuf>) {
    ACTIVE_PRESET_SHADER_DIR.with(|slot| {
        *slot.borrow_mut() = dir;
    });
}

pub fn active_preset_shader_dir() -> Option<PathBuf> {
    ACTIVE_PRESET_SHADER_DIR.with(|slot| slot.borrow().clone())
}

pub const GENIE_UP_GLSL: &str = r#"// genie-up.glsl — Panel melengkung terhisap ke arah titik asal di bar atas
// Uniform otomatis: u_texture, u_progress, u_size, u_time, u_direction, u_origin

vec4 transition_color(vec2 uv) {
    // Saat tutup (u_direction == -1), progress dibalik agar menyusut ke atas
    float p = (u_direction >= 0) ? clamp(u_progress, 0.0, 1.0) : clamp(1.0 - u_progress, 0.0, 1.0);
    // Ease out cubic halus
    float t = 1.0 - pow(1.0 - p, 3.0);

    // Geser vertikal dari tepi atas
    float y_shift = mix(-0.18, 0.0, t);
    float y = (uv.y - y_shift) / max(t, 0.001);

    // Efek corong (pinch horizontal makin kuat di bagian bawah saat hampir tertutup)
    float pinch = mix(0.28 + 0.55 * (1.0 - uv.y), 1.0, t);
    float anchor_x = clamp(u_origin.x, 0.05, 0.95);
    float x = (uv.x - anchor_x) / max(pinch, 0.001) + anchor_x;

    if (x < 0.0 || x > 1.0 || y < 0.0 || y > 1.0) {
        return vec4(0.0);
    }

    vec4 col = texture(u_texture, vec2(x, y));
    float alpha = smoothstep(0.0, 0.35, t);
    return col * alpha;
}
"#;

pub const PIXEL_DISSOLVE_GLSL: &str = r#"// pixel-dissolve.glsl — Transisi pixelate ringan + dissolve noise organik
// Uniform otomatis: u_texture, u_progress, u_size, u_time, u_direction, u_origin

float hash21(vec2 p) {
    p = fract(p * vec2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}

vec4 transition_color(vec2 uv) {
    float p = (u_direction >= 0) ? clamp(u_progress, 0.0, 1.0) : clamp(1.0 - u_progress, 0.0, 1.0);

    // Ukuran blok piksel mengecil dari 14px ke 1px seiring panel muncul
    float block_px = mix(14.0, 1.0, smoothstep(0.0, 0.85, p));
    vec2 grid = max(u_size / block_px, vec2(1.0));
    vec2 cell = floor(uv * grid);
    vec2 sample_uv = (cell + 0.5) / grid;

    // Mask dissolve berdasarkan hash + arah vertikal halus
    float rnd = hash21(cell) * 0.72 + (1.0 - uv.y) * 0.28;
    float mask = smoothstep(rnd - 0.12, rnd + 0.08, p * 1.15);

    vec4 col = texture(u_texture, sample_uv);
    return col * mask;
}
"#;

pub const CRT_COLLAPSE_GLSL: &str = r#"// crt-collapse.glsl — Efek layar CRT menyusut vertikal lalu horizontal
// Uniform otomatis: u_texture, u_progress, u_size, u_time, u_direction, u_origin

vec4 transition_color(vec2 uv) {
    float p = (u_direction >= 0) ? clamp(u_progress, 0.0, 1.0) : clamp(1.0 - u_progress, 0.0, 1.0);

    // Tahap 1 (0.0..0.45): melebar horizontal dulu; Tahap 2 (0.45..1.0): membuka vertikal
    float sx = smoothstep(0.0, 0.45, p);
    float sy = smoothstep(0.35, 1.0, p);

    vec2 centered = uv - 0.5;
    vec2 warped = vec2(
        centered.x / max(sx, 0.002),
        centered.y / max(sy, 0.008)
    ) + 0.5;

    if (warped.x < 0.0 || warped.x > 1.0 || warped.y < 0.0 || warped.y > 1.0) {
        return vec4(0.0);
    }

    vec4 col = texture(u_texture, warped);
    // Sedikit kilau lembut saat garis tipis terbentuk
    float flash = (1.0 - sy) * sx * 0.35;
    col.rgb += vec3(flash) * col.a;
    return col * smoothstep(0.0, 0.15, p);
}
"#;

pub const SOFT_WIPE_GLSL: &str = r#"// soft-wipe.glsl — Sapuan diagonal lembut dengan feather halus & paralaks ringan
// Uniform otomatis: u_texture, u_progress, u_size, u_time, u_direction, u_origin

vec4 transition_color(vec2 uv) {
    float p = (u_direction >= 0) ? clamp(u_progress, 0.0, 1.0) : clamp(1.0 - u_progress, 0.0, 1.0);
    float t = 1.0 - pow(1.0 - p, 3.0);

    // Geser paralaks halus searah origin
    vec2 dir = vec2(0.0, (u_origin.y > 0.5) ? 0.06 : -0.06);
    vec2 sample_uv = uv - dir * (1.0 - t);

    if (sample_uv.x < 0.0 || sample_uv.x > 1.0 || sample_uv.y < 0.0 || sample_uv.y > 1.0) {
        return vec4(0.0);
    }

    // Sapuan diagonal dengan tepi feather 0.22
    float diag = uv.y * 0.72 + (1.0 - abs(uv.x - u_origin.x)) * 0.28;
    float edge = mix(-0.25, 1.25, t);
    float mask = 1.0 - smoothstep(edge - 0.22, edge, diag);

    vec4 col = texture(u_texture, sample_uv);
    return col * mask;
}
"#;

pub const SILK_BLOOM_GLSL: &str = include_str!("../../../docs/v0.6/template/shaders/silk-bloom.glsl");

pub const POP_BURST_GLSL: &str = include_str!("../../../docs/v0.6/template/shaders/pop-burst.glsl");

/// Returns an embedded built-in shader snippet by filename (with or without `.glsl`).
pub fn get_builtin(name: &str) -> Option<&'static str> {
    let key = normalize_shader_filename(name)?;
    match key.as_str() {
        "genie-up.glsl" => Some(GENIE_UP_GLSL),
        "pixel-dissolve.glsl" => Some(PIXEL_DISSOLVE_GLSL),
        "crt-collapse.glsl" => Some(CRT_COLLAPSE_GLSL),
        "soft-wipe.glsl" => Some(SOFT_WIPE_GLSL),
        "silk-bloom.glsl" => Some(SILK_BLOOM_GLSL),
        "pop-burst.glsl" => Some(POP_BURST_GLSL),
        _ => None,
    }
}

pub fn normalize_shader_filename(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\')
    {
        return None;
    }
    if trimmed.ends_with(".glsl") {
        Some(trimmed.to_owned())
    } else {
        Some(format!("{trimmed}.glsl"))
    }
}

/// Resolves a shader source in order:
/// 1. Active preset's `shaders/<name>` (if a custom preset is active)
/// 2. `$XDG_CONFIG_HOME/shellie/shaders/<name>`
/// 3. `~/.config/shellie/shaders/<name>`
/// 4. `./shaders/<name>`
/// 5. Embedded built-in (`builtins.rs`)
pub fn resolve_shader_source(name: &str) -> Result<(String, String), String> {
    let preset_dir = active_preset_shader_dir();
    let xdg_config = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let home = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let cwd = env::current_dir().ok();

    if let Some(ref pdir) = preset_dir
        && let Some(filename) = normalize_shader_filename(name)
    {
        let cand = pdir.join(&filename);
        if cand.is_file() {
            let src = fs::read_to_string(&cand)
                .map_err(|err| format!("gagal membaca shader {}: {err}", cand.display()))?;
            return Ok((src, cand.display().to_string()));
        }
    }

    resolve_shader_source_from(name, xdg_config.as_deref(), home.as_deref(), cwd.as_deref())
}

pub fn resolve_shader_source_from(
    name: &str,
    xdg_config: Option<&Path>,
    home: Option<&Path>,
    cwd: Option<&Path>,
) -> Result<(String, String), String> {
    let filename = normalize_shader_filename(name)
        .ok_or_else(|| format!("nama shader tidak valid: '{name}'"))?;

    let mut candidates = Vec::with_capacity(3);
    if let Some(dir) = xdg_config {
        candidates.push(dir.join("shellie/shaders").join(&filename));
    }
    if let Some(dir) = home {
        candidates.push(dir.join(".config/shellie/shaders").join(&filename));
    }
    if let Some(dir) = cwd {
        candidates.push(dir.join("shaders").join(&filename));
    }

    for path in candidates {
        if path.is_file() {
            let src = fs::read_to_string(&path)
                .map_err(|err| format!("gagal membaca shader {}: {err}", path.display()))?;
            return Ok((src, path.display().to_string()));
        }
    }

    if let Some(builtin) = get_builtin(&filename) {
        return Ok((builtin.to_owned(), format!("builtin:{filename}")));
    }

    Err(format!(
        "shader '{filename}' tidak ditemukan di ~/.config/shellie/shaders/, ./shaders/, maupun bawaan"
    ))
}

/// Watches existing shader directories via `gio::FileMonitor` (`inotify`, zero polling)
/// so user edits to `.glsl` files take effect immediately on the next panel transition.
pub fn watch_shader_dirs(on_change: impl Fn() + 'static) -> Vec<gio::FileMonitor> {
    let mut dirs = Vec::new();
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg).join("shellie/shaders"));
    }
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(home).join(".config/shellie/shaders");
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    if let Ok(cwd) = env::current_dir() {
        let p = cwd.join("shaders");
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }

    let cb = std::rc::Rc::new(on_change);
    let mut monitors = Vec::new();
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        let file = gio::File::for_path(&dir);
        let Ok(monitor) =
            file.monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        else {
            continue;
        };
        let cb_clone = std::rc::Rc::clone(&cb);
        let dir_label = dir.display().to_string();
        monitor.connect_changed(move |_, f, _, event| {
            let is_glsl = f
                .basename()
                .and_then(|b| b.extension().map(|e| e == "glsl"))
                .unwrap_or(false);
            if is_glsl
                && matches!(
                    event,
                    FileMonitorEvent::Changed
                        | FileMonitorEvent::ChangesDoneHint
                        | FileMonitorEvent::Created
                        | FileMonitorEvent::MovedIn
                        | FileMonitorEvent::Renamed
                )
            {
                eprintln!("shellie: shader hot-reload terdeteksi di {dir_label}");
                cb_clone();
            }
        });
        monitors.push(monitor);
    }
    monitors
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn resolves_builtin_shaders_and_rejects_path_traversal() {
        assert!(get_builtin("genie-up.glsl").is_some());
        assert!(get_builtin("genie-up").is_some());
        assert!(get_builtin("pixel-dissolve.glsl").is_some());
        assert!(get_builtin("crt-collapse.glsl").is_some());
        assert!(get_builtin("soft-wipe.glsl").is_some());
        assert!(get_builtin("silk-bloom.glsl").is_some());
        assert!(get_builtin("pop-burst.glsl").is_some());
        assert!(get_builtin("../etc/passwd").is_none());
        assert!(get_builtin("nonexistent.glsl").is_none());
    }

    #[test]
    fn resolves_shader_priority_xdg_then_home_then_cwd_then_builtin() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("shellie_shader_test_{nanos}"));
        let xdg = root.join("xdg");
        let home = root.join("home");
        let cwd = root.join("cwd");

        // Fallback to builtin
        let (_, origin) =
            resolve_shader_source_from("genie-up.glsl", Some(&xdg), Some(&home), Some(&cwd))
                .unwrap();
        assert_eq!(origin, "builtin:genie-up.glsl");

        // CWD overrides builtin
        let cwd_file = cwd.join("shaders/genie-up.glsl");
        fs::create_dir_all(cwd_file.parent().unwrap()).unwrap();
        fs::write(&cwd_file, "// cwd").unwrap();
        let (src, _) =
            resolve_shader_source_from("genie-up", Some(&xdg), Some(&home), Some(&cwd)).unwrap();
        assert_eq!(src, "// cwd");

        // Home overrides CWD
        let home_file = home.join(".config/shellie/shaders/genie-up.glsl");
        fs::create_dir_all(home_file.parent().unwrap()).unwrap();
        fs::write(&home_file, "// home").unwrap();
        let (src, _) =
            resolve_shader_source_from("genie-up.glsl", Some(&xdg), Some(&home), Some(&cwd))
                .unwrap();
        assert_eq!(src, "// home");

        // XDG overrides Home
        let xdg_file = xdg.join("shellie/shaders/genie-up.glsl");
        fs::create_dir_all(xdg_file.parent().unwrap()).unwrap();
        fs::write(&xdg_file, "// xdg").unwrap();
        let (src, _) =
            resolve_shader_source_from("genie-up.glsl", Some(&xdg), Some(&home), Some(&cwd))
                .unwrap();
        assert_eq!(src, "// xdg");

        let _ = fs::remove_dir_all(&root);
    }
}

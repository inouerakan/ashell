pub mod builtin;
pub mod lint;
pub mod trust;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::anim::AnimationsConfig;
use crate::anim::shader::gl_runner::wrap_fragment_shader;
use crate::config::{Config, PresetMode};
use crate::engine::loader::{
    LoadedBundle, default_declarative_dirs, load_bundle_from_dirs, load_bundle_from_paths,
};
use crate::engine::template::parse_file;

pub use builtin::{BUILTIN_PRESET_NAME, scaffold_preset};

/// Metadata manifest stored in `presets/<name>/preset.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PresetManifest {
    pub name: String,
    pub display_name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub min_shellie_version: String,
    pub mode: PresetMode,
    pub replaces: Vec<String>,
    pub entry_widgets: Vec<String>,
    pub style: String,
    pub animations: String,
}

impl Default for PresetManifest {
    fn default() -> Self {
        builtin::builtin_manifest()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresetOrigin {
    BuiltIn,
    UserDir(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetInfo {
    pub manifest: PresetManifest,
    pub origin: PresetOrigin,
    pub is_active: bool,
}

/// Complete, pre-validated preset snapshot ready for atomic swap onto the live UI.
#[derive(Debug, Clone)]
pub struct LoadedPreset {
    pub manifest: PresetManifest,
    #[allow(dead_code)]
    pub root_dir: Option<PathBuf>,
    pub style_css: Option<String>,
    pub animations: Option<AnimationsConfig>,
    pub shader_dir: Option<PathBuf>,
    pub watch_dirs: Vec<PathBuf>,
    pub bundle: LoadedBundle,
}

/// Resolves `~/.config/shellie/presets` (honoring `$XDG_CONFIG_HOME`).
pub fn presets_root_dir() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("shellie/presets");
    }
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".config/shellie/presets");
    }
    PathBuf::from("./presets")
}

/// State file persisting the last selected preset (`~/.local/state/shellie/preset.txt`)
/// so `shellie preset use <nama>` remembers the choice without rewriting the user's `config.json`.
pub fn preset_state_path() -> PathBuf {
    if let Some(xdg) = env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("shellie/preset.txt");
    }
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".local/state/shellie/preset.txt");
    }
    PathBuf::from("/tmp/shellie-preset.txt")
}

pub fn load_saved_preset_name() -> Option<String> {
    let raw = fs::read_to_string(preset_state_path()).ok()?;
    validate_preset_name(raw.trim()).ok()
}

pub fn save_preset_name(name: &str) -> Result<(), String> {
    let valid = validate_preset_name(name)?;
    let path = preset_state_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("gagal membuat direktori state {}: {err}", parent.display()))?;
    }
    fs::write(&path, format!("{valid}\n"))
        .map_err(|err| format!("gagal menyimpan state preset {}: {err}", path.display()))
}

/// Determines the active preset name: explicit `config.json` `preset` takes precedence,
/// then persisted state from `shellie preset use`, then built-in `pastel-bento`.
pub fn resolve_active_preset_name(cfg: &Config) -> String {
    if let Some(ref explicit) = cfg.preset.name
        && let Ok(valid) = validate_preset_name(explicit)
    {
        return valid;
    }
    load_saved_preset_name().unwrap_or_else(|| BUILTIN_PRESET_NAME.to_owned())
}

/// Parses a relaxed semver string (`"0.4.0"`, `"v0.4.1"`, `"1.2"`, `"1.2.3-rc.1"`)
/// into `(major, minor, patch)`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

/// Checks whether `current_ver` satisfies `min_ver`. Empty `min_ver` passes cleanly.
pub fn check_min_version(min_ver: &str, current_ver: &str) -> Result<(), String> {
    let trimmed = min_ver.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let min = parse_semver(trimmed)
        .ok_or_else(|| format!("min_shellie_version tidak valid: '{trimmed}'"))?;
    let cur = parse_semver(current_ver)
        .ok_or_else(|| format!("versi shellie saat ini tidak valid: '{current_ver}'"))?;
    if cur < min {
        Err(format!(
            "preset membutuhkan shellie >= {}.{}.{} (versi saat ini {}.{}.{})",
            min.0, min.1, min.2, cur.0, cur.1, cur.2
        ))
    } else {
        Ok(())
    }
}

/// Extracts a default preset directory name from a git URL (stripping trailing `/` and `.git`).
pub fn derive_preset_name_from_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim().trim_end_matches('/');
    let last = trimmed
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("")
        .strip_suffix(".git")
        .or_else(|| trimmed.rsplit(['/', ':']).next())
        .unwrap_or("");
    validate_preset_name(last)
}

#[derive(Debug, Clone)]
pub struct InstalledPresetSummary {
    pub name: String,
    pub path: PathBuf,
    pub hash: String,
    pub audit_entries: Vec<trust::CommandAuditEntry>,
}

/// Clones a community preset repository (`--depth 1`) into a temp directory, validates
/// `preset.json`, `min_shellie_version`, XML, CSS, and GLSL, and installs it cleanly into
/// `~/.config/shellie/presets/<name>`.
pub fn install_preset_from_git(
    url: &str,
    custom_name: Option<&str>,
) -> Result<InstalledPresetSummary, Vec<String>> {
    let trimmed_url = url.trim();
    if trimmed_url.is_empty() || trimmed_url.starts_with('-') {
        return Err(vec!["URL git tidak valid".to_owned()]);
    }
    let name = match custom_name {
        Some(n) => validate_preset_name(n).map_err(|e| vec![e])?,
        None => derive_preset_name_from_url(trimmed_url).map_err(|e| vec![e])?,
    };
    if name == BUILTIN_PRESET_NAME {
        return Err(vec![format!(
            "tidak dapat menimpa preset built-in '{BUILTIN_PRESET_NAME}'"
        )]);
    }

    let root = presets_root_dir();
    let target = root.join(&name);
    if target.exists() {
        return Err(vec![format!(
            "preset '{name}' sudah ada di {} (hapus dulu dengan `shellie preset remove {name}`)",
            target.display()
        )]);
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp_dir = env::temp_dir().join(format!("shellie_preset_install_{name}_{nanos}"));

    let output = Command::new("git")
        .args(["clone", "--depth", "1", "--", trimmed_url])
        .arg(&tmp_dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| vec![format!("gagal menjalankan git clone: {err}")])?;

    if !output.status.success() {
        let _ = fs::remove_dir_all(&tmp_dir);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(vec![format!("git clone gagal: {}", stderr.trim())]);
    }

    let virtual_root = env::temp_dir().join(format!("shellie_preset_stage_{nanos}"));
    let staged_dir = virtual_root.join(&name);
    if let Err(err) = fs::create_dir_all(&virtual_root) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(vec![format!("gagal membuat direktori staging: {err}")]);
    }
    if let Err(err) = move_dir(&tmp_dir, &staged_dir) {
        let _ = fs::remove_dir_all(&tmp_dir);
        let _ = fs::remove_dir_all(&virtual_root);
        return Err(vec![format!("gagal memindahkan staging preset: {err}")]);
    }

    let loaded = match load_preset_from(&name, &virtual_root, &[], &[]) {
        Ok(l) => l,
        Err(errs) => {
            let _ = fs::remove_dir_all(&virtual_root);
            return Err(errs);
        }
    };

    let audit_entries = trust::audit_preset_commands(&loaded.bundle);
    let hash = trust::compute_preset_hash(Some(&staged_dir), &loaded.bundle);

    if let Err(err) = fs::create_dir_all(&root) {
        let _ = fs::remove_dir_all(&virtual_root);
        return Err(vec![format!(
            "gagal membuat direktori preset {}: {err}",
            root.display()
        )]);
    }
    let _ = fs::remove_dir_all(staged_dir.join(".git"));
    if let Err(err) = move_dir(&staged_dir, &target) {
        let _ = fs::remove_dir_all(&virtual_root);
        return Err(vec![format!(
            "gagal memasang preset ke {}: {err}",
            target.display()
        )]);
    }
    let _ = fs::remove_dir_all(&virtual_root);

    Ok(InstalledPresetSummary {
        name,
        path: target,
        hash,
        audit_entries,
    })
}

/// Removes a user preset directory, clears its trust entry, and falls back to `pastel-bento`
/// if it was the persisted active preset. Returns `Ok(true)` when fallback occurred.
pub fn remove_preset(name: &str) -> Result<bool, String> {
    let valid = validate_preset_name(name)?;
    if valid == BUILTIN_PRESET_NAME {
        return Err(format!(
            "preset built-in '{BUILTIN_PRESET_NAME}' tidak dapat dihapus"
        ));
    }
    let target = presets_root_dir().join(&valid);
    if !target.is_dir() {
        return Err(format!(
            "preset '{valid}' tidak ditemukan di {}",
            target.display()
        ));
    }
    fs::remove_dir_all(&target)
        .map_err(|err| format!("gagal menghapus {}: {err}", target.display()))?;
    let _ = trust::revoke_preset_trust(&valid);
    let was_active = load_saved_preset_name().as_deref() == Some(valid.as_str());
    if was_active {
        let _ = save_preset_name(BUILTIN_PRESET_NAME);
    }
    Ok(was_active)
}

fn move_dir(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_dir_recursive(src, dst)?;
    fs::remove_dir_all(src)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), std::io::Error> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

pub fn validate_preset_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("nama preset tidak boleh kosong".to_owned());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "nama preset tidak valid '{trimmed}' (hanya huruf, angka, '-', '_')"
        ));
    }
    Ok(trimmed.to_owned())
}

pub fn list_presets(active_name: &str) -> Vec<PresetInfo> {
    list_presets_in(&presets_root_dir(), active_name)
}

pub fn list_presets_in(presets_root: &Path, active_name: &str) -> Vec<PresetInfo> {
    let mut results = Vec::new();
    let mut seen_builtin = false;

    if presets_root.is_dir()
        && let Ok(entries) = fs::read_dir(presets_root)
    {
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();

        for dir in dirs {
            let Some(dir_name) = dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if validate_preset_name(dir_name).is_err() {
                continue;
            }
            let manifest = read_manifest_or_default(&dir, dir_name);
            if dir_name == BUILTIN_PRESET_NAME {
                seen_builtin = true;
            }
            results.push(PresetInfo {
                is_active: dir_name == active_name,
                manifest,
                origin: PresetOrigin::UserDir(dir),
            });
        }
    }

    if !seen_builtin {
        results.insert(
            0,
            PresetInfo {
                manifest: builtin::builtin_manifest(),
                origin: PresetOrigin::BuiltIn,
                is_active: active_name == BUILTIN_PRESET_NAME,
            },
        );
    }

    results
}

fn read_manifest_or_default(dir: &Path, dir_name: &str) -> PresetManifest {
    let path = dir.join("preset.json");
    if let Ok(raw) = fs::read_to_string(&path)
        && let Ok(mut manifest) = serde_json::from_str::<PresetManifest>(&raw)
    {
        if manifest.name.trim().is_empty() {
            manifest.name = dir_name.to_owned();
        }
        return manifest;
    }
    PresetManifest {
        name: dir_name.to_owned(),
        display_name: dir_name.to_owned(),
        ..PresetManifest::default()
    }
}

/// Loads & validates a preset atomically in memory (including manifest, `animations.json`,
/// `style.css`, `shaders/*.glsl`, preset `components/` & `widgets/`, plus user personal widgets).
pub fn load_preset(name: &str) -> Result<LoadedPreset, Vec<String>> {
    load_preset_with_options(name, true)
}

pub fn load_preset_with_options(
    name: &str,
    load_user_widgets: bool,
) -> Result<LoadedPreset, Vec<String>> {
    if load_user_widgets {
        let (user_comp_dirs, user_widget_dirs) = default_declarative_dirs();
        load_preset_from(name, &presets_root_dir(), &user_comp_dirs, &user_widget_dirs)
    } else {
        load_preset_from(name, &presets_root_dir(), &[], &[])
    }
}

pub fn load_preset_from(
    name: &str,
    presets_root: &Path,
    user_comp_dirs: &[PathBuf],
    user_widget_dirs: &[PathBuf],
) -> Result<LoadedPreset, Vec<String>> {
    let valid_name = validate_preset_name(name).map_err(|e| vec![e])?;
    let preset_dir = presets_root.join(&valid_name);

    // Embedded fallback for default `pastel-bento` when no user directory overrides it.
    if !preset_dir.is_dir() {
        if valid_name == BUILTIN_PRESET_NAME {
            let bundle = load_bundle_from_dirs(user_comp_dirs, user_widget_dirs)
                .map_err(|errs| errs.into_iter().map(|e| e.to_string()).collect::<Vec<_>>())?;
            return Ok(LoadedPreset {
                manifest: builtin::builtin_manifest(),
                root_dir: None,
                style_css: None,
                animations: None,
                shader_dir: None,
                watch_dirs: Vec::new(),
                bundle,
            });
        }
        return Err(vec![format!(
            "preset '{valid_name}' tidak ditemukan di {}",
            preset_dir.display()
        )]);
    }

    let mut errors = Vec::new();

    // 1. Validate `preset.json` (if present).
    let manifest_path = preset_dir.join("preset.json");
    let manifest = if manifest_path.is_file() {
        match fs::read_to_string(&manifest_path) {
            Ok(raw) => match serde_json::from_str::<PresetManifest>(&raw) {
                Ok(mut m) => {
                    if m.name.trim().is_empty() {
                        m.name = valid_name.clone();
                    }
                    m
                }
                Err(err) => {
                    errors.push(format!("{}: JSON tidak valid: {err}", manifest_path.display()));
                    PresetManifest {
                        name: valid_name.clone(),
                        ..PresetManifest::default()
                    }
                }
            },
            Err(err) => {
                errors.push(format!("gagal membaca {}: {err}", manifest_path.display()));
                PresetManifest::default()
            }
        }
    } else {
        PresetManifest {
            name: valid_name.clone(),
            display_name: valid_name.clone(),
            ..PresetManifest::default()
        }
    };

    if let Err(ver_err) = check_min_version(&manifest.min_shellie_version, env!("CARGO_PKG_VERSION"))
    {
        errors.push(format!("{}: {ver_err}", manifest_path.display()));
    }

    // 2. Validate `animations.json` (if present).
    let anim_rel = if manifest.animations.trim().is_empty() {
        "animations.json"
    } else {
        manifest.animations.as_str()
    };
    let anim_path = preset_dir.join(anim_rel);
    let animations = if anim_path.is_file() {
        match fs::read_to_string(&anim_path) {
            Ok(raw) => match serde_json::from_str::<AnimationsConfig>(&raw) {
                Ok(cfg) => Some(cfg.sanitize()),
                Err(err) => {
                    errors.push(format!("{}: animations.json tidak valid: {err}", anim_path.display()));
                    None
                }
            },
            Err(err) => {
                errors.push(format!("gagal membaca {}: {err}", anim_path.display()));
                None
            }
        }
    } else {
        None
    };

    // 3. Validate `style.css` (if present).
    let style_rel = if manifest.style.trim().is_empty() {
        "style.css"
    } else {
        manifest.style.as_str()
    };
    let style_path = preset_dir.join(style_rel);
        let style_css = if style_path.is_file() {
            let bundle = crate::ui::css::resolve_css_imports(&style_path);
            let lint = lint::lint_css_bundle(&bundle);
            errors.extend(bundle.errors);
            errors.extend(lint.errors);
            Some(bundle.css)
        } else {
            None
        };

    // 4. Validate preset `shaders/*.glsl`.
    let shaders_dir = preset_dir.join("shaders");
    let shader_dir = if shaders_dir.is_dir() {
        for glsl in collect_files_with_ext(&shaders_dir, "glsl") {
            if let Err(err) = validate_glsl_file(&glsl) {
                errors.push(err);
            }
        }
        Some(shaders_dir)
    } else {
        None
    };

    // 5. Collect preset components + user components and preset entry_widgets + user widgets.
    let mut comp_dirs = Vec::new();
    let preset_comp = preset_dir.join("components");
    if preset_comp.is_dir() {
        comp_dirs.push(preset_comp.clone());
    }
    for d in user_comp_dirs {
        if !comp_dirs.contains(d) {
            comp_dirs.push(d.clone());
        }
    }

    let mut widget_paths = Vec::new();
    if !manifest.entry_widgets.is_empty() {
        for rel in &manifest.entry_widgets {
            let p = preset_dir.join(rel);
            if p.is_file() {
                widget_paths.push(p);
            } else {
                errors.push(format!(
                    "{}: entry_widgets '{}' tidak ditemukan",
                    manifest_path.display(),
                    rel
                ));
            }
        }
    } else {
        let preset_widgets = preset_dir.join("widgets");
        if preset_widgets.is_dir() {
            widget_paths.extend(collect_files_with_ext(&preset_widgets, "xml"));
        }
    }
    for udir in user_widget_dirs {
        for f in collect_files_with_ext(udir, "xml") {
            if !widget_paths.contains(&f) {
                widget_paths.push(f);
            }
        }
    }

    let bundle = match load_bundle_from_paths(&comp_dirs, &widget_paths) {
        Ok(b) => b,
        Err(xml_errs) => {
            for e in xml_errs {
                errors.push(e.to_string());
            }
            LoadedBundle::default()
        }
    };

    if !errors.is_empty() {
        return Err(errors);
    }

    let mut watch_dirs = vec![preset_dir.clone()];
    for sub in ["components", "widgets", "shaders"] {
        let p = preset_dir.join(sub);
        if p.is_dir() {
            watch_dirs.push(p);
        }
    }

    Ok(LoadedPreset {
        manifest,
        root_dir: Some(preset_dir),
        style_css,
        animations,
        shader_dir,
        watch_dirs,
        bundle,
    })
}

/// Summary produced by `shellie validate [path]`.
#[derive(Debug, Clone, Default)]
pub struct ValidationReport {
    pub checked_files: usize,
    pub components: usize,
    pub widgets: usize,
    pub shaders: usize,
    pub sources: usize,
    pub namespaces: Vec<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

/// Checks a validated [`LoadedBundle`] for performance and security lint rules
/// (`PERF001..PERF005` and `SEC001`) defined in `SAFETY_FUSES.md`.
pub fn audit_bundle_perf_warnings(bundle: &LoadedBundle, max_image_cache_px: i32) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut exec_source_count = 0usize;

    for src in &bundle.sources {
        if let crate::engine::template::SourceKind::Exec {
            interval_ms,
            allow_high_freq,
            ..
        } = &src.kind
        {
            exec_source_count += 1;
            if *allow_high_freq {
                warnings.push(format!(
                    "[PERF002] {}: <source name=\"{}\"> memakai allow-high-freq=\"true\" (ditandai Trust Gate)",
                    src.pos, src.name
                ));
            }
            if *interval_ms < 5000 {
                warnings.push(format!(
                    "[PERF001] {}: <source name=\"{}\"> interval={}ms terlalu rapat; sarankan >= 5s atau exec-stream",
                    src.pos, src.name, interval_ms
                ));
            }
        }
    }

    if exec_source_count > 16 {
        warnings.push(format!(
            "[PERF005] ditemukan {exec_source_count} <source exec=...> aktif (mendekati batas source_max_active)"
        ));
    }

    for node in &bundle.expanded_nodes {
        audit_node_perf(node, max_image_cache_px, &mut warnings);
    }

    warnings
}

fn audit_node_perf(
    node: &crate::engine::template::TemplateNode,
    max_image_cache_px: i32,
    out: &mut Vec<String>,
) {
    use crate::engine::template::TemplateNode;
    match node {
        TemplateNode::For {
            key_expr,
            children,
            pos,
            ..
        } => {
            if key_expr.is_none() {
                out.push(format!(
                    "[PERF004] {pos}: <for> tanpa key= berisiko rebuild ulang seluruh baris saat data berubah"
                ));
            }
            for ch in children {
                audit_node_perf(ch, max_image_cache_px, out);
            }
        }
        TemplateNode::List { children, .. } | TemplateNode::If { children, .. } => {
            for ch in children {
                audit_node_perf(ch, max_image_cache_px, out);
            }
        }
        TemplateNode::Element(el) => {
            if el.tag == "image"
                && el.static_attr("width").is_none()
                && el.static_attr("height").is_none()
            {
                out.push(format!(
                    "[PERF003] {}: <image> tanpa width/height akan di-downsample otomatis maksimal {max_image_cache_px}px",
                    el.pos
                ));
            }
            if el.tag == "entry"
                && matches!(el.static_attr("password"), Some("true" | "1" | "yes"))
            {
                let safe_submit = el.events.iter().any(|(ev, expr)| {
                    ev == "submit" && expr.referenced_keys().iter().any(|k| k == "$value")
                });
                if !safe_submit {
                    out.push(format!(
                        "[SEC001] {}: <entry password=\"true\"> pastikan on:submit meneruskan $value langsung ke aksi Rust",
                        el.pos
                    ));
                }
            }
            for ch in &el.children {
                audit_node_perf(ch, max_image_cache_px, out);
            }
        }
        TemplateNode::Source(_)
        | TemplateNode::Slot { .. }
        | TemplateNode::State { .. }
        | TemplateNode::Bind { .. } => {}
    }
}

/// Detects large constant `for` loops in GLSL shaders (`PERF006`) that can drop FPS on iGPUs.
pub fn audit_glsl_perf_warnings(label: &str, src: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut for_count = 0usize;
    let mut large_bound = false;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        if trimmed.contains("for") && trimmed.contains('(') && trimmed.contains(';') {
            for_count += 1;
            if let Some(bound) = extract_for_loop_bound(trimmed)
                && bound >= 16
            {
                large_bound = true;
            }
        }
    }
    if large_bound || for_count >= 2 {
        warnings.push(format!(
            "[PERF006] {label}: terdeteksi loop konstan besar/bersarang di shader; berisiko drop FPS di iGPU"
        ));
    }
    warnings
}

fn extract_for_loop_bound(line: &str) -> Option<i64> {
    let (_, after_cmp) = line.split_once('<')?;
    let trimmed = after_cmp.trim_start_matches('=').trim();
    let digits: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<i64>().ok()
}

/// Validates a preset directory, arbitrary directory, single file (`.xml`, `.json`, `.css`,
/// `.glsl`), or the active user configuration when `path` is `None`.
pub fn validate_target(path: Option<&Path>) -> ValidationReport {
    match path {
        None => {
            let cfg = Config::load();
            let active = resolve_active_preset_name(&cfg);
            let mut report = ValidationReport::default();
            if let Some(cfg_path) = crate::config::resolve_config_path()
                && let Ok(raw) = fs::read_to_string(&cfg_path)
                && let Ok(cfg_rep) = Config::parse_with_warnings(&raw)
            {
                report.warnings.extend(cfg_rep.warnings);
            }
            match load_preset(&active) {
                Ok(loaded) => {
                    report.components = loaded.bundle.component_count;
                    report.widgets = loaded.bundle.widget_files.len();
                    report.sources = loaded.bundle.sources.len();
                    report.checked_files = report.widgets + report.components;
                    let mut ns: Vec<String> =
                        loaded.bundle.service_plan.namespaces.iter().cloned().collect();
                    ns.sort();
                    report.namespaces = ns;
                    report
                        .warnings
                        .extend(audit_bundle_perf_warnings(&loaded.bundle, cfg.image_max_cache_px));
                    if let Some(ref sdir) = loaded.shader_dir {
                        let glsls = collect_files_with_ext(sdir, "glsl");
                        report.shaders = glsls.len();
                        report.checked_files += glsls.len();
                        for g in glsls {
                            if let Ok(src) = fs::read_to_string(&g) {
                                report
                                    .warnings
                                    .extend(audit_glsl_perf_warnings(&g.display().to_string(), &src));
                            }
                        }
                    }
                    // Run CSS001–CSS003 on active style.css (including @import colors.css).
                    if let Some(ref root_dir) = loaded.root_dir {
                        let style_path = root_dir.join(if loaded.manifest.style.trim().is_empty() {
                            "style.css"
                        } else {
                            loaded.manifest.style.as_str()
                        });
                        if style_path.is_file() {
                            let css_bundle = crate::ui::css::resolve_css_imports(&style_path);
                            let css_lint = lint::lint_css_bundle(&css_bundle);
                            report.warnings.extend(css_lint.warnings);
                            report.errors.extend(css_lint.errors);
                        }
                        // Run XML001 + inline style CSS001 on raw XML files (pre-expansion).
                        collect_xml_lint_warnings(root_dir, &mut report);
                    }
                }
                Err(errs) => {
                    report.errors.extend(errs);
                }
            }
            report
        }
        Some(target) if target.is_file() => validate_single_file(target),
        Some(target) if target.is_dir() => validate_directory(target),
        Some(missing) => ValidationReport {
            errors: vec![format!("path tidak ditemukan: {}", missing.display())],
            ..ValidationReport::default()
        },
    }
}

fn validate_single_file(path: &Path) -> ValidationReport {
    let mut report = ValidationReport {
        checked_files: 1,
        ..ValidationReport::default()
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let label = path.display().to_string();

    match ext.as_str() {
        "xml" => match fs::read_to_string(path) {
            Ok(src) => match parse_file(&label, &src) {
                Ok(pf) => {
                    report.components = pf.components.len();
                    report.widgets = usize::from(!pf.nodes.is_empty());
                    report.warnings.extend(pf.warnings);
                    let mut reg = crate::engine::template::ComponentRegistry::new();
                    for comp in &pf.components {
                        reg.register(comp.clone());
                    }
                    let reg_opt = (!reg.is_empty()).then_some(&reg);
                    report.warnings.extend(
                        crate::engine::template::audit_xml_unknown_attrs(&pf.nodes, reg_opt),
                    );
                    for comp in &pf.components {
                        report.warnings.extend(
                            crate::engine::template::audit_xml_unknown_attrs(&comp.body, reg_opt),
                        );
                    }
                    let mut sources = Vec::new();
                    for n in &pf.nodes {
                        if let crate::engine::template::TemplateNode::Source(s) = n {
                            sources.push(s.clone());
                        }
                    }
                    let bundle = LoadedBundle {
                        expanded_nodes: pf.nodes,
                        sources,
                        ..LoadedBundle::default()
                    };
                    report.warnings.extend(audit_bundle_perf_warnings(&bundle, 512));
                }
                Err(err) => report.errors.push(err.to_string()),
            },
            Err(err) => report.errors.push(format!("gagal membaca {label}: {err}")),
        },
        "json" => match fs::read_to_string(path) {
            Ok(raw) => {
                let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let res: Result<(), String> = match fname {
                    "preset.json" => serde_json::from_str::<PresetManifest>(&raw)
                        .map(|_| ())
                        .map_err(|e| format!("{label}: {e}")),
                    "animations.json" => serde_json::from_str::<AnimationsConfig>(&raw)
                        .map(|_| ())
                        .map_err(|e| format!("{label}: {e}")),
                    "config.json" | "config.example.json" => Config::parse_with_warnings(&raw)
                        .map(|rep| {
                            report.warnings.extend(rep.warnings);
                        })
                        .map_err(|e| format!("{label}: {e}")),
                    _ => serde_json::from_str::<serde_json::Value>(&raw)
                        .map(|_| ())
                        .map_err(|e| format!("{label}: {e}")),
                };
                if let Err(err) = res {
                    report.errors.push(err);
                }
            }
            Err(err) => report.errors.push(format!("gagal membaca {label}: {err}")),
        },
        "css" => {
            let bundle = crate::ui::css::resolve_css_imports(path);
            let css_lint = lint::lint_css_bundle(&bundle);
            report.errors.extend(bundle.errors);
            report.errors.extend(css_lint.errors);
            report.warnings.extend(css_lint.warnings);
        }
        "glsl" => {
            report.shaders = 1;
            if let Err(err) = validate_glsl_file(path) {
                report.errors.push(err);
            } else if let Ok(src) = fs::read_to_string(path) {
                report.warnings.extend(audit_glsl_perf_warnings(&label, &src));
            }
        }
        _ => {
            report.errors.push(format!(
                "{label}: ekstensi tidak didukung untuk validasi (gunakan .xml, .json, .css, .glsl)"
            ));
        }
    }

    report
}

fn validate_directory(dir: &Path) -> ValidationReport {
    // If the directory looks like a preset (contains preset.json, animations.json, style.css,
    // or components/widgets), validate it as a full preset bundle.
    if let (Some(parent), Some(name)) = (dir.parent(), dir.file_name().and_then(|n| n.to_str()))
        && (dir.join("preset.json").is_file()
            || dir.join("animations.json").is_file()
            || dir.join("widgets").is_dir())
        && validate_preset_name(name).is_ok()
    {
        let mut report = ValidationReport::default();
        match load_preset_from(name, parent, &[], &[]) {
            Ok(loaded) => {
                report.components = loaded.bundle.component_count;
                report.widgets = loaded.bundle.widget_files.len();
                report.sources = loaded.bundle.sources.len();
                let glsls = loaded
                    .shader_dir
                    .as_deref()
                    .map_or(0, |d| collect_files_with_ext(d, "glsl").len());
                report.shaders = glsls;
                report.checked_files = report.components + report.widgets + report.shaders;
                let mut ns: Vec<String> =
                    loaded.bundle.service_plan.namespaces.into_iter().collect();
                ns.sort();
                report.namespaces = ns;
                let style_path = dir.join(if loaded.manifest.style.trim().is_empty() {
                    "style.css"
                } else {
                    loaded.manifest.style.as_str()
                });
                if style_path.is_file() {
                    let css_bundle = crate::ui::css::resolve_css_imports(&style_path);
                    let css_lint = lint::lint_css_bundle(&css_bundle);
                    report.warnings.extend(css_lint.warnings);
                    report.errors.extend(css_lint.errors);
                }
                collect_xml_lint_warnings(dir, &mut report);
            }
            Err(errs) => report.errors = errs,
        }
        return report;
    }

    let mut report = ValidationReport::default();
    for ext in ["xml", "json", "css", "glsl"] {
        for f in collect_files_with_ext(dir, ext) {
            let sub = validate_single_file(&f);
            report.checked_files += sub.checked_files;
            report.components += sub.components;
            report.widgets += sub.widgets;
            report.shaders += sub.shaders;
            report.warnings.extend(sub.warnings);
            report.errors.extend(sub.errors);
        }
    }
    report
}

fn collect_xml_lint_warnings(root_dir: &Path, report: &mut ValidationReport) {
    let mut reg = crate::engine::template::ComponentRegistry::new();
    let mut parsed_files = Vec::new();
    for sub in ["components", "widgets"] {
        let dir = root_dir.join(sub);
        for xml in collect_files_with_ext(&dir, "xml") {
            let label = xml.display().to_string();
            if let Ok(src) = fs::read_to_string(&xml)
                && let Ok(pf) = parse_file(&label, &src)
            {
                for comp in &pf.components {
                    reg.register(comp.clone());
                }
                parsed_files.push(pf);
            }
        }
    }
    let reg_opt = (!reg.is_empty()).then_some(&reg);
    for pf in &parsed_files {
        report.warnings.extend(pf.warnings.iter().cloned());
        for comp in &pf.components {
            report
                .warnings
                .extend(crate::engine::template::audit_xml_unknown_attrs(
                    &comp.body, reg_opt,
                ));
        }
        report
            .warnings
            .extend(crate::engine::template::audit_xml_unknown_attrs(
                &pf.nodes, reg_opt,
            ));
    }
}

/// Validates CSS brace/comment/quote balance offline without requiring a Wayland display.
pub fn validate_css_syntax(path: &Path, css: &str) -> Result<(), String> {
    let mut depth = 0i32;
    let mut in_comment = false;
    let mut in_string: Option<char> = None;
    let mut line = 1usize;
    let mut chars = css.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\n' {
            line += 1;
        }
        if in_comment {
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                in_comment = false;
            }
            continue;
        }
        if let Some(q) = in_string {
            if ch == '\\' {
                chars.next();
            } else if ch == q {
                in_string = None;
            }
            continue;
        }
        match ch {
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                in_comment = true;
            }
            '"' | '\'' => in_string = Some(ch),
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth < 0 {
                    return Err(format!(
                        "{}:{line}: tanda '}}' berlebih tanpa '{{' pembuka",
                        path.display()
                    ));
                }
            }
            _ => {}
        }
    }

    if in_comment {
        return Err(format!(
            "{}:{line}: komentar CSS '/*' tidak ditutup",
            path.display()
        ));
    }
    if in_string.is_some() {
        return Err(format!(
            "{}:{line}: string literal CSS tidak ditutup",
            path.display()
        ));
    }
    if depth != 0 {
        return Err(format!(
            "{}:{line}: kurung kurawal CSS '{{' tidak seimbang (sisa {depth})",
            path.display()
        ));
    }
    Ok(())
}

/// Validates a `.glsl` transition snippet (`transition_color(vec2 uv)` signature + wrapper +
/// real Mesa surfaceless EGL GLES 3.0 compilation check when available on the host).
pub fn validate_glsl_file(path: &Path) -> Result<(), String> {
    let src = fs::read_to_string(path)
        .map_err(|err| format!("gagal membaca shader {}: {err}", path.display()))?;
    let label = path.display().to_string();
    validate_glsl_source(&label, &src)
}

pub fn validate_glsl_source(label: &str, src: &str) -> Result<(), String> {
    if !src.contains("transition_color") {
        return Err(format!(
            "{label}:1: shader wajib mendefinisikan fungsi `vec4 transition_color(vec2 uv)`"
        ));
    }
    let _ = wrap_fragment_shader(src, true);
    let _ = wrap_fragment_shader(src, false);

    // If Mesa surfaceless EGL is available, perform real GPU/driver GLSL compilation validation!
    if let Some(compile_res) = crate::anim::shader::gl_runner::try_compile_headless_gles3(src, label)
    {
        compile_res?;
    }
    Ok(())
}

fn collect_files_with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        })
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::state_bus::{StateBus, SubscriptionGroup};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("shellie_preset_test_{tag}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn scaffolds_lists_validates_and_loads_preset_atomically() {
        let root = temp_root("scaffold");
        let preset_dir = root.join("cyber-pastel");

        scaffold_preset(&preset_dir, "cyber-pastel").expect("scaffold preset");

        let list = list_presets_in(&root, "cyber-pastel");
        assert_eq!(list.len(), 2); // builtin pastel-bento + cyber-pastel
        assert!(list.iter().any(|p| p.manifest.name == "pastel-bento"));
        assert!(list.iter().any(|p| p.manifest.name == "cyber-pastel" && p.is_active));

        let loaded = load_preset_from("cyber-pastel", &root, &[], &[]).expect("load valid preset");
        assert_eq!(loaded.manifest.name, "cyber-pastel");
        assert!(loaded.style_css.is_some());
        assert!(loaded.animations.is_some());
        assert_eq!(loaded.bundle.component_count, 2);
        assert_eq!(loaded.bundle.widget_files.len(), 1);
        assert!(loaded.bundle.service_plan.services.media);

        let report = validate_target(Some(&preset_dir));
        assert!(report.errors.is_empty(), "unexpected errors: {:?}", report.errors);
        assert_eq!(report.shaders, 4);

        // Corrupting animations.json or CSS or GLSL must fail validation cleanly.
        fs::write(preset_dir.join("animations.json"), "{ invalid json").unwrap();
        let err = load_preset_from("cyber-pastel", &root, &[], &[]).unwrap_err();
        assert!(err.iter().any(|e| e.contains("animations.json")));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_broken_css_and_broken_glsl_with_line_numbers() {
        let css_err = validate_css_syntax(Path::new("bad.css"), ".bar {\n  color: red;\n").unwrap_err();
        assert!(css_err.contains("bad.css:"));

        let glsl_err = validate_glsl_source(
            "bad.glsl",
            "vec4 transition_color(vec2 uv) {\n  return broken_ident;\n}\n",
        )
        .unwrap_err();
        assert!(glsl_err.contains("bad.glsl"));
    }

    fn read_rss_kb() -> Option<usize> {
        let statm = fs::read_to_string("/proc/self/statm").ok()?;
        let rss_pages: usize = statm.split_whitespace().nth(1)?.parse().ok()?;
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as usize;
        Some((rss_pages * page_size) / 1024)
    }

    #[test]
    fn ten_consecutive_preset_reloads_leak_zero_subscriptions_and_gl_objects() {
        let root = temp_root("reload10x");
        let preset_a = root.join("preset-a");
        let preset_b = root.join("preset-b");
        scaffold_preset(&preset_a, "preset-a").unwrap();
        scaffold_preset(&preset_b, "preset-b").unwrap();

        let bus = StateBus::new();

        // Warmup 1 cycle before recording baseline RSS.
        let warm = load_preset_from("preset-a", &root, &[], &[]).unwrap();
        let mut g0 = SubscriptionGroup::new(bus.clone());
        g0.extend(bus.subscribe_many(warm.bundle.service_plan.signal_keys, || {}));
        let mut active_group = Some(g0);
        let rss_before_kb = read_rss_kb().unwrap_or(0);

        for i in 0..10 {
            let name = if i % 2 == 0 { "preset-a" } else { "preset-b" };
            let loaded = load_preset_from(name, &root, &[], &[]).unwrap();

            // Simulate atomic swap of StateBus subscriptions for the preset's referenced signals.
            let mut next_group = SubscriptionGroup::new(bus.clone());
            let keys: Vec<String> = loaded.bundle.service_plan.signal_keys.into_iter().collect();
            let expected_count = keys.len();
            next_group.extend(bus.subscribe_many(keys, || {}));
            let _prev = active_group.replace(next_group);
            drop(_prev);
            assert_eq!(bus.subscriber_count(), expected_count);
        }

        // Drop final preset group -> subscriber count must return strictly to 0.
        drop(active_group);
        assert_eq!(bus.subscriber_count(), 0);
        {
            let _gl_guard = crate::anim::shader::gl_runner::lock_headless_egl();
            assert_eq!(crate::anim::shader::gl_runner::active_gl_counts(), (0, 0));
        }

        let rss_after_kb = read_rss_kb().unwrap_or(0);
        let delta_kb = rss_after_kb.saturating_sub(rss_before_kb);
        println!(
            "10x preset reload audit: rss_before={} KB, rss_after={} KB, delta=+{} KB, subs={}, gl={:?}",
            rss_before_kb,
            rss_after_kb,
            delta_kb,
            bus.subscriber_count(),
            crate::anim::shader::gl_runner::active_gl_counts()
        );
        assert!(
            delta_kb < 10_240,
            "RSS grew unexpectedly after 10x preset reloads: +{delta_kb} KB"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn config_preset_mode_override_takes_precedence_over_manifest_mode() {
        let cfg_without_mode = Config::from_json_str(r#"{"preset": "vertical"}"#).unwrap();
        assert_eq!(
            cfg_without_mode.preset.effective_mode(PresetMode::Override),
            PresetMode::Override
        );

        let cfg_explicit_extend =
            Config::from_json_str(r#"{"preset": {"name": "vertical", "mode": "extend"}}"#)
                .unwrap();
        assert_eq!(
            cfg_explicit_extend
                .preset
                .effective_mode(PresetMode::Override),
            PresetMode::Extend
        );
    }

    #[test]
    fn checks_semver_min_shellie_version_and_url_derivation() {
        assert_eq!(parse_semver("0.4.0"), Some((0, 4, 0)));
        assert_eq!(parse_semver("v1.2.3-beta"), Some((1, 2, 3)));
        assert_eq!(parse_semver("1.5"), Some((1, 5, 0)));
        assert_eq!(parse_semver("bad"), None);

        assert!(check_min_version("0.4.0", "0.4.0").is_ok());
        assert!(check_min_version("0.3.9", "0.4.0").is_ok());
        assert!(check_min_version("0.5.0", "0.4.0").is_err());
        assert!(check_min_version("", "0.4.0").is_ok());

        assert_eq!(
            derive_preset_name_from_url("https://github.com/user/my-bar.git").unwrap(),
            "my-bar"
        );
        assert_eq!(
            derive_preset_name_from_url("git@github.com:user/bento_v2").unwrap(),
            "bento_v2"
        );
    }

    #[test]
    fn rejects_preset_requiring_newer_shellie_version() {
        let root = temp_root("semver_reject");
        let pdir = root.join("future-preset");
        fs::create_dir_all(&pdir).unwrap();
        fs::write(
            pdir.join("preset.json"),
            r#"{"name":"future-preset","min_shellie_version":"99.0.0"}"#,
        )
        .unwrap();
        let errs = load_preset_from("future-preset", &root, &[], &[]).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("99.0.0")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn perf_and_sec_validator_emits_expected_codes() {
        let xml = r#"
<source name="fast" exec="echo 1" interval="500ms" allow-high-freq="true" />
<window name="test">
  <image src="/tmp/a.png" />
  <for each="x in items"><label text="{{ x }}" /></for>
  <entry password="true" on:submit="wifi.connect('net')" />
</window>
"#;
        let pf = parse_file("lint.xml", xml).unwrap();
        let mut sources = Vec::new();
        for n in &pf.nodes {
            if let crate::engine::template::TemplateNode::Source(s) = n {
                sources.push(s.clone());
            }
        }
        let bundle = LoadedBundle {
            expanded_nodes: pf.nodes,
            sources,
            ..LoadedBundle::default()
        };
        let warns = audit_bundle_perf_warnings(&bundle, 512);
        assert!(warns.iter().any(|w| w.contains("PERF001")), "{warns:?}");
        assert!(warns.iter().any(|w| w.contains("PERF002")), "{warns:?}");
        assert!(warns.iter().any(|w| w.contains("PERF003")), "{warns:?}");
        assert!(warns.iter().any(|w| w.contains("PERF004")), "{warns:?}");
        assert!(warns.iter().any(|w| w.contains("SEC001")), "{warns:?}");

        let glsl_warns = audit_glsl_perf_warnings(
            "heavy.glsl",
            "vec4 transition_color(vec2 uv) { for (int i = 0; i < 64; i++) {} return vec4(1.0); }",
        );
        assert!(glsl_warns.iter().any(|w| w.contains("PERF006")));
    }
}

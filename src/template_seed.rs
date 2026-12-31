use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const EMBEDDED_TEMPLATE_VERSION: &str = "v0.6";

/// Describes a single embedded Cold Start template file shipped inside the binary.
#[derive(Debug, Clone, Copy)]
pub struct TemplateFile {
    pub rel_path: &'static str,
    pub content: &'static str,
    /// When `true`, bulk `shellie template reset` (without explicit file arg) will NEVER
    /// overwrite this file so user/dynamic color palettes stay safe.
    pub protected_on_bulk_reset: bool,
}

pub const TEMPLATE_FILES: &[TemplateFile] = &[
    TemplateFile {
        rel_path: "config.json",
        content: include_str!("../docs/v0.6/template/config.json"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "shellie.xsd",
        content: include_str!("../docs/v0.6/schema/shellie.xsd"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "colors.css",
        content: include_str!("../docs/v0.6/template/colors.css"),
        protected_on_bulk_reset: true,
    },
    TemplateFile {
        rel_path: "style.css",
        content: include_str!("../docs/v0.6/template/style.css"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "shaders/silk-bloom.glsl",
        content: include_str!("../docs/v0.6/template/shaders/silk-bloom.glsl"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "shaders/pop-burst.glsl",
        content: include_str!("../docs/v0.6/template/shaders/pop-burst.glsl"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "components/BentoCard.xml",
        content: include_str!("../docs/v0.6/template/components/BentoCard.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "components/PanelHeader.xml",
        content: include_str!("../docs/v0.6/template/components/PanelHeader.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/bar.xml",
        content: include_str!("../docs/v0.6/template/widgets/bar.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/bluetooth.xml",
        content: include_str!("../docs/v0.6/template/widgets/bluetooth.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/clipboard.xml",
        content: include_str!("../docs/v0.6/template/widgets/clipboard.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/control-center.xml",
        content: include_str!("../docs/v0.6/template/widgets/control-center.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/launcher.xml",
        content: include_str!("../docs/v0.6/template/widgets/launcher.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/notifications.xml",
        content: include_str!("../docs/v0.6/template/widgets/notifications.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/osd.xml",
        content: include_str!("../docs/v0.6/template/widgets/osd.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/screenshot.xml",
        content: include_str!("../docs/v0.6/template/widgets/screenshot.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/session.xml",
        content: include_str!("../docs/v0.6/template/widgets/session.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/toast.xml",
        content: include_str!("../docs/v0.6/template/widgets/toast.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/wallpaper.xml",
        content: include_str!("../docs/v0.6/template/widgets/wallpaper.xml"),
        protected_on_bulk_reset: false,
    },
    TemplateFile {
        rel_path: "widgets/wifi.xml",
        content: include_str!("../docs/v0.6/template/widgets/wifi.xml"),
        protected_on_bulk_reset: false,
    },
];

/// Extracts `vX.Y` from a header comment (`<!-- shellie-template: v0.6 -->` or
/// `/* shellie-template: v0.6 */`) in the first 5 lines of a template file.
pub fn parse_template_version(content: &str) -> Option<String> {
    for line in content.lines().take(5) {
        let trimmed = line.trim();
        let inner = if let Some(s) = trimmed
            .strip_prefix("<!--")
            .and_then(|s| s.strip_suffix("-->"))
        {
            s.trim()
        } else if let Some(s) = trimmed
            .strip_prefix("/*")
            .and_then(|s| s.strip_suffix("*/"))
        {
            s.trim()
        } else {
            continue;
        };
        if let Some(ver) = inner.strip_prefix("shellie-template:") {
            let v = ver.trim();
            if !v.is_empty() {
                return Some(v.to_owned());
            }
        }
    }
    None
}

/// Seeds `~/.config/shellie/` with the embedded Soft Pastel Bento Cold Start template
/// when `widgets/` does not exist or contains no `.xml` files yet.
/// Existing files (such as a customized `colors.css` or `config.json`) are never overwritten.
pub fn seed_if_needed(config_root: &Path) -> Result<Vec<PathBuf>, String> {
    let widgets_dir = config_root.join("widgets");
    let has_widget_xml = widgets_dir.is_dir()
        && fs::read_dir(&widgets_dir).is_ok_and(|rd| {
            rd.flatten().any(|e| {
                let p = e.path();
                p.is_file()
                    && p.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("xml"))
            })
        });

    if has_widget_xml {
        return Ok(Vec::new());
    }

    for sub in ["components", "widgets", "shaders"] {
        let dir = config_root.join(sub);
        fs::create_dir_all(&dir)
            .map_err(|err| format!("gagal membuat direktori {}: {err}", dir.display()))?;
    }

    let mut written = Vec::new();
    for tpl in TEMPLATE_FILES {
        let dest = config_root.join(tpl.rel_path);
        if dest.exists() {
            continue;
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("gagal membuat direktori {}: {err}", parent.display()))?;
        }
        fs::write(&dest, tpl.content)
            .map_err(|err| format!("gagal menulis template {}: {err}", dest.display()))?;
        written.push(dest);
    }

    Ok(written)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateStatus {
    Same,
    Modified,
    Missing,
    Outdated {
        local_version: Option<String>,
        embedded_version: String,
    },
}

impl fmt::Display for TemplateStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Same => write!(f, "same"),
            Self::Modified => write!(f, "modified"),
            Self::Missing => write!(f, "missing"),
            Self::Outdated {
                local_version,
                embedded_version,
            } => write!(
                f,
                "outdated ({} -> {embedded_version})",
                local_version.as_deref().unwrap_or("unversioned")
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TemplateDiffEntry {
    pub rel_path: &'static str,
    pub status: TemplateStatus,
    pub unified_diff: Option<String>,
}

fn normalize_rel_path(raw: &str) -> Result<String, String> {
    let normalized = raw.trim().replace('\\', "/");
    let stripped = normalized.strip_prefix("./").unwrap_or(&normalized);
    if stripped.is_empty()
        || stripped.starts_with('/')
        || stripped.split('/').any(|seg| seg == ".." || seg.is_empty())
    {
        return Err(format!("path template tidak valid: '{raw}'"));
    }
    Ok(stripped.to_owned())
}

/// Compares local files in `config_root` against embedded templates, optionally restricted to
/// a single relative path (e.g. `"widgets/bar.xml"` or `"colors.css"`).
pub fn template_diff(
    config_root: &Path,
    target: Option<&str>,
) -> Result<Vec<TemplateDiffEntry>, String> {
    let selected: Vec<&TemplateFile> = match target {
        Some(raw) => {
            let norm = normalize_rel_path(raw)?;
            let tpl = TEMPLATE_FILES
                .iter()
                .find(|t| t.rel_path == norm)
                .ok_or_else(|| format!("file template tidak dikenal: '{norm}'"))?;
            vec![tpl]
        }
        None => TEMPLATE_FILES.iter().collect(),
    };

    let mut out = Vec::with_capacity(selected.len());
    for tpl in selected {
        let local_path = config_root.join(tpl.rel_path);
        let embedded_ver = parse_template_version(tpl.content)
            .unwrap_or_else(|| EMBEDDED_TEMPLATE_VERSION.to_owned());

        if !local_path.is_file() {
            out.push(TemplateDiffEntry {
                rel_path: tpl.rel_path,
                status: TemplateStatus::Missing,
                unified_diff: None,
            });
            continue;
        }

        let local_content = fs::read_to_string(&local_path)
            .map_err(|err| format!("gagal membaca {}: {err}", local_path.display()))?;

        if local_content == tpl.content {
            out.push(TemplateDiffEntry {
                rel_path: tpl.rel_path,
                status: TemplateStatus::Same,
                unified_diff: None,
            });
            continue;
        }

        let local_ver = parse_template_version(&local_content);
        let is_versioned = tpl.rel_path.ends_with(".xml") || tpl.rel_path.ends_with(".css");
        let status = if is_versioned && local_ver.as_deref() != Some(embedded_ver.as_str()) {
            TemplateStatus::Outdated {
                local_version: local_ver,
                embedded_version: embedded_ver,
            }
        } else {
            TemplateStatus::Modified
        };

        let diff = build_unified_diff(
            &format!("embedded/{}", tpl.rel_path),
            &format!("local/{}", tpl.rel_path),
            tpl.content,
            &local_content,
        );

        out.push(TemplateDiffEntry {
            rel_path: tpl.rel_path,
            status,
            unified_diff: Some(diff),
        });
    }

    Ok(out)
}

#[derive(Debug, Clone, Default)]
pub struct TemplateResetReport {
    pub reset_files: Vec<PathBuf>,
    pub backups: Vec<PathBuf>,
    pub skipped_protected: Vec<&'static str>,
}

/// Resets one or all template files back to the embedded version, always creating a `.bak`
/// backup before overwriting an existing file.
///
/// **Safety guarantee:** when `target` is `None` (bulk reset), `colors.css` is NEVER overwritten.
/// Pass `Some("colors.css")` explicitly to reset color tokens.
pub fn template_reset(
    config_root: &Path,
    target: Option<&str>,
) -> Result<TemplateResetReport, String> {
    let mut report = TemplateResetReport::default();

    let selected: Vec<&TemplateFile> = match target {
        Some(raw) => {
            let norm = normalize_rel_path(raw)?;
            let tpl = TEMPLATE_FILES
                .iter()
                .find(|t| t.rel_path == norm)
                .ok_or_else(|| format!("file template tidak dikenal: '{norm}'"))?;
            vec![tpl]
        }
        None => TEMPLATE_FILES.iter().collect(),
    };

    let explicit = target.is_some();
    for tpl in selected {
        if !explicit && tpl.protected_on_bulk_reset {
            report.skipped_protected.push(tpl.rel_path);
            continue;
        }

        let dest = config_root.join(tpl.rel_path);
        if dest.is_file() {
            let backup_path = unique_backup_path(&dest);
            fs::copy(&dest, &backup_path).map_err(|err| {
                format!(
                    "gagal membuat backup {} -> {}: {err}",
                    dest.display(),
                    backup_path.display()
                )
            })?;
            report.backups.push(backup_path);
        }

        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("gagal membuat direktori {}: {err}", parent.display()))?;
        }
        fs::write(&dest, tpl.content)
            .map_err(|err| format!("gagal menulis {}: {err}", dest.display()))?;
        report.reset_files.push(dest);
    }

    Ok(report)
}

fn unique_backup_path(orig: &Path) -> PathBuf {
    let file_name = orig
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let plain = orig.with_file_name(format!("{file_name}.bak"));
    if !plain.exists() {
        return plain;
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    orig.with_file_name(format!("{file_name}.{ts}.bak"))
}

/// Minimal pure-Rust unified diff generator (zero external `diff` process dependency).
fn build_unified_diff(old_label: &str, new_label: &str, old: &str, new: &str) -> String {
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();

    let mut out = String::new();
    out.push_str(&format!("--- {old_label}\n"));
    out.push_str(&format!("+++ {new_label}\n"));

    let mut i = 0usize;
    let mut j = 0usize;
    let max_ctx = 2usize;

    while i < old_lines.len() || j < new_lines.len() {
        if i < old_lines.len() && j < new_lines.len() && old_lines[i] == new_lines[j] {
            i += 1;
            j += 1;
            continue;
        }

        let start_i = i.saturating_sub(max_ctx);
        let start_j = j.saturating_sub(max_ctx);
        let mut end_i = i;
        let mut end_j = j;

        // Advance greedily until we hit a matching anchor window of 3 equal lines or EOF.
        let mut run = 0usize;
        while end_i < old_lines.len() || end_j < new_lines.len() {
            if end_i < old_lines.len()
                && end_j < new_lines.len()
                && old_lines[end_i] == new_lines[end_j]
            {
                run += 1;
                end_i += 1;
                end_j += 1;
                if run > max_ctx * 2 {
                    end_i = end_i.saturating_sub(max_ctx);
                    end_j = end_j.saturating_sub(max_ctx);
                    break;
                }
            } else {
                run = 0;
                if let Some(next_j) = (end_j..new_lines.len().min(end_j + 8))
                    .find(|&k| end_i < old_lines.len() && old_lines[end_i] == new_lines[k])
                {
                    end_j = next_j;
                } else if let Some(next_i) = (end_i..old_lines.len().min(end_i + 8))
                    .find(|&k| end_j < new_lines.len() && old_lines[k] == new_lines[end_j])
                {
                    end_i = next_i;
                } else {
                    if end_i < old_lines.len() {
                        end_i += 1;
                    }
                    if end_j < new_lines.len() {
                        end_j += 1;
                    }
                }
            }
        }

        let count_i = end_i.saturating_sub(start_i);
        let count_j = end_j.saturating_sub(start_j);
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            start_i + 1,
            count_i,
            start_j + 1,
            count_j
        ));

        let mut ci = start_i;
        let mut cj = start_j;
        while ci < end_i || cj < end_j {
            if ci < end_i && cj < end_j && old_lines[ci] == new_lines[cj] {
                out.push(' ');
                out.push_str(old_lines[ci]);
                out.push('\n');
                ci += 1;
                cj += 1;
            } else if ci < end_i
                && (cj >= end_j
                    || !new_lines[cj..end_j].contains(&old_lines[ci])
                    || old_lines[ci..end_i].contains(&new_lines[cj]))
            {
                out.push('-');
                out.push_str(old_lines[ci]);
                out.push('\n');
                ci += 1;
            } else if cj < end_j {
                out.push('+');
                out.push_str(new_lines[cj]);
                out.push('\n');
                cj += 1;
            }
        }

        i = end_i;
        j = end_j;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("shellie_tpl_test_{tag}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_xml_and_css_template_version_headers() {
        assert_eq!(
            parse_template_version("<!-- shellie-template: v0.6 -->\n<window />"),
            Some("v0.6".to_owned())
        );
        assert_eq!(
            parse_template_version("/* shellie-template: v0.6 */\n@define-color a #fff;"),
            Some("v0.6".to_owned())
        );
        assert_eq!(parse_template_version("<window />"), None);
    }

    #[test]
    fn cold_start_seeds_missing_widgets_and_preserves_existing_colors() {
        let root = temp_dir("seed");
        fs::write(root.join("colors.css"), "/* custom user colors */\n").unwrap();

        let seeded = seed_if_needed(&root).unwrap();
        assert!(!seeded.is_empty());
        assert!(root.join("widgets/bar.xml").is_file());
        assert!(root.join("components/BentoCard.xml").is_file());
        assert!(root.join("config.json").is_file());
        assert!(root.join("style.css").is_file());
        assert!(root.join("shaders").is_dir());
        // Existing colors.css must remain untouched.
        assert_eq!(
            fs::read_to_string(root.join("colors.css")).unwrap(),
            "/* custom user colors */\n"
        );

        // Second call when widgets/ is non-empty is a no-op.
        let second = seed_if_needed(&root).unwrap();
        assert!(second.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn template_diff_detects_same_modified_missing_and_outdated() {
        let root = temp_dir("diff");
        seed_if_needed(&root).unwrap();

        let bar_path = root.join("widgets/bar.xml");
        let bar_orig = fs::read_to_string(&bar_path).unwrap();
        fs::write(&bar_path, bar_orig.replace("Wallpaper Picker", "Wallpapers")).unwrap();

        let osd_path = root.join("widgets/osd.xml");
        let osd_orig = fs::read_to_string(&osd_path).unwrap();
        fs::write(&osd_path, osd_orig.replace("v0.6", "v0.5")).unwrap();

        fs::remove_file(root.join("widgets/toast.xml")).unwrap();

        let entries = template_diff(&root, None).unwrap();
        let find = |p: &str| entries.iter().find(|e| e.rel_path == p).unwrap();
        assert_eq!(find("widgets/wifi.xml").status, TemplateStatus::Same);
        assert_eq!(find("widgets/bar.xml").status, TemplateStatus::Modified);
        assert!(find("widgets/bar.xml").unified_diff.as_ref().unwrap().contains("-"));
        assert!(matches!(
            find("widgets/osd.xml").status,
            TemplateStatus::Outdated { .. }
        ));
        assert_eq!(find("widgets/toast.xml").status, TemplateStatus::Missing);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bulk_reset_protects_colors_css_and_explicit_reset_backs_up() {
        let root = temp_dir("reset");
        seed_if_needed(&root).unwrap();

        let custom_colors = "/* user palette */\n@define-color bg_surface #111111;\n";
        fs::write(root.join("colors.css"), custom_colors).unwrap();
        fs::write(root.join("widgets/bar.xml"), "<!-- broken -->\n").unwrap();

        // Bulk reset MUST back up bar.xml and MUST NOT touch colors.css.
        let bulk = template_reset(&root, None).unwrap();
        assert!(bulk.skipped_protected.contains(&"colors.css"));
        assert_eq!(
            fs::read_to_string(root.join("colors.css")).unwrap(),
            custom_colors
        );
        assert!(root.join("widgets/bar.xml.bak").is_file());
        assert_eq!(
            fs::read_to_string(root.join("widgets/bar.xml.bak")).unwrap(),
            "<!-- broken -->\n"
        );
        assert!(
            fs::read_to_string(root.join("widgets/bar.xml"))
                .unwrap()
                .contains("shellie-template: v0.6")
        );

        // Explicit reset of colors.css MUST back it up first, then restore embedded tokens.
        let explicit = template_reset(&root, Some("colors.css")).unwrap();
        assert!(explicit.skipped_protected.is_empty());
        assert!(root.join("colors.css.bak").is_file());
        assert_eq!(
            fs::read_to_string(root.join("colors.css.bak")).unwrap(),
            custom_colors
        );
        assert!(
            fs::read_to_string(root.join("colors.css"))
                .unwrap()
                .contains("shellie-template: v0.6")
        );

        // Reject path traversal.
        assert!(template_reset(&root, Some("../etc/passwd")).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use gtk4::gio::{self, prelude::*};

#[derive(Clone)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub icon: Option<gio::Icon>,
    pub info: gio::AppInfo,
}

pub fn load_apps() -> Vec<AppEntry> {
    let mut seen = HashMap::new();
    let mut apps = Vec::new();

    for info in gio::AppInfo::all() {
        if !info.should_show() {
            continue;
        }
        let id = info
            .id()
            .map(|s| s.to_string())
            .unwrap_or_else(|| info.name().to_string());
        if seen.contains_key(&id) {
            continue;
        }
        seen.insert(id.clone(), ());

        let name = info.name().to_string();
        let description = info
            .description()
            .map(|d| d.to_string())
            .unwrap_or_default();
        let icon = info.icon();
        apps.push(AppEntry {
            id,
            name,
            description,
            icon,
            info,
        });
    }

    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

pub fn launch_app(entry: &AppEntry) -> Result<(), String> {
    entry
        .info
        .launch(&[], gio::AppLaunchContext::NONE)
        .map_err(|err| format!("Gagal membuka {}: {err}", entry.name))
}

/// Scores an app against a search query: prefix > word-boundary > substring > subsequence.
pub fn fuzzy_score(query: &str, name: &str, description: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let name_l = name.to_lowercase();
    let desc_l = description.to_lowercase();

    if name_l == q {
        return Some(1000);
    }
    if name_l.starts_with(&q) {
        return Some(800 - (name_l.len().saturating_sub(q.len()) as i32));
    }
    if name_l
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(&q))
    {
        return Some(650);
    }
    if let Some(pos) = name_l.find(&q) {
        return Some(500 - pos as i32);
    }
    if let Some(sub_score) = subsequence_score(&q, &name_l) {
        return Some(300 + sub_score);
    }
    if let Some(pos) = desc_l.find(&q) {
        return Some(200 - (pos as i32).min(150));
    }
    None
}

fn subsequence_score(query: &str, target: &str) -> Option<i32> {
    let mut t_chars = target.chars().enumerate();
    let mut prev_idx: Option<usize> = None;
    let mut bonus = 0i32;

    for qc in query.chars() {
        let mut matched = None;
        for (idx, tc) in t_chars.by_ref() {
            if tc == qc {
                matched = Some(idx);
                break;
            }
        }
        let idx = matched?;
        if let Some(prev) = prev_idx
            && idx == prev + 1
        {
            bonus += 12;
        }
        prev_idx = Some(idx);
    }
    Some(bonus)
}

fn frecency_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("shellie/launcher.json"))
}

pub fn load_frecency() -> HashMap<String, u32> {
    let Some(path) = frecency_path() else {
        return HashMap::new();
    };
    load_frecency_from(&path)
}

pub fn load_frecency_from(path: &Path) -> HashMap<String, u32> {
    let Ok(raw) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_frecency(map: &HashMap<String, u32>) -> io::Result<()> {
    let Some(path) = frecency_path() else {
        return Ok(());
    };
    save_frecency_to(&path, map)
}

pub fn save_frecency_to(path: &Path, map: &HashMap<String, u32>) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string(map)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_prefix_above_substring_and_subsequence() {
        let s_prefix = fuzzy_score("fire", "Firefox", "Web Browser").unwrap();
        let s_substr = fuzzy_score("fire", "Campfire", "Chat").unwrap();
        let s_subseq = fuzzy_score("ffx", "Firefox", "Web Browser").unwrap();
        let s_desc = fuzzy_score("browser", "Brave", "Fast Web Browser").unwrap();
        assert!(s_prefix > s_substr);
        assert!(s_substr > s_subseq);
        assert!(s_subseq > s_desc);
        assert!(fuzzy_score("zzz", "Firefox", "Web Browser").is_none());
    }
}

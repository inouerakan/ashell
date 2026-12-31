use std::fs;
use std::path::PathBuf;
use std::{env, io};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WallpaperState {
    pub last_folder: Option<PathBuf>,
    pub current_wallpaper: Option<PathBuf>,
}

impl WallpaperState {
    pub fn state_path() -> Option<PathBuf> {
        let base = env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;

        Some(base.join("shellie/wallpaper.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::state_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    pub fn load_from(path: &std::path::Path) -> Self {
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&content).unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = Self::state_path() else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "HOME / XDG_STATE_HOME not set",
            ));
        };
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &std::path::Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, json)?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("shellie_state_test_{name}_{nanos}.json"))
    }

    #[test]
    fn round_trips_wallpaper_state_and_handles_corrupt_file() {
        let path = temp_path("roundtrip");
        let state = WallpaperState {
            last_folder: Some(PathBuf::from("/home/user/Pictures/Anime")),
            current_wallpaper: Some(PathBuf::from("/home/user/Pictures/Anime/sky.png")),
        };

        state.save_to(&path).unwrap();
        assert_eq!(WallpaperState::load_from(&path), state);

        fs::write(&path, "{not valid json").unwrap();
        assert_eq!(WallpaperState::load_from(&path), WallpaperState::default());

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn returns_default_for_missing_file() {
        let path = temp_path("missing");
        assert_eq!(WallpaperState::load_from(&path), WallpaperState::default());
    }
}

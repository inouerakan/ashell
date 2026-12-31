use serde::{Deserialize, Deserializer, Serialize};

/// Controls how a user's `config.json` and `~/.config/shellie/widgets/` interact with the active preset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PresetMode {
    #[default]
    Extend,
    Override,
}

/// Active preset configuration (`preset` block in v2.1, or legacy string `"preset": "name"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PresetSelectionConfig {
    /// Explicit preset name when set in `config.json`. `None` defers to persisted
    /// `shellie preset use` state or embedded `pastel-bento`.
    pub name: Option<String>,
    pub mode: PresetMode,
    /// Tracks whether `mode` was explicitly set in `config.json`. When `None`, the active
    /// preset manifest's `mode` (`preset.json`) takes effect.
    #[serde(skip)]
    pub mode_override: Option<PresetMode>,
    pub load_user_widgets: bool,
    pub allow_untrusted_sources: bool,
}

impl Default for PresetSelectionConfig {
    fn default() -> Self {
        Self {
            name: None,
            mode: PresetMode::Extend,
            mode_override: None,
            load_user_widgets: true,
            allow_untrusted_sources: false,
        }
    }
}

impl PresetSelectionConfig {
    pub fn sanitize(&mut self) {
        if let Some(name) = self.name.take() {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                self.name = Some(trimmed.to_owned());
            }
        }
        if let Some(explicit) = self.mode_override {
            self.mode = explicit;
        }
    }

    /// Resolves the effective preset mode: explicit `config.json` `preset.mode` overrides
    /// `preset.json`; otherwise the manifest's declared `mode` is used.
    #[allow(dead_code)]
    pub fn effective_mode(&self, manifest_mode: PresetMode) -> PresetMode {
        self.mode_override.unwrap_or(manifest_mode)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PresetSelectionWire {
    Name(String),
    Object {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        mode: Option<PresetMode>,
        #[serde(default = "default_true")]
        load_user_widgets: bool,
        #[serde(default)]
        allow_untrusted_sources: bool,
    },
    Null,
}

fn default_true() -> bool {
    true
}

impl<'de> Deserialize<'de> for PresetSelectionConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        match PresetSelectionWire::deserialize(deserializer)? {
            PresetSelectionWire::Null => Ok(Self::default()),
            PresetSelectionWire::Name(name) => {
                let trimmed = name.trim();
                Ok(Self {
                    name: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                    ..Self::default()
                })
            }
            PresetSelectionWire::Object {
                name,
                mode,
                load_user_widgets,
                allow_untrusted_sources,
            } => Ok(Self {
                name,
                mode: mode.unwrap_or_default(),
                mode_override: mode,
                load_user_widgets,
                allow_untrusted_sources,
            }),
        }
    }
}

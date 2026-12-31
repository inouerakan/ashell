use std::fs;
use std::path::Path;

use crate::anim::shader::builtins::{
    CRT_COLLAPSE_GLSL, GENIE_UP_GLSL, PIXEL_DISSOLVE_GLSL, SOFT_WIPE_GLSL,
};

pub const BUILTIN_PRESET_NAME: &str = "pastel-bento";

pub const DEFAULT_STYLE_CSS: &str = include_str!("../../style.css");
pub const BENTO_CARD_XML: &str = include_str!("../../docs/archive/v2/examples/widgets/BentoCard.xml");
pub const EXAMPLE_BAR_XML: &str = include_str!("../../docs/archive/v2/examples/widgets/bar.xml");
pub const EXAMPLE_MINI_MEDIA_XML: &str = include_str!("../../docs/archive/v2/examples/widgets/mini-media.xml");

pub const PILL_BUTTON_XML: &str = r#"<!-- Reusable Component: components/PillButton.xml -->
<component name="PillButton" props="icon='', label='', accent='subtle'">
  <button class="pill-btn accent-{{ accent }}">
    <box spacing="6" valign="center">
      <icon if="icon != ''" name="{{ icon }}" size="14" />
      <label if="label != ''" text="{{ label }}" />
    </box>
  </button>
</component>
"#;

pub const DEFAULT_ANIMATIONS_JSON: &str = r#"{
  "enabled": true,
  "reduce_motion": false,
  "speed_multiplier": 1.0,
  "spring_presets": {
    "bento":  { "damping_ratio": 0.78, "stiffness": 760, "epsilon": 0.001 },
    "snappy": { "damping_ratio": 0.90, "stiffness": 1150, "epsilon": 0.001 },
    "bouncy": { "damping_ratio": 0.62, "stiffness": 650, "epsilon": 0.001 },
    "silky":  { "damping_ratio": 1.00, "stiffness": 420, "epsilon": 0.001 }
  },
  "workspace_indicator": {
    "enabled": true,
    "spring": "snappy",
    "stretch": 0.16
  },
  "stagger": {
    "enabled": true,
    "delay_ms": 22,
    "max_items": 8
  },
  "panels": {
    "default": {
      "open":  { "kind": "spring-drop", "spring": "bento" },
      "close": { "kind": "spring-drop", "spring": "snappy" }
    },
    "wifi": {
      "open":  { "kind": "hinge-3d", "spring": "bento" },
      "close": { "kind": "shader", "shader": "genie-up.glsl", "duration_ms": 220 }
    },
    "launcher": {
      "open":  { "kind": "shader", "shader": "pixel-dissolve.glsl", "duration_ms": 240 },
      "close": { "kind": "shader", "shader": "crt-collapse.glsl", "duration_ms": 200 }
    }
  }
}
"#;

pub fn builtin_manifest() -> super::PresetManifest {
    super::PresetManifest {
        name: BUILTIN_PRESET_NAME.to_owned(),
        display_name: "Soft Pastel Bento".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        author: "shellie".to_owned(),
        description: "Warm alabaster surfaces, pastel accents, and spring-driven bento cards."
            .to_owned(),
        min_shellie_version: "0.1.0".to_owned(),
        mode: crate::config::PresetMode::Extend,
        replaces: Vec::new(),
        entry_widgets: Vec::new(),
        style: "style.css".to_owned(),
        animations: "animations.json".to_owned(),
    }
}

/// Scaffolds a ready-to-customize preset directory cloned from the embedded `pastel-bento`
/// template (`preset.json`, `animations.json`, `style.css`, `shaders/`, `components/`, `widgets/`).
pub fn scaffold_preset(target_dir: &Path, name: &str) -> Result<(), String> {
    if target_dir.exists() {
        return Err(format!(
            "direktori preset sudah ada: {}",
            target_dir.display()
        ));
    }

    let shaders_dir = target_dir.join("shaders");
    let comp_dir = target_dir.join("components");
    let widgets_dir = target_dir.join("widgets");

    for dir in [target_dir, &shaders_dir, &comp_dir, &widgets_dir] {
        fs::create_dir_all(dir)
            .map_err(|err| format!("gagal membuat direktori {}: {err}", dir.display()))?;
    }

    let mut manifest = builtin_manifest();
    manifest.name = name.to_owned();
    manifest.display_name = pretty_display_name(name);
    manifest.entry_widgets = vec!["widgets/mini-media.xml".to_owned()];

    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|err| format!("gagal serialisasi preset.json: {err}"))?;

    write_file(&target_dir.join("preset.json"), &format!("{manifest_json}\n"))?;
    write_file(&target_dir.join("animations.json"), DEFAULT_ANIMATIONS_JSON)?;
    write_file(&target_dir.join("style.css"), DEFAULT_STYLE_CSS)?;

    write_file(&shaders_dir.join("genie-up.glsl"), GENIE_UP_GLSL)?;
    write_file(&shaders_dir.join("pixel-dissolve.glsl"), PIXEL_DISSOLVE_GLSL)?;
    write_file(&shaders_dir.join("crt-collapse.glsl"), CRT_COLLAPSE_GLSL)?;
    write_file(&shaders_dir.join("soft-wipe.glsl"), SOFT_WIPE_GLSL)?;

    write_file(&comp_dir.join("BentoCard.xml"), BENTO_CARD_XML)?;
    write_file(&comp_dir.join("PillButton.xml"), PILL_BUTTON_XML)?;

    write_file(&widgets_dir.join("mini-media.xml"), EXAMPLE_MINI_MEDIA_XML)?;
    write_file(&widgets_dir.join("bar.xml.example"), EXAMPLE_BAR_XML)?;

    Ok(())
}

fn write_file(path: &Path, content: &str) -> Result<(), String> {
    fs::write(path, content)
        .map_err(|err| format!("gagal menulis {}: {err}", path.display()))
}

fn pretty_display_name(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<String>>()
        .join(" ")
}

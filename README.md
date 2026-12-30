<div align="center">

# ashell

**A lightweight, native Wayland desktop shell built for [Niri](https://github.com/YaLTeR/niri).**

<p>
  <a href="https://github.com/inouerakan/ashell/releases/tag/v0.5.0"><img alt="Release" src="https://img.shields.io/badge/release-v0.5.0-B3D7E4?style=flat-square&labelColor=1C1B1F" /></a>
  <img alt="Rust and GTK4" src="https://img.shields.io/badge/Rust-GTK4%204.12-E5DA8A?style=flat-square&labelColor=1C1B1F" />
  <img alt="Wayland Niri" src="https://img.shields.io/badge/Wayland-Niri-C2D6AE?style=flat-square&labelColor=1C1B1F" />
  <img alt="Binary Size" src="https://img.shields.io/badge/binary-3.2%20MB-C5B8DE?style=flat-square&labelColor=1C1B1F" />
  <img alt="Minimal PSS" src="https://img.shields.io/badge/PSS%20(minimal)-26.5%20MB-F0BEA7?style=flat-square&labelColor=1C1B1F" />
  <a href="LICENSE"><img alt="License MIT" src="https://img.shields.io/badge/license-MIT-F2EEF1?style=flat-square&labelColor=1C1B1F" /></a>
</p>

<p>
  <a href="#highlights">Highlights</a> ·
  <a href="#footprint">Footprint</a> ·
  <a href="#modules">Modules</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#niri-integration">Niri Setup</a> ·
  <a href="#cli-reference">CLI</a> ·
  <a href="#presets--customization">Presets</a> ·
  <a href="#documentation">Docs</a>
</p>

</div>

> [!NOTE]
> `ashell` is in active development. Configuration keys, XML tags, and preset schemas may evolve between minor releases. Older `v0.3`/`v0.4` configs migrate automatically on load.

---

## Highlights

Built in **Rust + GTK4 (`gtk4-layer-shell`)**, `ashell` keeps every system monitor event-driven—reading Niri IPC, `nmcli monitor`, `pactl subscribe`, `wl-paste --watch`, `inotify`, and D-Bus signals directly with no polling loops and no embedded scripting runtime.

| Pillar | What you get |
| :--- | :--- |
| **Soft Pastel Bento** | Clean, flat-layered surfaces and rounded cards that look crisp without compositor blur. Override every token for dark or custom palettes via CSS or JSON. |
| **Ultra-Granular `config.json`** | Schema v2 covers typography, scale, radii, spacing, borders, shadows, icon sizes, floating/bottom/side bars, module order, workspace display modes (`number`, `dot`, `name`, `roman`), and all 11 overlay panels/hosts—hot-reloaded live with automatic range clamping. |
| **Niri-Class Spring & GLSL Animations** | Analytical spring physics (`AnimBox` via `gsk::Transform`) that stay interruptible mid-flight, a dual-axis velocity-stretching workspace indicator, staggered card reveals, and 4 built-in GLSL fragment shaders via transient `gtk4::GLArea` (safe on GTK4's Vulkan renderer, with automatic fallback). |
| **HTML-like XML Widgets** | Author bars, popups, and desktop cards with `<component>` + `<slot />`, keyed `<for>` lists, `<centerbox orientation="horizontal\|vertical">`, pure-Rust reactive expressions (`{{ ... }}`), Tray DSL (`tray.activate` / `tray.menu` + `IconPixmap`), and `<source>` runners using `PR_SET_PDEATHSIG(SIGTERM)`. |
| **Community Presets** | Self-contained packages under `~/.config/ashell/presets/<name>/`. Switch live between `extend` (native UI + extras) and `override` (replace native bar/OSD/toasts with **True Lazy Services**). Third-party presets pass semver checks and a content-hash **trust gate** before running commands. |

---

## Footprint

Measured on the stripped release binary (`target/release/ashell`, **`3.2 MB`**, `lto = "thin"`, `opt-level = "s"`):

| Profile | PSS | RSS | Threads | Subprocesses |
| :--- | :---: | :---: | :---: | :--- |
| **`override` minimalist** (`niri` + `clock` only) | **26.5 MB** | 62.5 MB | 11 | `0` |
| **`extend`** (full native UI, isolated session) | **63.6 MB** | 100.0 MB | 23 | `wl-paste`, `nmcli` |

- **10× live `config.json` hot-reload (`extend`):** `+4 kB` PSS/RSS delta, `0` zombie processes.
- **Minimal dependency tree (8 crates):** `async-channel`, `glow`, `gtk4`, `gtk4-layer-shell`, `libc`, `roxmltree`, `serde`, `serde_json`.

---

## Modules

| Area | Included features |
| :--- | :--- |
| **Status Bar** | Sliding workspace strip, active window title, clock/date, system tray (`StatusNotifierWatcher`), notification dot/count badge, grouped or split quick settings, custom script modules, and floating/edge bar layouts. |
| **Control Center** | Wi-Fi & Bluetooth quick tiles, audio/mic/brightness sliders with pointer drag guard, sink/source switchers, battery status, power profiles, and MPRIS media controls with cropped HiDPI cover art (`curl` remote cache, capped at 20 files). |
| **Connectivity** | Wi-Fi panel (`nmcli`, on-demand scan, inline password entry, forget saved networks) and Bluetooth panel (`org.bluez`, on-demand discovery, battery badges). |
| **Utilities** | Wallpaper Picker (`awww` + cached disk thumbnails), Clipboard History (`wl-clipboard`, text & images, password-manager skip), Screenshot (area/window/screen via Niri IPC), and App Launcher (fuzzy search + frecency). |
| **Notifications & Session** | `org.freedesktop.Notifications` daemon with history, DND, hover-pausing toasts, OSD pill, and Session Menu (lock/suspend/logout/reboot/shutdown with double-click confirmation). |

---

## Quick Start

### 1. Prerequisites (Arch / CachyOS)

```bash
sudo pacman -S gtk4 gtk4-layer-shell networkmanager wl-clipboard pipewire-pulse upower bluez awww imagemagick
```

Optional tools:
- `power-profiles-daemon` — power profile switching
- `hyprlock` or `swaylock` — screen lock (`panels.session.lock_command`)
- `curl` — remote MPRIS album art caching (`panels.control_center.fetch_remote_album_art`)
- `git` — installing presets with `ashell preset install`

### 2. Build & Install

```bash
git clone https://github.com/inouerakan/ashell.git
cd ashell
cargo build --release

mkdir -p ~/.local/bin ~/.config/ashell
install -m 755 target/release/ashell ~/.local/bin/ashell
cp style.css ~/.config/ashell/style.css
cp config.example.json ~/.config/ashell/config.json
```

> Make sure `~/.local/bin` is in your `$PATH`.

---

## Niri Integration

Add `ashell` to `~/.config/niri/config.kdl`:

```kdl
spawn-at-startup "ashell"

binds {
    Mod+Space     { spawn "ashell" "toggle" "launcher"; }
    Mod+S         { spawn "ashell" "toggle" "control-center"; }
    Mod+N         { spawn "ashell" "toggle" "notifications"; }
    Mod+V         { spawn "ashell" "toggle" "clipboard"; }
    Mod+Alt+L     { spawn "ashell" "session" "lock"; }

    XF86AudioRaiseVolume  allow-when-locked=true { spawn "ashell" "audio" "up"; }
    XF86AudioLowerVolume  allow-when-locked=true { spawn "ashell" "audio" "down"; }
    XF86AudioMute         allow-when-locked=true { spawn "ashell" "audio" "mute"; }
    XF86AudioMicMute      allow-when-locked=true { spawn "ashell" "audio" "mic-mute"; }
    XF86MonBrightnessUp   allow-when-locked=true { spawn "ashell" "brightness" "up"; }
    XF86MonBrightnessDown allow-when-locked=true { spawn "ashell" "brightness" "down"; }
}
```

---

## CLI Reference

```bash
# Runtime & toggles
ashell
ashell toggle <bar|wallpaper|wifi|clipboard|screenshot|control-center|bluetooth|session|launcher|notifications>
ashell audio <up|down|mute|mic-mute>
ashell brightness <up|down>
ashell media <toggle|next|prev>
ashell session lock

# Config & developer tools
ashell config dump
ashell validate [path]
ashell inspect [--watch]
ashell reload
ashell eval <expr>
ashell dispatch <action-expr>

# Presets
ashell preset list
ashell preset init <name>
ashell preset use <name>
ashell preset install <git-url> [name] [--trust]
ashell preset trust <name>
ashell preset remove <name>
```

---

## Presets & Customization

Files resolve in order: **`$XDG_CONFIG_HOME/ashell/` → `~/.config/ashell/` → `./` → embedded defaults**.

```text
~/.config/ashell/
├── config.json          # Schema v2 theme, layout, bar, panels, and animation settings
├── style.css            # Base stylesheet (PRIORITY_USER)
├── components/*.xml     # Reusable user XML components
├── widgets/*.xml        # Standalone user XML windows
├── shaders/*.glsl       # Custom fragment transitions: vec4 transition_color(vec2 uv)
└── presets/<name>/
    ├── preset.json      # Metadata, min_ashell_version, mode ("extend" | "override"), replaces
    ├── animations.json  # Spring presets and per-panel transitions
    ├── style.css        # Preset stylesheet layer (PRIORITY_USER + 1)
    ├── shaders/
    ├── components/
    └── widgets/
```

- **CSS layering:** base `style.css` (`PRIORITY_USER`) → preset `style.css` (`+1`) → synthesized `config.json` overrides (`+2`).
- **True Lazy Services (`override` mode):** when a preset sets `"mode": "override"` and replaces native UI (e.g., `["bar", "osd", "toasts"]` or `["all"]`), optional backends only start when referenced in active XML expressions or woken on demand.
- **Security Trust Gate:** third-party presets render visually right away, while `<source exec/exec-stream>` and `shell.spawn(...)` remain blocked until reviewed and approved with `ashell preset trust <name>` (tracked by content hash in `~/.local/state/ashell/trusted_presets.json`).
- Run `ashell config dump` at any time to print your complete effective configuration, or `ashell validate` to check XML, expressions, JSON, CSS, and GLSL offline.

---

## Documentation

- [Release Snapshot v0.5.0](docs/snapshots/v0.5.0.md)
- [Release Snapshot v0.4.0](docs/snapshots/v0.4.0.md)
- [Complete Configuration Example (`config.example.json`)](config.example.json)

---

## Roadmap

- [x] Event-driven Status Bar & Niri IPC integration
- [x] Complete daily-driver panel suite (Control Center, Wi-Fi, Bluetooth, Wallpaper, Clipboard, Screenshot, Launcher, Notifications, Tray, Session, OSD)
- [x] Spring animation engine, sliding indicators, stagger reveals & transient GLSL transitions
- [x] Declarative XML widget engine, `StateBus`, and `<source>` runner
- [x] Ultra-granular `config.json` (schema v2) with live hot-reload & `ashell config dump`
- [x] Pure declarative `override` mode with True Lazy Service activation
- [x] Tray DSL actions (`tray.activate`, `tray.secondary_activate`, `tray.menu`, `IconPixmap`)
- [x] Remote MPRIS album art cache & cropped HiDPI cover thumbnails
- [x] Community preset installer, semver compatibility check & content-hash trust gate
- [ ] Optional per-monitor bar placement rules
- [ ] Expanded starter gallery of community presets & shaders

---

## License

Released under the [MIT License](LICENSE).

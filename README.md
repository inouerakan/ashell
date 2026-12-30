<div align="center">

# ashell

**A lightweight, native Wayland desktop shell built for [Niri](https://github.com/YaLTeR/niri).**

![Version](https://img.shields.io/badge/version-0.4.0-B3D7E4?style=flat-square&labelColor=1C1B1F)
![Built with Rust](https://img.shields.io/badge/Rust-GTK4-E5DA8A?style=flat-square&labelColor=1C1B1F)
![Compositor](https://img.shields.io/badge/Wayland-Niri-C2D6AE?style=flat-square&labelColor=1C1B1F)
![License](https://img.shields.io/badge/license-MIT-F2EEF1?style=flat-square&labelColor=1C1B1F)

</div>

> [!NOTE]
> **`ashell` is in active development.** Configuration keys, DSL tags, and preset layouts may continue to change between minor releases.

---

## Overview

`ashell` is a native desktop shell written in Rust and GTK4 (`gtk4-layer-shell`) for Niri on Wayland. It focuses on low resource usage, predictable behavior, and practical customization without heavy runtimes or embedded scripting VMs.

- **Event-driven architecture** — Reads Niri IPC (`$NIRI_SOCKET`), `nmcli monitor`, `pactl subscribe`, `wl-paste --watch`, sysfs (`inotify`), and D-Bus signals directly. No polling loops for core system state.
- **Native animations & transitions** — Closed-form spring physics (`AnimBox` via `gsk::Transform`), sliding workspace/tab indicator with velocity stretch, staggered card reveals, and optional transient GLSL transitions via `gtk4::GLArea` (compatible with GTK4's Vulkan renderer).
- **Declarative widgets (no JS engine)** — Write custom windows, components (`<component>` + `<slot />`), keyed lists (`<for>`), expressions (`{{ ... }}`), and custom data `<source>` entries in plain XML, hot-reloaded atomically through `gio::FileMonitor`.
- **Shareable presets** — Bundle `preset.json`, `animations.json`, `style.css`, `shaders/`, `components/`, and `widgets/` under `~/.config/ashell/presets/<name>/` and switch live without restarting backend monitors.
- **Soft Pastel Bento defaults** — Clean alabaster surfaces and subtle rounded cards that work out of the box without compositor blur.

---

## Features (v0.4.0)

- **Status Bar** — Niri workspaces with sliding indicator, active window title, clock/date, system tray (`StatusNotifierWatcher`), notification dot, quick settings pill, and custom script modules.
- **Overlay Panels** — Control Center (Wi-Fi/Bluetooth tiles, audio/mic/brightness sliders with drag guard, battery/power profiles, MPRIS media), Wi-Fi (`nmcli`, inline password, forget), Bluetooth (`org.bluez`, on-demand discovery), Wallpaper Picker (`awww` + cached thumbnails), Clipboard History (`wl-clipboard`, text & images), Screenshot (area/window/screen via Niri IPC), App Launcher (`gio::AppInfo` fuzzy search + frecency), Notification Center (DND, history, toasts), and Session Menu (lock/suspend/logout/reboot/shutdown).
- **Animation & GLSL Engine (`src/anim/`)** — Presets (`spring-drop`, `hinge-3d`, `pop-origin`, `slide-edge`, `fade`, `shader`), GPU snapshot caching while animating panels with images, `reduce_motion` support, and 4 built-in shaders (`genie-up`, `pixel-dissolve`, `crt-collapse`, `soft-wipe`) with automatic fallback to `spring-drop` on compile/GL errors.
- **Declarative Engine & StateBus (`src/engine/`)** — Fine-grained reactive signals, `ActionRegistry`, pure-Rust expression evaluator (arithmetic, logic, ternary, pipe formatters, `$value`), `roxmltree` XML compiler, keyed reconciliation, and `<source>` runner with `PR_SET_PDEATHSIG(SIGTERM)`.
- **Presets & Tooling (`src/preset/`, CLI)** — Embedded default `pastel-bento` preset (backward-compatible with existing `config.json` / `style.css`), atomic hot-reload, offline validator (`xml`, `json`, `css`, and headless EGL `glsl` compile check), and live `StateBus` inspector.

---

## Prerequisites (Arch / CachyOS)

```bash
sudo pacman -S gtk4 gtk4-layer-shell networkmanager wl-clipboard pipewire-pulse upower bluez awww imagemagick
```

Optional:
- `power-profiles-daemon` for power mode switching
- `hyprlock` or `swaylock` for screen locking (`session.lock_command`)

---

## Build & Install

```bash
git clone https://github.com/inouerakan/ashell.git
cd ashell
cargo build --release

mkdir -p ~/.local/bin ~/.config/ashell
cp target/release/ashell ~/.local/bin/ashell
cp style.css ~/.config/ashell/style.css
cp config.example.json ~/.config/ashell/config.json
```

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
# Runtime toggles & controls
ashell
ashell toggle <bar|wallpaper|wifi|clipboard|screenshot|control-center|bluetooth|session|launcher|notifications>
ashell audio <up|down|mute|mic-mute>
ashell brightness <up|down>
ashell media <toggle|next|prev>
ashell session lock

# Presets, declarative widgets & diagnostics
ashell preset list
ashell preset init <name>
ashell preset use <name>
ashell validate [path]
ashell inspect [--watch]
ashell reload
ashell eval <expr>
ashell dispatch <action-expr>
```

---

## Customization & Presets

Configuration files are resolved in order (`$XDG_CONFIG_HOME/ashell/` → `~/.config/ashell/` → `./` → embedded defaults):

- `config.json` — Theme tokens, bar layout, panel widths, animations, and optional `"preset"` field.
- `style.css` — Base styling (`PRIORITY_USER`), layered beneath the active preset's `style.css` (`+1`) and `config.json` theme overrides (`+2`).
- `presets/<name>/` — Self-contained layout/theme package (`preset.json`, `animations.json`, `style.css`, `shaders/`, `components/`, `widgets/`).
- `components/*.xml` & `widgets/*.xml` — Standalone user XML components and widgets loaded alongside the active preset. Run `ashell preset init <name>` to generate starter examples.
- `shaders/*.glsl` — Custom fragment transitions implementing `vec4 transition_color(vec2 uv)`.

---

## Documentation

- [Release Snapshot v0.4.0](docs/snapshots/v0.4.0.md)

---

## Roadmap

- [x] Core Status Bar & Niri IPC integration
- [x] Daily-driver panels (Wi-Fi, Bluetooth, Audio, Brightness, Media, Clipboard, Screenshot, Launcher, Notifications, Tray, Session)
- [x] Spring animation engine, sliding indicators, stagger reveals & transient GLSL transitions
- [x] Declarative XML widget engine, `StateBus`, and custom `<source>` runner
- [x] Shareable preset system & CLI developer tools (`preset`, `validate`, `inspect`, `reload`)
- [ ] Optional declarative-only mode (runtime lazy service activation from `ServicePlan`)
- [ ] Optional HTTP album art cache for remote MPRIS players
- [ ] Tray action bindings (`tray.activate` / `tray.menu`) in the declarative DSL

---

## License

This project is licensed under the [MIT License](LICENSE).

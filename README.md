<div align="center">

# shellie

**A lightweight, native Wayland desktop shell built for [Niri](https://github.com/YaLTeR/niri).**

<p>
  <a href="https://github.com/inouerakan/ashell/releases/tag/v0.6.0"><img alt="Release" src="https://img.shields.io/badge/release-v0.6.0-2F5E70?style=flat-square&labelColor=32353A" /></a>
  <img alt="Template v0.6" src="https://img.shields.io/badge/template-v0.6%20Cold%20Start-B3D7E4?style=flat-square&labelColor=32353A" />
  <img alt="Rust and GTK4" src="https://img.shields.io/badge/Rust-GTK4%204.12-E5DA8A?style=flat-square&labelColor=32353A" />
  <img alt="Wayland Niri" src="https://img.shields.io/badge/Wayland-Niri-C2D6AE?style=flat-square&labelColor=32353A" />
  <img alt="Binary Size" src="https://img.shields.io/badge/binary-3.2%20MB-C5B8DE?style=flat-square&labelColor=32353A" />
  <img alt="MIT License" src="https://img.shields.io/badge/license-MIT-F2EEF1?style=flat-square&labelColor=32353A" />
</p>

<p>
  <a href="#cold-start-model">Cold Start</a> ·
  <a href="#6-configuration-features">Configuration</a> ·
  <a href="#safety-fuses">Safety Fuses</a> ·
  <a href="#footprint">Footprint</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#niri-integration">Niri Setup</a> ·
  <a href="#cli-reference">CLI</a>
</p>

</div>

> [!NOTE]
> `shellie` (formerly `ashell`) uses a single **Cold Start** model in template `v0.6`. There is no separate `extend`/`override` mode switch or hardcoded Rust bar/panel UI: every bar, overlay panel, OSD, and toast is rendered directly from editable XML + CSS files under `~/.config/shellie/`.

---

## Cold Start Model

When `shellie` starts and `~/.config/shellie/widgets/` does not exist (or is empty), it automatically seeds **20 editable template files** embedded inside the binary (styled out of the box with the **Slate Dark Soft Bento** theme and custom GLSL transitions):

```text
~/.config/shellie/
├── config.json                  # Thin behavior-only config (21 keys, $schema_version: 1)
├── shellie.xsd                  # XML Schema for editor autocomplete & validation
├── colors.css                   # Slate Dark palette tokens (protected on bulk reset)
├── style.css                    # Layout & component CSS (@import url("colors.css");)
├── shaders/
│   ├── silk-bloom.glsl          # Open transition (origin-aware silk unfurl, 1 tap)
│   └── pop-burst.glsl           # Close transition (minimal exhale mist, 1 tap)
├── components/
│   ├── BentoCard.xml            # Reusable Soft Bento card
│   └── PanelHeader.xml          # Reusable panel header
└── widgets/
    ├── bar.xml                  # Floating 30px capsule bar with sliding workspace pill
    ├── osd.xml                  # Mode-colored volume / brightness / mic / muted OSD
    ├── toast.xml                # Hover-pausing notification toasts
    ├── control-center.xml       # Quick tiles, colored sliders, power profiles, MPRIS media card
    ├── wifi.xml                 # Network list, inline password entry, forget
    ├── bluetooth.xml            # Power toggle, discovery, device list
    ├── clipboard.xml            # Searchable virtualized clipboard history
    ├── wallpaper.xml            # Folder tabs & downsampled thumbnail grid
    ├── screenshot.xml           # Area / window / screen capture triggers
    ├── launcher.xml             # Fuzzy app launcher with keyboard navigation
    ├── notifications.xml        # Notification history, DND, Clear All
    └── session.xml              # Lock / suspend / logout / reboot / shutdown (2-click confirm)
```

Every backend stays **event-driven**—reading Niri IPC, `nmcli monitor`, `pactl subscribe`, `wl-paste --watch`, `inotify`, and D-Bus signals with zero polling loops and no embedded JS runtime. Only the backends actually referenced by your active XML widgets are started (**Lazy Service Activation**).

---

## 6 Configuration Features

1. **Multi-Monitor Routing & Hot-Plug** — `<window output="all|primary|focused|<name>">` supports comma-separated connector lists, injects `$output` into local expressions and actions, and automatically mounts/tears down windows as monitors connect or disconnect.
2. **Per-Window `<state>`, `<bind>`, & Instant Dismissal** — Declare lightweight scalar local state (`bool|int|float|string`) with optional `persist="true"` (saved to `~/.local/state/shellie/ui-state.json`), attach keyboard shortcuts via `<bind key="Ctrl+..." action="..." />`, and close any `overlay-group="true"` panel instantly via `Esc` or clicking anywhere outside the card.
3. **Separated `colors.css`, Recursive `@import`, & Root State Classes** — `style.css` imports `colors.css` and `gio::FileMonitor` watches every recursively `@import`-ed file (max depth 4, cycle-guarded) for live hot-reload. Broken CSS never crashes the shell. Each `<window>` automatically toggles `.dark`/`.light`, `.power-saver`, and `.reduce-motion`.
4. **Editor Schema (`shellie.xsd`)** — Seeded right beside your widgets so `xmllint`, VS Code XML, and Neovim `LemMinX` validate tags, `xmlns:class`, and `xmlns:on` with zero false warnings.
5. **Safe-Mode Ribbon & Template Diff/Reset** — If all `<window>` files fail to parse on cold boot (when `safe_mode_on_boot_error` is `true`), `shellie` stays alive with a hardcoded high-contrast top ribbon showing `file:line:col`, **Reload**, and **Open Log** (`$XDG_RUNTIME_DIR/shellie-boot-error.log`). Inspect or restore defaults with `shellie template diff` and `shellie template reset` (always writes `.bak` backups and protects `colors.css` unless explicitly named).
6. **Per-Monitor Bar Geometry (`bar-auto`)** — Exclusive bars publish `bar.edge` (`top|bottom|left|right|none`) and `bar.size` per `$output`. Overlays using `follow-bar="true"`, `bar-gap`, and `anim-in/out="bar-auto"` automatically hug and animate from the active bar edge.

---

## Thin `config.json`

`config.json` is strictly behavior-only (**21 keys** in [`docs/v0.6/template/config.json`](docs/v0.6/template/config.json)), with automatic range clamping, non-fatal unknown-key typo hints, and gentle migration notices if legacy keys are detected:

- **System & utilities:** `lock_command`, `wallpaper_dir`, `wallpaper_excluded_folders`, `awww_transition_{type,fps,duration}`
- **History & media:** `clipboard_max_entries`, `clipboard_ignore_passwords`, `notification_max_history`, `notification_default_timeout_ms`, `fetch_remote_album_art`
- **Controls:** `audio_max_volume_percent`, `audio_step_percent`, `brightness_step_percent`
- **Motion & safety:** `reduce_motion`, `animation_speed_multiplier`, `power_saver_lite_anim`, `source_max_active`, `image_max_cache_px`, `safe_mode_on_boot_error`

---

## Safety Fuses

Built-in runtime guardrails keep user widgets predictable and lightweight:

- **`<source>` runners:** interval clamped to `>= 1s` (unless `allow-high-freq="true"`, flagged by the Trust Gate), single-in-flight execution with `5s` timeout, paused while its parent overlay is closed, stdout throttled to `~30 Hz` (`15 Hz` in `.power-saver`), `64 KB` line cap, `source_max_active` limit, and `PR_SET_PDEATHSIG(SIGTERM)`.
- **`<image>` loading:** auto-downsampled to `image_max_cache_px`, cached on disk under `~/.cache/shellie/thumbs/`, LRU-bounded in RAM, and cancelled immediately when an overlay closes.
- **Lazy overlay mount/unmount:** `overlay-group="true"` panels unmount their GTK widgets and drop `StateBus` subscriptions automatically once their close animation completes.
- **Lists & reactivity:** virtualized `<list>` (`gtk4::ListView`), `<for>` soft-cap warnings, `<component>` cycle detection with max nesting depth `32`, and frame-coalesced `StateBus` updates.
- **GLSL transitions (`GLArea`):** capped at `2` concurrent areas, duration clamped to `50–1000 ms`, automatic fallback to `spring-drop` on compile error or 3 consecutive slow frames, and downgrade under `power-saver`.
- **Static & live diagnostics:** `PERF001`–`PERF006` and `SEC001` warnings in `shellie validate`, plus real-time window, subscription, source, tick-callback, and GL stats in `shellie inspect --perf`.

---

## Footprint

Measured on the stripped release binary (`target/release/shellie`, **`3.2 MB` / `3,311,096 bytes`**, `lto = "thin"`, `opt-level = "s"`):

| Scenario (isolated Wayland session) | PSS | RSS | Threads | Subprocesses | `StateBus` subs | Zombies |
| :--- | :---: | :---: | :---: | :--- | :---: | :---: |
| **Full 12-widget Cold Start (idle)** | **60.5 MiB** (`61,913 kB`) | 98.4 MiB | 23 | `wl-paste`, `nmcli monitor`, `pactl subscribe` | 175 | 0 |
| **After 10× live `shellie reload`** | **60.5 MiB** (`+0 kB`) | 98.4 MiB (`+0 kB`) | 23 | same 3 | 175 | 0 |
| **Minimal bar-only (`niri` + `clock`)** | **58.3 MiB** (`59,683 kB`) | 95.4 MiB | 12 | `0` | 11 | 0 |

- **After 5× Wi-Fi + 5× Control Center open/close cycles:** all 9 lazy overlays returned to `unmounted` (`0` widgets, `0` subs), `total_statebus_subs = 175`, `active_tick_callbacks = 0`, `active_gl_areas = 0`, `0` zombies. *(Warm GTK4/`glycin` sandboxed image-loader `bwrap` workers and Mesa pools raised post-media-open PSS to `80.9 MiB` / `82,794 kB`.)*
- **Safe-Mode recovery:** booting with a malformed sole `widgets/bar.xml` kept the process alive, wrote `shellie-boot-error.log` with exact `file:line:col`, and cleared cleanly after `shellie template reset widgets/bar.xml` + `shellie reload`.
- **Minimal dependencies (8 crates):** `async-channel`, `glow`, `gtk4`, `gtk4-layer-shell`, `libc`, `roxmltree`, `serde`, `serde_json`.

---

## Quick Start

### 1. Prerequisites (Arch / CachyOS)

```bash
sudo pacman -S gtk4 gtk4-layer-shell networkmanager wl-clipboard pipewire-pulse upower bluez awww imagemagick
```

Optional tools:
- `power-profiles-daemon` — power profile switching
- `hyprlock` or `swaylock` — screen lock (`lock_command`)
- `curl` — remote MPRIS album art caching (`fetch_remote_album_art`)
- `git` — installing community presets via `shellie preset install`

### 2. Build & Install

```bash
git clone https://github.com/inouerakan/ashell.git
cd ashell
cargo build --release

mkdir -p ~/.local/bin
install -m 755 target/release/shellie ~/.local/bin/shellie
```

Launch `shellie` once and it will automatically seed all 20 default files into `~/.config/shellie/`.

> Make sure `~/.local/bin` is in your `$PATH`.

---

## Niri Integration

Add `shellie` to `~/.config/niri/config.kdl`:

```kdl
spawn-at-startup "shellie"

binds {
    Mod+Space     { spawn "shellie" "toggle" "launcher"; }
    Mod+S         { spawn "shellie" "toggle" "control-center"; }
    Mod+N         { spawn "shellie" "toggle" "notifications"; }
    Mod+V         { spawn "shellie" "toggle" "clipboard"; }
    Mod+Alt+L     { spawn "shellie" "session" "lock"; }

    XF86AudioRaiseVolume  allow-when-locked=true { spawn "shellie" "audio" "up"; }
    XF86AudioLowerVolume  allow-when-locked=true { spawn "shellie" "audio" "down"; }
    XF86AudioMute         allow-when-locked=true { spawn "shellie" "audio" "mute"; }
    XF86AudioMicMute      allow-when-locked=true { spawn "shellie" "audio" "mic-mute"; }
    XF86MonBrightnessUp   allow-when-locked=true { spawn "shellie" "brightness" "up"; }
    XF86MonBrightnessDown allow-when-locked=true { spawn "shellie" "brightness" "down"; }
}
```

---

## CLI Reference

```bash
# Runtime & toggles
shellie
shellie toggle <bar|wallpaper|wifi|clipboard|screenshot|control-center|bluetooth|session|launcher|notifications>
shellie audio <up|down|mute|mic-mute>
shellie brightness <up|down>
shellie media <toggle|next|prev>
shellie session lock
shellie reload

# Templates, config & diagnostics
shellie config dump
shellie template diff [file]
shellie template reset [file]       # creates .bak; omits colors.css unless explicitly named
shellie validate [path]             # checks XML, expressions, CSS, GLSL, PERF001..006 & SEC001
shellie inspect [--watch|--perf]
shellie eval <expr>
shellie dispatch <action-expr>

# Presets
shellie preset list
shellie preset init <name>
shellie preset use <name>
shellie preset install <git-url> [name] [--trust]
shellie preset trust <name>
shellie preset remove <name>
```

---

## Security & Trust Gate

- **Password-safe Wi-Fi:** `<entry password="true">` forwards passwords directly to `wifi.connect(ssid, $value)` without ever writing them to `StateBus` or exposing them in `shellie inspect`.
- **Third-party preset Trust Gate:** external presets render visually right away, while `<source exec/exec-stream>` and `shell.spawn(...)` remain blocked until approved via `shellie preset trust <name>` (tracked by content hash in `~/.local/state/shellie/trusted_presets.json`).

---

## License

Released under the [MIT License](LICENSE).

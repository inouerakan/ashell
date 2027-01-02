<div align="center">

# shellie

**A lightweight, native Wayland desktop shell built for [Niri](https://github.com/YaLTeR/niri).**

<p>
  <a href="https://github.com/inouerakan/shellie/releases"><img alt="Release" src="https://img.shields.io/badge/release-v0.7.5-2F5E70?style=flat-square&labelColor=32353A" /></a>
  <img alt="Template v0.6" src="https://img.shields.io/badge/template-v0.6%20Cold%20Start-B3D7E4?style=flat-square&labelColor=32353A" />
  <img alt="Rust and GTK4" src="https://img.shields.io/badge/Rust-GTK4%204.12-E5DA8A?style=flat-square&labelColor=32353A" />
  <img alt="Wayland Niri" src="https://img.shields.io/badge/Wayland-Niri-C2D6AE?style=flat-square&labelColor=32353A" />
  <img alt="Binary Size" src="https://img.shields.io/badge/binary-3.3%20MB-C5B8DE?style=flat-square&labelColor=32353A" />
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
4. **Editor Schema (`shellie.xsd`)** — Seeded right beside your widgets so `xmllint`, VS Code XML, and Neovim `LemMinX` validate tags, `fixed-width`, `max-width`, `xmlns:class`, and `xmlns:on` with zero false warnings.
5. **Safe-Mode Ribbon & Template Diff/Reset** — If all `<window>` files fail to parse on cold boot (when `safe_mode_on_boot_error` is `true`), `shellie` stays alive with a hardcoded high-contrast top ribbon showing `file:line:col`, **Reload**, and **Open Log** (`$XDG_RUNTIME_DIR/shellie-boot-error.log`). Inspect or restore defaults with `shellie template diff` and `shellie template reset` (always writes `.bak` backups and protects `colors.css` unless explicitly named).
6. **Per-Monitor Bar Geometry (`bar-auto`) & Custom Overlays** — Exclusive bars publish `bar.edge` (`top|bottom|left|right|none`) and `bar.size` per `$output`, re-measuring cleanly on CSS hot-reload and integer/fractional DPI changes. Both built-in and custom `overlay-group="true"` windows (`visible="overlay.active == '<name>'"`) use `exclusive_zone = -1` when `follow-bar="true"` so they align strictly to `bar-gap`, and support `fixed-width`/`max-width` clamping against long unwrapped labels.

---

## Thin `config.json`

`config.json` is strictly behavior-only (**22 keys** including optional `css_reset` in [`config.example.json`](config.example.json)), with automatic range clamping, non-fatal unknown-key typo hints, and gentle migration notices if legacy keys are detected:

- **System & utilities:** `lock_command`, `wallpaper_dir`, `wallpaper_excluded_folders`, `awww_transition_{type,fps,duration}`
- **History & media:** `clipboard_max_entries`, `clipboard_ignore_passwords`, `notification_max_history`, `notification_default_timeout_ms`, `fetch_remote_album_art`
- **Controls:** `audio_max_volume_percent`, `audio_step_percent`, `brightness_step_percent`
- **Motion, styling & safety:** `reduce_motion`, `animation_speed_multiplier`, `power_saver_lite_anim`, `source_max_active`, `image_max_cache_px`, `safe_mode_on_boot_error`, `css_reset`

---

## Declarative Layout & Styling (`v0.7.0`–`v0.7.5`)

- **Charts & reactive motion:** native Cairo `<linechart>` (`series`, `series2`, `min`/`max`, `smooth`, `fill`, `dots`, `ref-lines`, `stroke-width`), reactive interruptible spring auto-scroll on `<scroll>` (`scroll-to`, `scroll-align`, `scroll-spring`, `scroll-smooth`), `source.refresh('<name>')`, and `ms`/`s`/`m`/`h` durations on `<source>`.
- **Layout freedom:** `LayoutBin` size constraints (`min-*`, `max-*`, `fixed-*`) on any widget, Flexbox-style `<box>` shorthands (`gap`, `pad*`, `justify`, `align`), `<spacer />`, `<flowbox>`, and button-attached `<popover>`.
- **Component composition:** automatic `class` / `style` merging and `UniversalAttrs` forwarding onto component roots, named slots (`<slot name="header" />` / `<slot name="footer" />`), action props (`on:click="{{ on_action }}"`), and collection pipes (`| slice`, `| first`, `| last`, `| join`).
- **Styling consistency & diagnostics:** optional baseline reset (`css_reset`, default `true`) at `STYLE_PROVIDER_PRIORITY_APPLICATION - 1`, centralized single-provider inline `style="..."` hashing (ref-counted, zero leaks), `file:line:col` GTK CSS parsing errors across `@import`, and `CSS001`–`CSS003` / `XML001` checks in `shellie validate`.
- **Optional example packs:** [`examples/weather/`](examples/weather/) (Open-Meteo + AQI) and [`examples/sysmon-v2/`](examples/sysmon-v2/) (CPU/RAM history charts).

---

## Safety Fuses

Built-in runtime guardrails keep user widgets predictable and lightweight:

- **`<source>` runners:** interval clamped to `>= 1s` (unless `allow-high-freq="true"`, flagged by the Trust Gate), single-in-flight execution with `5s` timeout, paused while its parent overlay is closed, stdout throttled to `~30 Hz` (`15 Hz` in `.power-saver`), `64 KB` line cap, `source_max_active` limit, and `PR_SET_PDEATHSIG(SIGTERM)`.
- **`<image>` & thumbnail caching:** auto-downsampled to `image_max_cache_px`, unified under `~/.cache/shellie/thumbs/{images,wallpaper}/` with automatic `mtime` eviction (`250` files / `64 MB` ceiling), bounded 32-entry LRU RAM cache, orphan clipboard image sweep on startup/clear, and `AtomicU64` cancellation when an overlay closes.
- **Remote album art hardening:** `curl` accepts only explicit `http://`/`https://` URLs with `--fail --silent --show-error --location --max-redirs 3 --proto =https,http --proto-redir =https,http --connect-timeout 3 --max-time 6 --max-filesize 5242880` and atomic `.tmp` rename.
- **Lazy overlay mount/unmount:** `overlay-group="true"` panels unmount their GTK widgets and drop `StateBus` subscriptions automatically once their close animation completes.
- **Lists & reactivity:** virtualized `<list>` (`gtk4::ListView`), `<for>` soft-cap warnings, `<component>` cycle detection with max nesting depth `32`, and frame-coalesced `StateBus` updates.
- **GLSL transitions (`GLArea`):** capped at `2` concurrent areas, duration clamped to `50–1000 ms`, automatic fallback to `spring-drop` on compile error or 3 consecutive slow frames, and downgrade under `power-saver`.
- **Static & live diagnostics:** `PERF001`–`PERF006` and `SEC001` warnings in `shellie validate`, plus real-time window, subscription, source, tick-callback, and GL stats in `shellie inspect --perf`.

---

## Footprint

Measured on the stripped release binary (`target/release/shellie`, **`3.3 MB`**, `lto = "thin"`, `opt-level = "s"`, `codegen-units = 1`, `strip = true`):

| Scenario | RSS | `window_subs` (`shell`/`widgets`) | `internal_subs` | `total_statebus_subs` | `active_tick_callbacks` | Zombies |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Cold Start idle (13 windows incl. custom `sysmon`)** | **62.9 MiB** (`64,380 kB`) | `142` (`108` / `34`) | `2` | **144** | `0` | `0` |
| **After 5× `reload` + 5× panel open/close** | **123.9 MiB** (`126,920 kB`*) | `142` (`108` / `34`) | `2` | **144** (`+0`) | `0` | `0` |
| **Earlier isolated minimal bar-only (`niri` + `clock`)** | **95.4 MiB** (PSS `58.3 MiB`) | `11` | `0` | **11** | `0` | `0` |

\* After opening media/wallpaper/clipboard panels, warm GTK4/Vulkan/`glycin` arenas and the bounded 32-entry LRU texture cache hold decoded textures; `StateBus` subscriptions remain exact (`+0` leak). Under the `power-saver` profile, GLSL transitions automatically downgrade (`power_saver_downgrade = true`); otherwise `shader_fallbacks = 0`.

- **Minimal dependencies (8 crates):** `async-channel`, `glow`, `gtk4`, `gtk4-layer-shell`, `libc`, `roxmltree`, `serde`, `serde_json`.

---

## Quick Start

### 1. Dependencies (Arch / CachyOS)

| Package | Role | Scope |
| :--- | :--- | :--- |
| `gtk4` | Core GUI toolkit (`v4_12`) | Build & Runtime |
| `gtk4-layer-shell` | Wayland layer-shell integration | Build & Runtime |
| `libxml2` (`xmllint`) | XML Schema validation against `shellie.xsd` | Build / CI / Dev |
| `wl-clipboard` | Clipboard history watcher & copy (`wl-paste`/`wl-copy`) | Runtime |
| `imagemagick` | Wallpaper thumbnail generation (`magick`) | Runtime |
| `awww` | Wallpaper transition daemon | Runtime |
| `curl` | Hardened remote MPRIS album art fetching | Runtime (optional) |
| `libpulse` / `pipewire-pulse` (`pactl`) | Audio & microphone control | Runtime |
| `networkmanager` (`nmcli`) | Wi-Fi status, scan, connect | Runtime |
| `upower`, `bluez` | Battery & Bluetooth D-Bus controllers | Runtime |
| `power-profiles-daemon` | Power profile switching | Runtime (optional) |
| `hyprlock` / `swaylock` | Screen lock (`lock_command`) | Runtime (optional) |
| `git` | Installing community presets (`preset install`) | Runtime (optional) |

```bash
sudo pacman -S gtk4 gtk4-layer-shell libxml2 wl-clipboard imagemagick awww curl libpulse networkmanager upower bluez
```

### 2. Build & Install

```bash
git clone https://github.com/inouerakan/shellie.git
cd shellie
cargo build --release

mkdir -p ~/.local/bin
install -m 755 target/release/shellie ~/.local/bin/shellie
```

*(Optional offline rebuild when crates are already cached: `cargo build --release --offline`.)*

Launch `shellie` once and it will automatically seed all 20 default files into `~/.config/shellie/` (`shell.preset` reports `"default"` when running Cold Start directly).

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
# Runtime & toggles (supports built-in & custom overlay-group names)
shellie
shellie toggle <bar|wallpaper|wifi|clipboard|screenshot|control-center|bluetooth|session|launcher|notifications|custom-name>
shellie audio <up|down|mute|mic-mute>
shellie brightness <up|down>
shellie media <toggle|next|prev>
shellie session lock
shellie reload

# Templates, config & diagnostics
shellie config dump
shellie template diff [file]
shellie template reset [file]       # creates .bak; omits colors.css unless explicitly named
shellie validate [path]                 # checks XML, expressions, CSS001..003, XML001, GLSL, PERF001..006 & SEC001
shellie inspect [--watch|--perf]        # --perf splits window_subs (shell/widgets) and internal_subs
shellie inspect --tree [window]         # dumps mounted widget tree, classes, alloc, and LayoutBin constraints
shellie eval <expr>
shellie dispatch <action-expr>

# Presets (never overwrites ~/.config/shellie/colors.css)
shellie preset --help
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

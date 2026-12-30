<div align="center">

# ashell

**A lightweight, native Wayland desktop shell built for [Niri](https://github.com/YaLTeR/niri).**

![Status](https://img.shields.io/badge/status-active%20development-E5DA8A?style=flat-square&labelColor=1C1B1F)
![Built with Rust](https://img.shields.io/badge/Rust-GTK4-B3D7E4?style=flat-square&labelColor=1C1B1F)
![Compositor](https://img.shields.io/badge/Wayland-Niri-C2D6AE?style=flat-square&labelColor=1C1B1F)
![License](https://img.shields.io/badge/license-MIT-F2EEF1?style=flat-square&labelColor=1C1B1F)

<!-- Replace with your desktop screenshot or short demo GIF -->
<!-- ![ashell preview](assets/preview.png) -->

</div>

> [!NOTE]
> **`ashell` is currently in active early development.** Features, configuration formats, and defaults may evolve as the project grows toward a fully customizable shell engine.

---

## Overview

`ashell` is a fast, minimal desktop shell designed from the ground up for Niri users who want a cohesive, modern aesthetic without sacrificing system resources.

- **Lightweight & Native** — Written in Rust and GTK4 with a strictly event-driven design for near-zero idle CPU usage and minimal memory footprint.
- **Soft Pastel Bento Aesthetic** — Clean surfaces, soft rounded cards, and readable contrast that look sharp out of the box without relying on heavy blur effects.
- **Live Customization** — Tweak layout, colors, and styling on the fly with instant hot-reload via `config.json` and `style.css`.
- **Keyboard & Wayland First** — Built to pair naturally with Niri keybinds through fast single-instance CLI commands.

---

## Current Features

- **Status Bar** — Niri workspaces, active window title, clock & date, system tray, and custom script modules.
- **Control Center** — Volume, microphone, brightness sliders, power profiles, and media controls.
- **Quick Panels** — Top-slide dropdowns for Wi-Fi, Bluetooth, Wallpaper Picker, Clipboard History, Screenshot, and Session/Power actions.
- **App Launcher** — Fast keyboard-driven application search with frecency ranking.
- **Notifications & OSD** — Built-in notification toasts, notification center with Do Not Disturb, and floating volume/brightness OSD.

---

## Getting Started

### Prerequisites (Arch / CachyOS)
Make sure you have Niri running along with the base runtime packages:
```bash
sudo pacman -S gtk4 gtk4-layer-shell networkmanager wl-clipboard pipewire-pulse upower bluez awww imagemagick
```
*(Optional: `power-profiles-daemon` for power mode switching, and `hyprlock` or `swaylock` for screen locking.)*

### Build & Install
```bash
git clone [https://github.com/inouerakan/ashell.git](https://github.com/inouerakan/ashell.git)
cd ashell
cargo build --release

mkdir -p ~/.local/bin ~/.config/ashell
cp target/release/ashell ~/.local/bin/ashell
cp style.css ~/.config/ashell/style.css
cp config.example.json ~/.config/ashell/config.json
```

### Run with Niri
Add `ashell` to your Niri startup config (`~/.config/niri/config.kdl`):
```kdl
spawn-at-startup "ashell"
```

You can also bind panels and controls directly to your preferred shortcuts:
```kdl
binds {
    Mod+Space { spawn "ashell" "toggle" "launcher"; }
    Mod+S     { spawn "ashell" "toggle" "control-center"; }
    Mod+N     { spawn "ashell" "toggle" "notifications"; }
    Mod+V     { spawn "ashell" "toggle" "clipboard"; }
}
```

---

## Roadmap

- [x] Core Status Bar & Niri IPC integration
- [x] Essential daily-driver panels (Wi-Fi, Bluetooth, Audio, Brightness, Media, Clipboard, Launcher, Notifications, Tray)
- [x] Live hot-reload theming (`config.json` & `style.css`)
- [ ] **Custom Animation Engine** — Spring physics, sliding indicators, and custom GLSL transitions inspired by Niri
- [ ] **Declarative Widget Engine** — Build custom modules and layouts using simple HTML-like markup
- [ ] **Shareable Presets** — Install and switch community-made layouts and themes effortlessly

---

## Contributing

Feedback, ideas, and bug reports are welcome! Since `ashell` is still evolving quickly, feel free to open an Issue first if you want to discuss a larger change or new feature.

## License

This project is licensed under the [MIT License](LICENSE).

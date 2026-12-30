mod anim;
mod audio;
mod bluetooth;
mod brightness;
mod clipboard;
mod config;
mod engine;
mod launcher;
mod media;
mod niri;
mod notifications;
mod power;
mod preset;
mod services;
mod tray;
mod ui;
mod util;
mod wallpaper;
mod wifi;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use async_channel::Sender;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

use audio::{AudioCommand, AudioEvent, AudioOsdKind};
use brightness::BrightnessController;
use config::{BarPosition, Config};
use media::{MediaAction, MediaController};
use notifications::NotifEvent;
use services::{ServiceKind, ServiceManager};
use ui::osd::{OsdKind, OsdWindow};
use ui::overlay::{OverlayCoordinator, OverlayId};

const APP_ID: &str = "com.ashell.bar";

type ApplyPresetFn = Rc<dyn Fn(&str, bool) -> Result<(), String>>;
type ReloadAllFn = Rc<dyn Fn()>;

struct AppState {
    window: gtk4::ApplicationWindow,
    bar: Rc<RefCell<Option<ui::StatusBar>>>,
    overlays: OverlayCoordinator,
    bus: engine::StateBus,
    #[allow(dead_code)]
    declarative: engine::DeclarativeHost,
    apply_preset: ApplyPresetFn,
    reload_all: ReloadAllFn,
    ensure_service: Rc<dyn Fn(ServiceKind)>,
    audio_tx: Sender<AudioCommand>,
    brightness: BrightnessController,
    media: MediaController,
    osd: OsdWindow,
    config: Rc<RefCell<Config>>,
}

fn main() -> glib::ExitCode {
    // Handle local CLI commands before GApplication D-Bus forwarding so output always
    // prints directly to the caller's terminal (and works offline when ashell isn't running).
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = try_handle_local_cli(&raw_args) {
        return code;
    }

    let app = gtk4::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    let state_cell: Rc<RefCell<Option<AppState>>> = Rc::new(RefCell::new(None));

    let state_for_activate = Rc::clone(&state_cell);
    app.connect_activate(move |app| {
        if let Some(existing) = app.active_window() {
            existing.present();
            return;
        }
        let state = build_ui(app);
        *state_for_activate.borrow_mut() = Some(state);
    });

    let state_for_cli = Rc::clone(&state_cell);
    app.connect_command_line(move |app, cmdline| {
        let args: Vec<String> = cmdline
            .arguments()
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();

        if args.len() <= 1 {
            app.activate();
            return glib::ExitCode::SUCCESS;
        }

        handle_cli(&args[1..], &state_for_cli)
    });

    app.run()
}

fn try_handle_local_cli(args: &[String]) -> Option<glib::ExitCode> {
    let cmd = args.first().map(String::as_str)?;
    let sub = args.get(1).map(String::as_str);

    match (cmd, sub) {
        ("validate", target) => Some(run_validate(target.map(Path::new))),
        ("inspect", flag) => {
            let watch = matches!(flag, Some("--watch" | "-w"));
            Some(engine::inspect::run_inspect_cli(watch))
        }
        ("config", Some("dump")) => {
            let cfg = Config::load();
            match cfg.to_pretty_json() {
                Ok(json) => {
                    println!("{json}");
                    Some(glib::ExitCode::SUCCESS)
                }
                Err(err) => {
                    eprintln!("ashell: gagal menserialisasi config: {err}");
                    Some(glib::ExitCode::FAILURE)
                }
            }
        }
        ("config", _) => {
            eprintln!("ashell: subcommand config tidak dikenal (pakai: ashell config dump)");
            Some(glib::ExitCode::FAILURE)
        }
        ("preset", Some("list")) => Some(run_preset_list()),
        ("preset", Some("init")) => {
            let Some(name) = args.get(2).map(String::as_str) else {
                eprintln!("ashell: pemakaian: ashell preset init <nama>");
                return Some(glib::ExitCode::FAILURE);
            };
            Some(run_preset_init(name))
        }
        ("preset", Some("install")) => Some(run_preset_install(&args[2..])),
        ("preset", Some("remove")) => {
            let Some(name) = args.get(2).map(String::as_str) else {
                eprintln!("ashell: pemakaian: ashell preset remove <nama>");
                return Some(glib::ExitCode::FAILURE);
            };
            if engine::inspect::inspect_socket_path().exists() {
                None
            } else {
                Some(run_preset_remove_local(name))
            }
        }
        ("preset", Some("trust")) => {
            let Some(name) = args.get(2).map(String::as_str) else {
                eprintln!("ashell: pemakaian: ashell preset trust <nama>");
                return Some(glib::ExitCode::FAILURE);
            };
            let code = run_preset_trust(name);
            if code == glib::ExitCode::SUCCESS && engine::inspect::inspect_socket_path().exists() {
                None
            } else {
                Some(code)
            }
        }
        ("preset", Some("use")) => {
            let Some(name) = args.get(2).map(String::as_str) else {
                eprintln!("ashell: pemakaian: ashell preset use <nama>");
                return Some(glib::ExitCode::FAILURE);
            };
            // Always validate locally first so broken presets fail fast in the caller's terminal.
            let loaded = match preset::load_preset_with_options(name, false) {
                Ok(l) => l,
                Err(errors) => {
                    eprintln!("ashell: gagal memuat preset '{name}':");
                    for err in errors {
                        eprintln!("  - {err}");
                    }
                    return Some(glib::ExitCode::FAILURE);
                }
            };
            let audit = preset::trust::audit_preset_commands(&loaded.bundle);
            let hash = preset::trust::compute_preset_hash(loaded.root_dir.as_deref(), &loaded.bundle);
            if !audit.is_empty()
                && loaded.root_dir.is_some()
                && loaded.manifest.name != preset::BUILTIN_PRESET_NAME
                && !preset::trust::is_preset_trusted(&loaded.manifest.name, &hash)
            {
                print_audit_entries(&loaded.manifest.name, &audit);
                eprintln!(
                    "ashell: eksekusi <source>/shell.spawn akan diblokir sampai Anda menjalankan `ashell preset trust {}`",
                    loaded.manifest.name
                );
            }
            // If no live instance is running, persist preset choice cleanly without launching UI.
            if !engine::inspect::inspect_socket_path().exists() {
                return match preset::save_preset_name(name) {
                    Ok(()) => {
                        println!(
                            "ashell: preset '{name}' disimpan (akan aktif saat ashell dijalankan)"
                        );
                        Some(glib::ExitCode::SUCCESS)
                    }
                    Err(err) => {
                        eprintln!("ashell: {err}");
                        Some(glib::ExitCode::FAILURE)
                    }
                };
            }
            // Live instance is active -> forward to GApplication for atomic hot-reload!
            None
        }
        ("preset", _) => {
            eprintln!(
                "ashell: subcommand preset tidak dikenal (pakai: ashell preset list | use <nama> | init <nama> | install <git-url> [nama] [--trust] | remove <nama> | trust <nama>)"
            );
            Some(glib::ExitCode::FAILURE)
        }
        _ => None,
    }
}

fn run_preset_list() -> glib::ExitCode {
    let cfg = Config::load();
    let active = preset::resolve_active_preset_name(&cfg);
    let presets = preset::list_presets(&active);
    println!("Daftar preset ashell (aktif: {active}):");
    for item in presets {
        let mark = if item.is_active { "*" } else { " " };
        let src = match item.origin {
            preset::PresetOrigin::BuiltIn => "built-in".to_owned(),
            preset::PresetOrigin::UserDir(p) => p.display().to_string(),
        };
        println!(
            "  {mark} {:<18} v{:<6} {} [{}]",
            item.manifest.name, item.manifest.version, item.manifest.display_name, src
        );
        if !item.manifest.description.is_empty() {
            println!("      {}", item.manifest.description);
        }
    }
    glib::ExitCode::SUCCESS
}

fn run_preset_init(name: &str) -> glib::ExitCode {
    let valid = match preset::validate_preset_name(name) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("ashell: {err}");
            return glib::ExitCode::FAILURE;
        }
    };
    let target = preset::presets_root_dir().join(&valid);
    match preset::scaffold_preset(&target, &valid) {
        Ok(()) => {
            println!("ashell: preset '{valid}' berhasil dibuat di {}", target.display());
            println!("  Gunakan perintah:");
            println!("    ashell validate {}", target.display());
            println!("    ashell preset use {valid}");
            glib::ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("ashell: {err}");
            glib::ExitCode::FAILURE
        }
    }
}

fn print_audit_entries(name: &str, entries: &[preset::trust::CommandAuditEntry]) {
    eprintln!(
        "ashell: audit keamanan preset '{name}' menemukan {} perintah eksternal:",
        entries.len()
    );
    for entry in entries {
        eprintln!(
            "  - [{}] {} => {}",
            entry.kind.as_str(),
            entry.origin,
            entry.command
        );
    }
}

fn prompt_yes_no(question: &str) -> bool {
    use std::io::{IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return false;
    }
    print!("{question} [y/N]: ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn run_preset_install(args: &[String]) -> glib::ExitCode {
    let mut trust_now = false;
    let mut positional: Vec<&str> = Vec::new();
    for arg in args {
        if arg == "--trust" {
            trust_now = true;
        } else {
            positional.push(arg.as_str());
        }
    }
    let Some(url) = positional.first().copied() else {
        eprintln!("ashell: pemakaian: ashell preset install <git-url> [nama] [--trust]");
        return glib::ExitCode::FAILURE;
    };
    let custom_name = positional.get(1).copied();

    match preset::install_preset_from_git(url, custom_name) {
        Ok(installed) => {
            println!(
                "ashell: preset '{}' terpasang di {}",
                installed.name,
                installed.path.display()
            );
            if !installed.audit_entries.is_empty() {
                print_audit_entries(&installed.name, &installed.audit_entries);
                let approved = trust_now
                    || prompt_yes_no("Percayai dan izinkan perintah eksternal preset ini?");
                if approved {
                    if let Err(err) =
                        preset::trust::trust_preset_hash(&installed.name, &installed.hash)
                    {
                        eprintln!("ashell: {err}");
                        return glib::ExitCode::FAILURE;
                    }
                    println!("ashell: preset '{}' ditandai trusted", installed.name);
                } else {
                    println!(
                        "ashell: preset dipasang tanpa trust (visual aktif, perintah diblokir). Jalankan `ashell preset trust {}` untuk menyetujui.",
                        installed.name
                    );
                }
            }
            glib::ExitCode::SUCCESS
        }
        Err(errors) => {
            eprintln!("ashell: gagal install preset:");
            for err in errors {
                eprintln!("  - {err}");
            }
            glib::ExitCode::FAILURE
        }
    }
}

fn run_preset_remove_local(name: &str) -> glib::ExitCode {
    match preset::remove_preset(name) {
        Ok(was_active) => {
            println!("ashell: preset '{name}' dihapus");
            if was_active {
                println!(
                    "ashell: preset aktif dikembalikan ke '{}'",
                    preset::BUILTIN_PRESET_NAME
                );
            }
            glib::ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("ashell: {err}");
            glib::ExitCode::FAILURE
        }
    }
}

fn run_preset_trust(name: &str) -> glib::ExitCode {
    let loaded = match preset::load_preset_with_options(name, false) {
        Ok(l) => l,
        Err(errors) => {
            eprintln!("ashell: gagal memuat preset '{name}':");
            for err in errors {
                eprintln!("  - {err}");
            }
            return glib::ExitCode::FAILURE;
        }
    };
    let audit = preset::trust::audit_preset_commands(&loaded.bundle);
    if !audit.is_empty() {
        print_audit_entries(&loaded.manifest.name, &audit);
    }
    let hash = preset::trust::compute_preset_hash(loaded.root_dir.as_deref(), &loaded.bundle);
    match preset::trust::trust_preset_hash(&loaded.manifest.name, &hash) {
        Ok(()) => {
            println!(
                "ashell: preset '{}' ditandai trusted (hash: {hash})",
                loaded.manifest.name
            );
            glib::ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("ashell: {err}");
            glib::ExitCode::FAILURE
        }
    }
}

fn run_validate(path: Option<&Path>) -> glib::ExitCode {
    let report = preset::validate_target(path);
    if report.errors.is_empty() {
        println!(
            "ashell: validasi OK ({} komponen, {} file widget, {} shader, {} source, services: [{}])",
            report.components,
            report.widgets,
            report.shaders,
            report.sources,
            report.namespaces.join(", ")
        );
        glib::ExitCode::SUCCESS
    } else {
        eprintln!("ashell: validasi gagal ({} error):", report.errors.len());
        for err in report.errors {
            eprintln!("  - {err}");
        }
        glib::ExitCode::FAILURE
    }
}

fn handle_cli(args: &[String], state_cell: &Rc<RefCell<Option<AppState>>>) -> glib::ExitCode {
    let Some(cmd) = args.first().map(String::as_str) else {
        return glib::ExitCode::SUCCESS;
    };
    let sub = args.get(1).map(String::as_str);

    if cmd == "validate" {
        return run_validate(sub.map(Path::new));
    }

    let guard = state_cell.borrow();
    let Some(state) = guard.as_ref() else {
        eprintln!("ashell: instance belum berjalan; jalankan `ashell` terlebih dahulu");
        return glib::ExitCode::FAILURE;
    };

    match (cmd, sub) {
        ("toggle", Some("bar")) => {
            let win = state.window.clone();
            drop(guard);
            win.set_visible(!win.is_visible());
            glib::ExitCode::SUCCESS
        }
        ("toggle", Some(name)) => {
            let Some(overlay_id) = OverlayId::from_name(name) else {
                eprintln!(
                    "ashell: target toggle tidak dikenal '{name}' (pakai: wallpaper | wifi | clipboard | screenshot | control-center | bluetooth | session | launcher | notifications | bar)"
                );
                return glib::ExitCode::FAILURE;
            };

            let bar_height = state
                .bar
                .borrow()
                .as_ref()
                .map_or(0, |b| b.widget().height());
            let overlays = state.overlays.clone();
            let ensure = Rc::clone(&state.ensure_service);
            drop(guard);
            wake_services_for_overlay(&ensure, overlay_id);
            overlays.toggle(overlay_id, bar_height);
            glib::ExitCode::SUCCESS
        }
        ("audio", Some(action)) => {
            let step = state.config.borrow().panels.control_center.audio_step_percent;
            let audio_tx = state.audio_tx.clone();
            let ensure = Rc::clone(&state.ensure_service);
            drop(guard);
            ensure(ServiceKind::Audio);
            let msg = match action {
                "up" => Some(AudioCommand::StepVolume {
                    delta: step,
                    show_osd: true,
                }),
                "down" => Some(AudioCommand::StepVolume {
                    delta: -step,
                    show_osd: true,
                }),
                "mute" => Some(AudioCommand::ToggleMute { show_osd: true }),
                "mic-mute" => Some(AudioCommand::ToggleMicMute { show_osd: true }),
                _ => None,
            };
            if let Some(m) = msg {
                let _ = audio_tx.send_blocking(m);
                glib::ExitCode::SUCCESS
            } else {
                eprintln!("ashell: subcommand audio tidak dikenal '{action}' (up | down | mute | mic-mute)");
                glib::ExitCode::FAILURE
            }
        }
        ("brightness", Some(action)) => {
            let step = state.config.borrow().panels.control_center.brightness_step_percent;
            let brightness = state.brightness.clone();
            let osd = state.osd.clone();
            let ensure = Rc::clone(&state.ensure_service);
            drop(guard);
            ensure(ServiceKind::Brightness);
            let delta = match action {
                "up" => Some(step),
                "down" => Some(-step),
                _ => None,
            };
            if let Some(d) = delta {
                if let Some(pct) = brightness.step_percent(d) {
                    osd.show(OsdKind::Brightness, pct, false);
                }
                glib::ExitCode::SUCCESS
            } else {
                eprintln!("ashell: subcommand brightness tidak dikenal '{action}' (up | down)");
                glib::ExitCode::FAILURE
            }
        }
        ("media", Some(action)) => {
            let media = state.media.clone();
            let ensure = Rc::clone(&state.ensure_service);
            drop(guard);
            ensure(ServiceKind::Media);
            let act = match action {
                "toggle" => Some(MediaAction::PlayPause),
                "next" => Some(MediaAction::Next),
                "prev" => Some(MediaAction::Previous),
                _ => None,
            };
            if let Some(a) = act {
                media.action(a);
                glib::ExitCode::SUCCESS
            } else {
                eprintln!("ashell: subcommand media tidak dikenal '{action}' (toggle | next | prev)");
                glib::ExitCode::FAILURE
            }
        }
        ("session", Some("lock")) => {
            let lock_cmd = state.config.borrow().panels.session.lock_command.clone();
            drop(guard);
            ui::session_panel::run_lock_command(&lock_cmd);
            glib::ExitCode::SUCCESS
        }
        ("preset", Some("use")) => {
            let Some(name) = args.get(2).map(String::as_str) else {
                eprintln!("ashell: pemakaian: ashell preset use <nama>");
                return glib::ExitCode::FAILURE;
            };
            let apply_preset = Rc::clone(&state.apply_preset);
            drop(guard);
            match apply_preset(name, true) {
                Ok(()) => glib::ExitCode::SUCCESS,
                Err(_) => glib::ExitCode::FAILURE,
            }
        }
        ("preset", Some("remove")) => {
            let Some(name) = args.get(2).map(String::as_str) else {
                eprintln!("ashell: pemakaian: ashell preset remove <nama>");
                return glib::ExitCode::FAILURE;
            };
            let apply_preset = Rc::clone(&state.apply_preset);
            drop(guard);
            match preset::remove_preset(name) {
                Ok(was_active) => {
                    if was_active {
                        let _ = apply_preset(preset::BUILTIN_PRESET_NAME, true);
                    }
                    glib::ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("ashell: {err}");
                    glib::ExitCode::FAILURE
                }
            }
        }
        ("preset", Some("trust")) => {
            let reload_all = Rc::clone(&state.reload_all);
            drop(guard);
            reload_all();
            glib::ExitCode::SUCCESS
        }
        ("reload", _) => {
            let reload_all = Rc::clone(&state.reload_all);
            drop(guard);
            reload_all();
            glib::ExitCode::SUCCESS
        }
        ("eval", Some(_)) => {
            let expr_src = args[1..].join(" ");
            let bus = state.bus.clone();
            drop(guard);
            match engine::Expr::parse(&expr_src)
                .and_then(|e| e.eval(&bus, &engine::EvalScope::empty()))
            {
                Ok(val) => {
                    println!("{val}");
                    glib::ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("ashell: {err}");
                    glib::ExitCode::FAILURE
                }
            }
        }
        ("dispatch", Some(_)) => {
            let expr_src = args[1..].join(" ");
            let bus = state.bus.clone();
            drop(guard);
            match engine::Expr::parse(&expr_src)
                .and_then(|e| e.exec(&bus, &engine::EvalScope::empty()))
            {
                Ok(_) => glib::ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("ashell: {err}");
                    glib::ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!(
                "ashell: argumen tidak dikenal: {args:?}\nPemakaian:\n  ashell\n  ashell toggle <wallpaper|wifi|clipboard|screenshot|control-center|bluetooth|session|launcher|notifications|bar>\n  ashell audio <up|down|mute|mic-mute>\n  ashell brightness <up|down>\n  ashell media <toggle|next|prev>\n  ashell session lock\n  ashell config dump\n  ashell preset <list|use <nama>|init <nama>|install <git-url> [nama] [--trust]|remove <nama>|trust <nama>>\n  ashell validate [path]\n  ashell inspect [--watch]\n  ashell reload\n  ashell eval <expr>\n  ashell dispatch <action-expr>"
            );
            glib::ExitCode::FAILURE
        }
    }
}

fn apply_bar_window_config(window: &gtk4::ApplicationWindow, bar: &config::BarConfig) {
    match bar.position {
        BarPosition::Top => {
            window.set_anchor(Edge::Top, true);
            window.set_anchor(Edge::Bottom, false);
        }
        BarPosition::Bottom => {
            window.set_anchor(Edge::Top, false);
            window.set_anchor(Edge::Bottom, true);
        }
    }
    let (mt, mb, ml, mr) = bar.effective_margins();
    window.set_margin(Edge::Top, mt);
    window.set_margin(Edge::Bottom, mb);
    window.set_margin(Edge::Left, ml);
    window.set_margin(Edge::Right, mr);
    if bar.exclusive_zone {
        window.auto_exclusive_zone_enable();
    } else {
        window.set_exclusive_zone(0);
    }
    window.set_visible(bar.enabled);
}

fn build_ui(app: &gtk4::Application) -> AppState {
    let initial_cfg = Config::load();
    let live_cfg = Rc::new(RefCell::new(initial_cfg.clone()));
    let css_monitor = ui::css::load_and_watch();
    let shader_monitors = anim::shader::watch_shader_dirs(|| {});
    let preset_css = ui::css::PresetCss::new();
    let theme_css = ui::css::ThemeCss::new(&initial_cfg);

    let (wp_worker, wp_lazy, wp_rx) =
        wallpaper::create_worker_lazy(initial_cfg.panels.wallpaper.clone());
    let wp_cmd_tx = wp_worker.cmd_tx.clone();
    let wp_lazy_cell = Rc::new(RefCell::new(Some(wp_lazy)));
    let wp_state = wallpaper::WallpaperState::load();
    let wp_restore_path = initial_cfg
        .panels
        .wallpaper
        .restore_on_startup
        .then(|| wp_state.current_wallpaper.clone())
        .flatten()
        .filter(|p| p.is_file());

    let (wifi_handle, wifi_rx) = wifi::create_wifi_lazy();
    let wifi_handle = Rc::new(wifi_handle);

    let (clipboard_handle, clipboard_rx) =
        clipboard::create_clipboard_lazy(initial_cfg.panels.clipboard.max_entries);
    let clipboard_handle = Rc::new(clipboard_handle);

    let (audio_handle, audio_rx) = audio::create_audio_lazy();
    let audio_handle = Rc::new(audio_handle);
    let audio_tx = audio_handle.cmd_tx.clone();

    let bar_cell: Rc<RefCell<Option<ui::StatusBar>>> = Rc::new(RefCell::new(None));
    let decl_cell: Rc<RefCell<Option<engine::DeclarativeHost>>> = Rc::new(RefCell::new(None));
    let inspect_cell: Rc<RefCell<Option<engine::InspectServer>>> = Rc::new(RefCell::new(None));
    let replaced_ref: Rc<RefCell<preset::ReplacedComponents>> =
        Rc::new(RefCell::new(preset::ReplacedComponents::default()));

    // Late-bound UI handles for D-Bus controllers so they update panels/bar seamlessly.
    let tray_host_cell: Rc<RefCell<Option<tray::TrayHost>>> = Rc::new(RefCell::new(None));

    // Ensure all background monitor subprocesses, sockets, and temp tray PNGs are cleaned up.
    {
        let wifi_sd = Rc::clone(&wifi_handle);
        let clip_sd = Rc::clone(&clipboard_handle);
        let audio_sd = Rc::clone(&audio_handle);
        let tray_sd = Rc::clone(&tray_host_cell);
        let bar_sd = Rc::clone(&bar_cell);
        let decl_sd = Rc::clone(&decl_cell);
        let inspect_sd = Rc::clone(&inspect_cell);
        app.connect_shutdown(move |_| {
            wifi_sd.shutdown();
            clip_sd.shutdown();
            audio_sd.shutdown();
            if let Some(tray) = tray_sd.borrow().as_ref() {
                tray.shutdown();
            }
            if let Some(bar) = bar_sd.borrow_mut().as_mut() {
                bar.shutdown_custom_modules();
            }
            if let Some(decl) = decl_sd.borrow().as_ref() {
                decl.shutdown();
            }
            if let Some(mut srv) = inspect_sd.borrow_mut().take() {
                srv.shutdown();
            }
        });
    }

    let bus = engine::StateBus::new();
    engine::bridge::publish_defaults(&bus);
    engine::bridge::publish_config(&bus, &initial_cfg);

    let overlays = OverlayCoordinator::new();
    {
        let bus_ov = bus.clone();
        overlays.add_change_listener(move |active| {
            engine::bridge::publish_overlay(&bus_ov, active);
        });
    }

    let osd = OsdWindow::new(app);
    osd.apply_config(&initial_cfg);

    // Late-bound UI handles for D-Bus controllers so they update panels/bar seamlessly.
    let cc_cell: Rc<RefCell<Option<ui::control_center::ControlCenterPanel>>> =
        Rc::new(RefCell::new(None));
    let bt_panel_cell: Rc<RefCell<Option<ui::bluetooth_panel::BluetoothPanel>>> =
        Rc::new(RefCell::new(None));
    let notif_panel_cell: Rc<RefCell<Option<ui::notification_center::NotificationCenterPanel>>> =
        Rc::new(RefCell::new(None));
    let toast_host_cell: Rc<RefCell<Option<ui::notification_toast::NotificationToastHost>>> =
        Rc::new(RefCell::new(None));

    let brightness = {
        let cc_ref = Rc::clone(&cc_cell);
        let bus_br = bus.clone();
        BrightnessController::new_lazy(move |state| {
            engine::bridge::publish_brightness(&bus_br, state);
            if let Some(cc) = cc_ref.borrow().as_ref() {
                cc.update_brightness(state);
            }
        })
    };

    let power = {
        let bar_ref = Rc::clone(&bar_cell);
        let cc_bat = Rc::clone(&cc_cell);
        let cc_prof = Rc::clone(&cc_cell);
        let bus_bat = bus.clone();
        let bus_prof = bus.clone();
        power::PowerController::new_lazy(
            move |bat| {
                engine::bridge::publish_battery(&bus_bat, bat);
                if let Some(bar) = bar_ref.borrow_mut().as_mut() {
                    bar.update_battery_status(bat);
                }
                if let Some(cc) = cc_bat.borrow().as_ref() {
                    cc.update_battery(bat);
                }
            },
            move |prof| {
                engine::bridge::publish_power_profiles(&bus_prof, prof);
                if let Some(cc) = cc_prof.borrow().as_ref() {
                    cc.update_power_profiles(prof);
                }
            },
        )
    };

    let media = {
        let cc_ref = Rc::clone(&cc_cell);
        let bus_med = bus.clone();
        let ctrl = MediaController::new_lazy(move |state| {
            engine::bridge::publish_media(&bus_med, state);
            if let Some(cc) = cc_ref.borrow().as_ref() {
                cc.update_media(state);
            }
        });
        ctrl.set_fetch_remote_art(initial_cfg.panels.control_center.fetch_remote_album_art);
        ctrl
    };

    let bluetooth = {
        let cc_ref = Rc::clone(&cc_cell);
        let bt_ref = Rc::clone(&bt_panel_cell);
        let bt_err = Rc::clone(&bt_panel_cell);
        let bus_bt = bus.clone();
        bluetooth::BluetoothController::new_lazy(
            move |state| {
                engine::bridge::publish_bluetooth(&bus_bt, state);
                if let Some(cc) = cc_ref.borrow().as_ref() {
                    cc.update_bluetooth(state);
                }
                if let Some(panel) = bt_ref.borrow().as_ref() {
                    panel.update_state(state);
                }
            },
            move |err| {
                if let Some(panel) = bt_err.borrow().as_ref() {
                    panel.show_error(err);
                }
            },
        )
    };

    let notif_daemon_cell: Rc<RefCell<Option<notifications::NotificationDaemon>>> =
        Rc::new(RefCell::new(None));
    let notif_daemon = {
        let bar_ref = Rc::clone(&bar_cell);
        let panel_ref = Rc::clone(&notif_panel_cell);
        let toast_ref = Rc::clone(&toast_host_cell);
        let daemon_ref = Rc::clone(&notif_daemon_cell);
        let bus_notif = bus.clone();
        notifications::NotificationDaemon::new(false, move |ev| {
            let (dnd, history) = daemon_ref
                .borrow()
                .as_ref()
                .map_or((false, Vec::new()), |d| (d.is_dnd(), d.history()));
            match ev {
                NotifEvent::Received {
                    notif,
                    show_toast,
                    unread,
                } => {
                    engine::bridge::publish_notifications(&bus_notif, unread, dnd, &history);
                    if let Some(bar) = bar_ref.borrow_mut().as_mut() {
                        bar.update_notifications_unread(unread, dnd);
                    }
                    if show_toast
                        && let Some(toast) = toast_ref.borrow().as_ref()
                    {
                        toast.push(&notif);
                    }
                    if let Some(panel) = panel_ref.borrow().as_ref() {
                        panel.refresh_if_open();
                    }
                }
                NotifEvent::Closed { id, unread } => {
                    engine::bridge::publish_notifications(&bus_notif, unread, dnd, &history);
                    if let Some(bar) = bar_ref.borrow_mut().as_mut() {
                        bar.update_notifications_unread(unread, dnd);
                    }
                    if let Some(toast) = toast_ref.borrow().as_ref() {
                        toast.remove_toast(id);
                    }
                    if let Some(panel) = panel_ref.borrow().as_ref() {
                        panel.refresh_if_open();
                    }
                }
                NotifEvent::HistoryChanged { unread } => {
                    engine::bridge::publish_notifications(&bus_notif, unread, dnd, &history);
                    if let Some(bar) = bar_ref.borrow_mut().as_mut() {
                        bar.update_notifications_unread(unread, dnd);
                    }
                    if let Some(panel) = panel_ref.borrow().as_ref() {
                        panel.refresh_if_open();
                    }
                }
            }
        })
    };
    *notif_daemon_cell.borrow_mut() = Some(notif_daemon.clone());
    if initial_cfg.panels.notifications.dnd_on_startup {
        notif_daemon.set_dnd(true);
    }

    let tray_host = {
        let bar_ref = Rc::clone(&bar_cell);
        let host_ref = Rc::clone(&tray_host_cell);
        let bus_tray = bus.clone();
        tray::TrayHost::new(false, move |items| {
            engine::bridge::publish_tray(&bus_tray, items);
            let Some(host) = host_ref.borrow().clone() else {
                return;
            };
            if let Some(bar) = bar_ref.borrow_mut().as_mut() {
                bar.update_tray_items(items, &host);
            }
        })
    };
    *tray_host_cell.borrow_mut() = Some(tray_host.clone());

    // Instantiate all overlay panels
    let picker = {
        let bar_for_open = Rc::clone(&bar_cell);
        let overlays_for_wp = overlays.clone();
        ui::wallpaper_picker::WallpaperPicker::new(app, wp_worker, wp_state, move |open| {
            if !open {
                overlays_for_wp.notify_closed(OverlayId::Wallpaper);
            }
            if let Some(bar) = bar_for_open.borrow().as_ref() {
                bar.set_wallpaper_open(open);
            }
        })
    };
    picker.apply_config(&initial_cfg);

    let wifi_panel = {
        let bar_for_open = Rc::clone(&bar_cell);
        let overlays_for_wifi = overlays.clone();
        ui::wifi_panel::WifiPanel::new(app, &wifi_handle, move |open| {
            if !open {
                overlays_for_wifi.notify_closed(OverlayId::Wifi);
            }
            if let Some(bar) = bar_for_open.borrow().as_ref() {
                bar.set_wifi_open(open);
            }
        })
    };
    wifi_panel.apply_config(&initial_cfg);

    let clipboard_panel = {
        let bar_for_open = Rc::clone(&bar_cell);
        let overlays_for_clip = overlays.clone();
        ui::clipboard_panel::ClipboardPanel::new(
            app,
            clipboard_handle.cmd_tx.clone(),
            move |open| {
                if !open {
                    overlays_for_clip.notify_closed(OverlayId::Clipboard);
                }
                if let Some(bar) = bar_for_open.borrow().as_ref() {
                    bar.set_clipboard_open(open);
                }
            },
        )
    };
    clipboard_panel.apply_config(&initial_cfg);

    let screenshot_panel = {
        let bar_for_open = Rc::clone(&bar_cell);
        let overlays_for_shot = overlays.clone();
        ui::screenshot_panel::ScreenshotPanel::new(app, move |open| {
            if !open {
                overlays_for_shot.notify_closed(OverlayId::Screenshot);
            }
            if let Some(bar) = bar_for_open.borrow().as_ref() {
                bar.set_screenshot_open(open);
            }
        })
    };
    screenshot_panel.apply_config(&initial_cfg);

    let make_open_overlay = |id: OverlayId| {
        let ov = overlays.clone();
        let bc = Rc::clone(&bar_cell);
        move || {
            let h = bc.borrow().as_ref().map_or(0, |b| b.widget().height());
            ov.open(id, h);
        }
    };

    let control_center = {
        let bar_for_open = Rc::clone(&bar_cell);
        let overlays_for_cc = overlays.clone();
        ui::control_center::ControlCenterPanel::new(
            app,
            audio_tx.clone(),
            brightness.clone(),
            power.clone(),
            media.clone(),
            make_open_overlay(OverlayId::Wifi),
            make_open_overlay(OverlayId::Bluetooth),
            make_open_overlay(OverlayId::Session),
            move |open| {
                if !open {
                    overlays_for_cc.notify_closed(OverlayId::ControlCenter);
                }
                if let Some(bar) = bar_for_open.borrow().as_ref() {
                    bar.set_control_center_open(open);
                }
            },
        )
    };
    control_center.apply_config(&initial_cfg);
    control_center.update_brightness(&brightness.state());
    *cc_cell.borrow_mut() = Some(control_center.clone());

    let bluetooth_panel = {
        let bar_for_open = Rc::clone(&bar_cell);
        let overlays_for_bt = overlays.clone();
        ui::bluetooth_panel::BluetoothPanel::new(app, bluetooth.clone(), move |open| {
            if !open {
                overlays_for_bt.notify_closed(OverlayId::Bluetooth);
            }
            if let Some(bar) = bar_for_open.borrow().as_ref() {
                bar.set_bluetooth_open(open);
            }
        })
    };
    bluetooth_panel.apply_config(&initial_cfg);
    *bt_panel_cell.borrow_mut() = Some(bluetooth_panel.clone());

    let session_panel = {
        let bar_for_open = Rc::clone(&bar_cell);
        let overlays_for_sess = overlays.clone();
        ui::session_panel::SessionPanel::new(app, move |open| {
            if !open {
                overlays_for_sess.notify_closed(OverlayId::Session);
            }
            if let Some(bar) = bar_for_open.borrow().as_ref() {
                bar.set_session_open(open);
            }
        })
    };
    session_panel.apply_config(&initial_cfg);

    let launcher_panel = {
        let overlays_for_launch = overlays.clone();
        ui::launcher_panel::LauncherPanel::new(app, move |open| {
            if !open {
                overlays_for_launch.notify_closed(OverlayId::Launcher);
            }
        })
    };
    launcher_panel.apply_config(&initial_cfg);

    let toast_host = ui::notification_toast::NotificationToastHost::new(app, notif_daemon.clone());
    toast_host.apply_config(&initial_cfg);
    *toast_host_cell.borrow_mut() = Some(toast_host.clone());

    let notif_panel = {
        let bar_for_open = Rc::clone(&bar_cell);
        let overlays_for_notif = overlays.clone();
        ui::notification_center::NotificationCenterPanel::new(app, notif_daemon.clone(), move |open| {
            if !open {
                overlays_for_notif.notify_closed(OverlayId::Notifications);
            }
            if let Some(bar) = bar_for_open.borrow().as_ref() {
                bar.set_notifications_open(open);
            }
        })
    };
    notif_panel.apply_config(&initial_cfg);
    *notif_panel_cell.borrow_mut() = Some(notif_panel.clone());

    // Register all panels in OverlayCoordinator so only 1 opens at a time
    register_panel(&overlays, OverlayId::Wallpaper, &picker, |p, h| p.open(h), |p| p.close());
    register_panel(&overlays, OverlayId::Wifi, &wifi_panel, |p, h| p.open(h), |p| p.close());
    register_panel(&overlays, OverlayId::Clipboard, &clipboard_panel, |p, h| p.open(h), |p| p.close());
    register_panel(&overlays, OverlayId::Screenshot, &screenshot_panel, |p, h| p.open(h), |p| p.close());
    register_panel(&overlays, OverlayId::ControlCenter, &control_center, |p, h| p.open(h), |p| p.close());
    register_panel(&overlays, OverlayId::Bluetooth, &bluetooth_panel, |p, h| p.open(h), |p| p.close());
    register_panel(&overlays, OverlayId::Session, &session_panel, |p, h| p.open(h), |p| p.close());
    register_panel(&overlays, OverlayId::Launcher, &launcher_panel, |p, h| p.open(h), |p| p.close());
    register_panel(&overlays, OverlayId::Notifications, &notif_panel, |p, h| p.open(h), |p| p.close());

    // Wire true lazy activation for all 10 optional backends via `ServiceManager`.
    let service_mgr: Rc<RefCell<ServiceManager>> = Rc::new(RefCell::new(ServiceManager::new()));
    {
        let mut sm = service_mgr.borrow_mut();
        let wifi_s = Rc::clone(&wifi_handle);
        sm.register(ServiceKind::Wifi, move || wifi_s.start());
        let bt_s = bluetooth.clone();
        sm.register(ServiceKind::Bluetooth, move || bt_s.start());
        let audio_s = Rc::clone(&audio_handle);
        sm.register(ServiceKind::Audio, move || audio_s.start());
        let br_s = brightness.clone();
        sm.register(ServiceKind::Brightness, move || br_s.start());
        let pwr_s = power.clone();
        sm.register(ServiceKind::Power, move || pwr_s.start());
        let med_s = media.clone();
        sm.register(ServiceKind::Media, move || med_s.start());
        let clip_s = Rc::clone(&clipboard_handle);
        sm.register(ServiceKind::Clipboard, move || clip_s.start());
        let notif_s = notif_daemon.clone();
        sm.register(ServiceKind::Notifications, move || notif_s.start());
        let tray_s = tray_host.clone();
        sm.register(ServiceKind::Tray, move || tray_s.start());
        let wp_lazy_s = Rc::clone(&wp_lazy_cell);
        let wp_tx_s = wp_cmd_tx.clone();
        let wp_restore_s = wp_restore_path.clone();
        sm.register(ServiceKind::Wallpaper, move || {
            if let Some(lazy) = wp_lazy_s.borrow_mut().take() {
                lazy.start();
                if let Some(ref path) = wp_restore_s {
                    let _ = wp_tx_s.send_blocking(wallpaper::PickerCommand::ApplyWallpaper {
                        path: path.clone(),
                        report_error: false,
                    });
                }
            }
        });
    }
    let ensure_service: Rc<dyn Fn(ServiceKind)> = {
        let sm = Rc::clone(&service_mgr);
        Rc::new(move |kind| {
            sm.borrow_mut().ensure_active(kind);
        })
    };

    let make_toggle = |id: OverlayId| -> Box<dyn Fn()> {
        let ov = overlays.clone();
        let bc = Rc::clone(&bar_cell);
        let ens = Rc::clone(&ensure_service);
        Box::new(move || {
            wake_services_for_overlay(&ens, id);
            let h = bc.borrow().as_ref().map_or(0, |b| b.widget().height());
            ov.toggle(id, h);
        })
    };

    let on_toggle_overlay: Rc<dyn Fn(OverlayId)> = {
        let ov = overlays.clone();
        let bc = Rc::clone(&bar_cell);
        let ens = Rc::clone(&ensure_service);
        Rc::new(move |id| {
            wake_services_for_overlay(&ens, id);
            let h = bc.borrow().as_ref().map_or(0, |b| b.widget().height());
            ov.toggle(id, h);
        })
    };
    let on_scroll_audio: Rc<dyn Fn(i8)> = {
        let tx = audio_tx.clone();
        let ens = Rc::clone(&ensure_service);
        Rc::new(move |delta| {
            ens(ServiceKind::Audio);
            let _ = tx.send_blocking(AudioCommand::StepVolume {
                delta,
                show_osd: true,
            });
        })
    };

    let bar = ui::StatusBar::new(
        &initial_cfg,
        ui::BarCallbacks {
            on_toggle_wallpaper: make_toggle(OverlayId::Wallpaper),
            on_toggle_screenshot: make_toggle(OverlayId::Screenshot),
            on_toggle_clipboard: make_toggle(OverlayId::Clipboard),
            on_toggle_notifications: make_toggle(OverlayId::Notifications),
            on_toggle_control_center: make_toggle(OverlayId::ControlCenter),
            on_toggle_wifi: make_toggle(OverlayId::Wifi),
            on_toggle_bluetooth: make_toggle(OverlayId::Bluetooth),
            on_toggle_session: make_toggle(OverlayId::Session),
            on_toggle_overlay,
            on_scroll_audio,
        },
    );
    {
        let bus_clock = bus.clone();
        bar.set_clock_listener(move |snap| {
            engine::bridge::publish_clock(&bus_clock, snap);
        });
    }

    let window = gtk4::ApplicationWindow::builder()
        .application(app)
        .title("ashell")
        .css_classes(["ashell-window"])
        .child(bar.widget())
        .build();

    // Configure layer-shell before the window is realized/presented.
    window.init_layer_shell();
    window.set_namespace(Some("ashell"));
    window.set_layer(Layer::Top);
    window.set_anchor(Edge::Left, true);
    window.set_anchor(Edge::Right, true);
    apply_bar_window_config(&window, &initial_cfg.bar);
    window.set_keyboard_mode(KeyboardMode::None);
    window.auto_exclusive_zone_enable();

    *bar_cell.borrow_mut() = Some(bar);

    {
        let bar_for_h = Rc::clone(&bar_cell);
        engine::bridge::register_default_actions(
            &bus,
            engine::bridge::ActionDeps {
                bar_window: window.clone(),
                bar_height: Rc::new(move || {
                    bar_for_h
                        .borrow()
                        .as_ref()
                        .map_or(0, |b| b.widget().height())
                }),
                overlays: overlays.clone(),
                audio_tx: audio_tx.clone(),
                brightness: brightness.clone(),
                wifi: Rc::clone(&wifi_handle),
                bluetooth: bluetooth.clone(),
                power: power.clone(),
                media: media.clone(),
                notifications: notif_daemon.clone(),
                tray: tray_host.clone(),
                ensure_service: Rc::clone(&ensure_service),
                osd: osd.clone(),
                config: Rc::clone(&live_cfg),
            },
        );
    }

    let apply_ui_config: Rc<dyn Fn(&Config)> = {
        let win_cfg = window.clone();
        let bar_cfg = Rc::clone(&bar_cell);
        let live_cfg_ref = Rc::clone(&live_cfg);
        let replaced_cfg = Rc::clone(&replaced_ref);
        let theme_cfg = theme_css.clone();
        let picker_cfg = picker.clone();
        let wifi_cfg = wifi_panel.clone();
        let clip_cfg = clipboard_panel.clone();
        let shot_cfg = screenshot_panel.clone();
        let cc_cfg = control_center.clone();
        let bt_cfg = bluetooth_panel.clone();
        let sess_cfg = session_panel.clone();
        let launch_cfg = launcher_panel.clone();
        let notif_cfg = notif_panel.clone();
        let toast_cfg = toast_host.clone();
        let osd_cfg = osd.clone();
        let wp_tx_cfg = wp_cmd_tx.clone();
        let clip_tx_cfg = clipboard_handle.cmd_tx.clone();
        let media_cfg = media.clone();
        let bus_cfg = bus.clone();

        Rc::new(move |cfg: &Config| {
            *live_cfg_ref.borrow_mut() = cfg.clone();
            engine::bridge::publish_config(&bus_cfg, cfg);
            media_cfg.set_fetch_remote_art(cfg.panels.control_center.fetch_remote_album_art);
            theme_cfg.apply(cfg);
            let replaced = replaced_cfg.borrow().clone();
            if replaced.bar {
                win_cfg.set_exclusive_zone(0);
                win_cfg.set_visible(false);
            } else {
                apply_bar_window_config(&win_cfg, &cfg.bar);
                if let Some(bar) = bar_cfg.borrow_mut().as_mut() {
                    bar.apply_config(cfg);
                }
            }
            picker_cfg.apply_config(cfg);
            wifi_cfg.apply_config(cfg);
            clip_cfg.apply_config(cfg);
            shot_cfg.apply_config(cfg);
            cc_cfg.apply_config(cfg);
            bt_cfg.apply_config(cfg);
            sess_cfg.apply_config(cfg);
            launch_cfg.apply_config(cfg);
            notif_cfg.apply_config(cfg);
            toast_cfg.apply_config(cfg);
            toast_cfg.set_suppressed(replaced.toasts);
            osd_cfg.apply_config(cfg);
            osd_cfg.set_suppressed(replaced.osd);
            let _ = wp_tx_cfg.send_blocking(wallpaper::PickerCommand::UpdateConfig(
                cfg.panels.wallpaper.clone(),
            ));
            let _ = clip_tx_cfg.send_blocking(clipboard::ClipboardCommand::UpdateMaxEntries(
                cfg.panels.clipboard.max_entries,
            ));
        })
    };

    let active_preset_name = Rc::new(RefCell::new(preset::resolve_active_preset_name(
        &initial_cfg,
    )));
    let declarative = engine::DeclarativeHost::start(app, bus.clone(), Rc::clone(&live_cfg));
    *decl_cell.borrow_mut() = Some(declarative.clone());

    let apply_preset: ApplyPresetFn = {
        let active_name_ref = Rc::clone(&active_preset_name);
        let apply_cfg = Rc::clone(&apply_ui_config);
        let p_css = preset_css.clone();
        let decl = declarative.clone();
        let bus_p = bus.clone();
        let toast_err = toast_host.clone();
        let replaced_p = Rc::clone(&replaced_ref);
        let sm_p = Rc::clone(&service_mgr);
        let ov_p = overlays.clone();
        let bar_win_p = window.clone();

        Rc::new(move |name: &str, persist: bool| -> Result<(), String> {
            let load_user_widgets = Config::load().preset.load_user_widgets;
            match preset::load_preset_with_options(name, load_user_widgets) {
                Ok(loaded) => {
                    let mut effective_cfg = Config::load();
                    if let Some(preset_anim) = loaded.animations.clone() {
                        effective_cfg.animations = preset_anim;
                    }
                    let effective_mode = effective_cfg.preset.effective_mode(loaded.manifest.mode);
                    let replaced = preset::resolve_replaced_components(
                        &loaded.manifest,
                        &loaded.bundle,
                        effective_mode,
                    );
                    *replaced_p.borrow_mut() = replaced.clone();

                    for ov_id in [
                        OverlayId::Wallpaper,
                        OverlayId::Wifi,
                        OverlayId::Clipboard,
                        OverlayId::Screenshot,
                        OverlayId::ControlCenter,
                        OverlayId::Bluetooth,
                        OverlayId::Session,
                        OverlayId::Launcher,
                        OverlayId::Notifications,
                    ] {
                        ov_p.set_disabled(ov_id, replaced.is_overlay_replaced(ov_id));
                    }

                    let service_mask = services::resolve_service_mask(
                        effective_mode,
                        &replaced,
                        &loaded.bundle.service_plan,
                        &effective_cfg,
                    );
                    let started = sm_p.borrow_mut().ensure_mask(&service_mask);
                    if !started.is_empty() {
                        let names: Vec<&str> = started.iter().map(|k| k.as_str()).collect();
                        eprintln!("ashell: lazy services aktif -> [{}]", names.join(", "));
                    }

                    let audit = preset::trust::audit_preset_commands(&loaded.bundle);
                    let hash = preset::trust::compute_preset_hash(
                        loaded.root_dir.as_deref(),
                        &loaded.bundle,
                    );
                    let commands_allowed = preset::trust::commands_allowed_for_preset(
                        &loaded.manifest.name,
                        loaded.root_dir.as_deref(),
                        &hash,
                        &audit,
                        effective_cfg.preset.allow_untrusted_sources,
                    );
                    bus_p.set("shell.preset_trusted", commands_allowed);
                    if !commands_allowed {
                        print_audit_entries(&loaded.manifest.name, &audit);
                        eprintln!(
                            "ashell: preset '{}' dimuat secara visual, namun eksekusi perintah diblokir (jalankan `ashell preset trust {}`)",
                            loaded.manifest.name, loaded.manifest.name
                        );
                    }

                    anim::shader::builtins::set_preset_shader_dir(loaded.shader_dir.clone());
                    p_css.apply(loaded.style_css.as_deref());
                    apply_cfg(&effective_cfg);
                    if !replaced.bar && effective_cfg.bar.enabled && !bar_win_p.is_mapped() {
                        bar_win_p.present();
                    }
                    decl.apply_bundle_with_trust(loaded.bundle, loaded.watch_dirs, commands_allowed);
                    *active_name_ref.borrow_mut() = loaded.manifest.name.clone();
                    bus_p.set("shell.preset", loaded.manifest.name.as_str());
                    bus_p.set(
                        "shell.preset_mode",
                        match effective_mode {
                            config::PresetMode::Extend => "extend",
                            config::PresetMode::Override => "override",
                        },
                    );
                    if persist
                        && let Err(err) = preset::save_preset_name(&loaded.manifest.name)
                    {
                        eprintln!("ashell: {err}");
                    }
                    eprintln!(
                        "ashell: preset aktif -> {} (mode: {:?}, bar_replaced: {})",
                        loaded.manifest.name, effective_mode, replaced.bar
                    );
                    Ok(())
                }
                Err(errors) => {
                    let summary_err = errors
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "gagal memuat preset".to_owned());
                    eprintln!(
                        "ashell: gagal memuat preset '{name}' (mempertahankan tampilan terakhir yang valid):"
                    );
                    for err in &errors {
                        eprintln!("  - {err}");
                    }
                    toast_err.push(&notifications::Notification {
                        id: 0,
                        app_name: "ashell".to_owned(),
                        app_icon: "dialog-error-symbolic".to_owned(),
                        summary: format!("ashell reload error ({name})"),
                        body: summary_err.clone(),
                        urgency: 2,
                        expire_timeout_ms: 4500,
                        timestamp: 0,
                        actions: Vec::new(),
                    });
                    Err(summary_err)
                }
            }
        })
    };

    let reload_all: ReloadAllFn = {
        let active_ref = Rc::clone(&active_preset_name);
        let apply_p = Rc::clone(&apply_preset);
        Rc::new(move || {
            let current = active_ref.borrow().clone();
            let _ = apply_p(&current, false);
        })
    };

    {
        let reload_fs = Rc::clone(&reload_all);
        declarative.set_on_fs_change(move || reload_fs());
    }

    // Apply initial preset atomically (falls back smoothly to embedded `pastel-bento` on error).
    {
        let initial_preset = active_preset_name.borrow().clone();
        if apply_preset(&initial_preset, false).is_err()
            && initial_preset != preset::BUILTIN_PRESET_NAME
        {
            let _ = apply_preset(preset::BUILTIN_PRESET_NAME, false);
        }
    }

    let config_monitor = {
        let apply_cfg = Rc::clone(&apply_ui_config);
        let apply_p = Rc::clone(&apply_preset);
        let active_ref = Rc::clone(&active_preset_name);
        config::load_and_watch(move |cfg| {
            apply_cfg(&cfg);
            if let Some(ref target_preset) = cfg.preset.name
                && target_preset != &*active_ref.borrow()
            {
                let _ = apply_p(target_preset, false);
            }
        })
    };

    let (tx, rx) = async_channel::unbounded();
    niri::spawn_event_stream(tx);

    let bar_for_niri = Rc::clone(&bar_cell);
    let bus_for_niri = bus.clone();
    glib::spawn_future_local(async move {
        // Keep FileMonitors alive for the lifetime of the UI event loop.
        let _css_monitor = css_monitor;
        let _config_monitor = config_monitor;
        let _shader_monitors = shader_monitors;
        let mut niri_tracker = engine::bridge::NiriBusTracker::default();
        while let Ok(msg) = rx.recv().await {
            niri_tracker.apply_message(&bus_for_niri, &msg);
            if let Some(bar) = bar_for_niri.borrow_mut().as_mut() {
                bar.handle_message(msg);
            }
        }
    });

    let picker_for_events = picker.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = wp_rx.recv().await {
            picker_for_events.handle_event(event);
        }
    });

    let bar_for_wifi = Rc::clone(&bar_cell);
    let wifi_panel_for_events = wifi_panel.clone();
    let cc_for_wifi = control_center.clone();
    let bus_for_wifi = bus.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = wifi_rx.recv().await {
            match &event {
                wifi::WifiEvent::StatusChanged(status) => {
                    engine::bridge::publish_wifi_status(&bus_for_wifi, status);
                    if let Some(bar) = bar_for_wifi.borrow().as_ref() {
                        bar.update_wifi_status(status);
                    }
                    cc_for_wifi.update_wifi(status);
                }
                wifi::WifiEvent::NetworksUpdated { networks, .. } => {
                    engine::bridge::publish_wifi_networks(&bus_for_wifi, networks);
                }
                _ => {}
            }
            wifi_panel_for_events.handle_event(event);
        }
    });

    let clip_panel_for_events = clipboard_panel.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = clipboard_rx.recv().await {
            clip_panel_for_events.handle_event(event);
        }
    });

    let bar_for_audio = Rc::clone(&bar_cell);
    let cc_for_audio = control_center.clone();
    let osd_for_audio = osd.clone();
    let bus_for_audio = bus.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = audio_rx.recv().await {
            match event {
                AudioEvent::StateChanged(state) => {
                    engine::bridge::publish_audio(&bus_for_audio, &state);
                    if let Some(bar) = bar_for_audio.borrow().as_ref() {
                        bar.update_audio_status(&state);
                    }
                    cc_for_audio.update_audio(&state);
                }
                AudioEvent::OsdNotify { kind, value, muted } => {
                    let osd_kind = match kind {
                        AudioOsdKind::Output => OsdKind::Volume,
                        AudioOsdKind::Mic => OsdKind::Mic,
                    };
                    osd_for_audio.show(osd_kind, value, muted);
                }
            }
        }
    });

    {
        let reload_act = Rc::clone(&reload_all);
        bus.register_action("shell.reload", move |_| {
            reload_act();
        });
    }
    {
        let preset_act = Rc::clone(&apply_preset);
        bus.register_action_checked("shell.preset", move |args| {
            let name = args
                .first()
                .and_then(engine::Value::as_str)
                .ok_or_else(|| "shell.preset membutuhkan nama preset".to_owned())?;
            preset_act(name, true)
        });
    }

    *inspect_cell.borrow_mut() = engine::InspectServer::start(bus.clone());

    if !replaced_ref.borrow().bar && initial_cfg.bar.enabled {
        window.present();
    }

    AppState {
        window,
        bar: bar_cell,
        overlays,
        bus,
        declarative,
        apply_preset,
        reload_all,
        ensure_service,
        audio_tx,
        brightness,
        media,
        osd,
        config: live_cfg,
    }
}

fn wake_services_for_overlay(ensure: &Rc<dyn Fn(ServiceKind)>, id: OverlayId) {
    match id {
        OverlayId::Wallpaper => ensure(ServiceKind::Wallpaper),
        OverlayId::Wifi => ensure(ServiceKind::Wifi),
        OverlayId::Bluetooth => ensure(ServiceKind::Bluetooth),
        OverlayId::Clipboard => ensure(ServiceKind::Clipboard),
        OverlayId::Notifications => ensure(ServiceKind::Notifications),
        OverlayId::ControlCenter => {
            ensure(ServiceKind::Wifi);
            ensure(ServiceKind::Bluetooth);
            ensure(ServiceKind::Audio);
            ensure(ServiceKind::Brightness);
            ensure(ServiceKind::Power);
            ensure(ServiceKind::Media);
        }
        OverlayId::Screenshot | OverlayId::Session | OverlayId::Launcher => {}
    }
}

fn register_panel<P: Clone + 'static>(
    overlays: &OverlayCoordinator,
    id: OverlayId,
    panel: &P,
    open_fn: impl Fn(&P, i32) + 'static,
    close_fn: impl Fn(&P) + 'static,
) {
    let p_open = panel.clone();
    let p_close = panel.clone();
    overlays.register(
        id,
        move |h| open_fn(&p_open, h),
        move || close_fn(&p_close),
    );
}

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
mod template_seed;
mod tray;
mod ui;
mod util;
mod wallpaper;
mod wifi;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use async_channel::Sender;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;

use audio::{AudioCommand, AudioEvent, AudioOsdKind};
use brightness::BrightnessController;
use config::Config;
use media::{MediaAction, MediaController};
use notifications::NotifEvent;
use services::{ServiceKind, ServiceManager};
use ui::overlay::{OverlayCoordinator, OverlayId};
use ui::{ClockTicker, OsdController, OsdKind, ToastController, run_lock_command};

const APP_ID: &str = "com.shellie.bar";

type ApplyPresetFn = Rc<dyn Fn(&str, bool) -> Result<(), String>>;
type ReloadAllFn = Rc<dyn Fn()>;

struct AppState {
    overlays: OverlayCoordinator,
    bus: engine::StateBus,
    declarative: engine::DeclarativeHost,
    apply_preset: ApplyPresetFn,
    reload_all: ReloadAllFn,
    ensure_service: Rc<dyn Fn(ServiceKind)>,
    audio_tx: Sender<AudioCommand>,
    brightness: BrightnessController,
    media: MediaController,
    osd: OsdController,
    config: Rc<RefCell<Config>>,
}

fn main() -> glib::ExitCode {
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
        ("inspect", Some("--perf" | "-p")) => Some(engine::inspect::run_inspect_perf_cli()),
        ("inspect", Some("--tree" | "-t")) => {
            Some(engine::inspect::run_inspect_tree_cli(args.get(2).map(String::as_str)))
        }
        ("inspect", flag) => {
            let watch = matches!(flag, Some("--watch" | "-w"));
            Some(engine::inspect::run_inspect_cli(watch))
        }
        ("template", Some("diff")) => Some(run_template_diff(args.get(2).map(String::as_str))),
        ("template", Some("reset")) => Some(run_template_reset(args.get(2).map(String::as_str))),
        ("template", _) => {
            eprintln!("shellie: subcommand template tidak dikenal (pakai: shellie template diff [file] | reset [file])");
            Some(glib::ExitCode::FAILURE)
        }
        ("config", Some("dump")) => {
            let cfg = Config::load();
            match cfg.to_pretty_json() {
                Ok(json) => {
                    println!("{json}");
                    Some(glib::ExitCode::SUCCESS)
                }
                Err(err) => {
                    eprintln!("shellie: gagal menserialisasi config: {err}");
                    Some(glib::ExitCode::FAILURE)
                }
            }
        }
        ("config", _) => {
            eprintln!("shellie: subcommand config tidak dikenal (pakai: shellie config dump)");
            Some(glib::ExitCode::FAILURE)
        }
        ("preset", Some("list")) => Some(run_preset_list()),
        ("preset", Some("init")) => {
            let Some(name) = args.get(2).map(String::as_str) else {
                eprintln!("shellie: pemakaian: shellie preset init <nama>");
                return Some(glib::ExitCode::FAILURE);
            };
            Some(run_preset_init(name))
        }
        ("preset", Some("install")) => Some(run_preset_install(&args[2..])),
        ("preset", Some("remove")) => {
            let Some(name) = args.get(2).map(String::as_str) else {
                eprintln!("shellie: pemakaian: shellie preset remove <nama>");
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
                eprintln!("shellie: pemakaian: shellie preset trust <nama>");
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
                eprintln!("shellie: pemakaian: shellie preset use <nama>");
                return Some(glib::ExitCode::FAILURE);
            };
            let loaded = match preset::load_preset_with_options(name, false) {
                Ok(l) => l,
                Err(errors) => {
                    eprintln!("shellie: gagal memuat preset '{name}':");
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
                    "shellie: eksekusi <source>/shell.spawn akan diblokir sampai Anda menjalankan `shellie preset trust {}`",
                    loaded.manifest.name
                );
            }
            if !engine::inspect::inspect_socket_path().exists() {
                return match preset::save_preset_name(name) {
                    Ok(()) => {
                        println!(
                            "shellie: preset '{name}' disimpan (akan aktif saat shellie dijalankan)"
                        );
                        Some(glib::ExitCode::SUCCESS)
                    }
                    Err(err) => {
                        eprintln!("shellie: {err}");
                        Some(glib::ExitCode::FAILURE)
                    }
                };
            }
            None
        }
        ("preset", Some("--help" | "-h" | "help")) => {
            println!("Pemakaian: shellie preset <subcommand>");
            println!("  list                         Daftar preset bawaan & eksternal");
            println!("  use <nama>                   Pindah direktori baca ke preset aktif (tidak menimpa ~/.config/shellie/colors.css)");
            println!("  init <nama>                  Buat kerangka preset baru di ~/.config/shellie/presets/<nama>/");
            println!("  install <git-url> [nama] [--trust]  Clone & pasang preset komunitas");
            println!("  trust <nama>                 Setujui eksekusi <source>/shell.spawn untuk preset pihak ketiga");
            println!("  remove <nama>                Hapus preset eksternal");
            println!();
            println!("Kontrak Cold Start vs Preset:");
            println!("  - Tanpa preset eksternal, shellie membaca ~/.config/shellie/ langsung (shell.preset = \"default\").");
            println!("  - `shellie preset use <nama>` hanya mengganti preset aktif & state active_preset; colors.css pengguna tidak ditimpa.");
            println!("  - Untuk mereset template bawaan, gunakan `shellie template reset [file]` (backup .bak otomatis; colors.css dilindungi).");
            Some(glib::ExitCode::SUCCESS)
        }
        ("preset", _) => {
            eprintln!(
                "shellie: subcommand preset tidak dikenal (pakai: shellie preset --help)"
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
    println!("Daftar preset shellie (aktif: {active}):");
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
            eprintln!("shellie: {err}");
            return glib::ExitCode::FAILURE;
        }
    };
    let target = preset::presets_root_dir().join(&valid);
    match preset::scaffold_preset(&target, &valid) {
        Ok(()) => {
            println!("shellie: preset '{valid}' berhasil dibuat di {}", target.display());
            println!("  Gunakan perintah:");
            println!("    shellie validate {}", target.display());
            println!("    shellie preset use {valid}");
            glib::ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("shellie: {err}");
            glib::ExitCode::FAILURE
        }
    }
}

fn print_audit_entries(name: &str, entries: &[preset::trust::CommandAuditEntry]) {
    eprintln!(
        "shellie: audit keamanan preset '{name}' menemukan {} perintah eksternal:",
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
        eprintln!("shellie: pemakaian: shellie preset install <git-url> [nama] [--trust]");
        return glib::ExitCode::FAILURE;
    };
    let custom_name = positional.get(1).copied();

    match preset::install_preset_from_git(url, custom_name) {
        Ok(installed) => {
            println!(
                "shellie: preset '{}' terpasang di {}",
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
                        eprintln!("shellie: {err}");
                        return glib::ExitCode::FAILURE;
                    }
                    println!("shellie: preset '{}' ditandai trusted", installed.name);
                } else {
                    println!(
                        "shellie: preset dipasang tanpa trust (visual aktif, perintah diblokir). Jalankan `shellie preset trust {}` untuk menyetujui.",
                        installed.name
                    );
                }
            }
            glib::ExitCode::SUCCESS
        }
        Err(errors) => {
            eprintln!("shellie: gagal install preset:");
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
            println!("shellie: preset '{name}' dihapus");
            if was_active {
                println!(
                    "shellie: preset aktif dikembalikan ke '{}'",
                    preset::BUILTIN_PRESET_NAME
                );
            }
            glib::ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("shellie: {err}");
            glib::ExitCode::FAILURE
        }
    }
}

fn run_preset_trust(name: &str) -> glib::ExitCode {
    let loaded = match preset::load_preset_with_options(name, false) {
        Ok(l) => l,
        Err(errors) => {
            eprintln!("shellie: gagal memuat preset '{name}':");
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
                "shellie: preset '{}' ditandai trusted (hash: {hash})",
                loaded.manifest.name
            );
            glib::ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("shellie: {err}");
            glib::ExitCode::FAILURE
        }
    }
}

fn run_template_diff(target: Option<&str>) -> glib::ExitCode {
    let root = config::user_config_dir();
    match template_seed::template_diff(&root, target) {
        Ok(entries) => {
            for e in entries {
                println!("{:<28} {}", e.rel_path, e.status);
                if target.is_some()
                    && let Some(diff) = e.unified_diff
                {
                    print!("{diff}");
                }
            }
            glib::ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("shellie: {err}");
            glib::ExitCode::FAILURE
        }
    }
}

fn run_template_reset(target: Option<&str>) -> glib::ExitCode {
    let root = config::user_config_dir();
    match template_seed::template_reset(&root, target) {
        Ok(rep) => {
            println!(
                "shellie: reset {} file template (backup dibuat: {})",
                rep.reset_files.len(),
                rep.backups.len()
            );
            for skipped in rep.skipped_protected {
                println!(
                    "shellie: '{skipped}' dilindungi pada bulk reset (pakai `shellie template reset {skipped}` bila memang ingin mereset warna)"
                );
            }
            glib::ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("shellie: {err}");
            glib::ExitCode::FAILURE
        }
    }
}

fn run_validate(path: Option<&Path>) -> glib::ExitCode {
    let report = preset::validate_target(path);
    for warn in &report.warnings {
        eprintln!("shellie: warning {warn}");
    }
    if report.errors.is_empty() {
        println!(
            "shellie: validasi OK ({} komponen, {} file widget, {} shader, {} source, {} warning, services: [{}])",
            report.components,
            report.widgets,
            report.shaders,
            report.sources,
            report.warnings.len(),
            report.namespaces.join(", ")
        );
        glib::ExitCode::SUCCESS
    } else {
        eprintln!("shellie: validasi gagal ({} error):", report.errors.len());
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
        eprintln!("shellie: instance belum berjalan; jalankan `shellie` terlebih dahulu");
        return glib::ExitCode::FAILURE;
    };

    match (cmd, sub) {
        ("toggle", Some("bar")) => {
            let decl = state.declarative.clone();
            drop(guard);
            decl.toggle_window("shellie-bar");
            glib::ExitCode::SUCCESS
        }
        ("toggle", Some(name)) => {
            let Some(norm) = ui::overlay::normalize_overlay_name(name) else {
                eprintln!(
                    "shellie: nama overlay tidak valid '{name}' (gunakan [a-z0-9_-]+)"
                );
                return glib::ExitCode::FAILURE;
            };
            let bar_size = state.bus.get("bar.size").as_i64().unwrap_or(0) as i32;
            let overlays = state.overlays.clone();
            let ensure = Rc::clone(&state.ensure_service);
            drop(guard);
            if let Some(overlay_id) = OverlayId::from_name(&norm) {
                wake_services_for_overlay(&ensure, overlay_id);
            }
            if overlays.toggle_name(&norm, bar_size) {
                glib::ExitCode::SUCCESS
            } else {
                eprintln!(
                    "shellie: target toggle tidak ditemukan '{norm}' (terdaftar: {}, bar)",
                    overlays.known_names().join(", ")
                );
                glib::ExitCode::FAILURE
            }
        }
        ("audio", Some(action)) => {
            let step = state.config.borrow().audio_step_percent;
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
                eprintln!("shellie: subcommand audio tidak dikenal '{action}' (up | down | mute | mic-mute)");
                glib::ExitCode::FAILURE
            }
        }
        ("brightness", Some(action)) => {
            let step = state.config.borrow().brightness_step_percent;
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
                eprintln!("shellie: subcommand brightness tidak dikenal '{action}' (up | down)");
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
                eprintln!("shellie: subcommand media tidak dikenal '{action}' (toggle | next | prev)");
                glib::ExitCode::FAILURE
            }
        }
        ("session", Some("lock")) => {
            let lock_cmd = state.config.borrow().lock_command.clone();
            drop(guard);
            run_lock_command(&lock_cmd);
            glib::ExitCode::SUCCESS
        }
        ("preset", Some("use")) => {
            let Some(name) = args.get(2).map(String::as_str) else {
                eprintln!("shellie: pemakaian: shellie preset use <nama>");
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
                eprintln!("shellie: pemakaian: shellie preset remove <nama>");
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
                    eprintln!("shellie: {err}");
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
                    eprintln!("shellie: {err}");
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
                    eprintln!("shellie: {err}");
                    glib::ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!(
                "shellie: argumen tidak dikenal: {args:?}\nPemakaian:\n  shellie\n  shellie toggle <wallpaper|wifi|clipboard|screenshot|control-center|bluetooth|session|launcher|notifications|bar>\n  shellie audio <up|down|mute|mic-mute>\n  shellie brightness <up|down>\n  shellie media <toggle|next|prev>\n  shellie session lock\n  shellie config dump\n  shellie template <diff [file]|reset [file]>\n  shellie preset <list|use <nama>|init <nama>|install <git-url> [nama] [--trust]|remove <nama>|trust <nama>>\n  shellie validate [path]\n  shellie inspect [--watch|--perf]\n  shellie reload\n  shellie eval <expr>\n  shellie dispatch <action-expr>"
            );
            glib::ExitCode::FAILURE
        }
    }
}

fn build_ui(app: &gtk4::Application) -> AppState {
    // 1. Cold Start Seeding: copy embedded v0.6 template pack (`config.json`, `shellie.xsd`,
    //    `colors.css`, `style.css`, `components/`, `widgets/`) when `widgets/` is missing or empty.
    let cfg_dir = config::user_config_dir();
    match template_seed::seed_if_needed(&cfg_dir) {
        Ok(written) if !written.is_empty() => {
            eprintln!(
                "shellie: Cold Start menyalin {} file template v0.6 ke {}",
                written.len(),
                cfg_dir.display()
            );
        }
        Ok(_) => {}
        Err(err) => eprintln!("shellie: gagal Cold Start seeding: {err}"),
    }

    let initial_cfg = Config::load();
    anim::shader::set_power_saver_lite_anim(initial_cfg.power_saver_lite_anim);
    let live_cfg = Rc::new(RefCell::new(initial_cfg.clone()));

    let bus = engine::StateBus::new();
    engine::bridge::publish_defaults(&bus);
    engine::bridge::publish_config(&bus, &initial_cfg);

    let bg_surface_hint: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let portal_dark_hint: Rc<RefCell<Option<bool>>> = Rc::new(RefCell::new(None));
    let sync_theme_dark = {
        let bus_th = bus.clone();
        let bg_ref = Rc::clone(&bg_surface_hint);
        let portal_ref = Rc::clone(&portal_dark_hint);
        Rc::new(move || {
            let is_dark = ui::css::detect_system_prefers_dark(
                *portal_ref.borrow(),
                bg_ref.borrow().as_deref(),
            );
            bus_th.set("theme.is_dark", is_dark);
        })
    };

    let baseline_css = ui::css::BaselineResetCss::new(&initial_cfg);
    let css_monitor = {
        let bg_cb = Rc::clone(&bg_surface_hint);
        let sync_cb = Rc::clone(&sync_theme_dark);
        let bus_css = bus.clone();
        ui::css::load_and_watch(move |bg_color| {
            *bg_cb.borrow_mut() = bg_color;
            sync_cb();
            engine::bridge::bump_css_version(&bus_css);
        })
    };
    let portal_theme_watcher = {
        let portal_cb = Rc::clone(&portal_dark_hint);
        let sync_cb = Rc::clone(&sync_theme_dark);
        ui::css::watch_portal_color_scheme(move |pref| {
            *portal_cb.borrow_mut() = pref;
            sync_cb();
        })
    };
    let shader_monitors = anim::shader::watch_shader_dirs(|| {});
    let preset_css = ui::css::PresetCss::new();
    let theme_css = ui::css::ThemeCss::new(&initial_cfg);

    // 2. Allocate lazy background backends (zero threads/subprocesses spawned until referenced).
    let (wp_worker, wp_lazy, wp_rx) =
        wallpaper::create_worker_lazy(initial_cfg.panels.wallpaper.clone());
    let wp_worker = Rc::new(wp_worker);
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
        clipboard::create_clipboard_lazy(initial_cfg.clipboard_max_entries);
    let clipboard_handle = Rc::new(clipboard_handle);

    let (audio_handle, audio_rx) = audio::create_audio_lazy();
    let audio_handle = Rc::new(audio_handle);
    let audio_tx = audio_handle.cmd_tx.clone();

    let clock_ticker = ClockTicker::start(bus.clone());
    let osd = OsdController::new(bus.clone(), 1500);
    let toast_ctrl = ToastController::new(bus.clone(), initial_cfg.notification_default_timeout_ms);

    let overlays = OverlayCoordinator::new();
    {
        let bus_ov = bus.clone();
        overlays.add_change_listener(move |active| {
            engine::bridge::publish_overlay_name(&bus_ov, active);
        });
    }

    let brightness = {
        let bus_br = bus.clone();
        BrightnessController::new_lazy(move |state| {
            engine::bridge::publish_brightness(&bus_br, state);
        })
    };

    let power = {
        let bus_bat = bus.clone();
        let bus_prof = bus.clone();
        power::PowerController::new_lazy(
            move |bat| engine::bridge::publish_battery(&bus_bat, bat),
            move |prof| {
                anim::shader::set_power_saver_active(prof.active == "power-saver");
                engine::bridge::publish_power_profiles(&bus_prof, prof);
            },
        )
    };

    let media = {
        let bus_med = bus.clone();
        let ctrl = MediaController::new_lazy(move |state| {
            engine::bridge::publish_media(&bus_med, state);
        });
        ctrl.set_fetch_remote_art(initial_cfg.fetch_remote_album_art);
        ctrl
    };

    let bluetooth = {
        let bus_bt = bus.clone();
        let bus_err = bus.clone();
        bluetooth::BluetoothController::new_lazy(
            move |state| engine::bridge::publish_bluetooth(&bus_bt, state),
            move |err| {
                bus_err.set("bluetooth.error", err);
            },
        )
    };

    let notif_daemon_cell: Rc<RefCell<Option<notifications::NotificationDaemon>>> =
        Rc::new(RefCell::new(None));
    let notif_daemon = {
        let daemon_ref = Rc::clone(&notif_daemon_cell);
        let toast_ev = toast_ctrl.clone();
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
                    if show_toast {
                        toast_ev.push(&notif);
                    }
                }
                NotifEvent::Closed { id, unread } => {
                    engine::bridge::publish_notifications(&bus_notif, unread, dnd, &history);
                    toast_ev.remove(id);
                }
                NotifEvent::HistoryChanged { unread } => {
                    engine::bridge::publish_notifications(&bus_notif, unread, dnd, &history);
                }
            }
        })
    };
    *notif_daemon_cell.borrow_mut() = Some(notif_daemon.clone());

    let tray_host = {
        let bus_tray = bus.clone();
        tray::TrayHost::new(false, move |items| {
            engine::bridge::publish_tray(&bus_tray, items);
        })
    };

    // 3. Lazy ServiceManager — starts ONLY backends referenced by active XML widgets.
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

    // 4. Register declarative overlay IDs + headless controllers.
    let launcher_ctrl = engine::controllers::LauncherController::new(bus.clone(), overlays.clone());
    launcher_ctrl.register_actions();
    let clipboard_ctrl = engine::controllers::ClipboardController::new(
        bus.clone(),
        clipboard_handle.cmd_tx.clone(),
        Rc::clone(&ensure_service),
        overlays.clone(),
    );
    clipboard_ctrl.register_actions();
    let wallpaper_ctrl = engine::controllers::WallpaperController::new(
        bus.clone(),
        Rc::clone(&wp_worker),
        Rc::clone(&ensure_service),
        wp_state.current_wallpaper.as_deref(),
    );
    wallpaper_ctrl.register_actions();

    for id in [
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
        let ens = Rc::clone(&ensure_service);
        let wifi_o = Rc::clone(&wifi_handle);
        let clip_o = clipboard_ctrl.clone();
        let wp_o = wallpaper_ctrl.clone();
        let bt_o = bluetooth.clone();
        let lc_o = launcher_ctrl.clone();
        let nd_o = notif_daemon.clone();
        overlays.register(
            id,
            move |_| {
                wake_services_for_overlay(&ens, id);
                match id {
                    OverlayId::Wifi => {
                        let gen_id = wifi_o.current_gen.fetch_add(1, Ordering::SeqCst) + 1;
                        let _ = wifi_o.cmd_tx.send_blocking(wifi::WifiCommand::Scan {
                            force_rescan: false,
                            generation: gen_id,
                        });
                    }
                    OverlayId::Clipboard => clip_o.refresh(),
                    OverlayId::Wallpaper => wp_o.refresh_folders(),
                    OverlayId::Bluetooth => bt_o.refresh(),
                    OverlayId::Launcher => lc_o.ensure_loaded(),
                    OverlayId::Notifications => nd_o.mark_all_read(),
                    OverlayId::Screenshot | OverlayId::ControlCenter | OverlayId::Session => {}
                }
            },
            || {},
        );
    }

    let declarative = engine::DeclarativeHost::start(app, bus.clone(), Rc::clone(&live_cfg));
    {
        let ov_sync = overlays.clone();
        declarative.set_on_overlays_changed(move |names| {
            ov_sync.sync_custom_overlays(names);
        });
    }
    let inspect_cell: Rc<RefCell<Option<engine::InspectServer>>> = Rc::new(RefCell::new(None));

    // Clean shutdown of background processes, sockets, timers, and declarative windows.
    {
        let wifi_sd = Rc::clone(&wifi_handle);
        let clip_sd = Rc::clone(&clipboard_handle);
        let audio_sd = Rc::clone(&audio_handle);
        let tray_sd = tray_host.clone();
        let clk_sd = clock_ticker.clone();
        let decl_sd = declarative.clone();
        let inspect_sd = Rc::clone(&inspect_cell);
        app.connect_shutdown(move |_| {
            clk_sd.shutdown();
            wifi_sd.shutdown();
            clip_sd.shutdown();
            audio_sd.shutdown();
            tray_sd.shutdown();
            decl_sd.shutdown();
            if let Some(mut srv) = inspect_sd.borrow_mut().take() {
                srv.shutdown();
            }
        });
    }

    {
        let decl_bar = declarative.clone();
        let decl_src = declarative.clone();
        engine::bridge::register_default_actions(
            &bus,
            engine::bridge::ActionDeps {
                toggle_bar: Rc::new(move || {
                    decl_bar.toggle_window("shellie-bar");
                }),
                refresh_source: Rc::new(move |name| decl_src.refresh_source(name)),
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
        let live_cfg_ref = Rc::clone(&live_cfg);
        let baseline_cfg = baseline_css.clone();
        let theme_cfg = theme_css.clone();
        let osd_cfg = osd.clone();
        let toast_cfg = toast_ctrl.clone();
        let wp_tx_cfg = wp_cmd_tx.clone();
        let clip_tx_cfg = clipboard_handle.cmd_tx.clone();
        let media_cfg = media.clone();
        let bus_cfg = bus.clone();

        Rc::new(move |cfg: &Config| {
            *live_cfg_ref.borrow_mut() = cfg.clone();
            anim::shader::set_power_saver_lite_anim(cfg.power_saver_lite_anim);
            engine::bridge::publish_config(&bus_cfg, cfg);
            media_cfg.set_fetch_remote_art(cfg.fetch_remote_album_art);
            osd_cfg.set_timeout_ms(1500);
            toast_cfg.set_default_timeout_ms(cfg.notification_default_timeout_ms);
            baseline_cfg.apply(cfg.css_reset);
            theme_cfg.apply(cfg);
            let _ = wp_tx_cfg.send_blocking(wallpaper::PickerCommand::UpdateConfig(
                cfg.panels.wallpaper.clone(),
            ));
            let _ = clip_tx_cfg.send_blocking(clipboard::ClipboardCommand::UpdateMaxEntries(
                cfg.clipboard_max_entries,
            ));
        })
    };

    let active_preset_name = Rc::new(RefCell::new(preset::resolve_active_preset_name(
        &initial_cfg,
    )));
    let safe_mode_cell: Rc<RefCell<Option<ui::safe_mode::SafeModeBar>>> =
        Rc::new(RefCell::new(None));
    let safe_mode_app = app.clone();

    let apply_preset: ApplyPresetFn = {
        let active_name_ref = Rc::clone(&active_preset_name);
        let apply_cfg = Rc::clone(&apply_ui_config);
        let p_css = preset_css.clone();
        let decl = declarative.clone();
        let bus_p = bus.clone();
        let toast_err = toast_ctrl.clone();
        let sm_p = Rc::clone(&service_mgr);
        let safe_mode_ref = Rc::clone(&safe_mode_cell);

        Rc::new(move |name: &str, persist: bool| -> Result<(), String> {
            match preset::load_preset_with_options(name, true) {
                Ok(loaded) => {
                    if let Some(sm) = safe_mode_ref.borrow_mut().take() {
                        sm.dismiss();
                    }
                    let mut effective_cfg = Config::load();
                    if let Some(preset_anim) = loaded.animations.clone() {
                        effective_cfg.animations = preset_anim;
                    }

                    // Pure Cold Start Lazy Services: start ONLY backends referenced by active XML.
                    let service_mask = services::resolve_service_mask(&loaded.bundle.service_plan);
                    let started = sm_p.borrow_mut().ensure_mask(&service_mask);
                    if !started.is_empty() {
                        let names: Vec<&str> = started.iter().map(|k| k.as_str()).collect();
                        eprintln!("shellie: lazy services aktif -> [{}]", names.join(", "));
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
                            "shellie: preset '{}' dimuat secara visual, namun eksekusi perintah diblokir (jalankan `shellie preset trust {}`)",
                            loaded.manifest.name, loaded.manifest.name
                        );
                    }

                    anim::shader::builtins::set_preset_shader_dir(loaded.shader_dir.clone());
                    p_css.apply(loaded.style_css.as_deref());
                    apply_cfg(&effective_cfg);
                    engine::bridge::bump_css_version(&bus_p);
                    decl.apply_bundle_with_trust(loaded.bundle, loaded.watch_dirs, commands_allowed);
                    *active_name_ref.borrow_mut() = loaded.manifest.name.clone();
                    let bus_preset_label = if loaded.root_dir.is_none()
                        && loaded.manifest.name == preset::BUILTIN_PRESET_NAME
                    {
                        "default"
                    } else {
                        loaded.manifest.name.as_str()
                    };
                    bus_p.set("shell.preset", bus_preset_label);
                    if persist
                        && let Err(err) = preset::save_preset_name(&loaded.manifest.name)
                    {
                        eprintln!("shellie: {err}");
                    }
                    eprintln!("shellie: preset aktif -> {}", loaded.manifest.name);
                    Ok(())
                }
                Err(errors) => {
                    let summary_err = errors
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "gagal memuat widget XML".to_owned());
                    if let Some(sm) = safe_mode_ref.borrow().as_ref() {
                        sm.update_errors(&errors);
                    }
                    eprintln!(
                        "shellie: gagal memuat '{name}' (mempertahankan tampilan terakhir yang valid):"
                    );
                    for err in &errors {
                        eprintln!("  - {err}");
                    }
                    toast_err.push(&notifications::Notification {
                        id: 0,
                        app_name: "shellie".to_owned(),
                        app_icon: "dialog-error-symbolic".to_owned(),
                        summary: format!("shellie reload error ({name})"),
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

    // 5. Cold boot load; enter emergency hardcoded Safe-Mode if ALL widgets fail to mount.
    {
        let initial_preset = active_preset_name.borrow().clone();
        if let Err(boot_err) = apply_preset(&initial_preset, false) {
            let widget_count = engine::loader::default_declarative_dirs()
                .1
                .iter()
                .filter_map(|d| std::fs::read_dir(d).ok())
                .flatten()
                .flatten()
                .filter(|e| {
                    e.path()
                        .extension()
                        .and_then(|x| x.to_str())
                        .is_some_and(|x| x.eq_ignore_ascii_case("xml"))
                })
                .count();
            if ui::safe_mode::should_enter_safe_mode(
                initial_cfg.safe_mode_on_boot_error,
                widget_count,
                1,
                0,
            ) {
                let reload_sm = Rc::clone(&reload_all);
                let sm = ui::safe_mode::SafeModeBar::show(
                    &safe_mode_app,
                    &[boot_err],
                    move || reload_sm(),
                );
                *safe_mode_cell.borrow_mut() = Some(sm);
            }
        }
    }

    let config_monitor = {
        let apply_cfg = Rc::clone(&apply_ui_config);
        config::load_and_watch(move |cfg| apply_cfg(&cfg))
    };

    // 6. Wire event-driven background channels directly to StateBus & headless controllers.
    let (niri_tx, niri_rx) = async_channel::unbounded();
    niri::spawn_event_stream(niri_tx);
    let bus_niri = bus.clone();
    glib::spawn_future_local(async move {
        let _css_monitor = css_monitor;
        let _portal_theme_watcher = portal_theme_watcher;
        let _config_monitor = config_monitor;
        let _shader_monitors = shader_monitors;
        let mut tracker = engine::bridge::NiriBusTracker::default();
        while let Ok(msg) = niri_rx.recv().await {
            tracker.apply_message(&bus_niri, &msg);
        }
    });

    let wp_ctrl_ev = wallpaper_ctrl.clone();
    let wp_worker_gen = Rc::clone(&wp_worker);
    let mut wp_state_live = wp_state.clone();
    let bus_wp_err = bus.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = wp_rx.recv().await {
            let cur_gen = wp_worker_gen.current_gen.load(Ordering::Relaxed);
            match &event {
                wallpaper::PickerEvent::FoldersLoaded {
                    generation,
                    folders,
                    ..
                } => {
                    if *generation == cur_gen {
                        wp_ctrl_ev.set_folders(folders.clone());
                    }
                }
                wallpaper::PickerEvent::FolderImagesLoaded {
                    generation,
                    folder,
                    entries,
                } => {
                    if *generation == cur_gen {
                        wp_ctrl_ev.set_folder_images(folder, entries.clone());
                    }
                }
                wallpaper::PickerEvent::ThumbnailReady {
                    generation,
                    path,
                    thumb_path,
                } => {
                    if *generation == cur_gen {
                        wp_ctrl_ev.set_thumbnail(path, thumb_path);
                    }
                }
                wallpaper::PickerEvent::WallpaperApplied { path } => {
                    wp_state_live.current_wallpaper = Some(path.clone());
                    let _ = wp_state_live.save();
                    wp_ctrl_ev.set_active_wallpaper(path);
                    bus_wp_err.set("wallpaper.error", "");
                }
                wallpaper::PickerEvent::ApplyError { message } => {
                    bus_wp_err.set("wallpaper.error", message.as_str());
                }
            }
        }
    });

    let bus_wifi = bus.clone();
    let wifi_gen = Rc::clone(&wifi_handle);
    glib::spawn_future_local(async move {
        while let Ok(event) = wifi_rx.recv().await {
            if let wifi::WifiEvent::NetworksUpdated { generation, .. } = &event
                && *generation != wifi_gen.current_gen.load(Ordering::Relaxed)
            {
                continue;
            }
            engine::controllers::publish_wifi_event(&bus_wifi, &event);
        }
    });

    let clip_ctrl_ev = clipboard_ctrl.clone();
    let toast_clip = toast_ctrl.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = clipboard_rx.recv().await {
            match event {
                clipboard::ClipboardEvent::HistoryUpdated(entries) => {
                    clip_ctrl_ev.update_entries(entries);
                }
                clipboard::ClipboardEvent::ActionError(msg) => {
                    toast_clip.push(&notifications::Notification {
                        id: 0,
                        app_name: "shellie".to_owned(),
                        app_icon: "dialog-error-symbolic".to_owned(),
                        summary: "Clipboard".to_owned(),
                        body: msg,
                        urgency: 2,
                        expire_timeout_ms: 3500,
                        timestamp: 0,
                        actions: Vec::new(),
                    });
                }
                clipboard::ClipboardEvent::Copied => {}
            }
        }
    });

    let bus_audio = bus.clone();
    let osd_audio = osd.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = audio_rx.recv().await {
            match event {
                AudioEvent::StateChanged(state) => {
                    engine::bridge::publish_audio(&bus_audio, &state);
                }
                AudioEvent::OsdNotify { kind, value, muted } => {
                    let osd_kind = match kind {
                        AudioOsdKind::Output => OsdKind::Volume,
                        AudioOsdKind::Mic => OsdKind::Mic,
                    };
                    osd_audio.show(osd_kind, value, muted);
                }
            }
        }
    });

    {
        let reload_act = Rc::clone(&reload_all);
        bus.register_action("shell.reload", move |_| reload_act());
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

    let decl_perf = declarative.clone();
    let decl_tree = declarative.clone();
    *inspect_cell.borrow_mut() = engine::InspectServer::start_with_reporters(
        bus.clone(),
        Some(Rc::new(move || decl_perf.perf_report())),
        Some(Rc::new(move |win| decl_tree.tree_report(win))),
    );

    AppState {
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

pub(crate) fn wake_services_for_overlay(ensure: &Rc<dyn Fn(ServiceKind)>, id: OverlayId) {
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

pub mod backend;
pub mod scanner;
pub mod state;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use async_channel::{Receiver, Sender};

use crate::config::WallpaperPanelConfig;
pub use scanner::{WallpaperEntry, WallpaperFolder};
pub use state::WallpaperState;

#[derive(Debug)]
pub enum PickerCommand {
    UpdateConfig(WallpaperPanelConfig),
    RefreshFolders { generation: u64 },
    LoadFolder { generation: u64, folder: PathBuf },
    ApplyWallpaper { path: PathBuf, report_error: bool },
}

#[derive(Debug)]
pub enum PickerEvent {
    FoldersLoaded {
        generation: u64,
        #[allow(dead_code)]
        pictures_dir: Option<PathBuf>,
        folders: Vec<WallpaperFolder>,
    },
    FolderImagesLoaded {
        generation: u64,
        folder: PathBuf,
        entries: Vec<WallpaperEntry>,
    },
    ThumbnailReady {
        generation: u64,
        path: PathBuf,
        thumb_path: PathBuf,
    },
    WallpaperApplied {
        path: PathBuf,
    },
    ApplyError {
        message: String,
    },
}

#[derive(Clone)]
pub struct WorkerHandle {
    pub cmd_tx: Sender<PickerCommand>,
    pub current_gen: Arc<AtomicU64>,
}

/// Lazy starter handle created alongside [`WorkerHandle`] so `wallpaper-worker` is only
/// spawned when `ServiceManager` activates [`crate::services::ServiceKind::Wallpaper`].
pub struct LazyWallpaperWorker {
    cmd_rx: Receiver<PickerCommand>,
    ev_tx: Sender<PickerEvent>,
    current_gen: Arc<AtomicU64>,
    initial_config: WallpaperPanelConfig,
}

impl LazyWallpaperWorker {
    pub fn start(self) {
        let result = thread::Builder::new()
            .name("wallpaper-worker".into())
            .spawn(move || {
                run_worker(
                    self.cmd_rx,
                    self.ev_tx,
                    self.current_gen,
                    self.initial_config,
                );
            });
        if let Err(err) = result {
            eprintln!("shellie: failed to spawn wallpaper worker: {err}");
        }
    }
}

pub fn create_worker_lazy(
    initial_config: WallpaperPanelConfig,
) -> (WorkerHandle, LazyWallpaperWorker, Receiver<PickerEvent>) {
    let (cmd_tx, cmd_rx) = async_channel::unbounded();
    let (ev_tx, ev_rx) = async_channel::unbounded();
    let current_gen = Arc::new(AtomicU64::new(0));
    let lazy = LazyWallpaperWorker {
        cmd_rx,
        ev_tx,
        current_gen: Arc::clone(&current_gen),
        initial_config,
    };
    (
        WorkerHandle {
            cmd_tx,
            current_gen,
        },
        lazy,
        ev_rx,
    )
}

fn run_worker(
    cmd_rx: Receiver<PickerCommand>,
    ev_tx: Sender<PickerEvent>,
    current_gen: Arc<AtomicU64>,
    mut config: WallpaperPanelConfig,
) {
    let cache_root = scanner::cache_dir();
    if let Some(legacy) = scanner::legacy_cache_dir() {
        crate::engine::image_cache::cleanup_legacy_thumbnails_dir(&legacy);
    }

    while let Ok(cmd) = cmd_rx.recv_blocking() {
        let mut pending = Some(cmd);
        while let Some(current_cmd) = pending.take() {
            match current_cmd {
                PickerCommand::UpdateConfig(new_cfg) => {
                    config = new_cfg;
                }
                PickerCommand::RefreshFolders { generation } => {
                    if current_gen.load(Ordering::Relaxed) != generation {
                        continue;
                    }
                    let pics = config
                        .resolved_pictures_dir()
                        .or_else(scanner::pictures_dir);
                    let folders = pics
                        .as_deref()
                        .map(|root| scanner::scan_folders(root, &config.excluded_folders))
                        .unwrap_or_default();
                    if current_gen.load(Ordering::Relaxed) != generation {
                        continue;
                    }
                    if ev_tx
                        .send_blocking(PickerEvent::FoldersLoaded {
                            generation,
                            pictures_dir: pics,
                            folders,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                PickerCommand::LoadFolder { generation, folder } => {
                    if current_gen.load(Ordering::Relaxed) != generation {
                        continue;
                    }

                    let entries = scanner::scan_images(&folder);
                    if ev_tx
                        .send_blocking(PickerEvent::FolderImagesLoaded {
                            generation,
                            folder,
                            entries: entries.clone(),
                        })
                        .is_err()
                    {
                        return;
                    }

                    let Some(cache_root) = cache_root.as_deref() else {
                        continue;
                    };

                    // First pass: emit cached thumbnails immediately so repeated opens feel instant.
                    let mut uncached = Vec::new();
                    for entry in &entries {
                        if current_gen.load(Ordering::Relaxed) != generation {
                            break;
                        }
                        if let Some(thumb_path) =
                            scanner::existing_thumbnail(cache_root, &entry.path)
                        {
                            if ev_tx
                                .send_blocking(PickerEvent::ThumbnailReady {
                                    generation,
                                    path: entry.path.clone(),
                                    thumb_path,
                                })
                                .is_err()
                            {
                                return;
                            }
                        } else {
                            uncached.push(entry);
                        }
                    }

                    // Second pass: generate missing thumbnails lazily; abort immediately if superseded.
                    for entry in uncached {
                        if current_gen.load(Ordering::Relaxed) != generation {
                            break;
                        }
                        if let Ok(next_cmd) = cmd_rx.try_recv() {
                            pending = Some(next_cmd);
                            break;
                        }

                        match scanner::ensure_thumbnail(cache_root, &entry.path) {
                            Ok(thumb_path) => {
                                if current_gen.load(Ordering::Relaxed) != generation {
                                    break;
                                }
                                if ev_tx
                                    .send_blocking(PickerEvent::ThumbnailReady {
                                        generation,
                                        path: entry.path.clone(),
                                        thumb_path,
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                            }
                            Err(err) => {
                                eprintln!("shellie: {err}");
                            }
                        }
                    }
                }
                PickerCommand::ApplyWallpaper { path, report_error } => {
                    match backend::apply_wallpaper(
                        &path,
                        &config.awww_transition_type,
                        config.awww_transition_duration,
                        config.awww_transition_fps,
                    ) {
                        Ok(()) => {
                            if ev_tx
                                .send_blocking(PickerEvent::WallpaperApplied { path })
                                .is_err()
                            {
                                return;
                            }
                        }
                        Err(message) => {
                            eprintln!("shellie: gagal mengganti wallpaper: {message}");
                            if report_error
                                && ev_tx
                                    .send_blocking(PickerEvent::ApplyError { message })
                                    .is_err()
                            {
                                return;
                            }
                        }
                    }
                }
            }
        }
    }
}

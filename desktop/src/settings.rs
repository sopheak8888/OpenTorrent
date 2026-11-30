//! User settings and per-task data that the torrent engine does not keep.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    System,
    #[default]
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Accent {
    /// The brand green from the OpenTorrent app.
    #[default]
    OpenTorrent,
    Teal,
    Blue,
    Purple,
    Red,
    Orange,
    Yellow,
    Green,
    Gray,
}

impl Accent {
    pub const ALL: [Accent; 9] = [
        Accent::OpenTorrent,
        Accent::Teal,
        Accent::Blue,
        Accent::Purple,
        Accent::Red,
        Accent::Orange,
        Accent::Yellow,
        Accent::Green,
        Accent::Gray,
    ];

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Accent::OpenTorrent => [0x1C, 0xB7, 0x1C],
            Accent::Teal => [20, 184, 166],
            Accent::Blue => [59, 130, 246],
            Accent::Purple => [139, 92, 246],
            Accent::Red => [239, 68, 68],
            Accent::Orange => [249, 115, 22],
            Accent::Yellow => [234, 179, 8],
            Accent::Green => [34, 197, 94],
            Accent::Gray => [113, 113, 122],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Accent::OpenTorrent => "OpenTorrent Green",
            Accent::Teal => "Teal",
            Accent::Blue => "Blue",
            Accent::Purple => "Purple",
            Accent::Red => "Red",
            Accent::Orange => "Orange",
            Accent::Yellow => "Yellow",
            Accent::Green => "Green",
            Accent::Gray => "Gray",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub download_dir: PathBuf,
    pub theme: ThemeMode,
    pub accent: Accent,
    /// KiB/s. Zero means no limit.
    pub download_limit_kib: u32,
    /// KiB/s. Zero means no limit.
    pub upload_limit_kib: u32,
    pub seed_after_download: bool,
    pub stop_at_ratio_enabled: bool,
    pub stop_at_ratio: f32,
    /// Zero means no limit.
    pub max_active_downloads: u32,
    pub add_paused: bool,
    pub notifications: bool,
    pub start_at_login: bool,
    /// Closing the window hides it. Transfers continue and a tray icon shows.
    pub run_in_background: bool,
    /// In the background, quit when nothing is left to download. This also applies at start.
    pub quit_when_done: bool,
    pub watch_clipboard: bool,
    pub safety_check: bool,
    /// Zero means a random port.
    pub listen_port: u16,
    pub enable_upnp: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let download_dir = directories::UserDirs::new()
            .and_then(|u| u.download_dir().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            download_dir,
            theme: ThemeMode::Light,
            accent: Accent::OpenTorrent,
            download_limit_kib: 0,
            upload_limit_kib: 0,
            seed_after_download: true,
            stop_at_ratio_enabled: false,
            stop_at_ratio: 2.0,
            max_active_downloads: 0,
            add_paused: false,
            notifications: true,
            start_at_login: false,
            run_in_background: true,
            quit_when_done: true,
            watch_clipboard: true,
            safety_check: true,
            listen_port: 0,
            enable_upnp: true,
        }
    }
}

/// Data that the app keeps for each task, keyed by info hash.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskMeta {
    pub added_at: DateTime<Local>,
    pub started_at: Option<DateTime<Local>>,
    pub completed_at: Option<DateTime<Local>>,
    pub scheduled_at: Option<DateTime<Local>>,
    pub tags: Vec<String>,
    pub notified_complete: bool,
    pub stopped_by_ratio: bool,
    pub queued: bool,
    /// The user started seeding by hand. Ratio and "no seeding" rules do not apply.
    pub force_seed: bool,
    pub source: Option<String>,
}

impl Default for TaskMeta {
    fn default() -> Self {
        Self {
            added_at: Local::now(),
            started_at: None,
            completed_at: None,
            scheduled_at: None,
            tags: Vec::new(),
            notified_complete: false,
            stopped_by_ratio: false,
            queued: false,
            force_seed: false,
            source: None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub settings: Settings,
    pub tasks: HashMap<String, TaskMeta>,
    /// Bytes from tasks that the user deleted. Statistics keep them.
    pub archived_downloaded: u64,
    pub archived_uploaded: u64,
    pub seen_clipboard: Vec<String>,
}

pub struct Paths {
    pub config_file: PathBuf,
    pub session_dir: PathBuf,
    pub log_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn new() -> anyhow::Result<Self> {
        let dirs = directories::ProjectDirs::from("app", "OpenTorrent", "OpenTorrent")
            .ok_or_else(|| anyhow::anyhow!("no home directory"))?;
        migrate_from_seedling(&dirs);
        let data_dir = dirs.data_dir().to_path_buf();
        let p = Self {
            config_file: dirs.config_dir().join("opentorrent.json"),
            session_dir: data_dir.join("session"),
            log_dir: data_dir.join("logs"),
            data_dir,
        };
        for d in [
            p.config_file.parent().unwrap_or(Path::new(".")),
            &p.session_dir,
            &p.log_dir,
        ] {
            std::fs::create_dir_all(d)?;
        }
        Ok(p)
    }
}

/// The app had the name "Seedling" before. Move its folders and files to the new name once.
fn migrate_from_seedling(new: &directories::ProjectDirs) {
    let Some(old) = directories::ProjectDirs::from("app", "Seedling", "Seedling") else { return };
    let mut moved = false;
    for (from, to) in [(old.data_dir(), new.data_dir()), (old.config_dir(), new.config_dir())] {
        if from.exists() && !to.exists() && from != to {
            if let Some(parent) = to.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::rename(from, to) {
                Ok(()) => moved = true,
                Err(e) => eprintln!("could not move {} to {}: {e}", from.display(), to.display()),
            }
        }
    }
    // Rename the files inside that still use the old name.
    for (dir, old_name, new_name) in [
        (new.config_dir().to_path_buf(), "seedling.json", "opentorrent.json"),
        (new.data_dir().join("logs"), "seedling.log", "opentorrent.log"),
    ] {
        let (a, b) = (dir.join(old_name), dir.join(new_name));
        if a.exists() && !b.exists() {
            let _ = std::fs::rename(a, b);
        }
    }
    // A moved data folder holds the single-instance port file of the old app. Remove it.
    // Do this only after a move: at other times the file belongs to a running OpenTorrent,
    // and a second launch needs it to send its links to that copy.
    if moved {
        let _ = std::fs::remove_file(new.data_dir().join("instance.port"));
    }
}

impl Store {
    pub fn load(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!("settings file is not valid, using defaults: {e}");
                Store::default()
            }),
            Err(_) => Store::default(),
        }
    }

    /// Write to a temporary file first, then rename, so a crash cannot corrupt the file.
    pub fn save(&self, path: &Path) {
        let tmp = path.with_extension("json.tmp");
        let res = serde_json::to_vec_pretty(self)
            .map_err(anyhow::Error::from)
            .and_then(|b| std::fs::write(&tmp, b).map_err(Into::into))
            .and_then(|_| std::fs::rename(&tmp, path).map_err(Into::into));
        if let Err(e) = res {
            tracing::error!("could not save settings: {e:#}");
        }
    }
}

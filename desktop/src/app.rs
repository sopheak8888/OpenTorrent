//! The main window: sidebar, task list, details panel and dialogs.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDateTime, TimeZone};
use eframe::egui::{self, Align, Color32, CornerRadius, Layout, Margin, RichText, Sense, UiBuilder};
use parking_lot::Mutex;

use crate::analysis::{self, fmt_bytes, fmt_duration, fmt_speed, Health, Kind, Risk, SafetyReport};
use crate::engine::{AddRequest, Engine, Event, FileView, PeerView, Preview, Source, TaskState, TaskView};
use crate::platform;
use crate::settings::{Accent, Paths, Store, TaskMeta, ThemeMode};
use crate::single_instance;
use crate::theme::{self, chip, thin_bar, Palette};
use crate::tray::{self, Tray};

/// In the background, wait this long with nothing to download before OpenTorrent quits.
const IDLE_QUIT_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Downloading,
    Seeding,
    Completed,
    Paused,
    Scheduled,
}

impl Filter {
    const ALL: [Filter; 6] =
        [Filter::All, Filter::Downloading, Filter::Seeding, Filter::Completed, Filter::Paused, Filter::Scheduled];
    fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Downloading => "Downloading",
            Filter::Seeding => "Seeding",
            Filter::Completed => "Completed",
            Filter::Paused => "Paused",
            Filter::Scheduled => "Scheduled",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Filter::All => "☰",
            Filter::Downloading => "⬇",
            Filter::Seeding => "⬆",
            Filter::Completed => "✔",
            Filter::Paused => "⏸",
            Filter::Scheduled => "🕘",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Date,
    Name,
    Size,
    Progress,
    Speed,
}

impl SortKey {
    const ALL: [SortKey; 5] = [SortKey::Date, SortKey::Name, SortKey::Size, SortKey::Progress, SortKey::Speed];
    fn label(self) -> &'static str {
        match self {
            SortKey::Date => "Order by Date",
            SortKey::Name => "Order by Name",
            SortKey::Size => "Order by Size",
            SortKey::Progress => "Order by Progress",
            SortKey::Speed => "Order by Speed",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Files,
    Peers,
    Trackers,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StartMode {
    Now,
    Paused,
    Scheduled,
}

enum AddState {
    Input,
    Loading,
    Ready(Preview),
    Failed(String),
}

struct AddDialog {
    input: String,
    token: u64,
    state: AddState,
    folder: PathBuf,
    start: StartMode,
    schedule_text: String,
    selected: Vec<bool>,
    tags: String,
    safety: Option<SafetyReport>,
    risk_ack: bool,
    error: Option<String>,
    source: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Transfers,
    Appearance,
    Advanced,
    About,
}

struct Toast {
    text: String,
    error: bool,
    until: Instant,
}

struct ConfirmDelete {
    id: usize,
    name: String,
}

#[derive(Default)]
struct DetailCache {
    hash: String,
    files: Vec<FileView>,
    peers: Vec<PeerView>,
    trackers: Vec<String>,
}

pub struct SeedApp {
    engine: Option<Engine>,
    start_error: Option<String>,
    store: Store,
    paths: Paths,
    dirty: bool,
    last_save: Instant,
    tasks: Vec<TaskView>,
    last_refresh: Instant,
    kinds: HashMap<String, Kind>,
    safety: HashMap<String, SafetyReport>,
    live_since: HashMap<String, Instant>,
    filter: Filter,
    kind_filter: Option<Kind>,
    tag_filter: Option<String>,
    search: String,
    sort: SortKey,
    sort_desc: bool,
    selected: Option<String>,
    tab: Tab,
    detail: DetailCache,
    add: Option<AddDialog>,
    pending: VecDeque<String>,
    incoming: Arc<Mutex<Vec<String>>>,
    settings_open: bool,
    settings_tab: SettingsTab,
    stats_open: bool,
    confirm: Option<ConfirmDelete>,
    toasts: Vec<Toast>,
    speed_hist: VecDeque<(f64, f64)>,
    next_token: u64,
    clipboard: Option<arboard::Clipboard>,
    clipboard_offer: Option<String>,
    last_clip_check: Instant,
    last_disk_check: Instant,
    applied_theme: Option<(ThemeMode, Accent)>,
    /// When to draw the title bar again in the current theme. See platform::refresh_title_bar.
    title_bar_refresh: Vec<Instant>,
    new_tag: String,
    started_at: Instant,
    minimize_on_start: bool,
    logo: egui::TextureHandle,
    /// The window is hidden (or minimized) and OpenTorrent runs in the background.
    background: bool,
    /// Hide the window on the first frame. Set by a "--minimized" start.
    background_on_start: bool,
    /// The user or a rule asked to quit. Do not cancel the close request.
    quitting: bool,
    tray: Option<Tray>,
    tray_failed: bool,
    /// When the background had nothing to download for the first time in a row.
    idle_since: Option<Instant>,
    /// A download ran during this background period.
    background_had_work: bool,
    /// This background period began with a "--minimized" start (at login), not a closed window.
    background_from_start: bool,
    /// No tray icon, so the window is minimized, not hidden. The user can restore it from the taskbar.
    background_minimized_at: Option<Instant>,
    told_about_background: bool,
}

impl SeedApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        store: Store,
        paths: Paths,
        incoming: Arc<Mutex<Vec<String>>>,
        args: Vec<String>,
        minimized: bool,
    ) -> Self {
        let (engine, start_error) = match Engine::start(&store.settings, &paths.session_dir, cc.egui_ctx.clone()) {
            Ok(e) => (Some(e), None),
            Err(e) => {
                tracing::error!("engine start failed: {e:#}");
                (None, Some(format!("{e:#}")))
            }
        };
        // A start at login uses "--minimized". With background mode on, start in the tray.
        let start_in_background = minimized && store.settings.run_in_background;
        let mut app = Self {
            engine,
            start_error,
            store,
            paths,
            dirty: false,
            last_save: Instant::now(),
            tasks: vec![],
            last_refresh: Instant::now() - Duration::from_secs(5),
            kinds: HashMap::new(),
            safety: HashMap::new(),
            live_since: HashMap::new(),
            filter: Filter::All,
            kind_filter: None,
            tag_filter: None,
            search: String::new(),
            sort: SortKey::Date,
            sort_desc: true,
            selected: None,
            tab: Tab::Overview,
            detail: DetailCache::default(),
            add: None,
            pending: args.into_iter().collect(),
            incoming,
            settings_open: false,
            settings_tab: SettingsTab::General,
            stats_open: false,
            confirm: None,
            toasts: vec![],
            speed_hist: VecDeque::with_capacity(120),
            next_token: 1,
            clipboard: arboard::Clipboard::new().ok(),
            clipboard_offer: None,
            last_clip_check: Instant::now(),
            last_disk_check: Instant::now(),
            applied_theme: None,
            title_bar_refresh: Vec::new(),
            new_tag: String::new(),
            started_at: Instant::now(),
            minimize_on_start: minimized && !start_in_background,
            logo: cc.egui_ctx.load_texture(
                "logo",
                egui::ColorImage::from_rgba_unmultiplied([96, 96], &theme::logo_rgba(96)),
                egui::TextureOptions::LINEAR,
            ),
            background: false,
            background_on_start: start_in_background,
            quitting: false,
            tray: None,
            tray_failed: false,
            idle_since: None,
            background_had_work: false,
            background_from_start: false,
            background_minimized_at: None,
            told_about_background: false,
        };
        if app.store.settings.start_at_login {
            let _ = platform::set_start_at_login(true);
        }
        app.refresh();
        app
    }

    fn toast(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), error: false, until: Instant::now() + Duration::from_secs(4) });
    }

    fn toast_err(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), error: true, until: Instant::now() + Duration::from_secs(7) });
    }

    fn notify(&self, title: &str, body: &str) {
        if !self.store.settings.notifications {
            return;
        }
        if !platform::notifications_available() {
            return;
        }
        let (t, b) = (title.to_string(), body.to_string());
        std::thread::spawn(move || {
            let _ = platform::notification().summary(&t).body(&b).show();
        });
    }

    /// Like "notify", but wait until the system has the message. Use it just before the process ends.
    fn notify_and_wait(&self, title: &str, body: &str) {
        if self.store.settings.notifications && platform::notifications_available() {
            let _ = platform::notification().summary(title).body(body).show();
        }
    }

    fn meta(&mut self, hash: &str) -> &mut TaskMeta {
        self.dirty = true;
        self.store.tasks.entry(hash.to_string()).or_default()
    }

    fn task(&self, hash: &str) -> Option<&TaskView> {
        self.tasks.iter().find(|t| t.info_hash == hash)
    }

    // ---------- periodic work ----------

    fn refresh(&mut self) {
        let Some(engine) = &self.engine else { return };
        self.tasks = engine.snapshot();
        let now = Local::now();
        let settings = self.store.settings.clone();

        let (mut down, mut up) = (0.0, 0.0);
        let mut to_pause = vec![];
        let mut to_resume = vec![];
        let mut notes = vec![];
        let mut messages = vec![];
        for t in &self.tasks {
            down += t.down_bps;
            up += t.up_bps;
            let live = matches!(t.state, TaskState::Downloading | TaskState::Seeding);
            if live {
                self.live_since.entry(t.info_hash.clone()).or_insert_with(Instant::now);
            } else {
                self.live_since.remove(&t.info_hash);
            }
            if t.has_metadata && !self.kinds.contains_key(&t.info_hash) {
                let names = engine.file_names(t.id);
                let it = || names.iter().map(|(n, l)| (n.as_str(), *l));
                self.kinds.insert(t.info_hash.clone(), analysis::kind_of_torrent(it()));
                self.safety.insert(t.info_hash.clone(), analysis::safety_check(it()));
            }
            let meta = self.store.tasks.entry(t.info_hash.clone()).or_default();
            if live && meta.started_at.is_none() {
                meta.started_at = Some(now);
                self.dirty = true;
            }
            if t.finished && meta.completed_at.is_none() {
                meta.completed_at = Some(now);
                self.dirty = true;
            }
            if t.finished && !meta.notified_complete {
                meta.notified_complete = true;
                self.dirty = true;
                notes.push(t.name.clone());
            }
            if t.state == TaskState::Seeding && !meta.force_seed {
                if !settings.seed_after_download {
                    to_pause.push(t.id);
                } else if settings.stop_at_ratio_enabled && t.ratio() >= settings.stop_at_ratio as f64 {
                    meta.stopped_by_ratio = true;
                    self.dirty = true;
                    to_pause.push(t.id);
                    messages.push(format!("Stopped seeding \"{}\" at ratio {:.2}", t.name, t.ratio()));
                }
            }
            if let Some(at) = meta.scheduled_at {
                if at <= now {
                    meta.scheduled_at = None;
                    self.dirty = true;
                    if t.state == TaskState::Paused {
                        to_resume.push(t.id);
                        messages.push(format!("Scheduled download started: {}", t.name));
                    }
                }
            }
        }

        // Queue: start the oldest queued task when a slot is free.
        if settings.max_active_downloads > 0 {
            let active = self
                .tasks
                .iter()
                .filter(|t| matches!(t.state, TaskState::Downloading | TaskState::Checking))
                .count() as u32
                + to_resume.len() as u32;
            if active < settings.max_active_downloads {
                let mut queued: Vec<_> = self
                    .tasks
                    .iter()
                    .filter(|t| t.state == TaskState::Paused)
                    .filter_map(|t| {
                        let m = self.store.tasks.get(&t.info_hash)?;
                        m.queued.then_some((m.added_at, t.id, t.info_hash.clone()))
                    })
                    .collect();
                queued.sort();
                for (_, id, hash) in queued.into_iter().take((settings.max_active_downloads - active) as usize) {
                    to_resume.push(id);
                    if let Some(m) = self.store.tasks.get_mut(&hash) {
                        m.queued = false;
                    }
                    self.dirty = true;
                }
            }
        }

        for id in to_pause {
            engine.pause(id);
        }
        for id in to_resume {
            engine.resume(id);
        }
        for n in notes {
            self.notify("Download Completed", &n);
            self.toast(format!("Task completed: {n}"));
        }
        for m in messages {
            self.toast(m);
        }

        if self.speed_hist.len() >= 90 {
            self.speed_hist.pop_front();
        }
        self.speed_hist.push_back((down, up));

        // Details for the selected task.
        if let Some(sel) = self.selected.clone() {
            if let Some(t) = self.task(&sel) {
                let id = t.id;
                let engine = self.engine.as_ref().unwrap();
                self.detail = DetailCache {
                    hash: sel,
                    files: engine.files(id),
                    peers: if self.tab == Tab::Peers { engine.peers(id) } else { vec![] },
                    trackers: engine.trackers(id),
                };
            } else {
                self.selected = None;
            }
        }
    }

    fn check_disk_space(&mut self) {
        let Some(engine) = &self.engine else { return };
        let downloading: Vec<&TaskView> = self.tasks.iter().filter(|t| t.state == TaskState::Downloading).collect();
        if downloading.is_empty() {
            return;
        }
        let mut low = false;
        for t in &downloading {
            let dir = if t.output_folder.exists() { t.output_folder.clone() } else { self.store.settings.download_dir.clone() };
            if let Ok(free) = fs4::available_space(&dir) {
                if free < 256 * 1024 * 1024 {
                    low = true;
                }
            }
        }
        if low {
            for t in downloading {
                engine.pause(t.id);
            }
            self.notify("Insufficient Disk Space", "All downloads have been paused due to insufficient disk space.");
            self.toast_err("All downloads have been paused due to insufficient disk space.");
        }
    }

    fn check_clipboard(&mut self, ctx: &egui::Context) {
        if !self.store.settings.watch_clipboard || !ctx.input(|i| i.focused) {
            return;
        }
        let Some(cb) = self.clipboard.as_mut() else { return };
        let Ok(text) = cb.get_text() else { return };
        let text = text.trim().to_string();
        if text.len() > 4096 || self.store.seen_clipboard.contains(&text) {
            return;
        }
        if matches!(Source::parse(&text), Some(Source::Magnet(_)) | Some(Source::Url(_))) {
            let already = self.tasks.iter().any(|t| text.to_ascii_lowercase().contains(&t.info_hash));
            self.store.seen_clipboard.push(text.clone());
            if self.store.seen_clipboard.len() > 50 {
                self.store.seen_clipboard.remove(0);
            }
            self.dirty = true;
            if !already {
                self.clipboard_offer = Some(text);
            }
        }
    }

    fn handle_events(&mut self) {
        let Some(engine) = &self.engine else { return };
        for ev in engine.drain_events() {
            match ev {
                Event::PreviewReady(p) => {
                    if let Some(d) = self.add.as_mut().filter(|d| d.token == p.token) {
                        d.selected = vec![true; p.files.len()];
                        d.safety = Some(analysis::safety_check(p.files.iter().map(|(n, l)| (n.as_str(), *l))));
                        if p.already_added {
                            d.error = Some(format!("\"{}\" is already in your torrent list.", p.name));
                        }
                        d.state = AddState::Ready(p);
                    }
                }
                Event::PreviewFailed { token, error } => {
                    if let Some(d) = self.add.as_mut().filter(|d| d.token == token) {
                        d.state = AddState::Failed(error);
                    }
                }
                Event::Added { info_hash, name } => {
                    self.store.tasks.entry(info_hash).or_default();
                    self.dirty = true;
                    self.toast(format!("Task created: {name}"));
                }
                Event::Duplicate { name } => self.toast_err(format!("\"{name}\" is already in your torrent list.")),
                Event::AddFailed(e) => self.toast_err(format!("Unable to add torrent: {e}")),
                Event::Deleted { info_hash, with_files } => {
                    self.store.tasks.remove(&info_hash);
                    self.dirty = true;
                    if self.selected.as_deref() == Some(info_hash.as_str()) {
                        self.selected = None;
                    }
                    self.toast(if with_files { "The task and files have been deleted" } else { "The task has been deleted" });
                }
                Event::Error(e) => self.toast_err(e),
            }
        }
    }

    /// Links and files from a second launch, or from macOS. A second launch also shows the window.
    fn take_incoming(&mut self, ctx: &egui::Context) {
        let incoming: Vec<String> = std::mem::take(&mut *self.incoming.lock());
        if !incoming.is_empty() {
            debug_assert!(single_instance::SHOW.starts_with("--"));
            self.show_window(ctx);
            self.pending.extend(incoming.into_iter().filter(|a| !a.starts_with("--")));
        }
    }

    /// Files dropped on the window, and text pasted in it. Call only while the window shows.
    fn take_window_input(&mut self, ctx: &egui::Context) {
        // Files dropped on the window.
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            let p = f.path();
            if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent")) {
                self.pending.push_back(p.display().to_string());
            } else {
                self.toast_err("Only .torrent files can be added. Choose a valid torrent file and try again.");
            }
        }

        // Paste anywhere when no text field has focus.
        if ctx.memory(|m| m.focused().is_none()) && self.add.is_none() {
            let pasted: Vec<String> = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| if let egui::Event::Paste(s) = e { Some(s.clone()) } else { None })
                    .collect()
            });
            for s in pasted {
                if Source::parse(&s).is_some() {
                    self.pending.push_back(s);
                } else {
                    self.toast_err("Invalid magnet link or hash");
                }
            }
        }

        if self.add.is_none() {
            if let Some(next) = self.pending.pop_front() {
                self.open_add(Some(next));
            }
        }
    }

    // ---------- background mode ----------

    fn has_download_work(&self) -> bool {
        has_download_work(&self.tasks, &self.store.tasks)
    }

    /// The window close button. With background mode on, hide the window and keep going.
    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if self.quitting || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if self.background {
            // The system asks the hidden window to close, for example at log off. Quit.
            tracing::info!("close request while in the background: quitting");
            self.quitting = true;
            return;
        }
        if !self.store.settings.run_in_background {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        self.enter_background(ctx, false);
    }

    /// Hide the window and show the tray icon. "from_start" is true for a start at login,
    /// and false when the user closed the window.
    fn enter_background(&mut self, ctx: &egui::Context, from_start: bool) {
        if self.tray.is_none() && !self.tray_failed {
            match Tray::new(ctx) {
                Ok(t) => self.tray = Some(t),
                Err(e) => {
                    tracing::warn!("no tray icon: {e:#}");
                    self.tray_failed = true;
                }
            }
        }
        self.background = true;
        self.idle_since = None;
        self.background_had_work = false;
        self.background_from_start = from_start;
        if self.tray.is_some() && platform::can_hide_window() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            platform::show_in_dock(false);
            self.background_minimized_at = None;
        } else {
            // Without a tray icon, a hidden window cannot come back. Minimize it.
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            self.background_minimized_at = Some(Instant::now());
        }
        if let Some(t) = &mut self.tray {
            t.set_visible(true);
        }
        tracing::info!("running in the background");
        // Tell the user once where the window went. Not at login: the user did not close anything.
        if !from_start && !self.told_about_background {
            self.told_about_background = true;
            self.notify(
                "OpenTorrent is still running",
                &format!("Downloads continue in the background. Open OpenTorrent from the {}.", tray::PLACE),
            );
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        if self.background {
            tracing::info!("leaving the background");
        }
        self.background = false;
        self.idle_since = None;
        self.background_minimized_at = None;
        if let Some(t) = &mut self.tray {
            t.set_visible(false);
        }
        platform::show_in_dock(true);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.schedule_title_bar_refresh();
    }

    /// The window gets a new theme some time after we send it, and the window may still be
    /// hidden at start. So draw the title bar again a few times in the next 2 seconds.
    fn schedule_title_bar_refresh(&mut self) {
        let now = Instant::now();
        self.title_bar_refresh =
            [300, 1000, 2000].into_iter().map(|ms| now + Duration::from_millis(ms)).collect();
    }

    /// Close the window and end the process. Transfers stop.
    fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        self.store.save(&self.paths.config_file);
        self.dirty = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Tray clicks, the tray tooltip and the "quit when done" rule. Runs once a second.
    fn background_tick(&mut self, ctx: &egui::Context) {
        let actions = self.tray.as_ref().map(Tray::take_actions).unwrap_or_default();
        for a in actions {
            match a {
                tray::Action::Show => self.show_window(ctx),
                tray::Action::Quit => {
                    tracing::info!("quit from the tray");
                    self.quit(ctx);
                    return;
                }
            }
        }
        if !self.background {
            return;
        }
        // A minimized window that the user restored from the taskbar is no longer in the background.
        if let Some(at) = self.background_minimized_at {
            if at.elapsed() > Duration::from_secs(2) && ctx.input(|i| i.viewport().minimized) == Some(false) {
                self.show_window(ctx);
                return;
            }
        }
        let work = self.has_download_work();
        let downloading = self.tasks.iter().filter(|t| !t.finished && t.state == TaskState::Downloading).count();
        let down = self.speed_hist.back().map(|s| s.0).unwrap_or(0.0);
        if let Some(t) = &mut self.tray {
            t.set_tooltip(if downloading == 0 {
                "OpenTorrent\nNo active downloads".to_string()
            } else {
                format!("OpenTorrent\n{downloading} downloading, ⬇ {}", fmt_speed(down))
            });
        }
        if work {
            self.background_had_work = true;
            self.idle_since = None;
            return;
        }
        // Quit only when a download finished in the background, or when a start at login
        // found nothing to do. A window that the user closed stays in the tray.
        if !self.store.settings.quit_when_done || !(self.background_had_work || self.background_from_start) {
            return;
        }
        let since = *self.idle_since.get_or_insert_with(Instant::now);
        if since.elapsed() < IDLE_QUIT_AFTER {
            return;
        }
        if self.background_had_work {
            tracing::info!("all downloads are complete: quitting");
            self.notify_and_wait("Downloads Complete", "All downloads are complete. OpenTorrent has quit.");
        } else {
            tracing::info!("nothing to download in the background: quitting");
        }
        self.quit(ctx);
    }

    // ---------- actions ----------

    fn open_add(&mut self, text: Option<String>) {
        let token = self.next_token;
        self.next_token += 1;
        let mut d = AddDialog {
            input: text.clone().unwrap_or_default(),
            token,
            state: AddState::Input,
            folder: self.store.settings.download_dir.clone(),
            start: if self.store.settings.add_paused { StartMode::Paused } else { StartMode::Now },
            schedule_text: (Local::now() + chrono::Duration::hours(1)).format("%Y-%m-%d %H:%M").to_string(),
            selected: vec![],
            tags: String::new(),
            safety: None,
            risk_ack: false,
            error: None,
            source: None,
        };
        if let Some(t) = text {
            self.start_preview(&mut d, &t);
        }
        self.add = Some(d);
    }

    fn start_preview(&self, d: &mut AddDialog, text: &str) {
        let Some(engine) = &self.engine else { return };
        match Source::parse(text) {
            Some(src) => {
                d.token = d.token.wrapping_add(1000);
                d.source = Some(src.describe());
                d.state = AddState::Loading;
                d.error = None;
                engine.preview(d.token, src);
            }
            None => {
                d.state = AddState::Failed(
                    if text.trim().to_ascii_lowercase().ends_with(".torrent") {
                        "This .torrent file is damaged or cannot be read. Choose a different torrent file and try again."
                    } else {
                        "Invalid magnet link or hash"
                    }
                    .into(),
                )
            }
        }
    }

    fn confirm_add(&mut self) {
        let Some(d) = self.add.as_mut() else { return };
        let AddState::Ready(p) = &d.state else { return };
        let Some(engine) = &self.engine else { return };
        let scheduled = if d.start == StartMode::Scheduled {
            match NaiveDateTime::parse_from_str(d.schedule_text.trim(), "%Y-%m-%d %H:%M")
                .ok()
                .and_then(|n| Local.from_local_datetime(&n).single())
            {
                Some(t) if t > Local::now() => Some(t),
                Some(_) => {
                    d.error = Some("Please choose a future time.".into());
                    return;
                }
                None => {
                    d.error = Some("Use the format YYYY-MM-DD HH:MM.".into());
                    return;
                }
            }
        } else {
            None
        };
        let wanted: u64 = p.files.iter().zip(&d.selected).filter(|(_, s)| **s).map(|((_, l), _)| *l).sum();
        if let Ok(free) = fs4::available_space(existing_ancestor(&d.folder)) {
            if free < wanted {
                d.error = Some("Insufficient disk space. Please change the path or free up space.".into());
                return;
            }
        }
        let selected: Vec<usize> = d.selected.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| i).collect();
        if selected.is_empty() {
            d.error = Some("File not selected".into());
            return;
        }
        let only_files = if selected.len() == p.files.len() { None } else { Some(selected) };
        let s = &self.store.settings;
        let active = self.tasks.iter().filter(|t| matches!(t.state, TaskState::Downloading | TaskState::Checking)).count() as u32;
        let queue = d.start == StartMode::Now && s.max_active_downloads > 0 && active >= s.max_active_downloads;
        let paused = d.start != StartMode::Now || queue;
        let multi = p.files.len() > 1 || p.files.first().is_some_and(|(n, _)| n.contains('/') || n.contains('\\'));
        engine.add(AddRequest {
            torrent_bytes: p.torrent_bytes.clone(),
            name: p.name.clone(),
            multi_file: multi,
            folder: d.folder.clone(),
            only_files,
            paused,
            initial_peers: p.seen_peers.clone(),
        });
        let tags: Vec<String> = d.tags.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        let meta = TaskMeta { scheduled_at: scheduled, tags, queued: queue, source: d.source.clone(), ..Default::default() };
        let hash = p.info_hash.clone();
        if queue {
            self.toast("Task queued");
        }
        self.store.tasks.insert(hash.clone(), meta);
        self.dirty = true;
        self.selected = Some(hash);
        self.add = None;
    }

    fn pause_task(&mut self, t: &TaskView) {
        if let Some(e) = &self.engine {
            e.pause(t.id);
        }
        let m = self.meta(&t.info_hash);
        m.queued = false;
        m.force_seed = false;
    }

    fn start_task(&mut self, t: &TaskView) {
        if let Some(e) = &self.engine {
            e.resume(t.id);
        }
        let m = self.meta(&t.info_hash);
        m.scheduled_at = None;
        m.queued = false;
        if t.finished {
            m.force_seed = true;
            m.stopped_by_ratio = false;
        }
    }

    fn copy(&mut self, ctx: &egui::Context, text: String, msg: &str) {
        ctx.copy_text(text);
        self.toast(msg);
    }

    fn share(&mut self, ctx: &egui::Context, t: &TaskView) {
        if let Some(m) = self.engine.as_ref().and_then(|e| e.magnet_link(t.id)) {
            let msg = format!("Hey, I think you'd enjoy this torrent!\nOpen the link below in your torrent app.\nEnjoy!\n\n{m}");
            self.copy(ctx, msg, "Share message and link copied!");
        } else {
            self.toast_err("Share link unavailable.");
        }
    }

    fn export_logs(&mut self) {
        let src = crate::single_instance::log_file(&self.paths.log_dir);
        let Some(dest) = rfd::FileDialog::new().set_file_name("opentorrent-logs.txt").save_file() else { return };
        match std::fs::copy(&src, &dest) {
            Ok(_) => self.toast(format!("Logs Exported. Logs were saved to: {}", dest.display())),
            Err(e) => self.toast_err(format!("Unable to Export Logs: {e}")),
        }
    }

    fn visible_tasks(&self) -> Vec<TaskView> {
        let q = self.search.trim().to_lowercase();
        let mut v: Vec<TaskView> = self
            .tasks
            .iter()
            .filter(|t| {
                let meta = self.store.tasks.get(&t.info_hash);
                let ok_filter = match self.filter {
                    Filter::All => true,
                    Filter::Downloading => matches!(t.state, TaskState::Downloading | TaskState::Checking),
                    Filter::Seeding => t.state == TaskState::Seeding,
                    Filter::Completed => t.finished,
                    Filter::Paused => matches!(t.state, TaskState::Paused | TaskState::Error),
                    Filter::Scheduled => meta.is_some_and(|m| m.scheduled_at.is_some()),
                };
                let ok_kind = self.kind_filter.is_none_or(|k| self.kinds.get(&t.info_hash) == Some(&k));
                let ok_tag = self.tag_filter.as_ref().is_none_or(|tag| meta.is_some_and(|m| m.tags.contains(tag)));
                let ok_search = q.is_empty()
                    || t.name.to_lowercase().contains(&q)
                    || meta.is_some_and(|m| m.tags.iter().any(|x| x.to_lowercase().contains(&q)))
                    || (self.detail.hash == t.info_hash
                        && self.detail.files.iter().any(|f| f.path.to_lowercase().contains(&q)));
                ok_filter && ok_kind && ok_tag && ok_search
            })
            .cloned()
            .collect();
        let added = |t: &TaskView| self.store.tasks.get(&t.info_hash).map(|m| m.added_at);
        v.sort_by(|a, b| {
            let o = match self.sort {
                SortKey::Date => added(a).cmp(&added(b)),
                SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortKey::Size => a.total.cmp(&b.total),
                SortKey::Progress => a.progress().total_cmp(&b.progress()),
                SortKey::Speed => a.down_bps.total_cmp(&b.down_bps),
            };
            if self.sort_desc { o.reverse() } else { o }
        });
        v
    }

    fn health_of(&self, t: &TaskView) -> Health {
        let secs = self.live_since.get(&t.info_hash).map(|i| i.elapsed().as_secs()).unwrap_or(0);
        analysis::health(t.finished, matches!(t.state, TaskState::Downloading), t.seeders, t.live_peers, t.seen_peers, secs)
    }

    fn state_color(&self, p: &Palette, t: &TaskView) -> Color32 {
        match t.state {
            TaskState::Downloading => p.accent,
            TaskState::Seeding | TaskState::Completed => p.good,
            TaskState::Checking => p.warn,
            TaskState::Paused => p.dim,
            TaskState::Error => p.bad,
        }
    }

    fn state_label(&self, t: &TaskView) -> String {
        let m = self.store.tasks.get(&t.info_hash);
        if t.state == TaskState::Paused {
            if let Some(at) = m.and_then(|m| m.scheduled_at) {
                return format!("Scheduled · {}", at.format("%b %d %H:%M"));
            }
            if m.is_some_and(|m| m.queued) {
                return "Queued".into();
            }
        }
        if t.state == TaskState::Completed && m.is_some_and(|m| m.stopped_by_ratio) {
            return "Completed · ratio reached".into();
        }
        t.state.label().into()
    }
}

fn existing_ancestor(p: &std::path::Path) -> PathBuf {
    let mut cur = p.to_path_buf();
    while !cur.exists() {
        match cur.parent() {
            Some(par) => cur = par.to_path_buf(),
            None => break,
        }
    }
    cur
}

fn health_color(p: &Palette, h: Health) -> Color32 {
    match h {
        Health::Good => p.good,
        Health::Fair => p.warn,
        Health::Poor | Health::Dead => p.bad,
        Health::Checking | Health::Unknown => p.dim,
    }
}

fn risk_color(p: &Palette, r: Risk) -> Color32 {
    match r {
        Risk::None => p.good,
        Risk::Low => p.warn,
        Risk::Medium | Risk::High => p.bad,
    }
}

fn section(ui: &mut egui::Ui, p: &Palette, title: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(title).size(10.5).color(p.dim).strong());
    ui.add_space(2.0);
}

fn nav_item(ui: &mut egui::Ui, p: &Palette, icon: &str, label: &str, count: Option<usize>, active: bool) -> bool {
    let h = 30.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::click());
    let painter = ui.painter();
    if active {
        painter.rect_filled(rect, CornerRadius::same(8), p.accent_soft);
    } else if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(8), p.card);
    }
    let color = if active { p.accent } else { p.text };
    painter.text(
        rect.left_center() + egui::vec2(10.0, 0.0),
        egui::Align2::LEFT_CENTER,
        icon,
        egui::FontId::proportional(13.0),
        if active { p.accent } else { p.dim },
    );
    painter.text(
        rect.left_center() + egui::vec2(34.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.5),
        color,
    );
    if let Some(c) = count {
        painter.text(
            rect.right_center() - egui::vec2(10.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            c.to_string(),
            egui::FontId::proportional(11.5),
            p.dim,
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn accent_button(ui: &mut egui::Ui, p: &Palette, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE).strong())
            .fill(p.accent)
            .corner_radius(CornerRadius::same(9))
            .min_size(egui::vec2(0.0, 32.0)),
    )
}

impl eframe::App for SeedApp {
    /// eframe calls this before each frame, and also while the window is hidden.
    /// So all work that must continue in the background is here, not in "ui".
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.background_on_start) {
            tracing::info!("started with --minimized: going to the background");
            self.enter_background(ctx, true);
        }
        self.handle_events();
        if self.last_refresh.elapsed() >= Duration::from_millis(1000) {
            self.last_refresh = Instant::now();
            self.refresh();
            self.background_tick(ctx);
        }
        if self.last_disk_check.elapsed() >= Duration::from_secs(15) {
            self.last_disk_check = Instant::now();
            self.check_disk_space();
        }
        self.take_incoming(ctx);
        self.handle_close_request(ctx);
        if self.dirty && self.last_save.elapsed() > Duration::from_secs(2) {
            self.store.save(&self.paths.config_file);
            self.dirty = false;
            self.last_save = Instant::now();
        }
        ctx.request_repaint_after(Duration::from_millis(1000));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.store.save(&self.paths.config_file);
        single_instance::release(&self.paths.data_dir);
        tracing::info!("OpenTorrent stopped");
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.minimize_on_start {
            self.minimize_on_start = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        let wanted = (self.store.settings.theme, self.store.settings.accent);
        if self.applied_theme != Some(wanted) {
            theme::apply(&ctx, wanted.0, wanted.1);
            self.applied_theme = Some(wanted);
            self.schedule_title_bar_refresh();
        }
        let now = Instant::now();
        if self.title_bar_refresh.iter().any(|t| *t <= now) {
            self.title_bar_refresh.retain(|t| *t > now);
            platform::refresh_title_bar(frame);
        }
        if let Some(next) = self.title_bar_refresh.iter().min() {
            ctx.request_repaint_after(next.saturating_duration_since(now));
        }
        let p = theme::palette(ui.visuals().dark_mode, self.store.settings.accent);

        if self.last_clip_check.elapsed() >= Duration::from_secs(2) {
            self.last_clip_check = Instant::now();
            self.check_clipboard(&ctx);
        }
        self.take_window_input(&ctx);

        egui::Panel::left("sidebar")
            .exact_size(226.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(14, 16)))
            .show(ui, |ui| self.sidebar(ui, &p));

        if self.selected.is_some() {
            egui::Panel::right("details")
                .resizable(true)
                .default_size(380.0)
                .size_range(320.0..=620.0)
                .frame(egui::Frame::new().fill(p.bg).inner_margin(Margin::symmetric(18, 16)).stroke(egui::Stroke::new(1.0, p.border)))
                .show(ui, |ui| self.details(ui, &p));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(Margin::symmetric(22, 16)))
            .show(ui, |ui| {
                self.toolbar(ui, &p);
                self.banners(ui, &p);
                ui.add_space(8.0);
                self.task_list(ui, &p);
            });

        self.add_dialog(&ctx, &p);
        self.settings_window(&ctx, &p);
        self.stats_window(&ctx, &p);
        self.confirm_dialog(&ctx, &p);
        self.drop_overlay(&ctx, &p);
        self.toasts(&ctx, &p);

        ctx.request_repaint_after(Duration::from_millis(1000));
    }
}

impl SeedApp {
    fn sidebar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal(|ui| {
            ui.add(egui::Image::new((self.logo.id(), egui::vec2(30.0, 30.0))));
            ui.label(RichText::new("OpenTorrent").size(19.0).strong().color(p.text));
        });
        ui.add_space(14.0);
        ui.scope(|ui| {
            ui.set_width(ui.available_width());
            if accent_button(ui, p, "+  Add Torrent").clicked() {
                self.open_add(None);
            }
        });

        section(ui, p, "LIBRARY");
        for f in Filter::ALL {
            let count = self
                .tasks
                .iter()
                .filter(|t| {
                    let m = self.store.tasks.get(&t.info_hash);
                    match f {
                        Filter::All => true,
                        Filter::Downloading => matches!(t.state, TaskState::Downloading | TaskState::Checking),
                        Filter::Seeding => t.state == TaskState::Seeding,
                        Filter::Completed => t.finished,
                        Filter::Paused => matches!(t.state, TaskState::Paused | TaskState::Error),
                        Filter::Scheduled => m.is_some_and(|m| m.scheduled_at.is_some()),
                    }
                })
                .count();
            if nav_item(ui, p, f.icon(), f.label(), Some(count), self.filter == f) {
                self.filter = f;
            }
        }

        section(ui, p, "FILE TYPE");
        for k in [Kind::Video, Kind::Audio, Kind::Image, Kind::Other] {
            let count = self.kinds.values().filter(|x| **x == k).count();
            if nav_item(ui, p, k.glyph(), k.label(), Some(count), self.kind_filter == Some(k)) {
                self.kind_filter = if self.kind_filter == Some(k) { None } else { Some(k) };
            }
        }

        let mut tags: Vec<String> = self
            .tasks
            .iter()
            .filter_map(|t| self.store.tasks.get(&t.info_hash))
            .flat_map(|m| m.tags.iter().cloned())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        tags.sort();
        if !tags.is_empty() {
            section(ui, p, "TAGS");
            for tag in tags {
                let active = self.tag_filter.as_deref() == Some(tag.as_str());
                if nav_item(ui, p, "#", &tag, None, active) {
                    self.tag_filter = if active { None } else { Some(tag) };
                }
            }
        }

        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.horizontal(|ui| {
                if ui.button("⚙  Settings").clicked() {
                    self.settings_open = true;
                }
                if ui.button("📊  Statistics").clicked() {
                    self.stats_open = true;
                }
            });
            // With background mode on, the close button only hides the window.
            if self.store.settings.run_in_background
                && ui.button("Quit OpenTorrent").on_hover_text("Stop all transfers and close OpenTorrent").clicked()
            {
                let ctx = ui.ctx().clone();
                tracing::info!("quit from the window");
                self.quit(&ctx);
            }
            ui.add_space(6.0);
            let (d, u) = self.speed_hist.back().copied().unwrap_or((0.0, 0.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("⬇ {}", fmt_speed(d))).color(p.accent).strong());
                ui.label(RichText::new(format!("⬆ {}", fmt_speed(u))).color(p.dim));
            });
            let data: Vec<_> = self.speed_hist.iter().copied().collect();
            theme::sparkline(ui, &data, p);
            let l = &self.store.settings;
            if l.download_limit_kib > 0 || l.upload_limit_kib > 0 {
                ui.label(RichText::new("Speed limits on").size(11.0).color(p.warn));
            }
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.horizontal(|ui| {
            let title = match (self.kind_filter, &self.tag_filter) {
                (Some(k), _) => format!("{} · {}", self.filter.label(), k.label()),
                (None, Some(t)) => format!("{} · #{}", self.filter.label(), t),
                _ => self.filter.label().to_string(),
            };
            ui.label(RichText::new(title).size(20.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("⏹  Stop All").on_hover_text("Stop All Tasks").clicked() {
                    for t in self.tasks.clone() {
                        self.pause_task(&t);
                    }
                }
                if ui.button("▶  Start All").on_hover_text("Start All Tasks").clicked() {
                    for t in self.tasks.clone() {
                        if !t.finished {
                            self.start_task(&t);
                        }
                    }
                }
                let arrow = if self.sort_desc { "⬇" } else { "⬆" };
                if ui.button(arrow).on_hover_text(if self.sort_desc { "Descending" } else { "Ascending" }).clicked() {
                    self.sort_desc = !self.sort_desc;
                }
                egui::ComboBox::from_id_salt("sort")
                    .selected_text(self.sort.label())
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for k in SortKey::ALL {
                            ui.selectable_value(&mut self.sort, k, k.label());
                        }
                    });
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("🔍  Search your files")
                        .desired_width((ui.available_width() - 8.0).clamp(140.0, 320.0)),
                );
            });
        });
        let _ = p;
    }

    fn banners(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if let Some(err) = self.start_error.clone() {
            ui.add_space(8.0);
            egui::Frame::new().fill(p.card).stroke(egui::Stroke::new(1.0, p.bad)).corner_radius(10).inner_margin(12).show(ui, |ui| {
                ui.label(RichText::new("The torrent engine could not start").color(p.bad).strong());
                ui.label(err);
            });
        }
        if let Some(link) = self.clipboard_offer.clone() {
            ui.add_space(8.0);
            egui::Frame::new().fill(p.accent_soft).corner_radius(10).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("📋  A torrent link is on your clipboard").strong());
                    ui.label(RichText::new(truncate(&link, 60)).color(p.dim).size(12.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Dismiss").clicked() {
                            self.clipboard_offer = None;
                        }
                        if accent_button(ui, p, "Add").clicked() {
                            self.clipboard_offer = None;
                            self.pending.push_back(link);
                        }
                    });
                });
            });
        }
    }

    fn task_list(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let visible = self.visible_tasks();
        if visible.is_empty() {
            self.empty_state(ui, p);
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for t in visible {
                self.task_card(ui, p, &t);
                ui.add_space(8.0);
            }
        });
    }

    fn empty_state(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let any = !self.tasks.is_empty();
        ui.add_space(ui.available_height() * 0.18);
        ui.vertical_centered(|ui| {
            let w = ui.available_width().min(460.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 220.0), Sense::hover());
            ui.painter().rect(
                rect,
                CornerRadius::same(18),
                p.card,
                egui::Stroke::new(1.5, p.border),
                egui::StrokeKind::Inside,
            );
            let mut child = ui.new_child(UiBuilder::new().max_rect(rect.shrink(24.0)).layout(Layout::top_down(Align::Center)));
            child.add_space(18.0);
            if any {
                child.label(RichText::new("🔍").size(40.0));
            } else {
                child.add(egui::Image::new((self.logo.id(), egui::vec2(56.0, 56.0))));
            }
            child.add_space(8.0);
            child.label(RichText::new(if any { "No matching tasks." } else { "No tasks yet" }).size(17.0).strong());
            child.label(
                RichText::new(if any {
                    "Try another filter or search."
                } else {
                    "Drop a .torrent file or paste a magnet link to start"
                })
                .color(p.dim),
            );
            child.add_space(12.0);
            if !any && accent_button(&mut child, p, "+  Add torrent file or magnet link").clicked() {
                self.open_add(None);
            }
        });
    }

    fn task_card(&mut self, ui: &mut egui::Ui, p: &Palette, t: &TaskView) {
        let selected = self.selected.as_deref() == Some(t.info_hash.as_str());
        let kind = self.kinds.get(&t.info_hash).copied().unwrap_or(Kind::Other);
        let color = self.state_color(p, t);
        let health = self.health_of(t);
        let risk = self.safety.get(&t.info_hash).map(|s| s.risk).unwrap_or(Risk::None);
        let label = self.state_label(t);

        let resp = ui
            .scope_builder(UiBuilder::new().id_salt(&t.info_hash).sense(Sense::click()), |ui| {
                let hovered = ui.response().hovered();
                egui::Frame::new()
                    .fill(if hovered || selected { p.card_hover } else { p.card })
                    .stroke(egui::Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { p.accent } else { p.border }))
                    .corner_radius(12)
                    .inner_margin(Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (icon_rect, _) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), Sense::hover());
                            ui.painter().rect_filled(icon_rect, CornerRadius::same(10), p.accent_soft);
                            ui.painter().text(
                                icon_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                kind.glyph(),
                                egui::FontId::proportional(18.0),
                                p.text,
                            );
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let max_w = (ui.available_width() - 260.0).max(120.0);
                                    ui.add(
                                        egui::Label::new(RichText::new(&t.name).strong().size(14.0))
                                            .truncate()
                                            .halign(Align::LEFT),
                                    )
                                    .on_hover_text(&t.name);
                                    let _ = max_w;
                                    chip(ui, &label, color);
                                    if matches!(t.state, TaskState::Downloading) {
                                        chip(ui, health.label(), health_color(p, health)).on_hover_text(health.detail());
                                    }
                                    if risk >= Risk::Medium {
                                        chip(ui, "⚠ Risk", p.bad).on_hover_text(risk.advice());
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let (icon, tip) = match t.state {
                                            TaskState::Downloading | TaskState::Checking => ("⏸", "Pause Download"),
                                            TaskState::Seeding => ("⏹", "Stop Seeding"),
                                            TaskState::Completed => ("⬆", "Start Seeding"),
                                            _ => ("▶", "Continue Download"),
                                        };
                                        if ui.small_button(icon).on_hover_text(tip).clicked() {
                                            if matches!(t.state, TaskState::Downloading | TaskState::Checking | TaskState::Seeding) {
                                                self.pause_task(t);
                                            } else {
                                                self.start_task(t);
                                            }
                                        }
                                        if ui.small_button("🗁").on_hover_text("Show in folder").clicked() {
                                            platform::reveal(&reveal_target(t));
                                        }
                                    });
                                });
                                ui.add_space(4.0);
                                let fill = if t.finished { p.good } else { color };
                                thin_bar(ui, t.progress(), fill, p.track, 5.0);
                                ui.add_space(3.0);
                                let mut parts = vec![];
                                if t.has_metadata {
                                    if t.finished {
                                        parts.push(fmt_bytes(t.total));
                                    } else {
                                        parts.push(format!("{} of {}  ({:.1}%)", fmt_bytes(t.done), fmt_bytes(t.total), t.progress() * 100.0));
                                    }
                                }
                                if matches!(t.state, TaskState::Downloading | TaskState::Seeding) {
                                    if !t.finished {
                                        parts.push(format!("⬇ {}", fmt_speed(t.down_bps)));
                                    }
                                    parts.push(format!("⬆ {}", fmt_speed(t.up_bps)));
                                    parts.push(format!(
                                        "{} {} · {} {}",
                                        t.live_peers,
                                        if t.live_peers == 1 { "peer" } else { "peers" },
                                        t.seeders,
                                        if t.seeders == 1 { "seed" } else { "seeds" }
                                    ));
                                }
                                if let Some(eta) = t.eta_secs() {
                                    parts.push(format!("{} left", fmt_duration(eta)));
                                }
                                if t.finished {
                                    parts.push(format!("Ratio {:.2}", t.ratio()));
                                }
                                if let Some(e) = &t.error {
                                    parts.push(truncate(e, 80));
                                }
                                ui.label(RichText::new(parts.join("   ·   ")).size(12.0).color(p.dim));
                            });
                        });
                    });
            })
            .response;

        if resp.clicked() {
            self.selected = Some(t.info_hash.clone());
            self.last_refresh = Instant::now() - Duration::from_secs(5);
        }
        if resp.double_clicked() {
            platform::reveal(&reveal_target(t));
        }
        let ctx = ui.ctx().clone();
        resp.context_menu(|ui| self.task_menu(ui, &ctx, t));
    }

    fn task_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, t: &TaskView) {
        if matches!(t.state, TaskState::Downloading | TaskState::Checking | TaskState::Seeding) {
            if ui.button(if t.finished { "Stop Seeding" } else { "Pause" }).clicked() {
                self.pause_task(t);
                ui.close();
            }
        } else if ui.button(if t.finished { "Start Seeding" } else { "Start" }).clicked() {
            self.start_task(t);
            ui.close();
        }
        ui.separator();
        if ui.button("Show Task Info").clicked() {
            self.selected = Some(t.info_hash.clone());
            self.tab = Tab::Overview;
            ui.close();
        }
        if ui.button("Show in Folder").clicked() {
            platform::reveal(&reveal_target(t));
            ui.close();
        }
        if ui.button("Copy Magnet Link").clicked() {
            if let Some(m) = self.engine.as_ref().and_then(|e| e.magnet_link(t.id)) {
                self.copy(ctx, m, "Magnet link copied");
            }
            ui.close();
        }
        if ui.button("Share Torrent").clicked() {
            self.share(ctx, t);
            ui.close();
        }
        ui.separator();
        if ui.button(RichText::new("Delete…").color(Color32::from_rgb(239, 68, 68))).clicked() {
            self.confirm = Some(ConfirmDelete { id: t.id, name: t.name.clone() });
            ui.close();
        }
    }

    fn details(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(hash) = self.selected.clone() else { return };
        let Some(t) = self.task(&hash).cloned() else { return };
        let ctx = ui.ctx().clone();

        ui.horizontal(|ui| {
            ui.label(RichText::new("Task Info").size(12.0).color(p.dim).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("✕").clicked() {
                    self.selected = None;
                }
            });
        });
        ui.add(egui::Label::new(RichText::new(&t.name).size(17.0).strong()).wrap());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            chip(ui, &self.state_label(&t), self.state_color(p, &t));
            ui.label(RichText::new(format!("{:.1}%", t.progress() * 100.0)).color(p.dim));
        });
        ui.add_space(6.0);
        thin_bar(ui, t.progress(), if t.finished { p.good } else { p.accent }, p.track, 6.0);
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            if matches!(t.state, TaskState::Downloading | TaskState::Checking | TaskState::Seeding) {
                if ui.button(if t.finished { "⏹ Stop Seeding" } else { "⏸ Pause" }).clicked() {
                    self.pause_task(&t);
                }
            } else if ui.button(if t.finished { "⬆ Start Seeding" } else { "▶ Start" }).clicked() {
                self.start_task(&t);
            }
            if ui.button("🗁 Show").clicked() {
                platform::reveal(&reveal_target(&t));
            }
            if ui.button("🔗 Magnet").on_hover_text("Copy Magnet Link").clicked() {
                if let Some(m) = self.engine.as_ref().and_then(|e| e.magnet_link(t.id)) {
                    self.copy(&ctx, m, "Magnet link copied");
                }
            }
            if ui.button("🗑").on_hover_text("Delete").clicked() {
                self.confirm = Some(ConfirmDelete { id: t.id, name: t.name.clone() });
            }
        });
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            for (tab, name) in [(Tab::Overview, "Details"), (Tab::Files, "Files"), (Tab::Peers, "Peers"), (Tab::Trackers, "Trackers")] {
                let active = self.tab == tab;
                let r = ui.add(
                    egui::Button::new(RichText::new(name).color(if active { p.accent } else { p.dim }).strong())
                        .fill(if active { p.accent_soft } else { Color32::TRANSPARENT })
                        .stroke(egui::Stroke::NONE),
                );
                if r.clicked() {
                    self.tab = tab;
                    self.last_refresh = Instant::now() - Duration::from_secs(5);
                }
            }
        });
        ui.separator();

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.tab {
            Tab::Overview => self.overview_tab(ui, p, &t),
            Tab::Files => self.files_tab(ui, p, &t),
            Tab::Peers => self.peers_tab(ui, p),
            Tab::Trackers => {
                if self.detail.trackers.is_empty() {
                    ui.label(RichText::new("No trackers. Peers come from DHT.").color(p.dim));
                }
                for tr in &self.detail.trackers {
                    ui.label(RichText::new(tr).monospace().size(11.5));
                }
            }
        });
    }

    fn overview_tab(&mut self, ui: &mut egui::Ui, p: &Palette, t: &TaskView) {
        let ctx = ui.ctx().clone();
        let meta = self.store.tasks.get(&t.info_hash).cloned().unwrap_or_default();
        let health = self.health_of(t);

        if !t.finished {
            let c = health_color(p, health);
            card(ui, p, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Torrent Health:").strong());
                    chip(ui, health.label(), c);
                });
                ui.label(RichText::new(health.detail()).size(12.0).color(p.dim));
            });
        }
        if self.store.settings.safety_check {
            if let Some(rep) = self.safety.get(&t.info_hash).cloned() {
                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Safety check:").strong());
                        chip(ui, rep.risk.label(), risk_color(p, rep.risk));
                    });
                    ui.label(RichText::new(rep.risk.advice()).size(12.0).color(p.dim));
                    for s in &rep.signals {
                        ui.label(RichText::new(format!("• {s}")).size(12.0));
                    }
                    ui.label(
                        RichText::new("Local check of file names only. It does not scan file contents.")
                            .size(10.5)
                            .color(p.dim),
                    );
                    if rep.risk >= Risk::Medium && ui.button("Delete Task and Files").clicked() {
                        self.confirm = Some(ConfirmDelete { id: t.id, name: t.name.clone() });
                    }
                });
            }
        }

        let elapsed = meta.started_at.map(|s| (Local::now() - s).num_seconds().max(0) as u64);
        let rows: Vec<(&str, String)> = vec![
            ("Size", fmt_bytes(t.total)),
            ("Downloaded", fmt_bytes(t.done)),
            ("Uploaded", fmt_bytes(t.uploaded)),
            ("Ratio", format!("{:.2}", t.ratio())),
            ("Download Speed", fmt_speed(t.down_bps)),
            ("Upload Speed", fmt_speed(t.up_bps)),
            ("Peers", format!("{} connected · {} seeds · {} seen", t.live_peers, t.seeders, t.seen_peers)),
            ("Remaining time", t.eta_secs().map(fmt_duration).unwrap_or_else(|| "–".into())),
            ("Elapsed Time", elapsed.map(fmt_duration).unwrap_or_else(|| "–".into())),
            ("Start Date", meta.added_at.format("%Y-%m-%d %H:%M").to_string()),
            ("Completed", meta.completed_at.map(|c| c.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|| "–".into())),
        ];
        ui.add_space(6.0);
        egui::Grid::new("overview").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
            for (k, v) in rows {
                ui.label(RichText::new(k).color(p.dim));
                ui.label(v);
                ui.end_row();
            }
            ui.label(RichText::new("Saved as").color(p.dim));
            ui.add(egui::Label::new(RichText::new(t.output_folder.display().to_string()).size(12.0)).wrap());
            ui.end_row();
            ui.label(RichText::new("Info hash").color(p.dim));
            if ui
                .add(egui::Label::new(RichText::new(&t.info_hash).monospace().size(11.0)).sense(Sense::click()))
                .on_hover_text("Click to copy")
                .clicked()
            {
                self.copy(&ctx, t.info_hash.clone(), "Copied");
            }
            ui.end_row();
        });

        section(ui, p, "TAGS");
        ui.horizontal_wrapped(|ui| {
            let mut remove = None;
            for tag in &meta.tags {
                if chip(ui, &format!("#{tag}  ✕"), p.accent).interact(Sense::click()).clicked() {
                    remove = Some(tag.clone());
                }
            }
            if let Some(r) = remove {
                self.meta(&t.info_hash).tags.retain(|x| *x != r);
            }
            let resp = ui.add(egui::TextEdit::singleline(&mut self.new_tag).hint_text("Add tag").desired_width(110.0));
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let tag = self.new_tag.trim().trim_start_matches('#').to_string();
                if !tag.is_empty() && !meta.tags.contains(&tag) {
                    self.meta(&t.info_hash).tags.push(tag);
                }
                self.new_tag.clear();
            }
        });

        if let Some(at) = meta.scheduled_at {
            section(ui, p, "SCHEDULE");
            ui.horizontal(|ui| {
                ui.label(format!("Scheduled start: {}", at.format("%Y-%m-%d %H:%M")));
                if ui.button("Start now").clicked() {
                    self.start_task(t);
                }
            });
        }
    }

    fn files_tab(&mut self, ui: &mut egui::Ui, p: &Palette, t: &TaskView) {
        if self.detail.hash != t.info_hash || self.detail.files.is_empty() {
            ui.label(RichText::new("Retrieving file details...").color(p.dim));
            return;
        }
        let files = self.detail.files.clone();
        let mut changed: Option<HashSet<usize>> = None;
        let can_stream = self.engine.as_ref().is_some_and(|e| e.stream_port.is_some());
        for f in &files {
            card(ui, p, |ui| {
                ui.horizontal(|ui| {
                    let mut sel = f.selected;
                    if ui.checkbox(&mut sel, "").on_hover_text("Download this file").changed() {
                        let mut set: HashSet<usize> = files.iter().filter(|x| x.selected).map(|x| x.index).collect();
                        if sel {
                            set.insert(f.index);
                        } else {
                            set.remove(&f.index);
                        }
                        if !set.is_empty() {
                            changed = Some(set);
                        }
                    }
                    let name = f.path.rsplit(['/', '\\']).next().unwrap_or(&f.path);
                    ui.add(egui::Label::new(RichText::new(name).strong()).truncate()).on_hover_text(&f.path);
                });
                let frac = if f.len == 0 { 1.0 } else { f.done as f32 / f.len as f32 };
                thin_bar(ui, frac, if frac >= 1.0 { p.good } else { p.accent }, p.track, 4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} of {}", fmt_bytes(f.done), fmt_bytes(f.len))).size(11.5).color(p.dim));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let full = t.output_folder.join(&f.path);
                        if f.done >= f.len && ui.small_button("Open").clicked() {
                            if platform::open_path(&full).is_err() {
                                self.toast_err(format!("The downloaded file \"{}\" no longer exists. It may have been deleted or moved.", name_of(&f.path)));
                            }
                        }
                        if ui.small_button("🗁").clicked() {
                            platform::reveal(&full);
                        }
                        if can_stream && analysis::is_playable(&f.path) && f.selected {
                            let tip = "Watch while downloading. Opens VLC, IINA or mpv if installed.";
                            if ui.small_button(RichText::new("▶ Play").color(p.accent)).on_hover_text(tip).clicked() {
                                if let Some(url) = self.engine.as_ref().and_then(|e| e.stream_url(t.id, f.index)) {
                                    if t.state == TaskState::Paused {
                                        self.start_task(t);
                                    }
                                    platform::play_url(&url);
                                }
                            }
                        }
                    });
                });
            });
        }
        if let (Some(set), Some(e)) = (changed, &self.engine) {
            e.set_only_files(t.id, set);
            self.last_refresh = Instant::now() - Duration::from_secs(5);
        }
    }

    fn peers_tab(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.detail.peers.is_empty() {
            ui.label(RichText::new("No connected peers.").color(p.dim));
            return;
        }
        egui::Grid::new("peers").striped(true).num_columns(4).spacing([10.0, 4.0]).show(ui, |ui| {
            for h in ["Address", "Client", "⬇", "⬆"] {
                ui.label(RichText::new(h).color(p.dim).size(11.5));
            }
            ui.end_row();
            for peer in &self.detail.peers {
                ui.label(RichText::new(&peer.addr).monospace().size(11.0)).on_hover_text(&peer.state);
                ui.label(RichText::new(truncate(&peer.client, 18)).size(11.5));
                ui.label(RichText::new(fmt_bytes(peer.downloaded)).size(11.5));
                ui.label(RichText::new(fmt_bytes(peer.uploaded)).size(11.5));
                ui.end_row();
            }
        });
    }

    // ---------- dialogs ----------

    fn add_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        if self.add.is_none() {
            return;
        }
        let mut close = false;
        let mut confirm = false;
        let mut preview_text: Option<String> = None;
        let modal = egui::Modal::new(egui::Id::unique("add-dialog"))
            .frame(egui::Frame::new().fill(p.card).corner_radius(16).inner_margin(22).stroke(egui::Stroke::new(1.0, p.border)))
            .show(ctx, |ui| {
                let d = self.add.as_mut().unwrap();
                ui.set_width(560.0);
                ui.label(RichText::new("Add New Task").size(19.0).strong());
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut d.input)
                            .hint_text("Magnet link here, torrent URL or info hash")
                            .desired_width(ui.available_width() - 168.0),
                    );
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        preview_text = Some(d.input.clone());
                    }
                    if ui.button("Load").clicked() {
                        preview_text = Some(d.input.clone());
                    }
                    if ui.button("📄 Browse").on_hover_text("Choose a .torrent file").clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("Torrent", &["torrent"]).pick_file() {
                            d.input = f.display().to_string();
                            preview_text = Some(d.input.clone());
                        }
                    }
                });
                ui.add_space(10.0);

                match &d.state {
                    AddState::Input => {
                        ui.label(RichText::new("Paste a magnet link or choose a .torrent file.").color(p.dim));
                    }
                    AddState::Loading => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Retrieving file details...");
                        });
                    }
                    AddState::Failed(e) => {
                        ui.label(RichText::new(e).color(p.bad));
                    }
                    AddState::Ready(pv) => {
                        let pv = pv.clone();
                        ui.label(RichText::new(&pv.name).strong().size(15.0));
                        let total: u64 = pv.files.iter().zip(&d.selected).filter(|(_, s)| **s).map(|((_, l), _)| *l).sum();
                        ui.label(RichText::new(format!("{} files · {} selected", pv.files.len(), fmt_bytes(total))).color(p.dim));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.small_button("Select all").clicked() {
                                d.selected.iter_mut().for_each(|s| *s = true);
                            }
                            if ui.small_button("Select none").clicked() {
                                d.selected.iter_mut().for_each(|s| *s = false);
                            }
                            if ui.small_button("Playable files").clicked() {
                                for (i, (n, _)) in pv.files.iter().enumerate() {
                                    d.selected[i] = analysis::is_playable(n);
                                }
                            }
                        });
                        egui::Frame::new().fill(p.bg).corner_radius(10).inner_margin(8).show(ui, |ui| {
                            egui::ScrollArea::vertical().max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
                                for (i, (n, l)) in pv.files.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut d.selected[i], "");
                                        ui.label(analysis::kind_of_file(n).glyph());
                                        ui.add(egui::Label::new(n.as_str()).truncate());
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.label(RichText::new(fmt_bytes(*l)).color(p.dim).size(11.5));
                                        });
                                    });
                                }
                            });
                        });
                        if let Some(s) = &d.safety {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Safety check").strong());
                                chip(ui, s.risk.label(), risk_color(p, s.risk));
                            });
                            if s.risk != Risk::None {
                                ui.label(RichText::new(s.risk.advice()).size(12.0).color(p.dim));
                                for sig in &s.signals {
                                    ui.label(RichText::new(format!("• {sig}")).size(12.0));
                                }
                            }
                            if s.risk >= Risk::Medium {
                                ui.checkbox(&mut d.risk_ack, "I trust the source. Continue Anyway.");
                            }
                        }
                    }
                }

                ui.add_space(12.0);
                ui.separator();
                egui::Grid::new("add-opts").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label(RichText::new("Download to").color(p.dim));
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(d.folder.display().to_string()).truncate());
                        if ui.small_button("Choose").clicked() {
                            if let Some(f) = rfd::FileDialog::new().set_directory(&d.folder).pick_folder() {
                                d.folder = f;
                            }
                        }
                    });
                    ui.end_row();
                    ui.label(RichText::new("Start").color(p.dim));
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut d.start, StartMode::Now, "Start now");
                        ui.radio_value(&mut d.start, StartMode::Paused, "Add paused");
                        ui.radio_value(&mut d.start, StartMode::Scheduled, "Schedule download");
                    });
                    ui.end_row();
                    if d.start == StartMode::Scheduled {
                        ui.label(RichText::new("Scheduled start").color(p.dim));
                        ui.add(egui::TextEdit::singleline(&mut d.schedule_text).hint_text("YYYY-MM-DD HH:MM").desired_width(160.0));
                        ui.end_row();
                    }
                    ui.label(RichText::new("Tags").color(p.dim));
                    ui.add(egui::TextEdit::singleline(&mut d.tags).hint_text("movies, linux (comma separated)").desired_width(260.0));
                    ui.end_row();
                });

                if let Some(e) = &d.error {
                    ui.add_space(6.0);
                    ui.label(RichText::new(e).color(p.bad));
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ready = matches!(d.state, AddState::Ready(_));
                        let risky = d.safety.as_ref().is_some_and(|s| s.risk >= Risk::Medium) && !d.risk_ack;
                        let dup = matches!(&d.state, AddState::Ready(pv) if pv.already_added);
                        ui.add_enabled_ui(ready && !risky && !dup, |ui| {
                            if accent_button(ui, p, "Add").clicked() {
                                confirm = true;
                            }
                        });
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            });
        if let Some(text) = preview_text {
            let mut d = self.add.take().unwrap();
            self.start_preview(&mut d, &text);
            self.add = Some(d);
        }
        if confirm {
            self.confirm_add();
        }
        if close || modal.should_close() {
            self.add = None;
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(c) = &self.confirm else { return };
        let (id, name) = (c.id, c.name.clone());
        let mut done = false;
        let modal = egui::Modal::new(egui::Id::unique("confirm-delete"))
            .frame(egui::Frame::new().fill(p.card).corner_radius(16).inner_margin(22))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(RichText::new("Are you sure you want to delete this torrent?").size(16.0).strong());
                ui.add_space(4.0);
                ui.label(RichText::new(&name).color(p.dim));
                ui.add_space(8.0);
                ui.label(
                    RichText::new("\"Delete Task\" keeps the downloaded files on the disk.")
                        .size(12.0)
                        .color(p.dim),
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        done = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(egui::Button::new(RichText::new("Delete Task and Files").color(Color32::WHITE)).fill(p.bad))
                            .clicked()
                        {
                            if let Some(e) = &self.engine {
                                e.delete(id, true);
                            }
                            done = true;
                        }
                        if ui.button("Delete Task").clicked() {
                            if let Some(e) = &self.engine {
                                e.delete(id, false);
                            }
                            done = true;
                        }
                    });
                });
            });
        if done || modal.should_close() {
            if done {
                if let Some(t) = self.tasks.iter().find(|t| t.id == id) {
                    self.store.archived_downloaded += t.done;
                    self.store.archived_uploaded += t.uploaded;
                    self.dirty = true;
                }
            }
            self.confirm = None;
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.settings_open {
            return;
        }
        let before = self.store.settings.clone();
        let mut export = false;
        let mut make_default = false;
        let modal = egui::Modal::new(egui::Id::unique("settings"))
            .frame(egui::Frame::new().fill(p.card).corner_radius(16).inner_margin(0))
            .show(ctx, |ui| {
                ui.set_width(672.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    egui::Frame::new().fill(p.sidebar).inner_margin(14).corner_radius(CornerRadius { nw: 16, sw: 16, ne: 0, se: 0 }).show(ui, |ui| {
                        // The parent row is horizontal. Stack the menu items vertically.
                        ui.vertical(|ui| {
                            ui.set_width(160.0);
                            ui.set_min_height(470.0);
                            ui.label(RichText::new("Settings").size(17.0).strong());
                            ui.add_space(10.0);
                            for (tab, name, icon) in [
                                (SettingsTab::General, "General", "⚙"),
                                (SettingsTab::Transfers, "Transfers", "⬇"),
                                (SettingsTab::Appearance, "Appearance", "🎨"),
                                (SettingsTab::Advanced, "Advanced", "🔧"),
                                (SettingsTab::About, "About", "ℹ"),
                            ] {
                                if nav_item(ui, p, icon, name, None, self.settings_tab == tab) {
                                    self.settings_tab = tab;
                                }
                            }
                        });
                    });
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.set_min_height(470.0);
                        egui::Frame::new().inner_margin(22).show(ui, |ui| {
                            ui.set_width(440.0);
                            ui.set_min_height(400.0);
                            let s = &mut self.store.settings;
                            match self.settings_tab {
                                SettingsTab::General => {
                                    ui.label(RichText::new("Default Path").strong());
                                    ui.horizontal(|ui| {
                                        ui.add(egui::Label::new(s.download_dir.display().to_string()).truncate());
                                        if ui.button("Browse").clicked() {
                                            if let Some(f) = rfd::FileDialog::new().set_directory(&s.download_dir).pick_folder() {
                                                s.download_dir = f;
                                            }
                                        }
                                    });
                                    ui.add_space(10.0);
                                    ui.checkbox(&mut s.add_paused, "Add paused");
                                    ui.checkbox(&mut s.start_at_login, "Start OpenTorrent when your computer starts");
                                    ui.checkbox(&mut s.notifications, "Allow system notification");
                                    ui.checkbox(&mut s.watch_clipboard, "Offer to add torrent links found on the clipboard");
                                    ui.checkbox(&mut s.safety_check, "Safety check of file names before download");
                                    ui.add_space(12.0);
                                    ui.label(RichText::new("Background").strong());
                                    ui.checkbox(
                                        &mut s.run_in_background,
                                        format!("Keep downloading in the {} when you close the window", tray::PLACE),
                                    );
                                    ui.add_enabled_ui(s.run_in_background, |ui| {
                                        ui.checkbox(&mut s.quit_when_done, "Quit when all downloads are complete");
                                    });
                                    ui.label(
                                        RichText::new(if s.run_in_background && s.quit_when_done {
                                            "Closing the window always keeps OpenTorrent in the tray. It quits when the downloads in the background are complete, or when a start at login finds nothing to download. Seeding stops when OpenTorrent quits."
                                        } else if s.run_in_background {
                                            "OpenTorrent stays in the background until you click Quit OpenTorrent."
                                        } else {
                                            "Closing the window quits OpenTorrent and stops all transfers."
                                        })
                                        .size(11.5)
                                        .color(p.dim),
                                    );
                                    ui.add_space(12.0);
                                    ui.label(RichText::new("Default Torrent Client").strong());
                                    if ui.button("Make OpenTorrent your default torrent client").clicked() {
                                        make_default = true;
                                    }
                                }
                                SettingsTab::Transfers => {
                                    ui.label(RichText::new("Speed limits (KB/s, 0 = No Limit)").strong());
                                    egui::Grid::new("limits").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                                        ui.label("Download Speed Limit");
                                        ui.add(egui::DragValue::new(&mut s.download_limit_kib).range(0..=1_000_000).speed(16).suffix(" KB/s"));
                                        ui.end_row();
                                        ui.label("Upload Speed Limit");
                                        ui.add(egui::DragValue::new(&mut s.upload_limit_kib).range(0..=1_000_000).speed(16).suffix(" KB/s"));
                                        ui.end_row();
                                        ui.label("Max active downloads");
                                        ui.add(egui::DragValue::new(&mut s.max_active_downloads).range(0..=100));
                                        ui.end_row();
                                    });
                                    ui.label(RichText::new("Max active downloads: 0 = unlimited. Extra tasks wait in a queue.").size(11.5).color(p.dim));
                                    ui.add_space(12.0);
                                    ui.label(RichText::new("Seeding").strong());
                                    ui.checkbox(&mut s.seed_after_download, "Seeding after download");
                                    ui.add_enabled_ui(s.seed_after_download, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.checkbox(&mut s.stop_at_ratio_enabled, "Stop Seeding at Ratio");
                                            ui.add_enabled(
                                                s.stop_at_ratio_enabled,
                                                egui::DragValue::new(&mut s.stop_at_ratio).range(0.1..=100.0).speed(0.05).fixed_decimals(2),
                                            );
                                        });
                                    });
                                }
                                SettingsTab::Appearance => {
                                    ui.label(RichText::new("Appearance mode").strong());
                                    ui.horizontal(|ui| {
                                        ui.selectable_value(&mut s.theme, ThemeMode::System, "Follow System");
                                        ui.selectable_value(&mut s.theme, ThemeMode::Light, "Light");
                                        ui.selectable_value(&mut s.theme, ThemeMode::Dark, "Dark");
                                    });
                                    ui.add_space(14.0);
                                    ui.label(RichText::new("Accent color").strong());
                                    ui.horizontal_wrapped(|ui| {
                                        for a in Accent::ALL {
                                            let [r, g, b] = a.rgb();
                                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), Sense::click());
                                            ui.painter().circle_filled(rect.center(), 12.0, Color32::from_rgb(r, g, b));
                                            if s.accent == a {
                                                ui.painter().circle_stroke(rect.center(), 14.5, egui::Stroke::new(2.0, p.text));
                                            }
                                            if resp.on_hover_text(a.name()).clicked() {
                                                s.accent = a;
                                            }
                                        }
                                    });
                                }
                                SettingsTab::Advanced => {
                                    ui.label(RichText::new("Network").strong());
                                    ui.horizontal(|ui| {
                                        ui.label("Listening port (0 = random)");
                                        ui.add(egui::DragValue::new(&mut s.listen_port).range(0..=65535));
                                    });
                                    ui.checkbox(&mut s.enable_upnp, "Use UPnP port forwarding");
                                    ui.label(RichText::new("Network changes apply after a restart.").size(11.5).color(p.dim));
                                    ui.add_space(12.0);
                                    ui.label(RichText::new("Logs").strong());
                                    if ui.button("Export Logs...").clicked() {
                                        export = true;
                                    }
                                }
                                SettingsTab::About => {
                                    ui.horizontal(|ui| {
                                        ui.add(egui::Image::new((self.logo.id(), egui::vec2(40.0, 40.0))));
                                        ui.label(RichText::new("OpenTorrent").size(20.0).strong());
                                    });
                                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                                    ui.add_space(8.0);
                                    ui.label("A free BitTorrent client for Windows, macOS and Linux. No ads, no tracking, no paid tiers.");
                                    ui.add_space(8.0);
                                    ui.label(RichText::new("Open Source Licenses").strong());
                                    ui.label(
                                        RichText::new("Built with librqbit (Apache-2.0), egui/eframe (MIT/Apache-2.0), tokio (MIT) and other crates. Run \"cargo license\" in the source folder for the full list.")
                                            .size(12.0)
                                            .color(p.dim),
                                    );
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_space(22.0);
                                if accent_button(ui, p, "Done").clicked() {
                                    self.settings_open = false;
                                }
                            });
                        });
                        ui.add_space(18.0);
                    });
                });
            });
        if modal.should_close() {
            self.settings_open = false;
        }
        let s = &self.store.settings;
        if s.download_limit_kib != before.download_limit_kib || s.upload_limit_kib != before.upload_limit_kib {
            if let Some(e) = &self.engine {
                e.set_limits(s);
            }
        }
        if s.start_at_login != before.start_at_login {
            if let Err(e) = platform::set_start_at_login(s.start_at_login) {
                self.toast_err(format!("Start at Login: {e:#}"));
            }
        }
        if format!("{:?}", self.store.settings) != format!("{before:?}") {
            self.dirty = true;
            if self.store.settings.download_dir != before.download_dir {
                self.toast("New tasks will use the new download path.");
            }
        }
        if export {
            self.export_logs();
        }
        if make_default {
            match platform::make_default_client() {
                Ok(m) => self.toast(m),
                Err(e) => self.toast_err(format!("OpenTorrent could not become the default app: {e:#}")),
            }
        }
    }

    fn stats_window(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.stats_open {
            return;
        }
        let down: u64 = self.tasks.iter().map(|t| t.done).sum::<u64>() + self.store.archived_downloaded;
        let up: u64 = self.tasks.iter().map(|t| t.uploaded).sum::<u64>() + self.store.archived_uploaded;
        let ratio = if down == 0 { 0.0 } else { up as f64 / down as f64 };
        let modal = egui::Modal::new(egui::Id::unique("stats"))
            .frame(egui::Frame::new().fill(p.card).corner_radius(16).inner_margin(22))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new("Statistics").size(19.0).strong());
                ui.add_space(12.0);
                let big = |ui: &mut egui::Ui, k: &str, v: String| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(k).color(p.dim).size(12.0));
                        ui.label(RichText::new(v).size(20.0).strong());
                    });
                };
                ui.horizontal(|ui| {
                    big(ui, "Total Downloaded:", fmt_bytes(down));
                    ui.add_space(24.0);
                    big(ui, "Total Uploaded:", fmt_bytes(up));
                    ui.add_space(24.0);
                    big(ui, "Ratio:", format!("{ratio:.2}"));
                });
                ui.add_space(12.0);
                let count = |s: TaskState| self.tasks.iter().filter(|t| t.state == s).count();
                ui.label(format!(
                    "{} tasks · {} downloading · {} seeding · {} paused",
                    self.tasks.len(),
                    count(TaskState::Downloading),
                    count(TaskState::Seeding),
                    count(TaskState::Paused)
                ));
                ui.label(format!("Session time: {}", fmt_duration(self.started_at.elapsed().as_secs())));
                if let Some(port) = self.engine.as_ref().and_then(|e| e.session.announce_port()) {
                    ui.label(format!("Listening port: {port}"));
                }
                ui.add_space(8.0);
                let data: Vec<_> = self.speed_hist.iter().copied().collect();
                theme::sparkline(ui, &data, p);
                ui.add_space(12.0);
                if ui.button("Close").clicked() {
                    self.stats_open = false;
                }
            });
        if modal.should_close() {
            self.stats_open = false;
        }
    }

    fn drop_overlay(&self, ctx: &egui::Context, p: &Palette) {
        if !ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            return;
        }
        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
        painter.rect_filled(rect, 0, Color32::from_black_alpha(150));
        painter.rect_stroke(rect.shrink(24.0), CornerRadius::same(20), egui::Stroke::new(3.0, p.accent), egui::StrokeKind::Inside);
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Drop .torrent files to add them", egui::FontId::proportional(24.0), Color32::WHITE);
    }

    fn toasts(&mut self, ctx: &egui::Context, p: &Palette) {
        let now = Instant::now();
        self.toasts.retain(|t| t.until > now);
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-18.0, -18.0))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                for t in self.toasts.iter().rev().take(4) {
                    egui::Frame::new()
                        .fill(if p.dark { Color32::from_rgb(36, 40, 50) } else { Color32::from_rgb(30, 33, 41) })
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(14, 10))
                        .stroke(egui::Stroke::new(1.0, if t.error { p.bad } else { p.accent }))
                        .show(ui, |ui| {
                            ui.set_max_width(360.0);
                            ui.label(RichText::new(&t.text).color(Color32::WHITE));
                        });
                    ui.add_space(6.0);
                }
            });
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

fn card(ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(p.card)
        .stroke(egui::Stroke::new(1.0, p.border))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    ui.add_space(8.0);
}

fn reveal_target(t: &TaskView) -> PathBuf {
    t.output_folder.clone()
}

/// True while a download runs, waits in the queue or waits for its start time.
/// Seeding, paused and failed tasks do not count.
fn has_download_work(tasks: &[TaskView], metas: &HashMap<String, TaskMeta>) -> bool {
    tasks.iter().any(|t| {
        let waiting = metas.get(&t.info_hash).is_some_and(|m| m.queued || m.scheduled_at.is_some());
        !t.finished && (waiting || matches!(t.state, TaskState::Downloading | TaskState::Checking))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(hash: &str, state: TaskState, finished: bool) -> TaskView {
        TaskView {
            id: 0,
            info_hash: hash.into(),
            name: hash.into(),
            state,
            finished,
            has_metadata: true,
            total: 100,
            done: if finished { 100 } else { 10 },
            uploaded: 0,
            down_bps: 0.0,
            up_bps: 0.0,
            live_peers: 0,
            seeders: 0,
            seen_peers: 0,
            error: None,
            output_folder: PathBuf::new(),
        }
    }

    #[test]
    fn no_tasks_is_no_work() {
        assert!(!has_download_work(&[], &HashMap::new()));
    }

    #[test]
    fn downloading_and_checking_are_work() {
        let none = HashMap::new();
        assert!(has_download_work(&[task("a", TaskState::Downloading, false)], &none));
        assert!(has_download_work(&[task("a", TaskState::Checking, false)], &none));
    }

    #[test]
    fn seeding_completed_paused_and_failed_are_not_work() {
        let none = HashMap::new();
        let tasks = [
            task("a", TaskState::Seeding, true),
            task("b", TaskState::Completed, true),
            task("c", TaskState::Paused, false),
            task("d", TaskState::Error, false),
        ];
        assert!(!has_download_work(&tasks, &none));
    }

    #[test]
    fn queued_or_scheduled_downloads_are_work() {
        let tasks = [task("a", TaskState::Paused, false)];
        let mut metas = HashMap::new();
        metas.insert("a".to_string(), TaskMeta { queued: true, ..Default::default() });
        assert!(has_download_work(&tasks, &metas));
        metas.insert("a".to_string(), TaskMeta { scheduled_at: Some(Local::now()), ..Default::default() });
        assert!(has_download_work(&tasks, &metas));
    }

    #[test]
    fn a_finished_task_that_is_still_marked_queued_is_not_work() {
        let tasks = [task("a", TaskState::Completed, true)];
        let mut metas = HashMap::new();
        metas.insert("a".to_string(), TaskMeta { queued: true, ..Default::default() });
        assert!(!has_download_work(&tasks, &metas));
    }
}

fn name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n).collect::<String>()) }
}

impl Drop for SeedApp {
    fn drop(&mut self) {
        self.store.save(&self.paths.config_file);
        if let Some(e) = self.engine.take() {
            e.shutdown();
        }
    }
}

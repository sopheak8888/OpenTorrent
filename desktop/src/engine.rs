//! A thin layer over the librqbit session. The UI thread calls it; work runs on tokio.

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use bytes::Bytes;
use librqbit::api::{Api, TorrentIdOrHash};
use librqbit::http_api::{HttpApi, HttpApiOptions};
use librqbit::http_api_types::PeerStatsFilter;
use librqbit::limits::LimitsConfig;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ListenerMode, ListenerOptions, Session,
    SessionOptions, SessionPersistenceConfig, TorrentStatsState,
};
use eframe::egui;
use parking_lot::Mutex;

use crate::settings::Settings;

pub const CLIENT_NAME: &str = concat!("OpenTorrent ", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Debug)]
pub enum Source {
    Magnet(String),
    Url(String),
    File(PathBuf),
}

impl Source {
    /// Read a line of text and decide if it is a magnet link, a URL, an info hash or a path.
    pub fn parse(text: &str) -> Option<Source> {
        let t = text.trim().trim_matches('"');
        if t.is_empty() {
            return None;
        }
        let lower = t.to_ascii_lowercase();
        if lower.starts_with("magnet:?") {
            return Some(Source::Magnet(t.to_string()));
        }
        if (lower.starts_with("http://") || lower.starts_with("https://")) && !t.contains(char::is_whitespace) {
            return Some(Source::Url(t.to_string()));
        }
        let is_hex40 = t.len() == 40 && t.chars().all(|c| c.is_ascii_hexdigit());
        let is_b32 = t.len() == 32 && t.chars().all(|c| c.is_ascii_alphanumeric());
        if is_hex40 || is_b32 {
            return Some(Source::Magnet(format!("magnet:?xt=urn:btih:{t}")));
        }
        let path = t.strip_prefix("file://").unwrap_or(t);
        let p = PathBuf::from(path);
        if lower.ends_with(".torrent") && p.is_file() {
            return Some(Source::File(p));
        }
        None
    }

    pub fn describe(&self) -> String {
        match self {
            Source::Magnet(m) => m.clone(),
            Source::Url(u) => u.clone(),
            Source::File(p) => p.display().to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Preview {
    pub token: u64,
    pub info_hash: String,
    pub name: String,
    pub files: Vec<(String, u64)>,
    pub torrent_bytes: Bytes,
    pub seen_peers: Vec<SocketAddr>,
    pub already_added: bool,
}

#[derive(Clone, Debug)]
pub struct AddRequest {
    pub torrent_bytes: Bytes,
    pub name: String,
    pub multi_file: bool,
    pub folder: PathBuf,
    pub only_files: Option<Vec<usize>>,
    pub paused: bool,
    pub initial_peers: Vec<SocketAddr>,
}

#[derive(Debug)]
pub enum Event {
    PreviewReady(Preview),
    PreviewFailed { token: u64, error: String },
    Added { info_hash: String, name: String },
    Duplicate { name: String },
    AddFailed(String),
    Deleted { info_hash: String, with_files: bool },
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    Checking,
    Downloading,
    Seeding,
    Paused,
    Completed,
    Error,
}

impl TaskState {
    pub fn label(self) -> &'static str {
        match self {
            TaskState::Checking => "Checking",
            TaskState::Downloading => "Downloading",
            TaskState::Seeding => "Seeding",
            TaskState::Paused => "Paused",
            TaskState::Completed => "Completed",
            TaskState::Error => "Error",
        }
    }
}

#[derive(Clone, Debug)]
pub struct TaskView {
    pub id: usize,
    pub info_hash: String,
    pub name: String,
    pub state: TaskState,
    pub finished: bool,
    pub has_metadata: bool,
    pub total: u64,
    pub done: u64,
    pub uploaded: u64,
    pub down_bps: f64,
    pub up_bps: f64,
    pub live_peers: u32,
    pub seeders: u32,
    pub seen_peers: u32,
    pub error: Option<String>,
    pub output_folder: PathBuf,
}

impl TaskView {
    pub fn progress(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.done as f64 / self.total as f64) as f32 }
    }
    pub fn ratio(&self) -> f64 {
        if self.done == 0 { 0.0 } else { self.uploaded as f64 / self.done as f64 }
    }
    pub fn eta_secs(&self) -> Option<u64> {
        if self.finished || self.down_bps < 1.0 {
            return None;
        }
        Some(((self.total.saturating_sub(self.done)) as f64 / self.down_bps) as u64)
    }
}

#[derive(Clone, Debug)]
pub struct FileView {
    pub index: usize,
    pub path: String,
    pub len: u64,
    pub done: u64,
    pub selected: bool,
}

#[derive(Clone, Debug)]
pub struct PeerView {
    pub addr: String,
    pub client: String,
    pub state: String,
    pub downloaded: u64,
    pub uploaded: u64,
}

pub struct Engine {
    rt: tokio::runtime::Runtime,
    pub session: Arc<Session>,
    api: Api,
    pub stream_port: Option<u16>,
    events: Arc<Mutex<Vec<Event>>>,
    ctx: egui::Context,
}

fn limits(s: &Settings) -> LimitsConfig {
    LimitsConfig {
        download_bps: NonZeroU32::new(s.download_limit_kib.saturating_mul(1024)),
        upload_bps: NonZeroU32::new(s.upload_limit_kib.saturating_mul(1024)),
    }
}

impl Engine {
    pub fn start(settings: &Settings, session_dir: &Path, ctx: egui::Context) -> anyhow::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("opentorrent-net")
            .build()?;
        let _ = librqbit::try_increase_nofile_limit();
        let opts = SessionOptions {
            fastresume: true,
            persistence: Some(SessionPersistenceConfig::Json { folder: Some(session_dir.to_path_buf()) }),
            listen: Some(ListenerOptions {
                mode: ListenerMode::TcpAndUtp,
                listen_addr: (std::net::Ipv6Addr::UNSPECIFIED, settings.listen_port).into(),
                enable_upnp_port_forwarding: settings.enable_upnp,
                ..Default::default()
            }),
            ratelimits: limits(settings),
            client_name_and_version: Some(CLIENT_NAME.to_string()),
            ..Default::default()
        };
        let session = rt
            .block_on(Session::new_with_opts(settings.download_dir.clone(), opts))
            .context("could not start the torrent session")?;
        let api = Api::new(session.clone(), None, None);

        // A local, read-only HTTP server. It streams files to a media player while they download.
        let stream_port = rt.block_on(async {
            let addr: SocketAddr = (Ipv4Addr::LOCALHOST, 0).into();
            let listener = librqbit_dualstack_sockets::TcpListener::bind_tcp(
                addr,
                librqbit_dualstack_sockets::BindOpts { request_dualstack: false, ..Default::default() },
            )
            .ok()?;
            let port = listener.bind_addr().port();
            let http = HttpApi::new(api.clone(), Some(HttpApiOptions { read_only: true, ..Default::default() }));
            tokio::spawn(async move {
                if let Err(e) = http.make_http_api_and_run(listener, None).await {
                    tracing::error!("stream server stopped: {e:#}");
                }
            });
            Some(port)
        });

        Ok(Self { rt, session, api, stream_port, events: Default::default(), ctx })
    }

    pub fn drain_events(&self) -> Vec<Event> {
        std::mem::take(&mut *self.events.lock())
    }

    fn spawn<F>(&self, fut: F)
    where
        F: std::future::Future<Output = Option<Event>> + Send + 'static,
    {
        let events = self.events.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn(async move {
            if let Some(ev) = fut.await {
                events.lock().push(ev);
                ctx.request_repaint();
            }
        });
    }

    pub fn set_limits(&self, settings: &Settings) {
        let l = limits(settings);
        self.session.ratelimits.set_download_bps(l.download_bps);
        self.session.ratelimits.set_upload_bps(l.upload_bps);
    }

    pub fn snapshot(&self) -> Vec<TaskView> {
        self.session.with_torrents(|it| {
            it.map(|(id, h)| {
                let s = h.stats();
                let live = s.live.as_ref();
                let state = if s.error.is_some() {
                    TaskState::Error
                } else {
                    match s.state {
                        TorrentStatsState::Initializing { .. } => TaskState::Checking,
                        TorrentStatsState::Live if s.finished => TaskState::Seeding,
                        TorrentStatsState::Live => TaskState::Downloading,
                        TorrentStatsState::Paused if s.finished => TaskState::Completed,
                        TorrentStatsState::Paused => TaskState::Paused,
                        TorrentStatsState::Error => TaskState::Error,
                    }
                };
                let ps = live.map(|l| &l.snapshot.peer_stats);
                TaskView {
                    id,
                    info_hash: h.info_hash().as_string(),
                    name: h.name().unwrap_or_else(|| "Retrieving file details...".into()),
                    state,
                    finished: s.finished,
                    has_metadata: h.with_metadata(|_| ()).is_ok(),
                    total: s.total_bytes,
                    done: s.progress_bytes,
                    uploaded: s.uploaded_bytes,
                    down_bps: live.map(|l| l.download_speed.mbps * 1048576.0).unwrap_or(0.0),
                    up_bps: live.map(|l| l.upload_speed.mbps * 1048576.0).unwrap_or(0.0),
                    live_peers: ps.map(|p| p.live).unwrap_or(0),
                    seeders: ps.map(|p| p.live_seeders).unwrap_or(0),
                    seen_peers: ps.map(|p| p.seen).unwrap_or(0),
                    error: s.error.clone(),
                    output_folder: h.output_folder().to_path_buf(),
                }
            })
            .collect()
        })
    }

    pub fn file_names(&self, id: usize) -> Vec<(String, u64)> {
        self.session
            .get(TorrentIdOrHash::Id(id))
            .and_then(|h| {
                h.with_metadata(|m| {
                    m.file_infos
                        .iter()
                        .map(|f| (f.relative_filename.to_string_lossy().into_owned(), f.len))
                        .collect()
                })
                .ok()
            })
            .unwrap_or_default()
    }

    pub fn files(&self, id: usize) -> Vec<FileView> {
        let Some(h) = self.session.get(TorrentIdOrHash::Id(id)) else { return vec![] };
        let stats = h.stats();
        let only: Option<HashSet<usize>> = h.only_files().map(|v| v.into_iter().collect());
        h.with_metadata(|m| {
            m.file_infos
                .iter()
                .enumerate()
                .map(|(i, f)| FileView {
                    index: i,
                    path: f.relative_filename.to_string_lossy().into_owned(),
                    len: f.len,
                    done: stats.file_progress.get(i).copied().unwrap_or(0),
                    selected: only.as_ref().is_none_or(|s| s.contains(&i)),
                })
                .collect()
        })
        .unwrap_or_default()
    }

    pub fn trackers(&self, id: usize) -> Vec<String> {
        self.session
            .get(TorrentIdOrHash::Id(id))
            .map(|h| {
                let mut v: Vec<String> = h.shared().trackers.iter().map(|u| u.to_string()).collect();
                v.sort();
                v
            })
            .unwrap_or_default()
    }

    pub fn peers(&self, id: usize) -> Vec<PeerView> {
        let Ok(snap) = self.api.api_peer_stats(TorrentIdOrHash::Id(id), PeerStatsFilter::default()) else {
            return vec![];
        };
        let mut v: Vec<PeerView> = snap
            .peers
            .into_iter()
            .map(|(addr, p)| PeerView {
                addr,
                client: p.client_name.unwrap_or_default(),
                state: p.state.to_string(),
                downloaded: p.counters.fetched_bytes,
                uploaded: p.counters.uploaded_bytes,
            })
            .collect();
        v.sort_by(|a, b| b.downloaded.cmp(&a.downloaded));
        v
    }

    pub fn magnet_link(&self, id: usize) -> Option<String> {
        let h = self.session.get(TorrentIdOrHash::Id(id))?;
        let mut s = format!("magnet:?xt=urn:btih:{}", h.info_hash().as_string());
        if let Some(n) = h.name() {
            s.push_str("&dn=");
            s.push_str(&url_encode(&n));
        }
        let mut trackers: Vec<_> = h.shared().trackers.iter().map(|u| u.to_string()).collect();
        trackers.sort();
        for t in trackers {
            s.push_str("&tr=");
            s.push_str(&url_encode(&t));
        }
        Some(s)
    }

    pub fn stream_url(&self, id: usize, file: usize) -> Option<String> {
        self.stream_port.map(|p| format!("http://127.0.0.1:{p}/torrents/{id}/stream/{file}"))
    }

    /// Resolve the torrent metadata without starting a download. Magnet links ask DHT and trackers.
    pub fn preview(&self, token: u64, source: Source) {
        let session = self.session.clone();
        self.spawn(async move {
            let add = match &source {
                Source::Magnet(m) => AddTorrent::from_url(m.clone()),
                Source::Url(u) => AddTorrent::from_url(u.clone()),
                Source::File(p) => match tokio::fs::read(p).await {
                    Ok(b) => AddTorrent::from_bytes(b),
                    Err(e) => {
                        return Some(Event::PreviewFailed { token, error: format!("The torrent file could not be read: {e}") })
                    }
                },
            };
            let opts = AddTorrentOptions { list_only: true, ..Default::default() };
            let res = tokio::time::timeout(Duration::from_secs(180), session.add_torrent(add, Some(opts))).await;
            Some(match res {
                Err(_) => Event::PreviewFailed {
                    token,
                    error: "No peers answered with the file details. Check the link and try again.".into(),
                },
                Ok(Err(e)) => Event::PreviewFailed { token, error: format!("{e:#}") },
                Ok(Ok(AddTorrentResponse::ListOnly(r))) => {
                    let info_hash = r.info_hash.as_string();
                    let already = session.get(TorrentIdOrHash::Hash(r.info_hash)).is_some();
                    let name = r.info.name().map(|c| c.into_owned()).unwrap_or_else(|| info_hash.clone());
                    let files = r
                        .info
                        .iter_file_details()
                        .map(|fd| (fd.filename.to_string(), fd.len))
                        .collect();
                    Event::PreviewReady(Preview {
                        token,
                        info_hash,
                        name,
                        files,
                        torrent_bytes: r.torrent_bytes,
                        seen_peers: r.seen_peers,
                        already_added: already,
                    })
                }
                Ok(Ok(AddTorrentResponse::AlreadyManaged(_, h))) => {
                    Event::Duplicate { name: h.name().unwrap_or_default() }
                }
                Ok(Ok(AddTorrentResponse::Added(..))) => Event::Error("unexpected add during preview".into()),
            })
        });
    }

    pub fn add(&self, req: AddRequest) {
        let session = self.session.clone();
        self.spawn(async move {
            let folder = if req.multi_file { req.folder.join(sanitize(&req.name)) } else { req.folder.clone() };
            let opts = AddTorrentOptions {
                paused: req.paused,
                only_files: req.only_files.clone(),
                output_folder: Some(folder.to_string_lossy().into_owned()),
                overwrite: true,
                initial_peers: if req.initial_peers.is_empty() { None } else { Some(req.initial_peers.clone()) },
                ..Default::default()
            };
            Some(match session.add_torrent(AddTorrent::from_bytes(req.torrent_bytes), Some(opts)).await {
                Ok(AddTorrentResponse::Added(_, h)) => {
                    Event::Added { info_hash: h.info_hash().as_string(), name: h.name().unwrap_or(req.name) }
                }
                Ok(AddTorrentResponse::AlreadyManaged(_, h)) => Event::Duplicate { name: h.name().unwrap_or(req.name) },
                Ok(AddTorrentResponse::ListOnly(_)) => Event::AddFailed("The torrent file could not be added.".into()),
                Err(e) => Event::AddFailed(format!("{e:#}")),
            })
        });
    }

    pub fn pause(&self, id: usize) {
        let session = self.session.clone();
        self.spawn(async move {
            let h = session.get(TorrentIdOrHash::Id(id))?;
            if h.is_paused() {
                return None;
            }
            session.pause(&h).await.err().map(|e| Event::Error(format!("{e:#}")))
        });
    }

    pub fn resume(&self, id: usize) {
        let session = self.session.clone();
        self.spawn(async move {
            let h = session.get(TorrentIdOrHash::Id(id))?;
            if !h.is_paused() {
                return None;
            }
            session.unpause(&h).await.err().map(|e| Event::Error(format!("{e:#}")))
        });
    }

    pub fn delete(&self, id: usize, with_files: bool) {
        let session = self.session.clone();
        self.spawn(async move {
            let info_hash = session.get(TorrentIdOrHash::Id(id))?.info_hash().as_string();
            Some(match session.delete(TorrentIdOrHash::Id(id), with_files).await {
                Ok(()) => Event::Deleted { info_hash, with_files },
                Err(e) => Event::Error(format!("{e:#}")),
            })
        });
    }

    pub fn set_only_files(&self, id: usize, files: HashSet<usize>) {
        let session = self.session.clone();
        self.spawn(async move {
            let h = session.get(TorrentIdOrHash::Id(id))?;
            session.update_only_files(&h, &files).await.err().map(|e| Event::Error(format!("{e:#}")))
        });
    }

    pub fn shutdown(self) {
        let session = self.session.clone();
        self.rt.block_on(async move {
            let _ = tokio::time::timeout(Duration::from_secs(5), session.stop()).await;
        });
        self.rt.shutdown_timeout(Duration::from_secs(2));
    }
}

pub fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c })
        .collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() { "download".into() } else { s }
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sources() {
        assert!(matches!(Source::parse("magnet:?xt=urn:btih:abc"), Some(Source::Magnet(_))));
        assert!(matches!(Source::parse("0123456789abcdef0123456789abcdef01234567"), Some(Source::Magnet(_))));
        assert!(matches!(Source::parse("https://x.org/a.torrent"), Some(Source::Url(_))));
        assert!(Source::parse("hello world").is_none());
    }

    /// Network test. Run with: cargo test -- --ignored download_sintel
    #[test]
    #[ignore]
    fn download_sintel() {
        let paths = crate::settings::Paths::new().unwrap();
        let mut settings = Settings::default();
        settings.download_dir = paths.data_dir.join("test-downloads");
        std::fs::create_dir_all(&settings.download_dir).unwrap();
        let engine = Engine::start(&settings, &paths.session_dir, egui::Context::default()).unwrap();
        assert!(engine.stream_port.is_some());
        let magnet = "magnet:?xt=urn:btih:08ada5a7a6183aae1e09d831df6748d566095a10&dn=Sintel&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce";
        engine.preview(1, Source::parse(magnet).unwrap());
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        let preview = loop {
            assert!(std::time::Instant::now() < deadline, "preview timed out");
            std::thread::sleep(Duration::from_millis(500));
            if let Some(ev) = engine.drain_events().into_iter().next() {
                match ev {
                    Event::PreviewReady(p) => break p,
                    other => panic!("unexpected event {other:?}"),
                }
            }
        };
        assert_eq!(preview.files.len(), 11);
        // Download only the small subtitle files plus the poster to keep the test quick.
        let only: Vec<usize> = preview
            .files
            .iter()
            .enumerate()
            .filter(|(_, (n, _))| n.ends_with(".srt") || n.ends_with(".jpg"))
            .map(|(i, _)| i)
            .collect();
        engine.add(AddRequest {
            torrent_bytes: preview.torrent_bytes.clone(),
            name: preview.name.clone(),
            multi_file: true,
            folder: settings.download_dir.clone(),
            only_files: Some(only),
            paused: false,
            initial_peers: preview.seen_peers.clone(),
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(240);
        loop {
            assert!(std::time::Instant::now() < deadline, "download timed out");
            std::thread::sleep(Duration::from_secs(1));
            let tasks = engine.snapshot();
            if let Some(t) = tasks.first() {
                eprintln!("{:?} {}/{} peers={} seeds={}", t.state, t.done, t.total, t.live_peers, t.seeders);
                if t.finished {
                    assert!(engine.magnet_link(t.id).unwrap().starts_with("magnet:?xt=urn:btih:08ada5a7"));
                    assert!(!engine.files(t.id).is_empty());
                    break;
                }
            }
        }
        engine.shutdown();
    }

    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize("a/b:c"), "a_b_c");
        assert_eq!(sanitize(".."), "download");
    }
}

//! File type groups, swarm health and a local safety check.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Video,
    Audio,
    Image,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Video => "Video",
            Kind::Audio => "Music",
            Kind::Image => "Image",
            Kind::Other => "Others",
        }
    }
    pub fn glyph(self) -> &'static str {
        match self {
            Kind::Video => "🎬",
            Kind::Audio => "🎵",
            Kind::Image => "🖼",
            Kind::Other => "📦",
        }
    }
}

const VIDEO: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "wmv", "webm", "m4v", "flv", "mpg", "mpeg", "ts", "m2ts", "3gp", "ogv",
];
const AUDIO: &[&str] = &["mp3", "flac", "wav", "aac", "ogg", "opus", "m4a", "wma", "alac", "ape"];
const IMAGE: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp", "tiff", "heic", "svg"];
const EXECUTABLE: &[&str] = &[
    "exe", "msi", "bat", "cmd", "scr", "com", "pif", "vbs", "vbe", "js", "jse", "wsf", "wsh", "ps1",
    "lnk", "hta", "cpl", "jar", "apk", "app", "pkg", "dmg", "sh", "command", "run", "appimage", "deb",
    "rpm",
];
const LINK: &[&str] = &["url", "webloc", "html", "htm"];
const ARCHIVE: &[&str] = &["zip", "rar", "7z", "tar", "gz", "xz", "bz2"];

pub fn ext_of(name: &str) -> String {
    std::path::Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn kind_of_file(name: &str) -> Kind {
    let e = ext_of(name);
    if VIDEO.contains(&e.as_str()) {
        Kind::Video
    } else if AUDIO.contains(&e.as_str()) {
        Kind::Audio
    } else if IMAGE.contains(&e.as_str()) {
        Kind::Image
    } else {
        Kind::Other
    }
}

pub fn is_playable(name: &str) -> bool {
    matches!(kind_of_file(name), Kind::Video | Kind::Audio)
}

/// The kind of the torrent is the kind that has the most bytes.
pub fn kind_of_torrent<'a>(files: impl Iterator<Item = (&'a str, u64)>) -> Kind {
    let mut sizes = [0u64; 4];
    for (name, len) in files {
        let k = kind_of_file(name);
        let i = match k {
            Kind::Video => 0,
            Kind::Audio => 1,
            Kind::Image => 2,
            Kind::Other => 3,
        };
        sizes[i] += len;
    }
    let max = (0..4).max_by_key(|&i| sizes[i]).unwrap_or(3);
    if sizes[max] == 0 {
        return Kind::Other;
    }
    [Kind::Video, Kind::Audio, Kind::Image, Kind::Other][max]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Checking,
    Good,
    Fair,
    Poor,
    Dead,
    Unknown,
}

impl Health {
    pub fn label(self) -> &'static str {
        match self {
            Health::Checking => "Checking",
            Health::Good => "Good",
            Health::Fair => "Fair",
            Health::Poor => "Poor",
            Health::Dead => "Dead",
            Health::Unknown => "Unknown",
        }
    }
    pub fn detail(self) -> &'static str {
        match self {
            Health::Checking => "Checking trackers and the swarm for live availability.",
            Health::Good => "Multiple seeders are online with complete copies of this file. Download should be fast and reliable.",
            Health::Fair => "Limited seeders or no complete copies available. Download may be slow, and there's a risk it won't complete.",
            Health::Poor => "Very few peers and no seeders found. Download is likely to be very slow or stall before completing.",
            Health::Dead => "No peers or seeders found. This torrent appears to be dead. You can still try — peers may appear later.",
            Health::Unknown => "Could not reach the tracker. Torrent health is unknown. Download will begin once peers are found via DHT or other trackers.",
        }
    }
}

/// Estimate swarm health from peer counts. "live_secs" is how long the task has been live.
pub fn health(finished: bool, live: bool, seeders: u32, live_peers: u32, seen: u32, live_secs: u64) -> Health {
    if finished {
        return Health::Good;
    }
    if !live {
        return Health::Unknown;
    }
    if seeders >= 3 {
        Health::Good
    } else if seeders >= 1 {
        Health::Fair
    } else if live_peers > 0 || seen > 0 {
        if live_secs < 20 { Health::Checking } else { Health::Poor }
    } else if live_secs < 45 {
        Health::Checking
    } else {
        Health::Dead
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Risk {
    None,
    Low,
    Medium,
    High,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Risk::None => "No known threats found",
            Risk::Low => "Low Risk.",
            Risk::Medium => "Medium Risk.",
            Risk::High => "High Risk.",
        }
    }
    pub fn advice(self) -> &'static str {
        match self {
            Risk::None => "No threats found.",
            Risk::Low => "This torrent has minor trust signals. Review the source before opening downloaded files.",
            Risk::Medium => "This torrent has multiple suspicious trust signals. Pausing the download is recommended.",
            Risk::High => "This torrent is likely unsafe. Deleting the task is recommended.",
        }
    }
}

#[derive(Clone, Debug)]
pub struct SafetyReport {
    pub risk: Risk,
    pub signals: Vec<String>,
}

/// A local, offline check of the file list. It does not scan file contents.
/// It looks for patterns that fake media releases often use.
pub fn safety_check<'a>(files: impl Iterator<Item = (&'a str, u64)>) -> SafetyReport {
    let files: Vec<(&str, u64)> = files.collect();
    let mut strong = 0;
    let mut minor = 0;
    let mut signals = Vec::new();
    let has_media = files
        .iter()
        .any(|(n, _)| matches!(kind_of_file(n), Kind::Video | Kind::Audio));
    let total: u64 = files.iter().map(|(_, l)| *l).sum();

    for (name, len) in &files {
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name).to_ascii_lowercase();
        let ext = ext_of(&base);
        let parts: Vec<&str> = base.split('.').collect();
        if EXECUTABLE.contains(&ext.as_str()) {
            if parts.len() >= 3 {
                let inner = parts[parts.len() - 2];
                if VIDEO.contains(&inner) || AUDIO.contains(&inner) || IMAGE.contains(&inner) || inner == "pdf" {
                    strong += 2;
                    signals.push(format!("Hidden program behind a media name: {base}"));
                    continue;
                }
            }
            if has_media {
                strong += 1;
                signals.push(format!("Program file inside a media torrent: {base}"));
            } else {
                minor += 1;
                signals.push(format!("Contains a program file: {base}"));
            }
        } else if LINK.contains(&ext.as_str()) {
            minor += 1;
            signals.push(format!("Contains a web link file: {base}"));
        } else if base.contains("password") && base.ends_with(".txt") {
            minor += 1;
            signals.push(format!("Password note file: {base}"));
        } else if ARCHIVE.contains(&ext.as_str()) && has_media && *len < 50 * 1024 * 1024 {
            minor += 1;
            signals.push(format!("Small archive next to media files: {base}"));
        }
    }
    if !has_media
        && total < 20 * 1024 * 1024
        && files.iter().any(|(n, _)| ARCHIVE.contains(&ext_of(n).as_str()))
        && files.len() <= 3
    {
        minor += 1;
        signals.push("Very small archive-only torrent".to_string());
    }

    let risk = if strong >= 2 || (strong >= 1 && minor >= 1) {
        Risk::High
    } else if strong == 1 || minor >= 2 {
        Risk::Medium
    } else if minor == 1 {
        Risk::Low
    } else {
        Risk::None
    };
    SafetyReport { risk, signals }
}

pub fn fmt_bytes(b: u64) -> String {
    const U: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else { format!("{v:.1} {}", U[i]) }
}

pub fn fmt_speed(bps: f64) -> String {
    if bps < 1.0 { "0 B/s".into() } else { format!("{}/s", fmt_bytes(bps as u64)) }
}

pub fn fmt_duration(secs: u64) -> String {
    let (d, h, m, s) = (secs / 86400, (secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_extension_is_high_risk() {
        let r = safety_check([("Movie.2024.mp4.exe", 1000u64), ("readme.txt", 10)].into_iter());
        assert_eq!(r.risk, Risk::High);
    }

    #[test]
    fn plain_video_is_clean() {
        let r = safety_check([("Movie/movie.mkv", 4_000_000_000u64), ("Movie/subs.srt", 10)].into_iter());
        assert_eq!(r.risk, Risk::None);
    }

    #[test]
    fn exe_next_to_video_is_medium() {
        let r = safety_check([("a.mkv", 4_000_000_000u64), ("codec.exe", 10)].into_iter());
        assert_eq!(r.risk, Risk::Medium);
    }

    #[test]
    fn torrent_kind_by_bytes() {
        let k = kind_of_torrent([("a.mkv", 100u64), ("b.jpg", 5)].into_iter());
        assert_eq!(k, Kind::Video);
    }

    #[test]
    fn health_levels() {
        assert_eq!(health(false, true, 5, 10, 20, 100), Health::Good);
        assert_eq!(health(false, true, 1, 2, 5, 100), Health::Fair);
        assert_eq!(health(false, true, 0, 0, 0, 100), Health::Dead);
    }
}

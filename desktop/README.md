# OpenTorrent for desktop

OpenTorrent is a free BitTorrent client for Windows, macOS and Linux. It is written in Rust.
It has no ads, no analytics, no crash reporting to third parties and no paid tiers.

OpenTorrent uses the feature set of µTorrent Neo 1.3.1 for macOS as a reference.
It has a new interface and its own name. It does not contain code, art or brand assets from µTorrent.

## Features

| Area | What OpenTorrent does |
| --- | --- |
| Add tasks | Paste a magnet link, an info hash or a torrent URL. Choose or drop a `.torrent` file. Paste anywhere in the window. |
| Before you add | See the file list and select files. Choose the download folder. Start now, add paused or schedule a start time. Add tags. |
| Clipboard | OpenTorrent offers to add a torrent link that it finds on the clipboard. You can turn this off. |
| Task list | Filter by state (All, Downloading, Seeding, Completed, Paused, Scheduled), by file type and by tag. Search names, tags and files. Sort by date, name, size, progress or speed. |
| Task info | Details, Files, Peers and Trackers tabs. Shows speed, ratio, remaining time, elapsed time, save path and info hash. |
| Torrent health | Good, Fair, Poor or Dead, from live seeders and peers. |
| Safety check | A local check of file names. It finds hidden programs behind media names and program files in media torrents. It does not scan file contents. |
| Watch while downloading | Click **Play** on a video or audio file. OpenTorrent streams it from a local server to VLC, IINA or mpv. If none is installed, it uses the default app. |
| Control | Pause, start, stop seeding, start all, stop all, delete task, delete task and files. |
| Share | Copy the magnet link. Copy a share message with the link. |
| Limits | Download and upload speed limits. Maximum active downloads with a queue. |
| Seeding | Seed after download (on or off). Stop seeding at a ratio. |
| Disk space | OpenTorrent checks free space before it adds a task. It pauses downloads when the disk is almost full. |
| System | Notifications when a download completes. Start at login. Make OpenTorrent the default app for `.torrent` files and magnet links. One running copy: a second launch sends its links to the first and shows its window. |
| Background | Close the window and downloads continue. An icon shows in the system tray (the menu bar on macOS). Open the window or quit from the icon. Optional: quit when all downloads are complete, and do not stay in the background when a start at login finds nothing to download. |
| Appearance | Follow system, light or dark. Eight accent colors. |
| Logs | Export logs from **Settings > Advanced**. |

## Background mode

Set it in **Settings > General > Background**.

| Setting | Default | What it does |
| --- | --- | --- |
| Keep downloading in the system tray when you close the window | On | The close button hides the window. Transfers, the queue and scheduled starts continue. If this is off, the close button quits OpenTorrent. |
| Quit when all downloads are complete | On | In the background, OpenTorrent quits 5 seconds after the last download completes. It also quits when a start at login finds nothing to download. A window that you close with nothing to download stays in the tray. Seeding stops when OpenTorrent quits. |

These count as "something to download": a running or checking download, a download in the queue, and a download with a start time. Paused downloads, failed downloads and seeding do not count.

To quit while background mode is on, click **Quit OpenTorrent** in the window or in the tray menu.

Notes for each system:

- **Windows:** click the tray icon to open the window. Right-click it for the menu. Windows can put a new icon in the hidden-icons area. Drag it to the taskbar to keep it visible.
- **macOS:** the icon is in the menu bar. Click it for the menu. The Dock icon goes away while OpenTorrent runs in the background.
- **Linux:** the icon uses the StatusNotifierItem standard (KDE, Xfce, Cinnamon, and Ubuntu's GNOME). Plain GNOME needs the "AppIndicator and KStatusNotifierItem Support" extension. On a Wayland desktop, OpenTorrent uses XWayland when background mode is on, because a Wayland window cannot hide itself. Without XWayland, OpenTorrent minimizes the window instead of hiding it.
- **All systems:** if you cannot see the icon, start OpenTorrent again. The running copy shows its window.

## What OpenTorrent removes

- Ads and the "Hide advertisement" upsell.
- The Plus and PRO plans, license keys and the 3-download limit. All features are free.
- Firebase Analytics, Google App Measurement and Sentry.
- The vendor update feed. Install new versions from your own builds.

## Differences from the reference app

- The reference app sends files to a cloud service for its security scan. OpenTorrent uses a local check of file names only.
- The reference app has an embedded VLC player. OpenTorrent streams to the media player that you have installed.
- The reference app has 19 interface languages. OpenTorrent is English only at this time.

## Build

Install Rust from https://rustup.rs. Then do the steps for your system.

### macOS

```sh
scripts/bundle-macos.sh              # builds target/bundle/OpenTorrent.app for this Mac
scripts/bundle-macos.sh --universal  # builds one app for Apple silicon and Intel
```

Use the app bundle. macOS sends opened files and magnet links only to a bundled app.

### Windows

```sh
cargo build --release
```

The program is `target\release\opentorrent.exe`. To open torrents with it, go to **Settings > General** and click **Make OpenTorrent your default torrent client**.

### Linux

Install the GUI libraries first. On Debian or Ubuntu:

```sh
sudo apt install libxkbcommon-dev libgtk-3-dev libdbus-1-dev libwayland-dev
cargo build --release
```

Copy `target/release/opentorrent` to a folder on your `PATH`. Copy `packaging/linux/opentorrent.desktop` to `~/.local/share/applications/`.

### Continuous integration

`.github/workflows/desktop.yml` (at the repository root) builds and tests on all three systems. It uploads the programs and the macOS DMG as artifacts.

## Tests

```sh
cargo test                                   # unit tests
cargo test -- --ignored download_sintel      # downloads part of the open movie "Sintel" from the network
```

## Where OpenTorrent keeps data

| System | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/app.OpenTorrent.OpenTorrent` |
| Windows | `%APPDATA%\OpenTorrent\OpenTorrent` |
| Linux | `~/.local/share/opentorrent` and `~/.config/opentorrent` |

## Source layout

| File | Purpose |
| --- | --- |
| `src/engine.rs` | Torrent session (librqbit), add, pause, delete, file selection, local stream server |
| `src/app.rs` | Window, task list, details panel and dialogs |
| `src/theme.rs` | Colors, light and dark styles, small drawn widgets |
| `src/analysis.rs` | File types, torrent health, safety check, number formats |
| `src/settings.rs` | Settings and per-task data on disk |
| `src/platform.rs` | File manager, media player, default client, start at login, notifications |
| `src/single_instance.rs` | One running copy |
| `src/macos.rs` | macOS open-file and magnet-link events |

// Hide the console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod analysis;
mod app;
mod engine;
mod logo;
#[cfg(target_os = "macos")]
mod macos;
mod platform;
mod settings;
mod single_instance;
mod theme;
mod tray;

use std::sync::Mutex;

use eframe::egui;

fn init_logging(paths: &settings::Paths) {
    use tracing_subscriber::fmt::writer::MakeWriterExt;
    let file = single_instance::log_file(&paths.log_dir);
    // Start a new log when the old one is large.
    if std::fs::metadata(&file).map(|m| m.len() > 5 * 1024 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&file, file.with_extension("log.old"));
    }
    let writer = std::fs::OpenOptions::new().create(true).append(true).open(&file).ok().map(Mutex::new);
    let filter = std::env::var("OPENTORRENT_LOG").unwrap_or_else(|_| "info,librqbit=info,librqbit_dht=warn".into());
    let builder = tracing_subscriber::fmt().with_ansi(false).with_env_filter_compat(&filter);
    match writer {
        Some(w) => builder.with_writer(w.and(std::io::stderr)).init(),
        None => builder.init(),
    }
}

trait EnvFilterCompat {
    fn with_env_filter_compat(self, f: &str) -> Self;
}

impl<N, E, F, W> EnvFilterCompat for tracing_subscriber::fmt::SubscriberBuilder<N, E, F, W> {
    // The "env-filter" feature is off to keep the build small. Use the default level filter.
    fn with_env_filter_compat(self, _f: &str) -> Self {
        self
    }
}

fn main() -> eframe::Result {
    let paths = match settings::Paths::new() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("OpenTorrent cannot create its data folders: {e:#}");
            std::process::exit(1);
        }
    };
    init_logging(&paths);
    std::panic::set_hook(Box::new(|info| {
        let bt = std::backtrace::Backtrace::force_capture();
        tracing::error!("panic: {info}\n{bt}");
        eprintln!("panic: {info}");
    }));

    let raw: Vec<String> = std::env::args().skip(1).collect();
    let minimized = raw.iter().any(|a| a == "--minimized");
    let args: Vec<String> = raw.into_iter().filter(|a| !a.starts_with("--")).collect();

    let Some(mut instance) = single_instance::acquire(&paths.data_dir, &args) else {
        tracing::info!("another copy is running; sent {} argument(s) to it", args.len());
        return Ok(());
    };
    #[cfg(target_os = "macos")]
    macos::install_early(instance.incoming.clone());
    platform::register_notification_app();
    let store = settings::Store::load(&paths.config_file);
    tracing::info!("OpenTorrent {} starting", env!("CARGO_PKG_VERSION"));

    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenTorrent")
            .with_app_id("opentorrent")
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([860.0, 540.0])
            .with_drag_and_drop(true)
            .with_icon(theme::app_icon()),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    if store.settings.run_in_background && std::env::var_os("WAYLAND_DISPLAY").is_some() {
        if std::env::var_os("DISPLAY").is_some() {
            // A Wayland window cannot hide itself. Use X11 (XWayland), so the window can go to the tray.
            tracing::info!("using X11, so the window can hide in the tray");
            options.event_loop_builder = Some(Box::new(|b| {
                use winit::platform::x11::EventLoopBuilderExtX11;
                b.with_x11();
            }));
        } else {
            platform::set_cannot_hide_window();
        }
    }
    eframe::run_native(
        "OpenTorrent",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            instance.serve(move || ctx.request_repaint());
            let incoming = instance.incoming.clone();
            #[cfg(target_os = "macos")]
            macos::install_late(cc.egui_ctx.clone());
            Ok(Box::new(app::SeedApp::new(cc, store, paths, incoming, args, minimized)))
        }),
    )
}

//! Operating-system integration: file manager, media player, default client and login start.

use std::path::Path;
use std::process::Command;

pub fn reveal(path: &Path) {
    #[cfg(target_os = "macos")]
    let r = Command::new("open").arg("-R").arg(path).spawn().map(|_| ());
    #[cfg(target_os = "windows")]
    let r = Command::new("explorer").arg(format!("/select,{}", path.display())).spawn().map(|_| ());
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = {
        let dir = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
        open::that_detached(dir)
    };
    if let Err(e) = r {
        tracing::warn!("could not show {}: {e}", path.display());
    }
}

pub fn open_path(path: &Path) -> std::io::Result<()> {
    open::that_detached(path)
}

/// Open a stream URL in VLC or mpv if one is installed. Else use the system handler.
pub fn play_url(url: &str) {
    let candidates: Vec<(String, Vec<String>)> = {
        #[cfg(target_os = "macos")]
        {
            vec![
                ("open".into(), vec!["-a".into(), "VLC".into(), url.into()]),
                ("open".into(), vec!["-a".into(), "IINA".into(), url.into()]),
                ("mpv".into(), vec![url.into()]),
            ]
        }
        #[cfg(target_os = "windows")]
        {
            let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
            let pf86 = std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
            vec![
                (format!(r"{pf}\VideoLAN\VLC\vlc.exe"), vec![url.into()]),
                (format!(r"{pf86}\VideoLAN\VLC\vlc.exe"), vec![url.into()]),
                ("mpv".into(), vec![url.into()]),
            ]
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            vec![("vlc".into(), vec![url.into()]), ("mpv".into(), vec![url.into()])]
        }
    };
    for (cmd, args) in candidates {
        if let Ok(mut child) = Command::new(&cmd).args(&args).spawn() {
            // "open -a" exits with an error code when the app is missing.
            #[cfg(target_os = "macos")]
            if cmd == "open" {
                match child.wait() {
                    Ok(s) if s.success() => return,
                    _ => continue,
                }
            }
            let _ = &mut child;
            return;
        }
    }
    if let Err(e) = open::that_detached(url) {
        tracing::warn!("could not open player: {e}");
    }
}

/// macOS needs a real app bundle for notifications. Without one, the system asks the user
/// to pick an app. So we only send notifications from inside the bundle.
pub fn notifications_available() -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::sync::OnceLock;
        static OK: OnceLock<bool> = OnceLock::new();
        *OK.get_or_init(|| {
            let in_bundle = std::env::current_exe()
                .map(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"))
                .unwrap_or(false);
            in_bundle && notify_rust::set_application(imp::BUNDLE_ID).is_ok()
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Make a notification with the app name. On Windows, use the registered app ID, so the
/// notification shows "OpenTorrent" and its logo, not "Windows PowerShell".
pub fn notification() -> notify_rust::Notification {
    let mut n = notify_rust::Notification::new();
    n.appname("OpenTorrent");
    #[cfg(target_os = "windows")]
    if imp::APP_ID_READY.load(std::sync::atomic::Ordering::Relaxed) {
        n.app_id(imp::APP_ID);
    }
    n
}

/// Windows: register the notification app ID. Run it once at start. Other systems: nothing to do.
pub fn register_notification_app() {
    #[cfg(target_os = "windows")]
    std::thread::spawn(|| match imp::register_app_id() {
        Ok(()) => imp::APP_ID_READY.store(true, std::sync::atomic::Ordering::Relaxed),
        Err(e) => tracing::warn!("could not register the notification app ID: {e:#}"),
    });
}

/// Windows: draw the title bar again in the current theme. Windows changes the title bar
/// colors only when the window becomes active or inactive, so a new theme stays invisible
/// until the next click. Send the same message that a click sends. Other systems: nothing to do.
pub fn refresh_title_bar(frame: &eframe::Frame) {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
        use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_NCACTIVATE};
        let handle = match frame.window_handle() {
            Ok(h) => h,
            Err(e) => {
                tracing::warn!("title bar repaint: no window handle: {e}");
                return;
            }
        };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
        let hwnd = h.hwnd.get() as windows_sys::Win32::Foundation::HWND;
        // SAFETY: hwnd is the live window of this app, and this runs on its UI thread.
        unsafe {
            let active = (GetActiveWindow() == hwnd) as usize;
            SendMessageW(hwnd, WM_NCACTIVATE, 1 - active, 0);
            SendMessageW(hwnd, WM_NCACTIVATE, active, 0);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = frame;
}

static CANNOT_HIDE_WINDOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A Wayland window cannot hide itself. OpenTorrent then minimizes the window instead.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn set_cannot_hide_window() {
    CANNOT_HIDE_WINDOW.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn can_hide_window() -> bool {
    !CANNOT_HIDE_WINDOW.load(std::sync::atomic::Ordering::Relaxed)
}

/// macOS: remove the Dock icon while OpenTorrent runs from the menu bar, and put it back.
/// Other systems: nothing to do. Call on the main thread.
pub fn show_in_dock(show: bool) {
    #[cfg(target_os = "macos")]
    {
        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send};
        // SAFETY: NSApplication is loaded (winit uses it) and this runs on the main thread.
        // The policy values are NSApplicationActivationPolicyRegular (0) and ...Accessory (1).
        unsafe {
            let app: Option<Retained<AnyObject>> = msg_send![class!(NSApplication), sharedApplication];
            let Some(app) = app else { return };
            let policy: isize = if show { 0 } else { 1 };
            let _: bool = msg_send![&*app, setActivationPolicy: policy];
            if show {
                let _: () = msg_send![&*app, activateIgnoringOtherApps: true];
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = show;
}

pub fn set_start_at_login(enable: bool) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let exe_str = exe.to_string_lossy().into_owned();
    let mut b = auto_launch::AutoLaunchBuilder::new();
    b.set_app_name("OpenTorrent").set_app_path(&exe_str).set_args(&["--minimized"]);
    #[cfg(target_os = "macos")]
    b.set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent);
    let al = b.build()?;
    // Remove a login item from the old app name "Seedling", if one exists.
    if let Ok(old) = auto_launch::AutoLaunchBuilder::new().set_app_name("Seedling").set_app_path(&exe_str).build() {
        if old.is_enabled().unwrap_or(false) {
            let _ = old.disable();
        }
    }
    if enable {
        al.enable()?;
    } else if al.is_enabled().unwrap_or(false) {
        al.disable()?;
    }
    Ok(())
}

/// Register this app as the handler for .torrent files and magnet links.
pub fn make_default_client() -> anyhow::Result<String> {
    let exe = std::env::current_exe()?;
    imp::make_default(&exe)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::sync::atomic::AtomicBool;

    pub const APP_ID: &str = "app.OpenTorrent.OpenTorrent";
    pub static APP_ID_READY: AtomicBool = AtomicBool::new(false);
    /// The program icon that build.rs makes. Notifications need it as a file.
    const ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/opentorrent.ico"));

    fn reg(args: &[&str]) -> anyhow::Result<()> {
        // CREATE_NO_WINDOW: do not flash a console window.
        let st = Command::new("reg").args(args).creation_flags(0x0800_0000).status()?;
        anyhow::ensure!(st.success(), "reg {:?} failed", args);
        Ok(())
    }

    pub fn register_app_id() -> anyhow::Result<()> {
        let dirs = directories::ProjectDirs::from("app", "OpenTorrent", "OpenTorrent")
            .ok_or_else(|| anyhow::anyhow!("no home directory"))?;
        let icon = dirs.data_dir().join("opentorrent.ico");
        if std::fs::read(&icon).ok().as_deref() != Some(ICON) {
            std::fs::write(&icon, ICON)?;
        }
        let key = format!(r"HKCU\Software\Classes\AppUserModelId\{APP_ID}");
        reg(&["add", &key, "/v", "DisplayName", "/d", "OpenTorrent", "/f"])?;
        reg(&["add", &key, "/v", "IconUri", "/d", &icon.display().to_string(), "/f"])?;
        Ok(())
    }

    pub fn make_default(exe: &Path) -> anyhow::Result<String> {
        let cmd = format!("\"{}\" \"%1\"", exe.display());
        let base = r"HKCU\Software\Classes";
        reg(&["add", &format!(r"{base}\.torrent"), "/ve", "/d", "OpenTorrent.Torrent", "/f"])?;
        reg(&["add", &format!(r"{base}\OpenTorrent.Torrent"), "/ve", "/d", "Torrent File", "/f"])?;
        reg(&["add", &format!(r"{base}\OpenTorrent.Torrent\shell\open\command"), "/ve", "/d", &cmd, "/f"])?;
        reg(&["add", &format!(r"{base}\magnet"), "/ve", "/d", "URL:Magnet Link", "/f"])?;
        reg(&["add", &format!(r"{base}\magnet"), "/v", "URL Protocol", "/d", "", "/f"])?;
        reg(&["add", &format!(r"{base}\magnet\shell\open\command"), "/ve", "/d", &cmd, "/f"])?;
        Ok("OpenTorrent now opens .torrent files and magnet links. Windows can ask you to confirm in Settings > Default apps.".into())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::*;

    pub fn make_default(exe: &Path) -> anyhow::Result<String> {
        let apps = directories::BaseDirs::new()
            .ok_or_else(|| anyhow::anyhow!("no home directory"))?
            .data_dir()
            .join("applications");
        std::fs::create_dir_all(&apps)?;
        let desktop = format!(
            "[Desktop Entry]\nType=Application\nName=OpenTorrent\nComment=BitTorrent client\nExec=\"{}\" %U\nTerminal=false\nCategories=Network;FileTransfer;P2P;\nMimeType=application/x-bittorrent;x-scheme-handler/magnet;\n",
            exe.display()
        );
        std::fs::write(apps.join("opentorrent.desktop"), desktop)?;
        let _ = Command::new("update-desktop-database").arg(&apps).status();
        for mime in ["application/x-bittorrent", "x-scheme-handler/magnet"] {
            let st = Command::new("xdg-mime").args(["default", "opentorrent.desktop", mime]).status()?;
            anyhow::ensure!(st.success(), "xdg-mime failed for {mime}");
        }
        Ok("OpenTorrent now opens .torrent files and magnet links.".into())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use core_foundation::base::TCFType;
    use core_foundation::string::{CFString, CFStringRef};

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn LSSetDefaultHandlerForURLScheme(scheme: CFStringRef, bundle_id: CFStringRef) -> i32;
        fn LSSetDefaultRoleHandlerForContentType(content_type: CFStringRef, role: u32, bundle_id: CFStringRef) -> i32;
    }

    pub const BUNDLE_ID: &str = "app.opentorrent.OpenTorrent";

    pub fn make_default(exe: &Path) -> anyhow::Result<String> {
        let in_bundle = exe.to_string_lossy().contains(".app/Contents/MacOS/");
        anyhow::ensure!(
            in_bundle,
            "Run OpenTorrent from its .app bundle to register it. See packaging/macos in the source."
        );
        let id = CFString::new(BUNDLE_ID);
        let scheme = CFString::new("magnet");
        let uti = CFString::new("org.bittorrent.torrent");
        // SAFETY: the CFStrings live until the end of this function.
        let (a, b) = unsafe {
            (
                LSSetDefaultHandlerForURLScheme(scheme.as_concrete_TypeRef(), id.as_concrete_TypeRef()),
                LSSetDefaultRoleHandlerForContentType(uti.as_concrete_TypeRef(), 0xFFFF_FFFF, id.as_concrete_TypeRef()),
            )
        };
        anyhow::ensure!(a == 0 && b == 0, "macOS refused the change (codes {a}, {b})");
        Ok("OpenTorrent now opens .torrent files and magnet links.".into())
    }
}

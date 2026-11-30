//! The tray icon: the system tray on Windows and Linux, the menu bar on macOS.
//! The icon shows only while the window is hidden and OpenTorrent runs in the background.

use std::sync::mpsc;

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// The word for the tray in labels and messages.
#[cfg(target_os = "macos")]
pub const PLACE: &str = "menu bar";
#[cfg(not(target_os = "macos"))]
pub const PLACE: &str = "system tray";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Show,
    Quit,
}

const SHOW_ID: &str = "opentorrent-show";
const QUIT_ID: &str = "opentorrent-quit";

pub struct Tray {
    icon: TrayIcon,
    actions: mpsc::Receiver<Action>,
    tooltip: String,
    visible: bool,
}

impl Tray {
    /// Make the icon. Call this on the main thread while the event loop runs.
    pub fn new(ctx: &egui::Context) -> anyhow::Result<Self> {
        let menu = Menu::new();
        menu.append_items(&[
            &MenuItem::with_id(SHOW_ID, "Open OpenTorrent", true, None),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id(QUIT_ID, "Quit OpenTorrent", true, None),
        ])?;

        // The tray sends its events from its own thread on Linux, and from the
        // event loop on Windows and macOS. Wake the app so that it reads them.
        let (tx, actions) = mpsc::channel();
        let (tx2, wake, wake2) = (tx.clone(), ctx.clone(), ctx.clone());
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            let action = match e.id.0.as_str() {
                SHOW_ID => Action::Show,
                QUIT_ID => Action::Quit,
                _ => return,
            };
            let _ = tx.send(action);
            wake.request_repaint();
        })));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            // On macOS a click opens the menu. There, only the menu items act.
            if cfg!(target_os = "macos") {
                return;
            }
            let show = matches!(
                e,
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                    | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
            );
            if show {
                let _ = tx2.send(Action::Show);
                wake2.request_repaint();
            }
        }));

        let size = if cfg!(windows) { 32 } else { 64 };
        let image = tray_icon::Icon::from_rgba(crate::theme::logo_rgba(size), size as u32, size as u32)?;
        let icon = TrayIconBuilder::new()
            .with_id("opentorrent")
            .with_icon(image)
            .with_tooltip("OpenTorrent")
            .with_menu(Box::new(menu))
            // Windows: the left button opens the window, the right button opens the menu.
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .build()?;
        Ok(Self { icon, actions, tooltip: "OpenTorrent".into(), visible: true })
    }

    pub fn take_actions(&self) -> Vec<Action> {
        self.actions.try_iter().collect()
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            if let Err(e) = self.icon.set_visible(visible) {
                tracing::warn!("could not change the tray icon: {e}");
            }
        }
    }

    /// Windows and macOS show this text when the pointer is on the icon.
    pub fn set_tooltip(&mut self, text: String) {
        if self.tooltip != text {
            let _ = self.icon.set_tooltip(Some(&text));
            self.tooltip = text;
        }
    }
}

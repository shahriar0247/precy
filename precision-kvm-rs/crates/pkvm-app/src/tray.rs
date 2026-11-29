//! Status-bar/tray integration — one `Tray` interface; `tray-icon` does the
//! platform work (ksni/StatusNotifierItem on Linux, native on Win/macOS).
//!
//! Events arrive on tray-icon's global handlers (any thread) and are
//! forwarded into a std channel; the GTK main loop drains it — tray code
//! never touches GTK objects directly.

use std::sync::mpsc::Sender;

use anyhow::Result;
use tray_icon::TrayIcon;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};

/// Actions the GTK loop performs — kept data-only so tray internals stay
/// UI-toolkit-free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    /// Left click on the icon — toggle window visibility.
    ToggleWindow,
    Show,
    Quit,
}

const ID_SHOW: &str = "pkvm-show";
const ID_QUIT: &str = "pkvm-quit";

pub struct Tray {
    icon: TrayIcon,
}

impl Tray {
    /// Register the icon + menu; `actions` receives every user action.
    /// Returns Err when the session bus has no StatusNotifier host (plain
    /// GNOME without the AppIndicator extension — caller falls back to
    /// normal close semantics).
    pub fn start(actions: Sender<TrayAction>, icon_rgba: (Vec<u8>, u32, u32)) -> Result<Self> {
        use tray_icon::{Icon, TrayIconBuilder, TrayIconEvent};

        TrayIconEvent::set_event_handler(Some({
            let actions = actions.clone();
            move |ev: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                } = ev
                {
                    let _ = actions.send(TrayAction::ToggleWindow);
                }
            }
        }));
        MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
            let action = match ev.id().0.as_str() {
                ID_SHOW => TrayAction::Show,
                ID_QUIT => TrayAction::Quit,
                _ => return,
            };
            let _ = actions.send(action);
        }));

        let menu = Menu::new();
        menu.append(&MenuItem::with_id(ID_SHOW, "Open PrecisionKVM", true, None))?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&MenuItem::with_id(ID_QUIT, "Quit", true, None))?;

        let (rgba, w, h) = icon_rgba;
        let icon = TrayIconBuilder::new()
            .with_id("pkvm")
            .with_menu(Box::new(menu))
            .with_tooltip("PrecisionKVM")
            .with_title("PrecisionKVM")
            // Left click toggles the window — menu stays on right click,
            // matching how single-window utilities behave.
            .with_menu_on_left_click(false)
            .with_icon(Icon::from_rgba(rgba, w, h)?)
            .build()?;
        Ok(Self { icon })
    }

    /// Mirror the session status into the icon's tooltip.
    pub fn set_tooltip(&self, text: &str) {
        let _ = self.icon.set_tooltip(Some(text));
    }
}

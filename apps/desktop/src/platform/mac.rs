//! The Mac half of `platform`: the menu bar through GPUI, the rest through pf-mac's `AppKit` calls.
use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, Window};

use super::{Access, Badge, LoginItem, Permission};
use crate::widgets::text_field::{Copy, Cut, Paste, SelectAll};

#[allow(missing_docs)] // the macro writes the types
mod acts {
    gpui::actions!(
        app_menu,
        [About, Hide, HideOthers, ShowAll, Quit, Minimize, Zoom, CloseWindow]
    );
}
use acts::{About, CloseWindow, Hide, HideOthers, Minimize, Quit, ShowAll, Zoom};

/// The menu bar: the app menu (About, Services, Hide, Quit), Edit (for text fields), Window and Help. No reload,
/// developer tools or zoom, so ⌘R can't drop a call. macOS adds Enter Full Screen (Ctrl+⌘+F) and the window list itself.
pub fn set_app_menu(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
    ]);
    cx.on_action(|_: &About, _| pf_mac::show_about_panel());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Minimize, cx| in_active_window(cx, |w| w.minimize_window()));
    cx.on_action(|_: &Zoom, cx| in_active_window(cx, |w| w.zoom_window()));
    // shortcut: closing the main window quits (main.rs) until the menu bar icon lands (#997); then it hides
    cx.on_action(|_: &CloseWindow, cx| in_active_window(cx, Window::remove_window));
    let app = crate::APP_NAME;
    let help: Vec<MenuItem> = shortcuts_action()
        .map(|action| MenuItem::Action {
            name: "Keyboard Shortcuts".into(),
            action,
            os_action: None,
            checked: false,
            disabled: false,
        })
        .into_iter()
        .collect();
    cx.set_menus([
        Menu::new(app).items([
            MenuItem::action(format!("About {app}"), About),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(format!("Hide {app}"), Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action(format!("Quit {app}"), Quit),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        // GPUI makes the menu named "Window" AppKit's window menu
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Help").items(help),
    ]);
}

fn in_active_window(cx: &mut App, f: impl FnOnce(&mut Window)) {
    if let Some(w) = cx.active_window() {
        let _ = w.update(cx, |_, window, _| f(window));
    }
}

/// The Keyboard shortcuts dialog's action, by name: views keeps it private.
fn shortcuts_action() -> Option<Box<dyn gpui::Action>> {
    let data = gpui::generate_list_of_all_registered_actions().find(|a| a.name == "shortcuts::OpenShortcuts")?;
    (data.build)(serde_json::json!({})).ok()
}

/// Shows `badge` on the Dock icon. Call on the main thread (GPUI's).
pub fn set_badge(badge: Badge) {
    pf_mac::set_dock_badge(&badge.label());
}

/// Whether the app may use `what` now. Only reads it, never asks: the first use asks (pf-capture for the camera and
/// the screen, the audio engine for the mic). Screen recording can't tell "not asked" from "denied".
pub fn permission(what: Permission) -> Access {
    match what {
        Permission::Mic => pf_mac::media_access(false),
        Permission::Camera => pf_mac::media_access(true),
        Permission::Screen => pf_mac::screen_access(),
        Permission::LoginItem => match pf_mac::login_item() {
            LoginItem::NeedsApproval => Access::Denied,
            _ => Access::Allowed,
        },
    }
}

/// Whether the app starts with the computer.
pub fn start_with_computer() -> LoginItem {
    pf_mac::login_item()
}

/// Turns Start with the computer on or off through `SMAppService.mainApp`; macOS starts it hidden (see
/// `launched_at_login`). `NeedsApproval` back: show `how_to_allow(Permission::LoginItem)`.
pub fn set_start_with_computer(on: bool) -> Result<LoginItem, String> {
    switch(&SmAppService, on)
}

/// Whether macOS opened the app as a login item, so it opens hidden. Only right while the app starts (GPUI's `run`).
pub fn launched_at_login() -> bool {
    pf_mac::launched_at_login()
}

/// The login item, so tests never change the user's real Login Items.
trait LoginItems {
    fn status(&self) -> LoginItem;
    fn set(&self, on: bool) -> Result<(), String>;
}

struct SmAppService;

impl LoginItems for SmAppService {
    fn status(&self) -> LoginItem {
        pf_mac::login_item()
    }
    fn set(&self, on: bool) -> Result<(), String> {
        pf_mac::set_login_item(on)
    }
}

/// Registers or unregisters only when that changes something, and answers the status after.
fn switch(items: &impl LoginItems, on: bool) -> Result<LoginItem, String> {
    let now = items.status();
    if now == LoginItem::NotFound {
        return Err(format!(
            "Start with the computer works only for the installed {}.",
            crate::APP_NAME
        ));
    }
    if on != matches!(now, LoginItem::On | LoginItem::NeedsApproval) {
        items.set(on)?;
    }
    Ok(items.status())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    struct Fake {
        status: Cell<LoginItem>,
        /// What `set` makes the status when turned on: macOS may want the user's approval.
        on_becomes: LoginItem,
        calls: RefCell<Vec<bool>>,
        fails: bool,
    }

    impl Fake {
        fn new(status: LoginItem) -> Self {
            Self {
                status: Cell::new(status),
                on_becomes: LoginItem::On,
                calls: RefCell::default(),
                fails: false,
            }
        }
    }

    impl LoginItems for Fake {
        fn status(&self) -> LoginItem {
            self.status.get()
        }
        fn set(&self, on: bool) -> Result<(), String> {
            self.calls.borrow_mut().push(on);
            if self.fails {
                return Err("Operation not permitted".into());
            }
            self.status.set(if on { self.on_becomes } else { LoginItem::Off });
            Ok(())
        }
    }

    #[test]
    fn start_with_the_computer_changes_only_what_differs() {
        let off = Fake::new(LoginItem::Off);
        assert_eq!(switch(&off, true), Ok(LoginItem::On));
        assert_eq!(switch(&off, true), Ok(LoginItem::On)); // already on: no second register
        assert_eq!(switch(&off, false), Ok(LoginItem::Off));
        assert_eq!(switch(&off, false), Ok(LoginItem::Off));
        assert_eq!(*off.calls.borrow(), [true, false]);

        let waiting = Fake {
            on_becomes: LoginItem::NeedsApproval,
            ..Fake::new(LoginItem::Off)
        };
        assert_eq!(switch(&waiting, true), Ok(LoginItem::NeedsApproval));
        assert_eq!(switch(&waiting, true), Ok(LoginItem::NeedsApproval)); // registered: wait for the user
        assert_eq!(switch(&waiting, false), Ok(LoginItem::Off)); // and it can be taken back
        assert_eq!(*waiting.calls.borrow(), [true, false]);
    }

    #[test]
    fn start_with_the_computer_reports_failures() {
        let dev = Fake::new(LoginItem::NotFound);
        assert!(switch(&dev, true).unwrap_err().contains("installed"));
        assert!(dev.calls.borrow().is_empty());
        let refused = Fake {
            fails: true,
            ..Fake::new(LoginItem::Off)
        };
        assert_eq!(switch(&refused, true), Err("Operation not permitted".into()));
        assert_eq!(refused.status.get(), LoginItem::Off);
    }

    #[test]
    fn help_opens_the_keyboard_shortcuts() {
        assert_eq!(shortcuts_action().unwrap().name(), "shortcuts::OpenShortcuts");
    }

    // Queries only: nothing asks or changes. Off the main thread the badge does nothing.
    #[test]
    fn reads_permissions_without_asking() {
        for what in [
            Permission::Mic,
            Permission::Camera,
            Permission::Screen,
            Permission::LoginItem,
        ] {
            let _ = permission(what);
        }
        set_badge(Badge::Count(1));
        set_badge(Badge::None);
    }
}

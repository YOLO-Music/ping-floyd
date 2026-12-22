//! The Mac half of `platform`: the menu bar through GPUI, the rest through pf-mac's `AppKit` calls.
use gpui::{ActivationPolicy, App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, Window};
use tokio::sync::mpsc::UnboundedSender;

use super::{Access, Badge, LoginItem, Permission, TrayRow};
use crate::widgets::text_field::{Copy, Cut, Paste, SelectAll};

#[allow(missing_docs)] // the macro writes the types
mod acts {
    gpui::actions!(
        app_menu,
        [
            About,
            Hide,
            HideOthers,
            ShowAll,
            Quit,
            Minimize,
            Zoom,
            CloseWindow,
            BringAllToFront
        ]
    );
}
use acts::{About, BringAllToFront, CloseWindow, Hide, HideOthers, Minimize, Quit, ShowAll, Zoom};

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
    cx.on_action(|_: &BringAllToFront, cx| {
        cx.activate(true); // arrangeInFront alone leaves the app behind the frontmost one
        pf_mac::bring_all_to_front();
    });
    cx.on_action(|_: &Quit, cx| super::quit_by_hand(cx));
    cx.on_action(|_: &Minimize, cx| in_active_window(cx, |w| w.minimize_window()));
    cx.on_action(|_: &Zoom, cx| in_active_window(cx, |w| w.zoom_window()));
    // the main window's should-close hook (views/tray.rs) hides the app instead, unless Close button quits
    // on its own turn of the main loop: the should-close hook needs the app, which is busy with this action
    cx.on_action(|_: &CloseWindow, cx| cx.spawn(async |_| pf_mac::close_key_window()).detach());
    let app = crate::APP_NAME;
    let item = |name: &'static str, action: &str, os_action| {
        action_named(action).map(|action| MenuItem::Action {
            name: name.into(),
            action,
            os_action,
            checked: false,
            disabled: false,
        })
    };
    let help: Vec<MenuItem> = item("Keyboard Shortcuts", SHORTCUTS, None).into_iter().collect();
    // the jam's own Undo and Redo (the text fields keep none): the items dim when no jam has focus
    let history = [
        item("Undo", "jam::Undo", Some(OsAction::Undo)),
        item("Redo", "jam::Redo", Some(OsAction::Redo)),
    ];
    let settings = item("Settings…", SETTINGS, None);
    cx.set_menus([
        Menu::new(app).items(
            [MenuItem::action(format!("About {app}"), About), MenuItem::separator()]
                .into_iter()
                .chain(settings)
                .chain([
                    MenuItem::separator(),
                    MenuItem::os_submenu("Services", SystemMenuType::Services),
                    MenuItem::separator(),
                    MenuItem::action(format!("Hide {app}"), Hide),
                    MenuItem::action("Hide Others", HideOthers),
                    MenuItem::action("Show All", ShowAll),
                    MenuItem::separator(),
                    MenuItem::action(format!("Quit {app}"), Quit),
                ]),
        ),
        Menu::new("Edit").items(history.into_iter().flatten().chain([
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ])),
        // GPUI makes the menu named "Window" AppKit's window menu
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
            MenuItem::separator(),
            MenuItem::action("Bring All to Front", BringAllToFront),
        ]),
        Menu::new("Help").items(help),
    ]);
}

fn in_active_window(cx: &mut App, f: impl FnOnce(&mut Window)) {
    if let Some(w) = cx.active_window() {
        let _ = w.update(cx, |_, window, _| f(window));
    }
}

const SHORTCUTS: &str = "shortcuts::OpenShortcuts";
const SETTINGS: &str = "shortcuts::OpenSettings";

/// A views action by name: views keeps them private.
fn action_named(name: &str) -> Option<Box<dyn gpui::Action>> {
    let data = gpui::generate_list_of_all_registered_actions().find(|a| a.name == name)?;
    (data.build)(serde_json::json!({})).ok()
}

/// Shows `badge` on the Dock icon. Call on the main thread (GPUI's).
pub fn set_badge(badge: Badge) {
    pf_mac::set_dock_badge(&badge.label());
}

/// The menu bar icon (a black template macOS tints), the unread count beside it, and its menu. Gone when dropped.
pub struct Tray(pf_mac::MenuBarItem);

impl Tray {
    /// Adds the icon; a picked row's tag goes to `picks`. `None` off the main thread.
    pub fn new(picks: UnboundedSender<isize>) -> Option<Self> {
        let icon = include_bytes!("../../assets/menu-bar-icon.png");
        pf_mac::MenuBarItem::new(icon, crate::APP_NAME, move |tag| {
            let _ = picks.send(tag); // the app is gone only at quit
        })
        .map(Self)
    }

    /// Its menu, and the unread count beside it (`""`, `•` or a number).
    pub fn set(&self, rows: &[TrayRow], unread: &str) {
        self.0.set_menu(rows);
        self.0.set_title(unread);
    }

    /// A balloon from the icon: Windows only.
    pub fn balloon(&self, _title: &str, _text: &str) {}
}

/// Hides the app, every window with it (the mixer's too), the way ⌘H does; the Dock icon, the menu bar's Open or a
/// second launch brings it back (`show_window`). The call, the mix and shares go on.
pub fn hide_app(cx: &mut App) {
    cx.hide();
}

/// Shows or hides the Dock icon (and with it the app menu, as for any menu bar app).
pub fn set_dock_icon(cx: &mut App, on: bool) {
    cx.set_activation_policy(if on {
        ActivationPolicy::Regular
    } else {
        ActivationPolicy::Accessory
    });
    if on {
        cx.activate(true); // else its menu bar may not come back until the app is reactivated (GPUI's note)
    }
}

/// Whether macOS' "Show suggested and recent apps in Dock" is on: then the app can still show in the Dock with its
/// icon off. `None` when it can't be read. Runs `defaults`: call it off the UI thread.
pub fn dock_recents_on() -> Option<bool> {
    let out = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "com.apple.dock", "show-recents"])
        .output()
        .ok()?;
    show_recents(out.status.success(), &out.stdout, &out.stderr)
}

/// `defaults`' answer: 1 or 0, or a missing key (macOS' default: on). macOS 27 says "Could not find key", older
/// ones "does not exist" (today's dock-recents.ts).
fn show_recents(ok: bool, out: &[u8], err: &[u8]) -> Option<bool> {
    let (out, err) = (String::from_utf8_lossy(out), String::from_utf8_lossy(err));
    match (ok, out.trim()) {
        (true, "1") => Some(true),
        (true, "0") => Some(false),
        (false, _) if err.contains("Could not find key") || err.contains("does not exist") => Some(true),
        _ => None,
    }
}

/// Whether the app may use `what` now. Only reads it, never asks: the first use asks (pf-capture for the camera and
/// the screen, the audio engine for the mic). Screen recording can't tell "not asked" from "denied".
pub fn permission(what: Permission) -> Access {
    match what {
        Permission::Mic => pf_mac::media_access(false),
        Permission::Camera => pf_mac::media_access(true),
        Permission::Screen => pf_mac::screen_access(),
        Permission::Notifications => pf_mac::notifications_access(),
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
    fn dock_recents_reads_defaults_answer() {
        assert_eq!(show_recents(true, b"1\n", b""), Some(true));
        assert_eq!(show_recents(true, b"0\n", b""), Some(false));
        let missing = b"The domain/default pair of (com.apple.dock, show-recents) does not exist";
        assert_eq!(show_recents(false, b"", missing), Some(true), "macOS' default is on");
        assert_eq!(show_recents(false, b"", b"Could not find key show-recents"), Some(true));
        assert_eq!(show_recents(false, b"", b"something else"), None);
        assert_eq!(show_recents(true, b"maybe", b""), None);
    }

    #[test]
    fn menu_finds_its_actions() {
        for name in [SHORTCUTS, SETTINGS, "jam::Undo", "jam::Redo"] {
            assert_eq!(action_named(name).unwrap().name(), name, "the menu finds {name}");
        }
    }
}

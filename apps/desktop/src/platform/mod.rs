//! The OS glue the shell calls (#1031): the app menu, the Dock or taskbar badge, permissions and Start with the
//! computer, the tray (the Mac's menu bar icon) and the Dock icon. One API for every OS; `mac.rs` is the Mac half, and off Mac each call does nothing yet (Windows' halves
//! come with #997 and #998). Attention (the Dock bounce, the taskbar flash) is GPUI's own `window.request_attention()`:
//! both OSes, and only while the window isn't active.
use gpui::{App, Window};
pub use pf_mac::{Access, LoginItem, MenuRow as TrayRow};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{
    Tray, dock_recents_on, hide_app, launched_at_login, permission, set_app_menu, set_badge, set_dock_icon,
    set_start_with_computer, start_with_computer,
};

/// The clipboard's HTML (a copied web page or document), read only. Mac: the pasteboard's `public.html`; Windows'
/// `CF_HTML`.
#[must_use]
pub fn clipboard_html() -> Option<String> {
    #[cfg(target_os = "macos")]
    return pf_mac::clipboard_html();
    #[cfg(windows)]
    return pf_win::clipboard_html();
    #[cfg(not(any(target_os = "macos", windows)))]
    None
}

pub mod clip;
pub mod hotkeys;
mod overlay;
#[cfg(windows)]
mod win;
#[cfg(windows)]
mod win_overlay;
#[cfg(windows)]
mod win_taskbar;
#[cfg(windows)]
pub mod win_toast;
#[cfg(windows)]
pub use win::{Tray, hide_app, tray_icon_added};
#[cfg(windows)]
pub use win_taskbar::{flash as flash_taskbar, reapply as reapply_badge, set_badge};

/// Turns `window` into the in-game overlay: on top of everything, off the taskbar, click-through. On the Mac it is a
/// panel on every Space, over full-screen apps, that stays when the app isn't active.
pub fn overlay_setup(window: &Window) {
    #[cfg(windows)]
    win_overlay::setup(window);
    #[cfg(target_os = "macos")]
    if !overlay_live(window, false) {
        // the view has no NSWindow yet: try once more next frame, and say so if it still has none
        window.on_next_frame(|w, _| {
            if !overlay_live(w, false) {
                tracing::warn!("the overlay's window never appeared: it stays an ordinary window");
            }
        });
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = window;
}

/// The overlay takes clicks and the focus (`live`), or hands them back to the game.
/// `false` on a Mac when its panel could not be styled (no window under the view yet).
pub fn overlay_live(window: &Window, live: bool) -> bool {
    #[cfg(windows)]
    win_overlay::style(window, live);
    #[cfg(target_os = "macos")]
    return raw_window_handle::HasWindowHandle::window_handle(window).is_ok_and(|h| pf_mac::overlay_style(h, live));
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, live);
        true
    }
}

/// The main display's work area in logical pixels (`x, y, width, height`), where the overlay's corner is.
#[must_use]
pub fn work_area(window: &Window, cx: &App) -> Option<(f32, f32, f32, f32)> {
    #[cfg(windows)]
    {
        let _ = cx;
        win_overlay::work_area(window)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        pf_mac::work_area().or_else(|| screen_bounds(cx))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = window;
        screen_bounds(cx)
    }
}

#[cfg(not(windows))]
fn screen_bounds(cx: &App) -> Option<(f32, f32, f32, f32)> {
    let b = cx.primary_display()?.bounds();
    Some((
        b.origin.x.into(),
        b.origin.y.into(),
        b.size.width.into(),
        b.size.height.into(),
    ))
}

/// The window's close button hides the app to a tray icon instead of quitting (#1082).
pub const HAS_TRAY: bool = cfg!(any(target_os = "macos", windows));

/// macOS' Desktop & Dock settings, where "Show suggested and recent apps in Dock" is.
pub const DOCK_SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.Desktop-Settings.extension";

/// The unread mark on the Dock or taskbar icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Badge {
    /// Nothing unread.
    None,
    /// Something unread, with no mention or direct message.
    Dot,
    /// Unread mentions and direct messages.
    Count(u32),
}

impl Badge {
    /// A count of unread mentions and DMs wins; else a dot for any other unread.
    pub fn from_unread(mentions: u32, other_unread: bool) -> Self {
        match (mentions, other_unread) {
            (0, false) => Self::None,
            (0, true) => Self::Dot,
            (n, _) => Self::Count(n),
        }
    }

    /// Its text on the Dock icon and beside the menu bar icon: `""`, `•` or the count (at most 999).
    pub fn label(self) -> String {
        match self {
            Self::None => String::new(),
            Self::Dot => "•".into(),
            Self::Count(n) => n.min(999).to_string(),
        }
    }
}

/// A permission the app may need, and where to allow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// The microphone (joining voice).
    Mic,
    /// The camera.
    Camera,
    /// Screen and system audio recording (sharing).
    Screen,
    /// Start with the computer, when macOS wants the user's approval (`LoginItem::NeedsApproval`).
    LoginItem,
    /// Notifications (System Settings › Notifications): read only, never asked.
    Notifications,
}

/// Plain words saying where to allow `what`, for a notice beside the thing that needed it.
pub fn how_to_allow(what: Permission) -> String {
    let app = crate::APP_NAME;
    if cfg!(windows) && what == Permission::Notifications {
        return format!(
            "Notifications are turned off for {app}. To allow them: Settings › System › Notifications › {app}."
        );
    }
    if !cfg!(target_os = "macos") {
        return format!("Allow {app} in your system's privacy settings.");
    }
    match what {
        Permission::Mic => format!(
            "{app} may not use your microphone, so friends hear silence. Allow it in System Settings › Privacy & Security › Microphone, then join again."
        ),
        Permission::Camera => {
            format!("Camera access is off. Allow {app} in System Settings › Privacy & Security › Camera.")
        }
        Permission::Screen => format!(
            "macOS doesn't let {app} record your screen or its sound. Allow it in System Settings › Privacy & Security › Screen & System Audio Recording, then share again."
        ),
        Permission::LoginItem => {
            format!("macOS needs your OK: turn {app} on in System Settings › General › Login Items.")
        }
        Permission::Notifications => format!(
            "Notifications are turned off for {app}. To allow them: System Settings › Notifications › {app} › Allow Notifications."
        ),
    }
}

/// Opens the System Settings pane where `what` is allowed. Does nothing off Mac.
pub fn open_settings(what: Permission, cx: &App) {
    if cfg!(target_os = "macos") || (cfg!(windows) && what == Permission::Notifications) {
        open_url(settings_url(what), cx);
    }
}

/// System Settings' pane for each (macOS 13+ still takes the old preference-pane ids).
fn settings_url(what: Permission) -> &'static str {
    match what {
        Permission::Mic => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
        Permission::Camera => "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera",
        Permission::Screen => "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
        Permission::LoginItem => "x-apple.systempreferences:com.apple.LoginItems-Settings.extension",
        Permission::Notifications if cfg!(windows) => "ms-settings:notifications",
        Permission::Notifications => "x-apple.systempreferences:com.apple.Notifications-Settings.extension",
    }
}

/// Brings the app and `window` to the front: hidden, minimized or behind other apps (a second launch, the tray).
pub fn show_window(window: &mut Window, cx: &mut App) {
    #[cfg(target_os = "macos")]
    pf_mac::unhide_app();
    #[cfg(windows)]
    win::show_app();
    cx.activate(true);
    window.activate_window();
}

/// The tray icon and its menu. Not built here: `new` gives `None`.
#[cfg(not(any(target_os = "macos", windows)))]
pub struct Tray;

#[cfg(not(any(target_os = "macos", windows)))]
impl Tray {
    /// Adds the icon; a picked row's tag goes to `picks`.
    pub fn new(_picks: tokio::sync::mpsc::UnboundedSender<isize>) -> Option<Self> {
        None
    }

    /// Its menu, and the unread count beside it.
    pub fn set(&self, _rows: &[TrayRow], _unread: &str) {}

    /// A balloon from the icon (Windows).
    pub fn balloon(&self, _title: &str, _text: &str) {}
}

/// Hides the app (every window) to the tray. Does nothing here.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn hide_app(_cx: &mut App) {}

/// Whether the tray icon is in place. Always `true` off Windows (the Mac's is made at once).
#[cfg(not(windows))]
#[must_use]
pub fn tray_icon_added() -> bool {
    true
}

/// Shows or hides the Dock icon. Windows has no Dock.
#[cfg(not(target_os = "macos"))]
pub fn set_dock_icon(_cx: &mut App, _on: bool) {}

/// Whether macOS' "Show suggested and recent apps in Dock" is on. Mac only.
#[cfg(not(target_os = "macos"))]
pub fn dock_recents_on() -> Option<bool> {
    None
}

/// Puts the app menu in the menu bar. Windows has none.
#[cfg(not(target_os = "macos"))]
pub fn set_app_menu(_cx: &mut App) {}

/// Shows `badge` on the Dock icon. Does nothing here.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn set_badge(_badge: Badge) {}

/// Flashes the taskbar button until the window is brought forward. Windows only (the Dock bounce is GPUI's).
#[cfg(not(windows))]
pub fn flash_taskbar() {}

/// Puts the unread badge on the taskbar button again after the window came back from the tray. Windows only.
#[cfg(not(windows))]
pub fn reapply_badge() {}

/// Whether the app may use `what` now. Only reads it: the first use asks. Off Mac only notifications are read (Windows'
/// toast setting); the rest are allowed.
#[cfg(not(target_os = "macos"))]
pub fn permission(what: Permission) -> Access {
    #[cfg(windows)]
    if what == Permission::Notifications && win_toast::blocked() {
        return Access::Denied;
    }
    let _ = what;
    Access::Allowed
}

/// Whether the app starts with the computer. Off off Mac yet.
#[cfg(not(target_os = "macos"))]
pub fn start_with_computer() -> LoginItem {
    LoginItem::Off
}

/// Turns Start with the computer on or off: Windows' Run key (`autostart`). A test copy counts as registered but never
/// touches the OS setting (the owner's real Run key stays theirs).
#[cfg(not(target_os = "macos"))]
pub fn set_start_with_computer(on: bool) -> Result<LoginItem, String> {
    if TEST_COPY.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(if on { LoginItem::On } else { LoginItem::Off });
    }
    crate::autostart::set(on).map(|()| if on { LoginItem::On } else { LoginItem::Off })
}

/// Whether the OS started the app with the computer (the Run key's `--hidden`), so it opens hidden. Call while starting up.
#[cfg(not(target_os = "macos"))]
pub fn launched_at_login() -> bool {
    cfg!(windows) && std::env::args().any(|a| a == crate::autostart::HIDDEN)
}

/// Set once at start by a test copy (`--mute-audio`): the OS settings and global hotkeys stay untouched.
pub static TEST_COPY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The shell's say on ⌘Q (`ask_before_quit`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // Windows has no ⌘Q; its Quit is the tray's
struct AskQuit(std::rc::Rc<dyn Fn(&mut App)>);
impl gpui::Global for AskQuit {}

/// From now on ⌘Q runs `ask`, which quits or asks first.
pub fn ask_before_quit(cx: &mut App, ask: impl Fn(&mut App) + 'static) {
    cx.set_global(AskQuit(std::rc::Rc::new(ask)));
}

/// ⌘Q and the app menu's Quit. Before the window is up there is nothing to lose.
#[cfg(target_os = "macos")]
fn quit_by_hand(cx: &mut App) {
    match cx.try_global::<AskQuit>().map(|a| a.0.clone()) {
        Some(ask) => ask(cx),
        None => cx.quit(),
    }
}

/// Opens `url` in the browser, except from a test copy (`--mute-audio`), which logs it: tests never open the owner's
/// browser. Every external open goes through here.
pub fn open_url(url: &str, cx: &App) {
    if TEST_COPY.load(std::sync::atomic::Ordering::Relaxed) {
        tracing::info!("test copy: not opened: {url}");
    } else {
        cx.open_url(url);
    }
}

/// Opens one of our own files in the OS's app for it, except from a test copy, as [`open_url`].
pub fn open_file(path: &std::path::Path, cx: &App) {
    if TEST_COPY.load(std::sync::atomic::Ordering::Relaxed) {
        tracing::info!("test copy: not opened: {}", path.display());
    } else {
        cx.open_with_system(path);
    }
}

/// The third-party notices the packaged app ships (#983; packaging/notices.sh), if this copy has them: in the Mac
/// bundle's Resources, beside the program on Windows.
pub fn notices_file() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = if cfg!(target_os = "macos") { "../Resources" } else { "." };
    let file = exe.parent()?.join(dir).join("THIRD-PARTY-NOTICES.txt");
    file.is_file().then_some(file)
}

/// A test copy (`--mute-audio`) never changes the OS's Start with the computer. Call once at start.
pub fn mark_test_copy(on: bool) {
    TEST_COPY.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Has the screen reader say `text` (the announcer's words): a UI Automation notification on Windows, where GPUI's
/// status region isn't live. The Mac reads the status region itself.
pub fn announce(window: &Window, text: &str) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        // one per window: the mixer's words come from the mixer's window
        thread_local!(static SAY: std::cell::RefCell<std::collections::HashMap<isize, pf_win::Announcer>> = std::cell::RefCell::default());
        let Ok(RawWindowHandle::Win32(h)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) else {
            return;
        };
        SAY.with(|s| {
            s.borrow_mut()
                .entry(h.hwnd.get())
                .or_insert_with(|| pf_win::Announcer::new(h.hwnd.get()))
                .say(text);
        });
    }
    #[cfg(not(windows))]
    let _ = (window, text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_is_a_count_else_a_dot() {
        assert_eq!(Badge::from_unread(0, false), Badge::None);
        assert_eq!(Badge::from_unread(0, true), Badge::Dot);
        assert_eq!(Badge::from_unread(3, true), Badge::Count(3));
        assert_eq!(
            [Badge::None, Badge::Dot, Badge::Count(12), Badge::Count(5000)].map(Badge::label),
            ["", "•", "12", "999"]
        );
    }

    #[test]
    fn each_permission_says_where() {
        for (what, pane) in [
            (Permission::Mic, "Microphone"),
            (Permission::Camera, "Camera"),
            (Permission::Screen, "Screen & System Audio Recording"),
            (Permission::LoginItem, "Login Items"),
            (Permission::Notifications, "Notifications"),
        ] {
            if cfg!(target_os = "macos") {
                assert!(how_to_allow(what).contains(pane), "{what:?}");
            }
            assert!(
                settings_url(what).starts_with(if cfg!(windows) && what == Permission::Notifications {
                    "ms-settings:"
                } else {
                    "x-apple.systempreferences:"
                })
            );
        }
    }
}

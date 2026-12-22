//! The macOS calls behind pf-desktop's `platform` module (#1031): the Dock badge, the About panel, the
//! permission statuses (queried only, never asked or changed), the login item through `SMAppService`, and the
//! menu bar item (`MenuBarItem`).
//! Global hotkeys (Carbon's `RegisterEventHotKey`, no permission prompt) and the in-game overlay's panel.
//! Video clips in chat, decoded by `AVFoundation` (`clip`, #1304).
//! Activities that keep App Nap off (`Activity`, #1613).
//! Each one does nothing, or answers "allowed", off Mac.
#![allow(unsafe_code)] // FFI crate (ADR-051)

mod activity;
pub use activity::Activity;
#[cfg(target_os = "macos")]
mod clip;
#[cfg(target_os = "macos")]
pub use clip::{ClipFrame, ClipReader, clip_sound};
#[cfg(target_os = "macos")]
mod hotkey;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use hotkey::{CMD, CONTROL, HotKeys, OPTION, SHIFT};
#[cfg(target_os = "macos")]
mod overlay;
#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(target_os = "macos")]
pub use overlay::{overlay_style, work_area};

/// What macOS lets the app do with a device. Screen recording has no "not asked" answer from macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Allowed.
    Allowed,
    /// Turned off by the user, or by a profile (parental controls, MDM).
    Denied,
    /// Never asked: the first use asks.
    NotAsked,
}

/// The app's login item (`SMAppService.mainApp`'s status).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginItem {
    /// Not registered.
    Off,
    /// Registered and allowed: the app starts with the computer.
    On,
    /// Registered, but the user must allow it in System Settings > General > Login Items.
    NeedsApproval,
    /// macOS can't find the app (an unbundled dev build): it can't be registered.
    NotFound,
}

/// A row of the menu bar item's menu (the tray's on Windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuRow<'a> {
    /// A clickable row; `tag` is what the item's `on_pick` gets.
    Item {
        /// Its text.
        label: &'a str,
        /// A checkmark beside it.
        checked: bool,
        /// Greyed out when false.
        enabled: bool,
        /// Handed back when it's picked.
        tag: isize,
    },
    /// A line between groups.
    Separator,
}

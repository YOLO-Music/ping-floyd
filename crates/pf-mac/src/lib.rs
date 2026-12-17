//! The macOS calls behind pf-desktop's `platform` module (#1031): the Dock badge, the About panel, the
//! permission statuses (queried only, never asked or changed), the login item through `SMAppService`, and the
//! spell checker's fixes for the message box.
//! Each one does nothing, or answers "allowed", off Mac.
#![allow(unsafe_code)] // FFI crate (ADR-051)

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::*;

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

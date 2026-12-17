//! The Windows taskbar button (#1082): the unread overlay icon (`ITaskbarList3::SetOverlayIcon`) and the flash that
//! lasts until the window is brought forward (today's `flashFrame`). Both run on the UI thread; each unsafe call has
//! its SAFETY note.
#![allow(unsafe_code, clippy::borrow_as_ptr)] // the windows crate takes `*const` where we hold references
use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumThreadWindows, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GetWindowTextW, HICON,
};
use windows::core::{BOOL, PCWSTR};

use super::{Badge, overlay, win::icon_from_rgba};

/// The badge last asked for, so it can be put back when the window comes back from the tray (its taskbar button is
/// made anew then).
static LAST: Mutex<Badge> = Mutex::new(Badge::None);

/// The app's main window on this thread: the one titled with the app's name (its title may carry an unread count).
fn main_window() -> Option<HWND> {
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
        let mut buf = [0u16; 256];
        // SAFETY: `buf` is the 256 u16s passed.
        let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
        let title = String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)]);
        if title.ends_with(crate::APP_NAME) {
            // SAFETY: `found` is the `isize` slot `main_window` passed, alive for the whole enumeration.
            unsafe { *(found.0 as *mut isize) = hwnd.0 as isize };
            return false.into();
        }
        true.into()
    }
    let mut found = 0isize;
    // SAFETY: `each` matches the callback type and runs inside this call; `found` outlives it.
    unsafe {
        let _ = EnumThreadWindows(
            windows::Win32::System::Threading::GetCurrentThreadId(),
            Some(each),
            LPARAM(std::ptr::addr_of_mut!(found) as isize),
        );
    }
    (found != 0).then_some(HWND(found as _))
}

/// Shows `badge` on the taskbar button; `Badge::None` clears it.
pub fn set_badge(badge: Badge) {
    *LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = badge;
    apply(badge);
}

/// Puts the last badge on again (the window came back from the tray).
pub fn reapply() {
    let badge = *LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    apply(badge);
}

fn apply(badge: Badge) {
    let Some(hwnd) = main_window() else { return };
    let icon: Option<HICON> = overlay::rgba(badge).and_then(|px| icon_from_rgba(overlay::SIDE, overlay::SIDE, &px));
    let text: Vec<u16> = match badge {
        Badge::None => vec![0],
        Badge::Dot => "Unread messages".encode_utf16().chain([0]).collect(),
        Badge::Count(n) => format!("{n} unread").encode_utf16().chain([0]).collect(),
    };
    // SAFETY: COM on this thread (a second init says so and is fine); the list is used and dropped here, `text` is
    // NUL-ended and lives through the call, and the taskbar copies the icon, so it is destroyed after.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Ok(list) = CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
            && list.HrInit().is_ok()
        {
            let _ = list.SetOverlayIcon(hwnd, icon.unwrap_or_default(), PCWSTR(text.as_ptr()));
        }
        if let Some(i) = icon {
            let _ = DestroyIcon(i);
        }
    }
}

/// Flashes the taskbar button until the window is brought forward.
pub fn flash() {
    let Some(hwnd) = main_window() else { return };
    let info = FLASHWINFO {
        cbSize: size_of::<FLASHWINFO>() as u32,
        hwnd,
        dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
        uCount: u32::MAX,
        dwTimeout: 0,
    };
    // SAFETY: `info` is filled and lives through the call.
    let _ = unsafe { FlashWindowEx(&info) };
}

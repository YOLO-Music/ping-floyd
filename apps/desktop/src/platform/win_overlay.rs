//! The in-game overlay's window, the Windows half: always on top, no taskbar button, never taking the focus, and
//! click-through (`WM_NCHITTEST` answers "transparent", so the game under it gets the click) until it goes live.
#![allow(unsafe_code, clippy::cast_possible_wrap)] // Win32: each call has its SAFETY note; style bits fit an isize
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, SPI_GETWORKAREA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowLongPtrW, SetWindowPos, SystemParametersInfoW,
    WM_NCHITTEST, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

/// The overlay takes clicks and the focus now (its hotkey, for Mute and Deafen).
static LIVE: AtomicBool = AtomicBool::new(false);
const HTTRANSPARENT: isize = -1;

fn hwnd(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as _)),
        _ => None,
    }
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM, _id: usize, _data: usize) -> LRESULT {
    if msg == WM_NCHITTEST && !LIVE.load(Ordering::Relaxed) {
        return LRESULT(HTTRANSPARENT);
    }
    // SAFETY: the next handler in the window's subclass chain, with the message as it came.
    unsafe { DefSubclassProc(h, msg, w, l) }
}

/// Makes `window` the overlay: topmost, off the taskbar, click-through. Call once, right after it opens.
pub fn setup(window: &Window) {
    let Some(h) = hwnd(window) else { return };
    LIVE.store(false, Ordering::Relaxed);
    // SAFETY: plain window calls on this process's own window, on the UI thread that owns it.
    unsafe {
        let _ = SetWindowSubclass(h, Some(proc), 1, 0);
    }
    style(window, false);
}

/// Live (takes clicks and the focus) or not (click-through, never focused).
pub fn style(window: &Window, live: bool) {
    let Some(h) = hwnd(window) else { return };
    LIVE.store(live, Ordering::Relaxed);
    // SAFETY: as in `setup`.
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 | WS_EX_TOOLWINDOW.0;
        let ex = if live {
            ex & !WS_EX_NOACTIVATE.0
        } else {
            ex | WS_EX_NOACTIVATE.0
        };
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex as isize);
        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// The main display's work area (the screen less the taskbar) in logical pixels: `x, y, width, height`.
pub fn work_area(window: &Window) -> Option<(f32, f32, f32, f32)> {
    let mut r = RECT::default();
    // SAFETY: fills a RECT we own.
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut r).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )
    }
    .ok()?;
    let k = window.scale_factor();
    Some((
        r.left as f32 / k,
        r.top as f32 / k,
        (r.right - r.left) as f32 / k,
        (r.bottom - r.top) as f32 / k,
    ))
}

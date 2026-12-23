//! Test copies only: GPUI builds its accessibility tree once something asks for it, and `--smoke`'s input steps find
//! their targets there.
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Accessibility::UiaRootObjectId;
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_GETOBJECT};

/// Asks our own window for its accessibility root, as a screen reader would.
pub fn activate_accessibility(hwnd: isize) {
    let root = isize::try_from(UiaRootObjectId).unwrap_or_default();
    // SAFETY: a plain message to a window of this process; a dead handle only makes it fail.
    unsafe {
        SendMessageW(HWND(hwnd as *mut _), WM_GETOBJECT, Some(WPARAM(0)), Some(LPARAM(root)));
    }
}

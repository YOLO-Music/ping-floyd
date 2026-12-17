//! The app opens once per computer, like Discord: a second launch shows the first window and exits. Test copies
//! (`--mute-audio`) skip this, so several can run side by side (each with its own `--profile`).
#![allow(unsafe_code)] // the Win32 mutex and window calls, each with its SAFETY note

/// Held for the life of the process.
pub struct Guard(#[allow(dead_code)] usize);

/// Takes the lock, or (when another copy holds it) shows that copy's window and returns `None`.
// shortcut: Windows only; the Mac half is the Mac session's (a lock the same way, then activate the first app).
#[must_use]
pub fn acquire() -> Option<Guard> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let name: Vec<u16> = "Local\\PingFloydNext-SingleInstance\0".encode_utf16().collect();
        // an update restarts us while the old copy is still closing: give it a moment before giving up
        for _ in 0..20 {
            // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call.
            let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            // SAFETY: reads the thread's last error right after the call above.
            let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            if !h.is_null() && !exists {
                return Some(Guard(h as usize));
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        show_first();
        None
    }
    #[cfg(not(windows))]
    {
        Some(Guard(0))
    }
}

/// Brings the running copy's window to the front (its title is the app's name, or "<room> - <app's name>").
#[cfg(windows)]
fn show_first() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> i32 {
        let mut buf = [0u16; 256];
        // SAFETY: `buf` is 256 u16s, which is what is passed.
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 256) };
        let title = String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)]);
        // SAFETY: plain window calls on a handle EnumWindows just gave us.
        if title.ends_with(crate::APP_NAME) && unsafe { IsWindowVisible(hwnd) } != 0 {
            // SAFETY: restoring and raising a window handle EnumWindows just gave us.
            unsafe {
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
            return 0;
        }
        1
    }
    // SAFETY: `each` matches the callback type.
    unsafe { EnumWindows(Some(each), 0) };
}

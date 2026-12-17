//! The computer's own idle time (auto idle looks past our window, as today's `powerMonitor.getSystemIdleTime`).
#![allow(unsafe_code)] // two OS calls, each with its SAFETY line

/// Milliseconds since the last key or pointer input anywhere on the computer, if the OS says.
#[cfg(windows)]
#[must_use]
pub fn os_idle_ms() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is a live, correctly sized LASTINPUTINFO the call only writes into.
    if unsafe { GetLastInputInfo(&raw mut info) } == 0 {
        return None;
    }
    // SAFETY: no arguments; both ticks wrap at 2^32 ms together, so the wrapping difference is right.
    let now = unsafe { GetTickCount() };
    Some(u64::from(now.wrapping_sub(info.dwTime)))
}

/// Milliseconds since the last key or pointer input anywhere on the computer, if the OS says.
#[cfg(target_os = "macos")]
#[must_use]
pub fn os_idle_ms() -> Option<u64> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    }
    // kCGEventSourceStateCombinedSessionState (0) and kCGAnyInputEventType (~0)
    // SAFETY: plain values in, a number out; no pointers.
    let s = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
    (s.is_finite() && s >= 0.).then(|| (s * 1000.) as u64)
}

/// Other systems: only our own window's input counts.
#[cfg(not(any(windows, target_os = "macos")))]
#[must_use]
pub fn os_idle_ms() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn the_os_gives_an_idle_time() {
        assert!(super::os_idle_ms().is_some());
    }
}

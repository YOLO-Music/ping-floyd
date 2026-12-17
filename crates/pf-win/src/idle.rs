//! The computer's idle time (auto idle, #1125 row 319): read-only, `GetLastInputInfo`.
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

/// Milliseconds since the last key or pointer input in this session (anywhere on the computer, as today's
/// `powerMonitor.getSystemIdleTime`). `None` if Windows won't say.
pub fn idle_ms() -> Option<u64> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is filled in with its size and lives through the call; GetLastInputInfo only writes `dwTime`.
    unsafe { GetLastInputInfo(&raw mut info) }.as_bool().then_some(())?;
    // SAFETY: GetTickCount takes no arguments. Both counts wrap together every 49 days, so the wrapping difference is right.
    Some(u64::from(unsafe { GetTickCount() }.wrapping_sub(info.dwTime)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_session_gives_an_idle_time() {
        // a headless service session may have none; a desktop one always does
        if let Some(ms) = super::idle_ms() {
            assert!(ms < 1000 * 60 * 60 * 24 * 40, "{ms}");
        }
    }
}

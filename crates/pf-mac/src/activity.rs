//! `NSProcessInfo` activities: what keeps App Nap off the app (#1613).

#[cfg(target_os = "macos")]
use objc2::{rc::Retained, runtime::NSObjectProtocol, runtime::ProtocolObject};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

/// While one lives, macOS neither naps the app nor coalesces its timers; the Mac still idle-sleeps as it would
/// without it. Each is its own activity. Nothing off Mac.
pub struct Activity(#[cfg(target_os = "macos")] Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: the token is opaque: all we do with it is hand it to `endActivity:` and release it, and `NSProcessInfo` is
// thread-safe (Apple's Threading Programming Guide, "Thread-Safe Classes").
#[cfg(target_os = "macos")]
unsafe impl Send for Activity {}

impl Activity {
    /// `reason` shows in `log` and Activity Monitor's tools.
    #[must_use]
    pub fn begin(reason: &str) -> Self {
        #[cfg(target_os = "macos")]
        {
            let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep | NSActivityOptions::LatencyCritical;
            let info = NSProcessInfo::processInfo();
            Self(info.beginActivityWithOptions_reason(options, &NSString::from_str(reason)))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = reason;
            Self()
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Activity {
    fn drop(&mut self) {
        // SAFETY: the token `beginActivityWithOptions:reason:` gave us, ended this once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

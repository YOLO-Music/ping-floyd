//! macOS secure keyboard entry while a password field has focus, so other apps can't read the keys (#956 finding 6).

use std::sync::atomic::{AtomicBool, Ordering};

/// Whether we turned it on: Carbon counts enables, so each on must be matched by exactly one off.
static ON: AtomicBool = AtomicBool::new(false);

/// Turns secure keyboard entry on while a secret field has focus in the active window, off otherwise. Idempotent
/// and balanced: repeated calls change nothing, and it's turned off at exit. Does nothing off Mac.
pub fn secure_input(on: bool) {
    #[cfg(target_os = "macos")]
    set(&ON, on, carbon::enable, carbon::disable);
    #[cfg(not(target_os = "macos"))]
    let _ = (on, &ON);
}

/// Calls `enable` or `disable` only when `on` changes `state`.
fn set(state: &AtomicBool, on: bool, enable: fn(), disable: fn()) {
    if state.swap(on, Ordering::AcqRel) != on {
        if on { enable() } else { disable() }
    }
}

#[cfg(target_os = "macos")]
mod carbon {
    use std::sync::Once;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn EnableSecureEventInput() -> i32;
        fn DisableSecureEventInput() -> i32;
    }

    unsafe extern "C" {
        fn atexit(f: extern "C" fn()) -> i32;
    }

    extern "C" fn off_at_exit() {
        super::secure_input(false);
    }

    pub(super) fn enable() {
        static AT_EXIT: Once = Once::new();
        // SAFETY: `off_at_exit` is a plain `extern "C" fn()` that lives for the whole program.
        AT_EXIT.call_once(|| unsafe {
            atexit(off_at_exit);
        });
        // SAFETY: no arguments; Carbon keeps a per-process count, which `set` keeps balanced.
        unsafe { EnableSecureEventInput() };
    }

    pub(super) fn disable() {
        // SAFETY: as above; only called after a matching enable.
        unsafe { DisableSecureEventInput() };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    static ENABLES: AtomicUsize = AtomicUsize::new(0);
    static DISABLES: AtomicUsize = AtomicUsize::new(0);

    fn enable() {
        ENABLES.fetch_add(1, Ordering::Relaxed);
    }

    fn disable() {
        DISABLES.fetch_add(1, Ordering::Relaxed);
    }

    #[test]
    fn on_and_off_calls_balance() {
        let state = AtomicBool::new(false);
        for on in [false, true, true, false, false, true, false] {
            set(&state, on, enable, disable);
        }
        assert_eq!(
            (ENABLES.load(Ordering::Relaxed), DISABLES.load(Ordering::Relaxed)),
            (2, 2)
        );
        assert!(!state.load(Ordering::Relaxed));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_real_calls_leave_it_off() {
        secure_input(true);
        secure_input(true);
        secure_input(false);
        assert!(!ON.load(Ordering::Relaxed));
    }
}

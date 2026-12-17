//! macOS secure keyboard entry while a password field has focus, so other apps can't read the keys (#956 finding 6).

use std::sync::atomic::{AtomicUsize, Ordering};

/// How many secret fields hold it on. Carbon is called only on 0 to 1 and 1 to 0, so its own count stays at 0 or 1.
static HOLDERS: AtomicUsize = AtomicUsize::new(0);

/// Secure keyboard entry, on while any secret field has focus in the active window. Each holder calls `true` once
/// when it takes focus and `false` once when it loses it (`TextInput` keeps a flag so its calls pair up); an
/// extra `false` is ignored. Two fields hand over safely: the new one's `true` comes before the old one's `false`.
/// Turned off at exit. Does nothing off Mac.
pub fn secure_input(on: bool) {
    #[cfg(target_os = "macos")]
    set(&HOLDERS, on, carbon::enable, carbon::disable);
    #[cfg(not(target_os = "macos"))]
    let _ = (on, &HOLDERS);
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // only the tests use it off Mac
/// Counts a holder in or out; calls `enable` when the first comes in and `disable` when the last goes out.
fn set(holders: &AtomicUsize, on: bool, enable: fn(), disable: fn()) {
    if on {
        if holders.fetch_add(1, Ordering::AcqRel) == 0 {
            enable();
        }
    } else if holders.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1)) == Ok(1) {
        disable();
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
        if super::HOLDERS.swap(0, std::sync::atomic::Ordering::AcqRel) > 0 {
            disable();
        }
    }

    pub(super) fn enable() {
        static AT_EXIT: Once = Once::new();
        // SAFETY: `off_at_exit` is a plain `extern "C" fn()` that lives for the whole program.
        AT_EXIT.call_once(|| unsafe {
            atexit(off_at_exit);
        });
        // SAFETY: no arguments; Carbon keeps a per-process count, which `set` keeps at 0 or 1.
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
        let holders = AtomicUsize::new(0);
        // a stray off, field A on, focus moves to B (B's on, then A's off), B off, another stray off
        for on in [false, true, true, false, false, false] {
            set(&holders, on, enable, disable);
            if on {
                assert_eq!(ENABLES.load(Ordering::Relaxed) - DISABLES.load(Ordering::Relaxed), 1); // on while held
            }
        }
        assert_eq!(
            (ENABLES.load(Ordering::Relaxed), DISABLES.load(Ordering::Relaxed)),
            (1, 1)
        );
        assert_eq!(holders.load(Ordering::Relaxed), 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_real_calls_leave_it_off() {
        secure_input(true);
        secure_input(false);
        secure_input(false);
        assert_eq!(HOLDERS.load(Ordering::Relaxed), 0);
    }
}

//! The Mac backend (#985): `ScreenCaptureKit` for screens, windows and their sound, `AVFoundation` for cameras,
//! `CoreMIDI` for MIDI. TCC asks on first use: listing sources asks for screen recording, opening a camera for the
//! camera (the mic is the engine's, #947). Needs macOS 14 (`ScreenCaptureKit`'s screenshots and content info).
#![allow(clippy::cast_possible_wrap)] // the OS APIs take signed sizes, rates and counts, all small
#![allow(clippy::doc_markdown)] // Apple's framework names, bare

mod camera;
mod midi;
mod pixels;
mod screen;

use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use objc2_foundation::NSError;

pub(crate) use camera::{cameras, start_camera};
pub(crate) use midi::{midi_inputs, open_midi};
pub(crate) use screen::{list_sources, start_app_audio, start_video};

use crate::CaptureError;

/// How long an OS call that answers through a completion handler may take.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs `start`, which hands its sender to an OS completion handler, and waits for the answer.
fn wait<T>(start: impl FnOnce(SyncSender<T>)) -> Result<T, CaptureError> {
    let (tx, rx): (SyncSender<T>, Receiver<T>) = sync_channel(1);
    start(tx);
    rx.recv_timeout(ANSWER_TIMEOUT)
        .map_err(|_| CaptureError::Os("the OS didn't answer".into()))
}

fn os_error(e: &NSError) -> CaptureError {
    CaptureError::Os(e.localizedDescription().to_string())
}

/// An OS object moved into a `Running`'s stop.
struct Sendable<T>(T);
// SAFETY: only wraps ScreenCaptureKit streams, AVFoundation sessions and CoreMIDI refs, which Apple documents as
// usable from any thread; the wrapper is only used to stop and release them.
unsafe impl<T> Send for Sendable<T> {}

impl<T> Sendable<T> {
    /// The wrapped value (a method, so closures capture the whole `Sendable`, not its non-`Send` field).
    fn get(&self) -> &T {
        &self.0
    }
}

/// Nanoseconds a host-clock tick is worth (`mach_absolute_time`, which `Instant` and CoreMedia's host clock use).
#[allow(deprecated)] // libc points at the mach2 crate; these two calls don't need another dependency
fn ticks_to_ns(ticks: u64) -> u64 {
    static TIMEBASE: OnceLock<(u64, u64)> = OnceLock::new();
    let &(numer, denom) = TIMEBASE.get_or_init(|| {
        let mut tb = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: `tb` is a valid out pointer for the call.
        unsafe { libc::mach_timebase_info(&raw mut tb) };
        (u64::from(tb.numer.max(1)), u64::from(tb.denom.max(1)))
    });
    (u128::from(ticks) * u128::from(numer) / u128::from(denom)) as u64
}

/// The `Instant` of a host-clock time given in nanoseconds; a time in the future is now.
#[allow(deprecated)] // as above
fn instant_at(at_ns: u64) -> Instant {
    // SAFETY: no arguments; reads the host clock.
    let now_ns = ticks_to_ns(unsafe { libc::mach_absolute_time() });
    instant_before(Instant::now(), now_ns, at_ns)
}

fn instant_before(now: Instant, now_ns: u64, at_ns: u64) -> Instant {
    now.checked_sub(Duration::from_nanos(now_ns.saturating_sub(at_ns)))
        .unwrap_or(now)
}

/// This process and its children, grandchildren and so on: the engine's helper is a child.
fn our_process_tree() -> Vec<libc::pid_t> {
    // SAFETY: no arguments.
    let mut tree = vec![unsafe { libc::getpid() }];
    let mut i = 0;
    while let Some(&pid) = tree.get(i) {
        let mut kids = [0 as libc::pid_t; 256];
        // SAFETY: `kids` is a writable buffer of the byte size passed.
        let n = unsafe { libc::proc_listchildpids(pid, kids.as_mut_ptr().cast(), size_of_val(&kids) as i32) };
        tree.extend(kids.iter().take(usize::try_from(n).unwrap_or(0)).filter(|&&k| k > 0));
        i += 1;
    }
    tree
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_times_map_onto_instants() {
        let now = Instant::now();
        assert_eq!(
            instant_before(now, 5_000_000, 3_000_000),
            now.checked_sub(Duration::from_millis(2)).unwrap()
        );
        assert_eq!(instant_before(now, 5_000_000, 9_000_000), now); // the future is now
        assert!(ticks_to_ns(1_000_000) > 0);
    }

    #[test]
    fn our_tree_starts_with_us() {
        // SAFETY: no arguments.
        assert_eq!(our_process_tree()[0], unsafe { libc::getpid() });
    }
}

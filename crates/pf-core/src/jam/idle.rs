//! An idle timeout for a blocking transfer: ureq only has total timeouts, so a stalled download or upload would hold
//! its thread for the whole hour. [`watch`] runs the transfer on a thread of its own and gives up when nothing has
//! moved for `idle`; the transfer's readers call [`beat`] as bytes move and stop at the next read once it gave up.

use std::cell::RefCell;
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// How long a transfer may move nothing before it gives up (today's app gives up at 60 s).
pub const IDLE: Duration = Duration::from_secs(60);

/// What the user is told, with the Retry beside it.
pub const STALLED: &str = "The transfer stalled: nothing moved for a while. Retry when your connection is back.";

#[derive(Default)]
struct Pulse {
    last: AtomicU64, // ms since `start` of the latest sign of life
    stop: AtomicBool,
}

thread_local! { static PULSE: RefCell<Option<(Arc<Pulse>, Instant)>> = const { RefCell::new(None) }; }

/// A sign of life from the transfer running on this thread (nothing outside [`watch`]).
pub fn beat() {
    PULSE.with_borrow(|p| {
        if let Some((p, start)) = p {
            p.last.store(start.elapsed().as_millis() as u64, Relaxed);
        }
    });
}

pub fn given_up() -> bool {
    PULSE.with_borrow(|p| p.as_ref().is_some_and(|(p, _)| p.stop.load(Relaxed)))
}

/// A reader that beats on every read and fails once the watcher gave up.
pub struct Beating<R>(pub R);

impl<R: Read> Read for Beating<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if given_up() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, STALLED));
        }
        let n = self.0.read(buf)?;
        beat();
        Ok(n)
    }
}

/// Runs `work` on its own thread. Its result, or [`STALLED`] when it beat nothing for `idle`; the thread is then told
/// to stop and ends at its next read (or when its socket's own timeout does: ureq can't be interrupted).
pub fn watch<T: Send + 'static>(
    idle: Duration,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (pulse, start) = (Arc::new(Pulse::default()), Instant::now());
    let (tx, rx) = std::sync::mpsc::channel();
    let p = pulse.clone();
    std::thread::spawn(move || {
        PULSE.set(Some((p, start)));
        beat();
        let _ = tx.send(work());
    });
    let tick = (idle / 4).clamp(Duration::from_millis(5), Duration::from_secs(1));
    loop {
        match rx.recv_timeout(tick) {
            Ok(r) => return r,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err("The transfer failed.".into()),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let quiet = start
                    .elapsed()
                    .saturating_sub(Duration::from_millis(pulse.last.load(Relaxed)));
                if quiet >= idle {
                    pulse.stop.store(true, Relaxed);
                    return Err(STALLED.into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_that_beats_runs_on_and_work_that_stalls_gives_up() {
        // Wide margins: a busy CI machine can hold a thread up for 100 ms and more.
        let ok = watch(Duration::from_secs(1), || {
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(40));
                beat(); // 1.2 s in all, never 1 s quiet
            }
            Ok(7)
        });
        assert_eq!(ok, Ok(7));
        let t = Instant::now();
        let stalled: Result<(), _> = watch(Duration::from_millis(100), || {
            std::thread::sleep(Duration::from_secs(5));
            Ok(())
        });
        assert_eq!(stalled, Err(STALLED.to_owned()));
        assert!(t.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn a_reader_stops_once_the_watcher_gave_up() {
        let (tx, rx) = std::sync::mpsc::channel();
        let r: Result<(), _> = watch(Duration::from_millis(60), move || {
            std::thread::sleep(Duration::from_millis(400));
            let mut r = Beating(&b"abc"[..]);
            let _ = tx.send(r.read(&mut [0u8; 3]).is_err());
            Ok(())
        });
        assert!(r.is_err());
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "the abandoned read fails"
        );
    }
}

//! When an instrument is done loading its sounds (a drum sampler's come in on threads of its own, for seconds, and it never
//! says so): once the process stops working. A render before that has notes missing.
use std::time::{Duration, Instant};

use crate::os::{self, Load};

/// At least this long, however still it is…
const LEAST: Duration = Duration::from_secs(3);
/// …then until nothing moved for this long…
const STILL: Duration = Duration::from_secs(1);
/// …looked at this often…
const LOOK: Duration = Duration::from_millis(250);
/// …and no longer than this (the stand-ins' own, for their tests).
const MOST: Duration = Duration::from_secs(60);
const TEST_MOST: Duration = Duration::from_secs(10);
/// Between two looks, more than this is loading: a fifth of a core, and bytes that came into memory or off the disk. An
/// idle plug-in's timers are under it.
const CPU: Duration = Duration::from_millis(50);
const BYTES: u64 = 256 << 10;

/// Pumps the plug-ins' windows until they are quiet; false: they never were.
pub(super) fn wait(test_inserts: bool) -> bool {
    let most = if test_inserts { TEST_MOST } else { MOST };
    let from = Instant::now();
    let mut watch = Watch::default();
    loop {
        let look = Instant::now() + LOOK;
        while Instant::now() < look {
            os::pump_windows();
            std::thread::sleep(Duration::from_millis(5));
        }
        let at = from.elapsed();
        if watch.look(at, os::load()) {
            return true;
        }
        if at >= most {
            return false;
        }
    }
}

#[derive(Default)]
struct Watch {
    last: Option<Load>,
    /// When it last moved.
    moved: Duration,
}

impl Watch {
    /// `now` at `at` from the start: whether it's quiet. An OS that doesn't say never is.
    fn look(&mut self, at: Duration, now: Option<Load>) -> bool {
        let still = self.last.zip(now).is_some_and(|(a, b)| {
            b.cpu.saturating_sub(a.cpu) <= CPU
                && b.memory.abs_diff(a.memory) <= BYTES
                && b.read.saturating_sub(a.read) <= BYTES
        });
        if !still {
            self.moved = at;
        }
        self.last = now;
        at >= LEAST && at.saturating_sub(self.moved) >= STILL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When a process that used `load(look)` by each look is quiet.
    fn quiet(load: impl Fn(u64) -> Option<Load>) -> Option<Duration> {
        let mut w = Watch::default();
        (1..=240)
            .map(|n| (LOOK * n, load(u64::from(n))))
            .find_map(|(at, l)| w.look(at, l).then_some(at))
    }

    #[test]
    fn quiet_is_a_second_with_nothing_moving_and_never_before_three() {
        let ms = Duration::from_millis;
        let idle = |n: u64| Load {
            cpu: ms(10 * n), // timers
            memory: 1 << 30,
            read: 0,
        };
        assert_eq!(quiet(|n| Some(idle(n))), Some(LEAST));
        // each alone keeps it waiting: loading to look 20 (5 s)
        let one = |f: fn(&mut Load, u64)| {
            quiet(move |n| {
                let mut l = idle(n);
                f(&mut l, n.min(20));
                Some(l)
            })
        };
        assert_eq!(one(|l, n| l.cpu += Duration::from_millis(100 * n)), Some(ms(6_000)));
        assert_eq!(one(|l, n| l.memory += n << 20), Some(ms(6_000)));
        assert_eq!(
            one(|l, n| l.read += n << 20),
            Some(ms(6_000)),
            "a slow disk: little else moves"
        );
        assert_eq!(
            quiet(|n| Some(Load {
                read: n << 20,
                ..idle(n)
            })),
            None
        );
        assert_eq!(quiet(|_| None), None);
    }
}

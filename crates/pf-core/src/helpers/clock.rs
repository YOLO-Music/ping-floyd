//! The room clock for playing together (`renderer/clock.ts`).

/// One `{t:'time'}` round trip: `c` sent (our clock), `s` the room server's `Date.now()`, `r` answered (our clock).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub c: f64,
    pub s: f64,
    pub r: f64,
}

/// The offset to add to our clock, and the round trip it came from (the "in sync ±N ms" is `rtt / 2`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockOffset {
    pub offset: f64,
    pub rtt: f64,
}

/// The quickest round trip wins: it waited least in any queue. The answer is taken as made halfway.
pub fn clock_of(samples: impl IntoIterator<Item = Sample>) -> Option<ClockOffset> {
    let mut best: Option<ClockOffset> = None;
    for Sample { c, s, r } in samples {
        if r >= c && best.is_none_or(|b| r - c < b.rtt) {
            best = Some(ClockOffset {
                offset: s - (c + r) / 2.0,
                rtt: r - c,
            });
        }
    }
    best
}

/// A click's first beat at or after room time `t`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beat {
    pub n: f64,
    pub time: f64,
    pub period: f64,
}

/// A click started at room time `at` (beat 0) at `bpm`: its first beat at or after `t`.
pub fn beat_from(at: f64, bpm: f64, t: f64) -> Beat {
    let period = 60000.0 / bpm;
    let n = ((t - at) / period - 1e-9).ceil().max(0.0);
    Beat {
        n,
        time: at + n * period,
        period,
    }
}

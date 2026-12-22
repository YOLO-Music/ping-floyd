//! The room clock for playing together (`renderer/clock.ts`).

// A port of today's TypeScript, kept close to it so the fixtures match bit for bit.
#![allow(clippy::manual_midpoint)]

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

#[cfg(test)]
// Tests may unwrap: a bad fixture should fail loudly.
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use crate::jam::clock;
    use crate::testing::ts::same;
    use crate::testing::ts::{cases, load};
    use serde_json::{Value, json};

    #[test]
    fn clock_matches_the_ts() {
        let f = load(include_str!("../../fixtures/clock.json"));
        for (i, o) in cases(&f, "clockOf") {
            let samples = i.as_array().unwrap().iter().map(|s| clock::Sample {
                c: s["c"].as_f64().unwrap(),
                s: s["s"].as_f64().unwrap(),
                r: s["r"].as_f64().unwrap(),
            });
            let got = clock::clock_of(samples).map_or(Value::Null, |c| json!({"offset": c.offset, "rtt": c.rtt}));
            same!(got, o, "{i}");
        }
        for (i, o) in cases(&f, "beatFrom") {
            let [at, bpm, t] = [0, 1, 2].map(|k| i[k].as_f64().unwrap());
            let b = clock::beat_from(at, bpm, t);
            same!(json!({"n": b.n, "time": b.time, "period": b.period}), o, "{i}");
        }
    }
}

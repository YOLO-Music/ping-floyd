//! Recording in the jam room (#1028), as today's jam-take.ts does it: where a take starts (the cycle, the punch-in, the
//! playhead's bar) and its count-in or pre-roll, what the room would refuse before taking the lock (someone else's
//! lock, the caps), when a punch ends itself, and where the engine's frames land (`start − in + latency`, a lane per
//! pass of a cycle).

use serde_json::Value;

use super::js::{get, list, same};
use super::pass::{Pass, Span, passes_of, punch_ends};
use super::rules::{CLIPS, HOUR, RATE, TRACKS};
use super::vm::LockVm;

/// How a take starts, from the transport as it's set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Start {
    /// Where the song plays from (already playing: where it is).
    pub from: f64,
    /// The count-in before `from`: the click alone (only where the pre-roll would go before 0).
    pub lead: f64,
    /// The record point: the take is cut to start here (and with Punch to end at the punch-out). `None`: a take
    /// started while playing keeps everything from where it began.
    pub cut: Option<Span>,
    /// Restart the transport from `from` (stopped, or punching while it plays).
    pub restart: bool,
}

/// What the transport looks like when Record is pressed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transport {
    /// The playhead.
    pub now: f64,
    pub playing: bool,
    /// A bar, in samples.
    pub bar: f64,
    /// Bars of count-in (0: none).
    pub count_in: u32,
    pub snap: bool,
    /// The cycle while it's on.
    pub cycle: Option<Span>,
    /// The punch range while Punch is on.
    pub punch: Option<Span>,
}

/// Where a take starts (jam-take.ts `record`): Punch at the punch-in after at least a bar of pre-roll; else the
/// cycle's start; else the playhead's bar (Snap) or the playhead. Stopped, the song pre-rolls by the count-in
/// (the part before 0 is the click alone); playing, a take starts where it is.
pub fn start(t: &Transport) -> Start {
    if t.playing && t.punch.is_none() {
        return Start {
            from: t.now.max(0.0),
            lead: 0.0,
            cut: None,
            restart: false,
        };
    }
    let point = match (t.punch, t.cycle) {
        (Some(p), _) => p.start,
        (None, Some(c)) => c.start,
        _ if t.snap && t.bar > 0.0 => (t.now.max(0.0) / t.bar).floor() * t.bar,
        _ => t.now.max(0.0),
    }
    .round();
    let bars = if t.punch.is_some() {
        t.count_in.max(1)
    } else {
        t.count_in
    };
    let pre = f64::from(bars) * t.bar;
    Start {
        from: (point - pre).max(0.0),
        lead: (pre - point).max(0.0),
        cut: Some(Span {
            start: point,
            end: t.punch.map_or(HOUR, |p| p.end),
        }),
        restart: true,
    }
}

/// When a punched take ends itself (playing on): half a second and the armed strips' slowest latency past the
/// punch-out, as the playhead is seen; the landing cuts it exactly. `None`: no punch, or it overlaps a running
/// cycle (a loop take inside the punch).
pub fn punch_out_at(punch: Option<Span>, cycle: Option<Span>, latency: f64) -> Option<f64> {
    punch
        .filter(|p| punch_ends(*p, cycle))
        .map(|p| p.end + RATE / 2.0 + latency.max(0.0))
}

/// What the room would refuse anyway, said before taking the lock (jam-take.ts `recordRefusal`, and someone
/// else's lock on the song or a routed track, in the room's words). `routes`: each armed strip's track, `None` a
/// new one.
pub fn refusal(song: &Value, routes: &[Option<Value>], locks: &[LockVm]) -> Option<String> {
    for l in locks.iter().filter(|l| !l.mine) {
        match &l.tracks {
            None => return Some(format!("{} is recording: wait for the take.", l.name)),
            Some(held)
                if routes
                    .iter()
                    .flatten()
                    .any(|r| held.iter().any(|h| same(Some(h), Some(r)))) =>
            {
                return Some(format!("{} is recording on that track: wait for the take.", l.name));
            }
            Some(_) => {}
        }
    }
    let tracks = list(song, "tracks");
    let new_tracks = routes.iter().filter(|r| r.is_none()).count();
    if (tracks.len() + new_tracks) as f64 > TRACKS {
        return Some(format!("A song holds {TRACKS} tracks. Delete one first."));
    }
    let clips: usize = tracks.iter().map(|t| list(t, "clips").len()).sum();
    if (clips + routes.len()) as f64 > CLIPS {
        return Some(format!("A song holds {CLIPS} takes. Delete some first."));
    }
    // an instrument track takes MIDI, not a recording (the room's words)
    if routes.iter().flatten().any(|r| {
        tracks
            .iter()
            .any(|t| same(get(t, "id"), Some(r)) && get(t, "sound").is_some())
    }) {
        return Some("An instrument track takes MIDI, not a recording: arm an audio track.".into());
    }
    None
}

/// A new take's id: 32 random hex digits (a file name the take's folder takes).
pub fn take_id() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b); // shortcut: no randomness only makes ids repeat (then the file exists: refused), never panics
    format!("{:032x}", u128::from_le_bytes(b))
}

/// A closed take's passes on the timeline: its frame `head + k` was recorded with the playhead at `at + k`
/// (wrapping at the cycle), answering what was heard `latency` before. The landing then cuts them to the record
/// point (`take::placement`).
pub fn passes(at: f64, head: f64, frames: f64, latency: f64, cycle: Option<(f64, f64)>) -> Vec<Pass> {
    let lp = cycle.map(|(start, end)| Span { start, end });
    passes_of(at, (frames - head).max(0.0), latency, lp, head)
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // whole samples
mod tests {
    use serde_json::json;

    use super::*;
    use crate::jam::pass::take_place;
    use crate::jam::rules::{Lock, Me, Opts, jam_change};

    const BAR: f64 = 96_000.0; // 120 BPM, 4/4

    fn t() -> Transport {
        Transport {
            now: 150_000.0,
            playing: false,
            bar: BAR,
            count_in: 1,
            snap: true,
            cycle: None,
            punch: None,
        }
    }

    #[test]
    fn a_take_starts_on_the_bar_after_a_count_in_and_pre_rolls_where_it_can() {
        let s = start(&t());
        assert_eq!(
            (s.from, s.lead, s.restart),
            (0.0, 0.0, true),
            "bar 2's pre-roll is bar 1"
        );
        assert_eq!(s.cut.map(|c| c.start), Some(BAR));
        let s = start(&Transport { now: 10.0, ..t() });
        assert_eq!(
            (s.from, s.lead),
            (0.0, BAR),
            "from bar 1: the count-in is the click alone"
        );
        let s = start(&Transport {
            snap: false,
            count_in: 0,
            ..t()
        });
        assert_eq!(
            (s.from, s.lead, s.cut.map(|c| c.start)),
            (150_000.0, 0.0, Some(150_000.0))
        );
        let s = start(&Transport { playing: true, ..t() });
        assert_eq!(
            (s.from, s.cut, s.restart),
            (150_000.0, None, false),
            "on the fly: where it is"
        );
        let cycle = Some(Span {
            start: 2.0 * BAR,
            end: 4.0 * BAR,
        });
        assert_eq!(start(&Transport { cycle, ..t() }).cut.map(|c| c.start), Some(2.0 * BAR));
    }

    /// Punch 2–3 with Count-in off still pre-rolls a bar, restarts while playing, and lands exactly bar 2.
    #[test]
    fn punch_boundaries() {
        let punch = Some(Span {
            start: BAR,
            end: 2.0 * BAR,
        });
        let s = start(&Transport {
            punch,
            count_in: 0,
            playing: true,
            ..t()
        });
        assert_eq!((s.from, s.lead, s.restart), (0.0, 0.0, true));
        assert_eq!(s.cut, punch);
        // it ends itself past the punch-out, unless it overlaps a running cycle
        assert_eq!(punch_out_at(punch, None, 300.0), Some(2.0 * BAR + 24_000.0 + 300.0));
        assert_eq!(
            punch_out_at(
                punch,
                Some(Span {
                    start: 0.0,
                    end: 4.0 * BAR
                }),
                0.0
            ),
            None
        );
        assert!(
            punch_out_at(
                punch,
                Some(Span {
                    start: 3.0 * BAR,
                    end: 4.0 * BAR
                }),
                0.0
            )
            .is_some()
        );
        assert_eq!(punch_out_at(None, None, 0.0), None);
        // the engine recorded from 0 (the pre-roll) to past the punch-out, 400 samples late: cut to exactly bar 2
        let p = passes(0.0, 0.0, 2.0 * BAR + 30_000.0, 400.0, None);
        let landed = take_place(&p, s.cut).place.unwrap();
        assert_eq!((landed.start, landed.length), (BAR, BAR));
        assert_eq!(
            landed.at,
            BAR + 400.0,
            "the file's frame for bar 2 is the latency later"
        );
    }

    #[test]
    fn a_take_lands_at_start_minus_in_plus_latency_and_a_cycle_makes_a_lane_per_pass() {
        // a count-in of 1,000 frames first in the file, then the playhead from 48,000; 256 frames late
        let p = passes(48_000.0, 1_000.0, 1_000.0 + 96_000.0, 256.0, None);
        assert_eq!(
            p,
            [Pass {
                start: 48_000.0 - 256.0,
                at: 1_000.0,
                length: 96_000.0
            }]
        );
        // a frame k into the file sits at start − in + k: the count-in's frame 1,000 is the playhead's 48,000 heard late
        assert_eq!(p[0].start - p[0].at + 1_000.0, 48_000.0 - 256.0);
        // three passes of a 1 s cycle: three lanes, the last whole one playing
        let p = passes(48_000.0, 0.0, 3.0 * 48_000.0, 256.0, Some((48_000.0, 96_000.0)));
        let place = take_place(
            &p,
            Some(Span {
                start: 48_000.0,
                end: HOUR,
            }),
        );
        assert_eq!(place.lanes.as_ref().map(Vec::len), Some(3));
        assert!(place.lanes.unwrap().iter().all(|l| l.start == 48_000.0));
    }

    #[test]
    fn someone_elses_lock_refuses_here_and_in_the_room() {
        let song =
            json!({ "id": "s", "tracks": [{ "id": 1, "clips": [] }, { "id": 2, "clips": [], "sound": "keys" }] });
        let theirs = |tracks: Option<Vec<Value>>| LockVm {
            name: "bob".into(),
            tracks,
            mine: false,
        };
        let on_1 = [theirs(Some(vec![json!(1)]))];
        assert_eq!(
            refusal(&song, &[Some(json!(1))], &on_1).as_deref(),
            Some("bob is recording on that track: wait for the take.")
        );
        assert_eq!(refusal(&song, &[None], &on_1), None, "a new track is free");
        assert_eq!(
            refusal(&song, &[None], &[theirs(None)]).as_deref(),
            Some("bob is recording: wait for the take.")
        );
        let mine = LockVm {
            mine: true,
            ..theirs(None)
        };
        assert_eq!(refusal(&song, &[Some(json!(1))], &[mine]), None, "my own lock");
        assert!(refusal(&song, &[Some(json!(2))], &[]).is_some_and(|e| e.contains("MIDI")));
        assert!(refusal(&song, &vec![None; 15], &[]).is_some_and(|e| e.starts_with("A song holds 16 tracks")));
        // the room says the same to alice while bob's lock holds track 1
        let me = Me {
            id: json!(7),
            name: "alice".into(),
            ..Me::default()
        };
        let o = Opts {
            now: 1.0,
            locks: vec![Lock {
                id: json!(9),
                name: "bob".into(),
                song: json!("s"),
                tracks: Some(vec![json!(1)]),
                takes: 1.0,
            }],
            ..Opts::default()
        };
        let lock = json!({ "do": "lock", "song": "s", "tracks": [1], "takes": 1 });
        assert_eq!(
            jam_change(std::slice::from_ref(&song), &lock, &me, &o)["error"],
            json!("bob is recording on that track: wait for the take.")
        );
        let free = json!({ "do": "lock", "song": "s", "tracks": [], "takes": 1 });
        assert!(jam_change(&[song], &free, &me, &o).get("lock").is_some());
    }
}

//! The piano roll's maths (#676): a MIDI region's notes (today's flat `[tick, ticks, key, velocity, …]`, 480 a beat,
//! from the region's start) on a grid, moved, resized, quantized, duplicated and made louder. Limits are the rules':
//! keys 0–127, velocities 1–127, no note of no length, nothing moved before the region's start.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

/// Ticks to a beat.
pub const PPQ: i64 = 480;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Note {
    pub at: i64,
    pub len: i64,
    pub key: u8,
    pub vel: u8,
}

/// What a selection names a note by (notes have no ids): where it starts and its key.
pub type Id = (i64, u8);

impl Note {
    pub fn id(&self) -> Id {
        (self.at, self.key)
    }

    pub fn end(&self) -> i64 {
        self.at + self.len
    }
}

/// The notes of a region's JSON, in the room's order.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped first
pub fn notes_of(region: &Value) -> Vec<Note> {
    let flat: Vec<i64> = region
        .get("notes")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |a| {
            a.iter().map(|v| v.as_f64().unwrap_or(0.0).round() as i64).collect()
        });
    let mut out: Vec<Note> = flat
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[at, len, key, vel]| Note {
            at,
            len: len.max(1),
            key: key.clamp(0, 127) as u8,
            vel: vel.clamp(1, 127) as u8,
        })
        .collect();
    out.sort_by_key(|n| n.id());
    out
}

/// The notes as the room's `clip` op takes them.
pub fn flat(notes: &[Note]) -> Vec<i64> {
    let mut sorted = notes.to_vec();
    sorted.sort_by_key(Note::id);
    sorted
        .iter()
        .flat_map(|n| [n.at, n.len, i64::from(n.key), i64::from(n.vel)])
        .collect()
}

/// The song's grid as a region sees it: lines every `step` ticks of the song, `origin` being the region's start.
#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub step: i64,
    pub origin: i64,
}

impl Grid {
    /// The nearest line to region tick `t`.
    pub fn near(self, t: i64) -> i64 {
        let step = self.step.max(1);
        (t + self.origin + step / 2).div_euclid(step) * step - self.origin
    }

    /// The line at or before `t`: a note drawn goes in the cell clicked.
    pub fn floor(self, t: i64) -> i64 {
        let step = self.step.max(1);
        (t + self.origin).div_euclid(step) * step - self.origin
    }
}

/// An edit of the selected notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Later by `dt` ticks and up by `dk` semitones, together: the whole selection stops at the first limit.
    Move {
        dt: i64,
        dk: i32,
    },
    /// The left edge by this much; the end stays.
    Start(i64),
    /// The right edge by this much.
    End(i64),
    /// Starts pulled `strength` percent of the way to the grid.
    Quantize {
        grid: (i64, i64),
        strength: u8,
    },
    /// Copies after the selection, a whole number of `step`s on; the copies are then selected.
    Duplicate {
        step: i64,
    },
    Delete,
    /// Louder (or softer) by this much.
    Louder(i32),
}

/// A region's notes and length after an edit, and what is selected then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edited {
    pub notes: Vec<Note>,
    pub sel: BTreeSet<Id>,
    /// Longer only when duplicates need room.
    pub length: i64,
}

/// `c` done to the notes `sel` names, in a region `length` ticks long. Names that are gone are skipped.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped first
pub fn apply(notes: &[Note], sel: &BTreeSet<Id>, length: i64, c: Change) -> Edited {
    let mut out = notes.to_vec();
    let picked: Vec<usize> = (0..out.len()).filter(|&i| sel.contains(&out[i].id())).collect();
    let mut new_length = length;
    let mut now: Vec<usize> = picked.clone();
    let of = |f: fn(&Note) -> i64| picked.iter().map(move |&i| f(&notes[i]));
    match c {
        Change::Move { dt, dk } => {
            let (Some(first), Some(last)) = (of(|n| n.at).min(), of(|n| n.at).max()) else {
                return Edited {
                    notes: out,
                    sel: BTreeSet::new(),
                    length,
                };
            };
            // a note already outside the region (a trim keeps them) is never pushed further, nor pulled in
            let dt = dt.clamp((-first).min(0), (length - 1 - last).max(0));
            let low = of(|n| i64::from(n.key)).min().unwrap_or(0);
            let high = of(|n| i64::from(n.key)).max().unwrap_or(127);
            let dk = i64::from(dk).clamp(-low, 127 - high);
            for &i in &picked {
                out[i].at += dt;
                out[i].key = (i64::from(out[i].key) + dk) as u8;
            }
        }
        Change::Start(d) => {
            for &i in &picked {
                let end = out[i].end();
                let at = (out[i].at + d).clamp(0.min(out[i].at), end - 1);
                out[i].at = at;
                out[i].len = end - at;
            }
        }
        Change::End(d) => {
            for &i in &picked {
                let n = out[i];
                out[i].len = (n.len + d).min(n.len.max(length - n.at)).max(1);
            }
        }
        Change::Quantize {
            grid: (step, origin),
            strength,
        } => {
            let grid = Grid { step, origin };
            for &i in &picked {
                let at = out[i].at;
                let off = (grid.near(at) - at) * i64::from(strength.min(100));
                // rounded away from zero, as much early as late
                let moved = at + (off + 50 * off.signum()) / 100;
                out[i].at = moved.clamp(0, (length - 1).max(0));
            }
        }
        Change::Duplicate { step } => {
            let (Some(first), Some(end)) = (of(|n| n.at).min(), of(Note::end).max()) else {
                return Edited {
                    notes: out,
                    sel: BTreeSet::new(),
                    length,
                };
            };
            let step = step.max(1);
            let on = ((end - first + step - 1) / step).max(1) * step;
            now.clear();
            for &i in &picked {
                let mut n = notes[i];
                n.at += on;
                new_length = new_length.max(n.end());
                now.push(out.len());
                out.push(n);
            }
        }
        Change::Delete => {
            out.retain(|n| !sel.contains(&n.id()));
            now.clear();
        }
        Change::Louder(d) => {
            for &i in &picked {
                out[i].vel = (i64::from(out[i].vel) + i64::from(d)).clamp(1, 127) as u8;
            }
        }
    }
    let sel = now.iter().map(|&i| out[i].id()).collect();
    out.sort_by_key(Note::id);
    Edited {
        notes: out,
        sel,
        length: new_length,
    }
}

/// A new note in the cell at `at`: `len` ticks, cut at the region's end. `None` outside the region or on a note there.
pub fn draw(notes: &[Note], at: i64, len: i64, key: u8, vel: u8, length: i64) -> Option<(Vec<Note>, Id)> {
    let at = at.max(0);
    if at >= length || notes.iter().any(|n| n.key == key && n.at <= at && at < n.end()) {
        return None;
    }
    let n = Note {
        at,
        len: len.min(length - at).max(1),
        key: key.min(127),
        vel: vel.clamp(1, 127),
    };
    let mut out = notes.to_vec();
    out.push(n);
    out.sort_by_key(Note::id);
    Some((out, n.id()))
}

/// The velocity lane's drag: each stalk passed takes its new height.
pub fn velocities(notes: &[Note], set: &BTreeMap<Id, u8>) -> Vec<Note> {
    notes
        .iter()
        .map(|n| Note {
            vel: set.get(&n.id()).map_or(n.vel, |v| (*v).clamp(1, 127)),
            ..*n
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn n(at: i64, len: i64, key: u8) -> Note {
        Note { at, len, key, vel: 100 }
    }

    fn all(notes: &[Note]) -> BTreeSet<Id> {
        notes.iter().map(Note::id).collect()
    }

    #[test]
    fn notes_read_and_write_as_the_song_has_them() {
        let got = notes_of(&json!({ "notes": [480, 240, 72, 64, 0, 480.4, 60, 200] }));
        assert_eq!(
            got,
            [
                Note {
                    at: 0,
                    len: 480,
                    key: 60,
                    vel: 127
                },
                Note {
                    at: 480,
                    len: 240,
                    key: 72,
                    vel: 64
                }
            ]
        );
        assert_eq!(flat(&[got[1], got[0]]), [0, 480, 60, 127, 480, 240, 72, 64]);
        assert!(notes_of(&json!({})).is_empty());
    }

    #[test]
    fn the_grid_is_the_songs_not_the_regions() {
        // the region starts 100 ticks past a beat
        let g = Grid { step: 480, origin: 580 };
        assert_eq!((g.near(0), g.near(150), g.near(100)), (-100, 380, -100));
        assert_eq!((g.floor(379), g.floor(380)), (-100, 380));
    }

    #[test]
    fn a_move_stops_the_whole_selection_at_the_first_limit() {
        let notes = [n(100, 50, 2), n(300, 50, 120)];
        let e = apply(&notes, &all(&notes), 1000, Change::Move { dt: -500, dk: -12 });
        assert_eq!(e.notes, [n(0, 50, 0), n(200, 50, 118)]);
        assert_eq!(e.sel, all(&e.notes), "the selection goes along");
        let e = apply(&notes, &all(&notes), 1000, Change::Move { dt: 5000, dk: 40 });
        assert_eq!(e.notes, [n(799, 50, 9), n(999, 50, 127)]);
        // a note a trim left outside stays where it is
        let hidden = [n(-200, 50, 60)];
        let e = apply(&hidden, &all(&hidden), 1000, Change::Move { dt: -10, dk: 0 });
        assert_eq!(e.notes, hidden);
    }

    #[test]
    fn resizing_never_leaves_no_length() {
        let notes = [n(480, 480, 60)];
        let s = all(&notes);
        assert_eq!(apply(&notes, &s, 1920, Change::End(-9999)).notes, [n(480, 1, 60)]);
        assert_eq!(
            apply(&notes, &s, 1920, Change::End(9999)).notes,
            [n(480, 1440, 60)],
            "to the region's end"
        );
        assert_eq!(apply(&notes, &s, 1920, Change::Start(-9999)).notes, [n(0, 960, 60)]);
        assert_eq!(apply(&notes, &s, 1920, Change::Start(9999)).notes, [n(959, 1, 60)]);
        // one already ringing past the end keeps its length until it is shortened
        let long = [n(0, 4000, 60)];
        assert_eq!(apply(&long, &all(&long), 1920, Change::End(100)).notes, long);
    }

    #[test]
    fn quantize_pulls_by_its_strength() {
        let notes = [n(100, 50, 60), n(400, 50, 62), n(960, 50, 64)];
        let q = |strength| Change::Quantize {
            grid: (480, 0),
            strength,
        };
        let at = |e: Edited| e.notes.iter().map(|n| n.at).collect::<Vec<_>>();
        assert_eq!(at(apply(&notes, &all(&notes), 1920, q(100))), [0, 480, 960]);
        assert_eq!(at(apply(&notes, &all(&notes), 1920, q(50))), [50, 440, 960]);
        assert_eq!(at(apply(&notes, &all(&notes), 1920, q(0))), [100, 400, 960]);
        // only what is selected; a line at the region's end pulls no note out of it
        let s = BTreeSet::from([(400, 62)]);
        assert_eq!(at(apply(&notes, &s, 450, q(100))), [100, 449, 960]);
    }

    #[test]
    fn duplicates_follow_the_selection_and_make_room() {
        let notes = [n(0, 240, 60), n(240, 100, 64), n(960, 480, 67)];
        let s = BTreeSet::from([(0, 60), (240, 64)]);
        let e = apply(&notes, &s, 1440, Change::Duplicate { step: 240 });
        assert_eq!(
            e.notes,
            [
                n(0, 240, 60),
                n(240, 100, 64),
                n(480, 240, 60),
                n(720, 100, 64),
                n(960, 480, 67)
            ]
        );
        assert_eq!(e.sel, BTreeSet::from([(480, 60), (720, 64)]));
        assert_eq!(e.length, 1440);
        let e = apply(&notes, &all(&notes), 1440, Change::Duplicate { step: 240 });
        assert_eq!((e.notes.len(), e.length), (6, 2880));
    }

    #[test]
    fn delete_and_velocity_keep_their_limits() {
        let notes = [n(0, 240, 60), n(240, 240, 64)];
        let s = BTreeSet::from([(0, 60)]);
        assert_eq!(apply(&notes, &s, 960, Change::Delete).notes, [n(240, 240, 64)]);
        assert_eq!(apply(&notes, &s, 960, Change::Louder(90)).notes[0].vel, 127);
        assert_eq!(apply(&notes, &s, 960, Change::Louder(-900)).notes[0].vel, 1);
        let v = velocities(&notes, &BTreeMap::from([((240, 64), 0)]));
        assert_eq!((v[0].vel, v[1].vel), (100, 1));
    }

    #[test]
    fn a_drawn_note_stays_in_the_region_and_off_its_neighbours() {
        let notes = [n(0, 480, 60)];
        let (got, id) = draw(&notes, 720, 480, 60, 90, 960).unwrap();
        assert_eq!((got[1].len, id), (240, (720, 60)));
        assert!(draw(&notes, 240, 120, 60, 90, 960).is_none(), "on a note");
        assert!(draw(&notes, 960, 120, 61, 90, 960).is_none(), "past the end");
        assert_eq!(
            draw(&notes, -50, 120, 61, 200, 960).unwrap().0[1],
            Note {
                at: 0,
                len: 120,
                key: 61,
                vel: 127
            }
        );
    }
}

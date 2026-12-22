//! A track's notes to its VST3 instrument (#1387). The [`Player`](super::Player) schedules them block by block, as it
//! mixes the stems, into the stem's [`Lane`]; the instrument in that stem's strip reads them there when the strip runs,
//! later in the same callback ([`crate::instrument`]). An Export schedules with the same [`Keys`], so it plays the same
//! notes. Nothing here allocates, locks or waits on the audio thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use super::{STEMS, sample};
use crate::wire::JamNote;

/// Events a lane holds in one block.
const EVENTS: usize = 512;

/// One end of a note, on the song's timeline in samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NoteEvent {
    at: u64,
    /// Where its note ends.
    end: u64,
    key: u8,
    /// 0: the note's end.
    velocity: u8,
}

/// `notes` as they're played, in order: an end before a start at the same sample, so a repeated key sounds again.
pub(crate) fn events(notes: &[JamNote]) -> Vec<NoteEvent> {
    let mut all = Vec::with_capacity(2 * notes.len());
    for n in notes.iter().filter(|n| n.key < 128 && n.velocity > 0) {
        let at = sample(n.start);
        let end = at.saturating_add(sample(n.len).max(1));
        let (key, velocity) = (n.key, n.velocity.min(127));
        all.push(NoteEvent { at, end, key, velocity });
        all.push(NoteEvent {
            at: end,
            end,
            key,
            velocity: 0,
        });
    }
    all.sort_by_key(|e| (e.at, e.velocity > 0));
    all
}

/// One stem's notes in the callback's block, from the player to the instrument. Both run on the audio thread, one after
/// the other: atomics only so that they can share it.
struct Lane {
    /// Counts blocks: a new number means new events.
    block: AtomicU64,
    len: AtomicUsize,
    events: [AtomicU64; EVENTS],
}

/// Every stem's [`Lane`].
pub(crate) struct Lanes(Box<[Lane]>);

impl Default for Lanes {
    fn default() -> Self {
        let lane = |_| Lane {
            block: AtomicU64::new(0),
            len: AtomicUsize::new(0),
            events: [const { AtomicU64::new(0) }; EVENTS],
        };
        Self((0..STEMS).map(lane).collect())
    }
}

/// Where an instrument reads its notes: the lane of its strip's stem, which moves with the strip.
#[derive(Clone, Default)]
pub(crate) struct Seat {
    lanes: Arc<Lanes>,
    /// Past the last: no stem, so no notes.
    stem: Arc<AtomicUsize>,
}

/// How far an instrument has read its lane.
#[derive(Default)]
pub(crate) struct Reader {
    stem: usize,
    block: u64,
    next: usize,
    /// Frames of the block it has played.
    done: usize,
}

impl Seat {
    pub(crate) fn new(lanes: Arc<Lanes>, stem: Option<usize>) -> Self {
        let seat = Self {
            lanes,
            stem: Arc::default(),
        };
        seat.sit(stem);
        seat
    }

    /// Its strip reads `stem` now.
    pub(crate) fn sit(&self, stem: Option<usize>) {
        self.stem.store(stem.unwrap_or(STEMS), Relaxed);
    }

    /// The notes in its next `frames` frames, as (frame, key, velocity; 0: let go); `moved` first when it reads another
    /// stem than before, whose notes it knows nothing of. A device's block comes in pieces: each has its own notes.
    pub(crate) fn read(&self, reader: &mut Reader, frames: usize, mut note: impl FnMut(Option<(usize, u8, u8)>)) {
        let stem = self.stem.load(Relaxed);
        if stem != reader.stem {
            *reader = Reader {
                stem,
                ..Reader::default()
            };
            note(None);
        }
        let Some(lane) = self.lanes.0.get(stem) else { return };
        let block = lane.block.load(Relaxed);
        if block != reader.block {
            (reader.block, reader.next, reader.done) = (block, 0, 0);
        }
        while let Some(e) = lane.events[..lane.len.load(Relaxed)].get(reader.next) {
            let e = e.load(Relaxed);
            let at = (e >> 16) as usize;
            if at >= reader.done + frames {
                break;
            }
            note(Some((at - reader.done, (e >> 8) as u8, e as u8)));
            reader.next += 1;
        }
        reader.done += frames;
    }
}

/// What sounds on one stem, on the audio thread: the song's notes and the keys played live.
#[derive(Clone, Copy)]
pub(crate) struct Keys {
    /// The song's keys that are down, a bit each, and where each one's last note ends.
    song: u128,
    ends: [u64; 128],
    live: u128,
    /// The song's sample it reads next: any other is a jump.
    next: Option<u64>,
}

impl Default for Keys {
    fn default() -> Self {
        Self {
            song: 0,
            ends: [0; 128],
            live: 0,
            next: None,
        }
    }
}

/// [`Keys`] for every stem, and the lanes they play into.
pub(crate) struct Notes {
    lanes: Arc<Lanes>,
    keys: Box<[Keys]>,
}

impl Notes {
    pub(crate) fn new(lanes: Arc<Lanes>) -> Self {
        Self {
            lanes,
            keys: vec![Keys::default(); STEMS].into(),
        }
    }

    /// A callback's block begins: the last one's events are played.
    pub(crate) fn begin(&self) {
        for lane in &self.lanes.0 {
            lane.len.store(0, Relaxed);
            lane.block.fetch_add(1, Relaxed);
        }
    }

    /// Frame `at` of the block: `key` down on `stem` (`velocity` 1 to 127) or, at 0, up. Room for the end of every
    /// key that's down is kept free, so a full lane leaves out a start and never an end.
    fn put(&self, stem: usize, at: usize, key: u8, velocity: u8) -> bool {
        let (lane, keys) = (&self.lanes.0[stem], &self.keys[stem]);
        let len = lane.len.load(Relaxed);
        let down = (keys.song | keys.live | 1 << key).count_ones() as usize;
        if velocity > 0 && len + 1 + down > EVENTS {
            return false;
        }
        let Some(slot) = lane.events.get(len) else { return false };
        slot.store((at as u64) << 16 | u64::from(key) << 8 | u64::from(velocity), Relaxed);
        lane.len.store(len + 1, Relaxed);
        true
    }

    /// A key played live on `stem`, at the block's start; `velocity` 0: let go.
    // shortcut: a live key sounds from its block's start (up to a block early or late); stamp it if anyone hears it
    pub(crate) fn live(&mut self, stem: usize, key: u8, velocity: u8) {
        if stem >= self.keys.len() || key > 127 {
            return;
        }
        let bit = 1 << key;
        if velocity > 0 {
            if self.put(stem, 0, key, velocity.min(127)) {
                self.keys[stem].live |= bit;
            }
        } else if self.keys[stem].live & bit != 0 {
            self.keys[stem].live &= !bit;
            if self.keys[stem].song & bit == 0 {
                self.put(stem, 0, key, 0);
            }
        }
    }

    /// Lets go of every live key: what played them is gone.
    pub(crate) fn live_up(&mut self) {
        for stem in 0..self.keys.len() {
            for key in bits(self.keys[stem].live) {
                self.live(stem, key, 0);
            }
        }
    }

    /// Lets go of the song's notes on `stem` at frame `at`; its tail rings on.
    pub(crate) fn rest(&mut self, stem: usize, at: usize) {
        let down = std::mem::take(&mut self.keys[stem].song);
        self.keys[stem].next = None;
        for key in bits(down & !self.keys[stem].live) {
            self.put(stem, at, key, 0);
        }
    }

    /// The song isn't playing.
    pub(crate) fn rest_all(&mut self) {
        for stem in 0..self.keys.len() {
            self.rest(stem, 0);
        }
    }

    /// The song's notes in samples `[from, from + frames)` on `stem`, the first at frame `at` of the block. After a
    /// jump (a seek, the cycle's end) what sounded is let go of there. `heard`: the playhead there, which `from` is
    /// ahead of by the instrument's latency: after a jump the notes between come at once, late rather than never.
    // shortcut: a jump into the middle of a note doesn't start it (a DAW's "chase"); add it if anyone misses it
    pub(crate) fn play(&mut self, stem: usize, notes: &[NoteEvent], heard: u64, from: u64, frames: usize, at: usize) {
        let to = from + frames as u64;
        let mut first = from;
        if self.keys[stem].next != Some(from) {
            self.rest(stem, at);
            first = heard.min(from);
        }
        self.keys[stem].next = Some(to);
        let start = notes.partition_point(|e| e.at < first);
        for e in notes[start..].iter().take_while(|e| e.at < to) {
            let (frame, bit) = (at + e.at.saturating_sub(from) as usize, 1u128 << e.key);
            let keys = &self.keys[stem];
            if e.velocity > 0 {
                if e.end > from && self.put(stem, frame, e.key, e.velocity) {
                    let keys = &mut self.keys[stem];
                    let end = &mut keys.ends[usize::from(e.key)];
                    *end = if keys.song & bit == 0 { e.end } else { e.end.max(*end) };
                    keys.song |= bit;
                }
            } else if keys.song & bit != 0 && e.at >= keys.ends[usize::from(e.key)] {
                // the key's last note ends (another on the same key may have ended inside it)
                self.keys[stem].song &= !bit;
                if self.keys[stem].live & bit == 0 {
                    self.put(stem, frame, e.key, 0);
                }
            }
        }
    }
}

/// The keys whose bits are set.
fn bits(mut set: u128) -> impl Iterator<Item = u8> {
    std::iter::from_fn(move || {
        let key = set.trailing_zeros() as u8;
        set &= set.wrapping_sub(1);
        (key < 128).then_some(key)
    })
}

#[cfg(test)]
mod tests;

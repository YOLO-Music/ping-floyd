//! The jam room's timeline as plain data (no GPUI): the song read for drawing, the view's geometry (zoom, scroll,
//! follow), what the pointer is over, the gestures and the ops they send, the transport and the cycle. The view in
//! `mod.rs` only draws this and forwards events, so everything here is unit-tested.

mod drag;
mod ops;
pub use drag::{Drag, Hit, Part, drag_at, hit, marquee, onto, ops_of, preview, row_at};
pub use ops::{
    delete_ops, dellane_op, fade_ops, gain_ops, join_ops, lane_mine, lane_op, move_ops, mute_op, nudge_ops, pan_op,
    pan_text, pasted, picked, split_ops, track_raw, trim_ops, volume_db, volume_op,
};

use super::groups::{HEAD_H, TrackGroup, groups_of};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;
#[cfg(test)]
use {pf_core::jam::edit::Edge, serde_json::json};

use pf_core::jam::pass::source_at;
pub use pf_core::jam::rules::RATE;
use pf_core::jam::vm::TrackSize;
use serde_json::Value;

/// Pixels a second: today's 4…400 widened to Logic's range (a whole song in view, down to single cycles).
pub const PPS_MIN: f64 = 1.0;
pub const PPS_MAX: f64 = 4000.0;
/// The ruler: the cycle strip on top (Logic's), the punch strip under it, then the bar numbers and times.
pub const CYCLE_H: f32 = 14.;
pub const PUNCH_H: f32 = 9.;
/// Under them a lane for the markers (a chip) and the note flags, so neither sits on the first track.
pub const MARK_H: f32 = 22.;
pub const RULER_H: f32 = 44. + MARK_H;
/// A region's name strip, a take folder's lane, the grab zones.
pub const NAME_H: f32 = 16.;
pub const LANE_H: f32 = 40.;
pub const EDGE: f32 = 6.;
pub const FADE_GRAB: f32 = 7.;
/// The shortest a trim leaves a region (10 ms).
const TRIM_MIN: f64 = 480.;

/// A track's row height (today's HEIGHTS).
pub fn row_h(size: TrackSize) -> f32 {
    match size {
        TrackSize::S => 56.,
        TrackSize::M => 96.,
        TrackSize::L => 150.,
        TrackSize::Xl => 215.,
    }
}

/// One size taller (`up`) or shorter, if there is one.
pub fn size_step(size: TrackSize, up: bool) -> Option<TrackSize> {
    const ALL: [TrackSize; 4] = [TrackSize::S, TrackSize::M, TrackSize::L, TrackSize::Xl];
    let i = ALL.iter().position(|s| *s == size)?;
    if up {
        ALL.get(i + 1)
    } else {
        i.checked_sub(1).and_then(|i| ALL.get(i))
    }
    .copied()
}

fn f(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// A stretch of a region that plays one file: clip-relative `[from, to)`, its blob, file sample = clip sample + `off`.
#[derive(Debug, Clone, PartialEq)]
pub struct Seg {
    pub from: f64,
    pub to: f64,
    pub blob: String,
    pub off: f64,
}

/// A take folder's pass, as a lane draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct Lane {
    pub start: f64,
    pub length: f64,
    pub blob: String,
    pub at: f64,
    pub by: String,
    /// The dry take it was recorded with, or played (a rebounce's).
    pub dry: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub id: Value,
    pub key: String,
    pub start: f64,
    pub length: f64,
    pub gain: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    pub by: String,
    pub lanes: Vec<Lane>,
    /// The lane playing whole (no comp).
    pub lane: Option<usize>,
    /// Comp pieces: (clip-relative from, lane).
    pub comp: Vec<(f64, usize)>,
    pub midi: bool,
    pub segs: Vec<Seg>,
    pub raw: Value,
}

impl Clip {
    pub fn end(&self) -> f64 {
        self.start + self.length
    }

    /// Lane `k`'s label; a rebounce names the take whose dry copy it played (an older lane with the same dry take).
    pub fn lane_label(&self, k: usize) -> String {
        let l = &self.lanes[k];
        let src = (l.dry.as_ref()).and_then(|d| self.lanes[..k].iter().position(|o| o.dry.as_ref() == Some(d)));
        match src {
            Some(m) => format!("Take {} · {} · rebounce of Take {}", k + 1, l.by, m + 1),
            None => format!("Take {} · {}", k + 1, l.by),
        }
    }

    /// The gain in dB (0 at unity).
    pub fn db(&self) -> f64 {
        20.0 * self.gain.max(1e-6).log10()
    }

    /// Which lane plays at clip sample `u`.
    pub fn lane_at(&self, u: f64) -> Option<usize> {
        if self.comp.is_empty() {
            return self.lane.or(Some(0)).filter(|_| !self.lanes.is_empty());
        }
        self.comp.iter().rev().find(|(from, _)| *from <= u).map(|(_, k)| *k)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: Value,
    pub name: String,
    pub by: String,
    pub color: Option<usize>,
    pub mute: bool,
    /// The song's volume for the track (1 at 0 dB; the room's 0…2).
    pub gain: f64,
    /// Left −1 … right 1 (0 centre), for everyone: the same balance law as the mixer's.
    pub pan: f64,
    /// Stereo (the room's default) or mono, for everyone.
    pub stereo: bool,
    pub instrument: bool,
    pub clips: Vec<Clip>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Song {
    pub id: String,
    pub name: String,
    pub bpm: f64,
    pub beats: f64,
    /// The song's lyrics / chords text (`edit`'s `text`).
    pub text: String,
    pub tracks: Vec<Track>,
    /// Track groups (#672), each one's tracks together in `tracks`.
    pub groups: Vec<TrackGroup>,
    pub notes: Vec<Note>,
    pub marks: Vec<Marker>,
}

/// A note on the timeline (#1168): a flag at `at`, a shaded range when `len` is more.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub id: Value,
    pub by: String,
    /// Song samples (a note on a region counts from its start in the JSON; this is already added up).
    pub at: f64,
    pub len: f64,
    pub text: String,
    pub color: Option<usize>,
    pub edited: bool,
    /// Who marked it done.
    pub done: Option<String>,
    pub replies: Vec<(String, String)>,
    /// Written by us (the song's `mine`).
    pub mine: bool,
    /// The track it was put on, and the region it travels with; `off` is its `at` as stored (from that region's start).
    pub track: Option<Value>,
    pub clip: Option<Value>,
    pub off: f64,
}

/// A marker: a named flag on a whole beat.
#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub id: Value,
    pub at: u32,
    pub name: String,
}

/// `v[k]` as an array, or none.
fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn clip_of(c: &Value) -> Clip {
    let lanes: Vec<Lane> = arr(c, "lanes")
        .iter()
        .map(|l| Lane {
            start: f(l, "start"),
            length: f(l, "length"),
            blob: l
                .get("blob")
                .and_then(Value::as_str)
                .map_or_else(|| s(c, "blob"), str::to_owned),
            at: f(l, "in"),
            by: l
                .get("by")
                .and_then(Value::as_str)
                .map_or_else(|| s(c, "by"), str::to_owned),
            // a lane without a file of its own is the clip's
            dry: (if l.get("blob").is_some() { l } else { c })
                .pointer("/dry/key")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
        .collect();
    let comp: Vec<(f64, usize)> = arr(c, "comp")
        .iter()
        .filter_map(|p| Some((f(p, "from"), usize::try_from(p.get("lane")?.as_u64()?).ok()?)))
        .collect();
    let length = f(c, "length");
    // the file under each stretch: one per comp piece, else the whole region
    let mut cuts: Vec<f64> = comp.iter().map(|p| p.0).filter(|x| *x > 0.0 && *x < length).collect();
    cuts.insert(0, 0.0);
    let segs = cuts
        .iter()
        .enumerate()
        .map(|(i, from)| {
            let src = source_at(c, *from);
            Seg {
                from: *from,
                to: cuts.get(i + 1).copied().unwrap_or(length),
                blob: src.blob.as_str().unwrap_or_default().to_owned(),
                off: src.off,
            }
        })
        .collect();
    Clip {
        id: c.get("id").cloned().unwrap_or(Value::Null),
        key: c.get("id").map_or_else(String::new, Value::to_string),
        start: f(c, "start"),
        length,
        gain: c.get("gain").and_then(Value::as_f64).unwrap_or(1.0),
        fade_in: f(c, "fadeIn"),
        fade_out: f(c, "fadeOut"),
        by: s(c, "by"),
        lane: c
            .get("lane")
            .and_then(Value::as_u64)
            .and_then(|k| usize::try_from(k).ok()),
        lanes,
        comp,
        midi: c.get("notes").is_some_and(|n| !n.is_null()),
        segs,
        raw: c.clone(),
    }
}

/// Where the clip with this id starts, for a note that counts from it.
fn tracks_clip_start(tracks: &[Track], id: &Value) -> f64 {
    tracks
        .iter()
        .flat_map(|t| t.clips.iter())
        .find(|c| &c.id == id)
        .map_or(0.0, |c| c.start)
}

impl Song {
    pub fn from_json(v: &Value) -> Self {
        let tracks: Vec<Track> = arr(v, "tracks")
            .iter()
            .map(|t| Track {
                id: t.get("id").cloned().unwrap_or(Value::Null),
                name: s(t, "name"),
                by: s(t, "by"),
                color: t
                    .get("color")
                    .and_then(Value::as_u64)
                    .and_then(|c| usize::try_from(c).ok()),
                mute: t.get("mute").and_then(Value::as_bool).unwrap_or(false),
                gain: t.get("gain").and_then(Value::as_f64).unwrap_or(1.0),
                pan: t.get("pan").and_then(Value::as_f64).unwrap_or(0.0).clamp(-1.0, 1.0),
                stereo: t.get("stereo").and_then(Value::as_bool).unwrap_or(true),
                instrument: t.get("sound").is_some_and(|s| !s.is_null()),
                clips: arr(t, "clips").iter().map(clip_of).collect(),
            })
            .collect();
        let mine: Vec<&Value> = arr(v, "mine").iter().collect();
        let marks = arr(v, "markers")
            .iter()
            .map(|m| Marker {
                id: m.get("id").cloned().unwrap_or(Value::Null),
                at: f(m, "at") as u32,
                name: s(m, "name"),
            })
            .collect();
        let start_of = |clip: Option<&Value>| -> f64 {
            let Some(c) = clip else { return 0.0 };
            tracks_clip_start(&tracks, c)
        };
        let notes = arr(v, "comments")
            .iter()
            .map(|c| Note {
                id: c.get("id").cloned().unwrap_or(Value::Null),
                by: s(c, "by"),
                at: f(c, "at") + start_of(c.get("clip")),
                len: f(c, "len"),
                text: s(c, "text"),
                color: c
                    .get("color")
                    .and_then(Value::as_u64)
                    .and_then(|c| usize::try_from(c).ok()),
                edited: c.get("edited").and_then(Value::as_bool).unwrap_or(false),
                done: c.get("done").map(|d| s(d, "by")),
                replies: arr(c, "replies").iter().map(|r| (s(r, "by"), s(r, "text"))).collect(),
                mine: c.get("id").is_some_and(|i| mine.contains(&i)),
                track: c.get("track").cloned(),
                clip: c.get("clip").cloned(),
                off: f(c, "at"),
            })
            .collect();
        Self {
            id: v
                .get("id")
                .map_or_else(String::new, |i| i.as_str().map_or_else(|| i.to_string(), str::to_owned)),
            name: s(v, "name"),
            bpm: v
                .get("bpm")
                .and_then(Value::as_f64)
                .filter(|b| *b > 0.0)
                .unwrap_or(120.0),
            beats: v
                .get("beats")
                .and_then(Value::as_f64)
                .filter(|b| *b > 0.0)
                .unwrap_or(4.0),
            text: s(v, "text"),
            tracks,
            groups: groups_of(v),
            notes,
            marks,
        }
    }

    /// The track whose lane a note's pin is in, and where: its region's (wherever that is now), else the one it was
    /// put on. None (no track, or it's gone): an ordinary note on the ruler.
    pub fn pin_of(&self, n: &Note) -> Option<(usize, f64)> {
        if let Some(id) = &n.clip
            && let Some((t, _, c)) = self.clips().find(|(.., c)| c.id == *id && !c.key.ends_with("+copy"))
        {
            return Some((t, c.start + n.off));
        }
        let id = n.track.as_ref()?;
        Some((self.tracks.iter().position(|t| t.id == *id)?, n.at))
    }

    /// A beat and a bar in samples.
    pub fn beat(&self) -> f64 {
        RATE * 60.0 / self.bpm
    }

    pub fn bar(&self) -> f64 {
        self.beat() * self.beats
    }

    /// The end of the last region.
    pub fn end(&self) -> f64 {
        self.clips().map(|(_, _, c)| c.end()).fold(0.0, f64::max)
    }

    pub fn clips(&self) -> impl Iterator<Item = (usize, usize, &Clip)> {
        self.tracks
            .iter()
            .enumerate()
            .flat_map(|(t, tr)| tr.clips.iter().enumerate().map(move |(c, cl)| (t, c, cl)))
    }

    pub fn find(&self, key: &str) -> Option<(usize, usize)> {
        self.clips().find(|(_, _, c)| c.key == key).map(|(t, c, _)| (t, c))
    }

    /// Bar.beat.division at sample `p` (1-based, divisions of a sixteenth), as Logic's LCD.
    pub fn bar_beat(&self, p: f64) -> (u32, u32, u32) {
        let beats = (p.max(0.0) / self.beat()).floor();
        let bar = (beats / self.beats).floor();
        let beat = beats - bar * self.beats;
        let div = ((p.max(0.0) / self.beat() - beats) * 4.0).floor();
        (bar as u32 + 1, beat as u32 + 1, div as u32 + 1)
    }
}

/// m:ss.mmm.
pub fn clock(p: f64) -> String {
    let ms = (p.max(0.0) / RATE * 1000.0).round() as u64;
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

/// The horizontal view: zoom and scroll, in samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geo {
    /// Pixels a second.
    pub pps: f64,
    /// The sample at the lanes' left edge.
    pub x0: f64,
    /// The lanes' width in pixels.
    pub width: f64,
}

impl Default for Geo {
    fn default() -> Self {
        Self {
            pps: 40.0,
            x0: 0.0,
            width: 800.0,
        }
    }
}

impl Geo {
    pub fn x(&self, sample: f64) -> f64 {
        (sample - self.x0) / RATE * self.pps
    }

    pub fn at(&self, x: f64) -> f64 {
        self.x0 + x / self.pps * RATE
    }

    /// Zooms by `k` keeping the time under `ax` (pixels from the lanes' left edge) where it is.
    pub fn zoom(&mut self, k: f64, ax: f64) {
        let ax = ax.clamp(0.0, self.width);
        let t = self.at(ax);
        self.pps = (self.pps * k).clamp(PPS_MIN, PPS_MAX);
        self.x0 = (t - ax / self.pps * RATE).max(0.0);
    }

    pub fn scroll(&mut self, dx: f64) {
        self.x0 = (self.x0 + dx / self.pps * RATE).max(0.0);
    }

    /// The whole span `[a, b)` in view, a little margin on the right.
    pub fn fit(&mut self, a: f64, b: f64) {
        let secs = ((b - a) / RATE).max(1.0);
        self.pps = (self.width * 0.95 / secs).clamp(PPS_MIN, PPS_MAX);
        self.x0 = a.max(0.0);
    }

    fn shown(&self, p: f64) -> bool {
        let x = self.x(p);
        (0.0..=self.width - 24.0).contains(&x)
    }

    /// While playing the view turns the page when the playhead leaves it, only if it was in view the frame before
    /// (`was`), so you can scroll or zoom elsewhere meanwhile (today's `followHead`).
    pub fn follow(&mut self, was: Option<f64>, pos: f64) {
        if was.is_none_or(|w| self.shown(w)) && !self.shown(pos) {
            self.x0 = (pos - 24.0 / self.pps * RATE).max(0.0);
        }
    }
}

/// The ruler's ticks for the view: (sample, bar number when labelled, is a bar line).
pub fn ticks(song: &Song, g: &Geo) -> Vec<(f64, Option<u32>, bool)> {
    let (beat, bar) = (song.beat(), song.bar());
    let bar_px = bar / RATE * g.pps;
    let mut every = 1u32;
    while bar_px * f64::from(every) < 48.0 && every < 4096 {
        every *= 2;
    }
    let beats = beat / RATE * g.pps >= 8.0;
    let step = if beats { beat } else { bar };
    let first = (g.x0 / step).floor().max(0.0);
    let last = (g.at(g.width) / step).ceil();
    let mut out = Vec::new();
    let mut i = first;
    while i <= last && out.len() < 4096 {
        let p = i * step;
        let n = (p / bar).round();
        let on_bar = (p - n * bar).abs() < 1.0;
        let label = (on_bar && (n as u32).is_multiple_of(every)).then_some(n as u32 + 1);
        out.push((p, label, on_bar));
        i += 1.0;
    }
    out
}

/// Where a track row starts and how tall it is: its own height plus the open take folders' lanes under it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub y: f32,
    pub h: f32,
    pub base: f32,
}

/// A track's key in a song's own heights (`Layout::tracks`).
pub fn height_key(t: &Track) -> String {
    t.id.to_string()
}

/// Today's clampHeight: a dragged height stays between S and twice XL.
pub fn clamp_h(h: f32) -> u32 {
    h.round().clamp(row_h(TrackSize::S), 2. * row_h(TrackSize::Xl)) as u32
}

/// The rows: each track's own height (`own`, dragged) else the song's size.
pub fn rows(song: &Song, size: TrackSize, own: &BTreeMap<String, u32>, open: &BTreeSet<String>) -> Vec<Row> {
    let mut y = 0.0;
    song.tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            // a group's header sits above its first track; folded, its tracks have no row of their own
            if let Some(k) = song.group_at(i) {
                if i == 0 || song.group_at(i - 1) != Some(k) {
                    y += HEAD_H;
                }
                if song.groups[k].folded {
                    return Row { y, h: 0.0, base: 0.0 };
                }
            }
            let base = own.get(&height_key(t)).map_or_else(|| row_h(size), |h| *h as f32);
            let lanes = t
                .clips
                .iter()
                .filter(|c| open.contains(&c.key) && c.lanes.len() > 1)
                .map(|c| c.lanes.len())
                .max()
                .unwrap_or(0);
            let h = base + lanes as f32 * LANE_H;
            let r = Row { y, h, base };
            y += h;
            r
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CycleMode {
    Draw,
    Move,
    Start,
    End,
}

/// Snaps `p` to the nearest beat, unless free.
pub fn snap(song: &Song, p: f64, free: bool) -> f64 {
    if free {
        p.round()
    } else {
        ((p / song.beat()).round() * song.beat()).round()
    }
}

/// The cycle as a drag leaves it: whole bars, at least one.
pub fn cycle_after(song: &Song, mode: CycleMode, from: f64, was: Option<(f64, f64)>, now: f64) -> (f64, f64) {
    brace_after(song.bar(), mode, from, was, now)
}

/// A brace as a drag leaves it, in whole units of `bar` (the cycle's a bar; the punch's a beat with Snap, else a
/// bar), at least one.
pub fn brace_after(bar: f64, mode: CycleMode, from: f64, was: Option<(f64, f64)>, now: f64) -> (f64, f64) {
    let on = |p: f64| ((p / bar).round() * bar).max(0.0);
    match (mode, was) {
        (CycleMode::Draw, _) | (_, None) => {
            let (a, b) = (from.min(now), from.max(now));
            let a = ((a / bar).floor() * bar).max(0.0);
            (a, ((b / bar).ceil() * bar).max(a + bar))
        }
        (CycleMode::Move, Some((a, b))) => {
            let d = (on(a + now - from) - a).max(-a);
            (a + d, b + d)
        }
        (CycleMode::Start, Some((_, b))) => (on(now).min(b - bar), b),
        (CycleMode::End, Some((a, _))) => (a, on(now).max(a + bar)),
    }
}

/// The transport: play state and where it started. While the engine plays the song its playhead is the engine's
/// (`play::Player`); this clock stands in when no device is open.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Transport {
    pub pos: f64,
    pub since: Option<Instant>,
}

impl Transport {
    pub fn playing(&self) -> bool {
        self.since.is_some()
    }

    /// Where the playhead is at `now`, the cycle looping it once it reaches the cycle's end from before it.
    pub fn at(&self, now: Instant, cycle: Option<(f64, f64)>) -> f64 {
        let Some(t0) = self.since else { return self.pos };
        let p = self.pos + now.saturating_duration_since(t0).as_secs_f64() * RATE;
        match cycle {
            Some((a, b)) if b > a && self.pos < b && p >= b => a + (p - b) % (b - a),
            _ => p,
        }
    }

    /// Play from where it is: past the song's end it starts at the top (today's).
    pub fn play(&mut self, now: Instant, end: f64) {
        self.play_cycled(now, end, None);
    }

    /// [`Self::play`] with the cycle (if on): from the song's end it starts at the cycle's start.
    pub fn play_cycled(&mut self, now: Instant, end: f64, cycle: Option<(f64, f64)>) {
        self.pos = restart(self.pos, end, cycle);
        self.since = Some(now);
    }

    pub fn stop(&mut self, now: Instant, cycle: Option<(f64, f64)>) {
        self.pos = self.at(now, cycle);
        self.since = None;
    }

    pub fn seek(&mut self, to: f64, now: Instant) {
        self.pos = to.max(0.0);
        if self.since.is_some() {
            self.since = Some(now);
        }
    }
}

/// Where Play starts from `pos`: there, unless it is at or past the song's end (a take past it, deleted, leaves the
/// playhead there, and the transport would stop at once), then the cycle's start if one is on, else the top.
pub fn restart(pos: f64, end: f64, cycle: Option<(f64, f64)>) -> f64 {
    if end > 0.0 && pos >= end {
        cycle.map(|(a, _)| a).filter(|a| *a < end).unwrap_or(0.0) // a cycle past the end would stop at once too
    } else {
        pos
    }
}

/// Peak files hold 8-bit (min, max) pairs, one per this many samples of the file.
pub const PEAK_BLOCK: f64 = 256.0;

/// The min and max of the peaks over file samples `[a, b)`.
pub fn peak_span(peaks: &[i8], a: f64, b: f64) -> Option<(i8, i8)> {
    let n = peaks.len() / 2;
    let i0 = (a / PEAK_BLOCK).floor().max(0.0) as usize;
    let i1 = ((b / PEAK_BLOCK).ceil().max(0.0) as usize).max(i0 + 1).min(n);
    if i0 >= n {
        return None;
    }
    let (mut lo, mut hi) = (i8::MAX, i8::MIN);
    for i in i0..i1 {
        lo = lo.min(peaks[2 * i]);
        hi = hi.max(peaks[2 * i + 1]);
    }
    Some((lo, hi))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::float_cmp)]
mod tests {
    use super::*;

    fn song() -> Song {
        // 120 BPM in 4: a beat is 24,000 samples, a bar 96,000
        Song::from_json(&json!({
            "id": "s1", "name": "Riff", "bpm": 120, "beats": 4,
            "tracks": [
                { "id": 1, "name": "Gtr", "by": "Ann", "clips": [
                    { "id": 10, "start": 96000, "in": 0, "length": 96000, "end": 480_000, "blob": "a", "by": "Ann" },
                    { "id": 11, "start": 192_000, "in": 96000, "length": 96000, "end": 480_000, "blob": "a", "by": "Ann" }
                ]},
                { "id": 2, "name": "Vox", "by": "Sam", "clips": [
                    { "id": 20, "start": 0, "in": 0, "length": 192_000, "blob": "b", "by": "Sam", "lane": 0,
                      "lanes": [
                        { "blob": "b", "start": 0, "in": 0, "length": 192_000 },
                        { "blob": "b", "start": 0, "in": 192_000, "length": 192_000 }
                      ]}
                ]}
            ]
        }))
    }

    fn sel(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|k| (*k).to_owned()).collect()
    }

    #[test]
    fn a_rebounce_lane_names_the_take_whose_dry_copy_it_played() {
        let s = Song::from_json(&json!({
            "id": "s1", "name": "Riff", "bpm": 120, "beats": 4,
            "tracks": [{ "id": 1, "name": "Gtr", "by": "Ann", "clips": [
                { "id": 10, "start": 0, "in": 0, "length": 9, "blob": "w", "by": "Ann", "dry": { "key": "t1" }, "lanes": [
                    { "start": 0, "in": 0, "length": 9 },
                    { "blob": "x", "start": 0, "in": 0, "length": 9, "by": "Bob" },
                    { "blob": "r", "start": 0, "in": 0, "length": 9, "by": "Ann", "dry": { "key": "t1" } }
                ]}
            ]}]
        }));
        let c = &s.tracks[0].clips[0];
        assert_eq!(c.lane_label(0), "Take 1 · Ann");
        assert_eq!(c.lane_label(1), "Take 2 · Bob");
        assert_eq!(c.lane_label(2), "Take 3 · Ann · rebounce of Take 1");
    }

    #[test]
    fn notes_and_markers_are_read_with_a_region_notes_place_added_up() {
        let s = Song::from_json(&json!({
            "id": "s1", "name": "Riff", "bpm": 120, "beats": 4, "mine": [7],
            "tracks": [{ "id": 1, "name": "Gtr", "by": "Ann", "clips": [
                { "id": 10, "start": 96000, "in": 0, "length": 96000, "blob": "a", "by": "Ann" }
            ]}],
            "markers": [{ "id": 3, "at": 8, "name": "Chorus" }],
            "comments": [
                { "id": 7, "by": "Ann", "ts": 1, "at": 1000, "clip": 10, "text": "hi @bob", "len": 500,
                  "replies": [{ "by": "Bob", "ts": 2, "text": "ok" }] },
                { "id": 8, "by": "Bob", "ts": 2, "at": 0, "text": "x", "done": { "by": "Ann", "ts": 3 } }
            ]
        }));
        assert_eq!(
            s.marks,
            vec![Marker {
                id: json!(3),
                at: 8,
                name: "Chorus".into()
            }]
        );
        assert_eq!(s.notes[0].at, 97000.0); // from its region's start
        assert!(s.notes[0].mine && !s.notes[1].mine);
        assert_eq!(s.notes[0].replies, vec![("Bob".to_owned(), "ok".to_owned())]);
        assert_eq!(s.notes[1].done.as_deref(), Some("Ann"));
    }

    #[test]
    fn reads_the_song_and_its_grid() {
        let s = song();
        assert_eq!((s.beat(), s.bar(), s.end()), (24000.0, 96000.0, 288_000.0));
        assert_eq!(s.bar_beat(0.0), (1, 1, 1));
        assert_eq!(s.bar_beat(96000.0 + 24000.0 + 6000.0), (2, 2, 2));
        assert_eq!(s.find("11"), Some((0, 1)));
        assert_eq!(s.tracks[1].clips[0].lanes.len(), 2);
        assert_eq!(clock(48000.0 * 61.5), "1:01.500");
        // a plain region: file sample = clip sample + its `in`
        assert_eq!(s.tracks[0].clips[1].segs[0].off, 96000.0);
    }

    #[test]
    fn zoom_keeps_the_time_under_the_pointer() {
        let mut g = Geo {
            pps: 40.0,
            x0: 48000.0,
            width: 1000.0,
        };
        let under = g.at(300.0);
        g.zoom(2.5, 300.0);
        assert!((g.at(300.0) - under).abs() < 1e-6);
        assert_eq!(g.pps, 100.0);
        g.zoom(1e9, 0.0);
        assert_eq!(g.pps, PPS_MAX);
        g.fit(0.0, 48000.0 * 95.0);
        assert!((g.pps - 10.0).abs() < 1e-9);
    }

    #[test]
    fn follows_the_playhead_unless_scrolled_away() {
        let mut g = Geo {
            pps: 100.0,
            x0: 0.0,
            width: 500.0,
        };
        // in view the frame before, out now: the page turns
        g.follow(Some(48000.0 * 4.0), 48000.0 * 5.0);
        assert!(g.x0 > 0.0 && g.shown(48000.0 * 5.0));
        // scrolled far away: it stays
        g.x0 = 48000.0 * 100.0;
        let x0 = g.x0;
        g.follow(Some(48000.0 * 6.0), 48000.0 * 7.0);
        assert_eq!(g.x0, x0);
    }

    #[test]
    fn hits_regions_edges_fades_and_lanes() {
        let s = song();
        let g = Geo {
            pps: 100.0,
            x0: 0.0,
            width: 2000.0,
        };
        let open = sel(&["20"]);
        let r = rows(&s, TrackSize::M, &BTreeMap::new(), &open);
        assert_eq!(r[1].h, 96.0 + 2.0 * LANE_H);
        // a track's own height beats the song's size, and is kept between S and twice XL
        let own = BTreeMap::from([(height_key(&s.tracks[0]), 150)]);
        let o = rows(&s, TrackSize::M, &own, &open);
        assert_eq!((o[0].h, o[1].y), (150.0, 150.0));
        assert_eq!((clamp_h(10.), clamp_h(9999.), clamp_h(120.4)), (56, 430, 120));
        let y = RULER_H + 50.0;
        assert_eq!(hit(&s, &g, &r, &open, 5.0, 2.0, 0.0), Hit::Cycle(2400.0));
        assert_eq!(hit(&s, &g, &r, &open, 5.0, 18.0, 0.0), Hit::Punch(2400.0));
        assert!(matches!(hit(&s, &g, &r, &open, 5.0, 30.0, 0.0), Hit::Ruler(_)));
        let region = |c, part| Hit::Region { t: 0, c, part };
        assert_eq!(hit(&s, &g, &r, &open, 250.0, y, 0.0), region(0, Part::Body));
        assert_eq!(hit(&s, &g, &r, &open, 201.0, y, 0.0), region(0, Part::TrimStart));
        assert_eq!(
            hit(&s, &g, &r, &open, 205.0, RULER_H + 4.0, 0.0),
            region(0, Part::FadeIn)
        );
        assert_eq!(hit(&s, &g, &r, &open, 900.0, y, 0.0), Hit::Empty { t: 0 });
        let lane0 = RULER_H + r[1].y + 96.0 + 5.0;
        assert_eq!(
            hit(&s, &g, &r, &open, 100.0, lane0, 0.0),
            Hit::Lane {
                t: 1,
                c: 0,
                k: 1,
                head: false
            }
        );
        assert_eq!(hit(&s, &g, &r, &open, 100.0, 2000.0, 0.0), Hit::Below);
        assert_eq!(
            hit(&s, &g, &r, &open, 5.0, RULER_H + r[1].y + 4.0, 0.0),
            Hit::Region {
                t: 1,
                c: 0,
                part: Part::Fold
            }
        );
    }

    #[test]
    fn a_move_snaps_its_delta_to_beats_and_never_before_the_song() {
        let s = song();
        let d = Drag::Move {
            picks: vec![(0, 0, 96000.0), (0, 1, 192_000.0)],
            from: 0.0,
            by: 26000.0,
            t0: 0,
            dt: 0,
            grab: 0,
            copy: false,
        };
        let ops = ops_of(&s, &d, false).unwrap();
        assert_eq!(
            ops[0],
            json!({"do": "clip", "track": 1, "clip": 10, "start": 120_000.0})
        );
        assert_eq!(ops[1]["start"], json!(216_000.0));
        assert_eq!(ops_of(&s, &d, true).unwrap()[0]["start"], json!(122_000.0));
        let back = Drag::Move {
            picks: vec![(0, 0, 96000.0)],
            from: 0.0,
            by: -1e9,
            t0: 0,
            dt: 0,
            grab: 0,
            copy: false,
        };
        assert_eq!(ops_of(&s, &back, false).unwrap()[0]["start"], json!(0.0));
    }

    #[test]
    fn the_menu_moves_or_copies_onto_every_other_track_of_the_kind() {
        let mut s = song();
        let sel = BTreeSet::from([s.tracks[0].clips[0].key.clone()]);
        let names = |copy| onto(&s, &sel, copy).into_iter().map(|(_, o)| o).collect::<Vec<_>>();
        assert_eq!(
            names(false),
            [vec![
                json!({"do": "clip", "track": 1, "clip": 10, "start": 96000.0, "to": 2})
            ]]
        );
        assert_eq!(names(true)[0][0]["do"], "copy");
        s.tracks[1].instrument = true;
        assert_eq!(onto(&s, &sel, false).len(), 0);
    }

    #[test]
    fn a_move_down_a_track_names_the_track_and_keeps_audio_on_audio() {
        let s = song();
        let d = Drag::Move {
            picks: vec![(0, 0, 96000.0)],
            from: 0.0,
            by: 0.0,
            t0: 0,
            dt: 1,
            grab: 0,
            copy: false,
        };
        assert_eq!(
            ops_of(&s, &d, false).unwrap(),
            vec![json!({"do": "clip", "track": 1, "clip": 10, "start": 96000.0, "to": 2})]
        );
        let p = preview(&s, &d, false).unwrap();
        assert_eq!(
            (p.tracks[0].clips.len(), p.tracks[1].clips.len()),
            (1, 2),
            "it shows on the row it goes to"
        );
        let off = Drag::Move {
            picks: vec![(0, 0, 96000.0)],
            from: 0.0,
            by: 0.0,
            t0: 0,
            dt: 5,
            grab: 0,
            copy: false,
        };
        assert_eq!(ops_of(&s, &off, false), Err("There is no track there.".to_owned()));
        let mut kinds = s.clone();
        kinds.tracks[1].instrument = true;
        assert!(ops_of(&kinds, &d, false).unwrap_err().contains("instrument"));
        let rows = rows(&s, TrackSize::M, &BTreeMap::new(), &BTreeSet::new());
        assert_eq!(
            (row_at(&rows, 10.0), row_at(&rows, rows[1].y + 5.0), row_at(&rows, 1e6)),
            (0, 1, 1)
        );
    }

    #[test]
    fn trims_fades_and_swipes_make_todays_ops() {
        let s = song();
        let t = Drag::Trim {
            t: 0,
            c: 0,
            edge: Edge::End,
            to: 96000.0 + 70000.0,
        };
        assert_eq!(
            ops_of(&s, &t, false).unwrap(),
            vec![json!({"do": "clip", "track": 1, "clip": 10, "start": 96000.0, "in": 0.0, "length": 72000.0})]
        );
        let f = Drag::Fade {
            t: 0,
            c: 0,
            out: false,
            to: 96000.0 + 23000.0,
        };
        assert_eq!(ops_of(&s, &f, false).unwrap()[0]["fadeIn"], json!(24000.0));
        let w = Drag::Swipe {
            t: 1,
            c: 0,
            k: 1,
            x0: 24000.0,
            x1: 47000.0,
        };
        let comp = &ops_of(&s, &w, false).unwrap()[0]["comp"];
        assert_eq!(comp.as_array().unwrap().len(), 3);
        assert_eq!(comp[1]["lane"], json!(1));
        assert_eq!(comp[1]["from"].as_f64(), Some(24000.0));
        assert_eq!(comp[2]["from"].as_f64(), Some(48000.0));
        assert_eq!(lane_op(&s, 1, 0, 1).unwrap()["lane"], json!(1));
        assert_eq!(lane_op(&s, 1, 0, 0), None, "already playing whole");
    }

    #[test]
    fn a_drag_is_drawn_where_it_will_land() {
        let s = song();
        let t = Drag::Trim {
            t: 0,
            c: 0,
            edge: Edge::Start,
            to: 120_000.0,
        };
        let p = preview(&s, &t, false).unwrap();
        let c = &p.tracks[0].clips[0];
        assert_eq!((c.start, c.length, c.segs[0].off), (120_000.0, 72000.0, 24000.0));
        let m = Drag::Move {
            picks: vec![(0, 1, 192_000.0)],
            from: 0.0,
            by: 1000.0,
            t0: 0,
            dt: 0,
            grab: 0,
            copy: false,
        };
        assert_eq!(preview(&s, &m, false), None, "under half a beat: stays");
    }

    #[test]
    fn keys_split_join_nudge_gain_and_fade_the_selection() {
        let s = song();
        let one = sel(&["10"]);
        assert_eq!(
            split_ops(&s, &one, 120_000.4)[0],
            json!({"do": "split", "track": 1, "clip": 10, "at": 120_000.0})
        );
        assert!(split_ops(&s, &one, 10.0).is_empty(), "the playhead isn't in it");
        assert_eq!(join_ops(&s, &one)[0]["with"], json!(11));
        assert_eq!(join_ops(&s, &sel(&["11"])), Vec::<Value>::new());
        assert_eq!(nudge_ops(&s, &one, -24000.0)[0]["start"], json!(72000.0));
        assert_eq!(nudge_ops(&s, &one, -1e9)[0]["start"], json!(0.0));
        let g = gain_ops(&s, &one, Some(-6.0))[0]["gain"].as_f64().unwrap();
        assert!((20.0 * g.log10() + 6.0).abs() < 1e-4);
        assert_eq!(
            gain_ops(&s, &one, Some(40.0))[0]["gain"],
            json!(4.0),
            "the room's +12 dB"
        );
        assert!(gain_ops(&s, &one, None).is_empty(), "already at 0 dB");
        assert_eq!(fade_ops(&s, &one, true, 4800.0)[0]["fadeOut"], json!(4800.0));
        // today's "Trim … to the playhead" and "Move to the playhead"
        let end = &trim_ops(&s, &one, Edge::End, 120_000.0)[0];
        assert_eq!((&end["start"], &end["length"]), (&json!(96000.0), &json!(24000.0)));
        assert!(trim_ops(&s, &one, Edge::Start, 96000.0).is_empty(), "nothing to cut");
        assert_eq!(move_ops(&s, &one, 0.0)[0]["start"], json!(0.0));
        assert_eq!(delete_ops(&s, &sel(&["10", "20"])).len(), 2);
        assert_eq!(mute_op(&s.tracks[0]), json!({"do": "track", "track": 1, "mute": true}));
    }

    #[test]
    fn the_cycle_is_whole_bars() {
        let s = song();
        assert_eq!(
            cycle_after(&s, CycleMode::Draw, 100_000.0, None, 150_000.0),
            (96000.0, 192_000.0)
        );
        let was = Some((96000.0, 192_000.0));
        assert_eq!(
            cycle_after(&s, CycleMode::Move, 100_000.0, was, 200_000.0),
            (192_000.0, 288_000.0)
        );
        assert_eq!(
            cycle_after(&s, CycleMode::End, 0.0, was, 100_000.0),
            (96000.0, 192_000.0)
        );
        assert_eq!(cycle_after(&s, CycleMode::Start, 0.0, was, 0.0), (0.0, 192_000.0));
        assert_eq!(cycle_after(&s, CycleMode::Move, 0.0, was, -1e9), (0.0, 96000.0));
        // the punch brace in beats (Snap): drawn across beats 2–3 of bar 2
        assert_eq!(
            brace_after(s.beat(), CycleMode::Draw, 100_000.0, None, 130_000.0),
            (96000.0, 144_000.0)
        );
    }

    #[test]
    fn a_marquee_picks_what_it_touches_and_a_paste_keeps_the_gaps() {
        let s = song();
        let r = rows(&s, TrackSize::M, &BTreeMap::new(), &BTreeSet::new());
        // bar 2 to bar 2.5 over the first track only: clip 10
        assert_eq!(marquee(&s, &r, (100_000.0, 140_000.0), (10.0, 50.0)), sel(&["10"]));
        // both tracks, bar 1 to bar 3: everything
        assert_eq!(
            marquee(&s, &r, (200_000.0, 0.0), (150.0, 5.0)),
            sel(&["10", "11", "20"])
        );
        assert!(marquee(&s, &r, (300_000.0, 400_000.0), (0.0, 200.0)).is_empty());
        let c = |id: u32, start: u32| (json!(1), json!({ "id": id, "start": start }));
        let p = pasted(&[c(10, 96000), c(11, 192_000)], 480_000.4);
        assert_eq!((p[0].2, p[1].2), (480_000.0, 576_000.0));
        let t = &s.tracks[0];
        assert_eq!(volume_op(t, 0.0)["gain"], json!(1.0));
        assert_eq!(volume_op(t, -60.0)["gain"], json!(0.0));
        assert_eq!(volume_op(t, 12.0)["gain"], json!(2.0), "the room's most");
        assert_eq!(pan_op(t, -0.333)["pan"], json!(-0.33));
        assert_eq!(pan_op(t, 3.0)["pan"], json!(1.0), "the room's most");
        assert_eq!(
            (pan_text(0.0), pan_text(-0.3), pan_text(0.25)),
            ("C".into(), "L30".into(), "R25".into())
        );
        assert!((volume_db(t) - 0.0).abs() < 1e-9);
    }

    #[test]
    fn the_transport_loops_the_cycle_and_restarts_past_the_end() {
        let t0 = Instant::now();
        let mut tr = Transport {
            pos: 90000.0,
            since: None,
        };
        tr.play(t0, 288_000.0);
        let later = t0 + std::time::Duration::from_secs(1);
        assert_eq!(tr.at(later, None), 138_000.0);
        assert_eq!(tr.at(later, Some((0.0, 96000.0))), 42000.0);
        tr.stop(later, None);
        assert!(!tr.playing());
        assert_eq!(tr.pos, 138_000.0);
        let mut end = Transport {
            pos: 300_000.0,
            since: None,
        };
        end.play(t0, 288_000.0);
        assert_eq!(end.pos, 0.0);
    }

    #[test]
    fn play_at_the_songs_end_starts_at_the_top_or_the_cycles_start() {
        let end = 288_000.0;
        let cycle = Some((96_000.0, 192_000.0));
        // inside the song: where it is; at or past the end: the top, or the cycle's start with one on
        assert_eq!(restart(100_000.0, end, None), 100_000.0);
        assert_eq!(restart(100_000.0, end, cycle), 100_000.0);
        for pos in [end, end + 1.0, 1e9] {
            assert_eq!(restart(pos, end, None), 0.0);
            assert_eq!(restart(pos, end, cycle), 96_000.0);
        }
        // an empty song has no end to be at
        assert_eq!(restart(5.0, 0.0, None), 5.0);
        // a cycle starting past the song's end would stop at once: the top
        assert_eq!(restart(end, end, Some((400_000.0, 500_000.0))), 0.0);
        let mut tr = Transport { pos: end, since: None };
        tr.play_cycled(Instant::now(), end, cycle);
        assert!(tr.playing() && tr.pos == 96_000.0);
    }

    #[test]
    fn peaks_and_ticks() {
        let p: Vec<i8> = vec![-10, 10, -50, 20, -5, 90];
        assert_eq!(peak_span(&p, 0.0, 256.0), Some((-10, 10)));
        assert_eq!(peak_span(&p, 0.0, 768.0), Some((-50, 90)));
        assert_eq!(peak_span(&p, 2000.0, 3000.0), None);
        let s = song();
        let g = Geo {
            pps: 100.0,
            x0: 0.0,
            width: 400.0,
        };
        let t = ticks(&s, &g);
        assert_eq!(t[0], (0.0, Some(1), true));
        assert_eq!(t[1], (24000.0, None, false));
        assert_eq!(size_step(TrackSize::M, true), Some(TrackSize::L));
        assert_eq!(size_step(TrackSize::S, false), None);
    }

    #[test]
    fn a_lane_is_deletable_by_its_recorder() {
        let song = json!({ "id": "s", "name": "x", "bpm": 120, "beats": 4, "mine": ["b2", 7], "tracks": [{ "id": 1, "clips": [{
            "id": 5, "blob": "b0", "length": 10, "lanes": [{ "blob": "b1", "by": "ann" }, { "blob": "b2", "by": "me" }],
        }, {
            "id": 7, "blob": "b3", "length": 10, "lanes": [{ "blob": "b4" }, { "blob": "b5" }],
        }] }] });
        let s = Song::from_json(&song);
        let cs = &s.tracks[0].clips;
        assert!(!lane_mine(&song, &cs[0], 0, false) && lane_mine(&song, &cs[0], 1, false));
        assert!(lane_mine(&song, &cs[0], 0, true), "an admin deletes any lane");
        assert!(
            lane_mine(&song, &cs[1], 0, false),
            "a lane without a maker is the clip's"
        );
        assert_eq!(
            dellane_op(&s.tracks[0], &cs[0], 1),
            json!({"do": "dellane", "track": 1, "clip": 5, "lane": 1})
        );
    }
}

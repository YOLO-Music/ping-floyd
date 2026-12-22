//! The jam room's timeline as plain data (no GPUI): the song read for drawing, the view's geometry (zoom, scroll,
//! follow), what the pointer is over, the gestures and the ops they send, the transport and the cycle. The view in
//! `mod.rs` only draws this and forwards events, so everything here is unit-tested.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use pf_core::jam::edit::{Edge, trimmed};
use pf_core::jam::pass::{TooManyPieces, source_at, swipe_comp};
use pf_core::jam::rules::GAIN_MAX;
pub use pf_core::jam::rules::RATE;
use pf_core::jam::vm::TrackSize;
use serde_json::{Map, Value, json};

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
        .map(|t| {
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

/// Which part of a region the pointer is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Body,
    TrimStart,
    TrimEnd,
    FadeIn,
    FadeOut,
    /// The ▸ on the name strip: opens or closes its take folder.
    Fold,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    /// The cycle strip at a sample.
    Cycle(f64),
    /// The punch strip under it (a ruler while Punch is off).
    Punch(f64),
    /// The ruler under it: seeks.
    Ruler(f64),
    Region {
        t: usize,
        c: usize,
        part: Part,
    },
    /// A take folder's lane `k` (newest on top) under region `c`; `head`: its header (picks the whole take).
    Lane {
        t: usize,
        c: usize,
        k: usize,
        head: bool,
    },
    /// A track's lane where no region is.
    Empty {
        t: usize,
    },
    /// Under the last track.
    Below,
}

/// What is at `(x, y)`: `x` from the lanes' left edge, `y` from the ruler's top; `y0` the vertical scroll.
pub fn hit(song: &Song, g: &Geo, rows: &[Row], open: &BTreeSet<String>, x: f64, y: f32, y0: f32) -> Hit {
    let at = g.at(x);
    if y < CYCLE_H {
        return Hit::Cycle(at);
    }
    if y < CYCLE_H + PUNCH_H {
        return Hit::Punch(at);
    }
    if y < RULER_H {
        return Hit::Ruler(at);
    }
    let y = y - RULER_H + y0;
    let Some(t) = rows.iter().position(|r| y >= r.y && y < r.y + r.h) else {
        return Hit::Below;
    };
    let r = rows[t];
    let (ry, track) = (y - r.y, &song.tracks[t]);
    for (c, clip) in track.clips.iter().enumerate().rev() {
        let (x0, x1) = (g.x(clip.start), g.x(clip.end()));
        if x < x0 - 1.0 || x > x1 + 1.0 {
            continue;
        }
        if ry < r.base {
            let (near0, near1) = (x - x0 < f64::from(EDGE), x1 - x < f64::from(EDGE));
            let fi = g.x(clip.start + clip.fade_in);
            let fo = g.x(clip.end() - clip.fade_out);
            let mid = f64::midpoint(x0, x1);
            let part = if ry < NAME_H && clip.lanes.len() > 1 && x - x0 < 14.0 {
                Part::Fold
            } else if ry < NAME_H && (x - fi).abs() < f64::from(FADE_GRAB) && x < mid {
                Part::FadeIn
            } else if ry < NAME_H && (x - fo).abs() < f64::from(FADE_GRAB) && x >= mid {
                Part::FadeOut
            } else if near0 && (!near1 || x - x0 < x1 - x) {
                Part::TrimStart
            } else if near1 {
                Part::TrimEnd
            } else {
                Part::Body
            };
            return Hit::Region { t, c, part };
        }
        if open.contains(&clip.key) && clip.lanes.len() > 1 {
            let row = ((ry - r.base) / LANE_H) as usize;
            if row < clip.lanes.len() {
                // newest on top
                let k = clip.lanes.len() - 1 - row;
                return Hit::Lane {
                    t,
                    c,
                    k,
                    head: x - x0 < 56.0,
                };
            }
        }
    }
    Hit::Empty { t }
}

/// A pointer gesture in progress.
#[derive(Debug, Clone, PartialEq)]
pub enum Drag {
    /// The regions picked (track, clip, start before), moved by `by` samples and `dt` tracks down (negative: up), as
    /// far as the pointer went from the row `t0` it was pressed on. `grab`: the pick under the pointer. `copy` (Alt):
    /// they stay, and new regions on the same files land there.
    Move {
        picks: Vec<(usize, usize, f64)>,
        from: f64,
        by: f64,
        t0: usize,
        dt: isize,
        grab: usize,
        copy: bool,
    },
    Trim {
        t: usize,
        c: usize,
        edge: Edge,
        to: f64,
    },
    Fade {
        t: usize,
        c: usize,
        out: bool,
        to: f64,
    },
    Swipe {
        t: usize,
        c: usize,
        k: usize,
        x0: f64,
        x1: f64,
    },
    /// A brace: the cycle, or the punch range (`punch`).
    Cycle {
        punch: bool,
        mode: CycleMode,
        from: f64,
        was: Option<(f64, f64)>,
        now: f64,
    },
    /// The ruler: the playhead follows.
    Scrub,
    /// A box drawn from an empty lane: the regions it touches get selected. Samples across, the rows' y (scroll
    /// included) down.
    Marquee {
        x0: f64,
        y0: f32,
        x1: f64,
        y1: f32,
    },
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

fn op(kind: &str, t: &Track, c: &Clip, more: Map<String, Value>) -> Value {
    let mut m = Map::new();
    m.insert("do".into(), json!(kind));
    m.insert("track".into(), t.id.clone());
    m.insert("clip".into(), c.id.clone());
    m.extend(more);
    Value::Object(m)
}

fn fields(kv: &[(&str, Value)]) -> Map<String, Value> {
    kv.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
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

/// The track row under `y` (from the first row's top, scroll included), the nearest when it is above or below them all.
pub fn row_at(rows: &[Row], y: f32) -> usize {
    rows.iter()
        .position(|r| y < r.y + r.h)
        .unwrap_or_else(|| rows.len().saturating_sub(1))
}

/// How far a move goes: whole beats unless free, never taking a region before the song.
fn move_by(song: &Song, picks: &[(usize, usize, f64)], by: f64, free: bool) -> f64 {
    let by = if free {
        by.round()
    } else {
        (by / song.beat()).round() * song.beat()
    };
    let low = picks.iter().map(|p| p.2).fold(f64::INFINITY, f64::min);
    by.max(-low).round()
}

/// The track row and the sample a dragged region (or its trimmed edge) is at: where its tag and grid line go.
pub fn drag_at(song: &Song, d: &Drag, free: bool) -> Option<(usize, f64)> {
    match d {
        Drag::Move {
            picks,
            by,
            t0,
            dt,
            grab,
            ..
        } => {
            let to = t0.saturating_add_signed(*dt).min(song.tracks.len().checked_sub(1)?);
            Some((to, picks.get(*grab)?.2 + move_by(song, picks, *by, free)))
        }
        Drag::Trim { t, c, edge, to } => {
            let (_, cl) = pick(song, *t, *c).ok()?;
            let p = trimmed(&cl.raw, *edge, snap(song, *to, free), TRIM_MIN);
            Some((
                *t,
                if *edge == Edge::Start {
                    p.start
                } else {
                    p.start + p.length
                },
            ))
        }
        _ => None,
    }
}

/// The selected regions moved (or copied) onto each other track that takes their kind: the take menu's way to do what a
/// drag across lanes does.
pub fn onto<'a>(song: &'a Song, sel: &BTreeSet<String>, copy: bool) -> Vec<(&'a Track, Vec<Value>)> {
    let picks = picked(song, sel);
    let kind = if copy { "copy" } else { "clip" };
    song.tracks
        .iter()
        .filter(|to| picks.iter().all(|(t, _)| t.instrument == to.instrument))
        .map(|to| {
            let ops = picks
                .iter()
                .filter(|(t, _)| t.id != to.id)
                .map(|(t, c)| {
                    let at = fields(&[("start", json!(c.start.round())), ("to", to.id.clone())]);
                    op(kind, t, c, at)
                })
                .collect::<Vec<_>>();
            (to, ops)
        })
        .filter(|(_, ops)| !ops.is_empty())
        .collect()
}

/// What a finished drag sends (today's op frames, without `t` and `song`), or the status line's words.
pub fn ops_of(song: &Song, d: &Drag, free: bool) -> Result<Vec<Value>, String> {
    Ok(match d {
        Drag::Move {
            picks, by, dt, copy, ..
        } => {
            let by = move_by(song, picks, *by, free);
            if by == 0.0 && *dt == 0 {
                return Ok(Vec::new());
            }
            let mut ops = Vec::new();
            for (t, c, s0) in picks {
                let Ok((tr, cl)) = pick(song, *t, *c) else { continue };
                let kind = if *copy { "copy" } else { "clip" };
                let mut o = op(kind, tr, cl, fields(&[("start", json!((s0 + by).round()))]));
                if *dt != 0 {
                    // regions keep their kind: audio on audio tracks, MIDI on instrument tracks (the room says so too)
                    let to = t
                        .checked_add_signed(*dt)
                        .and_then(|i| song.tracks.get(i))
                        .ok_or("There is no track there.")?;
                    if to.instrument != tr.instrument {
                        return Err(if tr.instrument {
                            "A MIDI region goes on an instrument track.".to_owned()
                        } else {
                            "Audio goes on an audio track: this one plays an instrument.".to_owned()
                        });
                    }
                    o["to"] = to.id.clone();
                }
                ops.push(o);
            }
            ops
        }
        Drag::Trim { t, c, edge, to } => {
            let (tr, cl) = pick(song, *t, *c)?;
            let p = trimmed(&cl.raw, *edge, snap(song, *to, free), TRIM_MIN);
            if p.start == cl.start && p.length == cl.length {
                return Ok(Vec::new());
            }
            vec![op(
                "clip",
                tr,
                cl,
                fields(&[
                    ("start", json!(p.start)),
                    ("in", json!(p.at)),
                    ("length", json!(p.length)),
                ]),
            )]
        }
        Drag::Fade { t, c, out, to } => {
            let (tr, cl) = pick(song, *t, *c)?;
            let to = snap(song, *to, free);
            let (key, len) = if *out {
                ("fadeOut", (cl.end() - to).clamp(0.0, cl.length - cl.fade_in))
            } else {
                ("fadeIn", (to - cl.start).clamp(0.0, cl.length - cl.fade_out))
            };
            vec![op("clip", tr, cl, fields(&[(key, json!(len.round()))]))]
        }
        Drag::Swipe { t, c, k, x0, x1 } => {
            let (tr, cl) = pick(song, *t, *c)?;
            let grid = if free { 1.0 } else { song.beat() };
            match swipe_comp(&cl.raw, *k, *x0, *x1, grid) {
                Err(TooManyPieces) => return Err("A comp has 32 pieces at most.".into()),
                Ok(comp) if comp.as_ref() == cl.raw.get("comp").filter(|v| !v.is_null()) => Vec::new(),
                Ok(comp) => vec![op("clip", tr, cl, fields(&[("comp", comp.unwrap_or(Value::Null))]))],
            }
        }
        Drag::Cycle { .. } | Drag::Scrub | Drag::Marquee { .. } => Vec::new(),
    })
}

/// The song as a drag in progress will leave it (drawn under the pointer; the core predicts it once it's sent).
pub fn preview(song: &Song, d: &Drag, free: bool) -> Option<Song> {
    let ops = ops_of(song, d, free).ok().filter(|o| !o.is_empty())?;
    let mut out = song.clone();
    for o in &ops {
        let Some((t, c)) = out.find(&o["clip"].to_string()) else {
            continue;
        };
        // a copy: the region stays, a second one lands (its own key: the same element twice otherwise)
        if o["do"] == "copy" {
            let mut cl = out.tracks[t].clips[c].clone();
            cl.key.push_str("+copy");
            cl.start = o["start"].as_f64().unwrap_or(cl.start);
            let to = out.tracks.iter().position(|x| Some(&x.id) == o.get("to")).unwrap_or(t);
            out.tracks[to].clips.push(cl);
            continue;
        }
        // across tracks: the region leaves its row for the one it went to
        if let Some(to) = out
            .tracks
            .iter()
            .position(|x| Some(&x.id) == o.get("to"))
            .filter(|to| *to != t)
        {
            let cl = out.tracks[t].clips.remove(c);
            out.tracks[to].clips.push(cl);
            let c = out.tracks[to].clips.len() - 1;
            out.tracks[to].clips[c].start = o["start"].as_f64().unwrap_or(out.tracks[to].clips[c].start);
            continue;
        }
        let cl = &mut out.tracks[t].clips[c];
        let start = o["start"].as_f64().unwrap_or(cl.start);
        // a trim from the start shifts what file sample each clip sample plays
        if o.get("in").is_some() {
            for s in &mut cl.segs {
                s.off += start - cl.start;
            }
        }
        cl.start = start;
        cl.length = o["length"].as_f64().unwrap_or(cl.length);
        cl.fade_in = o["fadeIn"].as_f64().unwrap_or(cl.fade_in);
        cl.fade_out = o["fadeOut"].as_f64().unwrap_or(cl.fade_out);
    }
    Some(out)
}

fn pick(song: &Song, t: usize, c: usize) -> Result<(&Track, &Clip), String> {
    let tr = song.tracks.get(t).ok_or("That track is gone.")?;
    Ok((tr, tr.clips.get(c).ok_or("That take is gone.")?))
}

/// The selected regions, in song order.
pub fn picked<'a>(song: &'a Song, sel: &BTreeSet<String>) -> Vec<(&'a Track, &'a Clip)> {
    song.tracks
        .iter()
        .flat_map(|t| t.clips.iter().filter(|c| sel.contains(&c.key)).map(move |c| (t, c)))
        .collect()
}

/// The regions a marquee touches: samples `[a, b]` across, the rows' y `[y0, y1]` (scroll included) down.
pub fn marquee(song: &Song, rows: &[Row], (a, b): (f64, f64), (y0, y1): (f32, f32)) -> BTreeSet<String> {
    let (a, b, y0, y1) = (a.min(b), a.max(b), y0.min(y1), y0.max(y1));
    song.tracks
        .iter()
        .zip(rows)
        .filter(|(_, r)| r.y < y1 && r.y + r.base > y0)
        .flat_map(|(t, _)| {
            t.clips
                .iter()
                .filter(|c| c.start < b && c.end() > a)
                .map(|c| c.key.clone())
        })
        .collect()
}

/// Where copied regions land: each on its own track, the first at `at`, the others as far after it as they were.
pub fn pasted(copied: &[(Value, Value)], at: f64) -> Vec<(Value, Value, f64)> {
    let low = copied.iter().map(|(_, c)| f(c, "start")).fold(f64::INFINITY, f64::min);
    copied
        .iter()
        .map(|(t, c)| (t.clone(), c.clone(), (at.max(0.0) + f(c, "start") - low).round()))
        .collect()
}

/// The track with id `id` as the song has it.
pub fn track_raw(song: &Value, id: &Value) -> Option<Value> {
    arr(song, "tracks").iter().find(|t| t.get("id") == Some(id)).cloned()
}

/// A track's volume (dB; −60 is silence) as the song's op, within the room's 0…2.
pub fn volume_op(t: &Track, db: f64) -> Value {
    let g = if db <= -60.0 {
        0.0
    } else {
        10f64.powf(db / 20.0).min(2.0)
    };
    json!({ "do": "track", "track": t.id, "gain": (g * 1e4).round() / 1e4 })
}

/// A track's pan as the song's op: −1 … 1 in hundredths (the room's range).
pub fn pan_op(t: &Track, pan: f64) -> Value {
    json!({ "do": "track", "track": t.id, "pan": (pan.clamp(-1.0, 1.0) * 100.0).round() / 100.0 })
}

/// A track's pan as its readout says it: C, L30 or R30 (percent).
pub fn pan_text(pan: f64) -> String {
    let p = (pan * 100.0).round() as i32;
    match p {
        0 => "C".into(),
        p if p < 0 => format!("L{}", -p),
        p => format!("R{p}"),
    }
}

/// A track's volume in dB (−60 for silence).
pub fn volume_db(t: &Track) -> f64 {
    if t.gain <= 0.001 { -60.0 } else { 20.0 * t.gain.log10() }
}

/// S / Ctrl+T: split each selected region the playhead is inside.
pub fn split_ops(song: &Song, sel: &BTreeSet<String>, at: f64) -> Vec<Value> {
    let at = at.round();
    picked(song, sel)
        .into_iter()
        .filter(|(_, c)| at > c.start && at < c.end())
        .map(|(t, c)| op("split", t, c, fields(&[("at", json!(at))])))
        .collect()
}

/// Ctrl+J: join each selected region with the next part on its track that starts where it ends.
pub fn join_ops(song: &Song, sel: &BTreeSet<String>) -> Vec<Value> {
    picked(song, sel)
        .into_iter()
        .filter_map(|(t, c)| {
            let next = t.clips.iter().find(|n| n.key != c.key && n.start == c.end())?;
            Some(op("join", t, c, fields(&[("with", next.id.clone())])))
        })
        .collect()
}

/// ← → on the selection: a beat, Shift a bar, Alt 10 ms (sent at once: the core coalesces a run of nudges).
pub fn nudge_ops(song: &Song, sel: &BTreeSet<String>, by: f64) -> Vec<Value> {
    let all = picked(song, sel);
    let low = all.iter().map(|(_, c)| c.start).fold(f64::INFINITY, f64::min);
    let by = by.max(-low).round();
    if by == 0.0 {
        return Vec::new();
    }
    all.into_iter()
        .map(|(t, c)| op("clip", t, c, fields(&[("start", json!((c.start + by).round()))])))
        .collect()
}

/// The selection's gain moved by `db` (none: back to 0 dB), within the room's −60…+12 dB.
pub fn gain_ops(song: &Song, sel: &BTreeSet<String>, db: Option<f64>) -> Vec<Value> {
    picked(song, sel)
        .into_iter()
        .filter_map(|(t, c)| {
            let g = db.map_or(1.0, |d| {
                let now = (c.db() + d).clamp(-60.0, 20.0 * GAIN_MAX.log10());
                10f64.powf(now / 20.0)
            });
            let g = (g * 1e6).round() / 1e6;
            (g != c.gain).then(|| op("clip", t, c, fields(&[("gain", json!(g))])))
        })
        .collect()
}

/// The selection's fade in or out moved by `by` samples.
pub fn fade_ops(song: &Song, sel: &BTreeSet<String>, out: bool, by: f64) -> Vec<Value> {
    picked(song, sel)
        .into_iter()
        .filter_map(|(t, c)| {
            let (key, now, other) = if out {
                ("fadeOut", c.fade_out, c.fade_in)
            } else {
                ("fadeIn", c.fade_in, c.fade_out)
            };
            let to = (now + by).clamp(0.0, c.length - other).round();
            (to != now).then(|| op("clip", t, c, fields(&[(key, json!(to))])))
        })
        .collect()
}

/// Delete: the selection (the rules refuse what isn't yours, with their words).
pub fn delete_ops(song: &Song, sel: &BTreeSet<String>) -> Vec<Value> {
    picked(song, sel)
        .into_iter()
        .map(|(t, c)| op("delclip", t, c, Map::new()))
        .collect()
}

/// A lane's ×: delete that pass (the room lets only its recorder, or an admin, and keeps one).
pub fn dellane_op(t: &Track, c: &Clip, k: usize) -> Value {
    op("dellane", t, c, fields(&[("lane", json!(k))]))
}

/// Whether lane `k` of `c` is mine, by the song's `mine` list (today's canDelLane): its own file when it names a
/// maker, else the clip.
pub fn lane_mine(src: &Value, c: &Clip, k: usize, admin: bool) -> bool {
    if admin {
        return true;
    }
    let l = &c.raw["lanes"][k];
    let own = l.get("by").and_then(Value::as_str).is_some_and(|b| !b.is_empty());
    let x = if own { l.get("blob") } else { c.raw.get("id") };
    x.is_some_and(|x| arr(src, "mine").contains(x))
}

/// A take folder's lane header: that whole pass plays.
pub fn lane_op(song: &Song, t: usize, c: usize, k: usize) -> Option<Value> {
    let (tr, cl) = pick(song, t, c).ok()?;
    (!cl.comp.is_empty() || cl.lane.unwrap_or(0) != k).then(|| op("clip", tr, cl, fields(&[("lane", json!(k))])))
}

/// A track's M lamp (the song's mute, for everyone).
pub fn mute_op(t: &Track) -> Value {
    json!({ "do": "track", "track": t.id, "mute": !t.mute })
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

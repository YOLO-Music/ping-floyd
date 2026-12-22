//! The piano roll (#676): the open MIDI region's notes, docked under the tracks. The maths is `pf_core::jam::roll`;
//! here are its state and edits, `geo` where things are, `pointer` the mouse, `paint` the canvas and `view` the panel.
//! One edit is one `clip` op with the whole list (and the version it was made on), so it undoes and syncs as a move does.

mod geo;
mod paint;
mod pointer;
#[cfg(test)]
mod tests;
mod view;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::{Bounds, Context, EventEmitter, FocusHandle, Pixels, Window};
use pf_core::jam::pass::{bounce_job, tick_samples};
use pf_core::jam::roll::{self, Change, Grid, Id, Note, PPQ};
use pf_core::jam::synth;
use serde_json::{Value, json};

use super::{JamView, color_of};

/// The grid's choices (ticks) and how they read.
pub(super) const GRIDS: [(i64, &str); 4] = [(PPQ, "1/4"), (PPQ / 2, "1/8"), (PPQ / 4, "1/16"), (PPQ / 8, "1/32")];
pub(super) const STRENGTHS: [u8; 3] = [50, 75, 100];
/// The panel's height (design px), dragged by its top edge.
const HEIGHT: (f32, f32) = (170., 600.);
/// A played key: the note held, then what of its ring is heard.
const AUDITION: (f64, usize) = (16_800.0, 28_800);

/// A note of the roll to play through the track's instrument: mono 48 kHz samples, for the shell's cue path.
pub struct Audition(pub Vec<f32>);

impl EventEmitter<Audition> for JamView {}

/// The piano roll: what you chose (kept while the app runs) and the open region.
pub(super) struct Roll {
    pub(super) open: Option<Shown>,
    pub(super) focus: FocusHandle,
    // shortcut: these last while the app runs; put them in the jam `Layout` if people want them kept
    pub(super) height: f32,
    pub(super) grid: i64,
    pub(super) snap: bool,
    pub(super) strength: u8,
    pub(super) velocity: bool,
    /// The canvas as last painted.
    pub(super) bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Regions whose notes you edited, and the version last seen: each new one is bounced here after a pause.
    pub(super) touched: BTreeMap<String, f64>,
}

impl Roll {
    pub(super) fn new(focus: FocusHandle) -> Self {
        Self {
            open: None,
            focus,
            height: 320.,
            grid: PPQ / 4,
            snap: true,
            strength: 100,
            velocity: true,
            bounds: Rc::default(),
            touched: BTreeMap::new(),
        }
    }
}

/// The open region's view.
pub(super) struct Shown {
    /// The region's key (its id as JSON text).
    pub(super) clip: String,
    pub(super) sel: BTreeSet<Id>,
    pub(super) x0: f64,
    pub(super) ppt: f64,
    pub(super) y0: f32,
    /// The zoom and scroll are still to be fitted (the width comes with the first paint).
    pub(super) fit: bool,
    pub(super) drag: Option<pointer::Drag>,
}

/// The open region as the song has it now.
pub(super) struct Region {
    pub(super) track: Value,
    pub(super) clip: Value,
    pub(super) v: Option<f64>,
    pub(super) notes: Vec<Note>,
    /// Ticks.
    pub(super) length: i64,
    /// Its start on the song's grid, ticks.
    pub(super) origin: i64,
    /// Its start, samples.
    pub(super) start: f64,
    pub(super) bpm: f64,
    pub(super) beats: i64,
    pub(super) color: u32,
    /// The built-in sound, `None` a plug-in instrument's.
    pub(super) sound: Option<String>,
    pub(super) name: String,
}

impl Region {
    /// The notes that show and can be picked: those inside the region (a trim keeps the others, hidden).
    pub(super) fn visible(&self) -> Vec<Note> {
        (self.notes.iter())
            .filter(|n| n.at >= 0 && n.at < self.length)
            .copied()
            .collect()
    }
}

#[allow(clippy::cast_possible_truncation)] // ticks of a song
impl JamView {
    pub(super) fn roll_region(&self) -> Option<Region> {
        let key = &self.roll.open.as_ref()?.clip;
        self.region_of(key)
    }

    fn region_of(&self, key: &str) -> Option<Region> {
        let s = self.song.as_ref()?;
        let (ti, _, c) = s.clips().find(|(_, _, c)| c.key == key)?;
        if !c.midi {
            return None;
        }
        let t = &s.tracks[ti];
        let sound = (self.src.as_ref())
            .and_then(|v| v.get("tracks")?.as_array()?.get(ti)?.pointer("/sound/kind")?.as_str())
            .filter(|k| *k != "plugin")
            .map(str::to_owned);
        let ticks = |samples: f64| (samples * s.bpm / 6000.0).round() as i64;
        Some(Region {
            track: t.id.clone(),
            clip: c.id.clone(),
            v: c.raw.get("v").and_then(Value::as_f64),
            notes: roll::notes_of(&c.raw),
            length: ticks(c.length),
            origin: ticks(c.start),
            start: c.start,
            bpm: s.bpm,
            beats: (s.beats as i64).max(1),
            color: color_of(t, ti),
            sound,
            name: t.name.clone(),
        })
    }

    /// Why the roll can't change anything now: offline, or someone else records on its track.
    pub(super) fn roll_locked(&self, track: &Value) -> Option<String> {
        let open = self.vm.open.as_ref()?;
        if open.offline {
            return Some("Offline: read-only until the room is back.".into());
        }
        (open.locks.iter())
            .find(|l| !l.mine && l.tracks.as_ref().is_none_or(|t| t.contains(track)))
            .map(|l| format!("{} is recording on this track: read-only.", l.name))
    }

    /// E: the selected MIDI region's roll, or closed.
    pub(super) fn toggle_roll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pick = self.song.as_ref().and_then(|s| {
            let midi: Vec<_> = s
                .clips()
                .filter(|(_, _, c)| c.midi && self.sel.contains(&c.key))
                .collect();
            midi.first().map(|(_, _, c)| c.key.clone())
        });
        match (&self.roll.open, pick) {
            (Some(o), Some(k)) if o.clip != k => self.open_roll(k, window, cx),
            (Some(_), _) => self.close_roll(window, cx),
            (None, Some(k)) => self.open_roll(k, window, cx),
            (None, None) => {
                self.status = Some("Select a MIDI region first: its notes open in the piano roll.".into());
                cx.notify();
            }
        }
    }

    pub(super) fn open_roll(&mut self, clip: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.mix.on || self.region_of(&clip).is_none() {
            return;
        }
        self.roll.open = Some(Shown {
            clip,
            sel: BTreeSet::new(),
            x0: 0.,
            ppt: 0.1,
            y0: 0.,
            fit: true,
            drag: None,
        });
        window.focus(&self.roll.focus, cx);
        cx.notify();
    }

    pub(super) fn close_roll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.roll.open.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Escape in the roll: a drag is let go, else the roll closes.
    pub(super) fn roll_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let inside = self.roll.focus.contains_focused(window, cx);
        let Some(o) = &mut self.roll.open else {
            return false;
        };
        if o.drag.take().is_some() {
            cx.notify();
            return true;
        }
        if inside {
            self.close_roll(window, cx);
        }
        inside
    }

    pub(super) fn grid(&self, r: &Region) -> Grid {
        Grid {
            step: self.roll.grid,
            origin: r.origin,
        }
    }

    /// The new list of notes to the room, as one change. Nothing is sent when nothing differs or the roll is locked.
    pub(super) fn roll_put(&mut self, r: &Region, notes: &[Note], length: i64, cx: &mut Context<Self>) {
        if (notes == r.notes && length <= r.length) || self.roll_locked(&r.track).is_some() {
            return;
        }
        let mut op = json!({ "do": "clip", "track": r.track, "clip": r.clip, "notes": roll::flat(notes) });
        if length > r.length {
            op["length"] = json!(tick_samples(r.bpm, length as f64));
        }
        if let Some(v) = r.v {
            #[allow(clippy::cast_sign_loss)] // a version counts up from 1
            let v = v as u64;
            op["ifv"] = json!(v);
            self.roll.touched.insert(r.clip.to_string(), v as f64);
        }
        self.ops(vec![op]);
        cx.notify();
    }

    /// `change` to the selected notes, or with `all` to every note when none is selected.
    pub(super) fn roll_change(&mut self, change: Change, all: bool, cx: &mut Context<Self>) {
        let Some(r) = self.roll_region() else { return };
        if self.roll_locked(&r.track).is_some() {
            return;
        }
        let Some(o) = &self.roll.open else { return };
        let mut sel = o.sel.clone();
        let whole = sel.is_empty() && all;
        if whole {
            sel = r.visible().iter().map(Note::id).collect();
        }
        if sel.is_empty() {
            return;
        }
        let e = roll::apply(&r.notes, &sel, r.length, change);
        if let Some(o) = &mut self.roll.open {
            o.sel = if whole { BTreeSet::new() } else { e.sel };
        }
        self.roll_put(&r, &e.notes, e.length, cx);
    }

    pub(super) fn roll_select_all(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.roll_region() else { return };
        if let Some(o) = &mut self.roll.open {
            o.sel = r.visible().iter().map(Note::id).collect();
            cx.notify();
        }
    }

    /// [ and ]: the note before or after the selected one (in time, then pitch), played and scrolled into view.
    pub(super) fn roll_pick(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(r) = self.roll_region() else { return };
        let notes = r.visible();
        let Some(o) = &self.roll.open else { return };
        let at = |id: &Id| notes.iter().position(|n| n.id() == *id);
        let next = if forward {
            (o.sel.iter().next_back().and_then(at)).map_or(0, |i| i + 1)
        } else {
            (o.sel.iter().next().and_then(at))
                .unwrap_or(notes.len())
                .wrapping_sub(1)
        };
        let Some(n) = notes.get(next).copied() else { return };
        if let Some(o) = &mut self.roll.open {
            o.sel = BTreeSet::from([n.id()]);
        }
        self.roll_show(n);
        self.audition(n.key, n.vel, cx);
        cx.notify();
    }

    /// P: a note at the playhead (or the region's start), at the grid's length, on the selected note's key or middle C.
    pub(super) fn roll_draw_here(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.roll_region() else { return };
        let Some(o) = &self.roll.open else { return };
        let key = o.sel.iter().next().map_or(60, |id| id.1);
        let at = ((self.now() - r.start) * r.bpm / 6000.0).round() as i64;
        let at = if (0..r.length).contains(&at) { at } else { 0 };
        self.roll_draw(&r, self.grid(&r).floor(at), key, cx);
        // the next P goes after it
        let next = r.start + tick_samples(r.bpm, (at + self.roll.grid) as f64);
        self.seek(next);
    }

    /// A note drawn in the cell at `at`, selected and played.
    pub(super) fn roll_draw(&mut self, r: &Region, at: i64, key: u8, cx: &mut Context<Self>) {
        if self.roll_locked(&r.track).is_some() {
            return;
        }
        let Some((notes, id)) = roll::draw(&r.notes, at, self.roll.grid, key, 100, r.length) else {
            return;
        };
        if let Some(o) = &mut self.roll.open {
            o.sel = BTreeSet::from([id]);
        }
        self.roll_put(r, &notes, r.length, cx);
        self.audition(key, 100, cx);
    }

    /// The arrows: a semitone or an octave; with nothing selected they scroll.
    pub(super) fn roll_transpose(&mut self, dk: i32, cx: &mut Context<Self>) {
        let Some(o) = &self.roll.open else { return };
        if o.sel.is_empty() {
            #[allow(clippy::cast_precision_loss)]
            self.roll_scroll(0., -(dk as f32) * geo::ROW, cx);
            return;
        }
        self.roll_change(Change::Move { dt: 0, dk }, false, cx);
        let key = self.roll.open.as_ref().and_then(|o| o.sel.iter().next().map(|i| i.1));
        if let Some(key) = key {
            self.audition(key, 100, cx);
        }
    }

    /// Key `key` through the track's instrument, unless you are recording.
    pub(super) fn audition(&mut self, key: u8, vel: u8, cx: &mut Context<Self>) {
        if self.rec.busy() {
            return;
        }
        let Some(r) = self.roll_region() else { return };
        let Some(sound) = r.sound else {
            return self.play_key(&r.track, key, vel, cx);
        };
        let (held, frames) = AUDITION;
        let mut s = synth::render(&[0.0, held, f64::from(key), f64::from(vel)], &sound, frames);
        // faded out, so a long ring isn't cut with a click
        let tail = s.len().min(4_800);
        let from = s.len() - tail;
        #[allow(clippy::cast_precision_loss)]
        for (i, x) in s[from..].iter_mut().enumerate() {
            *x *= 1.0 - i as f32 / tail as f32;
        }
        cx.emit(Audition(s));
    }

    /// Whether the roll's notes need a bounce after this song change: yours to do for the regions you edited.
    pub(super) fn roll_bounces(&mut self, cx: &mut Context<Self>) {
        let mut jobs = Vec::new();
        for (key, seen) in &mut self.roll.touched {
            let Some(src) = &self.src else { break };
            let Some(c) = (self.song.as_ref()).and_then(|s| s.clips().find(|(_, _, c)| &c.id.to_string() == key))
            else {
                continue;
            };
            let v = c.2.raw.get("v").and_then(Value::as_f64).unwrap_or(0.0);
            if v != *seen {
                *seen = v;
                if c.2.raw.get("stale").and_then(Value::as_bool) == Some(true) {
                    jobs.extend(bounce_job(src, &c.2.id));
                }
            }
        }
        if !jobs.is_empty() {
            self.bounce_later(jobs, cx);
        }
    }

    /// The open roll after a song change: gone with its region, and no deleted note stays selected.
    pub(super) fn roll_follow(&mut self) {
        // the region went, or is one no more: the roll with it
        let Some(r) = self.roll_region() else {
            self.roll.open = None;
            return;
        };
        // a note gone (undone, or deleted by a friend) is no longer selected
        if let Some(o) = &mut self.roll.open {
            o.sel.retain(|id| r.notes.iter().any(|n| n.id() == *id));
        }
    }
}

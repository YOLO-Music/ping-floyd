//! The jam room (#1000, the UI on #958's `JamState`): the song list, and the open song as Logic lays it out: the
//! control bar (transport, LCD, mode lamps), the ruler with its cycle strip, track headers and the tracks area with
//! regions, waveforms, take folders and the playhead. Everything sends `JamCmd`s; the core predicts each edit at once.
//! The geometry, hit-testing and the ops are `model`'s, tested there.
// timeline geometry: x, y, t(rack), c(lip), k (lane) read as the maths they are; positions are whole samples, so
// comparing them exactly is right
#![allow(clippy::many_single_char_names, clippy::float_cmp)]
mod model;
pub mod play;
mod rec;

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, Bounds, Context, CursorStyle, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, Rgba, Role, ScrollEvent,
    SharedString, StatefulInteractiveElement, Styled, Toggled, Window, canvas, div, fill, point, prelude::*, px, rgb,
    rgba, size,
};
use pf_core::Command;
use pf_core::jam::edit::Edge;
use pf_core::jam::files::peak_file;
use pf_core::jam::state::{JamCmd, JamEvent};
use pf_core::jam::vm::{JamVm, Layout};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};

use model::{
    CYCLE_H, Clip, CycleMode, Drag, Geo, Hit, LANE_H, NAME_H, Part, RATE, RULER_H, Row, Song, Transport, clock,
    cycle_after, delete_ops, fade_ops, gain_ops, hit, join_ops, lane_op, mute_op, nudge_ops, ops_of, peak_span,
    preview, rows, size_step, split_ops, ticks,
};

const HEAD_W: f32 = 190.;
const BG: u32 = 0x001e_1e2e;
const PANEL: u32 = 0x0031_3244;
const LINE: u32 = 0x0045_475a;
const TEXT: u32 = 0x00cd_d6f4;
const MUTED: u32 = 0x00a6_adc8;
const LIT: u32 = 0x0089_b4fa;
const CYCLE: u32 = 0x00f5_c542;
const HEAD: u32 = 0x00f3_8ba8;
/// Track colors (today's `JAM_COLORS`): a track's own `color`, else one picked by its maker's name.
const COLORS: [u32; 12] = [
    0x00ff_7b7b,
    0x00ff_9f43,
    0x00f5_c542,
    0x00a3_e635,
    0x004a_de80,
    0x002d_d4bf,
    0x0038_bdf8,
    0x007f_a7ff,
    0x00b6_9bff,
    0x00d6_8cff,
    0x00ff_7eb6,
    0x00c7_ccd4,
];

fn color_of(t: &model::Track) -> u32 {
    let by =
        t.by.bytes()
            .fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(usize::from(b)));
    COLORS[t.color.unwrap_or(by) % COLORS.len()]
}

/// `hex` at `a` (0–1) opacity.
fn alpha(hex: u32, a: f32) -> Rgba {
    rgba((hex << 8) | (a.clamp(0.0, 1.0) * 255.0) as u32)
}

#[allow(missing_docs)] // the macro writes the types
mod keys {
    gpui::actions!(
        jam,
        [
            PlayStop,
            ToStart,
            ToggleCycle,
            BarBack,
            BarFwd,
            Back,
            Fwd,
            BackBar,
            FwdBar,
            BackFine,
            FwdFine,
            ZoomIn,
            ZoomOut,
            Fit,
            Split,
            Join,
            Delete,
            Undo,
            Redo,
            Escape,
            SelectAll,
            Enter,
            GainUp,
            GainDown,
            NextChange,
            Taller,
            Shorter,
            Record
        ]
    );
}
use keys::{
    Back, BackBar, BackFine, BarBack, BarFwd, Delete, Enter, Escape, Fit, Fwd, FwdBar, FwdFine, GainDown, GainUp, Join,
    NextChange, PlayStop, Record, Redo, SelectAll, Shorter, Split, Taller, ToStart, ToggleCycle, Undo, ZoomIn, ZoomOut,
};

/// The jam room's keys (Logic's where it has one; today's otherwise), only while the jam room has the keyboard.
pub fn bind_keys(cx: &mut App) {
    let c = Some("Jam");
    // ⌘ on a Mac, Ctrl elsewhere: KeyBinding::new has no OS to read "secondary-" with
    let (zin, zout, split, join, undo, redo, all) = if cfg!(target_os = "macos") {
        (
            "cmd-right",
            "cmd-left",
            "cmd-t",
            "cmd-j",
            "cmd-z",
            "cmd-shift-z",
            "cmd-a",
        )
    } else {
        (
            "ctrl-right",
            "ctrl-left",
            "ctrl-t",
            "ctrl-j",
            "ctrl-z",
            "ctrl-shift-z",
            "ctrl-a",
        )
    };
    cx.bind_keys([
        KeyBinding::new("space", PlayStop, c),
        KeyBinding::new("r", Record, c),
        KeyBinding::new("enter", Enter, c),
        KeyBinding::new("home", ToStart, c),
        KeyBinding::new("c", ToggleCycle, c),
        KeyBinding::new(",", BarBack, c),
        KeyBinding::new(".", BarFwd, c),
        KeyBinding::new("left", Back, c),
        KeyBinding::new("right", Fwd, c),
        KeyBinding::new("shift-left", BackBar, c),
        KeyBinding::new("shift-right", FwdBar, c),
        KeyBinding::new("alt-left", BackFine, c),
        KeyBinding::new("alt-right", FwdFine, c),
        KeyBinding::new(zin, ZoomIn, c),
        KeyBinding::new(zout, ZoomOut, c),
        KeyBinding::new("z", Fit, c),
        KeyBinding::new("s", Split, c),
        KeyBinding::new(split, Split, c),
        KeyBinding::new(join, Join, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("backspace", Delete, c),
        KeyBinding::new(undo, Undo, c),
        KeyBinding::new(redo, Redo, c),
        KeyBinding::new("ctrl-y", Redo, c),
        KeyBinding::new("escape", Escape, c),
        KeyBinding::new(all, SelectAll, c),
        KeyBinding::new("alt-up", GainUp, c),
        KeyBinding::new("alt-down", GainDown, c),
        KeyBinding::new("n", NextChange, c),
        KeyBinding::new("alt-shift-up", Taller, c),
        KeyBinding::new("alt-shift-down", Shorter, c),
    ]);
}

/// A question the jam room asks before it acts (deleting is for everyone).
#[derive(Debug, Clone)]
enum Ask {
    Takes(Vec<Value>),
    Song(String),
}

/// The keyboard's swipe on a take folder's lane (Shift + ← → from the playhead; Enter makes it the comp).
#[derive(Debug, Clone, Copy)]
struct Mark {
    t: usize,
    c: usize,
    k: usize,
    from: f64,
    to: f64,
}

/// Opens Export for the open song (#1007 owns the view).
pub type OnExport = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// The jam room: the song list, or the open song.
#[allow(clippy::struct_excessive_bools)] // view flags (lamps, a drag in progress), each its own
pub struct JamView {
    commands: mpsc::UnboundedSender<Command>,
    vm: JamVm,
    src: Option<Arc<Value>>,
    song: Option<Rc<Song>>,
    song_id: Option<String>,
    focus: FocusHandle,
    geo: Geo,
    y0: f32,
    sel: BTreeSet<String>,
    folders: BTreeSet<String>,
    drag: Option<Drag>,
    free: bool,
    moved: bool,
    transport: Transport,
    cycle: Option<(f64, f64)>,
    cycle_on: bool,
    follow: bool,
    snap: bool,
    head_was: Option<f64>,
    ask: Option<Ask>,
    status: Option<String>,
    row: Option<usize>,
    mark: Option<Mark>,
    lane: Option<(usize, usize, usize)>,
    news_at: usize,
    hover: CursorStyle,
    dir: Option<PathBuf>,
    peaks: HashMap<String, Option<Arc<[i8]>>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    on_export: Option<OnExport>,
    player: play::Player,
    rec: rec::Rec,
}

impl JamView {
    /// The jam room on the core's `JamVm`; `dir` is where its files (and their peak files) live, `player` the engine
    /// that plays the song.
    pub fn new(
        commands: mpsc::UnboundedSender<Command>,
        mut vms: watch::Receiver<JamVm>,
        dir: Option<PathBuf>,
        player: play::Player,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |this, cx| {
            while vms.changed().await.is_ok() {
                let v = vms.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_vm(v, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            commands,
            vm: JamVm::default(),
            src: None,
            song: None,
            song_id: None,
            focus: cx.focus_handle(),
            geo: Geo::default(),
            y0: 0.,
            sel: BTreeSet::new(),
            folders: BTreeSet::new(),
            drag: None,
            free: false,
            moved: false,
            transport: Transport::default(),
            cycle: None,
            cycle_on: false,
            follow: true,
            snap: true,
            head_was: None,
            ask: None,
            status: None,
            row: None,
            mark: None,
            lane: None,
            news_at: 0,
            hover: CursorStyle::Arrow,
            dir,
            peaks: HashMap::new(),
            bounds: Rc::new(Cell::new(Bounds::default())),
            on_export: None,
            player,
            rec: rec::Rec::default(),
        }
    }

    /// The control bar's Export… button calls this with the open song's id (Export's view is #1007's).
    pub fn set_on_export(&mut self, f: OnExport) {
        self.on_export = Some(f);
    }

    fn set_vm(&mut self, v: JamVm, cx: &mut Context<Self>) {
        let id = v.open.as_ref().map(|o| o.id.clone());
        if id != self.song_id {
            // another song: nothing of the last one's view carries over
            self.player.stop();
            self.rec_stopped();
            self.player.hold(id.is_some());
            self.song_id = id;
            self.sel.clear();
            self.folders.clear();
            self.transport = Transport::default();
            self.cycle = None;
            self.cycle_on = false;
            self.geo.x0 = 0.0;
            self.y0 = 0.;
            self.drag = None;
            self.mark = None;
            self.lane = None;
            self.news_at = 0;
        }
        let src = v.open.as_ref().and_then(|o| o.song.clone());
        if src.as_ref().map(Arc::as_ptr) != self.src.as_ref().map(Arc::as_ptr) {
            self.song = src.as_deref().map(|s| Rc::new(Song::from_json(s)));
            self.src = src;
            // a changed song may name files whose peaks have landed since
            self.peaks.retain(|_, p| p.is_some());
            if let Some(s) = &self.song {
                self.sel.retain(|k| s.find(k).is_some());
            }
        }
        self.vm = v;
        cx.notify();
    }

    /// What the core asks of the app for the jam room. A file transfer runs on a thread of its own (blocking HTTP),
    /// its answer goes back to the core, and the waveforms are looked for again: it wrote the peak file of what landed.
    pub fn event(&mut self, e: JamEvent, cx: &mut Context<Self>) {
        match e {
            JamEvent::Fetch { .. } | JamEvent::Upload { .. } => {
                let Some(dir) = self.dir.clone() else { return };
                let (tx, rx) = oneshot::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(pf_core::jam::net::answer(e, &dir));
                });
                let commands = self.commands.clone();
                cx.spawn(async move |this, cx| {
                    let Ok(Some(c)) = rx.await else { return };
                    let _ = commands.send(Command::Jam(c));
                    let _ = this.update(cx, |s, cx| {
                        s.peaks.retain(|_, p| p.is_some());
                        cx.notify();
                    });
                })
                .detach();
            }
            JamEvent::Engine(c) => self.player.plan(c),
            JamEvent::Layout(_) | JamEvent::Opened(_) => {}
        }
    }

    fn send(&self, c: JamCmd) {
        // the Store ends only when the app closes
        let _ = self.commands.send(Command::Jam(c));
    }

    fn ops(&self, mut ops: Vec<Value>) {
        match ops.len() {
            0 => {}
            1 => self.send(JamCmd::Op(ops.remove(0))),
            _ => self.send(JamCmd::Ops(ops)),
        }
    }

    /// The playhead: the engine's while it plays the song, else the clock's (no engine, or no device open).
    fn now(&self) -> f64 {
        self.player
            .playing_at()
            .filter(|_| self.transport.playing())
            .unwrap_or_else(|| self.transport.at(Instant::now(), self.loop_span()))
    }

    fn loop_span(&self) -> Option<(f64, f64)> {
        self.cycle.filter(|_| self.cycle_on)
    }

    fn seek(&mut self, to: f64) {
        self.transport.seek(to, Instant::now());
        if self.transport.playing() {
            self.player.seek(to.max(0.0));
        }
        self.head_was = None;
    }

    fn peaks(&mut self, blob: &str) -> Option<Arc<[i8]>> {
        if blob.is_empty() {
            return None;
        }
        if let Some(p) = self.peaks.get(blob) {
            return p.clone();
        }
        // shortcut: read on the UI thread (a peak file is ~0.4% of its audio); move it to the background executor if
        // songs with many long takes stutter on open.
        let p = self
            .dir
            .as_ref()
            .and_then(|d| peak_file(d, blob))
            .and_then(|f| std::fs::read(f).ok())
            .map(|b| b.into_iter().map(u8::cast_signed).collect::<Arc<[i8]>>());
        self.peaks.insert(blob.to_owned(), p.clone());
        p
    }

    fn set_size(&self, up: bool) {
        if let Some(size) = size_step(self.vm.layout.size, up) {
            self.send(JamCmd::Layout(Layout {
                size,
                ..self.vm.layout.clone()
            }));
        }
    }

    fn read_only(&self) -> bool {
        self.vm.open.as_ref().is_none_or(|o| o.offline)
    }

    // ---------- transport and keys

    fn play_stop(&mut self, cx: &mut Context<Self>) {
        let end = self.song.as_ref().map_or(0.0, |s| s.end());
        if self.transport.playing() {
            let at = self.now();
            self.transport.stop(Instant::now(), self.loop_span());
            self.transport.pos = at; // where the engine stopped
            self.player.stop(); // and ends a take
            self.rec_stopped();
        } else {
            self.transport.play(Instant::now(), end);
            self.player.cycle(self.loop_span());
            self.player.play(self.transport.pos);
            self.head_was = None;
        }
        cx.notify();
    }

    fn toggle_cycle(&mut self) {
        if self.cycle.is_none()
            && let Some(s) = &self.song
        {
            // the first Cycle: four bars from the playhead's
            let bar = s.bar();
            let a = (self.now() / bar).floor() * bar;
            self.cycle = Some((a, a + 4.0 * bar));
        }
        self.cycle_on = !self.cycle_on;
    }

    /// ← → and friends: the selection moves (Logic's nudge), or with none the playhead steps along the grid.
    fn by_beats(&mut self, beats: f64, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        if self.sel.is_empty() {
            let step = s.beat() * beats.abs();
            let at = self.now() / step;
            let to = if beats < 0.0 {
                (at - 1e-6).ceil() - 1.0
            } else {
                (at + 1e-6).floor() + 1.0
            };
            self.seek(to.max(0.0) * step);
        } else if !self.read_only() {
            self.ops(nudge_ops(&s, &self.sel, beats * s.beat()));
        }
        cx.notify();
    }

    fn bar_step(&mut self, fwd: bool, cx: &mut Context<Self>) {
        let bar = self.song.as_ref().map_or(RATE * 2.0, |s| s.bar());
        let at = self.now() / bar;
        let to = if fwd {
            (at + 1e-6).floor() + 1.0
        } else {
            ((at - 1e-6).ceil() - 1.0).max(0.0)
        };
        self.seek(to * bar);
        cx.notify();
    }

    /// Shift + ← → on a take folder's lane marks a swipe from the playhead, a beat a press.
    fn mark_by(&mut self, beats: f64, cx: &mut Context<Self>) -> bool {
        let (Some(s), Some((t, c, k))) = (self.song.clone(), self.lane) else {
            return false;
        };
        let from = self.now();
        let m = self.mark.filter(|m| (m.t, m.c, m.k) == (t, c, k)).unwrap_or(Mark {
            t,
            c,
            k,
            from,
            to: from,
        });
        let to = (m.to + beats * s.beat()).max(0.0);
        self.mark = Some(Mark { to, ..m });
        let (a, b) = (s.bar_beat(m.from.min(to)), s.bar_beat(m.from.max(to)));
        self.status = Some(format!(
            "Take {} marked from {}.{} to {}.{}: Enter makes it the comp.",
            k + 1,
            a.0,
            a.1,
            b.0,
            b.1
        ));
        cx.notify();
        true
    }

    fn zoom(&mut self, k: f64, cx: &mut Context<Self>) {
        // around the playhead when it's in view, else the middle
        let x = self.geo.x(self.now());
        let ax = if (0.0..=self.geo.width).contains(&x) {
            x
        } else {
            self.geo.width / 2.0
        };
        self.geo.zoom(k, ax);
        cx.notify();
    }

    /// Z: the selection, or the whole song, fills the view.
    fn fit(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let picked = model::picked(&s, &self.sel);
        let (a, b) = if picked.is_empty() {
            (0.0, s.end().max(s.bar() * 8.0))
        } else {
            (
                picked.iter().map(|(_, c)| c.start).fold(f64::INFINITY, f64::min),
                picked.iter().map(|(_, c)| c.end()).fold(0.0, f64::max),
            )
        };
        self.geo.fit(a, b);
        cx.notify();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let ops = delete_ops(&s, &self.sel);
        if !ops.is_empty() && !self.read_only() {
            self.ask = Some(Ask::Takes(ops));
            cx.notify();
        }
    }

    /// Enter: a marked swipe becomes the comp; on a lane, that whole take plays; else the playhead goes to the start
    /// (Logic's Return).
    fn enter(&mut self, cx: &mut Context<Self>) {
        let song = self.song.clone();
        match (self.mark.take(), self.lane, song) {
            (Some(m), _, Some(_)) => {
                let d = Drag::Swipe {
                    t: m.t,
                    c: m.c,
                    k: m.k,
                    x0: m.from,
                    x1: m.to,
                };
                self.finish(&d);
            }
            (None, Some((t, c, k)), Some(s)) => self.ops(lane_op(&s, t, c, k).into_iter().collect()),
            _ => self.seek(0.0),
        }
        cx.notify();
    }

    /// N or the "N new" button: the next change since you were here, selected under the playhead.
    fn next_change(&mut self, cx: &mut Context<Self>) {
        let Some(o) = &self.vm.open else { return };
        let Some(ch) = o.news.get(self.news_at % o.news.len().max(1)).cloned() else {
            return;
        };
        self.news_at += 1;
        self.seek(ch.at);
        self.sel = BTreeSet::from([ch.clip.to_string()]);
        self.geo.follow(None, ch.at);
        self.send(JamCmd::Seen { clip: ch.clip });
        cx.notify();
    }

    fn with_song(&mut self, f: impl FnOnce(&Song, &BTreeSet<String>, f64) -> Vec<Value>, cx: &mut Context<Self>) {
        if let Some(s) = self.song.clone().filter(|_| !self.read_only()) {
            let ops = f(&s, &self.sel, self.now());
            self.ops(ops);
            cx.notify();
        }
    }

    // ---------- the pointer

    /// The pointer from the lanes' top-left (the ruler's top).
    fn local(&self, p: gpui::Point<Pixels>) -> (f64, f32) {
        let b = self.bounds.get();
        (f64::from(f32::from(p.x - b.origin.x)), f32::from(p.y - b.origin.y))
    }

    #[allow(clippy::too_many_lines)] // one match over what was pressed
    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(s) = self.song.clone() else { return };
        let (x, y) = self.local(e.position);
        let rows = rows(&s, self.vm.layout.size, &self.folders);
        let add = e.modifiers.shift || e.modifiers.secondary(cx);
        self.free = e.modifiers.alt || e.modifiers.shift;
        self.moved = false;
        self.status = None;
        let ro = self.read_only();
        self.drag = match hit(&s, &self.geo, &rows, &self.folders, x, y, self.y0) {
            Hit::Cycle(at) => {
                let near = |p: f64| (self.geo.x(p) - x).abs() < 6.0;
                let mode = match self.cycle {
                    Some((a, _)) if near(a) => CycleMode::Start,
                    Some((_, b)) if near(b) => CycleMode::End,
                    Some((a, b)) if (a..b).contains(&at) => CycleMode::Move,
                    _ => CycleMode::Draw,
                };
                Some(Drag::Cycle {
                    mode,
                    from: at,
                    was: self.cycle,
                    now: at,
                })
            }
            Hit::Ruler(at) => {
                self.seek(at.max(0.0));
                Some(Drag::Scrub)
            }
            Hit::Region { t, c, part } => {
                let clip = &s.tracks[t].clips[c];
                let key = clip.key.clone();
                if add {
                    if !self.sel.remove(&key) {
                        self.sel.insert(key.clone());
                    }
                } else if !self.sel.contains(&key) {
                    self.sel = BTreeSet::from([key.clone()]);
                }
                if self
                    .vm
                    .open
                    .as_ref()
                    .is_some_and(|o| o.news.iter().any(|n| n.clip == clip.id))
                {
                    self.send(JamCmd::Seen { clip: clip.id.clone() });
                }
                match part {
                    Part::Fold => {
                        if !self.folders.remove(&key) {
                            self.folders.insert(key);
                        }
                        None
                    }
                    _ if ro || add => None,
                    Part::Body => {
                        let picks = s
                            .clips()
                            .filter(|(_, _, c)| self.sel.contains(&c.key))
                            .map(|(t, c, cl)| (t, c, cl.start))
                            .collect();
                        Some(Drag::Move {
                            picks,
                            from: self.geo.at(x),
                            by: 0.0,
                        })
                    }
                    Part::TrimStart | Part::TrimEnd => Some(Drag::Trim {
                        t,
                        c,
                        edge: if part == Part::TrimStart {
                            Edge::Start
                        } else {
                            Edge::End
                        },
                        to: self.geo.at(x),
                    }),
                    Part::FadeIn | Part::FadeOut => Some(Drag::Fade {
                        t,
                        c,
                        out: part == Part::FadeOut,
                        to: self.geo.at(x),
                    }),
                }
            }
            Hit::Lane { t, c, k, head } => {
                self.lane = Some((t, c, k));
                self.mark = None;
                if ro {
                    None
                } else if head {
                    self.ops(lane_op(&s, t, c, k).into_iter().collect());
                    None
                } else {
                    let at = self.geo.at(x);
                    Some(Drag::Swipe {
                        t,
                        c,
                        k,
                        x0: at,
                        x1: at,
                    })
                }
            }
            Hit::Empty { .. } | Hit::Below => {
                // an empty lane: the selection clears and the playhead goes there (today's)
                self.sel.clear();
                self.lane = None;
                self.seek(self.geo.at(x).max(0.0));
                None
            }
        };
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let (x, y) = self.local(e.position);
        let at = self.geo.at(x);
        let Some(d) = &mut self.drag else {
            // the pointer's shape says what a press would do there
            let rows = rows(&s, self.vm.layout.size, &self.folders);
            let style = match hit(&s, &self.geo, &rows, &self.folders, x, y, self.y0) {
                _ if x < 0.0 || y < 0.0 || x > self.geo.width => CursorStyle::Arrow,
                Hit::Region {
                    part: Part::TrimStart | Part::TrimEnd,
                    ..
                } => CursorStyle::ResizeLeftRight,
                Hit::Region {
                    part: Part::FadeIn | Part::FadeOut,
                    ..
                } => CursorStyle::Crosshair,
                Hit::Lane { head: false, .. } => CursorStyle::IBeam,
                Hit::Region { .. } | Hit::Lane { .. } => CursorStyle::PointingHand,
                _ => CursorStyle::Arrow,
            };
            if style != self.hover {
                self.hover = style;
                cx.notify();
            }
            return;
        };
        if e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        self.moved = true;
        self.free = e.modifiers.alt || e.modifiers.shift;
        match d {
            Drag::Move { from, by, .. } => *by = at - *from,
            Drag::Trim { to, .. } | Drag::Fade { to, .. } => *to = at,
            Drag::Swipe { x1, .. } => *x1 = at,
            Drag::Cycle { now, .. } => *now = at,
            Drag::Scrub => self.seek(at),
        }
        // a drag past the edge scrolls the view
        if x > self.geo.width - 8.0 {
            self.geo.scroll(12.0);
        } else if x < 8.0 && self.geo.x0 > 0.0 {
            self.geo.scroll(-12.0);
        }
        cx.notify();
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.drag.take() else { return };
        if let Drag::Cycle { mode, from, was, now } = d {
            if !self.moved && mode != CycleMode::Draw {
                // a click on the brace toggles Cycle
                self.cycle_on = !self.cycle_on;
            } else if let Some(s) = self.song.clone().filter(|_| self.moved) {
                self.cycle = Some(cycle_after(&s, mode, from, was, now));
                self.cycle_on = true;
            }
        } else if self.moved {
            self.finish(&d);
        }
        cx.notify();
    }

    fn finish(&mut self, d: &Drag) {
        let Some(s) = self.song.clone() else { return };
        match ops_of(&s, d, self.free || !self.snap) {
            Ok(ops) => self.ops(ops),
            Err(e) => self.status = Some(e),
        }
    }

    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(20.));
        let (dx, dy) = (f64::from(f32::from(d.x)), f32::from(d.y));
        let (x, _) = self.local(e.position);
        if e.modifiers.secondary(cx) || e.modifiers.control {
            // Ctrl/⌘ + wheel (a trackpad's pinch) zooms around the pointer
            self.geo.zoom((f64::from(dy) * 0.004).exp(), x);
        } else if e.modifiers.alt {
            if dy.abs() > 0.5 {
                self.set_size(dy > 0.0);
            }
        } else if e.modifiers.shift && dx == 0.0 {
            self.geo.scroll(-f64::from(dy));
        } else {
            self.geo.scroll(-dx);
            let total = self.song.as_ref().map_or(0.0, |s| {
                rows(s, self.vm.layout.size, &self.folders)
                    .last()
                    .map_or(0.0, |r| r.y + r.h)
            });
            let view = f32::from(self.bounds.get().size.height) - RULER_H;
            self.y0 = (self.y0 - dy).clamp(0.0, (total - view + 40.0).max(0.0));
        }
        cx.notify();
    }
}

impl Focusable for JamView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A small labelled button a screen reader can find and press; `tip` is its name (with its key).
fn btn(id: impl Into<gpui::ElementId>, label: impl Into<SharedString>, tip: &str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(SharedString::from(tip.to_owned()))
        .focusable()
        .tab_stop(true)
        .px_2()
        .py_0p5()
        .rounded_sm()
        .bg(rgb(LINE))
        .hover(|s| s.bg(rgb(0x0058_5b70)))
        .child(label.into())
}

/// A mode lamp (Cycle, Catch, Snap, a track's M): lit while on.
fn lamp(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    tip: &str,
    on: bool,
    lit: u32,
) -> gpui::Stateful<gpui::Div> {
    btn(id, label, tip)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .when(on, |d| d.bg(rgb(lit)).text_color(rgb(BG)))
}

type Step = fn(&Song, &BTreeSet<String>, f64) -> Vec<Value>;

impl JamView {
    fn render_list(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let labels: Vec<SharedString> = self
            .vm
            .songs
            .iter()
            .map(|r| {
                let tracks = if r.tracks == 1 {
                    "1 track".to_owned()
                } else {
                    format!("{} tracks", r.tracks)
                };
                let new = if r.news { " · ● new" } else { "" };
                let kept = if r.kept { " · on this device" } else { "" };
                format!("{} — {} · {tracks}{new}{kept}", r.name, r.by).into()
            })
            .collect();
        let row = self.row.filter(|r| *r < labels.len());
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        let songs = crate::widgets::list_picking(
            "jam-songs",
            "Songs",
            &labels,
            row,
            move |i, _, cx| {
                t1.update(cx, |s, cx| {
                    s.row = Some(i);
                    cx.notify();
                })
                .ok();
            },
            Some(move |i: usize, _: &mut Window, cx: &mut App| {
                t2.update(cx, |s, _| {
                    if let Some(r) = s.vm.songs.get(i) {
                        s.send(JamCmd::Open(r.id.clone()));
                    }
                })
                .ok();
            }),
        );
        let picked = row.and_then(|r| self.vm.songs.get(r)).map(|r| r.id.clone());
        let mut bar =
            div().flex().gap_2().child(
                btn("jam-new", "+ New song", "New song").on_click(cx.listener(|s, _, _, _| {
                    s.send(JamCmd::New {
                        name: None,
                        bpm: None,
                        beats: None,
                    });
                })),
            );
        if let Some(id) = picked {
            let (a, b) = (id.clone(), id);
            bar = bar
                .child(
                    btn("jam-dup", "Duplicate", "Duplicate song").on_click(cx.listener(move |s, _, _, _| {
                        s.send(JamCmd::Dup(a.clone()));
                    })),
                )
                .child(
                    btn("jam-del-song", "Delete…", "Delete song").on_click(cx.listener(move |s, _, _, cx| {
                        s.ask = Some(Ask::Song(b.clone()));
                        cx.notify();
                    })),
                );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .size_full()
            .child(div().text_size(px(18.)).child("Jam room"))
            .child(bar)
            .child(if labels.is_empty() {
                div()
                    .text_color(rgb(MUTED))
                    .child("No songs yet. + New song starts one.")
                    .into_any_element()
            } else {
                songs.into_any_element()
            })
            .children(self.render_ask(cx))
            .children(self.render_status())
    }

    fn render_status(&self) -> Option<gpui::Stateful<gpui::Div>> {
        let o = self.vm.open.as_ref();
        let mut lines: Vec<String> = Vec::new();
        lines.extend(self.status.clone());
        lines.extend(self.vm.status.clone());
        if o.is_some_and(|o| o.offline) {
            lines.push("Offline: edits wait for the room.".into());
        }
        for l in o.map_or(&[][..], |o| o.locks.as_slice()) {
            if !l.mine {
                lines.push(format!("{} is recording.", l.name));
            }
        }
        (!lines.is_empty()).then(|| {
            div()
                .id("jam-status")
                .role(Role::Status)
                .px_2()
                .text_color(rgb(MUTED))
                .child(lines.join("  ·  "))
        })
    }

    fn render_ask(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let q = match self.ask.as_ref()? {
            Ask::Takes(ops) if ops.len() == 1 => "Delete this take for everyone?".to_owned(),
            Ask::Takes(ops) => format!("Delete these {} takes for everyone?", ops.len()),
            Ask::Song(_) => "Delete this song for everyone? Its takes and its chat go too.".to_owned(),
        };
        Some(
            div()
                .flex()
                .gap_2()
                .items_center()
                .p_2()
                .bg(rgb(PANEL))
                .child(div().id("jam-ask").role(Role::Alert).child(q))
                .child(
                    btn("jam-ask-cancel", "Cancel", "Cancel").on_click(cx.listener(|s, _, _, cx| {
                        s.ask = None;
                        cx.notify();
                    })),
                )
                .child(
                    btn("jam-ask-ok", "Delete", "Delete")
                        .bg(rgb(0x00d2_0f39))
                        .on_click(cx.listener(|s, _, _, cx| {
                            match s.ask.take() {
                                Some(Ask::Takes(ops)) => {
                                    s.sel.clear();
                                    s.ops(ops);
                                }
                                Some(Ask::Song(id)) => s.send(JamCmd::Delete(id)),
                                None => {}
                            }
                            cx.notify();
                        })),
                ),
        )
    }

    #[allow(clippy::too_many_lines)] // the control bar: one flat row
    fn render_bar(&self, s: &Song, pos: f64, cx: &mut Context<Self>) -> gpui::Div {
        let (bar, beat, sub) = s.bar_beat(pos);
        let open = self.vm.open.as_ref();
        let (can_undo, can_redo, pending) = open.map_or((false, false, 0), |o| (o.can_undo, o.can_redo, o.pending));
        let playing = self.transport.playing();
        let news = open.map_or(0, |o| o.news.len());
        let lcd = div()
            .id("jam-lcd")
            .role(Role::Status)
            .aria_label(SharedString::from(format!("Bar {bar}, beat {beat}")))
            .flex()
            .gap_3()
            .px_3()
            .py_0p5()
            .rounded_md()
            .bg(rgb(0x0011_111b))
            .text_color(rgb(0x00a6_e3a1))
            .child(format!("{bar}.{beat}.{sub}"))
            .child(clock(pos))
            .child(format!("{} BPM", s.bpm))
            .child(format!("{}/4", s.beats));
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .bg(rgb(PANEL))
            .child(
                btn("jam-close", "‹ Songs", "Back to the songs").on_click(cx.listener(|s, _, _, _| {
                    s.transport.stop(Instant::now(), None);
                    s.player.stop();
                    s.rec_stopped();
                    s.send(JamCmd::Close);
                })),
            )
            .child(div().text_size(px(15.)).child(s.name.clone()))
            .child(
                btn("jam-start", "⏮", "Go to the start (Home)").on_click(cx.listener(|s, _, _, cx| {
                    s.seek(0.0);
                    cx.notify();
                })),
            )
            .child(
                btn(
                    "jam-play",
                    if playing { "■ Stop" } else { "▶ Play" },
                    "Play or stop (Space)",
                )
                .aria_toggled(if playing { Toggled::True } else { Toggled::False })
                .on_click(cx.listener(|s, _, _, cx| s.play_stop(cx))),
            )
            .children(self.render_rec(cx))
            .child(lcd)
            .child(
                lamp("jam-cycle", "Cycle", "Cycle (C)", self.cycle_on, CYCLE).on_click(cx.listener(|s, _, _, cx| {
                    s.toggle_cycle();
                    cx.notify();
                })),
            )
            .child(
                lamp("jam-follow", "Catch", "Follow the playhead", self.follow, LIT).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.follow = !s.follow;
                        cx.notify();
                    },
                )),
            )
            .child(
                lamp("jam-snap", "Snap", "Snap to beats (Alt or Shift: free)", self.snap, LIT).on_click(cx.listener(
                    |s, _, _, cx| {
                        s.snap = !s.snap;
                        cx.notify();
                    },
                )),
            )
            .child(
                btn("jam-zoom-out", "−", "Zoom out (Ctrl/⌘ + ←)")
                    .on_click(cx.listener(|s, _, _, cx| s.zoom(1.0 / 1.5, cx))),
            )
            .child(btn("jam-zoom-in", "+", "Zoom in (Ctrl/⌘ + →)").on_click(cx.listener(|s, _, _, cx| s.zoom(1.5, cx))))
            .child(btn("jam-fit", "Fit", "Zoom to fit (Z)").on_click(cx.listener(|s, _, _, cx| s.fit(cx))))
            .child(
                btn("jam-undo", "↶", "Undo (Ctrl/⌘ + Z)")
                    .when(!can_undo, |d| d.opacity(0.4))
                    .on_click(cx.listener(|s, _, _, _| s.send(JamCmd::Undo))),
            )
            .child(
                btn("jam-redo", "↷", "Redo (Ctrl/⌘ + Shift + Z)")
                    .when(!can_redo, |d| d.opacity(0.4))
                    .on_click(cx.listener(|s, _, _, _| s.send(JamCmd::Redo))),
            );
        if let Some(f) = self.on_export.clone() {
            let id = s.id.clone();
            row = row.child(btn("jam-export", "Export…", "Export the song").on_click(move |_, w, cx| f(&id, w, cx)));
        }
        if news > 0 {
            row = row.child(
                btn(
                    "jam-news",
                    format!("{news} new"),
                    "Step through what changed since you were here (N)",
                )
                .on_click(cx.listener(|s, _, _, cx| s.next_change(cx))),
            );
        }
        if pending > 0 {
            row = row.child(div().text_color(rgb(MUTED)).child("Saving…"));
        }
        row
    }

    /// The selection's tools on one row (Logic's region inspector): gain, fades, split, join, delete.
    fn render_region_bar(&self, s: &Song, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.read_only() {
            return None;
        }
        let picked = model::picked(s, &self.sel);
        let (_, first) = picked.first()?;
        let step = |id: &'static str, label: &'static str, tip: &'static str, f: Step| {
            btn(id, label, tip).on_click(cx.listener(move |this, _, _, cx| this.with_song(f, cx)))
        };
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .bg(rgb(PANEL))
                .child(div().text_color(rgb(MUTED)).child(if picked.len() == 1 {
                    format!("Take by {}", first.by)
                } else {
                    format!("{} takes", picked.len())
                }))
                .child(
                    div()
                        .id("jam-gain")
                        .role(Role::Status)
                        .child(format!("Gain {:+.1} dB", first.db())),
                )
                .child(step(
                    "jam-gain-down",
                    "−1 dB",
                    "Gain down 1 dB (Alt + ↓)",
                    |s, sel, _| gain_ops(s, sel, Some(-1.0)),
                ))
                .child(step("jam-gain-up", "+1 dB", "Gain up 1 dB (Alt + ↑)", |s, sel, _| {
                    gain_ops(s, sel, Some(1.0))
                }))
                .child(step("jam-gain-0", "0 dB", "Gain back to 0 dB", |s, sel, _| {
                    gain_ops(s, sel, None)
                }))
                .child(div().text_color(rgb(MUTED)).child("Fade in"))
                .child(step("jam-fi-down", "−", "Shorter fade in", |s, sel, _| {
                    fade_ops(s, sel, false, -s.beat() / 4.0)
                }))
                .child(step("jam-fi-up", "+", "Longer fade in", |s, sel, _| {
                    fade_ops(s, sel, false, s.beat() / 4.0)
                }))
                .child(div().text_color(rgb(MUTED)).child("Fade out"))
                .child(step("jam-fo-down", "−", "Shorter fade out", |s, sel, _| {
                    fade_ops(s, sel, true, -s.beat() / 4.0)
                }))
                .child(step("jam-fo-up", "+", "Longer fade out", |s, sel, _| {
                    fade_ops(s, sel, true, s.beat() / 4.0)
                }))
                .child(step(
                    "jam-split",
                    "Split",
                    "Split at the playhead (S, Ctrl/⌘ + T)",
                    split_ops,
                ))
                .child(step(
                    "jam-join",
                    "Join",
                    "Join with the next part (Ctrl/⌘ + J)",
                    |s, sel, _| join_ops(s, sel),
                ))
                .child(
                    btn("jam-delete", "Delete…", "Delete (Delete)")
                        .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                ),
        )
    }

    fn render_heads(&self, s: &Song, rows: &[Row], cx: &mut Context<Self>) -> gpui::Div {
        let mut col = div().relative().overflow_hidden().flex_1().min_h(px(0.));
        let view_h = f32::from(self.bounds.get().size.height);
        let ro = self.read_only();
        for (i, (t, r)) in s.tracks.iter().zip(rows).enumerate() {
            let top = r.y - self.y0;
            if top + r.h < 0. || top > view_h {
                continue;
            }
            let op = mute_op(t);
            let who = if t.by.is_empty() {
                String::new()
            } else {
                format!(" · {}", t.by)
            };
            let mute = lamp(
                ("jam-mute", i),
                "M",
                &format!("Mute {} for everyone", t.name),
                t.mute,
                LIT,
            )
            .w(px(24.))
            .when(!ro, |d| {
                d.on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::Op(op.clone()))))
            });
            col = col.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(top))
                    .w_full()
                    .h(px(r.base))
                    .flex()
                    .gap_2()
                    .p_1()
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(PANEL))
                    .child(div().w(px(5.)).h_full().rounded_sm().bg(rgb(color_of(t))))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .flex_1()
                            .min_w(px(0.))
                            .child(
                                div()
                                    .flex()
                                    .overflow_hidden()
                                    .child(div().child(t.name.clone()))
                                    .child(div().text_color(rgb(MUTED)).child(who)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(mute)
                                    .children(self.track_arm(t, i, cx))
                                    .when(t.instrument, |d| {
                                        d.child(div().text_color(rgb(MUTED)).child("instrument"))
                                    }),
                            ),
                    ),
            );
        }
        col
    }

    /// Text over the canvas: bar numbers, region and lane names, tags. Each region is an accessible item.
    fn render_labels(&self, s: &Song, rows: &[Row]) -> Vec<gpui::AnyElement> {
        let g = self.geo;
        let mut out: Vec<gpui::AnyElement> = ticks(s, &g)
            .into_iter()
            .filter_map(|(p, label, _)| {
                Some(
                    div()
                        .absolute()
                        .left(px(g.x(p) as f32 + 3.))
                        .top(px(CYCLE_H + 1.))
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .child(label?.to_string())
                        .into_any_element(),
                )
            })
            .collect();
        let news = self.vm.open.as_ref().map_or(&[][..], |o| o.news.as_slice());
        let view_h = f32::from(self.bounds.get().size.height);
        for (t, r) in s.tracks.iter().zip(rows) {
            let top = RULER_H + r.y - self.y0;
            if top + r.h < RULER_H || top > view_h {
                continue;
            }
            for c in &t.clips {
                let (x0, x1) = (g.x(c.start), g.x(c.end()));
                if x1 < 0.0 || x0 > g.width {
                    continue;
                }
                let sel = self.sel.contains(&c.key);
                let (bar, beat, _) = s.bar_beat(c.start);
                let open = self.folders.contains(&c.key);
                let mut name = if c.lanes.len() > 1 {
                    format!("{} {} takes · {}", if open { "▾" } else { "▸" }, c.lanes.len(), c.by)
                } else {
                    format!("{} · {}", t.name, c.by)
                };
                if c.gain != 1.0 {
                    let _ = write!(name, "  {:+.1} dB", c.db());
                }
                if let Some(n) = news.iter().find(|n| n.clip == c.id) {
                    let _ = match (&n.by, n.new) {
                        (Some(by), true) => write!(name, "  new · {by}"),
                        (None, true) => write!(name, "  new"),
                        _ => write!(name, "  ●"),
                    };
                }
                let left = x0.max(0.0) as f32;
                out.push(
                    div()
                        .absolute()
                        .left(px(left + 3.))
                        .top(px(top + 1.))
                        .w(px(((x1.min(g.width) - x0.max(0.0)) as f32 - 6.).max(0.)))
                        .h(px(NAME_H - 2.))
                        .overflow_hidden()
                        .text_size(px(11.))
                        .text_color(rgb(BG))
                        .id(SharedString::from(format!("jam-take-{}", c.key)))
                        .role(Role::ListItem)
                        .aria_label(SharedString::from(format!(
                            "Take by {} at bar {bar} beat {beat}{}",
                            c.by,
                            if sel { ", selected" } else { "" }
                        )))
                        .aria_selected(sel)
                        .child(name)
                        .into_any_element(),
                );
                if open && c.lanes.len() > 1 {
                    for (row, k) in (0..c.lanes.len()).rev().enumerate() {
                        out.push(
                            div()
                                .absolute()
                                .left(px(left + 3.))
                                .top(px(top + r.base + row as f32 * LANE_H + 1.))
                                .text_size(px(11.))
                                .child(format!("Take {} · {}", k + 1, c.lanes[k].by))
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        out
    }
}

/// What the canvas paints, taken by value (it runs after render).
struct Paint {
    song: Rc<Song>,
    geo: Geo,
    rows: Vec<Row>,
    y0: f32,
    sel: BTreeSet<String>,
    folders: BTreeSet<String>,
    cycle: Option<(f64, f64)>,
    cycle_on: bool,
    head: f64,
    swipe: Option<(usize, usize, usize, f64, f64)>,
    peaks: HashMap<String, Arc<[i8]>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

/// A rectangle in the canvas: from its origin, in pixels.
#[derive(Clone, Copy)]
struct Area(gpui::Point<Pixels>);

impl Area {
    fn r(self, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(self.0.x + px(x), self.0.y + px(y)), size(px(w), px(h)))
    }
}

#[allow(clippy::too_many_lines)] // the whole tracks area, back to front
fn paint(b: Bounds<Pixels>, p: &Paint, window: &mut Window) {
    p.bounds.set(b);
    let a = Area(b.origin);
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let g = p.geo;
    let mut q = |r: Bounds<Pixels>, c: Rgba| window.paint_quad(fill(r, c));
    q(a.r(0., 0., w, h), rgb(BG));
    q(a.r(0., 0., w, CYCLE_H), rgb(0x0018_1825));
    q(a.r(0., CYCLE_H, w, RULER_H - CYCLE_H), rgb(PANEL));
    // the grid: bars across the tracks, beats in the ruler
    for (s, _, on_bar) in ticks(&p.song, &g) {
        let x = g.x(s) as f32;
        if on_bar {
            q(a.r(x, RULER_H, 1., h - RULER_H), alpha(LINE, 0.7));
            q(a.r(x, CYCLE_H, 1., RULER_H - CYCLE_H), rgb(MUTED));
        } else {
            q(a.r(x, RULER_H - 6., 1., 6.), rgb(LINE));
        }
    }
    if let Some((c0, c1)) = p.cycle {
        let (xa, xb) = (g.x(c0) as f32, g.x(c1) as f32);
        q(
            a.r(xa, 2., xb - xa, CYCLE_H - 4.),
            if p.cycle_on { rgb(CYCLE) } else { rgb(0x0058_5b70) },
        );
        if p.cycle_on {
            q(a.r(xa, RULER_H, xb - xa, h - RULER_H), alpha(CYCLE, 0.06));
        }
    }
    for (ti, (t, r)) in p.song.tracks.iter().zip(&p.rows).enumerate() {
        let top = RULER_H + r.y - p.y0;
        if top + r.h < RULER_H || top > h {
            continue;
        }
        q(a.r(0., top + r.h - 1., w, 1.), rgb(LINE));
        let hue = color_of(t);
        for (ci, c) in t.clips.iter().enumerate() {
            let (x0, x1) = (g.x(c.start), g.x(c.end()));
            if x1 < 0.0 || x0 > g.width {
                continue;
            }
            let span = (x0.max(0.0) as f32, x1.min(g.width) as f32);
            let (l, rr) = span;
            let bh = r.base - 3.;
            q(
                a.r(l, top + 1., rr - l, bh),
                alpha(hue, if t.mute { 0.25 } else { 0.45 }),
            );
            q(a.r(l, top + 1., rr - l, NAME_H), alpha(hue, 0.95));
            let body = (top + 1. + NAME_H, bh - NAME_H);
            wave(&mut q, a, p, c, None, span, body);
            fades(&mut q, a, &g, c, span, body);
            if p.sel.contains(&c.key) {
                frame(&mut q, a.r(l, top + 1., rr - l, bh));
            }
            if !p.folders.contains(&c.key) || c.lanes.len() < 2 {
                continue;
            }
            for (row, k) in (0..c.lanes.len()).rev().enumerate() {
                let ly = top + r.base + row as f32 * LANE_H;
                q(a.r(l, ly, rr - l, LANE_H - 1.), rgb(0x0024_2436));
                // the comp lit on each lane: where this pass plays
                for x in (l as i32)..(rr as i32) {
                    if c.lane_at(g.at(f64::from(x)) - c.start) == Some(k) {
                        q(a.r(x as f32, ly, 1., LANE_H - 1.), alpha(hue, 0.35));
                    }
                }
                wave(&mut q, a, p, c, Some(k), span, (ly + 12., LANE_H - 14.));
                if let Some((st, sc, sk, s0, s1)) = p.swipe
                    && (st, sc, sk) == (ti, ci, k)
                {
                    let (xa, xb) = (g.x(s0.min(s1)) as f32, g.x(s0.max(s1)) as f32);
                    q(a.r(xa, ly, xb - xa, LANE_H - 1.), alpha(LIT, 0.35));
                }
            }
        }
    }
    let x = g.x(p.head) as f32;
    if (0.0..=w).contains(&x) {
        q(a.r(x, 0., 1.5, h), rgb(HEAD));
    }
}

fn frame(q: &mut impl FnMut(Bounds<Pixels>, Rgba), r: Bounds<Pixels>) {
    let (o, s) = (r.origin, r.size);
    let white = rgb(0x00ff_ffff);
    q(Bounds::new(o, size(s.width, px(2.))), white);
    q(
        Bounds::new(point(o.x, o.y + s.height - px(2.)), size(s.width, px(2.))),
        white,
    );
    q(Bounds::new(o, size(px(2.), s.height)), white);
    q(
        Bounds::new(point(o.x + s.width - px(2.), o.y), size(px(2.), s.height)),
        white,
    );
}

/// Region `c`'s waveform (or its lane `k`'s) in pixel columns `[l, r)`, scaled by the region's gain.
fn wave(
    q: &mut impl FnMut(Bounds<Pixels>, Rgba),
    a: Area,
    p: &Paint,
    c: &Clip,
    lane: Option<usize>,
    (l, r): (f32, f32),
    (y, hh): (f32, f32),
) {
    let g = p.geo;
    let mid = y + hh / 2.;
    let gain = c.gain as f32;
    for x in (l as i32)..(r as i32) {
        let (u0, u1) = (g.at(f64::from(x)) - c.start, g.at(f64::from(x + 1)) - c.start);
        let (blob, off) = match lane.and_then(|k| c.lanes.get(k)) {
            // a lane plays its own file: file sample = timeline − lane start + lane in
            Some(ln) => (&ln.blob, ln.at - ln.start + c.start),
            None => match c.segs.iter().find(|s| u0 >= s.from && u0 < s.to) {
                Some(s) => (&s.blob, s.off),
                None => continue,
            },
        };
        let Some((lo, hi)) = p.peaks.get(blob).and_then(|pk| peak_span(pk, u0 + off, u1 + off)) else {
            continue;
        };
        let top = (f32::from(hi) / 127. * gain).clamp(-1., 1.);
        let bot = (f32::from(lo) / 127. * gain).clamp(-1., 1.);
        let (y0, y1) = (mid - top * hh / 2., mid - bot * hh / 2.);
        q(a.r(x as f32, y0, 1., (y1 - y0).max(1.)), alpha(BG, 0.75));
    }
}

/// The fades: a shade over the region where its level is below full (linear ramps, as the engine plays them).
fn fades(
    q: &mut impl FnMut(Bounds<Pixels>, Rgba),
    a: Area,
    g: &Geo,
    c: &Clip,
    (l, r): (f32, f32),
    (y, hh): (f32, f32),
) {
    if c.fade_in <= 0.0 && c.fade_out <= 0.0 {
        return;
    }
    for x in (l as i32)..(r as i32) {
        let u = g.at(f64::from(x) + 0.5) - c.start;
        let k_in = if c.fade_in > 0.0 { (u / c.fade_in).min(1.0) } else { 1.0 };
        let k_out = if c.fade_out > 0.0 {
            ((c.length - u) / c.fade_out).min(1.0)
        } else {
            1.0
        };
        let k = k_in.min(k_out).clamp(0.0, 1.0) as f32;
        if k < 1.0 {
            q(a.r(x as f32, y, 1., hh * (1. - k)), alpha(BG, 0.55));
        }
    }
}

impl JamView {
    /// Every key's action, on the jam room's root.
    fn keyed(root: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        root.on_action(cx.listener(|s, _: &PlayStop, _, cx| s.play_stop(cx)))
            .on_action(cx.listener(|s, _: &Record, _, cx| s.record(cx)))
            .on_action(cx.listener(|s, _: &Enter, _, cx| s.enter(cx)))
            .on_action(cx.listener(|s, _: &ToStart, _, cx| {
                s.seek(0.0);
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &ToggleCycle, _, cx| {
                s.toggle_cycle();
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &BarBack, _, cx| s.bar_step(false, cx)))
            .on_action(cx.listener(|s, _: &BarFwd, _, cx| s.bar_step(true, cx)))
            .on_action(cx.listener(|s, _: &Back, _, cx| s.by_beats(-1.0, cx)))
            .on_action(cx.listener(|s, _: &Fwd, _, cx| s.by_beats(1.0, cx)))
            .on_action(cx.listener(|s, _: &BackBar, _, cx| {
                if !s.mark_by(-1.0, cx) {
                    let beats = s.song.as_ref().map_or(4.0, |s| s.beats);
                    s.by_beats(-beats, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &FwdBar, _, cx| {
                if !s.mark_by(1.0, cx) {
                    let beats = s.song.as_ref().map_or(4.0, |s| s.beats);
                    s.by_beats(beats, cx);
                }
            }))
            .on_action(cx.listener(|s, _: &BackFine, _, cx| {
                let beat = s.song.as_ref().map_or(RATE / 2.0, |s| s.beat());
                s.by_beats(-RATE / 100.0 / beat, cx);
            }))
            .on_action(cx.listener(|s, _: &FwdFine, _, cx| {
                let beat = s.song.as_ref().map_or(RATE / 2.0, |s| s.beat());
                s.by_beats(RATE / 100.0 / beat, cx);
            }))
            .on_action(cx.listener(|s, _: &ZoomIn, _, cx| s.zoom(1.5, cx)))
            .on_action(cx.listener(|s, _: &ZoomOut, _, cx| s.zoom(1.0 / 1.5, cx)))
            .on_action(cx.listener(|s, _: &Fit, _, cx| s.fit(cx)))
            .on_action(cx.listener(|s, _: &Split, _, cx| s.with_song(split_ops, cx)))
            .on_action(cx.listener(|s, _: &Join, _, cx| s.with_song(|s, sel, _| join_ops(s, sel), cx)))
            .on_action(cx.listener(|s, _: &Delete, _, cx| s.delete(cx)))
            .on_action(cx.listener(|s, _: &Undo, _, _| s.send(JamCmd::Undo)))
            .on_action(cx.listener(|s, _: &Redo, _, _| s.send(JamCmd::Redo)))
            .on_action(cx.listener(|s, _: &Escape, _, cx| {
                // one thing a press: a drag, a mark, a question, then the selection
                if s.drag.take().is_none() && s.mark.take().is_none() && s.ask.take().is_none() {
                    s.sel.clear();
                    s.lane = None;
                }
                s.status = None;
                cx.notify();
            }))
            .on_action(cx.listener(|s, _: &SelectAll, _, cx| {
                if let Some(song) = &s.song {
                    s.sel = song.clips().map(|(_, _, c)| c.key.clone()).collect();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|s, _: &GainUp, _, cx| s.with_song(|s, sel, _| gain_ops(s, sel, Some(1.0)), cx)))
            .on_action(cx.listener(|s, _: &GainDown, _, cx| {
                s.with_song(|s, sel, _| gain_ops(s, sel, Some(-1.0)), cx);
            }))
            .on_action(cx.listener(|s, _: &NextChange, _, cx| s.next_change(cx)))
            .on_action(cx.listener(|s, _: &Taller, _, _| s.set_size(true)))
            .on_action(cx.listener(|s, _: &Shorter, _, _| s.set_size(false)))
    }
}

impl Render for JamView {
    #[allow(clippy::too_many_lines)] // one element tree, built top to bottom
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // the cycle moves from many places (its brace, C, a drag): the engine hears each change once, from here
        self.player.cycle(self.loop_span());
        self.sync_click();
        let root = div()
            .id("jam")
            .key_context("Jam")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up));
        let root = Self::keyed(root, cx);

        let Some(song) = self.song.clone().filter(|_| self.vm.open.is_some()) else {
            if self.vm.open.is_some() {
                return root
                    .child(div().p_3().child("Opening the song…"))
                    .children(self.render_status());
            }
            let list = self.render_list(cx);
            return root.child(list);
        };

        // the lanes' width as last painted
        let w = f64::from(f32::from(self.bounds.get().size.width));
        if w > 0.0 {
            self.geo.width = w;
        }
        let pos = self.now();
        if self.transport.playing() {
            if self.follow && self.drag.is_none() {
                self.geo.follow(self.head_was, pos);
            }
            self.head_was = Some(pos);
            window.request_animation_frame();
        }
        let shown = match &self.drag {
            Some(d) => preview(&song, d, self.free || !self.snap).map_or_else(|| song.clone(), Rc::new),
            None => song,
        };
        let cycle = match &self.drag {
            Some(Drag::Cycle { mode, from, was, now }) if self.moved => {
                Some(cycle_after(&shown, *mode, *from, *was, *now))
            }
            _ => self.cycle,
        };
        let rows = rows(&shown, self.vm.layout.size, &self.folders);
        // the peaks of every file a region in view plays
        let mut blobs = BTreeSet::new();
        for (_, _, c) in shown.clips() {
            if self.geo.x(c.end()) >= 0.0 && self.geo.x(c.start) <= self.geo.width {
                blobs.extend(c.segs.iter().map(|s| s.blob.clone()));
                blobs.extend(c.lanes.iter().map(|l| l.blob.clone()));
            }
        }
        let peaks = blobs
            .into_iter()
            .filter_map(|b| Some((b.clone(), self.peaks(&b)?)))
            .collect();
        let swipe = match (&self.drag, self.mark) {
            (Some(Drag::Swipe { t, c, k, x0, x1 }), _) => Some((*t, *c, *k, *x0, *x1)),
            (_, Some(m)) => Some((m.t, m.c, m.k, m.from, m.to)),
            _ => None,
        };
        let p = Paint {
            song: shown.clone(),
            geo: self.geo,
            rows: rows.clone(),
            y0: self.y0,
            sel: self.sel.clone(),
            folders: self.folders.clone(),
            cycle,
            cycle_on: self.cycle_on,
            head: pos,
            swipe,
            peaks,
            bounds: self.bounds.clone(),
        };
        let mut lanes = div()
            .id("jam-lanes")
            .role(Role::List)
            .aria_label("Tracks")
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .overflow_hidden()
            .cursor(self.hover)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(Self::wheel))
            .child(
                canvas(|_, _, _| (), move |b, (), window, _| paint(b, &p, window))
                    .absolute()
                    .size_full(),
            )
            .children(self.render_labels(&shown, &rows));
        if shown.tracks.is_empty() {
            lanes = lanes.child(
                div()
                    .absolute()
                    .top(px(RULER_H + 16.))
                    .left(px(16.))
                    .text_color(rgb(MUTED))
                    .child("An empty song: its tracks show here once someone records or imports one."),
            );
        }
        let heads = div()
            .w(px(HEAD_W))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .h(px(RULER_H))
                    .flex()
                    .items_center()
                    .px_1()
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .child(format!("{} tracks", shown.tracks.len())),
            )
            .child(self.render_heads(&shown, &rows, cx));
        let bar = self.render_bar(&shown, pos, cx);
        root.child(bar)
            .children(self.render_region_bar(&shown, cx))
            .children(self.render_ask(cx))
            .child(div().flex_1().min_h(px(0.)).flex().child(heads).child(lanes))
            .children(self.render_status())
    }
}

/// The layout the app keeps for the jam room (`JamEvent::Layout`), read back at launch; a bad file is the default.
pub fn load_layout(settings: &Path) -> Layout {
    std::fs::read(settings.join("jam-layout.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Keeps the jam room's layout for the next launch (written whole, then renamed).
pub fn save_layout(settings: &Path, l: &Layout) -> std::io::Result<()> {
    let tmp = settings.join("jam-layout.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(l).map_err(std::io::Error::other)?)?;
    std::fs::rename(tmp, settings.join("jam-layout.json"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use pf_core::jam::vm::TrackSize;

    #[test]
    fn the_layout_round_trips_and_defaults() {
        let dir = std::env::temp_dir().join(format!("pf-jam-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load_layout(&dir), Layout::default());
        let l = Layout {
            size: TrackSize::L,
            ..Layout::default()
        };
        save_layout(&dir, &l).unwrap();
        assert_eq!(load_layout(&dir), l);
        std::fs::write(dir.join("jam-layout.json"), b"{nope").unwrap();
        assert_eq!(load_layout(&dir), Layout::default(), "a bad file is the default");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn colors_follow_the_track_or_its_maker() {
        let t = |color, by: &str| model::Track {
            id: Value::Null,
            name: String::new(),
            by: by.into(),
            color,
            mute: false,
            instrument: false,
            clips: Vec::new(),
        };
        assert_eq!(color_of(&t(Some(2), "x")), COLORS[2]);
        assert_eq!(color_of(&t(None, "Sam")), color_of(&t(None, "Sam")));
        assert_eq!(alpha(0x0011_2233, 1.0), rgba(0x1122_33ff));
    }
}

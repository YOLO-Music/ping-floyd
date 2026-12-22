//! The jam room (#1000, the UI on #958's `JamState`): the song list, and the open song as Logic lays it out: the
//! control bar (transport, LCD with tempo and meter, mode lamps), the ruler with its cycle and punch braces, track
//! headers (name, M S R, REC, volume) and the tracks area with regions, waveforms, take folders and the playhead.
//! Everything sends `JamCmd`s; the core predicts each edit at once. The geometry, hit-testing and the ops are
//! `model`'s, tested there.
// timeline geometry: x, y, t(rack), c(lip), k (lane) read as the maths they are; positions are whole samples, so
// comparing them exactly is right
#![allow(clippy::many_single_char_names, clippy::float_cmp)]
mod bounce;
mod inspector;
pub(crate) mod keymap;
mod keys_board;
mod keys_panel;
mod lcd;
mod members;
mod midi;
pub(super) mod mix;
mod model;
mod notes;
pub mod play;
pub mod popout;
pub mod rec;
mod settings;
pub mod side;
mod smoke;
mod track;
#[cfg(test)]
mod window_tests;
mod xfer;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use xfer::{Ghost, Xfer};

use gpui::{
    App, AppContext as _, Bounds, ClickEvent, Context, CursorStyle, DismissEvent, Entity, ExternalPaths, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, PathPromptOptions, PinchEvent, Pixels, Point, Render, Rgba, Role, ScrollEvent,
    SharedString, StatefulInteractiveElement, Styled, Toggled, WeakEntity, Window, anchored, canvas, deferred, div,
    fill, point, prelude::*, px, rgb, rgba, size,
};
use pf_core::Command;
use pf_core::jam::edit::Edge;
use pf_core::jam::files::peak_file;
use pf_core::jam::net::Progress;
use pf_core::jam::rules::{DRIVE_MAX, EXTS, FILE_MAX, TRACKS};
use pf_core::jam::state::{JamCmd, JamEvent};
use pf_core::jam::together::TogetherEvent;
use pf_core::jam::vm::{JamVm, Layout, TrackSize, TransferVm};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use keymap::Do;
use model::{
    CYCLE_H, Clip, CycleMode, Drag, Geo, Hit, LANE_H, MARK_H, NAME_H, PUNCH_H, Part, RATE, RULER_H, Row, Song,
    Transport, brace_after, clock, cycle_after, delete_ops, dellane_op, gain_ops, hit, join_ops, lane_mine, lane_op,
    marquee, mute_op, nudge_ops, ops_of, pan_op, pan_text, pasted, peak_span, preview, row_at, rows, size_step,
    split_ops, ticks, volume_db, volume_op,
};

use crate::jam_export::drag::{self, DragNote, DragOut};
use crate::jam_export::{Bounced, ExportFor, ExportPopover};
use crate::mixer::look::{LED_AMBER, light, line, mix, shadow, tint, well_color};
use crate::palette::pal;
use crate::widgets::a11y::focus_ring;
use crate::widgets::button::{quiet, small, tool_btn};
use crate::widgets::icons::icon;
use crate::widgets::lamp::lamp;
use crate::widgets::{Menu, MenuItem, Slider, slider_capped};

const HEAD_W: f32 = 260.;
/// Narrower than this (a small window zoomed in) and the bar's last controls are in ⋯.
const FOLD_W: f32 = 600.;
/// Text on a lit lamp and the waveforms' shade: dark on the light lamp and track colours in every theme.
const INK: u32 = 0x001e_1f22;
const CYCLE: u32 = 0x00f5_c542;
const HEAD: u32 = 0x00ff_6b81;
const GREEN: u32 = 0x0043_d17a;
/// The LCD stays dark in every theme (a display, like the mixer's meter wells).
const LCD_TEXT: u32 = 0x00df_f3ff;
const LCD_BG: u32 = 0x000b_1a22;
const MONO: &str = if cfg!(target_os = "macos") { "Menlo" } else { "Consolas" };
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

fn color_of(t: &model::Track, i: usize) -> u32 {
    let by =
        t.by.bytes()
            .fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(usize::from(b)));
    // by the track's id, not its place: it keeps its colour when a track above moves or goes
    let n = t.id.as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(i);
    COLORS[t.color.unwrap_or(by.wrapping_add(n)) % COLORS.len()]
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
            FitTracks,
            Shorter,
            Record,
            Copy,
            Paste,
            AddMarker,
            AddNote,
            ToggleMix,
            ToggleInspector,
            ToggleClick,
            OpenKeys
        ]
    );
}
use crate::views::{FocusNext, FocusPrev};
use keys::{
    AddMarker, AddNote, Back, BackBar, BackFine, BarBack, BarFwd, Copy, Delete, Enter, Escape, Fit, FitTracks, Fwd,
    FwdBar, FwdFine, GainDown, GainUp, Join, NextChange, OpenKeys, Paste, PlayStop, Record, Redo, SelectAll, Shorter,
    Split, Taller, ToStart, ToggleClick, ToggleCycle, ToggleInspector, ToggleMix, Undo, ZoomIn, ZoomOut,
};

/// The jam room's keys (`keymap`'s table, with yours on top), only while the jam room has the keyboard.
pub fn bind_keys(cx: &mut App) {
    keymap::bind(cx);
}

/// Snap is off for this pointer: ⌘ or Ctrl, or Shift, held (Alt is a copy).
fn free_of(m: gpui::Modifiers, cx: &App) -> bool {
    m.secondary(cx) || m.control || m.shift
}

fn paste_item(me: &gpui::WeakEntity<JamView>, cx: &App) -> MenuItem {
    let hint = keymap::hint(cx, Do::Paste);
    let me = me.clone();
    MenuItem::new("Paste", move |_, cx| {
        me.update(cx, JamView::paste).ok();
    })
    .hint(hint)
}

/// A question the jam room asks before it acts (deleting is for everyone).
#[derive(Debug, Clone)]
enum Ask {
    Takes(Vec<Value>),
    Song(String),
    Note(Value),
    /// A track: its delete op, and your uploads into it seen since it was asked (by id).
    Track(Value, BTreeSet<String>),
    /// A take folder's pass: its op and the take itself, found again by its file and place in it.
    Lane(Value, model::Lane),
}

/// How long the tick on a region saved for everyone stays.
const SAVED_FOR: std::time::Duration = std::time::Duration::from_millis(1500);

fn pct(p: Option<f32>) -> String {
    p.map_or_else(String::new, |p| format!(" {}%", (p * 100.).round()))
}

/// A ring's or the shimmer's moment, 0..1 over a second and a half.
fn phase() -> f32 {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    (ms % 1500) as f32 / 1500.
}

/// A ghost's row: its track's top and height, or a new row under the last.
fn ghost_row(rows: &[Row], ti: Option<usize>) -> (f32, f32) {
    match ti.and_then(|i| rows.get(i)) {
        Some(r) => (r.y, r.base),
        None => (
            rows.last().map_or(0., |r| r.y + r.h),
            rows.first().map_or(56., |r| r.base),
        ),
    }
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

/// A popup menu open over the jam room, where it was opened.
struct OpenMenu {
    at: Point<Pixels>,
    menu: Entity<Menu>,
    back: Option<FocusHandle>,
}

/// The jam room: the song list, or the open song.
#[allow(clippy::struct_excessive_bools)] // view flags (lamps, a drag in progress), each its own
pub struct JamView {
    commands: mpsc::UnboundedSender<Command>,
    pub(super) space: Option<Entity<super::space::SpaceBanner>>,
    vm: JamVm,
    src: Option<Arc<Value>>,
    song: Option<Rc<Song>>,
    song_id: Option<String>,
    focus: FocusHandle,
    /// It's in its own window (`popout`): that window's ← closes the song, and there's no ⧉ there.
    pub(crate) popped: bool,
    geo: Geo,
    y0: f32,
    sel: BTreeSet<String>,
    folders: BTreeSet<String>,
    drag: Option<Drag>,
    /// Where the drag's pointer last was (and Alt), and what keeps scrolling while it's held at an edge.
    drag_at: (f64, f32, bool),
    drag_tick: Option<gpui::Task<()>>,
    free: bool,
    moved: bool,
    /// A track header lifted for reordering: its id, the pointer's y in the tracks, and where on the header it was grabbed.
    reorder: Option<(String, f32, f32)>,
    /// Scrolls the tracks while a lifted header rests at an edge; dies with the lift.
    reorder_tick: Option<gpui::Task<()>>,
    /// Where files being dragged over the lanes are.
    pointer: Option<(Pixels, Pixels)>,
    transport: Transport,
    cycle: Option<(f64, f64)>,
    cycle_on: bool,
    follow: bool,
    snap: bool,
    head_was: Option<f64>,
    ask: Option<Ask>,
    /// What is moving now, as last drawn (#643): regions still loading, your takes going up, tracks with either.
    xfer: Xfer,
    /// The transfers under way: a download's blob or an upload's path → how far its thread is (ADR-026).
    moving: HashMap<String, Arc<Progress>>,
    /// Takes of yours just saved for everyone: (the region, when), for its tick.
    saved: Vec<(String, Instant)>,
    /// A track's bottom edge being dragged: its key, the pointer's y and its height then.
    size_drag: Option<(String, f32, u32)>,
    /// The song's own heights while one is dragged.
    live: BTreeMap<String, u32>,
    status: Option<String>,
    row: Option<usize>,
    mark: Option<Mark>,
    lane: Option<(usize, usize, usize)>,
    news_at: usize,
    hover: CursorStyle,
    /// The jam folder: set once at the start and never changed, so the bounce thread keeps its copy.
    dir: Option<PathBuf>,
    peaks: HashMap<String, Option<Arc<[i8]>>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    player: play::Player,
    mix: mix::Mix,
    bounces: bounce::Bounces,
    rec: rec::Rec,
    /// Your solo: track ids (as JSON text). Your own, never the song's.
    solo: BTreeSet<String>,
    /// What Copy took: (track id, the region as the song has it).
    copied: Vec<(Value, Value)>,
    menu: Option<OpenMenu>,
    export: Option<Entity<ExportPopover>>,
    drag_out: Option<Entity<DragOut>>,
    /// The click for everyone runs (it holds the device open), and the starter has sent the end of a song it played.
    click_held: bool,
    end_sent: bool,
    /// The next song to arrive is one you asked for (see `show`).
    asked: bool,
    /// A song someone is playing for everyone that we open before joining.
    join_wait: Option<String>,
    /// Busy in another song: who is playing which song, with a Join button.
    join_offer: Option<(String, String)>,
    /// The song chat beside the tracks, and whether it is shown.
    sc: side::SongChat,
    /// Song chats muted (`jam:<id>`, set by the shell's notifier): never unread in the Songs list.
    pub muted_songs: BTreeSet<String>,
    nt: notes::NotesState,
    /// The LCD's tempo and meter: scrub and click-to-type (#1194).
    lcd: lcd::Lcd,
    /// The ⚙ row, while open.
    bars: Option<lcd::Bars>,
    /// The song's or a track's name being typed, and its box.
    naming: Option<track::Naming>,
    name_input: Entity<crate::widgets::TextInput>,
    side: side::Side,
    /// A bar to go to once the song opened by a link has its document.
    go_bar: Option<u32>,
    link_song: Option<String>,
    /// The text channel the room shows (the parent keeps it): "Share this spot" can post there too (#1194).
    pub(super) text_channel: Option<String>,
    /// A marker being dragged: its id, and the beat it would land on (a press that never moves only seeks).
    pub(super) mark_drag: Option<(Value, u32)>,
    /// The inspector shows now (yours to say; until then, a wide window has it).
    inspector: bool,
    /// The track the inspector follows (its id): the last head or region clicked.
    track: Option<String>,
    /// Its Region and Track sections folded away.
    folded: [bool; 2],
    /// A note flag being dragged (its writer's own): its id, where it would land in song samples, and whether the
    /// pointer moved (a press that never moves opens the Notes panel).
    pub(super) note_drag: Option<(Value, f64, bool)>,
    /// What the last click focused.
    clicked: Option<FocusHandle>,
    /// The key map, while it is open.
    keys_ui: Option<keys_panel::KeysUi>,
}

impl JamView {
    /// The jam room on the core's `JamVm`; `dir` is where its files (and their peak files) live, `player` the engine
    /// that plays the song.
    #[allow(clippy::too_many_lines)] // one flat element tree
    pub fn new(
        commands: mpsc::UnboundedSender<Command>,
        mut vms: watch::Receiver<JamVm>,
        dir: Option<PathBuf>,
        player: play::Player,
        mut chats: watch::Receiver<pf_core::ChatVm>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |this, cx| {
            while chats.changed().await.is_ok() {
                let c = chats.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_chat(c, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while vms.changed().await.is_ok() {
                let v = vms.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_vm(v, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self::watch_mixer(player.mixer_vms(), cx);
        // waveforms for the files cached before peaks were written (#1078): off the UI thread, then drawn when found
        if let Some(d) = dir.clone() {
            let (tx, rx) = oneshot::channel();
            std::thread::spawn(move || {
                pf_core::jam::net::sweep_peaks(&d);
                let _ = tx.send(());
            });
            cx.spawn(async move |this, cx| {
                if rx.await.is_ok() {
                    let _ = this.update(cx, |s, cx| {
                        s.peaks.retain(|_, p| p.is_some());
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        Self::meter_loop(cx);
        // regions dragged out (#1007's grip): its lines go to the status line
        let drag_out = dir.clone().map(|d| {
            let out = cx.new(|_| DragOut::new(d));
            cx.subscribe(&out, |s, _, n: &DragNote, cx| {
                s.status = Some(n.0.clone());
                cx.notify();
            })
            .detach();
            out
        });
        Self {
            commands,
            space: None,
            vm: JamVm::default(),
            src: None,
            song: None,
            song_id: None,
            focus: cx.focus_handle(),
            popped: false,
            geo: Geo::default(),
            y0: 0.,
            sel: BTreeSet::new(),
            folders: BTreeSet::new(),
            drag: None,
            drag_at: (0.0, 0.0, false),
            drag_tick: None,
            free: false,
            moved: false,
            reorder: None,
            reorder_tick: None,
            pointer: None,
            transport: Transport::default(),
            cycle: None,
            cycle_on: false,
            follow: true,
            snap: true,
            head_was: None,
            ask: None,
            xfer: Xfer::default(),
            moving: HashMap::new(),
            saved: Vec::new(),
            size_drag: None,
            live: BTreeMap::new(),
            status: None,
            row: None,
            mark: None,
            lane: None,
            news_at: 0,
            hover: CursorStyle::Arrow,
            dir,
            peaks: HashMap::new(),
            bounds: Rc::new(Cell::new(Bounds::default())),
            player,
            mix: mix::Mix::default(),
            bounces: bounce::Bounces::default(),
            rec: rec::Rec::default(),
            solo: BTreeSet::new(),
            copied: Vec::new(),
            menu: None,
            export: None,
            drag_out,
            click_held: false,
            end_sent: false,
            join_wait: None,
            asked: false,
            join_offer: None,
            sc: side::SongChat::new(cx),
            muted_songs: BTreeSet::new(),
            nt: notes::NotesState::new(cx),
            lcd: lcd::Lcd::new(cx),
            bars: None,
            naming: None,
            name_input: track::name_input(cx),
            side: side::Side::None,
            go_bar: None,
            link_song: None,
            text_channel: None,
            mark_drag: None,
            note_drag: None,
            clicked: None,
            keys_ui: None,
            inspector: false,
            track: None,
            folded: [false; 2],
        }
    }

    /// Opens a menu of `items` at `at` (a click's position), closing any other; focus goes back when it closes.
    fn open_menu(
        &mut self,
        label: impl Into<SharedString>,
        at: Point<Pixels>,
        items: Vec<MenuItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let me = cx.weak_entity();
        let close = move |w: &mut Window, cx: &mut App| {
            me.update(cx, |s, cx| {
                if let Some(m) = s.menu.take()
                    && let Some(f) = m.back
                {
                    w.focus(&f, cx);
                }
                cx.notify();
            })
            .ok();
        };
        let label = label.into();
        let menu = cx.new(|cx| Menu::new(label, items, close, cx));
        let back = window.focused(cx);
        window.focus(&menu.focus_handle(cx), cx);
        self.menu = Some(OpenMenu { at, menu, back });
        cx.notify();
    }

    /// Closes the Export popover, but while it works: its Cancel and its result are there. Whether one was open.
    fn close_export(&mut self, cx: &gpui::App) -> bool {
        let busy = self.export.as_ref().map(|p| p.read(cx).busy());
        if busy == Some(false) {
            self.export = None;
        }
        busy.is_some()
    }

    /// Export… opens its popover (#1007's view) under the control bar; again, or Escape, closes it.
    pub(super) fn toggle_export(&mut self, cx: &mut Context<Self>) {
        if self.close_export(cx) {
            return cx.notify();
        }
        let (Some(song), Some(dir), Some(s)) = (self.src.clone(), self.dir.clone(), self.song.clone()) else {
            return;
        };
        let bar = s.bar();
        let (a, b) = self.cycle.unwrap_or((0.0, 4.0 * bar));
        let me = cx.weak_entity();
        let room = me.clone();
        let of = ExportFor {
            room: Box::new(move |cx| room.read_with(cx, |s, _| s.takes_a_track()).unwrap_or(Ok(0.0))),
            heard: Box::new(move |cx| me.read_with(cx, |s, _| s.heard()).unwrap_or_default()),
            bounce: !self.read_only(),
            song,
            cycle: (a / bar + 1.0, b / bar + 1.0),
            loop_on: self.cycle_on && self.cycle.is_some(),
            dir,
        };
        let pop = cx.new(|cx| ExportPopover::new(of, cx));
        cx.subscribe(&pop, |s, _, _: &DismissEvent, cx| {
            s.export = None;
            cx.notify();
        })
        .detach();
        let id = self.song_id.clone().unwrap_or_default();
        cx.subscribe(&pop, move |_, _, b: &Bounced, cx| Self::bounced(id.clone(), b, cx))
            .detach();
        self.export = Some(pop);
        cx.notify();
    }

    /// The mixdown into song `id` as a new track, said only once the import has it.
    fn bounced(id: String, b: &Bounced, cx: &mut Context<Self>) {
        let (path, clipped, song) = (b.path.clone(), b.clipped, id.clone());
        #[allow(clippy::cast_precision_loss)] // samples
        let start = b.start as f64;
        Self::off_thread_then(
            move || read_import(song, path, "flac".into(), "Mixdown".into(), start, None),
            move |s, got| {
                let got = got.and_then(|c| {
                    if s.song_id.as_ref() == Some(&id) {
                        s.takes_a_track().map(|_| c)
                    } else {
                        Err("its song was closed first.".into())
                    }
                });
                s.status = Some(match got {
                    Ok(c) => {
                        s.send(c);
                        let clip = if clipped {
                            "The mixdown clipped: turn tracks down. "
                        } else {
                            ""
                        };
                        format!(
                            "{clip}Bounced to a new track, Mixdown. Mute the others to hear it alone, or delete the track to undo."
                        )
                    }
                    Err(e) => format!("The mixdown wasn't added: {e}"),
                });
            },
            cx,
        );
    }

    /// The most bytes a new track's file may have, or why the song takes no new track now.
    fn takes_a_track(&self) -> Result<f64, String> {
        let open = self.vm.open.as_ref().filter(|o| !o.offline);
        let Some(open) = open else {
            return Err("You're offline, so the song can't take a new track: Export… saves a file instead.".into());
        };
        #[allow(clippy::cast_precision_loss)] // 16 at most
        if self.song.as_ref().is_some_and(|s| s.tracks.len() as f64 >= TRACKS) {
            return Err(format!(
                "The song has {TRACKS} tracks, the most it takes: delete one, or Export… to a file instead."
            ));
        }
        if self.vm.drive {
            return Ok(DRIVE_MAX); // shortcut: a full Drive still refuses it later; the room says so then
        }
        let m = &open.meter;
        Ok(FILE_MAX.min(m.member_max - m.mine).min(m.room_max - m.room).max(0.0))
    }

    /// Your racks, Dry flips and solo as they play now, for an Export (also a whole track dragged out).
    pub(super) fn heard(&self) -> crate::jam_export::Heard {
        let racks = self.player.racks(self.mix.first);
        crate::jam_export::Heard {
            racks,
            dry: self.mix.dry_sent.clone(),
            solo: self.solo_ids(),
        }
    }

    /// Moves track `from` to place `to` for everyone (the room's `order` change).
    fn move_track(&mut self, from: usize, to: usize) {
        let Some(s) = self.song.clone().filter(|_| !self.read_only()) else {
            return;
        };
        if from == to || from >= s.tracks.len() || to >= s.tracks.len() {
            return;
        }
        let mut ids: Vec<Value> = s.tracks.iter().map(|t| t.id.clone()).collect();
        let id = ids.remove(from);
        ids.insert(to, id);
        // the moved track stays in view (its grip keeps the focus)
        let mut heights: Vec<f32> = rows(&s, self.size(), self.own_heights(), &self.folders)
            .iter()
            .map(|r| r.h)
            .collect();
        let h = heights.remove(from);
        let top: f32 = heights.iter().take(to).sum();
        self.y0 = into_view(self.y0, top, h, un(self.bounds.get().size.height) - RULER_H);
        self.status = Some(format!(
            "{} moved to place {} of {}.",
            s.tracks[from].name,
            to + 1,
            ids.len()
        ));
        self.send(JamCmd::Op(serde_json::json!({ "do": "order", "tracks": ids })));
    }

    /// Scrolls track `id`'s row into view: its head is drawn only there.
    fn show_track(&mut self, id: &Value) {
        let Some(s) = self.song.clone() else { return };
        let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
        if let Some((_, r)) = s.tracks.iter().zip(&rows).find(|(t, _)| t.id == *id) {
            self.y0 = into_view(self.y0, r.y, r.h, un(self.bounds.get().size.height) - RULER_H);
        }
    }

    /// A track one place up or down, found by its id now.
    fn step_track(&mut self, id: &str, down: bool) {
        let at = (self.song.as_ref()).and_then(|s| s.tracks.iter().position(|t| t.id.to_string().as_str() == id));
        if let Some(from) = at {
            self.move_track(from, if down { from + 1 } else { from.wrapping_sub(1) });
        }
    }

    fn solo_ids(&self) -> Vec<Value> {
        self.song.as_ref().map_or_else(Vec::new, |s| {
            s.tracks
                .iter()
                .filter(|t| self.solo.contains(&t.id.to_string()))
                .map(|t| t.id.clone())
                .collect()
        })
    }

    /// You asked for song `id` (`None`: one still to be made). The open one shows at once, another when it arrives;
    /// a song you didn't ask for (a friend's Play) opens quietly: no window opens, rises or takes the focus.
    pub(super) fn show(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        self.asked = id.is_none() || self.song_id.as_deref() != id;
        if !self.asked {
            cx.emit(popout::Opened);
        }
    }

    fn set_vm(&mut self, v: JamVm, cx: &mut Context<Self>) {
        let id = v.open.as_ref().map(|o| o.id.clone());
        let id_changed = id != self.song_id;
        self.peaks.retain(|_, p| p.is_some()); // a waveform not there yet is looked for again
        if id_changed {
            // another song: nothing of the last one's view carries over
            self.player.stop();
            self.rec_stopped();
            self.song_id = id;
            self.hold_device();
            self.mix_sync(); // off for a song closed; a new one's racks follow its plan
            self.sel.clear();
            self.track = None;
            self.bars = None; // the menu's boxes were the last song's
            self.lcd.scrub = None; // the typing box goes in `lcd_follow_selection`, which has the window
            self.folders.clear();
            // clip ids are per song: another's would light the wrong region
            self.bounces.failed.clear();
            self.bounces.running.clear();
            self.bounces.due.clear(); // they'd be tagged with the new song when they flush
            self.mix.dry.clear(); // flips are per song (the core starts each song Wet)
            self.mix.dry_sent.clear();
            self.mix.adding = None;
            self.reset_note_box(cx);
            self.transport = Transport::default();
            self.cycle = None;
            self.cycle_on = false;
            self.geo.x0 = 0.0;
            self.y0 = 0.;
            self.drag = None;
            self.reorder = None;
            self.ask = None; // ids count from 1 in every song: an old question would hit the new one's
            self.size_drag = None;
            self.live.clear();
            self.xfer = Xfer::default();
            self.saved.clear();
            self.naming = None;
            self.mark = None;
            self.lane = None;
            self.news_at = 0;
            self.sc.picked = None;
            self.sc.compose = side::Compose::New;
            self.sc.scrolled = None;
            self.solo.clear();
            self.player.solo(Vec::new());
            self.rec.range = None;
            self.rec.punch = false;
            self.rec.arm_next = None;
            self.export = None;
            self.menu = None;
            let id = self.song_id.clone();
            self.rec_load(id.as_deref());
            if std::mem::take(&mut self.asked) && id.is_some() {
                cx.emit(popout::Opened);
            }
        }
        // another song opened than the one waited for: we no longer mean to join
        if id_changed && self.song_id.is_some() && self.join_wait != self.song_id {
            self.join_wait = None;
        }
        // a song opened to join a play for everyone: once its doc is here
        if let Some(w) = &self.join_wait
            && v.open.as_ref().is_some_and(|o| &o.id == w && o.song.is_some())
        {
            self.join_wait = None;
            self.send(JamCmd::JoinPlay);
        }
        let src = v.open.as_ref().and_then(|o| o.song.clone());
        if src.as_ref().map(Arc::as_ptr) != self.src.as_ref().map(Arc::as_ptr) {
            self.song = src.as_deref().map(|s| Rc::new(Song::from_json(s)));
            if let (Some(p), Some(s)) = (&self.export, &src) {
                let s = s.clone();
                p.update(cx, |p, cx| p.set_song(s, cx));
            }
            self.src = src;
            self.find_dry();
            // a changed song may name files whose peaks have landed since
            self.peaks.retain(|_, p| p.is_some());
            if let Some(s) = &self.song {
                self.sel.retain(|k| s.find(k).is_some());
            }
            if self.lifted().is_none() {
                self.reorder = None; // the lifted track is gone
            }
            self.prune_arms();
        }
        self.arm_new(&v);
        if let (Some(Ask::Track(op, seen)), Some(id)) = (&mut self.ask, &self.song_id) {
            note_uploads(seen, &v.transfers, id, &op["track"]);
        }
        if let (Some(n), Some(s)) = (self.go_bar, self.song.clone())
            && self.vm_open_is(&v)
        {
            self.go_bar = None;
            self.seek(f64::from(n.saturating_sub(1)) * s.bar());
            self.geo.x0 = (self.geo.x0).min(0.0);
        }
        // playing along with (or starting) a play for everyone, the track Send is off: friends play their own copy, so the song
        // through the call too would be twice, and late
        let joined = |v: &JamVm| v.together.play.as_ref().is_some_and(|p| p.joined || p.mine);
        if joined(&v) != joined(&self.vm) {
            self.player.mixer(pf_core::MixerCommand::Together(joined(&v)));
        }
        self.vm = v;
        cx.notify();
    }

    /// What the core asks of the app for the jam room. A file transfer runs on a thread of its own (blocking HTTP),
    /// its answer goes back to the core, and the waveforms are looked for again: it wrote the peak file of what landed.
    pub fn event(&mut self, e: JamEvent, cx: &mut Context<Self>) {
        match e {
            JamEvent::Bounce(jobs) => self.bounce_later(jobs, cx),
            JamEvent::Fetch { .. } | JamEvent::Upload { .. } => {
                let Some(dir) = self.dir.clone() else { return };
                let key = match &e {
                    JamEvent::Fetch { file, .. } => file.blob.clone(),
                    JamEvent::Upload { path, .. } => path.to_string_lossy().into_owned(),
                    _ => return,
                };
                let progress = Arc::<Progress>::default();
                self.moving.insert(key.clone(), Arc::clone(&progress));
                let (tx, rx) = oneshot::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(pf_core::jam::net::answer(e, &dir, &progress));
                });
                let commands = self.commands.clone();
                cx.spawn(async move |this, cx| {
                    let answer = rx.await;
                    if let Ok(Some(c)) = &answer {
                        let _ = commands.send(Command::Jam(c.clone()));
                    }
                    let _ = this.update(cx, |s, cx| {
                        s.moving.remove(&key);
                        s.peaks.retain(|_, p| p.is_some());
                        cx.notify();
                    });
                })
                .detach();
            }
            JamEvent::Engine(c) => {
                self.player.plan(c);
                self.mix_sync();
            }
            JamEvent::Together(t) => self.together(t, cx),
            JamEvent::Layout(_) | JamEvent::Opened(_) => {}
        }
    }

    /// The click and the play for everyone (the core's `TogetherEvent`s): the engine schedules the sound itself.
    fn together(&mut self, e: TogetherEvent, cx: &mut Context<Self>) {
        match e {
            TogetherEvent::Click(g) => {
                tracing::info!(?g, "together: the click's grid");
                self.player.group_click(g);
                self.click_held = g.is_some();
                self.hold_device();
            }
            TogetherEvent::Played { song, by, mine } => self.played(&song, &by, mine),
            TogetherEvent::Start {
                song,
                from,
                at,
                late_ms,
                loop_,
            } => {
                tracing::info!(song, from, at, late_ms, "together: a play for everyone starts");
                self.start_for_everyone(&song, from, at, late_ms, loop_);
            }
            TogetherEvent::Gone | TogetherEvent::Replaced => {
                self.join_wait = None;
                self.join_offer = None;
                // the play we were in is over, but a take runs on
                if e == TogetherEvent::Replaced && self.transport.playing() && !self.rec.busy() {
                    self.halt();
                }
            }
            TogetherEvent::Stopped => {
                self.join_wait = None;
                self.join_offer = None;
                if self.transport.playing() {
                    self.halt();
                }
            }
        }
        cx.notify();
    }

    /// Test copies (`--smoke`'s select): the first track's first region selected, for the region bar.
    pub(crate) fn demo_select(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.song.as_ref().and_then(|s| s.tracks.first()?.clips.first()) {
            self.sel = BTreeSet::from([c.key.clone()]);
            cx.notify();
        }
    }

    /// Test copies (`--smoke`'s probe): the engine's heard playhead at a wall time, for a two-copy timing check by logs.
    pub(crate) fn probe(&self) {
        tracing::info!(wall_ms = wall_ms(), pos = ?self.player.playing_at(), together = ?self.vm.together, "smoke probe");
    }

    /// A play for everyone that reaches the song's end ends for each app: its starter sends the stop. Also from the
    /// meters' timer, so it ends while the starter looks at another pane (the view isn't drawn then).
    pub(super) fn end_for_everyone(&mut self) {
        let end = self.song.as_ref().map_or(0.0, |s| s.end());
        let ended = self.transport.playing()
            && !self.rec.busy() // a take may add a part past the last region
            && self.loop_span().is_none()
            && end > 0.0
            && self.now() >= end
            && self.vm.together.play.as_ref().is_some_and(|p| p.joined && p.mine);
        if ended && !self.end_sent {
            self.end_sent = true;
            self.send(JamCmd::StopPlay);
        } else if !self.transport.playing() {
            self.end_sent = false;
        }
    }

    /// The device must be open for the click to sound: held while it runs, as an open song holds it.
    fn hold_device(&self) {
        self.player.hold(self.click_held || self.song_id.is_some());
    }

    /// Someone started a song for everyone: join it, opening it first when nothing here is busy; busy in another
    /// song (an edit on its way, undo history, a selection) it is never switched under you: Join says so first.
    fn played(&mut self, song: &str, by: &str, mine: bool) {
        let Some(row) = self.vm.songs.iter().find(|s| s.id == song) else {
            return;
        };
        let name = row.name.clone();
        let open = self.vm.open.as_ref();
        let here = open.is_some_and(|o| o.id == song);
        // a take is never joined over, whichever song plays: it would move your playhead
        let busy = self.rec.busy()
            || open.is_some_and(|o| o.id != song && (o.can_undo || o.pending > 0 || !self.sel.is_empty()));
        if here && !busy {
            self.send(JamCmd::JoinPlay);
        } else if busy {
            self.join_offer = Some((
                song.to_owned(),
                format!(
                    "{} playing {name} for everyone. ",
                    if mine { "You are".into() } else { format!("{by} is") }
                ),
            ));
        } else {
            self.join_wait = Some(song.to_owned());
            self.asked = false;
            self.send(JamCmd::Open(song.to_owned()));
        }
    }

    /// The offer's Join.
    fn join(&mut self, song: String, cx: &mut Context<Self>) {
        if self.rec.busy() {
            self.status = Some("Stop your take first, then Join.".into());
            return;
        }
        self.join_offer = None;
        self.show(Some(&song), cx);
        if self.song_id.as_ref() == Some(&song) {
            self.send(JamCmd::JoinPlay);
        } else {
            self.join_wait = Some(song.clone());
            self.send(JamCmd::Open(song));
        }
    }

    /// Play `song` from `from` (plus `late_ms` gone by, wrapped into the loop as everyone's was) so it is heard at `at`
    /// (ms since the epoch on this computer).
    fn start_for_everyone(&mut self, song: &str, from: f64, at: f64, late_ms: f64, loop_: Option<(f64, f64)>) {
        let Some(s) = self.song.clone().filter(|_| self.song_id.as_deref() == Some(song)) else {
            return;
        };
        self.join_offer = None;
        // the starter's loop (bars): everyone wraps at the same bar
        self.cycle_on = loop_.is_some();
        if let Some((a, b)) = loop_ {
            self.cycle = Some((a * s.bar(), b * s.bar()));
        }
        let mut from = from + late_ms / 1000.0 * RATE;
        if let Some((a, b)) = self.loop_span()
            && from >= b
        {
            from = a + (from - a) % (b - a);
        }
        let from = from.round();
        self.player.cycle(self.loop_span());
        if rec::cant_play(self.player.device_state()).is_some() {
            self.player.mixer(pf_core::MixerCommand::Retry); // while it stays closed, `engine_check` says so
        }
        self.player.play_at(from, at);
        // the playhead holds until its moment
        let wait = std::time::Duration::from_secs_f64(((at - wall_ms()) / 1000.0).max(0.0));
        self.transport.pos = from;
        self.transport.since = Some(Instant::now() + wait);
        self.head_was = None;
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

    /// This song's track height: the one chosen here, else the default.
    fn size(&self) -> TrackSize {
        let l = &self.vm.layout;
        (self.song.as_ref())
            .and_then(|s| l.sizes.get(&s.id))
            .copied()
            .unwrap_or(l.size)
    }

    /// The tracks' own heights in this song (their bottom edge dragged), over its size.
    fn own_heights(&self) -> &BTreeMap<String, u32> {
        static NONE: BTreeMap<String, u32> = BTreeMap::new();
        if self.size_drag.is_some() {
            return &self.live;
        }
        (self.song.as_ref())
            .and_then(|s| self.vm.layout.tracks.get(&s.id))
            .unwrap_or(&NONE)
    }

    /// Every track this height (dragged ones too), kept for this song on this device.
    fn set_size_to(&self, size: TrackSize) {
        let Some(s) = self.song.as_ref() else { return };
        let mut layout = self.vm.layout.clone();
        layout.sizes.insert(s.id.clone(), size);
        layout.tracks.remove(&s.id);
        self.send(JamCmd::Layout(layout));
    }

    /// Settings > Default track height: for songs you haven't sized on this device.
    pub fn set_default_size(&mut self, size: TrackSize) {
        self.vm.layout.size = size;
        self.send(JamCmd::Layout(self.vm.layout.clone()));
    }

    /// The default height now.
    pub fn default_size(&self) -> TrackSize {
        self.vm.layout.size
    }

    /// A track's own height kept for this song on this device (none: back to the song's size).
    fn set_track_h(&mut self, key: &str, h: Option<u32>) {
        let Some(s) = self.song.as_ref() else { return };
        let mut layout = self.vm.layout.clone();
        let own = layout.tracks.entry(s.id.clone()).or_default();
        match h {
            Some(h) => own.insert(key.to_owned(), h),
            None => own.remove(key),
        };
        if own.is_empty() {
            layout.tracks.remove(&s.id);
        }
        self.vm.layout = layout.clone();
        self.send(JamCmd::Layout(layout));
    }

    fn set_size(&self, up: bool) {
        if let Some(size) = size_step(self.size(), up) {
            self.set_size_to(size);
        }
    }

    /// Shift+Z: the tallest size that shows every track (open take folders counted) in the view, else S.
    fn fit_tracks(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let view = un(self.bounds.get().size.height) - RULER_H;
        let fits = |size| {
            rows(&s, size, &BTreeMap::new(), &self.folders)
                .last()
                .is_none_or(|r| r.y + r.h <= view)
        };
        let best = [TrackSize::Xl, TrackSize::L, TrackSize::M]
            .into_iter()
            .find(|z| fits(*z));
        self.set_size_to(best.unwrap_or(TrackSize::S));
        self.y0 = 0.0;
        cx.notify();
    }

    /// What is moving now, and your takes that just landed (their tick).
    fn transfers_now(&mut self, song: &Song) -> Xfer {
        let none = BTreeSet::new();
        let coming = (self.vm.open.as_ref())
            .filter(|_| !self.read_only())
            .map_or(&none, |o| &o.coming);
        let progress = |key: &str| self.moving.get(key).map(|p| p.get());
        let x = xfer::now(song, coming, &self.vm.transfers, &self.vm.sent, progress, &self.xfer);
        self.saved
            .extend(x.landed.iter().map(|key| (key.clone(), Instant::now())));
        self.saved.retain(|(_, at)| at.elapsed() < SAVED_FOR);
        x
    }

    fn read_only(&self) -> bool {
        self.vm.open.as_ref().is_none_or(|o| o.offline)
    }

    // ---------- transport and keys

    /// Plays for is Everyone: the transport's Play plays the song for the voice channel.
    fn plays_everyone(&self) -> bool {
        self.player
            .mixer_vms()
            .is_some_and(|v| v.borrow().plays_for == pf_core::PlaysFor::Everyone)
    }

    /// The jam bar's Plays for pick. Another than Everyone while we play along with everyone: the others play on, it
    /// stops for us (the mixer ends its hold first, as it refuses a pick during one).
    fn pick_plays_for(&mut self, p: pf_core::PlaysFor, cx: &mut Context<Self>) {
        if p != pf_core::PlaysFor::Everyone && self.vm.together.play.as_ref().is_some_and(|x| x.joined) {
            self.send(JamCmd::LeavePlay);
            self.player.mixer(pf_core::MixerCommand::Together(false));
            if self.transport.playing() {
                self.halt();
            }
        }
        self.player.mixer(pf_core::MixerCommand::PlaysFor(p));
        cx.notify();
    }

    /// Stops the song where the engine is, and ends a take: a stop that skips the second leaves it running for ever.
    fn halt(&mut self) {
        let at = self.now();
        self.transport.stop(Instant::now(), self.loop_span());
        self.transport.pos = at;
        self.player.stop();
        self.rec_stopped();
    }

    fn play_stop(&mut self, cx: &mut Context<Self>) {
        let end = self.song.as_ref().map_or(0.0, |s| s.end());
        if self.vm.together.play.as_ref().is_some_and(|p| p.joined) {
            self.send(JamCmd::StopPlay); // Stop stops it for all; the room's answer stops us
            return;
        }
        let ours = play_is_everyones(self.plays_everyone(), self.vm.voice.as_deref(), self.song_id.as_deref());
        if !self.transport.playing() && ours {
            let loop_ = self
                .loop_span()
                .zip(self.song.as_ref())
                .map(|((a, b), s)| (a / s.bar(), b / s.bar()));
            self.send(JamCmd::PlayEveryone {
                from: model::restart(self.transport.pos, end, self.loop_span()), // from the song's end: the top, as solo
                loop_,
            });
            return;
        }
        if self.transport.playing() {
            self.halt();
        } else if let Some(no) = rec::cant_play(self.player.device_state()) {
            self.status = Some(no.into());
            self.player.mixer(pf_core::MixerCommand::Retry); // the next Play finds it open, or another one
        } else {
            self.transport.play_cycled(Instant::now(), end, self.loop_span());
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

    /// The punch brace as a drag leaves it: whole beats with Snap, else whole bars (today's).
    fn punch_after(&self, s: &Song, mode: CycleMode, from: f64, was: Option<(f64, f64)>, now: f64) -> (f64, f64) {
        brace_after(if self.snap { s.beat() } else { s.bar() }, mode, from, was, now)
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
            "Take {} marked from {}.{} to {}.{}: {} makes it the comp.",
            k + 1,
            a.0,
            a.1,
            b.0,
            b.1,
            Some(keymap::hint(cx, Do::Enter))
                .filter(|k| !k.is_empty())
                .unwrap_or_else(|| "Play on the take".into())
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

    /// `op` marked with the song it was asked about: the core refuses it in any other.
    fn asked(&self, mut op: Value) -> Value {
        op["song"] = json!(self.song_id);
        op
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let ops = delete_ops(&s, &self.sel);
        if !ops.is_empty() && !self.read_only() {
            self.ask = Some(Ask::Takes(ops.into_iter().map(|o| self.asked(o)).collect()));
            cx.notify();
        }
    }

    /// Enter or Space on a focused lane header: a swipe marked on it becomes the comp, else the whole take plays.
    fn lane_enter(&mut self, at: (usize, usize, usize), cx: &mut Context<Self>) {
        if self.mark.is_some_and(|m| (m.t, m.c, m.k) != at) {
            self.mark = None;
        }
        self.lane = Some(at);
        if !self.read_only() {
            self.enter(cx);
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
        self.track = Some(ch.track.to_string());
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

    // ---------- copy, paste, import

    /// Runs `make` on a thread of its own (it reads and writes audio), then sends what it made, or says why not.
    fn off_thread(make: impl FnOnce() -> Result<JamCmd, String> + Send + 'static, cx: &mut Context<Self>) {
        let then = |s: &mut Self, got| match got {
            Ok(c) => s.send(c),
            Err(e) => s.status = Some(e),
        };
        Self::off_thread_then(make, then, cx);
    }

    /// [`Self::off_thread`], with what it made (or why not) to `then`.
    fn off_thread_then(
        make: impl FnOnce() -> Result<JamCmd, String> + Send + 'static,
        then: impl FnOnce(&mut Self, Result<JamCmd, String>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(make()); // the view went: nobody waits
        });
        cx.spawn(async move |this, cx| {
            let got = rx.await.unwrap_or_else(|_| Err("it stopped unexpectedly".into()));
            let _ = this.update(cx, |s, cx| {
                then(s, got);
                cx.notify();
            });
        })
        .detach();
    }

    /// Ctrl/⌘ + C: the selected regions, kept for Paste.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        self.copied = model::picked(&s, &self.sel)
            .into_iter()
            .map(|(t, c)| (t.id.clone(), c.raw.clone()))
            .collect();
        if !self.copied.is_empty() {
            let n = self.copied.len();
            let how = Some(keymap::hint(cx, Do::Paste))
                .filter(|k| !k.is_empty())
                .unwrap_or_else(|| "Paste".into());
            self.status = Some(if n == 1 {
                format!("Copied the take: {how} pastes it at the playhead.")
            } else {
                format!("Copied {n} takes: {how} pastes them at the playhead.")
            });
            cx.notify();
        }
    }

    /// Ctrl/⌘ + V: the copied regions at the playhead, each on its own track: a `copy` in the room, on the same file (no
    /// upload, so nothing counts against the room), and in undo like any edit.
    fn paste(&mut self, cx: &mut Context<Self>) {
        if self.read_only() || self.copied.is_empty() {
            return;
        }
        let at = self.now();
        let ops = pasted(&self.copied, at)
            .into_iter()
            .map(|(track, clip, start)| json!({ "do": "copy", "track": track, "clip": clip["id"], "start": start }))
            .collect();
        self.ops(ops);
        cx.notify();
    }

    /// Test copies only (`--open-jam`): these files on new tracks, and the mode asked for.
    pub(super) fn demo_load(&mut self, files: &[PathBuf], mode: Option<&str>, cx: &mut Context<Self>) {
        self.import(files, 0.0, None, cx);
        match mode {
            Some("mix") => self.set_mix(true, cx),
            Some("chat") => self.side = side::Side::Chat,
            Some("notes") => self.side = side::Side::Notes,
            _ => {}
        }
    }

    /// Audio files onto the song at `start`: onto `track`, or each onto a new track named after it.
    fn import(&mut self, paths: &[PathBuf], start: f64, track: Option<&Value>, cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        for path in paths {
            let path = path.clone();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map_or_else(String::new, str::to_ascii_lowercase);
            let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("Import").to_owned();
            if matches!(ext.as_str(), "mid" | "midi") {
                self.import_midi(&path, &name, start);
                continue;
            }
            if !EXTS.contains(&ext.as_str()) {
                self.status = Some(format!(
                    "{name}: only audio files go on a song (WAV, FLAC, MP3, Ogg, AIFF) or MIDI (.mid)."
                ));
                continue;
            }
            let (track, song) = (track.cloned(), self.song_id.clone().unwrap_or_default());
            Self::off_thread(move || read_import(song, path, ext, name, start, track), cx);
        }
        cx.notify();
    }

    /// Import…: the file dialog, then onto new tracks at the playhead (its nearest beat with Snap).
    fn import_picked(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        let at = self.drop_at(self.now());
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let _ = this.update(cx, |s, cx| s.import(&paths, at, None, cx));
        })
        .detach();
    }

    /// Where a dropped or imported file lands: the nearest beat with Snap (today's).
    fn drop_at(&self, p: f64) -> f64 {
        match &self.song {
            Some(s) if self.snap => (p.max(0.0) / s.beat()).round() * s.beat(),
            _ => p.max(0.0),
        }
    }

    /// Files dropped on the lanes: on a track's lane onto it, below the tracks onto new ones, where they fell.
    fn dropped(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        let (x, y) = self.local(window.mouse_position());
        let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
        let track = match hit(&s, &self.geo, &rows, &self.folders, x, y, self.y0) {
            Hit::Region { t, .. } | Hit::Lane { t, .. } | Hit::Empty { t } => {
                s.tracks.get(t).filter(|t| !t.instrument).map(|t| t.id.clone())
            }
            _ => None,
        };
        let at = self.drop_at(self.geo.at(x.max(0.0)));
        self.import(paths.paths(), at, track.as_ref(), cx);
    }

    /// Where files being dragged in would land: a bar on their track's row (below the tracks: a new one).
    fn file_ghost(&self, rows: &[Row], cx: &App) -> Option<gpui::Div> {
        if !cx.has_active_drag() {
            return None;
        }
        let s = self.song.as_ref()?;
        let (x, y) = self.pointer?;
        let (x, y) = self.local(point(x, y));
        if x < 0.0 || x > self.geo.width || y < RULER_H {
            return None;
        }
        let track = match hit(s, &self.geo, rows, &self.folders, x, y, self.y0) {
            Hit::Region { t, .. } | Hit::Lane { t, .. } | Hit::Empty { t } => {
                Some(t).filter(|t| s.tracks.get(*t).is_some_and(|t| !t.instrument))
            }
            _ => None,
        };
        let (top, h) = ghost_row(rows, track);
        let left = self.geo.x(self.drop_at(self.geo.at(x.max(0.0)))) as f32;
        Some(
            div()
                .absolute()
                .left(u(left))
                .top(u(RULER_H + top - self.y0))
                .w(u(120.))
                .h(u(h))
                .rounded_sm()
                .bg(alpha(pal().accent, 0.25))
                .border_l_2()
                .border_color(rgb(pal().accent))
                .p_1()
                .text_size(u(11.))
                .text_color(rgb(pal().text))
                .child(if track.is_some() {
                    "Drop here"
                } else {
                    "Drop: a new track"
                }),
        )
    }

    // ---------- the pointer

    /// The pointer from the lanes' top-left (the ruler's top).
    fn local(&self, p: gpui::Point<Pixels>) -> (f64, f32) {
        let b = self.bounds.get();
        (f64::from(un(p.x - b.origin.x)), un(p.y - b.origin.y))
    }

    #[allow(clippy::too_many_lines)] // one match over what was pressed
    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(s) = self.song.clone() else { return };
        let (x, y) = self.local(e.position);
        let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
        let add = e.modifiers.shift || e.modifiers.secondary(cx);
        self.free = free_of(e.modifiers, cx);
        self.moved = false;
        self.status = None;
        if y >= RULER_H {
            let at = y - RULER_H + self.y0;
            let i = rows.iter().position(|r| (r.y..r.y + r.h).contains(&at));
            if let Some(t) = i.and_then(|i| s.tracks.get(i)) {
                self.track = Some(t.id.to_string());
            }
        }
        let ro = self.read_only();
        let brace = |punch: bool, was: Option<(f64, f64)>, at: f64| {
            let near = |p: f64| (self.geo.x(p) - x).abs() < 6.0;
            let mode = match was {
                Some((a, _)) if near(a) => CycleMode::Start,
                Some((_, b)) if near(b) => CycleMode::End,
                Some((a, b)) if (a..b).contains(&at) => CycleMode::Move,
                _ => CycleMode::Draw,
            };
            Some(Drag::Cycle {
                punch,
                mode,
                from: at,
                was,
                now: at,
            })
        };
        self.drag = match hit(&s, &self.geo, &rows, &self.folders, x, y, self.y0) {
            Hit::Cycle(at) => brace(false, self.cycle, at),
            Hit::Punch(at) if self.rec.punch && !ro => brace(true, self.rec.range, at),
            Hit::Ruler(at) | Hit::Punch(at) => {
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
                            .collect::<Vec<_>>();
                        let grab = picks.iter().position(|p| (p.0, p.1) == (t, c)).unwrap_or(0);
                        Some(Drag::Move {
                            picks,
                            from: self.geo.at(x),
                            by: 0.0,
                            t0: t,
                            dt: 0,
                            grab,
                            copy: e.modifiers.alt,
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
                // an empty lane: a click clears the selection and seeks there (today's); a drag draws a marquee
                if !add {
                    self.sel.clear();
                }
                self.lane = None;
                let (at, top) = (self.geo.at(x), y - RULER_H + self.y0);
                Some(Drag::Marquee {
                    x0: at,
                    y0: top,
                    x1: at,
                    y1: top,
                })
            }
        };
        self.drag_tick = self.drag.is_some().then(|| Self::every_frame(Self::drag_scroll, cx));
        cx.notify();
    }

    /// Right-click: a region's menu (selecting it first), or the lanes' (Paste, Import…).
    fn context_menu(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone() else { return };
        if self.read_only() {
            return;
        }
        let (x, y) = self.local(e.position);
        let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
        let me = cx.weak_entity();
        let act = |f: fn(&mut Self, &mut Context<Self>)| {
            let me = me.clone();
            move |_: &mut Window, cx: &mut App| {
                me.update(cx, f).ok();
            }
        };
        let paste = paste_item(&me, cx);
        let note = |label: &'static str, mode: notes::Mode| {
            let me = me.clone();
            MenuItem::new(label, move |w, cx| {
                me.update(cx, |s, cx| s.compose_note(mode.clone(), w, cx)).ok();
            })
        };
        let here = self.geo.at(x).max(0.0);
        let items = if y < RULER_H {
            let mut items = vec![note("Add note here", notes::Mode::At(here, 0.0, None))];
            if let Some((a, b)) = self.cycle.filter(|_| self.cycle_on) {
                items.push(note("Add note on the cycle", notes::Mode::At(a, b - a, None)));
            }
            items
        } else if let Hit::Region { t, c, .. } = hit(&s, &self.geo, &rows, &self.folders, x, y, self.y0) {
            let key = s.tracks[t].clips[c].key.clone();
            self.track = Some(s.tracks[t].id.to_string());
            if !self.sel.contains(&key) {
                self.sel = BTreeSet::from([key]);
            }
            let on = (s.tracks[t].id.clone(), Some(s.tracks[t].clips[c].id.clone()));
            self.take_items(Some(notes::Mode::At(here, 0.0, Some(on))), cx)
        } else {
            let mut items = vec![paste, MenuItem::new("Import audio…", act(Self::import_picked))];
            let at = y - RULER_H + self.y0;
            if let Some((t, _)) = s.tracks.iter().zip(&rows).find(|(_, r)| (r.y..r.y + r.h).contains(&at)) {
                self.track = Some(t.id.to_string());
                let on = Some((t.id.clone(), None));
                items.insert(0, note("Add note here", notes::Mode::At(here, 0.0, on)));
            }
            items
        };
        let label = if y < RULER_H { "Ruler" } else { "Take" };
        self.open_menu(label, e.position, items, window, cx);
    }

    /// The take menu, on what is selected; `here`: the note a right-click's point would add.
    fn take_items(&self, here: Option<notes::Mode>, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let me = cx.weak_entity();
        let act = |f: fn(&mut Self, &mut Context<Self>)| {
            let me = me.clone();
            move |_: &mut Window, cx: &mut App| {
                me.update(cx, f).ok();
            }
        };
        let note = me.clone();
        let mut items = vec![
            MenuItem::new("Split at the playhead", act(|s, cx| s.with_song(split_ops, cx)))
                .hint(keymap::hint(cx, Do::Split)),
            MenuItem::new(
                "Join with the next part",
                act(|s, cx| s.with_song(|s, sel, _| join_ops(s, sel), cx)),
            ),
            MenuItem::new("Copy", act(Self::copy)).hint(keymap::hint(cx, Do::Copy)),
            paste_item(&me, cx),
            match here {
                Some(mode) => MenuItem::new("Add note here", move |w, cx| {
                    note.update(cx, |s, cx| s.compose_note(mode.clone(), w, cx)).ok();
                }),
                None => MenuItem::new("Add note", move |w, cx| {
                    note.update(cx, |s, cx| s.compose_note(notes::Mode::New, w, cx)).ok();
                })
                .hint(keymap::hint(cx, Do::Note)),
            },
            MenuItem::new(
                "Gain back to 0 dB",
                act(|s, cx| s.with_song(|s, sel, _| gain_ops(s, sel, None), cx)),
            ),
            MenuItem::new("Delete…", act(Self::delete))
                .hint(keymap::hint(cx, Do::Delete))
                .danger(),
        ];
        let to = self.track_subs(cx);
        items.splice(items.len() - 1..items.len() - 1, to);
        items
    }

    /// "Move to track" and "Copy to track", with the tracks that take the selected regions.
    fn track_subs(&self, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let me = cx.weak_entity();
        let Some(s) = self.song.as_deref() else {
            return Vec::new();
        };
        [("Move to track", false), ("Copy to track", true)]
            .into_iter()
            .filter_map(|(label, copy)| {
                let subs: Vec<MenuItem> = model::onto(s, &self.sel, copy)
                    .into_iter()
                    .map(|(t, ops)| {
                        let me = me.clone();
                        MenuItem::new(t.name.clone(), move |_, cx| {
                            me.update(cx, |s, _| s.ops(ops.clone())).ok();
                        })
                    })
                    .collect();
                (!subs.is_empty()).then(|| MenuItem::sub(label, subs))
            })
            .collect()
    }

    #[allow(clippy::too_many_lines)] // one branch per thing being dragged
    fn mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.lcd_move(e, cx) {
            return;
        }
        // the button went up where no mouse-up reaches us (over the title bar): the header or the edge is let go
        if e.pressed_button != Some(MouseButton::Left) && (self.size_drag.is_some() || self.reorder.is_some()) {
            let up = MouseUpEvent {
                button: MouseButton::Left,
                position: e.position,
                modifiers: e.modifiers,
                click_count: 1,
            };
            self.mouse_up(&up, window, cx);
            return;
        }
        if let Some((key, y, h0)) = self.size_drag.clone() {
            let h = model::clamp_h(h0 as f32 + self.local(e.position).1 - y);
            self.live.insert(key, h);
            cx.notify();
            return;
        }
        if self.mark_drag.is_some() {
            let (x, beat) = (self.local(e.position).0, self.song.as_ref().map(|s| s.beat()));
            let at = self.geo.at(x);
            if let (Some((_, b)), Some(beat)) = (&mut self.mark_drag, beat) {
                *b = (at / beat).round().max(0.0) as u32;
            }
            cx.notify();
            return;
        }
        if self.note_drag.is_some() {
            let x = self.local(e.position).0;
            let at = self
                .song
                .as_ref()
                .map(|s| model::snap(s, self.geo.at(x).max(0.0), !self.snap));
            if let (Some(d), Some(at)) = (&mut self.note_drag, at) {
                *d = (d.0.clone(), at, true);
            }
            cx.notify();
            return;
        }
        if let Some((f, _, g)) = self.lifted() {
            let y = self.local(e.position).1 - RULER_H + self.y0;
            // a press that barely stirs is a click (the menu), not a drag
            self.moved = self.moved
                || self.song.as_ref().is_some_and(|s| {
                    let rows = rows(s, self.size(), self.own_heights(), &self.folders);
                    rows.get(f).is_some_and(|r| (y - r.y - g).abs() > 4.0)
                });
            if let Some(r) = &mut self.reorder {
                r.1 = y;
            }
            cx.notify();
            return;
        }
        let Some(s) = self.song.clone() else { return };
        let (x, y) = self.local(e.position);
        // a region's drag changes the picture only when it lands somewhere else: with Snap, a beat at a time
        let before = (self.drag_mark(&s), self.drag_ops_now(&s), self.geo.x0, self.y0);
        if self.drag.is_none() {
            // the pointer's shape says what a press would do there
            let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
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
        }
        if e.pressed_button != Some(MouseButton::Left) {
            return;
        }
        self.moved = true;
        self.free = free_of(e.modifiers, cx);
        self.drag_at = (x, y, e.modifiers.alt);
        self.drag_to(&s, x, y, e.modifiers.alt);
        self.edge_step(&s, x, y);
        if before.0.is_none() || before != (self.drag_mark(&s), self.drag_ops_now(&s), self.geo.x0, self.y0) {
            cx.notify();
        }
    }

    /// The drag under way, taken to the pointer at `(x, y)`.
    fn drag_to(&mut self, s: &Song, x: f64, y: f32, alt: bool) {
        let at = self.geo.at(x);
        let size = self.size();
        let own = self.own_heights().clone();
        let y0 = self.y0;
        let Some(d) = &mut self.drag else { return };
        match d {
            Drag::Move {
                from, by, t0, dt, copy, ..
            } => {
                *copy = alt;
                *by = at - *from;
                let rows = rows(s, size, &own, &self.folders);
                *dt = row_at(&rows, y - RULER_H + y0).cast_signed() - (*t0).cast_signed();
            }
            Drag::Trim { to, .. } | Drag::Fade { to, .. } => *to = at,
            Drag::Swipe { x1, .. } => *x1 = at,
            Drag::Cycle { now, .. } => *now = at,
            Drag::Scrub => self.seek(at),
            Drag::Marquee { x1, y1, .. } => {
                *x1 = at;
                *y1 = y - RULER_H + y0;
            }
        }
    }

    /// One step of the scroll a drag held past an edge asks for; whether the view moved.
    fn edge_step(&mut self, s: &Song, x: f64, y: f32) -> bool {
        let was = (self.geo.x0, self.y0);
        // a drag past the edge scrolls the view
        if x > self.geo.width - 8.0 {
            self.geo.scroll(12.0);
        } else if x < 8.0 && self.geo.x0 > 0.0 {
            self.geo.scroll(-12.0);
        }
        // on the way to another track: the top and bottom edges scroll too
        if matches!(&self.drag, Some(Drag::Move { dt, .. }) if *dt != 0) {
            let total = rows(s, self.size(), self.own_heights(), &self.folders)
                .last()
                .map_or(0.0, |r| r.y + r.h);
            let view = un(self.bounds.get().size.height) - RULER_H;
            self.y0 = edge_scroll(self.y0, y - RULER_H, view, total);
        }
        was != (self.geo.x0, self.y0)
    }

    /// One frame of a drag held still at an edge; false once it's let go.
    fn drag_scroll(&mut self, cx: &mut Context<Self>) -> bool {
        let (true, Some(s)) = (self.drag.is_some(), self.song.clone()) else {
            return false;
        };
        let (x, y, alt) = self.drag_at;
        // a press that never moved is a click, even at an edge
        if self.moved && self.edge_step(&s, x, y) {
            self.drag_to(&s, x, y, alt);
            cx.notify();
        }
        true
    }

    /// What a drag would send now, or why not: the song's own refusals, and a track someone else records on.
    fn drag_ops(&self, s: &Song, d: &Drag) -> Result<Vec<Value>, String> {
        let ops = ops_of(s, d, self.free || !self.snap)?;
        let locks = self.vm.open.as_ref().map_or(&[][..], |o| o.locks.as_slice());
        for id in ops.iter().flat_map(|o| [o.get("track"), o.get("to")]).flatten() {
            if let Some(l) = locks
                .iter()
                .find(|l| !l.mine && l.tracks.as_ref().is_none_or(|t| t.contains(id)))
            {
                let name = s.tracks.iter().find(|t| t.id == *id).map_or("", |t| t.name.as_str());
                return Err(format!("{} is recording on “{name}”: wait for the take.", l.name));
            }
        }
        Ok(ops)
    }

    fn drag_ops_now(&self, s: &Song) -> Option<Result<Vec<Value>, String>> {
        self.drag.as_ref().map(|d| self.drag_ops(s, d))
    }

    /// The dragged region's tag (bar.beat and time, or why it can't go there), its track row, its sample, and whether
    /// the grid line there lights up.
    fn drag_mark(&self, s: &Song) -> Option<(String, usize, f64, bool)> {
        let d = self.drag.as_ref().filter(|_| self.moved)?;
        let free = self.free || !self.snap;
        let (row, at) = model::drag_at(s, d, free)?;
        if let Err(e) = self.drag_ops(s, d) {
            return Some((e, row, at, false));
        }
        let (bar, beat, _) = s.bar_beat(at);
        let mut text = format!("{bar}.{beat} · {}", model::clock(at));
        if let Drag::Move { dt, copy, .. } = d {
            if let Some(t) = s.tracks.get(row).filter(|_| *dt != 0) {
                let _ = write!(text, " → {}", t.name);
            }
            if *copy {
                text.push_str(" · copy");
            }
        }
        Some((text, row, at, !free))
    }

    /// The tag over a dragged region and the grid line it snaps to. Both simply appear: nothing to reduce.
    fn drag_overlay(&self, rows: &[Row]) -> Vec<gpui::AnyElement> {
        let Some((text, row, at, lit)) = self.song.as_deref().and_then(|s| self.drag_mark(s)) else {
            return Vec::new();
        };
        let x = self.geo.x(at);
        let top = RULER_H + rows.get(row).map_or(0.0, |r| r.y) - self.y0;
        // kept inside the lanes: about 6 px a letter
        let left = x.min(self.geo.width - 6.5 * text.chars().count() as f64).max(0.0);
        let line = (lit && (0.0..=self.geo.width).contains(&x)).then(|| {
            div()
                .debug_selector(|| "jam-snap-line".into())
                .absolute()
                .left(u(x as f32))
                .top(u(RULER_H))
                .bottom_0()
                .w(u(1.))
                .bg(rgb(pal().accent))
                .into_any_element()
        });
        let tag = div()
            .id("jam-drag-tag")
            .debug_selector(|| "jam-drag-tag".into())
            .role(Role::Label)
            .aria_label(SharedString::from(text.clone()))
            .absolute()
            .left(u(left as f32))
            .top(u((top - 15.).max(0.)))
            .px(u(5.))
            .rounded_sm()
            .border_1()
            .border_color(rgb(pal().accent))
            .bg(rgb(pal().deep))
            .font_family(MONO)
            .text_size(u(10.))
            .line_height(u(14.))
            .whitespace_nowrap()
            .child(text)
            .into_any_element();
        line.into_iter().chain([tag]).collect()
    }

    /// Lifts track `i` by its grip, `y` in the tracks and `grab` down its header.
    /// The lifted header's place now: a friend's edit may have moved it since it was picked up.
    fn lifted(&self) -> Option<(usize, f32, f32)> {
        lifted_at(self.song.as_deref()?, self.reorder.as_ref())
    }

    fn lift(&mut self, id: String, y: f32, grab: f32, cx: &mut Context<Self>) {
        self.reorder = Some((id, y, grab));
        self.moved = false;
        self.reorder_tick = Some(Self::every_frame(Self::reorder_scroll, cx));
        cx.notify();
    }

    /// Runs `step` every frame until it says stop (or the task is dropped).
    fn every_frame(step: fn(&mut Self, &mut Context<Self>) -> bool, cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(16))
                    .await;
                if !this.update(cx, step).unwrap_or(false) {
                    break;
                }
            }
        })
    }

    /// One frame of a lifted header held near the top or bottom edge; false once it's let go.
    fn reorder_scroll(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some((_, y, g)), Some(s)) = (self.lifted(), self.song.clone()) else {
            return false;
        };
        if self.moved {
            let total = rows(&s, self.size(), self.own_heights(), &self.folders)
                .last()
                .map_or(0.0, |r| r.y + r.h);
            let (py, view) = (y - self.y0, un(self.bounds.get().size.height) - RULER_H);
            let y0 = edge_scroll(self.y0, py, view, total);
            if (y0 - self.y0).abs() > f32::EPSILON {
                self.y0 = y0;
                if let Some(r) = &mut self.reorder {
                    *r = (std::mem::take(&mut r.0), py + y0, g);
                }
                cx.notify();
            }
        }
        true
    }

    /// The track's menu (its ⋯, its grip's click, or a right-click on its header).
    fn track_menu(&mut self, i: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.song.clone().filter(|_| !self.read_only()) else {
            return;
        };
        let (n, Some(t)) = (s.tracks.len(), s.tracks.get(i)) else {
            return;
        };
        let me = cx.weak_entity();
        let mv = |label: &'static str, key: &'static str, down: bool| {
            let (me, id) = (me.clone(), t.id.to_string());
            MenuItem::new(label, move |_, cx| {
                me.update(cx, |s, _| s.step_track(&id, down)).ok();
            })
            .hint(key)
        };
        let mut items: Vec<MenuItem> = [
            (i > 0).then(|| mv("Move up", "↑", false)),
            (i + 1 < n).then(|| mv("Move down", "↓", true)),
        ]
        .into_iter()
        .flatten()
        .collect();
        items.extend(self.track_items(t, cx));
        self.open_menu("Track", at, items, window, cx);
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.lcd_up(window, cx) {
            return;
        }
        if let Some((id, beat)) = self.mark_drag.take() {
            let moved = self
                .song
                .as_ref()
                .and_then(|s| s.marks.iter().find(|m| m.id == id))
                .is_some_and(|m| m.at != beat);
            if moved {
                self.send(JamCmd::Op(json!({ "do": "marker", "marker": id, "at": beat })));
            }
            cx.notify();
            return;
        }
        if let Some((id, at, moved)) = self.note_drag.take() {
            let was = self
                .song
                .as_ref()
                .and_then(|s| s.notes.iter().find(|n| n.id == id))
                .map(|n| n.at);
            if !moved {
                self.side = side::Side::Notes;
            } else if was.is_some_and(|w| (w - at).abs() >= 1.0) {
                self.send(JamCmd::Op(json!({ "do": "comment", "comment": id, "at": at as u32 })));
            }
            cx.notify();
            return;
        }
        if let Some((key, ..)) = self.size_drag.take() {
            let h = self.live.get(&key).copied();
            self.set_track_h(&key, h);
            cx.notify();
            return;
        }
        if self.reorder.is_some() {
            let lifted = self.lifted();
            self.reorder = None;
            self.reorder_tick = None;
            let Some((f, py, _)) = lifted else {
                return cx.notify(); // deleted under the pointer
            };
            if !self.moved {
                self.track_menu(f, e.position, window, cx);
            } else if let Some(s) = self.song.clone() {
                let to = drop_index(&rows(&s, self.size(), self.own_heights(), &self.folders), f, py);
                self.move_track(f, to);
            }
            cx.notify();
            return;
        }
        let Some(d) = self.drag.take() else { return };
        match d {
            Drag::Cycle {
                punch,
                mode,
                from,
                was,
                now,
            } => {
                if !self.moved && mode != CycleMode::Draw {
                    // a click on a brace toggles it (Cycle, or Punch)
                    if punch {
                        self.rec.punch = !self.rec.punch;
                    } else {
                        self.cycle_on = !self.cycle_on;
                    }
                } else if let Some(s) = self.song.clone().filter(|_| self.moved) {
                    if punch {
                        self.rec.range = Some(self.punch_after(&s, mode, from, was, now));
                    } else {
                        self.cycle = Some(cycle_after(&s, mode, from, was, now));
                        self.cycle_on = true;
                    }
                }
            }
            Drag::Marquee { x0, y0, x1, y1 } => {
                if self.moved {
                    let s = self.song.clone();
                    if let Some(s) = s {
                        let rows = rows(&s, self.size(), self.own_heights(), &self.folders);
                        self.sel.extend(marquee(&s, &rows, (x0, x1), (y0, y1)));
                    }
                } else {
                    self.seek(x0.max(0.0));
                }
            }
            d if self.moved => self.finish(&d),
            _ => {}
        }
        cx.notify();
    }

    fn finish(&mut self, d: &Drag) {
        let Some(s) = self.song.clone() else { return };
        match self.drag_ops(&s, d) {
            Ok(ops) => self.ops(ops),
            Err(e) => self.status = Some(e),
        }
    }

    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(20.));
        let (dx, dy) = (f64::from(f32::from(d.x)), f32::from(d.y));
        let (x, _) = self.local(e.position);
        if e.modifiers.secondary(cx) || e.modifiers.control {
            // Ctrl/⌘ + wheel (Windows' trackpad pinch) zooms around the pointer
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
                rows(s, self.size(), self.own_heights(), &self.folders)
                    .last()
                    .map_or(0.0, |r| r.y + r.h)
            });
            let view = un(self.bounds.get().size.height) - RULER_H;
            self.y0 = (self.y0 - dy).clamp(0.0, (total - view + 40.0).max(0.0));
        }
        cx.notify();
    }

    /// Leaves the open song: stops it here (the others play on) and closes it.
    pub fn close_song(&mut self) {
        self.stop_playing();
        self.send(JamCmd::Close);
    }

    /// The transport and a take end, as before the song goes.
    fn stop_playing(&mut self) {
        if self.vm.together.play.as_ref().is_some_and(|p| p.joined) {
            self.send(JamCmd::LeavePlay);
        }
        self.transport.stop(Instant::now(), None);
        self.player.stop();
        self.rec_stopped();
    }

    /// The open song.
    pub(super) fn open_id(&self) -> Option<String> {
        self.song_id.clone()
    }

    /// A song is open (not the song list).
    pub fn has_song(&self) -> bool {
        self.vm.open.is_some()
    }

    /// A trackpad's pinch (macOS) zooms around its centre.
    fn pinch(&mut self, e: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (x, _) = self.local(e.position);
        self.geo.zoom(f64::from(1.0 + e.delta).max(0.1), x);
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
    small(quiet(id, label)).aria_label(SharedString::from(tip.to_owned()))
}

/// The shared lamp as a small button of its own width: a head's ⋯, the arm and voice chips.
pub(super) fn chip(
    id: impl Into<gpui::ElementId>,
    tip: String,
    on: bool,
    color: u32,
    h: f32,
) -> gpui::Stateful<gpui::Div> {
    lamp(id, tip, "", on, color)
        .role(Role::Button)
        .flex_none()
        .h(u(h))
        .px(u(7.))
        .gap(u(4.))
}

/// "1 track", "2 tracks".
fn tracks_label(n: usize) -> String {
    format!("{n} track{}", if n == 1 { "" } else { "s" })
}

/// A dark well the bar's controls sit in.
fn bar_well() -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(u(2.))
        .p(u(3.))
        .rounded(u(9.))
        .bg(rgb(well_color()))
        .border_1()
        .border_color(rgb(line()))
        .shadow(vec![shadow(1., 3., if light() { 0.15 } else { 0.35 }, true)])
}

/// Why no other track takes the selected regions.
fn no_track_takes(s: &Song, sel: &BTreeSet<String>) -> &'static str {
    let picks = model::picked(s, sel);
    let midi = picks.iter().filter(|(t, _)| t.instrument).count();
    if midi == 0 {
        "No other audio track to take this: add one first."
    } else if midi == picks.len() {
        "No other instrument track to take this: add one first."
    } else {
        "Audio and MIDI regions can't go on one track: pick one kind."
    }
}

type Step = fn(&Song, &BTreeSet<String>, f64) -> Vec<Value>;

impl JamView {
    fn render_list(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let labels: Vec<SharedString> = self
            .vm
            .songs
            .iter()
            .map(|r| {
                let tracks = tracks_label(r.tracks as usize);
                let new = if r.news { " · ● new" } else { "" };
                let kept = if r.kept { " · on this device" } else { "" };
                let voice = match self.vm.voices.get(&r.id).map_or(0, Vec::len) {
                    0 => String::new(),
                    n => format!(" · {n} in jam voice"),
                };
                let chat = match self.song_chat_look(&r.id) {
                    (0, _) => String::new(),
                    (n, 0) => format!(" · {n} new in chat"),
                    (n, m) => format!(" · {n} new in chat, {m} mentioning you"),
                };
                format!("{} — {} · {tracks}{new}{kept}{voice}{chat}", r.name, r.by).into()
            })
            .collect();
        let row = self.row.filter(|r| *r < labels.len());
        let (t1, t2) = (cx.weak_entity(), cx.weak_entity());
        let look = self.song_row_look(row, cx);
        let songs = crate::widgets::list_picking_with(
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
                t2.update(cx, |s, cx| {
                    if let Some(id) = s.vm.songs.get(i).map(|r| r.id.clone()) {
                        s.open_asked(&id, cx);
                    }
                })
                .ok();
            }),
            look,
        );
        let picked = row.and_then(|r| self.vm.songs.get(r)).map(|r| r.id.clone());
        let mut bar = div()
            .flex()
            .gap_2()
            .child(
                btn("jam-new", "+ New song", "New song").on_click(cx.listener(|s, _, _, cx| {
                    s.show(None, cx);
                    s.send(JamCmd::New {
                        name: None,
                        bpm: None,
                        beats: None,
                    });
                })),
            );
        if let Some(id) = picked {
            let (a, b, c) = (id.clone(), id.clone(), id);
            if self.song_chat_unread(&c) {
                bar = bar.child(
                    btn("jam-song-read", "Mark as read", "Mark the song's chat as read")
                        .on_click(cx.listener(move |s, _, _, _| s.song_read(&c))),
                );
            }
            bar = bar
                .child(
                    btn("jam-dup", "Duplicate", "Duplicate song").on_click(cx.listener(move |s, _, _, cx| {
                        s.show(None, cx);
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
            .child(div().text_size(u(18.)).child("Jam room"))
            .child(bar)
            .child(if labels.is_empty() {
                div()
                    .text_color(rgb(pal().muted))
                    .child("No songs yet. + New song starts one.")
                    .into_any_element()
            } else {
                songs.into_any_element()
            })
            .children(self.space.clone())
            .children(self.render_ask(cx))
            .children(self.render_status())
    }

    /// Move N takes to Google Drive (with its progress and Cancel), and the takes the room won't take: Retry, Save to a
    /// file, Discard (#1007).
    #[allow(clippy::too_many_lines)] // one flat element tree
    fn render_transfers(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        if let Some(m) = self.vm.moving {
            let line = if m.cancel {
                "Stopping after this take…".to_owned()
            } else {
                format!("Moving take {} of {} to Google Drive…", m.at, m.total)
            };
            rows.push(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().id("jam-moving").role(Role::Status).child(line))
                    .when(!m.cancel, |d| {
                        d.child(
                            btn("jam-move-cancel", "Cancel", "Cancel moving takes to Google Drive")
                                .on_click(cx.listener(|s, _, _, _| s.send(JamCmd::CancelMove))),
                        )
                    })
                    .into_any_element(),
            );
        } else if let Some(n) = self.vm.open.as_ref().map(|o| o.movable).filter(|n| *n > 0)
            && !self.read_only()
        {
            let label = if n == 1 {
                "Move 1 take to Google Drive".to_owned()
            } else {
                format!("Move {n} takes to Google Drive")
            };
            rows.push(
                btn("jam-move-drive", label.clone(), &label)
                    .on_click(cx.listener(|s, _, _, _| s.send(JamCmd::MoveToDrive)))
                    .into_any_element(),
            );
        }
        let n = self.xfer.loading.len();
        if n > 0 {
            let w = if n == 1 { "take" } else { "takes" };
            let list = self.xfer.chip.clone();
            rows.push(
                div()
                    .id("jam-loading")
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{n} {w} still loading: list them")))
                    .focusable()
                    .tab_stop(true)
                    .cursor(CursorStyle::PointingHand)
                    .child(format!("{n} {w} still loading"))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        let me = cx.weak_entity();
                        let items = list
                            .iter()
                            .map(|(key, name, p, at)| {
                                let (me, key, at) = (me.clone(), key.clone(), *at);
                                MenuItem::new(name.clone(), move |_, cx| {
                                    me.update(cx, |s, cx| {
                                        s.sel = BTreeSet::from([key.clone()]);
                                        s.geo.x0 = (at - s.geo.width / s.geo.pps * RATE / 4.).max(0.);
                                        cx.notify();
                                    })
                                    .ok();
                                })
                                .hint(p.map_or_else(|| "…".to_owned(), |p| format!("{}%", (p * 100.).round())))
                            })
                            .collect();
                        s.open_menu("Still loading", e.position(), items, w, cx);
                    }))
                    .into_any_element(),
            );
        }
        for t in &self.vm.transfers {
            if let Some(blob) = t.id.strip_prefix("fetch:") {
                // a download that stalled or failed: its words, and Retry
                let blob = blob.to_owned();
                rows.push(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(div().child(format!("{}: {}", t.name, t.error.clone().unwrap_or_default())))
                        .child(
                            btn(
                                SharedString::from(format!("jam-retry-fetch-{blob}")),
                                "Retry",
                                "Download this file again",
                            )
                            .on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::RetryFetch(blob.clone())))),
                        )
                        .into_any_element(),
                );
                continue;
            }
            let Some(id) = t.id.parse::<i64>().ok() else { continue };
            let name = self.transfer_name(t);
            let mut row = div().flex().gap_2().items_center().child(div().child(match &t.error {
                Some(e) => format!("{name}: {e}"),
                None => format!("{} {name}…", if t.up { "Uploading" } else { "Downloading" }),
            }));
            if t.error.is_some() {
                row = row.child(
                    btn(
                        SharedString::from(format!("jam-retry-{id}")),
                        "Retry",
                        "Upload this take again",
                    )
                    .on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::Retry(id)))),
                );
                if let Some(path) = t.path.clone() {
                    let name = t.name.clone();
                    row = row.child(
                        btn(
                            SharedString::from(format!("jam-save-{id}")),
                            "Save to a file",
                            "Save this take to a file",
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let (path, name) = (path.clone(), name.clone());
                            cx.spawn(async move |this, cx| {
                                let said = match crate::jam_export::save_file(path, &name, cx).await {
                                    Ok(Some(to)) => format!("Saved to {}.", to.display()),
                                    Ok(None) => return,
                                    Err(e) => e,
                                };
                                let _ = this.update(cx, |s, cx| {
                                    s.status = Some(said);
                                    cx.notify();
                                });
                            })
                            .detach();
                        })),
                    );
                }
                row = row.child(
                    btn(
                        SharedString::from(format!("jam-discard-{id}")),
                        "Discard",
                        "Discard this take",
                    )
                    .on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::Discard(id)))),
                );
            }
            rows.push(row.into_any_element());
        }
        (!rows.is_empty()).then(|| {
            div()
                .id("jam-transfers")
                .role(Role::Group)
                .aria_label("Transfers")
                .flex()
                .flex_col()
                .gap_1()
                .px_2()
                .py_1()
                .text_color(rgb(pal().muted))
                .children(rows)
        })
    }

    fn render_status(&self) -> Option<gpui::Stateful<gpui::Div>> {
        let o = self.vm.open.as_ref();
        let mut lines: Vec<String> = Vec::new();
        lines.extend(self.status.clone());
        lines.extend(self.vm.status.clone());
        if o.is_some_and(|o| o.offline) {
            lines.push("Offline: edits wait for the room.".into());
        }
        let taken = self.taken_over();
        lines.extend(taken.clone());
        for l in o.map_or(&[][..], |o| o.locks.as_slice()) {
            if !l.mine {
                if taken.is_none() {
                    lines.push(format!("{} is recording.", l.name));
                }
            } else if self.vm.rec_muted {
                lines.push("You are recording: muted in voice while recording.".into());
            }
        }
        (!lines.is_empty()).then(|| {
            div()
                .id("jam-status")
                .role(Role::Status)
                .px_2()
                .text_color(rgb(pal().muted))
                .child(lines.join("  ·  "))
        })
    }

    /// Where the take a delete was asked about is now (its number and region); none once it's gone.
    fn lane_now(&self, op: &Value, take: &model::Lane) -> Option<(usize, &model::Clip)> {
        let mut clips = self.song.as_deref()?.clips();
        let c = clips.find(|(_, _, c)| c.id == op["clip"])?.2;
        Some((lane_of(c, take)?, c))
    }

    /// A header's ⇱: the whole track dragged out as a file.
    fn track_grip(&self, t: &model::Track, me: &WeakEntity<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        if t.clips.is_empty() {
            return None;
        }
        let (out, song) = (self.drag_out.as_ref()?, self.src.as_ref()?);
        let (song, id) = (song.clone(), t.id.clone());
        let me = me.clone();
        let of = move |cx: &App| {
            Some(drag::Region {
                track: model::track_raw(&song, &id)?,
                song: song.clone(),
                clip: Value::Null,
                heard: me.read_with(cx, |s, _| s.heard()).unwrap_or_default(),
            })
        };
        let tip = "Drag the whole track out as a file, through your inserts";
        let label = format!("Drag {} out as a file", t.name);
        let grip = drag::grip(
            out,
            SharedString::from(format!("jam-track-out-{}", t.id)),
            label,
            of,
            false,
        );
        Some(grip.flex_none().tooltip(crate::views::people::tip(tip.to_owned())))
    }

    fn render_ask(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let mut allowed = true;
        let q = match self.ask.as_ref()? {
            Ask::Takes(ops) => {
                let ids: Vec<&Value> = ops.iter().map(|o| &o["clip"]).collect();
                let by = (self.song.iter().flat_map(|s| s.clips()))
                    .filter(|(_, _, c)| ids.contains(&&c.id))
                    .map(|(_, _, c)| c.by.as_str());
                let whose = whose(by, &self.vm.me);
                if ops.len() == 1 {
                    format!("Delete this take{whose} for everyone?")
                } else {
                    format!("Delete these {} takes{whose} for everyone?", ops.len())
                }
            }
            Ask::Song(_) => "Delete this song for everyone? Its takes and its chat go too.".to_owned(),
            Ask::Note(_) => "Delete this note for everyone?".to_owned(),
            Ask::Track(op, seen) => {
                let s = self.song.as_deref()?;
                let t = s.tracks.iter().find(|t| t.id == op["track"])?;
                allowed = !self.track_recording(t);
                track_question(&t.name, !t.clips.is_empty(), seen.len(), !allowed)
            }
            Ask::Lane(op, take) => {
                let (k, c) = self.lane_now(op, take)?;
                let by = if take.by.is_empty() { &c.by } else { &take.by };
                let whose = whose(std::iter::once(by.as_str()), &self.vm.me);
                format!("Delete Take {}{whose} of this folder for everyone?", k + 1)
            }
        };
        Some(
            div()
                .flex()
                .gap_2()
                .items_center()
                .p_2()
                .bg(rgb(pal().panel))
                .child(div().id("jam-ask").role(Role::Alert).child(q))
                .child(
                    btn("jam-ask-cancel", "Cancel", "Cancel").on_click(cx.listener(|s, _, _, cx| {
                        s.ask = None;
                        cx.notify();
                    })),
                )
                .children(allowed.then(|| {
                    btn("jam-ask-ok", "Delete", "Delete")
                        .bg(rgb(0x00d2_0f39))
                        .on_click(cx.listener(|s, _, _, cx| {
                            match s.ask.take() {
                                Some(Ask::Takes(ops)) => {
                                    s.sel.clear();
                                    s.ops(ops);
                                }
                                Some(Ask::Song(id)) => s.send(JamCmd::Delete(id)),
                                // the room takes a take by its place: looked up again just before sending
                                Some(Ask::Lane(mut op, take)) => {
                                    if let Some(k) = s.lane_now(&op, &take).map(|l| l.0) {
                                        op["lane"] = json!(k);
                                        s.send(JamCmd::Op(op));
                                    }
                                }
                                Some(Ask::Note(op) | Ask::Track(op, _)) => s.send(JamCmd::Op(op)),
                                None => {}
                            }
                            cx.notify();
                        }))
                })),
        )
    }

    #[allow(clippy::too_many_lines)] // the control bar: one flat row
    /// The room clock, the group click's tempo and the room's note: its own quiet spot over the track heads, where it
    /// moves nothing.
    fn sync_status(&self) -> String {
        (self.vm.together.sync_ms).map_or("Syncing the clock…".to_owned(), |ms| {
            format!("Clock in sync ±{ms} ms")
        })
    }

    fn together_status(&self) -> String {
        let t = &self.vm.together;
        let tempo = t.click.as_ref().map(|k| format!("{} BPM, {}/4", k.bpm, k.beats));
        [tempo, t.note.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// Plays for; then the Join offer and jam voice.
    fn render_together(&self, cx: &mut Context<Self>) -> (Option<gpui::Stateful<gpui::Div>>, Vec<gpui::AnyElement>) {
        let (mut plays_for, mut out) = (None, vec![]);
        if let Some((song, text)) = &self.join_offer {
            let song = song.clone();
            out.push(
                div()
                    .flex_none()
                    .max_w(u(180.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(u(12.))
                    .child(text.clone())
                    .into_any_element(),
            );
            out.push(
                btn("jam-join", "Join", "Open the song and play it with everyone")
                    .flex_none()
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.join(song.clone(), cx);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        // Plays for (the Song strip's picker too, in the mixer): Everyone makes the transport's Play a play for the voice channel
        if let Some(v) = self.player.mixer_vms().map(|v| v.borrow().clone()) {
            let this = cx.weak_entity();
            if let Some(text) = v.in_sync.clone() {
                let note = div().flex_none().text_xs().text_color(rgb(pal().muted)).child(text);
                out.push(note.into_any_element());
            }
            plays_for = Some(crate::mixer::plays_for_picker("jam-plays-for", &v, move |p, _, cx| {
                this.update(cx, |s, cx| s.pick_plays_for(p, cx)).ok();
            }));
        }
        if self.room_width() >= FOLD_W {
            out.extend(self.voice_button(cx));
        }
        (plays_for, out)
    }

    /// The tracks' corner: the room clock, "Saving…" and what changed since you were here.
    fn render_corner(&self, cx: &mut Context<Self>) -> gpui::Div {
        let open = self.vm.open.as_ref();
        let (news, pending) = open.map_or((0, 0), |o| (o.news.len(), o.pending));
        let line = if pending > 0 {
            "Saving…".to_owned()
        } else {
            self.together_status()
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .w_full()
            .gap(u(2.))
            .child(
                div()
                    .id("jam-together-status")
                    .role(Role::Status)
                    .w_full()
                    .truncate()
                    .child(line),
            )
            .children((news > 0).then(|| {
                btn(
                    "jam-news",
                    format!("{news} new"),
                    &keymap::tip(cx, "Step through what changed since you were here", Do::NextChange),
                )
                .py_0()
                .on_click(cx.listener(|s, _, _, cx| s.next_change(cx)))
            }))
    }

    #[allow(clippy::too_many_lines)] // the control bar: one row of controls
    fn render_bar(&self, s: &Song, pos: f64, cx: &mut Context<Self>) -> (gpui::Div, gpui::Div) {
        let (bar, beat, sub) = s.bar_beat(pos);
        let playing = self.transport.playing();
        // the tempo and meter are the song's, for everyone (the room waits them out during a take)
        let edit = |id: &'static str, label: &'static str, tip: &'static str, field: &'static str, by: f64| {
            focus_ring(div().id(id))
                .role(Role::Button)
                .aria_label(SharedString::from(tip))
                .focusable()
                .tab_stop(true)
                .px(u(3.))
                .text_size(u(14.))
                .text_color(tint(LCD_TEXT, 0.55))
                .hover(|d| d.text_color(rgb(LCD_TEXT)))
                .when(self.read_only(), |d| d.opacity(0.4))
                .child(label)
                .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                    s.step_song(field, if e.modifiers().shift { by * 10.0 } else { by }, cx);
                }))
        };
        let field = |value: String, label: &'static str| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .px(u(8.))
                .child(
                    div()
                        .font_family(MONO)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_size(u(20.))
                        .line_height(u(22.))
                        .text_color(rgb(LCD_TEXT))
                        .child(value),
                )
                .child(
                    div()
                        .text_size(u(9.))
                        .line_height(u(10.))
                        .text_color(tint(LCD_TEXT, 0.5))
                        .child(label),
                )
        };
        let hair = || div().w(u(1.)).h(u(28.)).bg(tint(LCD_TEXT, 0.14));
        let lcd = div()
            .id("jam-lcd")
            .role(Role::Status)
            .aria_label(SharedString::from(format!("Bar {bar}, beat {beat}")))
            .flex()
            .flex_none()
            .items_center()
            .h(u(42.))
            .px(u(4.))
            .rounded(u(9.))
            .bg(rgb(LCD_BG))
            .border_1()
            .border_color(tint(0x00_0000, 0.5))
            .shadow(vec![shadow(1., 4., 0.6, true)])
            .child(field(
                format!("{bar}.{beat}.{sub}"),
                if self.counting_in() { "COUNT-IN" } else { "BAR · BEAT" },
            ))
            .when(un(self.bounds.get().size.width) + HEAD_W >= 760., |d| {
                d.child(hair())
                    .child(field(clock(pos)[..clock(pos).len() - 2].to_owned(), "TIME"))
            })
            .child(hair())
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(edit("jam-bpm-down", "−", "Tempo down (Shift: 10)", "bpm", -1.0))
                    .child(self.lcd_field(
                        lcd::Field::Bpm,
                        field(format!("{}", self.lcd_value(lcd::Field::Bpm, s)), "BPM").px_0(),
                        cx,
                    ))
                    .child(edit("jam-bpm-up", "+", "Tempo up (Shift: 10)", "bpm", 1.0)),
            )
            .child(hair())
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(edit("jam-beats-down", "−", "Fewer beats in a bar", "beats", -1.0))
                    .child(self.lcd_field(
                        lcd::Field::Beats,
                        field(format!("{}/4", self.lcd_value(lcd::Field::Beats, s)), "METER").px_0(),
                        cx,
                    ))
                    .child(edit("jam-beats-up", "+", "More beats in a bar", "beats", 1.0)),
            );
        let mut rec = self.render_rec(cx).into_iter();
        let (rec_btn, click, count_in, punch) = (rec.next(), rec.next(), rec.next(), rec.next());
        let arms: Vec<_> = rec.collect();
        let transport = bar_well()
            .child(
                tool_btn("jam-start", "skip-back", "Go to the start (Home)", false, pal().accent).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.seek(0.0);
                        cx.notify();
                    }),
                ),
            )
            .child(
                tool_btn(
                    "jam-play",
                    if playing { "square" } else { "play" },
                    &keymap::tip(cx, "Play or stop", Do::Play),
                    playing,
                    GREEN,
                )
                .aria_toggled(if playing { Toggled::True } else { Toggled::False })
                .on_click(cx.listener(|s, _, _, cx| s.play_stop(cx))),
            )
            .children(rec_btn)
            .child(
                tool_btn(
                    "jam-cycle",
                    "repeat",
                    &keymap::tip(cx, "Cycle", Do::Cycle),
                    self.cycle_on,
                    CYCLE,
                )
                .aria_toggled(if self.cycle_on { Toggled::True } else { Toggled::False })
                .on_click(cx.listener(|s, _, _, cx| {
                    s.toggle_cycle();
                    cx.notify();
                })),
            );
        // the pane's width as last painted (timeline and heads). Every group has one place at a width; only the
        // window's width moves one: nothing that shows or goes pushes another around.
        let w = self.bar_width();
        let (wide, compact) = self.room();
        let narrow_row = w < 760.;
        // a zoomed small window: the click, the views and jam voice go to ⋯ too
        let folded = w < FOLD_W;
        let seg = |id: &'static str, icon_name: &'static str, tip: &str, on: bool| {
            tool_btn(id, icon_name, tip, on, pal().accent).aria_toggled(if on { Toggled::True } else { Toggled::False })
        };
        let gear = tool_btn(
            "jam-bars",
            "settings",
            "Song settings: name, tempo and meter for everyone; click, count-in, loop, punch and timing for you",
            self.bars.is_some(),
            pal().accent,
        )
        .on_click(cx.listener(|s, _, w, cx| s.toggle_bars(w, cx)));
        let click_menu = div()
            .absolute()
            .top(u(36.))
            .left_0()
            .children(self.render_song_settings(s, cx));
        let mut click_well = bar_well();
        if !folded {
            click_well = click_well.children(click).children(count_in);
        }
        let more = if narrow_row {
            // no room for the gear: the click menu is in ⋯ and opens under it
            div()
                .relative()
                .flex_none()
                .child(Self::more_button(cx))
                .child(click_menu)
        } else {
            click_well = click_well.child(div().relative().child(gear).child(click_menu));
            div()
                .flex_none()
                .children((!wide || !self.popped).then(|| Self::more_button(cx)))
        };
        let zoom_well = bar_well()
            .child(
                tool_btn(
                    "jam-zoom-out",
                    "zoom-out",
                    &keymap::tip(cx, "Zoom out", Do::ZoomOut),
                    false,
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, _, cx| s.zoom(1.0 / 1.5, cx))),
            )
            .child(
                tool_btn(
                    "jam-zoom-in",
                    "zoom-in",
                    &keymap::tip(cx, "Zoom in", Do::ZoomIn),
                    false,
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, _, cx| s.zoom(1.5, cx))),
            )
            .child(
                tool_btn(
                    "jam-fit",
                    "maximize-2",
                    &keymap::tip(cx, "Zoom to fit", Do::Fit),
                    false,
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, _, cx| s.fit(cx))),
            );
        let mut files = bar_well();
        if !self.read_only() {
            files = files.child(
                tool_btn(
                    "jam-add-track",
                    "plus",
                    "Add a track: audio, or Keys, Bass, Pad, Drums",
                    false,
                    pal().accent,
                )
                .on_click(cx.listener(JamView::add_track_menu)),
            );
            files = files.child(
                tool_btn(
                    "jam-import",
                    "download",
                    "Import audio files as tracks",
                    false,
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, _, cx| s.import_picked(cx))),
            );
        }
        if self.dir.is_some() {
            files = files.child(
                tool_btn(
                    "jam-export",
                    "upload",
                    "Export the song",
                    self.export.is_some(),
                    pal().accent,
                )
                .aria_toggled(if self.export.is_some() {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .on_click(cx.listener(|s, _, _, cx| s.toggle_export(cx))),
            );
        }
        let lamps = bar_well()
            .child(
                seg("jam-follow", "locate-fixed", "Follow the playhead", self.follow)
                    .debug_selector(|| "jam-follow".into())
                    .on_click(cx.listener(|s, _, _, cx| s.toggle_follow(cx))),
            )
            .child(
                seg(
                    "jam-snap",
                    "magnet",
                    "Snap to beats (⌘/Ctrl or Shift: free; Alt drags a copy)",
                    self.snap,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.snap = !s.snap;
                    cx.notify();
                })),
            )
            .children(punch)
            .child(
                tool_btn(
                    "jam-keys",
                    "keyboard",
                    &keymap::tip(cx, "Keys", Do::KeyMap),
                    self.keys_ui.is_some(),
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, w, cx| s.toggle_keys(w, cx))),
            );
        let heights = bar_well().children(
            [
                ("S", TrackSize::S),
                ("M", TrackSize::M),
                ("L", TrackSize::L),
                ("XL", TrackSize::Xl),
            ]
            .map(|(label, z)| {
                lamp(
                    ("jam-height", z as usize),
                    format!(
                        "Every track {label}: {} px (Alt + wheel; {})",
                        model::row_h(z),
                        keymap::tip(cx, "Fit every track", Do::FitTracks)
                    ),
                    label,
                    self.size() == z,
                    pal().accent,
                )
                .flex_none()
                .w(u(24.))
                .h(u(26.))
                .on_click(cx.listener(move |s, _, _, _| s.set_size_to(z)))
            }),
        );
        let back = tool_btn("jam-close", "arrow-left", "Back to the songs", false, pal().accent)
            .on_click(cx.listener(|s, _, _, cx| s.close_asked(cx)));
        let name = (w >= 1300.).then(|| {
            div()
                .min_w(u(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(u(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(self.song_name(s, cx))
        });
        // the control bar holds what's used while playing: the song on the left, the transport and display in the
        // middle, the views on the right. It scrolls at a huge zoom rather than wrap.
        let side = || div().flex().flex_1().items_center().gap(u(8.));
        let row = div()
            .id("jam-controls")
            .role(Role::Group)
            .accessibility_id(crate::widgets::SCROLLS)
            .flex()
            .flex_none()
            .items_center()
            .gap(u(if narrow_row { 2. } else { 8. }))
            .px(u(if narrow_row { 2. } else { 8. }))
            .h(u(54.))
            .overflow_x_scroll()
            .child(
                side()
                    .child(back)
                    .child(
                        tool_btn(
                            "jam-inspector-toggle",
                            "panel-left",
                            &keymap::tip(cx, "Inspector", Do::Inspector),
                            self.inspector,
                            pal().accent,
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.toggle_inspector(cx))),
                    )
                    .children(name),
            )
            .child(transport)
            .child(lcd)
            .children((!folded).then_some(click_well))
            .child(
                side()
                    .justify_end()
                    .children((!folded).then(|| self.render_mix_switch(cx)))
                    .child(more),
            );
        let (can_undo, can_redo) = (self.vm.open.as_ref()).map_or((false, false), |o| (o.can_undo, o.can_redo));
        let history = bar_well()
            .child(
                tool_btn(
                    "jam-undo",
                    "undo-2",
                    &keymap::tip(cx, "Undo", Do::Undo),
                    false,
                    pal().accent,
                )
                .when(!can_undo, |d| d.opacity(0.4))
                .on_click(cx.listener(|s, _, _, _| s.send(JamCmd::Undo))),
            )
            .child(
                tool_btn(
                    "jam-redo",
                    "redo-2",
                    &keymap::tip(cx, "Redo", Do::Redo),
                    false,
                    pal().accent,
                )
                .when(!can_redo, |d| d.opacity(0.4))
                .on_click(cx.listener(|s, _, _, _| s.send(JamCmd::Redo))),
            );
        // the strip over the timeline: the song's tools over the track heads, the view's over the tracks
        let (plays_for, together) = self.render_together(cx);
        let armed = div()
            .id("jam-arms")
            .role(Role::Group)
            .accessibility_id(crate::widgets::SCROLLS)
            .flex()
            .flex_1()
            .min_w(u(60.))
            .overflow_x_scroll()
            .items_center()
            .gap(u(4.))
            .children(arms);
        let strip = div()
            .flex()
            .flex_none()
            .items_center()
            .h(u(38.))
            .border_t_1()
            .border_color(rgb(line()))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(u(6.))
                    .px(u(4.))
                    .w(u(HEAD_W))
                    .overflow_hidden()
                    .child(files)
                    .children(plays_for.filter(|_| !self.inspector).map(|p| p.w(u(120.)).flex_none())),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w(u(0.))
                    .items_center()
                    .gap(u(6.))
                    .px(u(4.))
                    .overflow_hidden()
                    .when(!self.read_only(), |d| d.child(history))
                    .child(armed)
                    .children(together)
                    .when(!compact, |d| {
                        d.children(self.avatar_stack(s, cx)).child(lamps).child(zoom_well)
                    })
                    .when(wide, |d| d.child(heights))
                    .child(self.chat_button(cx))
                    // hidden notes: the chip and its count stay at every width, so they aren't forgotten
                    .when(wide || self.vm.layout.hide_notes, |d| d.child(self.notes_button(cx))),
            );
        // Mix tints the song (today's `.jam.mixing`): an accent line under the bar
        let strip = strip
            .flex_none()
            .bg(rgb(pal().panel))
            .border_b_3() // one width either way, so the lanes don't jump on a toggle
            .border_color(rgb(if self.mix.on { pal().accent } else { line() }));
        (div().flex_none().bg(rgb(pal().panel)).child(row), strip)
    }

    /// The pane's room as last painted: (wide: everything has a place on screen, compact: the strip keeps the least).
    /// One row that never wraps: what has no place goes to ⋯ (#1194).
    fn room(&self) -> (bool, bool) {
        let w = self.room_width();
        (w >= 1100., w < 760.)
    }

    fn room_width(&self) -> f32 {
        un(self.bounds.get().size.width) + HEAD_W
    }

    /// The control bar spans the inspector too.
    fn bar_width(&self) -> f32 {
        let inspector = if self.inspector { un(px(inspector::WIDTH)) } else { 0.0 };
        un(self.bounds.get().size.width) + HEAD_W + inspector
    }

    /// The selection's tools on one row (Logic's region inspector): gain, fades, split, join, delete.
    #[allow(clippy::too_many_lines)] // the selection's tools on one row
    fn render_region_bar(&self, s: &Song, cx: &mut Context<Self>) -> Option<crate::widgets::Scrollbar> {
        let tools = self.region_tools(s, false, cx)?;
        Some(crate::widgets::scroll(
            "jam-region-scroll",
            div()
                .id("jam-region-bar")
                .flex()
                .flex_none()
                .overflow_x_scroll()
                .bg(rgb(pal().panel))
                .child(tools),
        ))
    }

    /// The picked regions' values and actions: one row, or `stacked` (wrapped, in the inspector).
    #[allow(clippy::too_many_lines)] // the selection's tools
    fn region_tools(&self, s: &Song, stacked: bool, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.read_only() {
            return None;
        }
        let picked = model::picked(s, &self.sel);
        let (first_t, first) = picked.first()?;
        let step = |id: &'static str, label: &'static str, tip: &str, f: Step| {
            btn(id, label, tip).on_click(cx.listener(move |this, _, _, cx| this.with_song(f, cx)))
        };
        // a value to drag, in a window like the display's
        let value = |f: lcd::Field, name: &'static str| {
            let inner = div()
                .flex()
                .flex_col()
                .items_center()
                .w(u(62.))
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(u(12.))
                        .line_height(u(16.))
                        .text_color(rgb(LCD_TEXT))
                        .child(f.text(self.lcd_value(f, s))),
                )
                .child(
                    div()
                        .text_size(u(9.))
                        .line_height(u(10.))
                        .text_color(tint(LCD_TEXT, 0.5))
                        .child(name),
                );
            div()
                .flex()
                .flex_none()
                .justify_center()
                .h(u(30.))
                .py(u(2.))
                .rounded(u(6.))
                .bg(rgb(LCD_BG))
                .child(self.lcd_field(f, inner, cx))
        };
        let gap = || (!stacked).then(|| div().flex_none().w(u(1.)).h(u(22.)).bg(rgb(line())));
        // one region: its grip drags it out as a file (#1007's)
        let grip = match (&self.drag_out, &self.src, picked.len()) {
            (Some(out), Some(song), 1) => model::track_raw(song, &first_t.id).map(|track| {
                let r = drag::Region {
                    song: song.clone(),
                    track,
                    clip: first.raw.clone(),
                    heard: crate::jam_export::Heard::default(), // a region is the take itself
                };
                let bar = pf_core::jam::export::region(&r.song, &r.track, &r.clip).0;
                let label = format!(
                    "Drag the take by {} at {} out as a file",
                    first.by,
                    bar.rsplit(" - ").next().unwrap_or_default()
                );
                // the engine and the call run off the UI thread here: a drag's modal loop pauses neither
                drag::grip(out, "jam-grip", label, move |_| Some(r.clone()), false)
                    .bg(rgb(pal().row))
                    .rounded_sm()
            }),
            _ => None,
        };
        // one row that scrolls sideways when the pane is narrower: never a second row eating the lanes (#1321)
        let tools = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(u(6.))
            .px_2()
            .py(u(4.))
            .when(stacked, |d| d.flex_wrap().w_full())
            .when(!stacked, |d| {
                d.child(div().text_color(rgb(pal().muted)).child(if picked.len() == 1 {
                    format!("{} · {}", first_t.name, first.by)
                } else {
                    format!("{} takes", picked.len())
                }))
            })
            .child(value(lcd::Field::Gain, "GAIN"))
            .child(step(
                "jam-gain-0",
                "0 dB",
                &format!(
                    "Gain back to 0 dB ({}; {}: 1 dB)",
                    keymap::tip(cx, "up", Do::GainUp),
                    keymap::tip(cx, "down", Do::GainDown)
                ),
                |s, sel, _| gain_ops(s, sel, None),
            ))
            .child(value(lcd::Field::FadeIn, "FADE IN"))
            .child(value(lcd::Field::FadeOut, "FADE OUT"))
            .children(gap())
            .child(step(
                "jam-split",
                "Split",
                &keymap::tip(cx, "Split at the playhead", Do::Split),
                split_ops,
            ))
            .child(step(
                "jam-join",
                "Join",
                &keymap::tip(cx, "Join with the next part", Do::Join),
                |s, sel, _| join_ops(s, sel),
            ))
            .children(
                (picked.len() == 1)
                    .then(|| self.rebounce_button(first_t, first, cx))
                    .flatten(),
            )
            .children((picked.len() == 1).then(|| self.bounce_state(first, cx)).flatten())
            .children((picked.len() == 1).then(|| self.wet_dry(first, cx)).flatten())
            .child(
                btn("jam-copy", "Copy", &keymap::tip(cx, "Copy", Do::Copy))
                    .on_click(cx.listener(|s, _, _, cx| s.copy(cx))),
            )
            .child({
                let why = (model::onto(s, &self.sel, false).is_empty()).then(|| no_track_takes(s, &self.sel));
                let tip = why.unwrap_or("Move or copy to another track");
                btn("jam-to-track", "To track…", tip)
                    .debug_selector(|| "jam-to-track".into())
                    .when(why.is_some(), |d| d.opacity(0.4).aria_disabled(true))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        if let Some(why) = why {
                            s.status = Some(why.to_owned());
                            return cx.notify();
                        }
                        let items = s.track_subs(cx);
                        s.open_menu("To track", e.position(), items, w, cx);
                    }))
            })
            .when(!self.copied.is_empty(), |d| {
                d.child(
                    btn(
                        "jam-paste",
                        "Paste",
                        &keymap::tip(cx, "Paste at the playhead", Do::Paste),
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.paste(cx))),
                )
            })
            .children(grip)
            .child(
                btn("jam-delete", "Delete…", &keymap::tip(cx, "Delete", Do::Delete))
                    .text_color(rgb(pal().error))
                    .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
            );
        Some(tools)
    }

    /// A track's M (for everyone) and S (yours), for its head and its Mix strip.
    fn track_lamps(
        &self,
        t: &model::Track,
        (m_id, s_id): (&'static str, &'static str),
        (m_text, s_text): (&'static str, &'static str),
        i: usize,
        cx: &mut Context<Self>,
    ) -> (gpui::Stateful<gpui::Div>, gpui::Stateful<gpui::Div>) {
        let (op, ro) = (mute_op(t), self.read_only());
        let mute = lamp(
            (m_id, i),
            format!("Mute {} for everyone", t.name),
            m_text,
            t.mute,
            LED_AMBER,
        )
        .when(!ro, |d| {
            d.on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::Op(op.clone()))))
        });
        let key = t.id.to_string();
        let solo = lamp(
            (s_id, i),
            format!("Solo {} (only you hear it)", t.name),
            s_text,
            self.solo.contains(&key),
            pal().accent,
        )
        .on_click(cx.listener(move |s, _, _, cx| {
            if !s.solo.remove(&key) {
                s.solo.insert(key.clone());
            }
            let ids = s.solo_ids();
            s.player.solo(ids);
            cx.notify();
        }));
        (mute, solo)
    }

    /// A track's header: its colour, name and maker, REC while someone records on it; M (the song's), S (yours), R
    /// (#1102's menu) and its volume for everyone.
    #[allow(clippy::too_many_lines)] // one header, top to bottom
    fn render_heads(&self, s: &Song, rows: &[Row], window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let mut col = div().relative().overflow_hidden().flex_1().min_h(u(0.));
        let view_h = un(self.bounds.get().size.height);
        let ro = self.read_only();
        // a lifted header follows the pointer while the others slide into the places they would take
        let lifted = self.lifted().filter(|(f, ..)| *f < rows.len());
        let slots = slots(rows, lifted);
        // the lifted one is added last, so it paints over the rows it passes
        let order = (0..s.tracks.len().min(rows.len())).filter(|k| Some(*k) != lifted.map(|l| l.0));
        for i in order.chain(lifted.map(|l| l.0)) {
            let (t, r) = (&s.tracks[i], &rows[i]);
            let picked = self.inspector && i == self.picked_track(s);
            let up = matches!(lifted, Some((f, ..)) if f == i);
            let top = slots[i] - self.y0;
            let ry = r.y;
            if top + r.h < 0. || top > view_h {
                continue;
            }
            let (mute, solo) = self.track_lamps(t, ("jam-mute", "jam-solo"), ("M", "S"), i, cx);
            let mute = mute.flex_none().w(u(24.)).h(u(22.));
            let solo = solo.flex_none().w(u(24.)).h(u(22.));
            let db = volume_db(t);
            let me = cx.weak_entity();
            let track = t.clone();
            let volume = slider_capped(
                ("jam-volume", i),
                &format!("{} volume for everyone", t.name),
                db.max(-60.0),
                Slider {
                    min: -60.0,
                    max: 6.0,
                    step: 0.5,
                },
                move |v, _, cx| {
                    me.update(cx, |s, _| {
                        if !s.read_only() {
                            s.send(JamCmd::Op(volume_op(&track, v)));
                        }
                    })
                    .ok();
                },
                window,
                cx,
                color_of(t, i),
            )
            .flex_1()
            .min_w(u(30.))
            .h(u(16.))
            .when(ro, |d| d.opacity(0.5));
            let pan = {
                let (me, track) = (cx.weak_entity(), t.clone());
                crate::mixer::knob::knob(
                    ("jam-pan", i),
                    &format!("{} pan for everyone (centre is 0)", t.name),
                    t.pan,
                    move |v, _, cx| {
                        me.update(cx, |s, _| {
                            if !s.read_only() {
                                s.send(JamCmd::Op(pan_op(&track, v)));
                            }
                        })
                        .ok();
                    },
                    false,
                    window,
                    cx,
                )
                .tooltip(crate::views::people::tip(format!(
                    "Pan {} (double-click: centre)",
                    pan_text(t.pan)
                )))
                .when(ro, |d| d.opacity(0.5))
            };
            let value = div()
                .flex_none()
                .w(u(32.))
                .text_right()
                .text_size(u(11.))
                .text_color(rgb(pal().muted))
                .child(if db <= -59.9 {
                    "−∞".to_owned()
                } else {
                    format!("{db:+.1}").replace('-', "−")
                });
            let ring = self.xfer.busy.contains(&i).then(|| {
                div()
                    .id(("jam-busy", i))
                    .role(Role::Status)
                    .aria_label("Uploading or downloading a take")
                    .flex_none()
                    .size(u(12.))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(color_of(t, i)))
                    .opacity(0.35 + 0.65 * (phase() * std::f32::consts::TAU).sin().abs())
            });
            let rec = self.track_recording(t).then(|| {
                div()
                    .px_1()
                    .rounded_sm()
                    .bg(rgb(pal().error))
                    .text_color(rgb(INK))
                    .text_size(u(10.))
                    .child("REC")
            });
            // ids by track, not place: the focus stays on a moved track's grip
            let tid = t.id.to_string();
            let grip = (!ro && s.tracks.len() > 1).then(|| {
                let (id, key_id) = (t.id.to_string(), t.id.to_string());
                focus_ring(div().id(SharedString::from(format!("jam-grip-{tid}"))))
                    .key_context("Slider") // nothing to press: it steps with Up and Down
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Move {} (drag, or Up and Down)", t.name)))
                    .debug_selector({
                        let tid = tid.clone();
                        move || format!("jam-grip-{tid}")
                    })
                    .focusable()
                    .tab_stop(true)
                    .flex_none()
                    .w(u(10.))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::OpenHand)
                    .text_color(rgb(pal().muted))
                    .child("⋮")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            let y = s.local(e.position).1 - RULER_H + s.y0;
                            s.lift(id.clone(), y, y - ry, cx);
                        }),
                    )
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                        match e.keystroke.key.as_str() {
                            "up" | "down" if e.is_held => {} // held: one move, not thirty a second
                            "up" => s.step_track(&key_id, false),
                            "down" => s.step_track(&key_id, true),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
            });
            // one grid for every state: the name and its input; M S R, stereo and what an armed input adds; the
            // volume with its value, the inserts under it, and the pan knob beside them
            let big = r.base >= model::row_h(TrackSize::M);
            let (r_lamp, mut extras, quiet) = match self.track_arm(t, i, u(22.).into(), cx) {
                Some(a) => (Some(a.r), a.extras, a.quiet),
                None => (None, Vec::new(), None),
            };
            // a small row has no room for them beside the fader: they sit by the name
            let by_name = if big { Vec::new() } else { std::mem::take(&mut extras) };
            let input = if let Some(q) = quiet {
                q
            } else if let Some(input) = self.track_input(t) {
                input.into_any_element() // armed: what it records, in the maker's place
            } else {
                div()
                    .flex_none()
                    .max_w(u(90.))
                    .text_size(u(11.))
                    .truncate()
                    .text_color(rgb(pal().muted))
                    .child(if t.instrument {
                        "instrument".to_owned()
                    } else {
                        t.by.clone()
                    })
                    .into_any_element()
            };
            let name_line = div()
                .flex()
                .flex_none()
                .h(u(18.))
                .items_center()
                .gap_1()
                .overflow_hidden()
                .child(div().flex_1().min_w(u(0.)).flex().child(self.track_name(t, cx)))
                .child(input)
                .children(by_name)
                .children(ring)
                .children(rec)
                .children(self.track_grip(t, &cx.weak_entity()))
                .children((!ro).then(|| {
                    chip(
                        SharedString::from(format!("jam-more-{tid}")),
                        format!("More for {}", t.name),
                        false,
                        pal().accent,
                        18.,
                    )
                    .child(icon("ellipsis", 14., rgb(pal().text)))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| s.track_menu(i, e.position(), w, cx)))
                }));
            let lamps = div()
                .flex()
                .flex_none()
                .h(u(22.))
                .items_center()
                .gap(u(3.))
                .child(mute)
                .child(solo)
                // an instrument or read-only track has no R: its place stays
                .child(r_lamp.unwrap_or_else(|| div().flex_none().w(u(24.)).into_any_element()))
                .child(self.track_stereo(t, i, cx));
            let body = if big {
                div()
                    .flex()
                    .flex_col()
                    .gap(u(1.))
                    .child(name_line)
                    .child(lamps.children(extras))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .h(u(26.))
                            .items_center()
                            .gap(u(4.))
                            .child(volume)
                            .child(value)
                            .child(pan),
                    )
                    .children(self.head_inserts(t, cx))
            } else {
                div().flex().flex_col().gap(u(2.)).child(name_line).child(
                    lamps
                        .h(u(26.))
                        .child(volume)
                        .child(value)
                        .child(div().flex_none().h(u(26.)).flex().items_center().child(pan)),
                )
            };
            col = col.child(
                div()
                    .id(SharedString::from(format!("jam-head-{tid}")))
                    .absolute()
                    .left_0()
                    .top(u(top))
                    .w_full()
                    .h(u(r.base))
                    .flex()
                    .gap_2()
                    .px_1()
                    .py(u(2.))
                    .overflow_hidden()
                    .border_b_1()
                    .border_color(rgb(pal().row))
                    .bg(rgb(if up { pal().row } else { pal().panel }))
                    // opaque: a tint would let the column under it through
                    .when(picked && !up, |d| {
                        d.bg(rgb(crate::mixer::look::mix(pal().panel, pal().accent, 0.16)))
                    })
                    .capture_any_mouse_down({
                        let tid = tid.clone();
                        cx.listener(move |s, _, _, cx| {
                            s.pick_head(&tid);
                            cx.notify();
                        })
                    })
                    .when(up, |d| d.shadow(vec![shadow(4., 12., 0.4, false)]))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, e: &MouseDownEvent, w, cx| s.track_menu(i, e.position, w, cx)),
                    )
                    .children(grip)
                    .child(self.track_chip(t, i, cx))
                    .child(body.flex_1().min_w(u(0.))),
            );
            // its bottom edge: drag to give this track its own height, double-click to give it the song's back
            let (key, base) = (model::height_key(t), r.base);
            let typed = key.clone();
            col = col.child(
                focus_ring(div().id(SharedString::from(format!("jam-edge-{tid}"))))
                    .key_context("Slider")
                    .role(Role::Slider)
                    .aria_label(SharedString::from(format!(
                        "{} height (drag, or Up and Down; double-click resets)",
                        t.name
                    )))
                    .aria_numeric_value(f64::from(base))
                    .focusable()
                    .tab_stop(true)
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                        let step = match e.keystroke.key.as_str() {
                            "up" => 8.0,
                            "down" => -8.0,
                            _ => return,
                        };
                        s.set_track_h(&typed, Some(model::clamp_h(base + step)));
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .absolute()
                    .left_0()
                    .top(u(top + base - 4.))
                    .w_full()
                    .h(u(6.))
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            if e.click_count >= 2 {
                                s.set_track_h(&key, None);
                            } else {
                                s.live = s.own_heights().clone();
                                s.size_drag = Some((key.clone(), s.local(e.position).1, base as u32));
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            );
        }
        col
    }

    #[allow(clippy::too_many_lines)] // the ruler, the regions' names, the lanes' labels and the transfers'
    /// Text over the canvas: bar numbers, region and lane names, tags. Each region is an accessible item.
    fn render_labels(&self, s: &Song, rows: &[Row], cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let g = self.geo;
        let mut out: Vec<gpui::AnyElement> = ticks(s, &g)
            .into_iter()
            .filter_map(|(p, label, _)| {
                // the bar number, and under it the time there (Logic's secondary ruler)
                let secs = (p / RATE).round() as u64;
                Some(
                    div()
                        .absolute()
                        .left(u(g.x(p) as f32 + 3.))
                        .top(u(CYCLE_H + PUNCH_H))
                        .flex()
                        .flex_col()
                        .text_size(u(11.))
                        .line_height(u(11.))
                        .text_color(rgb(pal().text))
                        .whitespace_nowrap() // the last one is cut at the edge, not stacked digit by digit
                        .child(label?.to_string())
                        .child(
                            div()
                                .text_size(u(9.))
                                .line_height(u(10.))
                                .text_color(rgb(pal().muted))
                                .child(format!("{}:{:02}", secs / 60, secs % 60)),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        out.extend(self.render_flags(s, cx));
        let news = self.vm.open.as_ref().map_or(&[][..], |o| o.news.as_slice());
        let view_h = un(self.bounds.get().size.height);
        for gh in &self.xfer.ghosts {
            let (ti, s0) = (gh.ti, gh.start);
            let top = RULER_H + ghost_row(rows, ti).0 - self.y0;
            if top > view_h {
                continue;
            }
            out.push(
                div()
                    .absolute()
                    .left(u(g.x(s0).max(0.0) as f32 + 6.))
                    .top(u(top + 2.))
                    .text_size(u(11.))
                    .text_color(rgb(pal().text))
                    .child(if gh.wait {
                        "Your take · Waiting".to_owned()
                    } else {
                        format!("Your take{}", pct(gh.p).replace(' ', " · "))
                    })
                    .into_any_element(),
            );
        }
        let slots = slots(rows, self.lifted());
        for (ti, ((t, r), y)) in s.tracks.iter().zip(rows).zip(slots).enumerate() {
            let top = RULER_H + y - self.y0;
            if top + r.h < RULER_H || top > view_h {
                continue;
            }
            for (ci, c) in t.clips.iter().enumerate() {
                let (x0, x1) = (g.x(c.start), g.x(c.end()));
                if x1 < 0.0 || x0 > g.width {
                    continue;
                }
                let sel = self.sel.contains(&c.key);
                let (bar, beat, _) = s.bar_beat(c.start);
                let open = self.folders.contains(&c.key);
                // later regions are drawn over this one: its title and buttons keep to what still shows
                let above = t.clips[ci + 1..].iter().map(|c| (g.x(c.start), g.x(c.end())));
                let seen = uncovered((x0.max(0.0), x1.min(g.width)), above);
                let (from, to) = (seen.iter().copied())
                    .find(|p| p.1 - p.0 >= 24.0)
                    .unwrap_or((x0.max(0.0), x0.max(0.0)));
                let end_shows = seen.last().is_some_and(|p| p.1 >= x1.min(g.width) && p.1 - p.0 >= 60.0);
                let mut name = if c.lanes.len() > 1 && to - from >= 90.0 {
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
                let wide = end_shows && !self.read_only();
                if wide {
                    let key = c.key.clone();
                    out.push(
                        focus_ring(div().id(SharedString::from(format!("jam-take-menu-{}", c.key))))
                            .role(Role::Button)
                            .aria_label(SharedString::from(format!("Menu of the take by {}", c.by)))
                            .focusable()
                            .tab_stop(true)
                            .absolute()
                            .left(u(x1.min(g.width) as f32 - 18.))
                            .top(u(top + 1.))
                            .w(u(16.))
                            .h(u(NAME_H - 2.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .cursor(CursorStyle::PointingHand)
                            .text_color(rgb(INK))
                            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                                if !s.sel.contains(&key) {
                                    s.sel = BTreeSet::from([key.clone()]);
                                }
                                let items = s.take_items(None, cx);
                                s.open_menu("Take", e.position(), items, w, cx);
                            }))
                            .child("⋯")
                            .into_any_element(),
                    );
                }
                if end_shows && self.saved.iter().any(|(key, _)| *key == c.key) {
                    out.push(
                        div()
                            .absolute()
                            .left(u((x1.min(g.width) as f32 - if wide { 34. } else { 18. }).max(left)))
                            .top(u(top + 1.))
                            .text_size(u(11.))
                            .text_color(rgb(INK))
                            .id(SharedString::from(format!("jam-saved-{}", c.key)))
                            .role(Role::Status)
                            .aria_label("Your take is saved for everyone")
                            .child("✓")
                            .into_any_element(),
                    );
                }
                out.push(
                    div()
                        .absolute()
                        .left(u(from as f32 + 3.))
                        .top(u(top + 1.))
                        // short of the ⋯ at the end
                        .w(u(((to - from) as f32 - if wide { 22. } else { 6. }).max(0.)))
                        .h(u(NAME_H - 2.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_size(u(11.))
                        .text_color(rgb(INK))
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
                        // the lane's header: a Tab stop, so Enter, Space and Shift + ← → work without the mouse
                        let at = (ti, ci, k);
                        out.push(
                            focus_ring(div().id(SharedString::from(format!("jam-lane-head-{}-{k}", c.key))))
                                .role(Role::Button)
                                .aria_label(SharedString::from(format!("Play Take {}", k + 1)))
                                .focusable()
                                .tab_stop(true)
                                .absolute()
                                .left(u(left + 3.))
                                .top(u(top + r.base + row as f32 * LANE_H + 1.))
                                .text_size(u(11.))
                                // Enter and Space (a mouse swipes the lane itself)
                                .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                                    if e.is_keyboard() {
                                        s.lane_enter(at, cx);
                                    }
                                }))
                                .on_action(cx.listener(move |s, _: &BackBar, _, cx| {
                                    s.lane = Some(at);
                                    cx.propagate();
                                }))
                                .on_action(cx.listener(move |s, _: &FwdBar, _, cx| {
                                    s.lane = Some(at);
                                    cx.propagate();
                                }))
                                .child(c.lane_label(k))
                                .into_any_element(),
                        );
                        if !self.read_only() && self.src.as_ref().is_some_and(|src| lane_mine(src, c, k, self.vm.admin))
                        {
                            let (op, ly) = (dellane_op(t, c, k), top + r.base + row as f32 * LANE_H);
                            let take = c.lanes[k].clone();
                            out.push(
                                div()
                                    .id(SharedString::from(format!("jam-lane-del-{}-{k}", c.key)))
                                    .role(Role::Button)
                                    .aria_label(SharedString::from(format!("Delete Take {} for everyone", k + 1)))
                                    .absolute()
                                    .left(u((x1.min(g.width) as f32 - 20.).max(left)))
                                    .top(u(ly + 1.))
                                    .size(u(16.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_sm()
                                    .cursor(CursorStyle::PointingHand)
                                    .text_color(rgb(pal().muted))
                                    .hover(|d| d.text_color(rgb(pal().error)))
                                    .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.ask = Some(Ask::Lane(s.asked(op.clone()), take.clone()));
                                        cx.notify();
                                    }))
                                    .child("×")
                                    .into_any_element(),
                            );
                        }
                    }
                }
            }
        }
        out
    }
}

/// What still shows of the span `(x0, x1)` under the spans drawn over it, left to right.
fn uncovered((x0, x1): (f64, f64), over: impl Iterator<Item = (f64, f64)>) -> Vec<(f64, f64)> {
    let mut out = vec![(x0, x1)];
    for (a, b) in over {
        out = (out.into_iter())
            .flat_map(|(x, y)| [(x, y.min(a)), (x.max(b), y)])
            .filter(|p| p.1 > p.0)
            .collect();
    }
    out
}

/// Each row's y in the tracks: a lifted row follows the pointer while the others slide into the places they would take.
fn slots(rows: &[Row], lifted: Option<(usize, f32, f32)>) -> Vec<f32> {
    let Some((f, py, g)) = lifted.filter(|(f, ..)| *f < rows.len()) else {
        return rows.iter().map(|r| r.y).collect();
    };
    let mut order: Vec<usize> = (0..rows.len()).filter(|k| *k != f).collect();
    order.insert(drop_index(rows, f, py), f);
    let mut y = 0.;
    let mut out = vec![0.; rows.len()];
    for k in order {
        out[k] = y;
        y += rows[k].h;
    }
    out[f] = py - g;
    out
}

/// The pass of `c` holding `take`: loop passes share a file, so its place in the file tells them apart.
fn lane_of(c: &model::Clip, take: &model::Lane) -> Option<usize> {
    (c.lanes.iter())
        .position(|l| l.blob == take.blob && (l.at - take.at).abs() < 0.5 && (l.start - take.start).abs() < 0.5)
}

/// " by Ann" for takes someone else made (an admin may delete them), else nothing.
fn whose<'a>(by: impl Iterator<Item = &'a str>, me: &str) -> String {
    let others: BTreeSet<&str> = by.filter(|b| !b.is_empty() && *b != me).collect();
    if others.is_empty() {
        return String::new();
    }
    format!(" by {}", others.into_iter().collect::<Vec<_>>().join(", "))
}

/// Where the lifted track `r` is in `song` now; none once it's gone.
fn lifted_at(song: &Song, r: Option<&(String, f32, f32)>) -> Option<(usize, f32, f32)> {
    let (id, y, g) = r?;
    let i = song.tracks.iter().position(|t| &t.id.to_string() == id)?;
    Some((i, *y, *g))
}

/// Adds your uploads into `track` of `song` to `seen`, which keeps the ones that have landed since.
fn note_uploads(seen: &mut BTreeSet<String>, transfers: &[TransferVm], song: &str, track: &Value) {
    let into = (transfers.iter()).filter(|t| t.up && t.song == song && t.track.as_ref() == Some(track));
    seen.extend(into.map(|t| t.id.clone()));
}

/// The Delete track question, worked out each time it's drawn.
fn track_question(name: &str, takes: bool, uploads: usize, recording: bool) -> String {
    if recording {
        return format!("“{name}” is being recorded on: it can be deleted once the take is done.");
    }
    let takes = if takes { " and its takes" } else { "" };
    let coming = match uploads {
        0 => String::new(),
        1 => " A take of yours was still uploading to it: if it has landed, it goes too.".into(),
        n => format!(" {n} takes of yours were still uploading to it: those that have landed go too."),
    };
    format!("Delete “{name}”{takes} for everyone?{coming}")
}

/// Play is everyone's when Plays for is Everyone, or we are in the open song's jam voice (today's togglePlay).
fn play_is_everyones(plays_everyone: bool, voice: Option<&str>, song: Option<&str>) -> bool {
    plays_everyone || (song.is_some() && voice == song)
}

/// The scroll a frame later with a lifted header's pointer `py` down a `view`-high list of `total`: faster nearer the
/// edge, still in the middle (today's `edgeScroll`).
fn edge_scroll(y0: f32, py: f32, view: f32, total: f32) -> f32 {
    let past = (py - 48.).min(0.) + (py - (view - 48.)).max(0.);
    (y0 + (past / 2.).clamp(-24., 24.)).clamp(0., (total - view + 40.).max(0.))
}

/// The scroll that shows a row at `top`, `h` high, moving no further than it has to.
fn into_view(y0: f32, top: f32, h: f32, view: f32) -> f32 {
    if view <= 0. {
        return y0;
    }
    y0.max(top + h - view).min(top)
}

/// Where a lifted header lands: the number of other rows whose middle is above the pointer.
fn drop_index(rows: &[Row], from: usize, y: f32) -> usize {
    rows.iter()
        .enumerate()
        .filter(|(k, r)| *k != from && r.y + r.h / 2. < y)
        .count()
        .min(rows.len().saturating_sub(1))
}

/// What the canvas paints, taken by value (it runs after render).
struct Paint {
    song: Rc<Song>,
    /// The notes over a range: from, to, and their lane's row (none: every track).
    bands: Vec<(f64, f64, Option<usize>)>,
    geo: Geo,
    rows: Vec<Row>,
    /// Each row's y (a lifted track's regions travel with its header).
    tops: Vec<f32>,
    /// The track lifted for reordering, if any.
    lifted: Option<usize>,
    y0: f32,
    sel: BTreeSet<String>,
    folders: BTreeSet<String>,
    cycle: Option<(f64, f64)>,
    cycle_on: bool,
    /// The punch range while Punch is on.
    punch: Option<(f64, f64)>,
    /// A marquee being drawn: samples across, content y down.
    marquee: Option<(f64, f64, f32, f32)>,
    head: f64,
    swipe: Option<(usize, usize, usize, f64, f64)>,
    peaks: HashMap<String, Arc<[i8]>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    loading: BTreeMap<String, Option<f32>>,
    ghosts: Vec<Ghost>,
    /// 0..1 round the ring and the shimmer.
    phase: f32,
}

/// A rectangle in the canvas: from its origin, in pixels.
#[derive(Clone, Copy)]
struct Area(gpui::Point<Pixels>);

/// The window's rem size over 16 px: the app's zoom (#1084). Every length here is in design pixels, drawn times this.
static SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000); // 1.0

fn scale() -> f32 {
    f32::from_bits(SCALE.load(std::sync::atomic::Ordering::Relaxed))
}

/// A length in design pixels, as the window draws it at this zoom.
pub(super) fn u(v: f32) -> Pixels {
    px(v * scale())
}

/// Real pixels back to design pixels (what the model's geometry and hit tests speak).
fn un(p: Pixels) -> f32 {
    un_at(p, scale())
}

fn un_at(p: Pixels, scale: f32) -> f32 {
    f32::from(p) / scale
}

impl Area {
    fn r(self, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(self.0.x + u(x), self.0.y + u(y)), size(u(w), u(h)))
    }
}

#[allow(clippy::too_many_lines)] // the whole tracks area, back to front
fn paint(b: Bounds<Pixels>, p: &Paint, window: &mut Window) {
    p.bounds.set(b);
    let a = Area(b.origin);
    let (w, h) = (un(b.size.width), un(b.size.height));
    let g = p.geo;
    // (corner radius, border width) in design pixels: set around a region's own quads, else square fills
    let st = Cell::new((0f32, 0f32));
    let mut q = |r: Bounds<Pixels>, c: Rgba| {
        let (rad, bw) = st.get();
        let pq = if bw > 0. {
            fill(r, gpui::transparent_black()).border_widths(u(bw)).border_color(c)
        } else {
            fill(r, c)
        };
        window.paint_quad(pq.corner_radii(u(rad)));
    };
    q(a.r(0., 0., w, h), rgb(if light() { pal().bg } else { pal().deep }));
    q(a.r(0., 0., w, CYCLE_H + PUNCH_H), rgb(pal().panel));
    q(
        a.r(0., CYCLE_H + PUNCH_H, w, RULER_H - CYCLE_H - PUNCH_H),
        rgb(pal().panel),
    );
    q(a.r(0., RULER_H - 1., w, 1.), rgb(pal().row));
    // the grid: bars across the tracks, beats in the ruler
    for (s, label, on_bar) in ticks(&p.song, &g) {
        let x = g.x(s) as f32;
        if on_bar {
            // every 4th bar a step stronger
            let k = if label.is_some_and(|n| (n - 1) % 4 == 0) {
                1.0
            } else {
                0.55
            };
            q(a.r(x, RULER_H, 1., h - RULER_H), alpha(pal().row, k));
            q(
                a.r(x, CYCLE_H + PUNCH_H, 1., RULER_H - MARK_H - CYCLE_H - PUNCH_H),
                rgb(pal().muted),
            );
        } else {
            q(a.r(x, RULER_H - MARK_H - 6., 1., 6.), rgb(pal().row));
        }
    }
    // a note over a range with no lane: shaded across the tracks (a lane's own is drawn over its regions, below)
    for &(n0, n1, _) in p.bands.iter().filter(|b| b.2.is_none()) {
        let (xa, xb) = (g.x(n0) as f32, g.x(n1) as f32);
        q(a.r(xa, RULER_H, xb - xa, h - RULER_H), alpha(pal().link, 0.08));
    }
    if let Some((p0, p1)) = p.punch {
        // Punch's own brace under the cycle's, and its span tinted red across the tracks (Logic's)
        let (xa, xb) = (g.x(p0) as f32, g.x(p1) as f32);
        q(a.r(xa, CYCLE_H + 1., xb - xa, PUNCH_H - 2.), rgb(pal().error));
        q(a.r(xa, RULER_H, xb - xa, h - RULER_H), alpha(pal().error, 0.07));
    }
    if let Some((c0, c1)) = p.cycle {
        let (xa, xb) = (g.x(c0) as f32, g.x(c1) as f32);
        q(
            a.r(xa, 2., xb - xa, CYCLE_H - 4.),
            if p.cycle_on { rgb(CYCLE) } else { rgb(pal().muted) },
        );
        if p.cycle_on {
            q(a.r(xa, RULER_H, xb - xa, h - RULER_H), alpha(CYCLE, 0.06));
        }
    }
    // the lifted track is painted last, over the rows it passes
    let order = (0..p.song.tracks.len())
        .filter(|k| Some(*k) != p.lifted)
        .chain(p.lifted);
    for ti in order {
        let (t, r, y) = (&p.song.tracks[ti], &p.rows[ti], &p.tops[ti]);
        let top = RULER_H + y - p.y0;
        if top + r.h < RULER_H || top > h {
            continue;
        }
        q(a.r(0., top + r.h - 1., w, 1.), rgb(pal().row));
        let hue = color_of(t, ti);
        let tab = if t.mute { mix(hue, 0x0080_8080, 0.5) } else { hue };
        for (ci, c) in t.clips.iter().enumerate() {
            let (x0, x1) = (g.x(c.start), g.x(c.end()));
            if x1 < 0.0 || x0 > g.width {
                continue;
            }
            let span = (x0.max(0.0) as f32, x1.min(g.width) as f32);
            let (l, rr) = span;
            let bh = r.base - 3.;
            // rounded like Logic's: the gradient's end colour as the base, the gradient between the corners, a rounded tab
            let rad = REGION_R.min((rr - l) / 2.);
            st.set((rad, 0.));
            q(a.r(l, top + 1., rr - l, bh), rgb(region_base(hue, t.mute)));
            q(a.r(l, top + 1., rr - l, NAME_H), rgb(tab));
            st.set((0., 0.));
            region_fill(
                &mut q,
                a.r(l, top + 1. + NAME_H / 2., rr - l, bh - NAME_H / 2. - rad),
                hue,
                t.mute,
            );
            q(a.r(l, top + 1. + NAME_H / 2., rr - l, NAME_H / 2.), rgb(tab));
            st.set((rad, 1.));
            q(a.r(l, top + 1., rr - l, bh), alpha(hue, 0.85));
            st.set((0., 0.));
            let body = (top + 1. + NAME_H, bh - NAME_H);
            wave(&mut q, a, p, c, None, span, body);
            fades(&mut q, a, &g, c, span, body);
            if p.sel.contains(&c.key) {
                st.set((rad, 2.));
                q(a.r(l, top + 1., rr - l, bh), rgb(pal().text)); // white on dark, ink on light
                st.set((0., 0.));
            }
            if let Some(done) = p.loading.get(&c.key) {
                // still downloading: a pale band sweeps across under the name strip, a bar along the bottom
                let (bw, y) = ((rr - l) * 0.3, top + 1. + NAME_H);
                let x = l - bw + (rr - l + bw) * p.phase;
                let (xa, xb) = (x.max(l), (x + bw).min(rr));
                if xb > xa {
                    q(a.r(xa, y, xb - xa, bh - NAME_H), alpha(0x00ff_ffff, 0.16));
                }
                if let Some(d) = done {
                    q(a.r(l, top + bh - 3., (rr - l) * d, 3.), alpha(0x00ff_ffff, 0.7));
                }
            }
            if !p.folders.contains(&c.key) || c.lanes.len() < 2 {
                continue;
            }
            for (row, k) in (0..c.lanes.len()).rev().enumerate() {
                let ly = top + r.base + row as f32 * LANE_H;
                q(a.r(l, ly, rr - l, LANE_H - 1.), rgb(pal().panel));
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
                    q(a.r(xa, ly, xb - xa, LANE_H - 1.), alpha(pal().accent, 0.35));
                }
            }
        }
        for &(n0, n1, _) in p.bands.iter().filter(|b| b.2 == Some(ti)) {
            let (xa, xb) = (g.x(n0) as f32, g.x(n1) as f32);
            let y0 = top.max(RULER_H);
            q(
                a.r(xa, y0, xb - xa, (top + r.base - y0).max(0.0)),
                alpha(pal().link, 0.22),
            );
        }
    }
    // your takes on their way up: a ghost where each lands, with a ring turning (a pulse) at its corner
    for &Ghost {
        ti,
        start: s0,
        len,
        wait,
        p: done,
        ..
    } in &p.ghosts
    {
        let (y, bh) = ghost_row(&p.rows, ti);
        let hue = ti.map_or(pal().accent, |i| color_of(&p.song.tracks[i], i));
        let (x0, x1) = (g.x(s0), g.x(s0 + len).max(g.x(s0) + 24.));
        if x1 < 0.0 || x0 > g.width {
            continue;
        }
        let (l, rr) = (x0.max(0.0) as f32, x1.min(g.width) as f32);
        let top = RULER_H + y - p.y0;
        st.set((REGION_R, 1.));
        q(a.r(l, top + 1., rr - l, bh - 3.), alpha(hue, 0.8));
        st.set((0., 0.));
        q(
            a.r(l, top + 1., rr - l, bh - 3.),
            alpha(hue, if wait { 0.08 } else { 0.18 }),
        );
        if let Some(d) = done {
            q(a.r(l, top + bh - 5., (rr - l) * d, 3.), alpha(hue, 0.9));
        }
        if !wait {
            st.set((6., 2.));
            q(
                a.r((rr - 17.).max(l), top + 4., 12., 12.),
                alpha(hue, 0.35 + 0.65 * (p.phase * std::f32::consts::TAU).sin().abs()),
            );
            st.set((0., 0.));
        }
    }
    if let Some((m0, m1, y0, y1)) = p.marquee {
        let (xa, xb) = (g.x(m0.min(m1)) as f32, g.x(m0.max(m1)) as f32);
        let (ya, yb) = ((RULER_H + y0.min(y1) - p.y0).max(RULER_H), RULER_H + y0.max(y1) - p.y0);
        let r = a.r(xa, ya, (xb - xa).max(1.), (yb - ya).max(1.));
        q(r, alpha(pal().accent, 0.12));
        outline(&mut q, r, alpha(pal().accent, 0.8), 1.);
    }
    let x = (g.x(p.head) as f32).round();
    if (0.0..=w).contains(&x) {
        // a soft glow, the 1 px line, and its head sitting on the ruler (12×9, pointing down)
        q(a.r(x - 3., 0., 7., h), alpha(HEAD, 0.1));
        q(a.r(x, 0., 1., h), rgb(HEAD));
        for i in 0..9 {
            let hw = 12. - i as f32 * 1.25;
            q(
                a.r(x + 0.5 - hw / 2., RULER_H - MARK_H - 9. + i as f32, hw, 1.),
                rgb(HEAD),
            );
        }
    }
}

/// The corner radius of a region (design pixels).
const REGION_R: f32 = 5.;

/// The gradient's bottom colour: what a region's rounded base is filled with.
fn region_base(hue: u32, muted: bool) -> u32 {
    let hue = if muted { mix(hue, 0x0080_8080, 0.6) } else { hue };
    if light() {
        mix(hue, 0x00ff_ffff, 0.7)
    } else {
        mix(hue, 0x0000_0000, 0.58)
    }
}

/// A region's body: a vertical gradient of its track colour (toward black in the dark themes, white in the light
/// ones), drawn as 2 px bands; a muted track's at 40% of its colour.
fn region_fill(q: &mut impl FnMut(Bounds<Pixels>, Rgba), r: Bounds<Pixels>, hue: u32, muted: bool) {
    let hue = if muted { mix(hue, 0x0080_8080, 0.6) } else { hue };
    let (to, k0, k1) = if light() {
        (0x00ff_ffff, 0.55, 0.7)
    } else {
        (0x0000_0000, 0.3, 0.58)
    };
    let (top, h) = (f32::from(r.origin.y), f32::from(r.size.height));
    let bands = (h / 2.).ceil().max(1.) as i32;
    for i in 0..bands {
        let y = i as f32 * 2.;
        let c = mix(hue, to, k0 + (k1 - k0) * (y / h.max(1.)));
        let band = Bounds::new(point(r.origin.x, px(top + y)), size(r.size.width, px((h - y).min(2.))));
        q(band, rgb(c));
    }
}

/// A rectangle's edges, `t` pixels thick.
fn outline(q: &mut impl FnMut(Bounds<Pixels>, Rgba), r: Bounds<Pixels>, c: Rgba, t: f32) {
    let (o, s, t) = (r.origin, r.size, px(t));
    q(Bounds::new(o, size(s.width, t)), c);
    q(Bounds::new(point(o.x, o.y + s.height - t), size(s.width, t)), c);
    q(Bounds::new(o, size(t, s.height)), c);
    q(Bounds::new(point(o.x + s.width - t, o.y), size(t, s.height)), c);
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
    if c.midi && lane.is_none() {
        let notes = c
            .raw
            .get("notes")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let heard = heard_notes(notes, c.length, p.song.bpm);
        let (low, high) = key_span(&heard);
        let row = hh / f32::from(high - low + 1);
        let old = c.raw.get("stale").and_then(Value::as_bool) == Some(true);
        if old || c.raw.get("blob").is_none_or(Value::is_null) {
            // not bounced yet, or out of date: striped (today's)
            let mut x = l;
            while x < r {
                q(a.r(x, y, 4.0_f32.min(r - x), hh), alpha(0x00ff_ffff, 0.12));
                x += 10.;
            }
        }
        for n in &heard {
            let (x0, x1) = (g.x(c.start + n.on) as f32, g.x(c.start + n.on + n.len) as f32);
            let (x0, x1) = (x0.max(l), (x1 - 0.5).min(r));
            if x1 < l || x0 > r {
                continue;
            }
            let ny = y + f32::from(high - n.key) * row;
            q(
                a.r(x0, ny, (x1 - x0).max(1.), (row - 0.5).max(1.)),
                alpha(INK, 0.45 + 0.55 * n.vel),
            );
        }
        return;
    }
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
        if y1 - y0 < 1. {
            // silence (or peaks not in yet): a faint centre line, not a hard dark band (light themes)
            q(a.r(x as f32, mid - 0.5, 1., 1.), alpha(INK, 0.2));
            continue;
        }
        // two passes: a light highlight half a pixel up, then the dark stroke
        q(a.r(x as f32, y0 - 0.5, 1., (y1 - y0).max(1.)), alpha(0x00ff_ffff, 0.4));
        q(a.r(x as f32, y0, 1., (y1 - y0).max(1.)), alpha(INK, 0.75));
    }
}

/// The file `path` as an import onto `song`, once it's known to be sound (it decodes all of it: off the UI thread).
fn read_import(
    song: String,
    path: PathBuf,
    ext: String,
    name: String,
    start: f64,
    track: Option<Value>,
) -> Result<JamCmd, String> {
    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
    #[allow(clippy::cast_precision_loss)] // a file size
    if size as f64 > DRIVE_MAX {
        return Err(format!("{name} is too big for the room."));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("Couldn't read {name}: {e}"))?;
    let ch = pf_files::decode_48k(bytes, Some(&ext)).map_err(|e| format!("Couldn't read {name}: {e}"))?;
    #[allow(clippy::cast_precision_loss)] // samples
    let length = ch.first().map_or(0, Vec::len) as f64;
    if length < 1.0 {
        return Err(format!("{name} has no sound in it."));
    }
    Ok(JamCmd::Import {
        song,
        path,
        ext,
        name,
        start: start.max(0.0).round(),
        length,
        track,
    })
}

/// A note a MIDI region plays: when (samples from the region's start), how long, its key and how hard (0 to 1).
struct Heard {
    on: f64,
    len: f64,
    key: u8,
    vel: f32,
}

/// Today's `notesHeard`: the notes (flat [tick, ticks, key, velocity], 480 a beat) that start inside the region's
/// `length` samples, each cut at its end.
fn heard_notes(notes: &[Value], length: f64, bpm: f64) -> Vec<Heard> {
    let samples = |ticks: f64| ticks * 6000.0 / bpm; // 48 kHz
    notes
        .as_chunks::<4>()
        .0
        .iter()
        .filter_map(|n| {
            let v = |i: usize| n[i].as_f64();
            let on = samples(v(0)?);
            (on >= 0.0 && on < length).then_some(Heard {
                on,
                len: samples(v(1)?).min(length - on),
                key: v(2)?.clamp(0.0, 127.0) as u8,
                vel: (v(3)? / 127.0).clamp(0.0, 1.0) as f32,
            })
        })
        .collect()
}

/// The keys the drawing spans, lowest and highest: at least an octave.
fn key_span(notes: &[Heard]) -> (u8, u8) {
    let low = notes.iter().map(|n| n.key).min().unwrap_or(60);
    let mut high = notes.iter().map(|n| n.key).max().unwrap_or(60);
    if high - low < 12 {
        high = (high + (12 - (high - low)).div_ceil(2)).min(127);
    }
    (high.saturating_sub(12).min(low), high)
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
            q(a.r(x as f32, y, 1., hh * (1. - k)), alpha(INK, 0.55));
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
            .on_action(cx.listener(|s, _: &AddMarker, _, cx| s.add_marker(cx)))
            .on_action(cx.listener(|s, _: &ToggleMix, _, cx| {
                let on = s.mix.on;
                s.set_mix(!on, cx);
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
            .on_action(cx.listener(|s, _: &ToggleInspector, _, cx| s.toggle_inspector(cx)))
            .on_action(cx.listener(|s, _: &ToggleClick, _, cx| s.toggle_metronome(cx)))
            .on_action(cx.listener(|s, _: &OpenKeys, w, cx| s.toggle_keys(w, cx)))
            .on_action(cx.listener(|s, _: &Escape, window, cx| {
                if s.keys_escape(window, cx) {
                    return;
                }
                if s.lcd_cancel(window, cx) {
                    return;
                }
                if s.close_pin(window, cx) {
                    return cx.notify();
                }
                // the rename box's own Escape never runs: this one comes first, and hands the keys back
                if s.naming.take().is_some() {
                    window.focus(&s.focus, cx);
                    return cx.notify();
                }
                // one thing a press: a drag, a mark, a question, Export, then the selection
                if s.reorder.take().is_none()
                    && s.size_drag.take().is_none()
                    && s.drag.take().is_none()
                    && s.mark_drag.take().is_none()
                    && s.note_drag.take().is_none()
                    && s.mark.take().is_none()
                    && s.ask.take().is_none()
                    && !s.close_export(cx)
                {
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
            .on_action(cx.listener(|s, _: &AddNote, w, cx| s.compose_note(notes::Mode::New, w, cx)))
            .on_action(cx.listener(|s, _: &Taller, _, _| s.set_size(true)))
            .on_action(cx.listener(|s, _: &Shorter, _, _| s.set_size(false)))
            .on_action(cx.listener(|s, _: &FitTracks, _, cx| s.fit_tracks(cx)))
            .on_action(cx.listener(|s, _: &Copy, _, cx| s.copy(cx)))
            .on_action(cx.listener(|s, _: &Paste, _, cx| s.paste(cx)))
    }
}

impl Render for JamView {
    #[allow(clippy::too_many_lines)] // one element tree, built top to bottom
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // the cycle moves from many places (its brace, C, a drag): the engine hears each change once, from here
        SCALE.store(
            (f32::from(window.rem_size()) / 16.).to_bits(),
            std::sync::atomic::Ordering::Relaxed,
        );
        self.player.cycle(self.loop_span());
        self.sync_click();
        // the focus on a control that the last click didn't put there: Space and Enter press it, not play
        let tabbed = window
            .focused(cx)
            .is_some_and(|f| f != self.focus && Some(&f) != self.clicked.as_ref());
        let root = div()
            .id("jam")
            .key_context(if tabbed { "Jam Tabbed" } else { "Jam" })
            .capture_any_mouse_down(cx.listener(|_, _, window, cx| {
                // once the click has put the focus where it goes
                cx.defer_in(window, |s, window, cx| {
                    s.clicked = window.focused(cx);
                    cx.notify();
                });
            }))
            .capture_action(cx.listener(|s, _: &FocusNext, _, cx| {
                s.clicked = None;
                cx.notify();
            }))
            .capture_action(cx.listener(|s, _: &FocusPrev, _, cx| {
                s.clicked = None;
                cx.notify();
            }))
            // the focus has a node a screen reader can land on (#1154): the room, then its parts by their own roles
            .role(Role::Group)
            .aria_label("Jam room")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(pal().deep))
            .text_color(rgb(pal().text))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_modifiers_changed(cx.listener(|s, e: &gpui::ModifiersChangedEvent, _, cx| {
                if !matches!(s.drag, Some(Drag::Move { .. } | Drag::Trim { .. })) {
                    return;
                }
                s.free = free_of(e.modifiers, cx);
                if let Some(Drag::Move { copy, .. }) = &mut s.drag {
                    *copy = e.modifiers.alt;
                }
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up));
        let root = Self::keyed(root, cx);

        let Some(song) = self.song.clone().filter(|_| self.vm.open.is_some()) else {
            if self.vm.open.is_some() {
                return root
                    .child(div().p_3().child("Opening the song…"))
                    .children(self.render_status());
            }
            let list = self.render_list(cx);
            let keys = self.render_keys(window, cx);
            return root.relative().child(list).children(keys);
        };

        // the lanes' width as last painted
        let w = f64::from(un(self.bounds.get().size.width));
        if w > 0.0 {
            self.geo.width = w;
        }
        self.engine_check();
        let pos = self.now();
        self.end_for_everyone();
        if self.transport.playing() {
            if self.follow && self.drag.is_none() {
                self.geo.follow(self.head_was, pos);
            }
            self.head_was = Some(pos);
            window.request_animation_frame();
        }
        let shown = match &self.drag {
            Some(d) => (self.drag_ops(&song, d).ok())
                .and_then(|_| preview(&song, d, self.free || !self.snap))
                .map_or_else(|| song.clone(), Rc::new),
            None => song,
        };
        let cycle = match &self.drag {
            Some(Drag::Cycle {
                punch: false,
                mode,
                from,
                was,
                now,
            }) if self.moved => Some(cycle_after(&shown, *mode, *from, *was, *now)),
            _ => self.cycle,
        };
        let punch = match &self.drag {
            Some(Drag::Cycle {
                punch: true,
                mode,
                from,
                was,
                now,
            }) if self.moved => Some(self.punch_after(&shown, *mode, *from, *was, *now)),
            _ => self.rec.range,
        }
        .filter(|_| self.rec.punch);
        let marquee = match &self.drag {
            Some(Drag::Marquee { x0, y0, x1, y1 }) if self.moved => Some((*x0, *x1, *y0, *y1)),
            _ => None,
        };
        let rows = rows(&shown, self.size(), self.own_heights(), &self.folders);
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
        self.xfer = self.transfers_now(&shown);
        if !self.xfer.loading.is_empty() || !self.xfer.ghosts.is_empty() || !self.saved.is_empty() {
            window.request_animation_frame();
        }
        let swipe = match (&self.drag, self.mark) {
            (Some(Drag::Swipe { t, c, k, x0, x1 }), _) => Some((*t, *c, *k, *x0, *x1)),
            (_, Some(m)) => Some((m.t, m.c, m.k, m.from, m.to)),
            _ => None,
        };
        let p_tops = slots(&rows, self.lifted());
        let p = Paint {
            bands: self.note_bands(&shown),
            song: shown.clone(),
            geo: self.geo,
            tops: p_tops.clone(),
            lifted: self.lifted().map(|l| l.0),
            rows: rows.clone(),
            y0: self.y0,
            sel: self.sel.clone(),
            folders: self.folders.clone(),
            cycle,
            cycle_on: self.cycle_on,
            punch,
            marquee,
            head: pos,
            swipe,
            peaks,
            bounds: self.bounds.clone(),
            loading: self.xfer.loading.clone(),
            ghosts: self.xfer.ghosts.clone(),
            phase: phase(),
        };
        let mut lanes = div()
            .id("jam-lanes")
            .role(Role::List)
            .aria_label("Tracks")
            .relative()
            .flex_1()
            .min_w(u(0.))
            .h_full()
            .overflow_hidden()
            .cursor(self.hover)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::context_menu))
            .on_scroll(cx.listener(Self::wheel))
            .on_pinch(cx.listener(Self::pinch))
            .on_drop(cx.listener(|s, p: &ExternalPaths, w, cx| s.dropped(p, w, cx)))
            // files on their way in move the ghost
            .on_drag_move::<ExternalPaths>(cx.listener(|s, e: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                s.pointer = Some((e.event.position.x, e.event.position.y));
                cx.notify();
            }))
            .child(
                canvas(|_, _, _| (), move |b, (), window, _| paint(b, &p, window))
                    .absolute()
                    .size_full(),
            )
            .children(self.render_labels(&shown, &rows, cx))
            .children(self.render_pins(&shown, &rows, &p_tops, cx))
            .children(self.drag_overlay(&rows))
            .child({
                let (bar, beat, _) = shown.bar_beat(pos);
                focus_ring(div().id("jam-ruler"))
                    .key_context("Slider")
                    .role(Role::Slider)
                    .aria_label(SharedString::from(format!(
                        "Playhead: bar {bar}, beat {beat}. Left and Right move a beat, with Shift a bar, Home the start"
                    )))
                    .focusable()
                    .tab_stop(true)
                    .absolute()
                    .left_0()
                    .top(u(CYCLE_H + PUNCH_H))
                    .w_full()
                    .h(u(RULER_H - CYCLE_H - PUNCH_H - MARK_H))
            })
            .children(self.file_ghost(&rows, cx));
        if shown.tracks.is_empty() {
            lanes = lanes.child(
                div()
                    .absolute()
                    .top(u(RULER_H + 16.))
                    .left(u(16.))
                    .text_color(rgb(pal().muted))
                    .child("An empty song. Drop audio or .mid files here, press Record, or use Import."),
            );
        }
        let heads = div()
            .w(u(HEAD_W))
            .h_full()
            .when(self.mix.on, |d| d.bg(tint(pal().accent, 0.06)))
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(pal().row))
            .child(
                div()
                    .h(u(RULER_H))
                    .flex()
                    .items_center()
                    .flex_col()
                    .items_start()
                    .justify_center()
                    .gap(u(2.))
                    .px_2()
                    .text_size(u(11.))
                    .text_color(rgb(pal().muted))
                    .child(tracks_label(shown.tracks.len()))
                    .child(self.render_corner(cx)),
            )
            .child(self.render_heads(&shown, &rows, window, cx));
        let wide_window = f32::from(window.viewport_size().width) >= inspector::OPEN_FROM;
        self.inspector = self.vm.layout.inspector_open.unwrap_or(wide_window);
        self.lcd_follow_selection(window, cx);
        let (bar, strip) = self.render_bar(&shown, pos, cx);
        // a friend deleted the note whose popover was open
        let gone = |id: &Value| (self.song.as_deref()).is_none_or(|s| !s.notes.iter().any(|n| n.id == *id));
        if self.nt.open.as_ref().is_some_and(|(id, _)| gone(id)) {
            self.close_pin(window, cx);
        }
        let pin = self.render_pin_popover(cx);
        // Export's popover over the tracks' top-left, the open menu where it was opened
        let export = self.export.clone().map(|p| {
            deferred(
                anchored()
                    .position(self.bounds.get().origin + point(u(8.), u(RULER_H)))
                    .snap_to_window()
                    .child(p),
            )
            .with_priority(1)
        });
        let menu = self
            .menu
            .as_ref()
            .map(|m| deferred(anchored().position(m.at).snap_to_window().child(m.menu.clone())).with_priority(2));
        self.follow_selection();
        let inspector = self.inspector.then(|| self.render_inspector(&shown, window, cx));
        let region_bar = (!self.inspector).then(|| self.render_region_bar(&shown, cx)).flatten();
        let main = div()
            .flex_1()
            .min_w(u(0.))
            .min_h(u(0.))
            .flex()
            .flex_col()
            .child(strip)
            .children(self.space.clone())
            .children(self.render_ask(cx))
            .child(
                div()
                    .flex_1()
                    .min_h(u(0.))
                    .flex()
                    .child(heads)
                    .child(lanes)
                    .children(self.render_side(cx)),
            )
            .children(self.render_console(window, cx))
            // under the tracks, so a selection never moves them (a click lands where it was aimed)
            .children(region_bar)
            .children(self.render_transfers(cx))
            .children(self.render_status());
        let keys = self.render_keys(window, cx);
        root.relative()
            .child(bar)
            .child(div().flex_1().min_h(u(0.)).flex().children(inspector).child(main))
            .children(export)
            .children(menu)
            .children(pin)
            .children(keys)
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

/// Milliseconds since the epoch, the engine's clock for `JamPlayAt`.
fn wall_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use pf_core::jam::vm::TrackSize;

    #[test]
    fn a_region_title_keeps_to_what_shows() {
        assert_eq!(uncovered((0.0, 100.0), [(60.0, 200.0)].into_iter()), [(0.0, 60.0)]);
        assert_eq!(
            uncovered((0.0, 100.0), [(20.0, 30.0)].into_iter()),
            [(0.0, 20.0), (30.0, 100.0)]
        );
        assert_eq!(uncovered((0.0, 100.0), [(-5.0, 100.0)].into_iter()), []);
    }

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
            gain: 1.0,
            pan: 0.0,
            stereo: true,
            clips: Vec::new(),
        };
        assert_eq!(color_of(&t(Some(2), "x"), 5), COLORS[2]);
        // one maker's neighbouring tracks differ
        assert_ne!(color_of(&t(None, "Sam"), 0), color_of(&t(None, "Sam"), 1));
        assert_eq!(alpha(0x0011_2233, 1.0), rgba(0x1122_33ff));
    }
}

#[cfg(test)]
mod reorder_tests {
    #[test]
    fn a_midi_region_draws_the_notes_it_plays() {
        use serde_json::json;
        // 120 BPM: a tick is 50 samples; the second note is cut at the end, the third starts past it
        let n = [0, 480, 60, 127, 960, 480, 72, 64, 2000, 10, 30, 1].map(|x| json!(x));
        let h = super::heard_notes(&n, 60_000.0, 120.0);
        assert_eq!(h.len(), 2);
        assert_eq!((h[1].on, h[1].len, h[1].key), (48_000.0, 12_000.0, 72));
        assert_eq!(super::key_span(&h), (60, 72));
        assert_eq!(super::key_span(&h[..1]), (54, 66), "one note: an octave about it");
        assert_eq!(super::key_span(&[]), (54, 66));
    }

    use super::*;

    #[test]
    fn the_pointer_maps_to_the_tracks_at_any_zoom() {
        for z in [1.0f32, 1.5, 1.75, 2.0] {
            // 30 design px under the ruler, scrolled 10: window pixels are the design ones times the zoom
            let (origin, y0) = (px(200.), 10.);
            let y = origin + px((RULER_H + 30.) * z);
            assert!((un_at(y - origin, z) - RULER_H + y0 - 40.).abs() < 1e-3, "zoom {z}");
        }
    }

    fn song(ids: &[u32]) -> Song {
        let tracks: Vec<Value> = ids
            .iter()
            .map(|id| json!({ "id": id, "name": "t", "clips": [] }))
            .collect();
        Song::from_json(&json!({ "id": "s", "bpm": 120, "beats": 4, "tracks": tracks }))
    }

    #[test]
    fn a_lifted_track_is_followed_by_its_id_while_the_list_changes() {
        let held = Some(("3".to_owned(), 5.0, 1.0));
        assert_eq!(lifted_at(&song(&[1, 2, 3]), held.as_ref()), Some((2, 5.0, 1.0)));
        // a friend deletes track 1: still track 3, not whatever moved into its place
        assert_eq!(lifted_at(&song(&[2, 3, 4]), held.as_ref()), Some((1, 5.0, 1.0)));
        assert_eq!(lifted_at(&song(&[1, 2]), held.as_ref()), None);
    }

    #[test]
    fn the_delete_question_names_uploads_and_refuses_a_recording_track() {
        let up = |id: &str, song: &str, track: u32| TransferVm {
            id: id.into(),
            name: "take".into(),
            up: true,
            song: song.into(),
            error: None,
            track: Some(json!(track)),
            span: None,
            path: None,
        };
        let mut seen = BTreeSet::new();
        note_uploads(
            &mut seen,
            &[up("1", "s", 3), up("2", "other", 3), up("3", "s", 4)],
            "s",
            &json!(3),
        );
        // landed since: still counted
        note_uploads(&mut seen, &[], "s", &json!(3));
        assert_eq!(seen.len(), 1);
        assert_eq!(track_question("Gtr", false, 0, false), "Delete “Gtr” for everyone?");
        assert!(track_question("Gtr", true, 1, false).contains("and its takes for everyone? A take of yours"));
        assert!(track_question("Gtr", true, 0, true).contains("being recorded on"));
    }

    #[test]
    fn a_take_is_found_again_by_its_file_and_named_when_it_isnt_yours() {
        let clip = |ats: &[u32]| {
            let lanes: Vec<Value> = (ats.iter())
                .map(|at| json!({ "start": 0, "length": 10, "blob": "loop", "in": at }))
                .collect();
            let t =
                json!({ "id": 1, "clips": [{ "id": 2, "start": 0, "length": 10, "blob": "loop", "lanes": lanes }] });
            Song::from_json(&json!({ "id": "s", "bpm": 120, "beats": 4, "tracks": [t] }))
        };
        let was = clip(&[0, 10, 20]);
        let take = was.tracks[0].clips[0].lanes[1].clone();
        assert_eq!(lane_of(&clip(&[10, 20]).tracks[0].clips[0], &take), Some(0));
        assert_eq!(lane_of(&clip(&[0, 20]).tracks[0].clips[0], &take), None);
        assert_eq!(whose(["ann", "bob", "ann"].into_iter(), "bob"), " by ann");
        assert_eq!(whose(["bob"].into_iter(), "bob"), "");
    }

    #[test]
    fn play_is_everyones_in_the_open_songs_jam_voice() {
        assert!(play_is_everyones(false, Some("a"), Some("a")));
        assert!(play_is_everyones(true, None, Some("a")));
        assert!(!play_is_everyones(false, Some("b"), Some("a")));
        assert!(!play_is_everyones(false, None, None));
    }

    #[test]
    fn a_header_held_at_an_edge_scrolls_on_and_a_moved_track_stays_in_view() {
        assert_eq!(edge_scroll(100., 200., 400., 1000.), 100.);
        assert_eq!(edge_scroll(100., 20., 400., 1000.), 86.);
        assert_eq!(edge_scroll(100., 380., 400., 1000.), 114.);
        assert_eq!(edge_scroll(100., -900., 400., 1000.), 76.);
        assert_eq!(edge_scroll(0., 10., 400., 1000.), 0.);
        assert_eq!(edge_scroll(630., 399., 400., 1000.), 640.);
        assert_eq!(into_view(0., 500., 100., 400.), 200.);
        assert_eq!(into_view(300., 100., 100., 400.), 100.);
        assert_eq!(into_view(50., 100., 100., 400.), 50.);
    }

    #[test]
    fn a_lifted_header_lands_after_the_rows_whose_middle_it_passed() {
        let r = |y| Row { y, h: 100., base: 100. };
        let rows = [r(0.), r(100.), r(200.)];
        assert_eq!(drop_index(&rows, 0, 10.), 0);
        assert_eq!(drop_index(&rows, 0, 160.), 1);
        assert_eq!(drop_index(&rows, 0, 900.), 2);
        assert_eq!(drop_index(&rows, 2, 10.), 0);
    }
}

//! The jam room (#1000, the UI on #958's `JamState`): the song list, and the open song as Logic lays it out: the
//! control bar (transport, LCD with tempo and meter, mode lamps), the ruler with its cycle and punch braces, track
//! headers (name, M S R, REC, volume) and the tracks area with regions, waveforms, take folders and the playhead.
//! Everything sends `JamCmd`s; the core predicts each edit at once. The geometry, hit-testing and the ops are
//! `model`'s, tested there.
// timeline geometry: x, y, t(rack), c(lip), k (lane) read as the maths they are; positions are whole samples, so
// comparing them exactly is right
#![allow(clippy::many_single_char_names, clippy::float_cmp)]
mod add_track;
mod arrive;
mod bounce;
#[cfg(test)]
mod chat_tests;
mod ids;
mod inspector;
mod instrument;
#[cfg(test)]
mod instrument_tests;
mod keyboard;
pub(crate) mod keymap;
mod keys_board;
mod keys_panel;
mod lcd;
mod members;
mod midi;
pub(super) mod mix;
mod model;
mod new_region;
mod notes;
mod others;
pub mod play;
pub mod popout;
pub mod rec;
pub(super) mod roll;
mod settings;
pub mod side;
mod smoke;
mod track;
#[cfg(test)]
mod window_tests;
mod xfer;

mod bar;
mod dragging;
mod edit;
mod files;
mod groups;
mod heads;
mod held;
mod labels;
mod menus;
mod paint;
mod pointer;
pub mod questions;
mod region_bar;
mod render;
mod song_list;
mod state;
mod status;
mod transport;
mod waiting;
mod zoom;
use bar::{bar_well, btn, chip, fx_chip};
use files::note_uploads;

// what the tests below and in `window_tests` reach through `super`
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use xfer::Xfer;
#[cfg(test)]
use {
    dragging::{drop_index, edge_scroll, into_view, lifted_at},
    labels::{lane_of, uncovered},
    model::{Row, rows},
    paint::{heard_notes, key_span},
    pf_core::jam::vm::TransferVm,
    questions::{track_question, whose},
    serde_json::json,
    transport::play_is_everyones,
};

use gpui::{
    App, AppContext as _, Bounds, Context, CursorStyle, Entity, FocusHandle, Focusable, Pixels, Point, Rgba, px, rgba,
};
use pf_core::Command;
use pf_core::jam::net::Progress;
use pf_core::jam::vm::{JamVm, Layout};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};

use model::{Drag, Geo, MARK_H, RATE, RULER_H, Song, Transport, pan_op, pan_text};

use crate::jam_export::ExportPopover;
use crate::jam_export::drag::{DragNote, DragOut};
use crate::palette::pal;
use crate::widgets::Menu;
use crate::widgets::a11y::focus_ring;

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
/// Track colors (today's `JAM_COLORS`): a track's own `color`, else its maker's name colour.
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
    match t.color {
        Some(c) => COLORS[c % COLORS.len()],
        None => pf_core::people::color_of(&t.by),
    }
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
            GroupTracks,
            ToggleClick,
            OpenKeys,
            EditNotes,
            NewRegion,
            NoteUp,
            NoteDown,
            OctaveUp,
            OctaveDown,
            Duplicate,
            Quantize,
            PrevNote,
            NextNote,
            DrawNote
        ]
    );
}

/// The jam room's keys (`keymap`'s table, with yours on top), only while the jam room has the keyboard.
pub fn bind_keys(cx: &mut App) {
    keymap::bind(cx);
}

/// A question the jam room asks before it acts (deleting is for everyone).
#[derive(Debug, Clone)]
enum Ask {
    /// A message of yours in the song's chat: channel and id.
    Msg(String, pf_proto::MsgId),
    /// The `marker` op that deletes it.
    Marker(Value),
    Takes(Vec<Value>),
    Song(String),
    Note(Value),
    /// A track: its delete op, and your uploads into it seen since it was asked (by id).
    Track(Value, BTreeSet<String>),
    /// A take folder's pass: its op and the take itself, found again by its file and place in it.
    Lane(Value, model::Lane),
    /// Discard what one recording made, waiting to be uploaded (#1515).
    Take(String),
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
    /// The button it was clicked open from: it hangs off that instead.
    by: Option<crate::widgets::ByButton>,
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
    /// Regions and waveforms still on their way in (today's `.jam-clipw.new` and `canvas.drawn`).
    arrivals: (arrive::Arrivals, arrive::Arrivals, arrive::Arrivals),
    /// A track header just let go: its id, the top it was let go at, and when; then how much of the glide is left.
    landing: Option<(String, f32, gpui::Instant)>,
    glide: f32,
    sel: BTreeSet<String>,
    /// The last of the core's id moves followed (`ids`).
    ids_seen: u64,
    /// Which opening of the song this is (`SongVm::since`).
    since: u64,
    folders: BTreeSet<String>,
    drag: Option<Drag>,
    /// Where the drag's pointer last was (and Alt), and what keeps scrolling while it's held at an edge.
    drag_at: (f64, f32, bool),
    drag_tick: Option<gpui::Task<()>>,
    /// The outline of our drag last sent to the others, and when (`others.rs`).
    shared_drag: Option<(Vec<pf_proto::JamDragAt>, std::time::Instant)>,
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
    /// The box asking about takes held for an answer (#1515).
    /// The waiting takes' list is asked for; else they are one line.
    waits_open: bool,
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
    /// An empty MIDI region asked for: the roll opens on it.
    making: Option<new_region::Making>,
    bounces: bounce::Bounces,
    keyboard: keyboard::Keyboard,
    roll: roll::Roll,
    rec: rec::Rec,
    /// Your solo: track ids (as JSON text). Your own, never the song's.
    solo: BTreeSet<String>,
    /// Track headers picked with ⌘/Ctrl or Shift (#672).
    heads: BTreeSet<String>,
    /// The groups you folded (`song:group`).
    // shortcut: kept while the app runs only; save it with the layout if people miss it
    folded_groups: BTreeSet<String>,
    /// The groups you edit region by region (`song:group`); the others are linked.
    unlinked_groups: BTreeSet<String>,
    group_lift: Option<groups::GroupLift>,
    /// What Copy took: (track id, the region as the song has it).
    copied: Vec<(Value, Value)>,
    /// The plug-in list, while open.
    plugin_pick: Option<gpui::Entity<crate::widgets::picker::Picker>>,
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
    naming: Option<(track::Naming, crate::widgets::rename::Rename)>,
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
            arrivals: Default::default(),
            landing: None,
            glide: 0.,
            sel: BTreeSet::new(),
            ids_seen: 0,
            since: 0,
            folders: BTreeSet::new(),
            drag: None,
            drag_at: (0.0, 0.0, false),
            drag_tick: None,
            shared_drag: None,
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
            waits_open: false,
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
            making: None,
            bounces: bounce::Bounces::default(),
            keyboard: keyboard::Keyboard::new(cx),
            roll: roll::Roll::new(cx.focus_handle()),
            rec: rec::Rec::default(),
            solo: BTreeSet::new(),
            heads: BTreeSet::new(),
            folded_groups: BTreeSet::new(),
            unlinked_groups: BTreeSet::new(),
            group_lift: None,
            copied: Vec::new(),
            menu: None,
            plugin_pick: None,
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

    // ---------- transport and keys

    // ---------- copy, paste, import

    // ---------- the pointer
}

impl Focusable for JamView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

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

/// The layout the app keeps for the jam room (`JamEvent::Layout`), read back at launch; a bad file is the default.
pub fn load_layout(settings: &Path) -> Layout {
    crate::rooms::read_json(&settings.join("jam-layout.json"))
}

/// Keeps the jam room's layout for the next launch.
pub fn save_layout(settings: &Path, l: &Layout) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(l).map_err(std::io::Error::other)?;
    crate::rooms::write_atomic(&settings.join("jam-layout.json"), &bytes)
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
        let kept = std::fs::read_dir(&dir).unwrap().flatten();
        assert!(
            kept.into_iter()
                .any(|f| f.file_name().to_string_lossy().contains(".bad-")),
            "and set aside"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let file = dir.join("jam-layout.json");
            save_layout(&dir, &l).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
            assert_eq!(load_layout(&dir), Layout::default());
            let saved = save_layout(&dir, &Layout::default());
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert!(saved.is_err(), "what couldn't be read isn't written over");
            assert_eq!(load_layout(&dir), l);
        }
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
        assert_eq!(color_of(&t(Some(2), "x")), COLORS[2]);
        assert_eq!(color_of(&t(Some(14), "x")), COLORS[2]);
        // else today's `colorOf(t.by)`: the maker's name colour
        assert_eq!(color_of(&t(None, "Sam")), pf_core::people::color_of("Sam"));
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

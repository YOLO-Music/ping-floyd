//! The mixer in its own window (#957): strips side by side in a lane that scrolls sideways, To call (the master)
//! on the right, meters at 30 Hz. It draws `pf-core`'s `MixerVm` and sends `MixerCommand`s; it decides nothing.
pub(crate) use crate::widgets::lamp::{lamp, lamp_look};
mod ask;
mod daw;
pub mod engine;
mod friends;
mod fx_install;
pub(crate) mod look;
pub(crate) mod meter;
mod pick;
pub mod racks;
mod saved;
mod scenes;
mod song;
pub(crate) use song::plays_for_picker;
pub(crate) mod born;
mod console;
mod header;
mod open;
mod rows;
mod scan;
mod settings;
mod slots;
use born::Born;
mod strip;
pub(crate) use strip::zoom;

use crate::widgets::motion::{Enter, Motion as _, Presence, T_2};
use console::{console, lane, pinned};
use header::problem_line;
pub use open::{MixerWiring, open};
use open::{PLACE, Place};
pub(crate) use open::{follow_zoom, main_window, to_main};

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::Focusable as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext as _, Bounds, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, WindowBounds, div, px, rgb,
};
use pf_core::{AddGuess, MixerCommand, MixerVm, SlotAt, StripId};
use pf_proto::MemberId;
use tokio::sync::mpsc;

use self::engine::Engine;
use self::meter::Meter;
pub use self::saved::{FileStorage, flush_saves, save_on_quit};
use crate::palette::{AMBER, GREEN, RED, pal};
use crate::views::ears::Track;
use crate::views::{
    ChannelNext, ChannelPrev, FocusNext, FocusPrev, OpenSettings, OpenShortcuts, OpenSwitcher, UnreadNext, UnreadPrev,
    ZoomIn, ZoomOut, ZoomReset,
};
use crate::widgets::a11y::{Announcer, FocusRule};
use crate::widgets::chip::{chip, face, icon_chip, menu_row, picked_chip, x_chip};
use crate::widgets::picker::{Picked, Picker};
use crate::widgets::rename::Rename;

/// The meters' rate (ADR-026).
const FRAME: Duration = Duration::from_millis(33);
/// Today's converter clip: the raw input at −0.1 dBFS or more, before the trim.
const CLIP_RAW: f32 = 0.988_553;
/// How long a strip's Trim slot says Clipping after the last one, and how often a screen reader hears it at most.
const CLIP_HOLD: Duration = Duration::from_secs(5);
/// The trimmed input peaking past this turns the Trim slot amber (today's).
const HOT_DB: f64 = -6.0;
/// What the trim's popover says while the interface clips (today's).
pub(crate) const CLIP_SAY: &str = "Your interface's input is clipping before the app: turn its gain knob down (or the mic level in your computer's sound settings).";

pub use friends::{FriendsLink, carry_mute};

/// What the last redraw showed ([`MixerWindow::drawn`]).
#[derive(Default, PartialEq)]
pub(crate) struct Drawn {
    levels: Vec<i32>,
    warned: (usize, Vec<u32>),
    friends: usize,
    drops: u64,
    loss: Option<String>,
    backing: pf_engine::Backing,
}

/// What's open under a strip or a slot (one at a time, like a popover).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Open {
    /// The strip's settings: name, colour, trim, the gate.
    Settings(StripId),
    /// A filled slot's actions, for the keyboard and the ⋯.
    Actions(SlotAt),
    /// The plug-in picker for a slot.
    Picker(SlotAt),
}

/// A strip being dragged by its grip.
#[derive(Clone)]
pub(crate) struct DragStrip(pub StripId, pub SharedString, pub usize, pub u32);
/// A slot being dragged (Alt/Option at the drop copies it).
#[derive(Clone)]
pub(crate) struct DragSlot(pub SlotAt, pub SharedString);

/// What follows the pointer while dragging.
pub(crate) struct Ghost(pub(crate) SharedString, pub(crate) u32);

impl Render for Ghost {
    /// A strip lifted off the lane: its name plate in its colour, a deep shadow.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(crate::widgets::tokens::u(crate::widgets::strip::WIDTH))
            .h(crate::widgets::tokens::u(look::LAMP_H + 8.))
            .px_2()
            .flex()
            .items_center()
            .justify_center()
            .rounded(crate::widgets::tokens::u(10.))
            .bg(rgb(look::mix(pal().panel, self.1, 0.35)))
            .border_1()
            .border_color(look::tint(self.1, 0.8))
            .shadow(vec![look::shadow(10., 24., 0.5, false)])
            .text_color(rgb(pal().text))
            .line_height(gpui::relative(crate::widgets::tokens::LH))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(self.0.clone())
    }
}

/// The mixer window's one view.
#[allow(clippy::struct_excessive_bools)] // independent switches of one window
pub struct MixerWindow {
    /// The strip whose settings are open, or were just shut.
    shut: Presence<u32>,
    born: Born,
    /// A strip just let go: which, how far the pointer was from its place, and when.
    landing: Option<(u32, gpui::Pixels, Instant)>,
    commands: mpsc::UnboundedSender<MixerCommand>,
    pub(crate) vm: MixerVm,
    engine: Arc<Engine>,
    pub(crate) meters: Vec<Meter>,
    pub(crate) inputs: Vec<f64>,
    /// When each strip's input last clipped (before its trim), and when that was last said.
    clips: std::collections::HashMap<StripId, Instant>,
    clip_said: Option<Instant>,
    /// When each strip's trimmed input last ran hot.
    hot: std::collections::HashMap<StripId, Instant>,
    /// The gain each strip's Auto level applies now, dB.
    pub(crate) auto_db: Vec<f32>,
    pub(crate) master: Meter,
    /// Protect's gain reduction this frame, dB (≤ 0).
    reduction: f32,
    drawn: Drawn,
    pub(crate) open: Option<Open>,
    pub(crate) adding: bool,
    /// Add app's chooser, while open: the running apps (empty while looking), or why there are none.
    apps: Option<Result<Vec<String>, String>>,
    name: Option<(StripId, Rename)>,
    /// A field just took the focus and isn't drawn yet: leave it there.
    new_field: bool,
    /// The strip with plug-ins whose removal waits for a yes.
    question: Option<ask::Question>,
    asked_focus: gpui::FocusHandle,
    /// Rescan is running.
    scanning: bool,
    /// The open slot's menu or plug-in list.
    popup: Option<slots::Popup>,
    /// Get free effects: what it's doing or how it ended, on the picker's button.
    fx_status: Option<String>,
    fx_busy: bool,
    /// The DAW found running (its name, where its output is set), for a DAW strip's steps.
    pub(crate) daw_app: Option<(&'static str, &'static str)>,
    /// The Friends view is shown (else Inputs).
    pub(crate) friends_view: bool,
    pub(crate) friends: friends::Friends,
    /// Each friend's voice and instrument meter.
    pub(crate) friend_meters: BTreeMap<(MemberId, Track), Meter>,
    pub(crate) link: FriendsLink,
    pub(crate) saved: FileStorage,
    /// The Scenes panel, when open.
    scenes: Option<scenes::Scenes>,
    /// Save a strip preset with its fader, pan, name and colour.
    pub(crate) looks: bool,
    /// The Low latency strip whose Reset was pressed once.
    pub(crate) resetting: Option<StripId>,
    device_said: Option<String>,
    /// What was last said for screen readers (a strip move, a clip).
    moved: Option<String>,
    /// The same words for the OS to speak.
    voice: Announcer,
    /// Popovers take the focus when they open and give it back when they close; Add input's chooser and the Scenes
    /// panel each have their own, as either can be open beside a popover.
    pub(crate) focus: FocusRule,
    pub(crate) adding_focus: FocusRule,
    scenes_focus: FocusRule,
    /// Where the focus rests when it is on no control, so the keys still reach the window.
    root: gpui::FocusHandle,
    /// What was open at the last draw.
    pub(crate) shown: Shown,
    /// Where the button of the open mic list or settings is, so only a press on it is kept from reaching it.
    pub(crate) opener_at: Rc<std::cell::Cell<Bounds<gpui::Pixels>>>,
    /// Each strip's device button and list (#1450), and the output's.
    pickers: std::collections::HashMap<StripId, gpui::Entity<Picker>>,
    out_picker: gpui::Entity<Picker>,
    /// When the engine last opened a device: what it drops while starting is not counted.
    opened: Instant,
    /// Add input's button: it isn't drawn while its chooser is, so its handle is kept here.
    add_focus: gpui::FocusHandle,
    /// How far the lane scrolls each frame while a dragged strip is at its edge.
    edge: f32,
    /// Dropouts the engine counted since the window opened, the engine's last raw count, and how many were
    /// acknowledged (a tap on the warning).
    drops: (u64, u64, u64),
    /// "What is Low latency?" is open.
    help_low: bool,
    /// The shell, so push-to-talk works while this window has the focus.
    pub(crate) ptt: Option<WeakEntity<crate::views::Shell>>,
    /// The call's packet-loss hint, read from the main window each frame.
    loss: Option<String>,
    /// The lane's scroll, so a drag at its edge can move it.
    lane: gpui::ScrollHandle,
    mute_audio: bool,
    /// The Song strip: the backing track.
    song: song::Song,
}

/// What's open: a popover, Add input's chooser, the Scenes panel.
pub(crate) type Shown = (Option<Open>, bool, bool);

/// How long a stream takes to start: a driver open usually misses a deadline, with nothing wrong.
const STARTING: std::time::Duration = std::time::Duration::from_millis(1500);

impl MixerWindow {
    #[allow(clippy::too_many_lines)] // the window's wiring, one step after another
    fn new(w: MixerWiring, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut vm = w.vm;
        let first = vm.borrow_and_update().clone();
        // what is already wrong when the window opens is said too
        let mut device_said = None;
        let already = news(&MixerVm::default(), &first, &mut device_said);
        cx.spawn(async move |this, cx| {
            while vm.changed().await.is_ok() {
                let v = vm.borrow_and_update().clone();
                if this.update(cx, |m, cx| m.set_vm(v, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FRAME).await;
                if this.update(cx, MixerWindow::tick).is_err() {
                    break;
                }
            }
        })
        .detach();
        // its size and place, for the next open (FileStorage writes once a drag settles)
        let saved = w.saved.clone();
        cx.observe_window_bounds(window, move |_, window, cx| {
            use pf_core::Storage as _;
            let wb = window.window_bounds();
            let b = wb.get_bounds(); // maximized or full screen: the size it goes back to
            let Some(display) = window.display(cx).and_then(|d| d.uuid().ok()) else {
                return;
            };
            let p = Place {
                display: display.to_string(),
                x: b.origin.x.into(),
                y: b.origin.y.into(),
                w: b.size.width.into(),
                h: b.size.height.into(),
                maximized: matches!(wb, WindowBounds::Maximized(_)),
            };
            if let Ok(text) = serde_json::to_string(&p) {
                saved.set(PLACE, &text);
            }
        })
        .detach();
        // closing the window stops what it alone shows: Hear and Solo
        let closed = w.commands.clone();
        cx.on_release(move |m, cx| {
            m.keep_name(cx); // a name still being typed
            let _ = closed.send(MixerCommand::Closed);
        })
        .detach();
        // a held push-to-talk key lets go when this window loses the focus (its key-up would never come)
        // (and a drag the OS took the mouse from stops scrolling the lane)
        cx.observe_window_activation(window, |m, w, cx| {
            if w.is_window_active() {
                return;
            }
            m.edge = 0.0;
            if let Some(s) = m.ptt.as_ref().and_then(WeakEntity::upgrade) {
                s.update(cx, crate::views::Shell::ptt_release);
            }
        })
        .detach();
        Self::follow_friends(&w.friends, cx);
        Self::find_daw(cx);
        let n = first.strips.len();
        let mut m = Self {
            commands: w.commands,
            vm: first,
            engine: w.engine,
            meters: vec![Meter::default(); n],
            inputs: vec![meter::SILENT_DB; n],
            clips: std::collections::HashMap::new(),
            clip_said: None,
            hot: std::collections::HashMap::new(),
            auto_db: vec![0.0; n],
            master: Meter::default(),
            reduction: 0.0,
            drawn: Drawn::default(),
            open: None,
            adding: false,
            apps: None,
            name: None,
            new_field: false,
            question: None,
            asked_focus: cx.focus_handle(),
            scanning: false,
            fx_status: None,
            fx_busy: false,
            daw_app: None,
            shut: Presence::default(),
            born: Born::default(),
            landing: None,
            friends_view: pf_core::Storage::get(&w.saved, friends::VIEW).as_deref() == Some("friends"),
            friends: friends::Friends::default(),
            friend_meters: BTreeMap::new(),
            link: w.friends.clone(),
            saved: w.saved.clone(),
            scenes: None,
            looks: false,
            moved: None,
            voice: Announcer::default(),
            focus: FocusRule::new(cx),
            adding_focus: FocusRule::new(cx),
            scenes_focus: FocusRule::new(cx),
            root: cx.focus_handle(),
            device_said,
            resetting: None,
            shown: Shown::default(),
            popup: None,
            opener_at: Rc::default(),
            add_focus: cx.focus_handle().tab_stop(true),
            pickers: std::collections::HashMap::new(),
            out_picker: {
                let (to, from) = (cx.weak_entity(), cx.weak_entity());
                pick::output_picker(
                    Rc::new(move |c, cx: &mut App| {
                        to.update(cx, |m, _| m.send(c)).ok();
                    }),
                    move |cx| from.upgrade().map(|m| m.read(cx).vm.clone()),
                    cx,
                )
            },
            opened: Instant::now(),
            edge: 0.0,
            drops: (0, 0, 0),
            help_low: false,
            ptt: None,
            loss: None,
            lane: gpui::ScrollHandle::new(),
            mute_audio: w.mute_audio,
            song: song::Song::default(),
        };
        m.keep_pickers(cx);
        if !already.is_empty() {
            m.say(already.join(" "), cx);
        }
        m.song_open();
        m.scan(false, cx); // the first scan: the TONE3000 link waits for it
        m
    }

    fn set_vm(&mut self, vm: MixerVm, cx: &mut Context<Self>) {
        // a meter follows its strip, so a move or a removal keeps each readout with its own strip
        let old: Vec<StripId> = self.vm.strips.iter().map(|s| s.id).collect();
        self.meters = vm
            .strips
            .iter()
            .map(|s| {
                old.iter()
                    .position(|o| *o == s.id)
                    .and_then(|i| self.meters.get(i).cloned())
                    .unwrap_or_default()
            })
            .collect();
        self.inputs.resize(vm.strips.len(), meter::SILENT_DB);
        if let Some(
            Open::Settings(id) | Open::Actions(SlotAt { strip: id, .. }) | Open::Picker(SlotAt { strip: id, .. }),
        ) = self.open
            && !vm.strips.iter().any(|s| s.id == id)
        {
            self.open = None;
        }
        let news = news(&self.vm, &vm, &mut self.device_said);
        if !news.is_empty() {
            self.say(news.join(" "), cx);
        }
        self.adding &= !vm.taking;
        let running = |vm: &MixerVm| vm.strips.iter().find_map(|s| s.device.as_ref().map(|d| d.text.clone()));
        if running(&vm) != running(&self.vm) {
            self.opened = Instant::now();
        }
        self.vm = vm;
        self.keep_pickers(cx);
        cx.notify();
    }

    fn keep_pickers(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.vm.strips.iter().map(|s| s.id).collect();
        self.pickers.retain(|id, _| ids.contains(id));
        for id in ids {
            let this = cx.weak_entity();
            self.pickers.entry(id).or_insert_with(|| {
                cx.new(|cx| {
                    Picker::new(
                        move |picked, _, cx| {
                            this.update(cx, |m, _| m.strip_picked(id, picked)).ok();
                        },
                        cx,
                    )
                })
            });
        }
    }

    fn strip_picked(&mut self, strip: StripId, picked: Picked) {
        match picked {
            // re-picking the strip's own device would put its input back to In 1 + 2
            Picked::Row(id) => {
                if !(self.vm.strips.iter()).any(|s| s.id == strip && s.source_id.as_deref() == Some(id.as_str())) {
                    self.send(MixerCommand::StripDevice { strip, id });
                }
            }
            Picked::Foot(_) | Picked::Closed => {}
            Picked::Chip(k) => {
                let chip = (self.vm.strips.iter().find(|s| s.id == strip)).and_then(|s| s.channels.get(k));
                if let Some(channel) = chip.map(|c| c.channel) {
                    self.send(MixerCommand::Channel { strip, channel });
                }
            }
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let levels = self.engine.levels(self.meters.len());
        let calm = cx.reduce_motion();
        look::set_calm(calm);
        for (m, p) in self.meters.iter_mut().zip(&levels.strips) {
            m.feed(*p, now, calm);
        }
        // the friends' come in dB
        let friends = self.link.levels.borrow().clone();
        self.friend_meters.retain(|k, _| friends.contains_key(k));
        for (k, db) in friends {
            self.friend_meters
                .entry(k)
                .or_default()
                .feed(10_f32.powf(db / 20.0), now, calm);
        }
        self.inputs = levels.inputs.iter().map(|p| meter::dbfs(*p)).collect();
        // by strip, so a move or a removal never hands the warning to another; an app strip has no interface
        let mut first = None;
        self.clips.retain(|_, t| now.duration_since(*t) < CLIP_HOLD);
        self.hot.retain(|_, t| now.duration_since(*t) < CLIP_HOLD);
        for (s, p) in self.vm.strips.iter().zip(&levels.inputs) {
            if s.record_dry.is_some() && runs_hot(meter::dbfs(*p), s.trim_db) {
                self.hot.insert(s.id, now);
            }
            if *p >= CLIP_RAW && s.record_dry.is_some() {
                self.clips.insert(s.id, now);
                first = first.or(Some(s.number));
            }
        }
        if let Some(n) = first
            && self.clip_said.is_none_or(|t| now - t >= CLIP_HOLD)
        {
            self.clip_said = Some(now);
            self.say(
                format!("Input {n} is clipping: turn your interface's gain knob down."),
                cx,
            );
        }
        self.auto_db = levels.auto_db;
        let sent = if self.friends.call.muted || self.friends.call.deafened {
            0.0
        } else {
            levels.call
        };
        self.master.feed(sent, now, calm);
        self.reduction = levels.protect_db;
        self.song_tick(now, calm);
        self.loss = (self.ptt.as_ref().and_then(WeakEntity::upgrade)).and_then(|s| s.read(cx).loss_hint());
        let raw = self.engine.dropouts();
        // a reopened stream counts from 0 again: what it has now is all new
        self.drops.0 += if raw >= self.drops.1 { raw - self.drops.1 } else { raw };
        self.drops.1 = raw;
        if self.opened.elapsed() < STARTING {
            self.drops.2 = self.drops.0;
        }
        // a dragged strip resting at the lane's edge keeps it scrolling
        if !cx.has_active_drag() {
            self.edge = 0.0;
        } else if self.edge != 0.0 {
            let (at, max) = (self.lane.offset(), self.lane.max_offset());
            self.lane
                .set_offset(gpui::point((at.x + px(self.edge)).clamp(-max.x, px(0.)), at.y));
        }
        let drawn = self.drawn(now);
        if self.drawn != drawn || self.edge != 0.0 {
            self.drawn = drawn;
            cx.notify();
        }
    }

    /// What the meters and warnings show now, in steps a pixel or a readout can tell apart: the window redraws only
    /// when it changes (friends leave it open while they play, and plug-ins want the CPU).
    #[allow(clippy::cast_possible_truncation)] // dB, clamped at the bottom
    fn drawn(&self, now: Instant) -> Drawn {
        let step = |db: f64, per: f64| (db.max(-60.0) * per).round() as i32;
        let mut levels = Vec::new();
        for m in (self.meters.iter())
            .chain([&self.master, &self.song.meter])
            .chain(self.friend_meters.values())
        {
            let clip = i32::from(m.clipping(now));
            levels.extend([step(m.now_db, 4.0), step(m.held_db, 4.0), step(m.max_db, 10.0), clip]);
        }
        // the gate's live level shows only in a strip's settings
        if matches!(self.open, Some(Open::Settings(_))) {
            levels.extend(self.inputs.iter().map(|d| step(*d, 4.0)));
        }
        levels.extend(self.auto_db.iter().map(|d| step(f64::from(*d), 10.0)));
        levels.push(step(f64::from(self.reduction), 4.0));
        let mut warned: Vec<_> = self.clips.keys().chain(self.hot.keys()).map(|id| id.0).collect();
        warned.sort_unstable();
        Drawn {
            levels,
            warned: (self.clips.len(), warned),
            friends: self.friend_meters.len(),
            drops: self.drops.0,
            loss: self.loss.clone(),
            backing: pf_engine::Backing {
                peak: 0.0,
                ..self.song.now
            },
        }
    }

    pub(crate) fn send(&self, c: MixerCommand) {
        let _ = self.commands.send(c); // the mixer task ends only at quit
    }

    /// Move a strip to place `to` (a drag, ← →, or its menu), and say so.
    pub(crate) fn move_strip(&mut self, id: StripId, to: usize, cx: &mut Context<Self>) {
        let Some(s) = self.vm.strips.iter().find(|s| s.id == id).filter(|_| !self.vm.taking) else {
            return;
        };
        let to = to.min(self.vm.strips.len().saturating_sub(1));
        if self.vm.strips.get(to).is_some_and(|t| t.id == id) {
            return; // dropped where it was
        }
        let text = format!("{} moved to place {} of {}.", s.name, to + 1, self.vm.strips.len());
        self.send(MixerCommand::Move { strip: id, to });
        self.say(text, cx);
    }

    /// Strip `id`'s input clipped before its trim within the hold: its Trim slot says Clipping.
    pub(crate) fn clipping(&self, id: StripId, now: Instant) -> bool {
        self.clips.get(&id).is_some_and(|t| now.duration_since(*t) < CLIP_HOLD)
    }

    /// Strip `id`'s trimmed input ran hot within the hold: its Trim slot is amber.
    pub(crate) fn hot(&self, id: StripId, now: Instant) -> bool {
        self.hot.get(&id).is_some_and(|t| now.duration_since(*t) < CLIP_HOLD)
    }

    /// A status line for a screen reader to catch once: it goes after a few seconds (unless a newer one replaced it).
    fn say(&mut self, text: String, cx: &mut Context<Self>) {
        self.voice.say(&text);
        self.moved = Some(text);
        let said = self.moved.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
            this.update(cx, |m, cx| {
                if m.moved == said {
                    m.moved = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn toggle(&mut self, open: Open, cx: &mut Context<Self>) {
        self.open = (self.open != Some(open)).then_some(open);
        self.keep_name(cx);
        self.resetting = None;
        cx.notify();
    }
}

/// Whether an input peaking at `input_db` runs hot once trimmed.
fn runs_hot(input_db: f64, trim_db: f32) -> bool {
    input_db + f64::from(trim_db) > HOT_DB
}

/// The errors and warnings `new` shows that `old` didn't. The device's problem moves with the lead strip and clears
/// for each retry, so `device` keeps the last one said until the device runs without one.
fn news(old: &MixerVm, new: &MixerVm, device: &mut Option<String>) -> Vec<String> {
    let mut out = Vec::new();
    for (was, now) in [
        (&old.engine_problem, &new.engine_problem),
        (&old.output_problem, &new.output_problem),
    ] {
        if now != was {
            out.extend(now.clone());
        }
    }
    let lead = new.strips.iter().find_map(|s| Some((s.number, s.device.as_ref()?)));
    if let Some((n, d)) = lead {
        match &d.problem {
            Some(p) if device.as_ref() != Some(p) => {
                out.push(format!("Input {n}: {p}"));
                *device = Some(p.clone());
            }
            None if d.text.starts_with("Running") => *device = None,
            _ => {}
        }
    }
    for s in &new.strips {
        let was = old.strips.iter().find(|o| o.id == s.id);
        if let Some(note) = &s.note
            && was.and_then(|o| o.note.as_ref()) != Some(note)
        {
            out.push(format!("Input {}: {note}", s.number));
        }
        // a plug-in that crashed or couldn't load
        for (k, p) in s
            .slots
            .iter()
            .enumerate()
            .filter_map(|(k, x)| Some((k, x.problem.as_ref()?)))
        {
            if was.and_then(|o| o.slots.get(k)?.problem.as_ref()) != Some(p) {
                out.push(format!("Input {} slot {}: {p}", s.number, k + 1));
            }
        }
    }
    out
}

/// A click handler that sends `c`.
pub(crate) fn sends(
    this: &WeakEntity<MixerWindow>,
    c: MixerCommand,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |_, _, cx| {
        this.update(cx, |m, _| m.send(c.clone())).ok();
    }
}

pub(crate) use pick::{by_maker, output as output_content, output_picker, plugins as plugin_content};
pub(crate) use slots::slot_menu;

/// Where a picker sends its pick: the mixer's window or the shell.
pub(crate) type SendTo = Rc<dyn Fn(MixerCommand, &mut App)>;

/// `e` with its click, or shown off while a take runs (core refuses then too).
pub(crate) fn take_locked<E>(e: E, taking: bool, click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> E
where
    E: StatefulInteractiveElement + Styled,
{
    if taking {
        e.opacity(0.4).aria_disabled(true)
    } else {
        e.on_click(click)
    }
}

/// `#rrggbb` as a colour; anything else is the console's gray.
pub(crate) fn hex(c: &str) -> u32 {
    c.strip_prefix('#')
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .unwrap_or(pal().row)
}

impl Render for MixerWindow {
    #[allow(clippy::too_many_lines)] // the window's element tree
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(said) = self.voice.take_unsaid() {
            crate::platform::announce(window, &said);
        }
        follow_zoom(window, cx);
        let settings = match self.open {
            Some(Open::Settings(id)) => Some(id.0),
            _ => None,
        };
        self.shut.set(settings, cx);
        self.born.see(self.vm.strips.iter().map(|s| s.id.0), cx);
        if (self.landing).is_some_and(|l| born::still_to_go(l.2, cx).is_none()) {
            self.landing = None;
        } else if self.landing.is_some() {
            window.request_animation_frame();
        }
        // on open, or when what had the focus is no longer drawn (a removed strip)
        if !std::mem::take(&mut self.new_field) && !self.root.contains_focused(window, cx) {
            window.focus(&self.root, cx);
        }
        self.keep_popup(window, cx);
        let shown = (self.open, self.adding, self.scenes.is_some());
        if shown != self.shown {
            let old = std::mem::replace(&mut self.shown, shown);
            if shown.2 != old.2 {
                let field = self.scenes.as_ref().map(|s| s.field.focus_handle(cx));
                self.scenes_focus.follow(shown.2, field.as_ref(), window, cx);
            }
            if shown.1 != old.1 {
                self.adding_focus.follow(shown.1, None, window, cx);
            }
            // a strip's settings: a slot's menu and list take and give back the focus themselves
            let settings = |o: Option<Open>| o.filter(|o| matches!(o, Open::Settings(_)));
            if settings(shown.0) != settings(old.0) {
                // on the popover's first control (Tab goes on inside it)
                self.focus.follow(settings(shown.0).is_some(), None, window, cx);
            }
        }
        let this = cx.weak_entity();
        let strips: Vec<_> = (0..self.vm.strips.len())
            .map(|i| self.render_strip(i, &this, window, cx))
            .collect();
        let song = self.render_song(window, cx);
        let t = this.clone();
        let add = if self.adding {
            strip::frame("add-chooser", pal().accent)
                .role(Role::Dialog)
                .aria_label("Add input")
                .w(gpui::rems(180. / 16.))
                .child(strip::head_name(div().px_2()).flex_none().child("What is it for?"))
                .children(
                    [
                        (AddGuess::Voice, "add-voice", "Add a voice input", "Voice"),
                        (
                            AddGuess::Instrument,
                            "add-instrument",
                            "Add an instrument input, Low latency",
                            "Instrument / Low latency",
                        ),
                        (
                            AddGuess::Daw,
                            "add-daw",
                            "Add your DAW's output, as music",
                            "DAW / Music",
                        ),
                    ]
                    .map(|(kind, id, label, text)| {
                        let c = menu_row(id, label.into(), text.into());
                        // the likely choice has the focus: Enter adds it
                        let c = if self.vm.add_guess == kind {
                            c.track_focus(&self.adding_focus.first)
                        } else {
                            c
                        };
                        match kind {
                            AddGuess::Voice => c.on_click(add_input(&this, false)),
                            AddGuess::Instrument => c.on_click(add_input(&this, true)),
                            AddGuess::Daw => c.on_click(cx.listener(|m, _, _, cx| {
                                m.send(MixerCommand::AddDaw);
                                m.adding = false;
                                Self::find_daw(cx);
                            })),
                        }
                    }),
                )
                .child(
                    menu_row("add-vocal", "Add a mic you sing into".into(), "Vocal".into()).on_click(cx.listener(
                        |m, _, _, cx| {
                            m.send(MixerCommand::AddVocal);
                            m.adding = false;
                            cx.notify();
                        },
                    )),
                )
                // hidden while looking or listing; after a failed look, tap again to retry
                .when(self.vm.can_add_app && !matches!(self.apps, Some(Ok(_))), |d| {
                    d.child(
                        menu_row("add-app", "Add an app's sound".into(), "App".into())
                            .on_click(cx.listener(|m, _, _, cx| m.find_apps(cx))),
                    )
                })
                .children(self.render_apps(cx))
        } else {
            // zoomed far in for its width, the words would be cut off by To call: the + alone
            let narrow = f32::from(window.viewport_size().width) / strip::zoom(window) < 700.;
            div().id("add-closed").eased().child(
                icon_chip("add", "Add input".into(), "plus", if narrow { "" } else { "Add input" })
                    .track_focus(&self.add_focus)
                    .aria_disabled(!self.vm.can_add || self.vm.taking)
                    .when(self.vm.taking, |d| d.opacity(0.4))
                    .on_click(move |_, _, cx| {
                        t.update(cx, |m, cx| {
                            m.adding = m.vm.can_add && !m.vm.taking;
                            m.apps = None;
                            cx.notify();
                        })
                        .ok();
                    }),
            )
        };
        let mixer = div()
            .id("mixer")
            .role(Role::Group)
            .aria_label("Mixer")
            .track_focus(&self.root)
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .bg(rgb(pal().bg))
            .text_color(rgb(pal().text))
            .line_height(gpui::relative(crate::widgets::tokens::LH))
            .text_size(gpui::rems(12. / 16.))
            .on_key_down(cx.listener(|m, e: &gpui::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && cx.stop_active_drag(window) {
                    return; // the strip goes back where it was
                }
                if e.keystroke.key == "escape"
                    && (m.open.is_some() || m.adding || m.scenes.is_some() || m.question.is_some())
                {
                    // the topmost one only: the question, a strip's popover, Add input's chooser, the Scenes panel
                    if m.question.take().is_none() && m.open.take().is_none() {
                        if std::mem::take(&mut m.adding) {
                            m.apps = None;
                        } else {
                            m.scenes = None;
                        }
                    }
                    m.keep_name(cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(self.render_header(cx))
            .children(self.render_scenes(cx));
        // each view fades in when its tab is picked (today's `.console`, `.friends`)
        let view = |id: &'static str| {
            div()
                .id(id)
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_col()
                .enter(Enter::FADE, T_2)
        };
        let mixer = if self.friends_view {
            mixer.child(view("friends-view").child(self.render_friends(window, cx)))
        } else {
            let compact = strip::compact(window);
            let lane = lane(compact)
                .track_scroll(&self.lane)
                .on_drag_move(cx.listener(|m, e: &gpui::DragMoveEvent<DragStrip>, _, _| {
                    let (at, b) = (e.event.position, e.bounds);
                    m.edge = if !b.contains(&at) {
                        0.0
                    } else if at.x < b.left() + px(48.) {
                        12.0
                    } else if at.x > b.right() - px(48.) {
                        -12.0
                    } else {
                        0.0
                    };
                }))
                .overflow_x_scroll()
                .children(strips)
                .children(song)
                .child(add);
            mixer.child(view("console-view").child(console(
                self.grows(window),
                compact,
                crate::widgets::scroll_tracked("lane-bar", &self.lane, lane),
                self.render_master(
                    self.fader_height(window),
                    compact,
                    // To call's help: gone before it would be cut off (a small or zoomed window)
                    f32::from(window.viewport_size().height) / strip::zoom(window) >= 640.,
                    cx,
                ),
            )))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(pal().bg))
            // the app's shortcuts work here too: Tab and Shift+Tab move here, the rest act on the main window
            .on_action(cx.listener(|_, _: &FocusNext, w, cx| crate::widgets::a11y::tab(false, w, cx)))
            .on_action(cx.listener(|_, _: &FocusPrev, w, cx| crate::widgets::a11y::tab(true, w, cx)))
            .on_action(to_main::<ZoomIn>(false))
            .on_action(to_main::<ZoomOut>(false))
            .on_action(to_main::<ZoomReset>(false))
            .on_action(to_main::<ChannelPrev>(false))
            .on_action(to_main::<ChannelNext>(false))
            .on_action(to_main::<UnreadPrev>(false))
            .on_action(to_main::<UnreadNext>(false))
            .on_action(to_main::<OpenSwitcher>(true))
            .on_action(to_main::<OpenShortcuts>(true))
            .on_action(to_main::<OpenSettings>(true))
            // push-to-talk, as in the main window; a plain key is ignored while a name is being typed
            .capture_key_down(cx.listener(|m, e, _, cx| {
                let typing = m.name.is_some() || m.scenes.is_some();
                if let Some(s) = m.ptt.as_ref().and_then(WeakEntity::upgrade) {
                    s.update(cx, |s, _| s.ptt_down(e, typing));
                }
            }))
            .capture_key_up(cx.listener(|m, e, _, cx| {
                if let Some(s) = m.ptt.as_ref().and_then(WeakEntity::upgrade) {
                    s.update(cx, |s, cx| s.ptt_up(e, cx));
                }
            }))
            .child(crate::widgets::title_bar::title_bar("Mixer", window))
            .child(mixer)
            .relative()
            .children(self.render_question(cx))
            // the app's one notice (#1452), here too
            .children(
                (self.ptt.as_ref().and_then(WeakEntity::upgrade))
                    .and_then(|s| s.update(cx, crate::views::Shell::render_notice)),
            )
    }
}

impl MixerWindow {}

/// The engine can't run: why, and Retry (an open starts a stopped engine again).
fn engine_problem(p: String, retry: bool, this: &WeakEntity<MixerWindow>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            problem_line("engine-problem", p, look::ink(RED))
                .flex_1()
                .role(Role::Alert),
        )
        // no client at all: only the app's next launch starts one, as the line says
        .when(retry, |d| {
            d.child(
                chip("engine-retry", "Retry starting the audio engine".into(), "Retry".into())
                    .on_click(sends(this, MixerCommand::Retry)),
            )
        })
}

fn add_input(
    this: &WeakEntity<MixerWindow>,
    low_latency: bool,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let this = this.clone();
    move |_, _, cx| {
        this.update(cx, |m, cx| {
            // shortcut: the engine's default input; choosing a device input lands with device settings
            m.send(MixerCommand::AddInput {
                id: String::new(),
                label: String::new(),
                low_latency,
            });
            m.adding = false;
            cx.notify();
        })
        .ok();
    }
}

impl MixerWindow {}

/// A pinned strip's lamps, at the strips' lamp rows.
fn pinned_foot(compact: bool) -> gpui::Div {
    div()
        .h(gpui::rems(if compact { look::FOOT_C } else { look::FOOT_H } / 16.))
        .flex_none()
        .pt(gpui::rems((look::READOUT_H + if compact { 4. } else { 8. }) / 16.))
        .flex()
        .flex_col()
        .gap_1()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_numbers_read_on_every_strip_colour() {
        for (name, c) in pf_core::COLORS {
            let c = hex(c);
            let ratio = crate::palette::contrast(pf_core::people::ink_on(c), c);
            assert!(ratio >= 4.5, "{name}: {ratio}");
        }
    }

    #[test]
    fn a_strip_shows_as_many_rows_as_fit_in_order() {
        let shown = |height: f32, slots| rows::fit_rows(height, height < 600.0, slots).0;
        // mic, noise and gate, effects, pan, channels, Low latency, track, what it says
        for (height, rows) in [(300., 0), (354., 1), (394., 2), (430., 3), (468., 4), (520., 6)] {
            assert_eq!(shown(height, 1), rows, "{height}");
        }
        // no jump to everything at 600: the fader keeps its height
        assert_eq!(shown(600., 1), 4);
        assert_eq!(shown(680., 1), 7);
        assert_eq!(shown(750., 1), 7);
        for height in [342_u16, 520, 600, 640, 680, 750] {
            let h = f32::from(height);
            let left = h - rows::fit_rows(h, h < 600.0, 1).1;
            assert!(left >= 100.0, "{h}: a {left} px fader");
        }
    }

    #[test]
    fn a_trimmed_input_runs_hot_past_minus_six() {
        assert!(!runs_hot(-6.0, 0.0));
        assert!(runs_hot(-5.9, 0.0));
        assert!(runs_hot(-12.0, 6.5));
        assert!(!runs_hot(-3.0, -12.0));
    }

    #[test]
    fn a_warning_is_news_once_when_it_appears() {
        let quiet = pf_core::Mixer::load(&pf_core::testing::MemStorage::default()).vm();
        let mut bad = quiet.clone();
        bad.engine_problem = Some("No engine.".into());
        bad.strips[0].note = Some("Its app is closed".into());
        assert_eq!(
            news(&quiet, &bad, &mut None),
            ["No engine.", "Input 1: Its app is closed"]
        );
        assert_eq!(news(&bad, &bad, &mut None), [] as [String; 0]);
        assert_eq!(news(&bad, &quiet, &mut None), [] as [String; 0]);
    }
}

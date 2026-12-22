//! Mix mode (#1134, today's #474/#478/#693): every track with regions plays through its own rack, a strip the
//! mixer keeps after its own (`MixerCommand::JamRacks`), and the engine reads it as that track's stem. The
//! Console under the tracks shows a strip per track: its inserts (add, swap, bypass, its editor, remove) and its
//! volume. Your own view: the others hear the song as it is.

use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*, px, rgb,
};
use pf_core::MAX_STRIPS;
use pf_core::{JamRack, JamStripVm, MixerCommand, MixerVm, Plugin, SlotAt};
use serde_json::Value;

use super::model::{volume_db, volume_op};
use super::{JamView, bar_well, btn, color_of, pan_op, pan_text, u};
use crate::mixer::look;
use crate::mixer::meter::{Meter, SILENT_DB};
use crate::mixer::{DragSlot, Ghost};
use crate::palette::pal;
use crate::widgets::button::tool_btn;
use crate::widgets::fader::{FADER_H, fader, scale_at};
use crate::widgets::lamp::lamp;
use crate::widgets::strip::{fader_value, fader_zone, foot, frame, head_name, pan_row, peak_readout, plate};
use crate::widgets::{MenuItem, icon};

/// A rack shows one insert and the empty slot under it whole.
const RACK_MIN: f32 = 56.;
/// The least Console height with room for the strips' name plates.
const PLATE_FROM: f32 = 360.;
/// A short fader's cap stands above its row: this keeps it off the peak readout.
pub(super) const CAP_CLEAR: f32 = 6.;
/// Sets the inspector's strip ids apart from the Console's.
const INSPECTOR_IDS: usize = 1_000_000;
const LOOKING: &str = "Looking for plug-ins: they show here once found.";

/// "Rescan plug-ins" picked in the song: the shell runs it.
pub struct Rescan;

impl gpui::EventEmitter<Rescan> for JamView {}

/// Mix mode's state in the jam view.
#[derive(Default)]
pub(super) struct Mix {
    pub(super) on: bool,
    /// What the mixer was last told.
    sent: Option<(String, Vec<JamRack>)>,
    /// The racks running, stem `n` the `n`th.
    pub(super) racks: Vec<JamStripVm>,
    /// Tracks whose rack is off: every strip is taken.
    over: Vec<String>,
    /// A header's insert waiting for its track's rack to load: (track, plug-in).
    pub(super) adding: Option<(String, String)>,
    plugins: Vec<Plugin>,
    /// The slot whose plug-in picker is open.
    /// The engine's place of rack 0: right after the mixer's own strips.
    pub(super) first: usize,
    /// A meter per rack, fed at 30 Hz while Mix is on.
    meters: Vec<Meter>,
    /// The Song strip's meter, fed while the inspector shows: the engine's peak has this one reader.
    pub(super) song_meter: Meter,
    /// What the Song strip last drew of the mixer: its volume, Mute and Plays for.
    song: Option<(f32, bool, pf_core::PlaysFor)>,
    /// A rebounce under way (its region).
    pub(super) rebouncing: Option<Value>,
    /// The regions you flipped to Dry (Wet/Dry, Re-amp): heard so only while Mix is on, and only by you. The mixer
    /// keeps them with each track's rack (`MixerCommand::JamDry`), so they come back with the song.
    pub(super) dry: Vec<Value>,
    /// What the core was last told.
    pub(super) dry_sent: Vec<Value>,
    /// The regions with a dry copy on this computer, looked for once per song version (not every frame).
    pub(super) dry_here: Option<std::collections::HashSet<String>>,
}

/// A rebounce's tail past the region, for the rack's echoes (trim the region out to hear it).
const TAIL: u64 = 2 * 48_000;
/// Why Rebounce is off on a Wet region.
const NOT_DRY: &str = "Rebounce plays the dry copy: flip this region to Dry first.";
/// How long a rebounce may take.
const RENDER_MAX: Duration = Duration::from_secs(600);

/// The Console's top: the room's volume reaches +6 dB (a gain of 2).
const TOP_DB: f64 = 6.0;

/// The dry take a piece plays: its file is `dry/<take>.flac` (the core's plan for a Dry region).
fn dry_take(path: &str) -> Option<String> {
    let path = std::path::Path::new(path);
    (path.parent()?.file_name()? == "dry").then(|| path.file_stem().map(|k| k.to_string_lossy().into_owned()))?
}

/// A track's gain (linear) in dB, the floor for silence.
fn db(gain: f64) -> f32 {
    if gain <= 0.0 {
        -100.0
    } else {
        (20.0 * gain.log10()) as f32
    }
}

/// What a full mixer means for a track's inserts.
const FULL: &str = "Every strip is taken (the mixer runs 16 in all): this track's inserts are off";

/// The racks for `tracks` (id, name, gain, pan): every track with regions, in the song's order. In Jam the mixer
/// runs only those with inserts, and `adding`'s, which is about to get one.
fn racks(
    tracks: impl Iterator<Item = (Value, String, f64, f64, bool)>,
    mix: bool,
    adding: Option<&str>,
) -> Vec<JamRack> {
    tracks
        .filter(|t| t.4)
        .map(|(id, name, gain, pan, _)| {
            let track = id.to_string();
            JamRack {
                keep: mix || adding == Some(track.as_str()),
                track,
                name,
                gain_db: db(gain),
                pan: pan as f32,
            }
        })
        .collect()
}

/// The Console's height.
fn console_h(window: &Window) -> f32 {
    (f32::from(window.viewport_size().height) * 0.5).clamp(300., 470.)
}

impl JamView {
    /// Follows the mixer: its Mix mode racks become the tracks' stems.
    pub(super) fn watch_mixer(vms: Option<tokio::sync::watch::Receiver<MixerVm>>, cx: &mut Context<Self>) {
        let Some(mut vms) = vms else { return };
        cx.spawn(async move |this, cx| {
            while vms.changed().await.is_ok() {
                let v = vms.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.mix_vm(&v, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Feeds the Console's meters at 30 Hz while it shows (each rack's strip, read from the engine).
    pub(super) fn meter_loop(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                let gone = this.update(cx, |s, cx| {
                    s.end_for_everyone();
                    if s.mix.on && !s.mix.racks.is_empty() || s.inspector {
                        let (now, calm) = (Instant::now(), cx.reduce_motion());
                        // in quarter dB from the floor: a silent meter redraws nothing
                        let step = |m: &Meter| [m.now_db, m.held_db].map(|db| (db.max(-60.0) * 4.0).round() as i32);
                        let mut moved = false;
                        for (k, m) in s.mix.meters.iter_mut().enumerate() {
                            let was = step(m);
                            m.feed(s.player.peak(s.mix.first + k), now, calm);
                            moved |= step(m) != was;
                        }
                        if s.inspector {
                            let was = step(&s.mix.song_meter);
                            s.mix.song_meter.feed(s.player.song_peak(), now, calm);
                            moved |= step(&s.mix.song_meter) != was;
                        }
                        if moved {
                            cx.notify();
                        }
                    }
                });
                if gone.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn mix_vm(&mut self, v: &MixerVm, cx: &mut Context<Self>) {
        self.mix.first = v.strips.len();
        let song = Some((v.song_db, v.song_muted, v.plays_for));
        if song != self.mix.song {
            self.mix.song = song;
            cx.notify();
        }
        if v.jam != self.mix.racks || v.plugins != self.mix.plugins || v.jam_over != self.mix.over {
            self.mix.over.clone_from(&v.jam_over);
            if let Some((track, uid)) = self.mix.adding.clone() {
                let rack = v.jam.iter().find(|r| r.track == track);
                let free = rack.and_then(|r| Some((r.id, r.slots.iter().find(|s| s.name.is_none())?.index)));
                if let Some((strip, slot)) = free {
                    let at = SlotAt { strip, slot };
                    self.player.mixer(MixerCommand::Place { at, uid: Some(uid) });
                    self.mix.adding = None;
                } else if v.jam_over.contains(&track) {
                    self.status = Some(FULL.into());
                    self.mix.adding = None;
                }
            }
            self.mix.racks.clone_from(&v.jam);
            if !v.plugins.is_empty() && self.status.as_deref() == Some(LOOKING) {
                self.status = None;
            }
            self.mix.plugins.clone_from(&v.plugins);
            self.mix.meters.resize_with(v.jam.len(), Meter::default);
            let stems = (self.mix.racks.iter().enumerate())
                .map(|(n, r)| (r.track.clone(), n))
                .collect();
            self.player.stems(stems);
            // the flips kept with this song's racks (an older song's racks may still be in a late vm)
            let song = self.mix.sent.as_ref().map(|s| s.0.as_str());
            self.mix.dry = (self.mix.racks.iter())
                .filter(|r| song.is_some_and(|s| r.key == format!("jam-{s}-{}", r.track)))
                .flat_map(|r| r.dry.iter().cloned())
                .collect();
            self.dry_sync();
            cx.notify();
        }
    }

    /// Track `track`'s regions in `dry` now play Dry, the rest of its regions Wet; the mixer keeps them.
    fn set_dry(&mut self, track: &Value, dry: Vec<Value>, cx: &mut Context<Self>) {
        let Some(t) = (self.song.as_ref()).and_then(|s| s.tracks.iter().find(|t| t.id == *track)) else {
            return;
        };
        // the mixer keeps flips with a rack: a track without one can't flip (Mix gives it one with its first region)
        let key = track.to_string(); // the rack's form of the id (a number stays unquoted)
        if !self.mix.racks.iter().any(|r| r.track == key) {
            return;
        }
        let ids: Vec<Value> = t.clips.iter().map(|c| c.id.clone()).collect();
        self.mix.dry.retain(|d| !ids.contains(d));
        self.mix.dry.extend(dry.iter().cloned());
        self.player.mixer(MixerCommand::JamDry { track: key, clips: dry });
        self.dry_sync();
        cx.notify();
    }

    /// Tells the mixer the racks the open song wants now (none with no song), when they changed.
    pub(super) fn mix_sync(&mut self) {
        // the plan's own song: the view's may have moved on before its plan arrives
        let song = self.player.song().to_owned();
        let adding = self.mix.adding.as_ref().map(|a| a.0.as_str());
        let want = match self.song_id.as_ref().filter(|id| **id == song) {
            Some(_) => {
                let names = self.song.as_ref().map_or_else(Vec::new, |s| s.tracks.clone());
                let tracks = self.player.tracks().iter().map(|t| {
                    let name = names.iter().find(|n| n.id == t.id).map(|n| n.name.clone());
                    (
                        t.id.clone(),
                        name.unwrap_or_default(),
                        t.mix.gain,
                        t.mix.pan,
                        !t.pieces.is_empty(),
                    )
                });
                Some((song, racks(tracks, self.mix.on, adding)))
            }
            _ => None,
        };
        let was_on = self.mix.sent.is_some();
        if want == self.mix.sent || (want.is_none() && !was_on) {
            return;
        }
        self.mix.sent.clone_from(&want);
        let (song, tracks) = want.unwrap_or_default();
        self.player.mixer(MixerCommand::JamRacks { song, tracks });
    }

    /// Tells the core the Dry flips that play now (none while Mix is off: Jam is the song as everyone hears it).
    pub(super) fn dry_sync(&mut self) {
        let want = if self.mix.on { self.mix.dry.clone() } else { Vec::new() };
        if want != self.mix.dry_sent {
            self.mix.dry_sent.clone_from(&want);
            self.send(pf_core::jam::state::JamCmd::Dry(want));
        }
    }

    /// Whether region `c` has a dry copy on this computer (it recorded it: dry copies never leave it).
    pub(super) fn has_dry(&self, c: &super::model::Clip) -> bool {
        self.mix
            .dry_here
            .as_ref()
            .map_or_else(|| self.looks_dry(c), |h| h.contains(&c.key))
    }

    /// The regions of the song with a dry copy here, kept until the song changes.
    pub(super) fn find_dry(&mut self) {
        let found = (self.song.as_ref()).map(|s| {
            s.tracks
                .iter()
                .flat_map(|t| &t.clips)
                .filter(|c| self.looks_dry(c))
                .map(|c| c.key.clone())
                .collect()
        });
        self.mix.dry_here = found;
    }

    fn looks_dry(&self, c: &super::model::Clip) -> bool {
        let Some(dir) = self.dir.as_deref() else { return false };
        let key = |v: &Value| {
            v.get("dry")
                .and_then(|d| d.get("key"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let lanes = c.raw.get("lanes").and_then(Value::as_array);
        (key(&c.raw).into_iter())
            .chain(lanes.into_iter().flatten().filter_map(key))
            .filter_map(|k| pf_core::jam::files::dry_file(dir, &k, "flac"))
            .any(|f| f.is_file())
    }

    /// Flips region `clip` between Wet and Dry.
    fn flip(&mut self, clip: &Value, cx: &mut Context<Self>) {
        let Some(t) =
            (self.song.as_ref()).and_then(|s| s.tracks.iter().find(|t| t.clips.iter().any(|c| c.id == *clip)))
        else {
            return;
        };
        let mut dry: Vec<Value> = (t.clips.iter())
            .map(|c| c.id.clone())
            .filter(|c| self.mix.dry.contains(c) && c != clip)
            .collect();
        if !self.mix.dry.contains(clip) {
            dry.push(clip.clone());
        }
        let track = t.id.clone();
        self.set_dry(&track, dry, cx);
    }

    /// Re-amp this track: every region of it with a dry copy here plays Dry through its rack, or none does.
    fn reamp(&mut self, track: &Value, cx: &mut Context<Self>) {
        let Some(t) = self
            .song
            .as_ref()
            .and_then(|s| s.tracks.iter().find(|t| t.id == *track))
        else {
            return;
        };
        let dryable: Vec<Value> = t
            .clips
            .iter()
            .filter(|c| self.has_dry(c))
            .map(|c| c.id.clone())
            .collect();
        let dry = if self.reamped(track) { Vec::new() } else { dryable };
        self.set_dry(track, dry, cx);
    }

    /// Every region of `track` with a dry copy here plays Dry (and there is one).
    fn reamped(&self, track: &Value) -> bool {
        let Some(t) = self
            .song
            .as_ref()
            .and_then(|s| s.tracks.iter().find(|t| t.id == *track))
        else {
            return false;
        };
        let mut dryable = t.clips.iter().filter(|c| self.has_dry(c)).peekable();
        dryable.peek().is_some() && dryable.all(|c| self.mix.dry.contains(&c.id))
    }

    /// Wet | Dry on the region bar: one region with a dry copy here, while Mix is on.
    pub(super) fn wet_dry(&self, c: &super::model::Clip, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.mix.on || !self.has_dry(c) {
            return None;
        }
        let dry = self.mix.dry.contains(&c.id);
        let (a, b) = (c.id.clone(), c.id.clone());
        Some(
            bar_well()
                .child(
                    lamp(
                        "jam-wet",
                        "Wet: the take as everyone hears it".to_owned(),
                        "Wet",
                        !dry,
                        pal().accent,
                    )
                    .flex_none()
                    .h(u(22.))
                    .px(u(8.))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.mix.dry.contains(&a) {
                            s.flip(&a, cx);
                        }
                    })),
                )
                .child(
                    lamp(
                        "jam-dry",
                        "Dry: its dry copy, before the rack, through this track's rack (only you)".to_owned(),
                        "Dry",
                        dry,
                        pal().accent,
                    )
                    .flex_none()
                    .h(u(22.))
                    .px(u(8.))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.mix.dry.contains(&b) {
                            s.flip(&b, cx);
                        }
                    })),
                ),
        )
    }

    pub(super) fn set_mix(&mut self, on: bool, cx: &mut Context<Self>) {
        self.mix.on = on;
        self.player.private(on);
        self.dry_sync();
        self.mix.meters.fill_with(Meter::default); // no stale peak from the last time it showed
        self.mix_sync();
        cx.notify();
    }

    /// The inserts on track `t`'s head: a chip per insert (its menu opens, bypasses, replaces or removes it) and +.
    pub(super) fn head_inserts(&self, t: &super::model::Track, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if t.clips.is_empty() {
            return None; // a rack plays a track's regions: nothing to put one on yet
        }
        let key = t.id.to_string();
        let row = div().flex().flex_1().min_w(px(0.)).overflow_hidden().gap(px(3.));
        if self.mix.over.contains(&key) {
            return Some(
                row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(0x00ff_6b6b))
                        .child("FX off: 16 strips taken"),
                ),
            );
        }
        let rack = self.mix.racks.iter().find(|r| r.track == key);
        let used = (rack.into_iter()).flat_map(|r| r.slots.iter().map(move |s| (r.id, s)));
        let chips = used.filter_map(|(strip, s)| {
            let name = s.name.clone()?;
            let at = SlotAt { strip, slot: s.index };
            let id = SharedString::from(format!("jam-fx-{key}-{}", s.index));
            Some(
                btn(id, "", &format!("{}: open, bypass, replace or remove", s.label))
                    // the name in a box of its own: the button's own text is cut without an …
                    .child(div().min_w(px(0.)).truncate().child(name.clone()))
                    .tooltip(crate::views::people::tip(name))
                    .min_w(px(0.))
                    .overflow_hidden()
                    .py_0()
                    .text_size(px(11.))
                    .when(s.bypass, |d| d.opacity(0.45))
                    .when(s.problem.is_some(), |d| d.text_color(rgb(0x00ff_6b6b)))
                    .on_click(
                        cx.listener(move |s, e: &gpui::ClickEvent, w, cx| s.insert_menu(at, e.position(), w, cx)),
                    ),
            )
        });
        let room = rack.is_none_or(|r| r.slots.iter().any(|s| s.name.is_none()));
        let track = key.clone();
        Some(row.children(chips).children(room.then(|| {
            btn(
                SharedString::from(format!("jam-fx-add-{key}")),
                "+ FX",
                &format!("Add an insert to {}", t.name),
            )
            .flex_none()
            .py_0()
            .text_size(px(11.))
            .text_color(rgb(pal().muted))
            .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                let items = s.plugin_items(&track, None, cx);
                s.open_menu("Add an insert", e.position(), items, w, cx);
            }))
        })))
    }

    /// An insert chip's menu.
    fn insert_menu(&mut self, at: SlotAt, p: gpui::Point<gpui::Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let act = |label: &'static str, cmd: MixerCommand| {
            let me = me.clone();
            MenuItem::new(label, move |_, cx| {
                let cmd = cmd.clone();
                me.update(cx, |s, _| s.player.mixer(cmd)).ok();
            })
        };
        let on = self.slot_bypassed(at);
        let slots = (self.mix.racks.iter().find(|r| r.id == at.strip)).map_or(0, |r| r.slots.len());
        let to = |slot| MixerCommand::MoveInsert {
            from: at,
            to: SlotAt { slot, ..at },
            copy: false,
        };
        let mut items = vec![
            act("Open the plug-in", MixerCommand::OpenEditor(at)),
            act("Bypass", MixerCommand::Bypass { at, on: !on }).checked(on),
            MenuItem::sub("Replace with", self.plugin_items("", Some(at), cx)),
            act("Remove", MixerCommand::Place { at, uid: None }).danger(),
        ];
        if at.slot > 0 {
            items.push(act("Move up", to(at.slot - 1)));
        }
        if at.slot + 1 < slots {
            items.push(act("Move down", to(at.slot + 1)));
        }
        self.open_menu("Insert", p, items, w, cx);
    }

    /// Input strip `key`'s rack as menu rows.
    pub(super) fn rack_items(&self, key: &str, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let Some((_, v)) = self.player.strip_vm(key) else {
            return Vec::new();
        };
        let me = cx.weak_entity();
        let act = |label: &'static str, cmd: MixerCommand| {
            let me = me.clone();
            MenuItem::new(label, move |_, cx| {
                let cmd = cmd.clone();
                me.update(cx, |s, _| s.player.mixer(cmd)).ok();
            })
        };
        (v.slots.iter().take(v.slots_shown)) // the filled ones and one to add into, as the mixer draws them
            .map(|s| {
                let at = SlotAt {
                    strip: v.id,
                    slot: s.index,
                };
                match &s.name {
                    Some(name) => MenuItem::sub(
                        name.clone(),
                        vec![
                            act("Open the plug-in", MixerCommand::OpenEditor(at)),
                            act("Bypass", MixerCommand::Bypass { at, on: !s.bypass }).checked(s.bypass),
                            MenuItem::sub("Replace with", self.plugin_items("", Some(at), cx)),
                            act("Remove", MixerCommand::Place { at, uid: None }).danger(),
                        ],
                    ),
                    None => MenuItem::sub("Add a plug-in", self.plugin_items("", Some(at), cx)),
                }
            })
            .collect()
    }

    /// The mixer's Rescan from here (the shell has the engine).
    fn rescan(&mut self, cx: &mut Context<Self>) {
        self.status = Some(LOOKING.into());
        cx.emit(Rescan);
        cx.notify();
    }

    /// The installed plug-ins as menu rows: into slot `at`, else onto `track`'s first free one.
    fn plugin_items(&self, track: &str, at: Option<SlotAt>, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let me = cx.weak_entity();
        let mut items: Vec<MenuItem> = (self.mix.plugins.iter())
            .map(|p| {
                let (me, uid, track) = (me.clone(), p.uid.clone(), track.to_owned());
                MenuItem::new(p.name.clone(), move |_, cx| {
                    me.update(cx, |s, cx| s.put_insert(&track, at, uid.clone(), cx)).ok();
                })
            })
            .collect();
        if items.is_empty() {
            items.push(MenuItem::new("No plug-ins found", |_, _| {}));
        }
        items.push(MenuItem::new("Rescan plug-ins", move |_, cx| {
            me.update(cx, Self::rescan).ok();
        }));
        items
    }

    fn put_insert(&mut self, track: &str, at: Option<SlotAt>, uid: String, cx: &mut Context<Self>) {
        let rack = self.mix.racks.iter().find(|r| r.track == track);
        let at = at.or_else(|| {
            let r = rack?;
            let slot = r.slots.iter().find(|s| s.name.is_none())?.index;
            Some(SlotAt { strip: r.id, slot })
        });
        if let Some(at) = at {
            self.player.mixer(MixerCommand::Place { at, uid: Some(uid) });
        } else if self.rec.busy() {
            // loading a rack changes the engine's strips
            self.status = Some("A take is under way: add the insert once it's done.".into());
        } else if self.player.strips().len() + self.mix.racks.len() + self.mix.over.len() >= MAX_STRIPS {
            // taking one anyway would switch the last track's inserts off
            self.status = Some(format!(
                "All {MAX_STRIPS} strips are taken: remove an input, or another track's inserts, first."
            ));
        } else {
            if !(self.player.tracks().iter()).any(|t| t.id.to_string().as_str() == track && !t.pieces.is_empty()) {
                self.status = Some("The insert goes on once the track's takes have loaded.".into());
            }
            self.mix.adding = Some((track.to_owned(), uid));
            self.mix_sync();
        }
        cx.notify();
    }

    /// The Jam | Mix segment in the control bar.
    pub(super) fn render_mix_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.mix.on;
        bar_well()
            .child(
                tool_btn(
                    "jam-mode-jam",
                    "tracks",
                    "Jam: the song, with your own inserts",
                    !on,
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, _, cx| s.set_mix(false, cx))),
            )
            .child(
                tool_btn(
                    "jam-mode-mix",
                    "sliders-vertical",
                    "Mix: every track through its own rack (only you)",
                    on,
                    pal().accent,
                )
                .on_click(cx.listener(|s, _, _, cx| s.set_mix(true, cx))),
            )
    }

    /// The Console: a strip per track with a rack, under the tracks while Mix is on.
    pub(super) fn render_console(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.mix.on {
            return None;
        }
        // tall enough for a rack and a fader, and never so tall the tracks above are gone (a 720 high window)
        let tall = console_h(window);
        let mut row = div()
            .id("jam-console")
            .flex()
            .gap(px(6.))
            .p_2()
            .h(px(tall))
            .flex_none()
            .overflow_x_scroll()
            .bg(rgb(look::mix(pal().panel, 0x00_0000, 0.12)))
            .border_t_1()
            .border_color(rgb(look::line()));
        if self.mix.racks.is_empty() {
            let text = if self.mix.sent.as_ref().is_some_and(|(_, t)| !t.is_empty()) {
                "Every strip is taken: the mixer runs 16 in all"
            } else {
                "A track gets its rack here once it has a region"
            };
            row = row.child(div().text_color(rgb(pal().muted)).child(text));
        }
        for r in &self.mix.racks {
            let id: Value = serde_json::from_str(&r.track).unwrap_or_default();
            let found = (self.song.as_ref()).and_then(|s| s.tracks.iter().position(|t| t.id == id));
            if let Some(i) = found {
                row = row.child(self.console_strip(i, false, window, cx));
            }
        }
        Some(crate::widgets::scroll("jam-console-bar", row))
    }

    /// Track `i`'s strip, made of the mixer's parts: its name, inserts, pan, peak, fader and meter, M, S and R. In the
    /// Console and in the inspector. A track with no rack (no region, or no insert outside Mix) has no meter.
    #[allow(clippy::too_many_lines)] // one strip, top to bottom
    pub(super) fn console_strip(
        &self,
        i: usize,
        insp: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(track) = self.song.as_ref().and_then(|s| s.tracks.get(i)).cloned() else {
            return div().into_any_element();
        };
        let (key, name, color) = (track.id.to_string(), track.name.clone(), color_of(&track, i));
        let found = (self.mix.racks.iter().enumerate()).find(|(_, r)| r.track == key);
        // by track, not rack place: a drag stays on it when a friend deletes one above
        #[allow(clippy::cast_possible_truncation)] // ids count from 1
        let n = track.id.as_u64().map_or(i, |id| id as usize);
        // the inspector's strip and the Console's are drawn at once: a fader's drag and bounds go by this id
        let n = if insp { n + INSPECTOR_IDS } else { n };
        let mut rack = look::well()
            .p(px(2.))
            .id(("jam-rack", n))
            .role(gpui::Role::Group)
            .accessibility_id(crate::widgets::SCROLLS)
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(RACK_MIN))
            .overflow_y_scroll()
            .gap(px(2.));
        if self.mix.over.contains(&key) {
            rack = rack.child(
                div()
                    .text_size(u(11.))
                    .text_color(rgb(pal().error))
                    .child("FX off: 16 strips taken"),
            );
        } else if let Some((_, r)) = found {
            for slot in r.slots.iter().take(r.slots_shown) {
                rack = rack.child(Self::console_slot(n, r, slot.index, cx));
            }
        } else if track.clips.is_empty() {
            rack = rack.child(
                div()
                    .text_size(u(11.))
                    .text_color(rgb(pal().muted))
                    .child("Inserts once the track has a region"),
            );
        } else {
            let (key, label) = (key.clone(), format!("Add an insert to {name}"));
            rack = rack.child(
                btn(("jam-ins-first", n), "+ FX", &label)
                    .flex_none()
                    .justify_center()
                    .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                        let items = s.plugin_items(&key, None, cx);
                        s.open_menu("Add an insert", e.position(), items, w, cx);
                    })),
            );
        }
        let id = track.id.clone();
        let mut col = frame(("jam-strip", n), color)
            .w(px(124.))
            .h_full()
            .child(div().flex().child(head_name(div()).child(name.clone())))
            // Re-amp and the rack share the room over the pan, so the inspector's two faders line up
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap_1()
                    .when(insp, |d| d.min_h(px(super::inspector::TOP_MIN)))
                    .children(self.reamp_lamp(n, &id, cx))
                    .child(rack),
            );
        let vol = volume_db(&track).max(-60.0);
        let text = crate::views::ears::db_text(vol as f32);
        let rack_at = found.map(|f| f.0);
        // no rack (no insert, outside Mix), nothing to read: no meter rather than a dead one
        let meter = (rack_at.and_then(|k| self.mix.meters.get(k).cloned())).unwrap_or_default();
        let arm = self.track_arm(&track, i, px(look::LAMP_H).into(), cx).map(|a| a.r);
        let (mute, solo) = self.track_lamps(&track, ("jam-mix-mute", "jam-mix-solo"), ("Mute", "Solo"), i, cx);
        let pan = {
            let (me, t) = (cx.weak_entity(), track.clone());
            crate::mixer::knob::knob(
                ("jam-mix-pan", n),
                &format!("{name} pan for everyone (centre is 0)"),
                t.pan,
                move |v, _, cx| {
                    me.update(cx, |s, _| {
                        if !s.read_only() {
                            s.send(pf_core::jam::state::JamCmd::Op(pan_op(&t, v)));
                        }
                    })
                    .ok();
                },
                false,
                window,
                cx,
            )
        };
        let level = {
            let (me, t) = (cx.weak_entity(), track.clone());
            fader(
                ("jam-fader", n),
                &format!("{name} volume for everyone"),
                vol,
                TOP_DB,
                &text,
                None,
                color,
                move |v, _, cx| {
                    me.update(cx, |s, _| {
                        if !s.read_only() {
                            s.send(pf_core::jam::state::JamCmd::Op(volume_op(&t, v)));
                        }
                    })
                    .ok();
                },
                window,
                cx,
            )
        };
        let level = level.debug_selector(move || if insp { "jam-level-insp" } else { "jam-level" }.into());
        let bar = look::meter(
            ("jam-meter", n),
            format!("{name} level"),
            meter.now_db,
            meter.held_db,
            meter.clipping(Instant::now()),
            TOP_DB,
            look::METER_W,
            FADER_H,
        )
        .debug_selector(|| "jam-strip-meter".into());
        let peak = peak_readout(("jam-peak", n), &name, &meter).on_click(cx.listener(move |s, _, _, cx| {
            if let Some(m) = rack_at.and_then(|k| s.mix.meters.get_mut(k)) {
                m.max_db = SILENT_DB;
            }
            cx.notify();
        }));
        col = col
            .child(
                pan_row().justify_center().child(pan).child(
                    div()
                        .w(px(40.))
                        .text_size(u(11.))
                        .text_color(rgb(pal().muted))
                        .child(pan_text(track.pan)),
                ),
            )
            // its place stays, so the strips' rows line up
            .child(match rack_at {
                Some(_) => peak.into_any_element(),
                None => div().h(px(look::READOUT_H)).flex_none().into_any_element(),
            })
            .child(
                fader_zone(look::FADER_YIELDS, FADER_H)
                    .mt(px(CAP_CLEAR))
                    .child(level)
                    // the Console's fader gets what its strip's other rows leave of it
                    .child(scale_at(TOP_DB, if insp { FADER_H } else { console_h(window) - 264. }))
                    .children(rack_at.map(|_| bar)),
            )
            .child(
                foot(true)
                    .h_auto()
                    .child(div().flex().child(fader_value(text)))
                    .child(div().flex().gap_1().child(mute).child(solo).children(arm))
                    .children((insp || console_h(window) >= PLATE_FROM).then(|| plate(name.clone(), color))),
            );
        col.into_any_element()
    }

    /// One insert slot of a Mix strip: a filled one has its bypass lamp, its name (click: the editor; drag to move)
    /// and its menu; an empty one adds.
    fn console_slot(n: usize, r: &JamStripVm, index: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(slot) = r.slots.iter().find(|s| s.index == index) else {
            return div().into_any_element();
        };
        let at = SlotAt {
            strip: r.id,
            slot: index,
        };
        let id = n * 100 + index;
        // the mixer's drag (Alt copies), on the same `MoveInsert`
        let line = div()
            .id(("jam-ins-row", id))
            .flex()
            .flex_none()
            .h(u(22.))
            .gap(px(2.))
            .items_center()
            .drag_over::<DragSlot>(|st, _, _, _| st.bg(look::tint(pal().accent, 0.25)))
            .on_drop(cx.listener(move |s, d: &DragSlot, w, _| {
                s.player.mixer(MixerCommand::MoveInsert {
                    from: d.0,
                    to: at,
                    copy: w.modifiers().alt,
                });
            }));
        let Some(name) = &slot.name else {
            return line
                .child(
                    btn(("jam-ins-add", id), "", &slot.label)
                        .flex_1()
                        .justify_center()
                        .bg(gpui::transparent_black())
                        .border_1()
                        .border_color(look::tint(pal().muted, 0.35))
                        .child(icon("plus", 12., rgb(pal().muted)))
                        .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                            let items = s.plugin_items("", Some(at), cx);
                            s.open_menu("Add an insert", e.position(), items, w, cx);
                        })),
                )
                .into_any_element();
        };
        line.child(
            lamp(("jam-ins", id), slot.label.clone(), "", !slot.bypass, look::LED_GREEN)
                .flex_none()
                .w(px(12.))
                .h(px(12.))
                .on_click(cx.listener(move |s, _, _, _| {
                    let on = s.slot_bypassed(at);
                    s.player.mixer(MixerCommand::Bypass { at, on: !on });
                })),
        )
        .child(
            btn(("jam-ins-open", id), "", &slot.label)
                .child(div().min_w(px(0.)).truncate().child(name.clone()))
                .tooltip(crate::views::people::tip(name.clone()))
                .flex_1()
                .min_w(px(0.))
                .px_1()
                .overflow_hidden()
                .when(slot.problem.is_some(), |d| {
                    d.text_color(rgb(look::ink(crate::palette::RED)))
                })
                .on_drag(DragSlot(at, SharedString::from(name.clone())), |d, _, _, cx| {
                    cx.new(|_| Ghost(d.1.clone(), pal().accent))
                })
                .on_click(cx.listener(move |s, _, _, _| s.player.mixer(MixerCommand::OpenEditor(at)))),
        )
        .child(
            btn(
                ("jam-ins-menu", id),
                "",
                &format!("{}: move, swap or remove", slot.label),
            )
            .flex_none()
            .px(px(2.))
            .child(icon("chevron-down", 12., rgb(pal().muted)))
            .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| s.insert_menu(at, e.position(), w, cx))),
        )
        .into_any_element()
    }

    /// Rebounce (today's #514): the region through its track's rack, offline, into a new take of its folder. It
    /// plays one take's file as is; its gain and fades stay the region's, after the rack.
    pub(super) fn rebounce(&mut self, track: &Value, clip: &Value, cx: &mut Context<Self>) {
        if self.mix.rebouncing.is_some() {
            self.status = Some("A rebounce is under way: one at a time.".into());
            return cx.notify();
        }
        let (Some(dir), Some(song)) = (self.dir.clone(), self.song.as_ref()) else {
            return;
        };
        let Some(c) = (song.tracks.iter())
            .find(|t| t.id == *track)
            .and_then(|t| t.clips.iter().find(|c| c.id == *clip))
        else {
            return;
        };
        let (start, end) = (c.start, c.end());
        let key = track.to_string();
        let Some(k) = self.mix.racks.iter().position(|r| r.track == key) else {
            self.status = Some("That track has no rack yet: Mix gives it one once it has a region.".into());
            return cx.notify();
        };
        let plan = self.player.tracks().iter().find(|t| t.id == *track);
        let pieces: Vec<_> = plan
            .into_iter()
            .flat_map(|t| &t.pieces)
            .filter(|p| p.start >= start && p.start < end)
            .collect();
        let [p] = pieces[..] else {
            self.status = Some("A rebounce plays one take as is: pick a region with a single take, not a comp.".into());
            return cx.notify();
        };
        // only a Dry region rebounces (today's), and the new take names the dry take it played
        if !self.mix.dry.contains(clip) {
            self.status = Some(NOT_DRY.into());
            return cx.notify();
        }
        let Some(dry) = dry_take(&p.path) else {
            self.status = Some("Its dry copy isn't playing yet: try again in a moment.".into());
            return cx.notify();
        };
        let folder = dir.join("bounces");
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let out = folder.join(format!("rb-{k}-{stamp}.wav"));
        if let Err(e) = std::fs::create_dir_all(&folder) {
            self.status = Some(format!("Couldn't rebounce: {e}"));
            return cx.notify();
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // samples, whole and positive
        self.player.render(pf_engine::JamRender {
            strip: self.mix.first + k,
            source: p.path.clone().into(),
            from: p.at.max(0.0) as u64,
            length: p.len.max(1.0) as u64,
            tail: TAIL,
            out: out.clone(),
        });
        let (track, into, start, length) = (track.clone(), clip.clone(), p.start, p.len);
        let dry = Some(dry);
        let song = self.player.song().to_owned();
        self.mix.rebouncing = Some(into.clone());
        self.status = Some("Rebouncing…".into());
        cx.notify();
        let err = {
            let mut e = out.clone().into_os_string();
            e.push(".err");
            std::path::PathBuf::from(e)
        };
        cx.spawn(async move |this, cx| {
            let until = Instant::now() + RENDER_MAX;
            let said = loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if out.exists() {
                    break None;
                }
                if let Ok(why) = std::fs::read_to_string(&err) {
                    let _ = std::fs::remove_file(&err);
                    break Some(format!("Couldn't rebounce: {why}"));
                }
                if Instant::now() > until {
                    break Some("Couldn't rebounce: the render took too long.".into());
                }
            };
            let _ = this.update(cx, |s, cx| {
                s.mix.rebouncing = None;
                if said.is_none() {
                    s.send(pf_core::jam::state::JamCmd::Rebounce {
                        song,
                        path: out,
                        track,
                        into,
                        start,
                        length,
                        dry,
                    });
                }
                s.status = said;
                cx.notify();
            });
        })
        .detach();
    }

    /// Rebounce on the region bar: one audio region with a dry copy here, while Mix is on; off on a Wet one.
    pub(super) fn rebounce_button(
        &self,
        t: &super::model::Track,
        c: &super::model::Clip,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        if !self.mix.on || c.midi || !self.has_dry(c) {
            return None;
        }
        let dry = self.mix.dry.contains(&c.id);
        let (t, c) = (t.id.clone(), c.id.clone());
        let tip = if dry {
            "Rebounce: its dry copy through its track's rack, into a new take of its folder"
        } else {
            NOT_DRY
        };
        Some(
            tool_btn(
                "jam-rebounce",
                "refresh-cw",
                tip,
                self.mix.rebouncing.as_ref() == Some(&c),
                pal().accent,
            )
            .when(!dry, |d| d.opacity(0.45))
            .on_click(cx.listener(move |s, _, _, cx| s.rebounce(&t, &c, cx))),
        )
    }

    /// Re-amp on a Console strip, when the track has a region with a dry copy here.
    fn reamp_lamp(&self, n: usize, track: &Value, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = self.song.as_ref()?.tracks.iter().find(|t| t.id == *track)?;
        if !t.clips.iter().any(|c| self.has_dry(c)) {
            return None;
        }
        let track = track.clone();
        Some(
            lamp(
                ("jam-reamp", n),
                "Re-amp this track: its takes play their dry copies through this rack (only you)".to_owned(),
                "Re-amp",
                self.reamped(&track),
                pal().accent,
            )
            .flex_none()
            .h(u(22.))
            .on_click(cx.listener(move |s, _, _, cx| s.reamp(&track, cx))),
        )
    }

    fn slot_bypassed(&self, at: SlotAt) -> bool {
        (self.mix.racks.iter())
            .find(|r| r.id == at.strip)
            .and_then(|r| r.slots.get(at.slot))
            .is_some_and(|s| s.bypass)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{db, dry_take, racks};

    #[test]
    fn only_a_dry_copy_names_a_dry_take() {
        assert_eq!(dry_take("/j/dry/t-1.flac").as_deref(), Some("t-1"));
        assert_eq!(dry_take("/j/cache/t-1.flac"), None);
        assert_eq!(dry_take("t-1.flac"), None);
    }

    #[test]
    fn every_track_with_regions_gets_a_rack_at_its_gain_and_pan() {
        let got = racks(
            [
                (json!(1), "Bass".to_owned(), 0.5, -0.25, true),
                (json!(2), "Empty".to_owned(), 1.0, 0.0, false),
            ]
            .into_iter(),
            false,
            None,
        );
        assert!(!got[0].keep, "Jam: the mixer runs it only if it has inserts");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].track, "1");
        assert!((got[0].gain_db + 6.02).abs() < 0.01);
        assert_eq!(got[0].pan, -0.25);
        assert_eq!(db(0.0), -100.0);
    }
}

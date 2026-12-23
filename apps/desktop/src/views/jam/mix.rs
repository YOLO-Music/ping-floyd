//! Mix mode (#1134, today's #474/#478/#693): every track with regions plays through its own rack, a strip the
//! mixer keeps after its own (`MixerCommand::JamRacks`), and the engine reads it as that track's stem. The
//! Console under the tracks shows a strip per track: its inserts (add, swap, bypass, its editor, remove) and its
//! volume. Your own view: the others hear the song as it is.

mod console;
mod rebounce;
mod upload;

#[cfg(test)]
use rebounce::dry_take;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use gpui::{Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*, px, rgb};
use pf_core::MAX_STRIPS;
use pf_core::{JamRack, JamRoute, JamStripVm, MixerCommand, MixerVm, Plugin, SlotAt};
use serde_json::Value;

use super::groups::TrackGroup;
use super::{JamView, bar_well, btn, u};
use crate::mixer::meter::Meter;
use crate::palette::pal;
use crate::widgets::MenuItem;
use crate::widgets::lamp::lamp;
use crate::widgets::picker::{Picked, Picker};

/// A rack shows one insert and the empty slot under it whole.
const RACK_MIN: f32 = 56.;
/// The least Console height with room for the strips' name plates.
const PLATE_FROM: f32 = 360.;
/// A short fader's cap stands above its row: this keeps it off the peak readout.
pub(super) const CAP_CLEAR: f32 = 6.;
/// Sets the inspector's strip ids apart from the Console's.
const INSPECTOR_IDS: usize = 1_000_000;
const LOOKING: &str = "Looking for plug-ins: they show here once found.";

/// "Rescan plug-ins" picked in the song: the shell runs it (`false`: only if none ran yet).
pub struct Rescan(pub bool);

impl gpui::EventEmitter<Rescan> for JamView {}

/// Mix mode's state in the jam view.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools)] // separate facts
pub(super) struct Mix {
    pub(super) on: bool,
    /// What the mixer was last told.
    sent: Option<(String, Vec<JamRack>)>,
    /// The racks running, stem `n` the `n`th.
    pub(super) racks: Vec<JamStripVm>,
    /// Tracks whose rack is off: every strip is taken.
    pub(super) over: Vec<String>,
    /// A header's insert waiting for its track's rack to load: (track, plug-in).
    pub(super) adding: Option<(String, String)>,
    pub(super) plugins: Vec<Plugin>,
    /// The first look for plug-ins is done; it was asked for from here.
    pub(super) scanned: bool,
    pub(super) scan_asked: bool,
    /// The open list is + Track's.
    pub(super) new_track: bool,
    /// What was said of instruments that don't play here, once each.
    pub(super) told: std::collections::HashSet<String>,
    /// A track just added with an instrument, whose window opens: the tracks there were, and until when.
    pub(super) window: Option<(Vec<Value>, Instant)>,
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
    /// The regions with a dry copy here or uploaded (#476), looked for once per song version (not every frame).
    pub(super) dry_here: Option<std::collections::HashSet<String>>,
}

/// A rebounce's tail past the region, for the rack's echoes (trim the region out to hear it).
const TAIL: u64 = 2 * 48_000;
/// Why Rebounce is off on a Wet region.
const NOT_DRY: &str = "Rebounce plays the dry copy: flip this region to Dry first.";
/// How long a rebounce may take.
const RENDER_MAX: Duration = Duration::from_secs(600);

/// Runs `render`, telling it to give up after [`RENDER_MAX`]: a hung plug-in never answers.
pub(super) fn in_time<T>(render: impl FnOnce(&AtomicBool) -> T) -> T {
    let (cancel, (over, ended)) = (AtomicBool::new(false), std::sync::mpsc::channel::<()>());
    std::thread::scope(|s| {
        s.spawn(|| {
            let ended = ended; // moved here: a receiver isn't shared
            if ended.recv_timeout(RENDER_MAX) == Err(RecvTimeoutError::Timeout) {
                cancel.store(true, Relaxed);
            }
        });
        let got = render(&cancel);
        drop(over);
        got
    })
}

/// The Console's top: the room's volume reaches +6 dB (a gain of 2).
const TOP_DB: f64 = 6.0;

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

/// A track group's rack among the jam racks (no track's id reads like it).
pub(super) fn rack_key(group: &Value) -> String {
    format!("group{group}")
}

/// The racks for `tracks` (id, name, gain, pan, has regions, its instrument's uid): every track with regions or an
/// instrument that is here, in the song's order, and every group with such a track (or `adding`'s). In Jam the mixer runs only those with inserts, and `adding`'s,
/// which is about to get one; a group's only ever those.
fn racks(
    tracks: impl Iterator<Item = (Value, String, f64, f64, bool, Option<String>)>,
    groups: &[TrackGroup],
    mix: bool,
    adding: Option<&str>,
) -> Vec<JamRack> {
    let group_of = |id: &Value| groups.iter().find(|g| g.tracks.contains(id));
    let mut buses: Vec<Value> = Vec::new();
    let mut out: Vec<JamRack> = tracks
        .filter(|t| t.4 || t.5.is_some())
        .map(|(id, name, gain, pan, _, instrument)| {
            let track = id.to_string();
            let route = group_of(&id).map_or(JamRoute::Own, |g| {
                buses.push(g.id.clone());
                JamRoute::Into(rack_key(&g.id))
            });
            JamRack {
                keep: mix || adding == Some(track.as_str()),
                track,
                name,
                gain_db: db(gain),
                pan: pan as f32,
                route,
                instrument,
                unplaced: false,
            }
        })
        .collect();
    let bus = |g: &&TrackGroup| buses.contains(&g.id) || adding == Some(rack_key(&g.id).as_str());
    out.extend(groups.iter().filter(bus).map(|g| JamRack {
        keep: adding == Some(rack_key(&g.id).as_str()),
        track: rack_key(&g.id),
        name: g.name.clone(),
        gain_db: 0.0,
        pan: 0.0,
        route: JamRoute::Bus,
        instrument: None,
        unplaced: false,
    }));
    out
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

    pub(super) fn mix_vm(&mut self, v: &MixerVm, cx: &mut Context<Self>) {
        self.mix.first = v.strips.len();
        self.player.call_changed();
        let song = Some((v.song_db, v.song_muted, v.plays_for));
        if song != self.mix.song {
            self.mix.song = song;
            cx.notify();
        }
        if v.scanned != self.mix.scanned
            || v.jam != self.mix.racks
            || v.plugins != self.mix.plugins
            || v.jam_over != self.mix.over
        {
            // never silently: say which rack has no strip
            if let Some(key) = v.jam_over.iter().find(|k| !self.mix.over.contains(k)) {
                let name = self.song.as_ref().and_then(|s| {
                    let group = s.groups.iter().find(|g| rack_key(&g.id) == *key).map(|g| &g.name);
                    let id: Option<Value> = serde_json::from_str(key).ok();
                    group.or_else(|| s.tracks.iter().find(|t| Some(&t.id) == id.as_ref()).map(|t| &t.name))
                });
                let name = name.map_or("a track", String::as_str);
                self.status = Some(format!(
                    "No free strip for the rack of {name} ({MAX_STRIPS} in use): it plays without it."
                ));
            }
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
            self.mix.scanned = v.scanned;
            if let Some(p) = &self.plugin_pick {
                let content = if self.mix.new_track {
                    self.track_list()
                } else {
                    self.plugin_list()
                };
                p.update(cx, |p, _| p.set(content));
            }
            self.mix.meters.resize_with(v.jam.len(), Meter::default);
            let stems = (self.mix.racks.iter().enumerate())
                .map(|(n, r)| (r.track.clone(), n, r.id.0))
                .collect();
            self.player.stems(stems);
            // the flips kept with this song's racks (an older song's racks may still be in a late vm)
            let song = self.mix.sent.as_ref().map(|s| s.0.as_str());
            self.mix.dry = (self.mix.racks.iter())
                .filter(|r| song.is_some_and(|s| r.key == format!("jam-{s}-{}", r.track)))
                .flat_map(|r| r.dry.iter().cloned())
                .collect();
            self.dry_sync();
            self.mix_sync(); // an instrument found just now
            self.follow_instruments(cx);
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
                        self.player.sounds(t),
                        self.instrument_uid(&t.id),
                    )
                });
                let groups = self.song.as_ref().map_or_else(Vec::new, |s| s.groups.clone());
                let mut racks = racks(tracks, &groups, self.mix.on, adding);
                for r in &mut racks {
                    let id = serde_json::from_str(&r.track).unwrap_or_default();
                    r.unplaced = r.instrument.is_none() && self.sound(&id).is_some();
                }
                Some((song, racks))
            }
            _ => None,
        };
        let grouped = (want.iter().flat_map(|(_, racks)| racks))
            .filter_map(|r| match &r.route {
                JamRoute::Into(g) => Some((r.track.clone(), g.clone())),
                _ => None,
            })
            .collect();
        self.player.grouped(grouped);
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

    /// Whether region `c` can play Dry: its dry copy is on this computer (it recorded it) or uploaded to the room.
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
        let lanes = c.raw.get("lanes").and_then(Value::as_array);
        let holders = || std::iter::once(&c.raw).chain(lanes.into_iter().flatten());
        if holders().any(|x| x.pointer("/dry/blob").is_some()) {
            return true;
        }
        let Some(dir) = self.dir.as_deref() else { return false };
        let key = |v: &Value| {
            v.get("dry")
                .and_then(|d| d.get("key"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        (holders().filter_map(key))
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
        let key = t.id.to_string();
        if t.clips.is_empty() && !self.mix.racks.iter().any(|r| r.track == key && r.instrument) {
            return None; // a rack plays a track's regions: nothing to put one on yet
        }
        let row = div().flex().flex_1().min_w(px(0.)).overflow_hidden().gap(px(3.));
        if self.mix.over.contains(&key) {
            return Some(
                row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(crate::palette::pal().led_red_text))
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
                    .when(s.problem.is_some(), |d| {
                        d.text_color(rgb(crate::palette::pal().led_red_text))
                    })
                    .on_click(
                        cx.listener(move |s, e: &gpui::ClickEvent, w, cx| s.insert_menu(at, e.position(), w, cx)),
                    ),
            )
        });
        let track = key.clone();
        let on = rack.is_some_and(|r| r.slots.iter().any(|s| s.name.is_some()));
        let title = format!("Effects on track {}", t.name);
        Some(row.children(chips).child(
            super::fx_chip(SharedString::from(format!("jam-fx-add-{key}")), title.clone(), "FX", on).on_click(
                cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                    s.fx_menu(&track, title.clone(), true, None, e.position(), w, cx);
                }),
            ),
        ))
    }

    /// The menu behind a track's or a group's FX: each effect with its own menu, and one more while a slot is free
    /// (`plays`: there is something for the rack to play).
    #[allow(clippy::too_many_arguments)] // one menu, two callers
    pub(super) fn fx_menu(
        &mut self,
        key: &str,
        title: String,
        plays: bool,
        note: Option<&'static str>,
        at: gpui::Point<gpui::Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rack = self.mix.racks.iter().find(|r| r.track == key);
        let slots = (rack.into_iter()).flat_map(|r| r.slots.iter().map(move |s| (r.id, s)));
        let mut items: Vec<MenuItem> = slots
            .filter_map(|(strip, slot)| {
                let name = slot.name.clone()?;
                let at = SlotAt {
                    strip,
                    slot: slot.index,
                };
                Some(MenuItem::sub(name, self.slot_items(at, cx)))
            })
            .collect();
        if plays && rack.is_none_or(|r| r.slots.iter().any(|s| s.name.is_none())) {
            let (me, key) = (cx.weak_entity(), key.to_owned());
            items.push(MenuItem::new("Add a plug-in\u{2026}", move |w, cx| {
                me.update(cx, |s, cx| s.pick_plugin(&key, None, at, w, cx)).ok();
            }));
        }
        self.open_menu(title, at, items, w, cx);
        if let (Some(m), Some(note)) = (&self.menu, note) {
            m.menu.update(cx, |m, _| m.notes = vec![note.into()]);
        }
    }

    /// An insert chip's menu (the mixer's slot menu).
    fn insert_menu(&mut self, at: SlotAt, p: gpui::Point<gpui::Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let items = self.slot_items(at, cx);
        self.open_menu("Insert", p, items, w, cx);
    }

    pub(super) fn slot_items(&self, at: SlotAt, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let me = cx.weak_entity();
        let send: crate::mixer::SendTo = std::rc::Rc::new(move |cmd, cx| {
            me.update(cx, |s, _| s.player.mixer(cmd)).ok();
        });
        let me = cx.weak_entity();
        let mut items = crate::mixer::slot_menu(at, self.slot_bypassed(at), &send, move |w, cx| {
            me.update(cx, |s, cx| s.pick_plugin("", Some(at), w.mouse_position(), w, cx))
                .ok();
        });
        if at.slot == 0 && self.mix.racks.iter().any(|r| r.id == at.strip && r.instrument) {
            items.truncate(2); // the track's instrument opens and bypasses; it stays in its place
        }
        items
    }

    /// Input strip `key`'s rack as menu rows.
    pub(super) fn rack_items(&self, key: &str, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let Some((_, v)) = self.player.strip_vm(key) else {
            return Vec::new();
        };
        (v.slots.iter().take(v.slots_shown)) // the filled ones and one to add into, as the mixer draws them
            .map(|s| {
                let at = SlotAt {
                    strip: v.id,
                    slot: s.index,
                };
                if let Some(name) = &s.name {
                    return MenuItem::sub(name.clone(), self.slot_items(at, cx));
                }
                let me = cx.weak_entity();
                MenuItem::new("Add a plug-in\u{2026}", move |w, cx| {
                    me.update(cx, |s, cx| s.pick_plugin("", Some(at), w.mouse_position(), w, cx))
                        .ok();
                })
            })
            .collect()
    }

    /// The mixer's plug-in list, at `p`: into slot `at`, else onto `track`'s first free one.
    pub(super) fn pick_plugin(
        &mut self,
        track: &str,
        at: Option<SlotAt>,
        p: gpui::Point<gpui::Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mix.new_track = false;
        let content = self.plugin_list();
        let (me, track) = (cx.weak_entity(), track.to_owned());
        let back = w.focused(cx);
        let on_pick = move |picked, w: &mut Window, cx: &mut gpui::App| {
            me.update(cx, |s, cx| match picked {
                Picked::Row(uid) => s.put_insert(&track, at, uid, cx),
                Picked::Foot(_) => s.rescan(cx),
                Picked::Closed => {
                    s.plugin_pick = None;
                    if let Some(f) = &back {
                        w.focus(f, cx);
                    }
                    cx.notify();
                }
                Picked::Chip(_) => {}
            })
            .ok();
        };
        self.plugin_pick = Some(cx.new(|cx| Picker::popup(content, Some(p), on_pick, w, cx)));
        cx.notify();
    }

    pub(super) fn plugin_list(&self) -> crate::widgets::picker::Content {
        crate::mixer::plugin_content(
            &self.mix.plugins,
            "Add an insert".into(),
            None,
            vec!["Rescan plug-ins".into()],
        )
    }

    /// The mixer's Rescan from here (the shell has the engine).
    pub(super) fn rescan(&mut self, cx: &mut Context<Self>) {
        self.status = Some(LOOKING.into());
        cx.emit(Rescan(true));
        cx.notify();
    }

    fn put_insert(&mut self, track: &str, at: Option<SlotAt>, uid: String, cx: &mut Context<Self>) {
        // the mixer keeps a rack under its track's id
        if self.id_waits(&serde_json::from_str::<Value>(track).ok()) {
            return cx.notify();
        }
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
            let groups = self.song.as_ref().map_or(&[][..], |s| &s.groups[..]);
            let group = groups.iter().find(|g| rack_key(&g.id) == track);
            let one: Option<Value> = serde_json::from_str(track).ok();
            let mine = |id: &Value| Some(id) == one.as_ref() || group.is_some_and(|g| g.tracks.contains(id));
            if !(self.player.tracks().iter()).any(|t| mine(&t.id) && self.player.sounds(t)) {
                self.status = Some("The insert goes on once the track's takes have loaded.".into());
            }
            self.mix.adding = Some((track.to_owned(), uid));
            self.mix_sync();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext};
    use serde_json::{Value, json};

    use super::{JamRoute, db, dry_take, racks};
    use crate::views::jam::groups::groups_of;
    use crate::views::jam::window_tests::{draw, jam, jam_window};

    #[gpui::test]
    fn a_track_heads_fx_opens_a_menu_like_a_group_heads(cx: &mut TestAppContext) {
        let clip = json!({ "id": 2, "blob": "b", "start": 0, "length": 48_000, "offset": 0 });
        let (h, mut v) = jam_window("fx-menu", &json!([{ "id": 1, "name": "Gtr", "clips": [clip] }]), cx);
        let at = v.debug_bounds("Effects on track Gtr").unwrap().center();
        v.simulate_click(at, Modifiers::none());
        draw(&mut v);
        assert!(jam(&h, &mut v, |j, _, _| j.menu.is_some()));
    }

    /// #1448: a file the engine can't read names its track; one no longer in the song says nothing.
    #[gpui::test]
    fn an_unreadable_file_names_its_track(cx: &mut TestAppContext) {
        let clip = json!({ "id": 2, "blob": "b", "start": 0, "length": 48_000, "offset": 0 });
        let (h, mut v) = jam_window("unread", &json!([{ "id": 1, "name": "Gtr", "clips": [clip] }]), cx);
        jam(&h, &mut v, |j, _, _| {
            let tracks = json!([{ "id": 1, "mix": { "gain": 1, "pan": 0, "mono": false, "mute": false, "eq": null },
                "pieces": [{ "id": "p", "path": "/j/cache/b.flac", "start": 0, "in": 0, "len": 48_000, "gain": 1,
                    "fade_in": 0, "fade_out": 0 }] }]);
            j.player.plan(pf_core::jam::engine::EngineCmd::SongLoad {
                key: "s".into(),
                tracks: serde_json::from_value(tracks).unwrap(),
            });
            j.say_unread(&["/j/cache/old.flac".into()]);
            assert_eq!(j.status, None);
            j.say_unread(&["/j/cache/b.flac".into()]);
            assert_eq!(
                j.status.as_deref(),
                Some("A file on “Gtr” can't be read, so it's silent.")
            );
        });
    }

    #[test]
    fn only_a_dry_copy_names_a_dry_take() {
        let none = Value::Null;
        assert_eq!(dry_take("/j/dry/t-1.flac", &none).as_deref(), Some("t-1"));
        assert_eq!(dry_take("/j/cache/t-1.flac", &none), None);
        assert_eq!(dry_take("t-1.flac", &none), None);
        // an uploaded one, downloaded: the cache's file under its blob
        let clip = json!({ "blob": "w", "lanes": [{ "blob": "w", "dry": { "key": "t-2", "blob": "up" } }] });
        assert_eq!(dry_take("/j/cache/up.flac", &clip).as_deref(), Some("t-2"));
        assert_eq!(dry_take("/j/cache/w.flac", &clip), None);
    }

    #[test]
    fn every_track_with_regions_gets_a_rack_at_its_gain_and_pan() {
        let got = racks(
            [
                (json!(1), "Bass".to_owned(), 0.5, -0.25, true, None),
                (json!(2), "Empty".to_owned(), 1.0, 0.0, false, None),
                (json!(3), "Glass".to_owned(), 1.0, 0.0, false, Some("VST3-a".to_owned())),
            ]
            .into_iter(),
            &[],
            false,
            None,
        );
        assert!(!got[0].keep, "Jam: the mixer runs it only if it has inserts");
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].instrument.as_deref(), Some("VST3-a"), "before it has a region");
        assert_eq!(got[0].track, "1");
        assert!((got[0].gain_db + 6.02).abs() < 0.01);
        assert_eq!(got[0].pan, -0.25);
        assert_eq!(db(0.0), -100.0);
    }

    #[test]
    fn a_groups_tracks_go_into_its_rack_which_runs_only_with_inserts_of_its_own() {
        let groups = groups_of(&json!({ "groups": [{ "id": 9, "name": "Drums", "tracks": [1, 2] }] }));
        let tracks = [1, 3].map(|id| (json!(id), String::new(), 1.0, 0.0, true, None));
        let got = racks(tracks.clone().into_iter(), &groups, true, None);
        assert_eq!(got[0].route, JamRoute::Into("group9".into()));
        assert_eq!(got[1].route, JamRoute::Own);
        // Mix shows every track, but a group's rack waits for an insert
        assert_eq!((got[2].track.as_str(), got[2].keep), ("group9", false));
        assert_eq!(got[2].route, JamRoute::Bus);
        let adding = racks(tracks.into_iter(), &groups, false, Some("group9"));
        assert!(adding[2].keep && !adding[0].keep);
    }
}

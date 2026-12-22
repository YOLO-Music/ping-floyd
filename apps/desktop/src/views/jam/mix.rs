//! Mix mode (#1134, today's #474/#478/#693): every track with regions plays through its own rack, a strip the
//! mixer keeps after its own (`MixerCommand::JamRacks`), and the engine reads it as that track's stem. The
//! Console under the tracks shows a strip per track: its inserts (add, swap, bypass, its editor, remove) and its
//! volume. Your own view: the others hear the song as it is.

mod console;
mod rebounce;
mod upload;

#[cfg(test)]
use rebounce::dry_take;
use std::time::{Duration, Instant};

use gpui::{Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*, px, rgb};
use pf_core::MAX_STRIPS;
use pf_core::{JamRack, JamStripVm, MixerCommand, MixerVm, Plugin, SlotAt};
use serde_json::Value;

use super::{JamView, bar_well, btn, u};
use crate::mixer::meter::Meter;
use crate::palette::pal;
use crate::widgets::MenuItem;
use crate::widgets::lamp::lamp;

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
    /// The regions with a dry copy here or uploaded (#476), looked for once per song version (not every frame).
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
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{db, dry_take, racks};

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

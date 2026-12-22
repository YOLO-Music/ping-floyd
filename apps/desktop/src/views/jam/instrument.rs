//! A track's VST3 instrument on this computer (#1387): where it plays its notes, else why not, and then the track plays
//! its bounces, which everyone has. It sits first in the track's rack (`JamRack::instrument`), so its window, its saved
//! state and its failures are an insert's.
use std::time::{Duration, Instant};

use gpui::{
    Context, InteractiveElement as _, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, rgb,
};
use pf_core::jam::instrument::find;
use pf_core::{MixerCommand, SlotAt};
use serde_json::Value;

use super::{JamView, u};
use crate::jam_export::part;
use crate::palette::pal;

/// How long a key played on screen is held, looked at every [`LOOK`].
const HELD: u32 = 7;
const LOOK: Duration = Duration::from_millis(50);
/// Quieter than this is silence (−80 dBFS).
pub(super) const HEARD: f32 = 1e-4;

/// Whether a track's instrument plays here.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Here {
    /// On this stem.
    Plays(usize),
    Loading,
    /// What follows its name: why its bounces play instead.
    Not(String),
}

impl JamView {
    /// The plug-in track `id` plays with, as the song says it; `None` for any other track.
    pub(super) fn sound(&self, id: &Value) -> Option<&Value> {
        let tracks = self.src.as_ref()?.get("tracks")?.as_array()?;
        let sound = tracks.iter().find(|t| t.get("id") == Some(id))?.get("sound")?;
        (sound.get("kind")? == "plugin").then_some(sound)
    }

    pub(super) fn instrument_uid(&self, id: &Value) -> Option<String> {
        Some(find(&self.mix.plugins, self.sound(id)?)?.uid.clone())
    }

    /// Track `id`'s plug-in instrument: its name and whether it plays here.
    pub(super) fn instrument(&self, id: &Value) -> Option<(String, Here)> {
        let sound = self.sound(id)?;
        let key = id.to_string();
        let rack = (self.mix.racks.iter().enumerate()).find(|(_, r)| r.track == key && r.instrument);
        let here = if let Some((k, r)) = rack {
            match r.slots.first() {
                Some(s) if s.problem.is_some() => {
                    Here::Not(format!("isn't running ({})", s.problem.as_deref().unwrap_or_default()))
                }
                Some(s) if s.bypass => Here::Not("is bypassed".into()),
                _ => Here::Plays(k),
            }
        } else if self.mix.over.contains(&key) {
            Here::Not("has no strip (all 16 are taken)".into())
        } else if (self.mix.racks.iter()).any(|r| r.track == key && r.slots.iter().all(|s| s.uid.is_some())) {
            Here::Not("has no free slot on this track".into())
        } else if !self.mix.scanned || find(&self.mix.plugins, sound).is_some() {
            Here::Loading
        } else {
            Here::Not("isn't on this computer".into())
        };
        Some((sound["name"].as_str().unwrap_or("Its instrument").to_owned(), here))
    }

    /// The first look for plug-ins, unless one ran or is under way.
    pub(super) fn want_scan(&mut self, cx: &mut Context<Self>) {
        if !self.mix.scanned && !std::mem::replace(&mut self.mix.scan_asked, true) {
            cx.emit(super::mix::Rescan(false));
        }
    }

    /// The song, the racks or the plug-ins changed: the engine gets the notes its instruments play, you are told once of
    /// each that doesn't play here, and what waited for one goes on.
    pub(super) fn follow_instruments(&mut self, cx: &mut Context<Self>) {
        let same = self.song_id.as_deref() == Some(self.player.song());
        let src = self.src.clone().filter(|_| same);
        let mut notes = Vec::new();
        for t in src.iter().filter_map(|s| s.get("tracks")?.as_array()).flatten() {
            let Some((name, here)) = self.instrument(&t["id"]) else {
                continue;
            };
            self.want_scan(cx);
            match here {
                Here::Plays(_) => {
                    let bpm = src.as_deref().map_or(120.0, part::bpm);
                    notes.push((t["id"].to_string(), part::of_track(t, bpm)));
                }
                Here::Not(why) => {
                    let line = format!("{name} {why}: you hear its bounces.");
                    if self.mix.told.insert(format!("{} {line}", t["id"])) {
                        self.status = Some(line);
                    }
                }
                Here::Loading => {}
            }
        }
        self.player.notes(notes);
        self.open_new_instrument();
        let ready = |d: &pf_core::jam::pass::BounceJob| matches!(self.instrument(&d.track), Some((_, Here::Plays(_))));
        if self.bounces.due.iter().any(ready) {
            self.bounce_later(Vec::new(), cx);
        }
    }

    /// The window of the instrument on the track you just added: many play nothing until a kit or a sound is picked.
    fn open_new_instrument(&mut self) {
        let Some((had, until)) = &self.mix.window else { return };
        if Instant::now() > *until {
            self.mix.window = None;
            return;
        }
        let settled = self.vm.open.as_ref().is_some_and(|o| o.pending == 0); // until then its id is a guess
        let new = (self.song.iter().flat_map(|s| &s.tracks)).find(|t| {
            settled
                && t.by == self.vm.me
                && !had.contains(&t.id)
                && matches!(self.instrument(&t.id), Some((_, Here::Plays(_))))
        });
        if let Some(id) = new.map(|t| t.id.clone()) {
            self.mix.window = None;
            self.open_instrument(&id);
        }
    }

    pub(super) fn open_instrument(&self, id: &Value) {
        let key = id.to_string();
        if let Some(r) = self.mix.racks.iter().find(|r| r.track == key && r.instrument) {
            let at = SlotAt { strip: r.id, slot: 0 };
            self.player.mixer(MixerCommand::OpenEditor(at));
        }
    }

    /// The racks as they sound now, for an Export: an instrument that isn't running here leaves its bounces to the
    /// effects after it.
    pub(super) fn instrument_racks(&self) -> Vec<(String, pf_engine::Rack)> {
        let runs = |track: &str| {
            let id: Value = serde_json::from_str(track).unwrap_or_default();
            matches!(self.instrument(&id), Some((_, Here::Plays(_))))
        };
        (self.player.racks(self.mix.first).into_iter())
            .filter_map(|(track, r)| {
                let r = if runs(&track) { r } else { r.only(false)? };
                Some((track, r))
            })
            .collect()
    }

    /// Key `key` on track `id`'s instrument, held a moment. One that stays silent says what may be missing.
    pub(super) fn play_key(&mut self, id: &Value, key: u8, vel: u8, cx: &mut Context<Self>) {
        let Some((name, here)) = self.instrument(id) else {
            return;
        };
        let stem = match here {
            Here::Plays(stem) => stem,
            Here::Loading => {
                self.status = Some(format!("{name} is still loading."));
                return cx.notify();
            }
            Here::Not(why) => {
                self.status = Some(format!("{name} {why}, so its keys don't play here."));
                return cx.notify();
            }
        };
        self.player.key(stem, key, vel);
        let id = id.clone();
        cx.spawn(async move |this, cx| {
            let mut loudest = 0f32;
            for left in (0..HELD).rev() {
                cx.background_executor().timer(LOOK).await;
                let gone = this.update(cx, |s, cx| {
                    // the racks may have moved meanwhile
                    let Some((_, Here::Plays(now))) = s.instrument(&id) else { return };
                    loudest = loudest.max(s.player.rms(s.mix.first + now));
                    if left > 0 {
                        return;
                    }
                    s.player.key(now, key, 0);
                    if loudest < HEARD && s.audible(&id) {
                        s.status = Some(format!(
                            "{name} made no sound on that key. If every key is silent, open its window and pick a kit or a sound."
                        ));
                        cx.notify();
                    }
                });
                if gone.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Whether a note on track `id` would be heard: the device runs and its fader is up.
    fn audible(&self, id: &Value) -> bool {
        super::rec::cant_play(self.player.device_state()).is_none()
            && (self.song.iter().flat_map(|s| &s.tracks)).any(|t| t.id == *id && t.gain > 0.01)
    }

    /// The instrument's name on its track's head, lit when its bounces play instead of it.
    pub(super) fn instrument_name(&self, t: &super::model::Track) -> gpui::AnyElement {
        let text = div()
            .id(gpui::SharedString::from(format!("jam-sound-{}", t.id)))
            .flex_none()
            .max_w(u(90.))
            .text_size(u(11.))
            .truncate()
            .text_color(rgb(pal().muted));
        match self.instrument(&t.id) {
            None => text.child("instrument"),
            Some((name, Here::Not(why))) => text
                .text_color(rgb(pal().error))
                .tooltip(crate::views::people::tip(format!("{name} {why}: you hear its bounces")))
                .child(name),
            Some((name, _)) => text.tooltip(crate::views::people::tip(name.clone())).child(name),
        }
        .into_any_element()
    }
}

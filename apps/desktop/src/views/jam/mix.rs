//! Mix mode (#1134, today's #474/#478/#693): every track with regions plays through its own rack, a strip the
//! mixer keeps after its own (`MixerCommand::JamRacks`), and the engine reads it as that track's stem. The
//! Console under the tracks shows a strip per track: its inserts (add, swap, bypass, its editor, remove) and its
//! volume. Your own view: the others hear the song as it is.

use gpui::{Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px, rgb};
use pf_core::{JamRack, JamStripVm, MixerCommand, MixerVm, Plugin, SlotAt, StripId};
use serde_json::Value;

use super::{INK, JamView, LIT, bar_well, btn, ibtn, lamp};
use crate::mixer::look::glow;
use crate::palette::pal;

/// Mix mode's state in the jam view.
#[derive(Default)]
pub(super) struct Mix {
    pub(super) on: bool,
    /// What the mixer was last told.
    sent: Option<(String, Vec<JamRack>)>,
    /// The racks running, stem `n` the `n`th.
    racks: Vec<JamStripVm>,
    plugins: Vec<Plugin>,
    /// The slot whose plug-in picker is open.
    picking: Option<(StripId, usize)>,
}

/// A track's gain (linear) in dB, the floor for silence.
fn db(gain: f64) -> f32 {
    if gain <= 0.0 {
        -100.0
    } else {
        (20.0 * gain.log10()) as f32
    }
}

/// The racks for `tracks` (id, name, gain, pan): every track with regions, in the song's order.
fn racks(tracks: impl Iterator<Item = (Value, String, f64, f64, bool)>) -> Vec<JamRack> {
    tracks
        .filter(|t| t.4)
        .map(|(id, name, gain, pan, _)| JamRack {
            track: id.to_string(),
            name,
            gain_db: db(gain),
            pan: pan as f32,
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

    fn mix_vm(&mut self, v: &MixerVm, cx: &mut Context<Self>) {
        if v.jam != self.mix.racks || v.plugins != self.mix.plugins {
            self.mix.racks.clone_from(&v.jam);
            self.mix.plugins.clone_from(&v.plugins);
            let stems = (self.mix.racks.iter().enumerate())
                .map(|(n, r)| (r.track.clone(), n))
                .collect();
            self.player.stems(stems);
            cx.notify();
        }
    }

    /// Tells the mixer the racks Mix mode wants now (none while it's off or no song is open), when they changed.
    pub(super) fn mix_sync(&mut self) {
        // the plan's own song: the view's may have moved on before its plan arrives
        let song = self.player.song().to_owned();
        let want = match (self.song_id.as_ref().filter(|id| **id == song), self.mix.on) {
            (Some(_), true) => {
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
                Some((song, racks(tracks)))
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

    fn set_mix(&mut self, on: bool, cx: &mut Context<Self>) {
        self.mix.on = on;
        self.mix.picking = None;
        self.mix_sync();
        cx.notify();
    }

    /// The Jam | Mix segment in the control bar.
    pub(super) fn render_mix_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.mix.on;
        bar_well()
            .child(
                ibtn(
                    "jam-mode-jam",
                    "audio-lines",
                    "Jam: the song as everyone hears it",
                    !on,
                    LIT,
                )
                .on_click(cx.listener(|s, _, _, cx| s.set_mix(false, cx))),
            )
            .child(
                ibtn(
                    "jam-mode-mix",
                    "sliders-vertical",
                    "Mix: every track through its own rack (only you)",
                    on,
                    LIT,
                )
                .on_click(cx.listener(|s, _, _, cx| s.set_mix(true, cx))),
            )
    }

    /// The Console: a strip per track with a rack, under the tracks while Mix is on.
    pub(super) fn render_console(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.mix.on {
            return None;
        }
        let mut row = div()
            .id("jam-console")
            .flex()
            .gap(px(8.))
            .p_2()
            .h(px(220.))
            .flex_none()
            .overflow_x_scroll()
            .bg(rgb(pal().panel))
            .border_t_1()
            .border_color(rgb(pal().row));
        if self.mix.racks.is_empty() {
            let text = if self.mix.sent.as_ref().is_some_and(|(_, t)| !t.is_empty()) {
                "Every strip is taken: the mixer runs 16 in all"
            } else {
                "A track gets its rack here once it has a region"
            };
            row = row.child(div().text_color(rgb(pal().muted)).child(text));
        }
        for (n, r) in self.mix.racks.iter().enumerate() {
            row = row.child(self.console_strip(n, r, cx));
        }
        Some(row)
    }

    fn console_strip(&self, n: usize, r: &JamStripVm, cx: &mut Context<Self>) -> impl IntoElement {
        let id: Value = serde_json::from_str(&r.track).unwrap_or_default();
        let gain = (self.player.tracks().iter())
            .find(|t| t.id == id)
            .map_or(1.0, |t| t.mix.gain);
        let mut col = div()
            .id(("jam-strip", n))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.))
            .w(px(150.))
            .flex_none()
            .p_1()
            .rounded(px(6.))
            .bg(rgb(pal().row))
            .child(div().text_size(px(12.)).truncate().child(r.name.clone()))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(pal().muted))
                    .child(crate::views::ears::db_text(db(gain))),
            );
        for slot in r.slots.iter().take(r.slots_shown) {
            let at = SlotAt {
                strip: r.id,
                slot: slot.index,
            };
            let id = n * 100 + slot.index;
            let mut line = div().flex().gap(px(2.)).items_center();
            match &slot.name {
                Some(name) => {
                    line = line
                        .child(
                            lamp(("jam-ins", id), "", &slot.label, !slot.bypass, LIT)
                                .w(px(10.))
                                .h(px(10.))
                                .p_0()
                                .on_click(cx.listener(move |s, _, _, _| {
                                    let on = s.slot_bypassed(at);
                                    s.player.mixer(MixerCommand::Bypass { at, on: !on });
                                })),
                        )
                        .child(
                            btn(("jam-ins-open", id), SharedString::from(name.clone()), &slot.label)
                                .flex_1()
                                .truncate()
                                .text_size(px(11.))
                                .when(slot.problem.is_some(), |d| d.text_color(rgb(0x00ff_6b6b)))
                                .on_click(cx.listener(move |s, _, _, _| s.player.mixer(MixerCommand::OpenEditor(at)))),
                        )
                        .child(
                            ibtn(("jam-ins-swap", id), "chevron-down", "Swap the plug-in", false, LIT)
                                .w(px(22.))
                                .on_click(cx.listener(move |s, _, _, cx| s.pick(at, cx))),
                        )
                        .child(
                            ibtn(("jam-ins-x", id), "x", "Remove the plug-in", false, LIT)
                                .w(px(22.))
                                .on_click(cx.listener(move |s, _, _, _| {
                                    s.player.mixer(MixerCommand::Place { at, uid: None });
                                })),
                        );
                }
                None => {
                    line = line.child(
                        btn(("jam-ins-add", id), "+ Insert", &slot.label)
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(rgb(pal().muted))
                            .on_click(cx.listener(move |s, _, _, cx| s.pick(at, cx))),
                    );
                }
            }
            col = col.child(line);
            if self.mix.picking == Some((r.id, slot.index)) {
                col = col.child(self.picker(at, cx));
            }
        }
        col
    }

    fn slot_bypassed(&self, at: SlotAt) -> bool {
        (self.mix.racks.iter())
            .find(|r| r.id == at.strip)
            .and_then(|r| r.slots.get(at.slot))
            .is_some_and(|s| s.bypass)
    }

    fn pick(&mut self, at: SlotAt, cx: &mut Context<Self>) {
        let k = (at.strip, at.slot);
        self.mix.picking = (self.mix.picking != Some(k)).then_some(k);
        cx.notify();
    }

    /// The installed plug-ins as chips: one click puts it in the slot.
    fn picker(&self, at: SlotAt, cx: &mut Context<Self>) -> impl IntoElement {
        let mut chips = div().flex().flex_wrap().gap(px(3.)).max_h(px(90.)).overflow_hidden();
        if self.mix.plugins.is_empty() {
            chips = chips.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(pal().muted))
                    .child("No plug-ins found: the mixer's Rescan finds them"),
            );
        }
        for (i, p) in self.mix.plugins.iter().enumerate() {
            let uid = p.uid.clone();
            chips = chips.child(
                btn(
                    ("jam-pick", i),
                    SharedString::from(p.name.clone()),
                    &format!("Put {} here", p.name),
                )
                .text_size(px(11.))
                .hover(|d| d.bg(rgb(LIT)).text_color(rgb(INK)).shadow(vec![glow(LIT, 6., 0.3)]))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.player.mixer(MixerCommand::Place {
                        at,
                        uid: Some(uid.clone()),
                    });
                    s.mix.picking = None;
                    cx.notify();
                })),
            );
        }
        chips
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{db, racks};

    #[test]
    fn every_track_with_regions_gets_a_rack_at_its_gain_and_pan() {
        let got = racks(
            [
                (json!(1), "Bass".to_owned(), 0.5, -0.25, true),
                (json!(2), "Empty".to_owned(), 1.0, 0.0, false),
            ]
            .into_iter(),
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].track, "1");
        assert!((got[0].gain_db + 6.02).abs() < 0.01);
        assert_eq!(got[0].pan, -0.25);
        assert_eq!(db(0.0), -100.0);
    }
}

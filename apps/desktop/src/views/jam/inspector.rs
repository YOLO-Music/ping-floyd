//! The inspector (ADR-031), down the left of the tracks: the picked region, the picked track, and two channel strips,
//! the track's and the song's output. Everything in it is the Mix view's, the region bar's and the head's own code.

use std::time::Instant;

use gpui::{ClickEvent, Context, IntoElement, Role, SharedString, Styled, Window, div, prelude::*, rgb};
use pf_core::{MixerCommand, PlaysFor, SONG_MAX_DB};

use super::instrument::Here;
use super::model::{self, Song};
use super::track::Naming;
use super::{JamView, btn, color_of, u};
use crate::mixer::look;
use crate::mixer::meter::SILENT_DB;
use crate::palette::pal;
use crate::widgets::fader::{FADER_H, fader, scale};
use crate::widgets::icon;
use crate::widgets::lamp::lamp;
use crate::widgets::strip::{fader_value, fader_zone, foot, frame, head_name, pan_row, peak_readout, plate};

/// The pane: two of the Mix view's strips and the gaps around them.
pub(super) const WIDTH: f32 = 284.;
/// Until you say otherwise, it shows in a window at least this wide (a 1440 one, less its frame).
pub(super) const OPEN_FROM: f32 = 1400.;
/// The strips never squash below a rack of a few inserts and a fader; a shorter window scrolls the pane.
const STRIPS_MIN: f32 = 390.;
/// What both strips keep over the pan: the Song's Plays for, the track's rack.
pub(super) const TOP_MIN: f32 = 100.;

impl JamView {
    pub(super) fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector = !self.inspector;
        self.vm.layout.inspector_open = Some(self.inspector);
        self.send(pf_core::jam::state::JamCmd::Layout(self.vm.layout.clone()));
        cx.notify();
    }

    /// The track the inspector follows: the last one clicked, else the first.
    pub(super) fn picked_track(&self, s: &Song) -> usize {
        let picked = self.track.as_ref();
        picked
            .and_then(|id| s.tracks.iter().position(|t| t.id.to_string().as_str() == id.as_str()))
            .unwrap_or(0)
    }

    /// A press on a track's head: the inspector follows it, and regions picked on other tracks are let go.
    pub(super) fn pick_head(&mut self, id: &str) {
        self.track = Some(id.to_owned());
        if let Some(s) = self.song.clone() {
            self.sel.retain(|k| {
                // the song's id is a JSON number: compared as text, as `follow_selection` does
                s.find(k).is_some_and(|(t, _)| {
                    let own = s.tracks[t].id.to_string();
                    own == id
                })
            });
        }
    }

    /// Region and Track name the same track: the pick moves to a picked region's track when its own holds none
    /// (a drag to another track, a region's ⋯, "still loading", a friend's move).
    pub(super) fn follow_selection(&mut self) {
        let Some(s) = self.song.clone() else { return };
        let holds =
            (s.tracks.get(self.picked_track(&s))).is_some_and(|t| t.clips.iter().any(|c| self.sel.contains(&c.key)));
        if !holds && let Some((t, ..)) = s.clips().find(|(_, _, c)| self.sel.contains(&c.key)) {
            self.track = Some(s.tracks[t].id.to_string());
        }
    }

    pub(super) fn render_inspector(
        &self,
        s: &Song,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut col = div()
            .id("jam-inspector")
            .role(Role::Group)
            .aria_label("Inspector")
            .flex()
            .flex_col()
            .flex_none()
            .w(crate::widgets::tokens::u(WIDTH))
            .h_full()
            .overflow_y_scroll()
            .accessibility_id(crate::widgets::SCROLLS)
            .bg(rgb(pal().panel))
            .border_r_1()
            .border_color(rgb(look::line()));
        let picked = model::picked(s, &self.sel);
        let title = match picked.as_slice() {
            [] => "Region: none picked".to_owned(),
            [(t, c)] => format!("Region: {} · {}", t.name, c.by),
            more => format!("Region: {} takes", more.len()),
        };
        col = col.child(self.section_head(0, title, cx));
        if !self.folded[0] {
            col = col.child(self.region_tools(s, true, cx).map_or_else(
                || {
                    let why = if self.read_only() {
                        "Read only while you're offline"
                    } else {
                        "Click a region to change its gain and fades"
                    };
                    muted(why).p_2().into_any_element()
                },
                IntoElement::into_any_element,
            ));
        }
        let i = self.picked_track(s);
        let Some(t) = s.tracks.get(i) else {
            return col.child(muted("A track shows here once the song has one").p_2());
        };
        col = col.child(self.section_head(1, format!("Track: {}", t.name), cx));
        if !self.folded[1] {
            col = col.child(self.track_rows(t, i, cx));
        }
        col.child(
            div()
                .flex()
                .flex_1()
                .flex_shrink_0()
                .min_h(crate::widgets::tokens::u(STRIPS_MIN))
                .gap(crate::widgets::tokens::u(6.))
                .p(crate::widgets::tokens::u(6.))
                .border_t_1()
                .border_color(rgb(look::line()))
                .child(self.console_strip(i, true, window, cx))
                .child(self.output_strip(window, cx)),
        )
    }

    fn section_head(&self, k: usize, title: String, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let open = !self.folded[k];
        div()
            .id(("jam-insp-fold", k))
            .role(Role::Button)
            .aria_label(SharedString::from(title.clone()))
            .aria_expanded(open)
            .focusable()
            .tab_stop(true)
            .focus_visible(|d| d.shadow(vec![look::ring()]))
            .flex()
            .flex_none()
            .items_center()
            .gap(u(4.))
            .h(u(24.))
            .px(u(4.))
            .bg(rgb(pal().row))
            .border_t_1()
            .border_color(rgb(look::line()))
            .cursor_pointer()
            .child(icon(
                if open { "chevron-down" } else { "chevron-right" },
                12.,
                rgb(pal().muted),
            ))
            .child(
                div()
                    .min_w(u(0.))
                    .truncate()
                    .text_size(u(12.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.folded[k] = !s.folded[k];
                cx.notify();
            }))
    }

    /// What the head, its R and its menu set, a row each.
    #[allow(clippy::too_many_lines)] // one row after another
    fn track_rows(&self, t: &model::Track, i: usize, cx: &mut Context<Self>) -> gpui::Div {
        let row = |label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(u(6.))
                .min_h(u(24.))
                .child(muted(label).flex_none().w(u(62.)).text_right())
        };
        let ro = self.read_only();
        let mut col = div().flex().flex_col().flex_none().gap(u(2.)).p(u(6.));
        let name = t.name.clone();
        col = col.child(row("Name").child(if ro {
            div().truncate().child(name).into_any_element()
        } else {
            let (id, now) = (t.id.clone(), name.clone());
            btn("jam-insp-name", SharedString::from(name), &format!("Rename {}", t.name))
                .min_w(u(0.))
                .truncate()
                .on_click(cx.listener(move |s, _, w, cx| s.rename(Naming::Track(id.clone()), &now, w, cx)))
                .into_any_element()
        }));
        let chip = div()
            .flex_none()
            .w(u(14.))
            .h(u(14.))
            .rounded(u(3.))
            .bg(rgb(color_of(t)));
        col = col.child(row("Color").child(chip).when(!ro, |d| {
            let track = t.clone();
            d.child(
                btn("jam-insp-color", "Change…", &format!("Color of {}", t.name))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| s.color_menu(&track, e.position(), w, cx))),
            )
        }));
        let (r, extras, quiet) = match self.track_arm(t, i, u(22.).into(), cx) {
            Some(a) => (Some(a.r), a.extras, a.quiet),
            None => (None, Vec::new(), None),
        };
        let input = quiet
            .or_else(|| self.track_input(t).map(IntoElement::into_any_element))
            .unwrap_or_else(|| {
                muted(if t.instrument {
                    "Instrument"
                } else if r.is_some() {
                    "Press R to pick one"
                } else {
                    "None"
                })
                .into_any_element()
            });
        col = col.child(row("Input").children(r).child(input));
        if let Some((name, here)) = self.instrument(&t.id) {
            let id = t.id.clone();
            let open = btn(
                "jam-insp-sound",
                SharedString::from(name.clone()),
                &format!("Open {name}'s window"),
            )
            .min_w(u(0.))
            .truncate()
            .on_click(cx.listener(move |s, _, _, _| s.open_instrument(&id)));
            col = col.child(row("Plug-in").child(match &here {
                Here::Not(why) => muted_text(format!("{name} {why}: you hear its bounces")).into_any_element(),
                _ => open.into_any_element(),
            }));
            if matches!(here, Here::Plays(_)) {
                col = col.child(row("Keyboard").child(self.keyboard_pick(cx)));
            }
        }
        if !extras.is_empty() {
            col = col.child(row("").flex_wrap().children(extras));
        }
        col = col.child(row("Format").child(self.track_stereo(t, i, cx)));
        if let Some((strip, on)) = self.dry_of(&t.id) {
            col = col.child(
                row("Dry copy").child(
                    lamp(
                        "jam-insp-dry",
                        "Record a dry copy too (re-amp later)".to_owned(),
                        if on { "On" } else { "Off" },
                        on,
                        pal().accent,
                    )
                    .flex_none()
                    .h(u(22.))
                    .px(u(8.))
                    .on_click(cx.listener(move |s, _, _, _| {
                        s.player.mixer(MixerCommand::RecordDry { strip, on: !on });
                    })),
                ),
            );
        }
        if self.armed_here(&t.id).is_some() {
            let ms = self.offset_ms();
            col = col.child(
                row("Offset").child(
                    btn(
                        "jam-insp-offset",
                        SharedString::from(format!("{ms} ms")),
                        "This device's recording offset",
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.open_offset(w, cx))),
                ),
            );
        }
        col
    }

    /// Where the track goes: the song's output, with its own volume and Mute on this computer, and who hears it.
    fn output_strip(&self, window: &mut Window, cx: &mut Context<Self>) -> crate::widgets::motion::Eased {
        let (picker, _) = self.render_together(cx);
        let (plays_for, db, text, is_muted) = self.player.mixer_vms().map_or_else(
            || (PlaysFor::Me, 0.0, String::new(), false),
            |v| {
                let v = v.borrow();
                (v.plays_for, v.song_db, v.song_text.clone(), v.song_muted)
            },
        );
        let says = match plays_for {
            PlaysFor::Everyone => "Everyone in voice plays their own copy",
            PlaysFor::Call => "You, and friends through the call",
            PlaysFor::Me => "Only you hear it",
        };
        let me = cx.weak_entity();
        let level = fader(
            "jam-song-fader",
            "Song volume (what you hear and send into the call)",
            f64::from(db),
            f64::from(SONG_MAX_DB),
            &text,
            None,
            pal().accent,
            move |v, _, cx| {
                #[allow(clippy::cast_possible_truncation)] // dB
                me.update(cx, |s, _| s.player.mixer(MixerCommand::SongVolume(v as f32)))
                    .ok();
            },
            window,
            cx,
        )
        .debug_selector(|| "jam-level-song".into());
        let meter = &self.mix.song_meter;
        let bar = look::meter(
            "jam-song-meter",
            "Song level".to_owned(),
            meter.now_db,
            meter.held_db,
            meter.clipping(Instant::now()),
            f64::from(SONG_MAX_DB),
            look::METER_W,
            FADER_H,
        );
        let peak = peak_readout("jam-song-peak", "Song", meter).on_click(cx.listener(|s, _, _, cx| {
            s.mix.song_meter.max_db = SILENT_DB;
            cx.notify();
        }));
        let mute = lamp(
            "jam-song-mute",
            "Mute the song (only your copy, and what you send)".to_owned(),
            "Mute",
            is_muted,
            look::LED_AMBER,
        )
        .on_click(cx.listener(move |s, _, _, _| s.player.mixer(MixerCommand::SongMute(!is_muted))));
        frame("jam-out", pal().accent)
            .h_full()
            .child(div().flex().child(head_name(div()).child("Song")))
            // where the track strip has its inserts, so the two faders line up
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(crate::widgets::tokens::u(TOP_MIN)) // never below its buttons: a short window takes from the fader
                    .gap_1()
                    .child(muted("Plays for"))
                    .children(picker.map(Styled::w_full))
                    .child(muted(says)),
            )
            .child(pan_row())
            .child(peak)
            .child(
                fader_zone(look::FADER_YIELDS, FADER_H)
                    .mt(crate::widgets::tokens::u(super::mix::CAP_CLEAR))
                    .child(level)
                    .child(scale(f64::from(SONG_MAX_DB)))
                    .child(bar),
            )
            .child(
                foot(true)
                    .h_auto()
                    .child(div().flex().child(fader_value(text)))
                    .child(div().flex().child(mute))
                    .child(plate("Song out".to_owned(), pal().accent)),
            )
    }
}

fn muted(text: &'static str) -> gpui::Div {
    muted_text(text.to_owned())
}

fn muted_text(text: String) -> gpui::Div {
    div().text_size(u(11.)).text_color(rgb(pal().muted)).child(text)
}

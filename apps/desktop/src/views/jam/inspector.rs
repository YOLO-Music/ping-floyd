//! The inspector (ADR-031), down the left of the tracks: the picked region, the picked track, and two channel strips,
//! the track's and the song's output. Everything in it is the Mix view's, the region bar's and the head's own code.

use gpui::{ClickEvent, Context, IntoElement, Role, SharedString, Styled, Window, div, prelude::*, px, rgb};
use pf_core::{MixerCommand, PlaysFor};

use super::model::{self, Song};
use super::track::Naming;
use super::{JamView, btn, color_of, u};
use crate::mixer::look;
use crate::palette::pal;
use crate::widgets::icon;
use crate::widgets::lamp::lamp;
use crate::widgets::strip::{frame, head_name, plate};

/// The pane: two of the Mix view's strips and the gaps around them.
pub(super) const WIDTH: f32 = 268.;
/// Until you say otherwise, it shows in a window at least this wide (a 1440 one, less its frame).
pub(super) const OPEN_FROM: f32 = 1400.;
/// The strips never squash below a rack of a few inserts and a fader; a shorter window scrolls the pane.
const STRIPS_MIN: f32 = 420.;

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
            .w(px(WIDTH))
            .h_full()
            .overflow_y_scroll()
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
                .min_h(px(STRIPS_MIN))
                .gap(px(6.))
                .p(px(6.))
                .border_t_1()
                .border_color(rgb(look::line()))
                .child(self.console_strip(i, window, cx))
                .child(self.output_strip(cx)),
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
            .bg(rgb(color_of(t, i)));
        col = col.child(row("Color").child(chip).when(!ro, |d| {
            let track = t.clone();
            d.child(
                btn("jam-insp-color", "Change…", &format!("Color of {}", t.name))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| s.color_menu(&track, e.position(), w, cx))),
            )
        }));
        let (r, extras, quiet) = match self.track_arm(t, i, cx) {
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

    /// Where the track goes: the song's output. The engine has no volume or meter of the song's own, so this strip
    /// holds only who hears it.
    fn output_strip(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (picker, _) = self.render_together(cx);
        let says = match self.player.mixer_vms().map(|v| v.borrow().plays_for) {
            Some(PlaysFor::Everyone) => "Everyone in voice plays their own copy",
            Some(PlaysFor::Call) => "You, and friends through the call",
            _ => "Only you hear it",
        };
        frame("jam-out", pal().accent)
            .w(px(124.))
            .h_full()
            .child(div().flex().child(head_name(div()).child("Song")))
            .child(muted("Plays for"))
            .children(picker)
            .child(muted(says))
            .child(div().flex_1())
            .child(plate("Song out".to_owned(), pal().accent))
    }
}

fn muted(text: &'static str) -> gpui::Div {
    div().text_size(u(11.)).text_color(rgb(pal().muted)).child(text)
}

//! The Console: a channel strip for every track, as Mix shows it.
use super::super::model::{volume_db, volume_op};
use super::super::{JamView, bar_well, btn, color_of, pan_op, pan_text, u};
use super::{CAP_CLEAR, INSPECTOR_IDS, PLATE_FROM, RACK_MIN, TOP_DB};
use crate::mixer::look;
use crate::mixer::meter::SILENT_DB;
use crate::mixer::{DragSlot, Ghost};
use crate::palette::pal;
use crate::widgets::button::tool_btn;
use crate::widgets::fader::{FADER_H, fader, scale};
use crate::widgets::icon;
use crate::widgets::lamp::lamp;
use crate::widgets::strip::{fader_value, fader_zone, foot, frame, head_name, pan_row, peak_readout, plate};
use gpui::{
    AppContext as _, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*, px, rgb,
};
use pf_core::{JamStripVm, MixerCommand, SlotAt};
use serde_json::Value;
use std::time::Instant;

/// The least the Console is squeezed to, and a strip's height before it scrolls instead.
const LEAST: f32 = 90.;
const STRIP_MIN: f32 = 284.;

/// The Console's height.
pub(super) fn console_h(window: &Window) -> f32 {
    (f32::from(window.viewport_size().height) / crate::mixer::zoom(window) * 0.5).clamp(300., 470.)
}

impl JamView {
    /// The Jam | Mix segment in the control bar.
    pub(in crate::views::jam) fn render_mix_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
    pub(in crate::views::jam) fn render_console(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        if !self.mix.on {
            return None;
        }
        // tall enough for a rack and a fader, and never so tall the tracks above are gone (a 720 high window)
        let tall = console_h(window);
        let mut row = div()
            .id("jam-console")
            .flex()
            .gap(crate::widgets::tokens::u(6.))
            .p_2()
            .h(crate::widgets::tokens::u(tall))
            // a zoomed or short window: the console gives way to two tracks, and scrolls
            .min_h(crate::widgets::tokens::u(LEAST))
            .overflow_scroll()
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
    pub(in crate::views::jam) fn console_strip(
        &self,
        i: usize,
        insp: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(track) = self.song.as_ref().and_then(|s| s.tracks.get(i)).cloned() else {
            return div().into_any_element();
        };
        let (key, name, color) = (track.id.to_string(), track.name.clone(), color_of(&track));
        let found = (self.mix.racks.iter().enumerate()).find(|(_, r)| r.track == key);
        // by track, not rack place: a drag stays on it when a friend deletes one above
        #[allow(clippy::cast_possible_truncation)] // ids count from 1
        let n = track.id.as_u64().map_or(i, |id| id as usize);
        // the inspector's strip and the Console's are drawn at once: a fader's drag and bounds go by this id
        let n = if insp { n + INSPECTOR_IDS } else { n };
        let mut rack = look::well()
            .p(crate::widgets::tokens::u(2.))
            .id(("jam-rack", n))
            .role(gpui::Role::Group)
            .accessibility_id(crate::widgets::SCROLLS)
            .flex()
            .flex_col()
            .flex_1()
            .min_h(crate::widgets::tokens::u(RACK_MIN))
            .overflow_y_scroll()
            .gap(crate::widgets::tokens::u(2.));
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
                btn(("jam-ins-first", n), "", &label)
                    .flex_none()
                    .justify_center()
                    .child(crate::widgets::icons::icon("plus", 12., rgb(pal().muted)))
                    .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                        s.pick_plugin(&key, None, e.position(), w, cx);
                    })),
            );
        }
        let id = track.id.clone();
        let mut col = frame(("jam-strip", n), color)
            .h_full()
            .when(!insp, |d| d.min_h(crate::widgets::tokens::u(STRIP_MIN)))
            .child(div().flex().child(head_name(div()).child(name.clone())))
            // Re-amp and the rack share the room over the pan, so the inspector's two faders line up
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap_1()
                    .when(insp, |d| {
                        d.min_h(crate::widgets::tokens::u(super::super::inspector::TOP_MIN))
                    })
                    .children(self.reamp_lamp(n, &id, cx))
                    .child(rack),
            );
        let vol = volume_db(&track).max(-60.0);
        let text = crate::views::ears::db_text(vol as f32);
        let rack_at = found.map(|f| f.0);
        // no rack (no insert, outside Mix), nothing to read: no meter rather than a dead one
        let meter = (rack_at.and_then(|k| self.mix.meters.get(k).cloned())).unwrap_or_default();
        let arm = self
            .track_arm(&track, i, crate::widgets::tokens::u(look::LAMP_H).into(), cx)
            .map(|a| a.r);
        let (mute, solo) = self.track_lamps(&track, ("jam-mix-mute", "jam-mix-solo"), ("Mute", "Solo"), i, cx);
        let pan = {
            let (me, t) = (cx.weak_entity(), track.clone());
            crate::widgets::knob::knob(
                self.hold_id("jam-mix-pan", n),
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
                self.hold_id("jam-fader", n),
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
                        .w(crate::widgets::tokens::u(40.))
                        .text_size(u(11.))
                        .text_color(rgb(pal().muted))
                        .child(pan_text(track.pan)),
                ),
            )
            // its place stays, so the strips' rows line up
            .child(match rack_at {
                Some(_) => peak.into_any_element(),
                None => div()
                    .h(crate::widgets::tokens::u(look::READOUT_H))
                    .flex_none()
                    .into_any_element(),
            })
            .child(
                fader_zone(look::FADER_YIELDS, FADER_H)
                    .mt(crate::widgets::tokens::u(CAP_CLEAR))
                    .child(level)
                    .child(scale(TOP_DB))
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
            .gap(crate::widgets::tokens::u(2.))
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
                            s.pick_plugin("", Some(at), e.position(), w, cx);
                        })),
                )
                .into_any_element();
        };
        line.child(
            lamp(("jam-ins", id), slot.label.clone(), "", !slot.bypass, look::LED_GREEN)
                .flex_none()
                .w(crate::widgets::tokens::u(12.))
                .h(crate::widgets::tokens::u(12.))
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
            .px(crate::widgets::tokens::u(2.))
            .child(icon("chevron-down", 12., rgb(pal().muted)))
            .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| s.insert_menu(at, e.position(), w, cx))),
        )
        .into_any_element()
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

    pub(super) fn slot_bypassed(&self, at: SlotAt) -> bool {
        (self.mix.racks.iter())
            .find(|r| r.id == at.strip)
            .and_then(|r| r.slots.get(at.slot))
            .is_some_and(|s| s.bypass)
    }
}

//! The bar under the timeline for the selected regions.
use super::bar::btn;
use super::keymap::Do;
use super::model::{Song, gain_ops, join_ops, split_ops};
use super::{JamView, MONO, keymap, lcd, lcd_bg, lcd_text, model, u};
use crate::jam_export::drag;
use crate::mixer::look::{line, tint};
use crate::palette::pal;
use gpui::{
    ClickEvent, Context, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, div, prelude::*, rgb,
};
use serde_json::Value;
use std::collections::BTreeSet;

/// Why no other track takes the selected regions.
pub(super) fn no_track_takes(s: &Song, sel: &BTreeSet<String>) -> &'static str {
    let picks = model::picked(s, sel);
    let midi = picks.iter().filter(|(t, _)| t.instrument).count();
    if midi == 0 {
        "No other audio track to take this: add one first."
    } else if midi == picks.len() {
        "No other instrument track to take this: add one first."
    } else {
        "Audio and MIDI regions can't go on one track: pick one kind."
    }
}

pub(super) type Step = fn(&Song, &BTreeSet<String>, f64) -> Vec<Value>;

impl JamView {
    /// The selection's tools on one row (Logic's region inspector): gain, fades, split, join, delete.
    #[allow(clippy::too_many_lines)] // the selection's tools on one row
    pub(super) fn render_region_bar(&self, s: &Song, cx: &mut Context<Self>) -> Option<crate::widgets::Scrollbar> {
        let tools = self.region_tools(s, false, cx)?;
        Some(crate::widgets::scroll(
            "jam-region-scroll",
            div()
                .id("jam-region-bar")
                .flex()
                .flex_none()
                .overflow_x_scroll()
                .bg(rgb(pal().panel))
                .child(tools),
        ))
    }

    /// The picked regions' values and actions: one row, or `stacked` (wrapped, in the inspector).
    #[allow(clippy::too_many_lines)] // the selection's tools
    pub(super) fn region_tools(&self, s: &Song, stacked: bool, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.read_only() {
            return None;
        }
        let picked = model::picked(s, &self.sel);
        let (first_t, first) = picked.first()?;
        let step = |id: &'static str, label: &'static str, tip: &str, f: Step| {
            btn(id, label, tip).on_click(cx.listener(move |this, _, _, cx| this.with_song(f, cx)))
        };
        // a value to drag, in a window like the display's
        let value = |f: lcd::Field, name: &'static str| {
            let inner = div()
                .flex()
                .flex_col()
                .items_center()
                .w(u(62.))
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(u(12.))
                        .line_height(u(16.))
                        .text_color(rgb(lcd_text()))
                        .child(f.text(self.lcd_value(f, s))),
                )
                .child(
                    div()
                        .text_size(u(9.))
                        .line_height(u(10.))
                        .text_color(tint(lcd_text(), 0.5))
                        .child(name),
                );
            div()
                .flex()
                .flex_none()
                .justify_center()
                .h(u(30.))
                .py(u(2.))
                .rounded(u(6.))
                .bg(rgb(lcd_bg()))
                .child(self.lcd_field(f, inner, cx))
        };
        let gap = || (!stacked).then(|| div().flex_none().w(u(1.)).h(u(22.)).bg(rgb(line())));
        // one region: its grip drags it out as a file (#1007's)
        let grip = match (&self.drag_out, &self.src, picked.len()) {
            (Some(out), Some(song), 1) => model::track_raw(song, &first_t.id).map(|track| {
                let r = drag::Region {
                    song: song.clone(),
                    track,
                    clip: first.raw.clone(),
                    heard: crate::jam_export::Heard::default(), // a region is the take itself
                };
                let bar = pf_core::jam::export::region(&r.song, &r.track, &r.clip).0;
                let label = format!(
                    "Drag the take by {} at {} out as a file",
                    first.by,
                    bar.rsplit(" - ").next().unwrap_or_default()
                );
                // the engine and the call run off the UI thread here: a drag's modal loop pauses neither
                drag::grip(out, "jam-grip", label, move |_| Some(r.clone()), false)
                    .bg(rgb(pal().row))
                    .rounded_sm()
            }),
            _ => None,
        };
        // one row that scrolls sideways when the pane is narrower: never a second row eating the lanes (#1321)
        // it shrinks as far as the bounce's words give way, then scrolls
        let tools = div()
            .flex()
            .min_w(u(0.))
            .whitespace_nowrap()
            .items_center()
            .gap(u(6.))
            .px_2()
            .py(u(4.))
            .when(stacked, |d| d.flex_wrap().w_full())
            .when(!stacked, |d| {
                d.child(
                    div()
                        .text_size(u(11.))
                        .text_color(rgb(pal().muted))
                        .child(if picked.len() == 1 {
                            format!("{} · {}", first_t.name, first.by)
                        } else {
                            format!("{} takes", picked.len())
                        }),
                )
            })
            .child(value(lcd::Field::Gain, "GAIN"))
            .child(step(
                "jam-gain-0",
                "0 dB",
                &format!(
                    "Gain back to 0 dB ({}; {}: 1 dB)",
                    keymap::tip(cx, "up", Do::GainUp),
                    keymap::tip(cx, "down", Do::GainDown)
                ),
                |s, sel, _| gain_ops(s, sel, None),
            ))
            .child(value(lcd::Field::FadeIn, "FADE IN"))
            .child(value(lcd::Field::FadeOut, "FADE OUT"))
            .children(gap())
            .child(step(
                "jam-split",
                "Split",
                &keymap::tip(cx, "Split at the playhead", Do::Split),
                split_ops,
            ))
            .child(step(
                "jam-join",
                "Join",
                &keymap::tip(cx, "Join with the next part", Do::Join),
                |s, sel, _| join_ops(s, sel),
            ))
            .children(
                (picked.len() == 1)
                    .then(|| self.rebounce_button(first_t, first, cx))
                    .flatten(),
            )
            .children((picked.len() == 1).then(|| self.bounce_state(first, cx)).flatten())
            .children((picked.len() == 1).then(|| self.wet_dry(first, cx)).flatten())
            .child(
                btn("jam-copy", "Copy", &keymap::tip(cx, "Copy", Do::Copy))
                    .on_click(cx.listener(|s, _, _, cx| s.copy(cx))),
            )
            .child({
                let why = (model::onto(s, &self.sel, false).is_empty()).then(|| no_track_takes(s, &self.sel));
                let tip = why.unwrap_or("Move or copy to another track");
                btn("jam-to-track", "To track…", tip)
                    .debug_selector(|| "jam-to-track".into())
                    .when(why.is_some(), |d| d.opacity(0.4).aria_disabled(true))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        if let Some(why) = why {
                            s.status = Some(why.to_owned());
                            return cx.notify();
                        }
                        let items = s.track_subs(cx);
                        s.open_menu("To track", e.position(), items, w, cx);
                    }))
            })
            .when(!self.copied.is_empty(), |d| {
                d.child(
                    btn(
                        "jam-paste",
                        "Paste",
                        &keymap::tip(cx, "Paste at the playhead", Do::Paste),
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.paste(cx))),
                )
            })
            .children(grip)
            .child(
                btn("jam-delete", "Delete…", &keymap::tip(cx, "Delete", Do::Delete))
                    .text_color(rgb(pal().error))
                    .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
            );
        Some(tools)
    }
}

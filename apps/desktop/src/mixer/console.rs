//! The console: the strips' row, To call pinned at its right, and the sizes they share.

use super::{MixerWindow, Open, lamp, look, pick, pinned_foot, sends, strip};
use crate::palette::{AMBER, pal};
use crate::widgets::chip::chip;
use crate::widgets::fader;
use crate::widgets::strip::readout_color;
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled, Window, div, px,
    rgb,
};
use pf_core::MixerCommand;
use std::time::Instant;

/// A fader this tall still has 0, −12, −24 and −∞ clear of each other on the longest scale (+18).
pub(super) const SHORTEST: f32 = 80.0;

/// The longest: past it a tall window shows more slots.
pub(super) const TALLEST: f32 = 2.0 * fader::FADER_H;

/// The strips' rows need this much height with the faders at their shortest: a shorter window scrolls up and down.
pub(super) const ROWS_MIN: f32 = 440.0;

/// The same for compact strips: their surface is short (640x440 shows it whole).
pub(super) const ROWS_COMPACT: f32 = 270.0;

/// The strip pinned at the right ("To call", "You hear"): its frame, colour bar and title.
pub(super) fn pinned(id: &'static str, title: &'static str, bar: (u32, u32)) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(title)
        .debug_selector(move || title.into())
        .w(gpui::rems(crate::widgets::strip::WIDTH / 16.))
        .flex_none()
        .m_2() // the lane's padding, so it lines up with the strips
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .pt_2()
        .pb_1() // the strips' bottom padding, so the foot rows line up
        .rounded(crate::widgets::tokens::u(10.))
        .bg(crate::widgets::strip::card_fill())
        .border_1()
        .border_color(rgb(look::line()))
        .shadow(vec![look::shadow(
            4.,
            12.,
            if look::light() { 0.2 } else { 0.35 },
            false,
        )])
        .child(
            crate::widgets::strip::top_bar(gpui::linear_gradient(
                90.,
                gpui::linear_color_stop(rgb(bar.0), 0.),
                gpui::linear_color_stop(rgb(bar.1), 1.),
            ))
            .mt(crate::widgets::tokens::u(-8.))
            .mx(crate::widgets::tokens::u(-8.))
            .mb(crate::widgets::tokens::u(4.)),
        )
        .child(
            div()
                .text_size(gpui::rems(13. / 16.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title),
        )
}

pub(super) fn track_chip(name: &'static str, strips: usize) -> impl IntoElement {
    div()
        .px_1()
        .rounded(crate::widgets::tokens::u(6.))
        .text_size(gpui::rems(11. / 16.))
        .bg(rgb(if strips > 0 { pal().row } else { pal().bg }))
        .text_color(rgb(if strips > 0 { pal().text } else { pal().muted }))
        .child(format!("{name} · {strips}"))
}

/// The console under the header: the lane and the pinned strip, as tall as the window (the faders shrinking to fit),
/// never below what the strips need (then it scrolls). `open`: with a slot's menu or picker, it grows past the window
/// instead.
pub(super) fn console(
    open: bool,
    compact: bool,
    lane: crate::widgets::Scrollbar,
    pinned: gpui::Stateful<gpui::Div>,
) -> crate::widgets::Scrollbar {
    let rows = div()
        .id("rows")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .child(
            div()
                .when(!open, |d| d.h_full().flex_none())
                .when(open, |d| d.flex_grow(1.).flex_shrink_0())
                .min_h(crate::widgets::tokens::u(if compact { ROWS_COMPACT } else { ROWS_MIN }))
                .flex()
                .child(lane)
                .child(pinned),
        );
    crate::widgets::scroll("rows-bar", rows)
}

/// The lane of strips: every one as tall as the tallest, so tops and rows line up.
pub(super) fn lane(compact: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id("lane")
        .flex_1()
        .min_w(px(0.))
        .flex()
        .items_stretch()
        .gap(crate::widgets::tokens::u(if compact { 4. } else { 6. }))
        .p_2()
}

impl MixerWindow {
    /// A slot's menu or plug-in list is open in a window too short to show the racks (it was opened from a strip's
    /// settings): the strip grows to show its rack. The menu and list themselves lie over the console.
    pub(super) fn grows(&self, window: &Window) -> bool {
        matches!(self.open, Some(Open::Actions(_) | Open::Picker(_))) && self.fit(window).0 <= 2
    }

    /// The top of the strips' scale: +6 dB, or +18 with a Low latency strip.
    pub(super) fn scale_top(&self) -> f64 {
        self.vm.strips.first().map_or(6.0, |s| f64::from(s.fader_max_db))
    }

    /// Every fader's height in this window, so strips with more rows don't get shorter faders than their neighbours.
    pub(super) fn fader_height(&self, window: &Window) -> f32 {
        // a rack opened past what fits: the console grows past the window and scrolls instead
        if self.grows(window) {
            return fader::FADER_H;
        }
        // the window less everything else a strip shows. Never so short that the scale loses a number that matters.
        let rest = self.fit(window).1;
        (f32::from(window.viewport_size().height) / strip::zoom(window) - rest).clamp(SHORTEST, TALLEST)
    }

    /// The empty slots each rack shows past its own, in a window taller than the longest fader takes.
    pub(super) fn spare_slots(&self, window: &Window) -> usize {
        let (shown, rest) = self.fit(window);
        let z = strip::zoom(window);
        let spare = f32::from(window.viewport_size().height) - rest * z - TALLEST;
        // the rack is the third row ([`strip::fit_rows`])
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // whole slots of a window's height
        let slots = (spare / (strip::SLOT_H * z)).max(0.) as usize;
        if shown < 3 { 0 } else { slots }
    }

    #[allow(clippy::too_many_lines)] // one strip's element tree
    pub(super) fn render_master(
        &self,
        height: f32,
        compact: bool,
        help: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let this = &cx.weak_entity();
        let m = &self.vm.master;
        let now = Instant::now();
        let (peak, tone) = self.master.readout();
        // the strips' scale with To call's own +6 as its top, so every 0 is level
        let top = self.scale_top();
        let content = pick::output(&self.vm);
        self.out_picker.update(cx, |p, _| p.set(content));
        pinned("master", "To call", (pal().accent, look::LED_LISTEN))
            .child(
                div()
                    .flex_none()
                    .text_size(gpui::rems(10. / 16.))
                    .text_color(rgb(pal().muted))
                    .child("You hear on"),
            )
            .child(div().flex_none().child(self.out_picker.clone()))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_color(rgb(pal().muted))
                            .text_size(gpui::rems(11. / 16.))
                            .when(!help, gpui::Styled::hidden) // the notes fold away with the strips' rows
                            .child(m.protect_text.clone()),
                    )
                    // a quiet warning, as the dropouts chip
                    .children(self.loss.clone().map(|hint| {
                        chip("packet-loss", hint.clone(), hint)
                            .role(Role::Status)
                            .text_color(rgb(look::ink(AMBER)))
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .when(!help, gpui::Styled::hidden)
                            .child(track_chip("Voice track", m.voice_strips))
                            .child(track_chip("Instrument track", m.instrument_strips)),
                    )
                    .child(
                        div()
                            .text_color(rgb(pal().muted))
                            .text_size(gpui::rems(11. / 16.))
                            .when(!help, gpui::Styled::hidden)
                            .child(m.fader_note.clone()),
                    ),
            )
            .child(
                div()
                    .h(gpui::rems(look::READOUT_H / 16.))
                    .flex_none()
                    .text_color(rgb(readout_color(tone)))
                    .child(peak),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .debug_selector(|| "fader-master".into())
                    .gap(crate::widgets::tokens::u(look::FADER_GAP))
                    .h(crate::widgets::tokens::u(height))
                    .child(fader::scale(fader::Travel { top, limit: 6.0 }))
                    .child(look::meter(
                        "master-meter",
                        "To call level".into(),
                        self.master.now_db,
                        self.master.held_db,
                        self.master.clipping(now),
                        top,
                        look::METER_W,
                        height,
                    ))
                    // Protect's gain reduction, hanging from the top: its full height is 24 dB
                    .child(
                        div()
                            .id("protect-reduction")
                            .role(Role::Meter)
                            .aria_label("Protect gain reduction")
                            .aria_numeric_value(f64::from(self.reduction))
                            .w(crate::widgets::tokens::u(6.))
                            .h_full()
                            .rounded(crate::widgets::tokens::u(3.))
                            .overflow_hidden()
                            .bg(rgb(look::well_color()))
                            .child(
                                div()
                                    .w_full()
                                    .h(gpui::relative((-self.reduction / 24.0).clamp(0.0, 1.0)))
                                    .bg(rgb(AMBER)),
                            ),
                    ),
            )
            .child(
                pinned_foot(compact)
                    .child({
                        let muted = self.friends.call.muted || self.friends.call.deafened;
                        lamp("call-mute", "Mute to call".into(), "Mute", muted, look::LED_AMBER)
                            .flex_none()
                            .on_click(cx.listener(|m, _, _, _| m.toggle_call_mute()))
                    })
                    .child(
                        lamp(
                            "protect",
                            "Protect from clipping".into(),
                            "Protect",
                            m.protect,
                            look::LED_GREEN,
                        )
                        .flex_none()
                        .when(compact, |d| d.h(crate::widgets::tokens::u(look::TAG_H))) // two full lamps spill past a compact foot
                        .on_click(sends(this, MixerCommand::Protect(!m.protect))),
                    ),
            )
    }
}

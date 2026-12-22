//! Above the strips: the views, Scenes and Rescan, what's wrong, and the question before a strip goes.

use super::{MixerWindow, engine_problem, look};
use crate::palette::{AMBER, pal};
use crate::widgets::a11y::disclosure;
use crate::widgets::chip::{chip, picked_chip};
use gpui::{
    App, Context, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled, Window,
    div, px, rgb,
};
use pf_core::{MixerCommand, StripId};

/// A line that wraps, two at most, with the whole of it in its tooltip: a driver's error can be very long.
pub(super) fn problem_line(id: impl Into<gpui::ElementId>, text: String, color: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(|| "problem-line".into())
        .role(Role::Status)
        .aria_label(text.clone())
        .min_w(px(0.))
        .w_full()
        .line_clamp(2)
        .text_color(rgb(color))
        .child(text.clone())
        .tooltip(crate::widgets::tooltip::tip(text))
}

impl MixerWindow {
    /// How many plug-ins strip `id` holds.
    pub(crate) fn plug_ins(&self, id: StripId) -> usize {
        let strip = self.vm.strips.iter().find(|s| s.id == id);
        strip.map_or(0, |s| s.slots.iter().filter(|s| s.name.is_some()).count())
    }

    /// "Remove input 2 and its 3 plug-ins?", while that waits for a yes.
    pub(super) fn ask_removing(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let id = self.removing?;
        let n = self.vm.strips.iter().find(|s| s.id == id)?.number;
        let count = self.plug_ins(id);
        let them = if count == 1 {
            "its plug-in".to_owned()
        } else {
            format!("its {count} plug-ins")
        };
        let answer = move |m: &mut Self, yes: bool, cx: &mut Context<Self>| {
            m.removing = None;
            if yes {
                m.send(MixerCommand::Remove(id));
            }
            cx.notify();
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(format!("Input {n} goes, with {them} and their settings."))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        crate::widgets::button::quiet("remove-no", "Keep it")
                            .debug_selector(|| "remove-no".into())
                            .on_click(cx.listener(move |m, _, _, cx| answer(m, false, cx))),
                    )
                    .child(
                        crate::widgets::button::button("remove-yes", "Remove input")
                            .debug_selector(|| "remove-yes".into())
                            .on_click(cx.listener(move |m, _, _, cx| answer(m, true, cx))),
                    ),
            )
            .into_any_element();
        let this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |m, cx| answer(m, false, cx)).ok();
        };
        let title = format!("Remove input {n}?").into();
        Some(crate::widgets::modal::modal(title, body, &self.asked_focus, close))
    }

    /// The header: Inputs and Friends, Scenes and Rescan; under them, what's wrong, each on a line of its own.
    pub(super) fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .pt_2()
            .child(self.render_tabs(cx))
            .children(self.moved.clone().map(|t| {
                div()
                    .id("moved")
                    .role(Role::Status)
                    .text_color(rgb(pal().muted))
                    // a long one must not push Scenes and Rescan off the window
                    .min_w(px(0.))
                    .truncate()
                    .child(t)
            }))
            .children((self.drops.0 > self.drops.2).then(|| {
                let n = self.drops.0 - self.drops.2;
                let s = if n == 1 { "" } else { "s" };
                chip(
                    "dropouts",
                    format!(
                        "{n} audio dropout{s}: the device missed its deadline (a larger buffer may help). Tap to clear"
                    ),
                    format!("{n} dropout{s}"),
                )
                .text_color(rgb(look::ink(AMBER)))
                .on_click(cx.listener(|m, _, _, cx| {
                    m.drops.2 = m.drops.0;
                    cx.notify();
                }))
            }))
            .child(div().flex_1())
            .child(disclosure(
                picked_chip("scenes", "Scenes".into(), "Scenes".into(), self.scenes.is_some()),
                self.scenes.is_some(),
                {
                    let this = this.clone();
                    move |_, cx| {
                        this.update(cx, MixerWindow::toggle_scenes).ok();
                    }
                },
            ))
            .child(
                chip(
                    "rescan",
                    "Rescan devices and plug-ins".into(),
                    if self.scanning { "Scanning…" } else { "Rescan" }.into(),
                )
                .aria_disabled(self.scanning)
                .on_click(cx.listener(|m, _, _, cx| m.rescan(cx))),
            );
        // friends and Hear fell back to the strips' device (the Friends view says it by its Output)
        let fell_back = self.vm.output_problem.clone().filter(|_| !self.friends_view);
        let said = (self.vm.devices_text.clone().map(|t| (t, pal().muted)).into_iter())
            .chain(fell_back.map(|t| (t, look::ink(AMBER))))
            .enumerate()
            .map(|(i, (text, color))| problem_line(("header-said", i), text, color).px_2());
        div()
            .flex()
            .flex_col()
            .child(row)
            .children(
                self.vm
                    .engine_problem
                    .clone()
                    .map(|p| engine_problem(p, self.engine.client().is_some(), &this).px_2()),
            )
            .children(said)
    }
}

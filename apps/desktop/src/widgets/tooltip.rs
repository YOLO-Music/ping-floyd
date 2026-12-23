//! A styled tooltip (the dock's, the bars'), not the OS's.
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyView, App, AppContext as _, Context, Global, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    RenderOnce, SharedString, Styled as _, WeakEntity, Window, div, rgb,
};

use super::motion::{Enter, Motion as _, T_2};
use super::tokens as t;
use crate::palette::current as pal;

/// The words, whether they sit over the control (the dock's), and when the tooltip came due.
struct Tip(SharedString, bool, Instant);

/// gpui's wait before a tooltip shows.
const DELAY: Duration = Duration::from_millis(500);

/// When the newest dialog first showed.
struct Covered(Instant);
impl Global for Covered {}

/// A child of anything that covers the window (a scrim, the settings page): a tooltip from behind never shows over it.
#[derive(IntoElement)]
pub struct Covers;

impl RenderOnce for Covers {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let since = window.use_keyed_state("covers", cx, |_, cx| cx.background_executor().now());
        let since = *since.read(cx);
        if cx.try_global::<Covered>().is_none_or(|c| c.0 < since) {
            cx.set_global(Covered(since));
        }
        div()
    }
}

/// One due before the dialog showed, or so soon after that the pointer was on its owner already (gpui checks only
/// the owner's place, not what is over it).
fn behind_a_dialog(born: Instant, cx: &App) -> bool {
    cx.try_global::<Covered>().is_some_and(|c| born < c.0 + DELAY)
}

/// The menu opened last: no tooltip shows while it is up (its button is still under the pointer).
pub(super) struct OpenedMenu(pub(super) WeakEntity<super::Menu>);
impl Global for OpenedMenu {}

fn under_a_menu(cx: &App) -> bool {
    (cx.try_global::<OpenedMenu>()).is_some_and(|m| m.0.upgrade().is_some())
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if under_a_menu(cx) || behind_a_dialog(self.2, cx) {
            return div().into_any_element();
        }
        div()
            .id("tip")
            // shortcut: GPUI places a tooltip by the pointer, so "above the control" is a lift off the pointer
            .when(self.1, |d| d.relative().top(t::u(-58.)))
            .px(t::S_2)
            .py(t::S_1)
            .max_w(t::u(280.))
            .rounded(t::R_SM)
            // today's `.call-btn::after` is on `--panel` (our `deep`)
            .bg(rgb(if self.1 { pal().deep } else { pal().panel }))
            .shadow(t::elev_2())
            .text_color(rgb(pal().text))
            .text_size(t::FS_SM)
            .child(self.0.clone())
            // the dock's rises 4 px on `--ease` (`.call-btn::after`)
            .enter(if self.1 { Enter::Slide(4.) } else { Enter::RISE }, T_2)
            .into_any_element()
    }
}

/// For `.tooltip(tip("..."))`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        cx.new(|cx| Tip(text.clone(), false, cx.background_executor().now()))
            .into()
    }
}

/// The dock's (today's `.call-btn::after`): over the button; give it [`DOCK_DELAY`].
pub fn tip_above(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        cx.new(|cx| Tip(text.clone(), true, cx.background_executor().now()))
            .into()
    }
}

/// Today's `transition-delay` on the dock's tooltips.
pub const DOCK_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_tooltip_from_behind_a_dialog_stays_hidden(cx: &mut gpui::TestAppContext) {
        let now = |cx: &mut gpui::TestAppContext| cx.executor().now();
        let early = now(cx);
        cx.executor().advance_clock(Duration::from_millis(100));
        let shown = now(cx);
        cx.update(|cx| cx.set_global(Covered(shown)));
        // already up, or waiting when the dialog came
        assert!(cx.read(|cx| behind_a_dialog(early, cx)));
        cx.executor().advance_clock(Duration::from_millis(400));
        let waiting = now(cx);
        assert!(cx.read(|cx| behind_a_dialog(waiting, cx)));
        // over one of the dialog's own controls
        cx.executor().advance_clock(DELAY);
        let inside = now(cx);
        assert!(!cx.read(|cx| behind_a_dialog(inside, cx)));
    }

    #[gpui::test]
    fn tooltips_are_off_only_while_a_menu_is_up(cx: &mut gpui::TestAppContext) {
        assert!(!cx.read(under_a_menu));
        let menu = cx.new(|cx| super::super::Menu::new("Test", Vec::new(), |_, _| {}, cx));
        assert!(cx.read(under_a_menu));
        cx.update(|_| drop(menu));
        cx.run_until_parked();
        assert!(!cx.read(under_a_menu));
    }
}

//! A styled tooltip (the dock's, the bars'), not the OS's.
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyView, App, AppContext as _, Context, Global, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, WeakEntity, Window, div, rgb,
};

use super::motion::{Enter, Motion as _, T_2};
use super::tokens as t;
use crate::palette::current as pal;

struct Tip(SharedString, bool);

/// The menu opened last: no tooltip shows while it is up (its button is still under the pointer).
pub(super) struct OpenedMenu(pub(super) WeakEntity<super::Menu>);
impl Global for OpenedMenu {}

fn under_a_menu(cx: &App) -> bool {
    (cx.try_global::<OpenedMenu>()).is_some_and(|m| m.0.upgrade().is_some())
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if under_a_menu(cx) {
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
            .bg(rgb(pal().panel))
            .shadow(t::elev_2())
            .text_color(rgb(pal().text))
            .text_size(t::FS_SM)
            .child(self.0.clone())
            .enter(Enter::RISE, T_2)
            .into_any_element()
    }
}

/// For `.tooltip(tip("..."))`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone(), false)).into()
}

/// The dock's (today's `.call-btn::after`): over the button; give it [`DOCK_DELAY`].
pub fn tip_above(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone(), true)).into()
}

/// Today's `transition-delay` on the dock's tooltips.
pub const DOCK_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

#[cfg(test)]
mod tests {
    use super::*;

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

//! A styled tooltip (the dock's, the bars'), not the OS's.
use gpui::{
    AnyView, App, AppContext as _, Context, Global, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, WeakEntity, Window, div, rgb,
};

use super::motion::{Enter, Motion as _, T_2};
use super::tokens as t;
use crate::palette::current as pal;

struct Tip(SharedString);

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
            .px(t::u(10.))
            .py(t::u(6.))
            .max_w(t::u(280.))
            .rounded(t::R_MD)
            .bg(rgb(pal().float))
            .shadow(t::elev_2())
            .text_color(rgb(pal().text_2))
            .text_size(t::FS_SM)
            .child(self.0.clone())
            .enter(Enter::FADE, T_2)
            .into_any_element()
    }
}

/// For `.tooltip(tip("..."))`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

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

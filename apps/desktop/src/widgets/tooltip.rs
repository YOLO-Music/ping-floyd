//! A styled tooltip (the dock's, the bars'), not the OS's.
use gpui::{
    AnyView, App, AppContext as _, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window,
    div, rgb,
};

use crate::palette::current as pal;

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(pal().panel))
            .text_color(rgb(pal().text))
            .text_xs()
            .child(self.0.clone())
    }
}

/// For `.tooltip(tip("..."))`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

//! A dialog over a scrim: a title, a close button and a scrolling body. Escape or a click outside closes it.
use std::rc::Rc;

use gpui::{
    AnyElement, App, FocusHandle, InteractiveElement as _, IntoElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, rgb, rgba,
};

use crate::palette::current as pal;

/// The scrim and the dialog card on it; `close` runs for the close button, Escape and a click outside.
pub fn modal(
    title: SharedString,
    body: AnyElement,
    focus: &FocusHandle,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let close = Rc::new(close);
    let (esc, x, outside) = (close.clone(), close.clone(), close);
    let card = div()
        .id("dialog")
        .role(Role::Dialog)
        .aria_label(title.clone())
        .track_focus(focus)
        .on_key_down(move |e, w, cx| {
            if e.keystroke.key == "escape" {
                esc(w, cx);
                cx.stop_propagation();
            }
        })
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .w(gpui::rems(440. / 16.))
        .max_h(gpui::relative(0.9))
        .p(gpui::rems(24. / 16.))
        .rounded(gpui::rems(12. / 16.))
        .bg(rgb(pal().deep))
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .child(div().flex_1().text_size(gpui::rems(18. / 16.)).child(title))
                .child(
                    div()
                        .id("dialog-x")
                        .role(Role::Button)
                        .aria_label("Close")
                        .focusable()
                        .tab_stop(true)
                        .px_2()
                        .child(crate::widgets::icon("x", 14., gpui::rgb(pal().muted)))
                        .on_click(move |_, w, cx| x(w, cx)),
                ),
        )
        .child(crate::widgets::scroll(
            "dialog-bar",
            div()
                .id("dialog-body")
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .child(body),
        ));
    div()
        .id("scrim")
        .absolute()
        .inset_0()
        .occlude()
        .bg(rgba(0x0000_0099))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(gpui::MouseButton::Left, move |_, w, cx| outside(w, cx))
        .child(card)
        .into_any_element()
}

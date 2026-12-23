//! A dialog over a scrim: a title, a close button and a scrolling body. Escape closes it, and a click outside when its
//! owner says so.
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, FocusHandle, InteractiveElement as _, IntoElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, rgb, rgba,
};

use super::button::{danger, icon_btn, quiet};
use super::motion::{Enter, Motion as _, T_3};
use super::tokens as t;
use super::tooltip::Covers;
use crate::palette::current as pal;

/// The dim layer behind a dialog: the card sits in its middle and the room under it takes no input.
pub fn scrim() -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(dim()) // dialog::backdrop
        .child(Covers)
}

fn dim() -> gpui::Rgba {
    rgba(0x0000_00b3)
}

/// [`scrim`] that comes and goes like today's `::backdrop`: only the dim layer fades, so the card on it keeps its own
/// opacity (a fade on the whole layer would multiply the two). Going out it lets the pointer through.
pub fn fading_scrim(id: &'static str, closing: bool) -> gpui::Stateful<gpui::Div> {
    let dimmer = div()
        .id("dim")
        .absolute()
        .inset_0()
        .bg(dim())
        .enter(Enter::Dim, T_3)
        .leaving(closing);
    div()
        .id(id)
        .absolute()
        .inset_0()
        .when(!closing, gpui::InteractiveElement::occlude)
        .flex()
        .items_center()
        .justify_center()
        .child(dimmer)
        .child(Covers)
}

/// A dialog's card, `width` pixels at 100% zoom: add its rows as children.
pub fn card(width: f32) -> gpui::Div {
    div()
        .w(gpui::rems(width / 16.))
        .p(t::S_5)
        .rounded(t::R_LG)
        .bg(rgb(pal().bg))
        .shadow(t::elev_3())
        .text_color(rgb(pal().text))
        .flex()
        .flex_col()
        .gap_3()
}

/// The scrim and the dialog card on it; `close` runs for the close button, Escape and, with `outside`, a click outside
/// (not over something typed, which it would lose).
pub fn modal(
    // the title and, under it, today's `.dialog-sub`
    (title, sub): (SharedString, Option<SharedString>),
    body: AnyElement,
    focus: &FocusHandle,
    width: f32,
    outside: bool,
    closing: bool,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let close = Rc::new(close);
    let (esc, x, away) = (close.clone(), close.clone(), close);
    let card = card(width)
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
        .max_h(gpui::relative(0.9))
        .child(
            // today's .dialog-head: the × sits out in the card's padding
            div()
                .flex()
                .map(|d| {
                    if sub.is_some() {
                        d.items_start()
                    } else {
                        d.items_center()
                    }
                })
                .gap(t::S_3)
                .mt(t::u(-6.))
                .mr(t::u(-8.))
                .mb(t::S_1)
                .child(
                    div()
                        .flex_1()
                        .min_w(gpui::px(0.)) // a long subtitle wraps
                        .child(
                            div()
                                .text_size(t::FS_XL)
                                .line_height(gpui::relative(t::LH_TIGHT))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(crate::widgets::lettering::spaced(title, -0.01)),
                        )
                        // today's `.dialog-sub`
                        .children(sub.map(|s| {
                            div()
                                .mt(t::u(2.))
                                .text_size(t::FS_MD)
                                .text_color(rgb(pal().muted))
                                .child(s)
                        })),
                )
                .child(
                    icon_btn("dialog-x", "x", "Close", None)
                        .focus_visible(crate::widgets::a11y::inside)
                        .on_click(move |_, w, cx| x(w, cx)),
                ),
        )
        .child(crate::widgets::scroll(
            "dialog-bar",
            div()
                .id("dialog-body")
                .overflow_y_scroll()
                // the scrollbar lives in the card's padding, not over the rows' right ends
                .mr(gpui::rems(-12. / 16.))
                .pr_3()
                // and a field's focus ring, 4 px off its box, is not clipped
                .ml(gpui::rems(-4. / 16.))
                .pl(gpui::rems(4. / 16.))
                .my(gpui::rems(-4. / 16.))
                .py(gpui::rems(4. / 16.))
                .flex()
                .flex_col()
                .gap_2()
                .child(body),
        ));
    let card = card.enter(Enter::RISE, T_3).leaving(closing);
    fading_scrim("scrim", closing)
        .on_mouse_down(gpui::MouseButton::Left, move |_, w, cx| {
            if outside {
                away(w, cx);
            }
        })
        .child(card)
        .into_any_element()
}

/// The one "are you sure?" (#1452): Cancel (or Escape), then the action. A click outside leaves it up.
pub fn question(
    text: SharedString,
    no: &'static str,
    yes: impl Into<Option<&'static str>>,
    red: bool,
    focus: &FocusHandle,
    closing: bool,
    answer: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let answer = Rc::new(answer);
    let (esc, cancel) = (answer.clone(), answer.clone());
    fading_scrim("confirm", closing)
        .role(Role::AlertDialog)
        .aria_label(text.clone())
        .track_focus(focus)
        .on_key_down(move |e, w, cx| {
            if e.keystroke.key == "escape" {
                esc(false, w, cx);
                cx.stop_propagation();
            }
        })
        .child(
            card(400.)
                .id("confirm-card")
                .enter(Enter::RISE, T_3)
                .leaving(closing)
                // untrusted names arrive as plain text children
                .child(text)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        // today's 20 px over the buttons (the card's gap is 12)
                        .mt(t::S_2)
                        .child(
                            quiet("confirm-no", no)
                                .debug_selector(|| "confirm-no".into())
                                .on_click(move |_, w, cx| cancel(false, w, cx)),
                        )
                        // none when it can't be done just now (only Cancel)
                        .children(yes.into().map(|yes| {
                            let button = if red { danger } else { quiet };
                            button("confirm-yes", yes)
                                .debug_selector(|| "confirm-yes".into())
                                .on_click(move |_, w, cx| answer(true, w, cx))
                        })),
                ),
        )
        .into_any_element()
}

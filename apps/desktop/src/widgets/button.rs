//! The app's buttons: the main action, the quiet one, their small size, and the icon buttons.
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled, Transformation, div, percentage, rgb, rgba,
};

use super::a11y::focus_ring;
use super::icon;
use super::lamp::lamp_look;
use super::motion::{Eased, Motion as _};
use super::tokens as t;
use crate::mixer::look::{self, LED_AMBER, ink};
use crate::palette::{RED, brightness, current as pal};
use gpui::prelude::FluentBuilder as _;

/// A labelled button a screen reader can find and press: today's `button` (the accent).
pub fn button(id: &'static str, label: &'static str) -> Eased {
    filled(id, label, pal().accent, pal().on_accent)
}

/// The go-ahead (`.update button`, a voice card's Join): the green fill, white 600.
pub fn go(id: &'static str, label: &'static str) -> Eased {
    let p = pal();
    filled(id, label, p.green_fill, p.on_accent).font_weight(gpui::FontWeight::SEMIBOLD)
}

/// A button that is not the main action (`.btn-secondary`).
pub fn quiet(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>) -> Eased {
    pick(id, label, false)
}

/// The quietest button (`.btn-ghost`): no fill until the pointer is on it, for what sits under the main action.
pub fn ghost(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>) -> Eased {
    let p = pal();
    filled(id, label, p.secondary, p.muted)
        .bg(gpui::transparent_black())
        .hover_ease(move |s| s.bg(rgba(p.line_2)).text_color(rgb(p.text)))
}

/// One of a set: the accent when picked, under the pointer too; [`quiet`] otherwise.
pub fn pick(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>, on: bool) -> Eased {
    let p = pal();
    filled(id, label, if on { p.accent } else { p.secondary }, p.on_accent)
}

/// The button that deletes or ends something (`.btn-danger`).
pub fn danger(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>) -> Eased {
    filled(id, label, pal().red, pal().on_accent)
}

/// today's `button`: padding 8 12, radius 6, `filter: brightness(1.1)` under the pointer.
fn filled(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>, fill: u32, ink: u32) -> Eased {
    let label = label.into();
    focus_ring(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .focusable()
            .tab_stop(true)
            .px(t::S_3)
            .py(t::S_2)
            .text_center() // a stretched button's words sit in its middle
            .rounded(t::R_SM)
            .text_color(rgb(ink)),
    )
    .child(label)
    .cursor_pointer()
    .bg(rgb(fill))
    .hover_ease(move |s| s.bg(rgb(brightness(fill, 1.1))))
}

/// `.discord-btn`: Discord's blurple with its mark, 44 px.
pub fn discord(id: &'static str, label: &'static str) -> Eased {
    let p = pal();
    focus_ring(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .focusable()
            .tab_stop(true)
            .flex()
            .items_center()
            .justify_center()
            .gap(t::u(10.))
            .min_h(t::u(44.))
            .px(t::S_3)
            .rounded(t::R_SM)
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(rgb(p.on_accent)),
    )
    .child(icon("discord", 22., rgb(p.on_accent)))
    .child(label)
    .cursor_pointer()
    .bg(rgb(p.discord))
    .hover_ease(move |s| s.bg(rgb(p.accent_hover)))
}

/// `.spinner`: a turning arc while something is on its way; still with reduced motion. It asks for frames only while drawn.
pub fn spinner(px: f32, color: u32, still: bool) -> gpui::AnyElement {
    let arc = icon("loader-circle", px, rgb(color));
    if still {
        return arc.into_any_element();
    }
    let turn = Animation::new(Duration::from_millis(800)).repeat();
    arc.with_animation("spin", turn, |s, v| {
        s.with_transformation(Transformation::rotate(percentage(v)))
    })
    .into_any_element()
}

/// The small size of `button` and `quiet`, for toolbar rows: `small(quiet(..))`.
pub fn small<E: Styled>(e: E) -> E {
    e.h(gpui::rems(22. / 16.))
        .px_2()
        .py_0()
        .flex()
        .items_center()
        .text_size(gpui::rems(11. / 16.))
}

/// A toolbar's icon button: the lamp's face with an icon, lit in `lit` while `on`. `label` is its name.
pub fn tool_btn(
    id: impl Into<gpui::ElementId>,
    name: &'static str,
    label: &str,
    on: bool,
    lit: u32,
) -> crate::widgets::motion::Eased {
    let color = if on { look::lamp_text(lit) } else { pal().text };
    let b = focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(gpui::SharedString::from(label.to_owned()))
        .focusable()
        .tab_stop(true);
    lamp_look(b, on, lit)
        .flex_none()
        .w(gpui::rems(30. / 16.))
        .h(gpui::rems(26. / 16.))
        .child(icon(name, 16., rgb(color)))
}

/// Record: a red dot; pressed, a red key with a white square that blinks (today's `.jam-rec`).
pub fn record_key(id: &'static str, tip: &str, on: bool, lit: bool, red: u32) -> crate::widgets::motion::Eased {
    let p = crate::palette::pal();
    let dot = div().map(|d| {
        if on {
            d.size(gpui::rems(10. / 16.))
                .rounded(crate::widgets::tokens::R_2XS)
                .bg(rgb(p.knob))
                .opacity(if lit { 1. } else { 0.2 })
        } else {
            d.size(gpui::rems(12. / 16.)).rounded_full().bg(rgb(red))
        }
    });
    let key = focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(gpui::SharedString::from(tip.to_owned()))
        .focusable()
        .tab_stop(true);
    lamp_look(key, on, red)
        .selected_ease(on, move |s| {
            s.bg(rgb(p.red_pressed))
                .border_color(gpui::transparent_black())
                .shadow(vec![look::glow(red, 12., 0.4)])
        })
        .flex_none()
        .w(gpui::rems(30. / 16.))
        .h(gpui::rems(26. / 16.))
        .child(dot)
}

/// [`tool_btn`] with words for an icon: an action on a toolbar, `w` rems-of-16 wide.
pub fn tool_text(
    id: impl Into<gpui::ElementId>,
    text: &'static str,
    label: &str,
    w: f32,
) -> crate::widgets::motion::Eased {
    let b = focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(gpui::SharedString::from(label.to_owned()))
        .focusable()
        .tab_stop(true);
    lamp_look(b, false, pal().accent)
        .flex_none()
        .w(gpui::rems(w / 16.))
        .h(gpui::rems(22. / 16.))
        .text_color(rgb(pal().text))
        .child(text)
}

/// A quiet text link that is a button for the keyboard and screen readers.
pub fn link(id: &'static str, text: &'static str) -> gpui::Stateful<gpui::Div> {
    crate::widgets::a11y::focus_ring(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(text)
            .focusable()
            .tab_stop(true)
            .text_color(rgb(pal().link))
            .cursor_pointer()
            .font_weight(crate::widgets::tokens::MEDIUM)
            .hover(gpui::Styled::underline)
            .child(text),
    )
}

/// One entry of the section list (`.set-items button`).
pub fn nav_item(id: impl Into<gpui::ElementId>, label: &'static str, on: bool) -> crate::widgets::motion::Eased {
    let p = pal();
    let item = focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(on)
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .flex()
        .flex_none()
        .items_center()
        .min_h(t::CTL_MD)
        .px(t::S_2)
        .rounded(t::R_SM)
        .font_weight(crate::widgets::tokens::MEDIUM)
        .text_color(rgb(p.text_2))
        .child(label)
        .hover_ease(move |s| {
            if on {
                s
            } else {
                s.bg(rgba(p.wash_1)).text_color(rgb(p.text))
            }
        });
    if on {
        item.bg(rgba(p.wash_2)).text_color(rgb(p.text))
    } else {
        item
    }
}

/// Today's `.set-del`: a list row's trash, 28 px with an 18 px icon that turns red under the pointer.
pub fn del_btn(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>) -> Eased {
    let p = pal();
    face_btn(id, label, false)
        .size(t::u(28.))
        .group("del")
        .child(icon("trash-2", 18., rgb(p.muted)).group_hover("del", move |s| s.text_color(rgb(p.error))))
}

/// The icon buttons' face: bare until hovered, filled while `on`. Add what it shows as a child.
pub fn face_btn(id: impl Into<gpui::ElementId>, label: impl Into<gpui::SharedString>, on: bool) -> Eased {
    let p = pal();
    let b = focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(label.into())
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .size(t::CTL_MD)
        .flex_none()
        .rounded(t::R_SM)
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(if on { p.text } else { p.muted }))
        .hover_ease(move |s| s.bg(rgba(p.line_2)).text_color(rgb(p.text)));
    if on { b.bg(rgb(p.row)) } else { b }
}

/// A small square icon button (a Lucide icon; its label is the name a screen reader reads). Pressed, Mute and Deafen are
/// amber, as their lamps are; red is for leaving and recording.
pub fn icon_btn(
    id: impl Into<gpui::ElementId>,
    name: &'static str,
    label: impl Into<gpui::SharedString>,
    pressed: Option<bool>,
) -> Eased {
    icon_btn_sized(id, name, label, pressed, 20.)
}

/// [`icon_btn`] with its icon at `size` CSS px (a file card's is 18).
pub fn icon_btn_sized(
    id: impl Into<gpui::ElementId>,
    name: &'static str,
    label: impl Into<gpui::SharedString>,
    pressed: Option<bool>,
    size: f32,
) -> Eased {
    let p = pal();
    let warn = match (pressed, name) {
        (Some(true), "phone-off") => Some(RED),
        (Some(true), "mic-off" | "headphone-off") => Some(ink(LED_AMBER)),
        _ => None,
    };
    let lit = pressed == Some(true) && warn.is_none();
    let color = warn.unwrap_or(if lit { p.text } else { p.muted });
    // a ghost's icon brightens under the pointer, as its text would
    let text = p.text;
    let mut i = icon(name, size, rgb(color));
    if color == p.muted {
        i = i.group_hover("icon-btn", move |s| s.text_color(rgb(text)));
    }
    let mut b = face_btn(id, label, lit).group("icon-btn").child(i);
    if let Some(on) = pressed {
        b = b.aria_toggled(on.into());
    }
    b
}

//! A popup menu (the message ⋯, a person's right-click, the bell …): rows with an optional hint, a check, a danger
//! colour or a submenu (▸, which opens in place with a Back row). ↑ ↓ Home End move, Enter or a click picks, ← or
//! Back leaves a submenu, Escape or a click outside closes it. The owner draws it where it was opened and drops it on
//! `on_close` (see `Shell::open_menu`).
use std::cell::Cell;
use std::rc::Rc;

use super::motion::{Eased, Enter, Motion as _, T_2};
use super::tokens as t;

use gpui::{
    App, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, rgb,
};

type Action = Rc<dyn Fn(&mut Window, &mut App)>;
/// A tooltip's view.
pub type Tooltip = Rc<dyn Fn(&mut Window, &mut App) -> gpui::AnyView>;

/// One row of a menu.
#[derive(Clone)]
pub struct MenuItem {
    /// What it says.
    pub label: SharedString,
    /// A hint on the right (a shortcut, a state).
    pub hint: Option<SharedString>,
    /// Drawn red (Delete, Kick …).
    pub danger: bool,
    /// A checked (`Some(true)`) or unchecked radio/check row.
    pub checked: Option<bool>,
    /// A colour square before its label (a track's colour).
    pub swatch: Option<u32>,
    /// A submenu instead of an action.
    pub sub: Option<Rc<Vec<MenuItem>>>,
    on_pick: Option<Action>,
}

impl MenuItem {
    /// A row that runs `f` when picked (the menu closes first).
    pub fn new(label: impl Into<SharedString>, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            label: label.into(),
            hint: None,
            danger: false,
            checked: None,
            swatch: None,
            sub: None,
            on_pick: Some(Rc::new(f)),
        }
    }

    /// A row that opens `items`.
    pub fn sub(label: impl Into<SharedString>, items: Vec<MenuItem>) -> Self {
        Self {
            label: label.into(),
            hint: None,
            danger: false,
            checked: None,
            swatch: None,
            sub: Some(Rc::new(items)),
            on_pick: None,
        }
    }

    /// Adds a hint on the right.
    #[must_use]
    pub fn hint(mut self, h: impl Into<SharedString>) -> Self {
        self.hint = Some(h.into());
        self
    }

    /// Draws it red.
    #[must_use]
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Shows a check mark (or room for one).
    #[must_use]
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = Some(on);
        self
    }

    /// Shows a square of `color` (0xRRGGBB) before the label.
    #[must_use]
    pub fn swatch(mut self, color: u32) -> Self {
        self.swatch = Some(color);
        self
    }
}

/// An open menu.
pub struct Menu {
    label: SharedString,
    /// The open level last: the top menu, then each submenu entered.
    stack: Vec<Rc<Vec<MenuItem>>>,
    at: Option<usize>,
    focus: FocusHandle,
    on_close: Action,
    scroll: gpui::ScrollHandle,
    /// Chips on top (someone in voice's connection), and the breakdown behind their ⓘ.
    chips: Option<(Vec<SharedString>, SharedString, Tooltip)>,
    /// Its owner closed it and is drawing it fading out.
    pub(crate) leaving: Rc<Cell<bool>>,
    /// Plain lines under the rows: said, not picked.
    pub notes: Vec<SharedString>,
}

/// What a key does in a menu of `count` rows with `at` highlighted.
#[derive(Debug, PartialEq, Eq)]
enum Key {
    Move(usize),
    Pick(usize),
    Back,
    Close,
    Nothing,
}

fn key_of(key: &str, at: Option<usize>, count: usize) -> Key {
    let Some(last) = count.checked_sub(1) else {
        return if key == "escape" { Key::Close } else { Key::Nothing };
    };
    match key {
        "down" => Key::Move(at.map_or(0, |a| if a >= last { 0 } else { a + 1 })),
        "up" => Key::Move(at.map_or(last, |a| if a == 0 { last } else { a - 1 })),
        "home" => Key::Move(0),
        "end" => Key::Move(last),
        "enter" | "space" | "right" => at.map_or(Key::Nothing, Key::Pick),
        "left" => Key::Back,
        "escape" => Key::Close,
        _ => Key::Nothing,
    }
}

impl Menu {
    /// A menu named `label` (for screen readers) of `items`; `on_close` runs once it should go.
    pub fn new(
        label: impl Into<SharedString>,
        items: Vec<MenuItem>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let me = cx.weak_entity();
        cx.set_global(super::tooltip::OpenedMenu(me));
        Self {
            label: label.into(),
            stack: vec![Rc::new(items)],
            at: None,
            focus: cx.focus_handle(),
            on_close: Rc::new(on_close),
            scroll: gpui::ScrollHandle::new(),
            chips: None,
            leaving: Rc::default(),
            notes: Vec::new(),
        }
    }

    /// Chips above the rows (not items: arrows skip them), and `info`, the breakdown behind their ⓘ (its tooltip
    /// `tip`, read aloud as their label).
    pub fn chips(&mut self, chips: Vec<String>, info: String, tip: Tooltip) {
        self.chips = Some((chips.into_iter().map(Into::into).collect(), info.into(), tip));
    }

    /// Lights the first row, as a menu opened by keyboard does (a mouse-opened one lights nothing).
    pub fn light_first(&mut self) {
        self.at = Some(0);
    }

    fn items(&self) -> Rc<Vec<MenuItem>> {
        self.stack.last().cloned().unwrap_or_default()
    }

    /// Rows as drawn: a submenu starts with Back.
    fn count(&self) -> usize {
        self.items().len() + usize::from(self.stack.len() > 1)
    }

    fn pick(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let back = self.stack.len() > 1;
        if back && row == 0 {
            self.back(cx);
            return;
        }
        let items = self.items();
        let Some(item) = items.get(row - usize::from(back)) else {
            return;
        };
        if let Some(sub) = &item.sub {
            self.stack.push(sub.clone());
            self.at = Some(0);
            cx.notify();
        } else if let Some(f) = item.on_pick.clone() {
            (self.on_close)(window, cx);
            f(window, cx);
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.stack.len() > 1 {
            self.stack.pop();
            self.at = Some(0);
            cx.notify();
        }
    }
}

impl Focusable for Menu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A menu row's shape and hover, also for lists that live inside a panel (the mixer's Add input and plug-in list).
pub fn row_face(e: gpui::Stateful<gpui::Div>) -> Eased {
    let p = crate::palette::pal();
    // at least a row high: a long room name wraps onto a second line instead of over its neighbour
    e.min_h(t::CTL_MD)
        .flex_none()
        .px(t::u(10.))
        .flex()
        .items_center()
        .gap(t::u(10.))
        .rounded(t::R_SM)
        .text_size(t::FS_MD)
        .hover_ease(move |s| s.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
}

impl Render for Menu {
    #[allow(clippy::too_many_lines)] // one menu, top to bottom
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let back = self.stack.len() > 1;
        let items = self.items();
        let count = self.count();
        let row = |i: usize, it: &MenuItem| {
            let lit = self.at == Some(i);
            let (label, danger, check) = (it.label.clone(), it.danger, it.checked);
            let hint: Option<SharedString> = if it.sub.is_some() { None } else { it.hint.clone() };
            let name = label.clone();
            let p = crate::palette::pal();
            let mut r = div()
                .id(("menu-row", i))
                .debug_selector(move || format!("menu-row-{name}"))
                .role(if check.is_some() {
                    Role::MenuItemRadio
                } else {
                    Role::MenuItem
                })
                .aria_label(label.clone())
                .aria_position_in_set(i + 1)
                .aria_size_of_set(count)
                .map(row_face)
                .text_color(rgb(if danger { p.error } else { p.text }))
                .when(danger, |d| {
                    d.hover_ease(move |s| s.bg(rgb(p.red)).text_color(rgb(p.on_accent)))
                })
                // where the keys are looks like the pointer's row
                .when(lit, |d| {
                    d.bg(rgb(if danger { p.red } else { p.accent }))
                        .text_color(rgb(p.on_accent))
                })
                .child(
                    div().w(gpui::rems(1.)).children(
                        match check {
                            Some(true) => Some("check"),
                            _ => (back && i == 0).then_some("arrow-left"),
                        }
                        .map(|n| crate::widgets::icon(n, 16., rgb(if lit { p.on_accent } else { p.text_2 }))),
                    ),
                )
                .children((it.swatch).map(|c| div().flex_none().size(gpui::rems(0.75)).rounded_sm().bg(rgb(c))))
                .child(div().flex_1().min_w(gpui::px(0.)).child(label));
            if let Some(on) = check {
                r = r.aria_toggled(on.into());
            }
            if it.sub.is_some() {
                r = r.child(crate::widgets::icon(
                    "chevron-right",
                    14.,
                    rgb(if lit { p.on_accent } else { p.muted }),
                ));
            }
            if let Some(h) = hint {
                r = r.child(
                    div()
                        .pl(t::u(14.)) // 24 px from the label with the row's gap
                        .text_size(t::FS_SM)
                        .text_color(rgb(if lit { p.on_accent } else { p.muted }))
                        .child(h),
                );
            }
            r.on_click(cx.listener(move |m, _, w, cx| m.pick(i, w, cx)))
        };
        let mut rows = Vec::with_capacity(count);
        if back {
            rows.push(row(0, &MenuItem::new("Back", |_, _| {})));
        }
        for (j, it) in items.iter().enumerate() {
            rows.push(row(j + usize::from(back), it));
        }
        let menu = div()
            .id("menu")
            // its keys are its own: a view's Escape, Enter and arrows bind with `!Menu`
            .key_context("Menu")
            .role(Role::Menu)
            .aria_label(self.label.clone())
            .track_focus(&self.focus)
            .occlude()
            .on_key_down(cx.listener(move |m, e: &gpui::KeyDownEvent, w, cx| {
                match key_of(e.keystroke.key.as_str(), m.at, m.count()) {
                    Key::Move(i) => {
                        m.at = Some(i);
                        m.scroll.scroll_to_item(i + usize::from(m.chips.is_some()));
                        cx.notify();
                    }
                    Key::Pick(i) => m.pick(i, w, cx),
                    Key::Back => m.back(cx),
                    Key::Close => (m.on_close)(w, cx),
                    Key::Nothing => {
                        // type-ahead: letters jump to the row that starts with them
                        let back = (m.stack.len() > 1).then_some("Back");
                        let items = m.items();
                        let labels = back.into_iter().chain(items.iter().map(|i| i.label.as_ref()));
                        match crate::widgets::a11y::typeahead(e.keystroke.key_char.as_deref(), labels, m.at) {
                            Some(i) => {
                                m.at = Some(i);
                                m.scroll.scroll_to_item(i + usize::from(m.chips.is_some()));
                                cx.notify();
                            }
                            None => return,
                        }
                    }
                }
                cx.stop_propagation();
            }))
            .on_mouse_down_out(cx.listener(|m, _, w, cx| {
                // on its way out every press is outside it: not to close the next one
                if !m.leaving.get() {
                    (m.on_close)(w, cx);
                }
            }))
            .min_w(gpui::rems(200. / 16.))
            .max_w(gpui::rems(320. / 16.))
            .p(t::u(6.))
            .rounded(t::R_MD)
            // today's 94% over a backdrop blur; GPUI has no blur, so opaque
            .bg(rgb(crate::palette::pal().float))
            .shadow(t::elev_2())
            .flex()
            .flex_col()
            .children(self.chips.clone().map(chips_row))
            .children(rows)
            .children(self.notes.iter().enumerate().map(|(i, line)| {
                div()
                    .id(("menu-note", i))
                    .role(Role::Status)
                    .aria_label(line.clone())
                    .px_2()
                    .py_1()
                    .text_size(gpui::rems(11. / 16.))
                    .text_color(rgb(crate::palette::pal().muted))
                    .child(line.clone())
            }))
            .max_h(window.viewport_size().height * 0.8)
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        super::scroll_tracked(
            "menu-bar",
            &self.scroll,
            menu.enter(Enter::POPOVER, T_2).leaving(self.leaving.get()),
        )
    }
}

/// The chips above a menu's rows, and the ⓘ with their breakdown.
fn chips_row((chips, info, tip): (Vec<SharedString>, SharedString, Tooltip)) -> impl IntoElement {
    let chip = |t: SharedString| {
        div()
            // today's .ui-chip
            .px(t::u(7.))
            .h(t::u(20.))
            .flex()
            .items_center()
            .rounded_full()
            .text_size(t::FS_XS)
            .font_weight(gpui::FontWeight::BOLD)
            .bg(rgb(crate::palette::pal().row))
            .child(t)
    };
    div()
        .id("menu-chips")
        .role(Role::Group)
        .aria_label(info.clone())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .px_2()
        .pb(gpui::rems(6. / 16.))
        .children(chips.into_iter().map(chip))
        .child(
            div()
                .id("menu-chips-info") // the group's label already says the breakdown: the ⓘ is for the pointer
                .tooltip(move |w, cx| tip(w, cx))
                .child(crate::widgets::icon("info", 14., rgb(crate::palette::pal().muted))),
        )
}

#[cfg(test)]
mod tests {
    use super::{Key, key_of};

    #[test]
    fn arrows_wrap_and_enter_picks() {
        assert_eq!(key_of("down", None, 3), Key::Move(0));
        assert_eq!(key_of("down", Some(2), 3), Key::Move(0));
        assert_eq!(key_of("up", Some(0), 3), Key::Move(2));
        assert_eq!(key_of("enter", Some(1), 3), Key::Pick(1));
        assert_eq!(key_of("enter", None, 3), Key::Nothing);
        assert_eq!(key_of("escape", None, 0), Key::Close);
        assert_eq!(key_of("left", Some(1), 3), Key::Back);
    }
}

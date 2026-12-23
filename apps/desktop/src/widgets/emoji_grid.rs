//! The one emoji picker's body (ADR-027, #1452): today's one long list under group headings, or what the owner's search
//! box finds. The owner keeps the search box.
use super::tokens as t;
use std::rc::Rc;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, ListAlignment, ListState, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, list, prelude::FluentBuilder as _, px,
    rgb, rgba,
};
use pf_core::chat::emoji::{self, Emoji};

use super::a11y::focus_ring;
use crate::palette::current as pal;

/// Cells in a row: what today's `auto-fill minmax(40px, 1fr)` makes of its 420 px dialog.
const COLS: usize = 9;
/// A row of cells and a group's heading, CSS px.
const ROW: f32 = 40.;
const HEAD: f32 = 28.;

type OnPick = Rc<dyn Fn(&str, &mut Window, &mut App)>;
/// Draws a room emoji's picture.
pub type Face = Rc<dyn Fn(&Emoji, &mut App) -> Option<AnyElement>>;

/// What to draw it from.
pub struct EmojiGrid<'a> {
    /// The search box's text.
    pub search: &'a str,
    /// The room's own emoji, first.
    pub room: &'a [Emoji],
    /// The one in use, marked.
    pub picked: &'a str,
    /// An emoji was pressed.
    pub on_pick: OnPick,
}

#[derive(Debug)]
enum Line {
    Head(String),
    /// The first one's place in the list, then up to [`COLS`].
    Cells(usize, Vec<Emoji>),
}

/// Every emoji under its group's heading, or a search's finds with none.
fn lines(search: &str, room: &[Emoji]) -> Vec<Line> {
    let q = emoji::query_of(search);
    let found: Vec<&Emoji> = if q.is_empty() {
        room.iter().chain(emoji::all()).collect()
    } else {
        emoji::find(&q, room, emoji::all())
    };
    let mut out = Vec::new();
    let mut at = 0;
    for group in found.chunk_by(|a, b| !q.is_empty() || a.group == b.group) {
        if q.is_empty() {
            out.push(Line::Head(group[0].group.clone()));
        }
        for row in group.chunks(COLS) {
            out.push(Line::Cells(at, row.iter().map(|e| (*e).clone()).collect()));
            at += row.len();
        }
    }
    out
}

/// The list as last built, and what it was built from.
struct Built {
    from: Option<(String, Vec<Emoji>)>,
    lines: Rc<Vec<Line>>,
    list: ListState,
}

fn cell(i: usize, e: &Emoji, on: bool, pick: OnPick, face: &Face, cx: &mut App) -> gpui::Stateful<gpui::Div> {
    let art = face(e, cx).unwrap_or_else(|| div().child(e.e.clone()).into_any_element());
    let value = e.e.clone();
    focus_ring(div().id(("emoji", i)))
        .role(Role::Button)
        .aria_label(SharedString::from(e.name.clone()))
        .aria_selected(on)
        .focusable()
        .tab_stop(true)
        .h(t::u(ROW))
        .flex()
        .items_center()
        .justify_center()
        .text_size(t::FS_2XL)
        .rounded(t::R_SM)
        .when(on, |d| d.bg(rgb(pal().accent)))
        .hover(|d| d.bg(rgba(pal().wash_1)))
        .on_click(move |_, w, cx| pick(&value, w, cx))
        .child(art)
}

/// The list, at most half the window tall; `face` draws a room emoji's picture.
pub fn emoji_grid(at: &EmojiGrid<'_>, face: Face, window: &mut Window, cx: &mut App) -> gpui::Div {
    let built = window.use_keyed_state("emoji-list", cx, |_, _| Built {
        from: None,
        lines: Rc::default(),
        list: ListState::new(0, ListAlignment::Top, px(200.)),
    });
    let from = (emoji::query_of(at.search), at.room.to_vec());
    let (lines, state) = built.update(cx, |b, _| {
        if b.from.as_ref() != Some(&from) {
            b.lines = Rc::new(lines(at.search, at.room));
            b.list.reset(b.lines.len());
            b.from = Some(from);
        }
        (b.lines.clone(), b.list.clone())
    });
    if lines.is_empty() {
        return div()
            .min_h(t::u(120.))
            .text_color(rgb(pal().muted))
            .child("No emoji found");
    }
    let tall: f32 = lines
        .iter()
        .map(|l| if matches!(l, Line::Head(_)) { HEAD } else { ROW })
        .sum();
    let half = window.viewport_size().height * 0.5;
    let tall = t::u(tall.max(120.)).to_pixels(window.rem_size()).min(half);
    let (pick, picked) = (at.on_pick.clone(), at.picked.to_owned());
    let rows = list(state.clone(), move |i, _, cx| match &lines[i] {
        Line::Head(name) => div()
            .h(t::u(HEAD))
            .pt(t::S_2)
            .text_size(t::FS_SM)
            .text_color(rgb(pal().muted))
            .child(name.clone())
            .into_any_element(),
        Line::Cells(first, row) => div()
            .w_full()
            .grid()
            .grid_cols(COLS as u16)
            .children((row.iter().enumerate()).map(|(j, e)| cell(first + j, e, e.e == picked, pick.clone(), &face, cx)))
            .into_any_element(),
    })
    .size_full();
    div().child(div().h(tall).child(super::scroll_list("emoji-bar", &state, rows)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_list_under_group_headings_and_a_search_without_them() {
        let room = emoji::room_emoji(&[("riff".into(), "data:".into())]);
        let all = lines("", &room);
        assert!(matches!(&all[0], Line::Head(g) if g == "This room"));
        assert!(matches!(&all[1], Line::Cells(0, row) if row.len() == 1));
        assert!(matches!(&all[2], Line::Head(g) if g == "Smileys & Emotion"));
        assert!(matches!(&all[3], Line::Cells(1, row) if row.len() == COLS));
        let found = lines("guitar", &room);
        assert!(matches!(&found[0], Line::Cells(0, row) if row.iter().any(|e| e.e == "🎸")));
    }
}

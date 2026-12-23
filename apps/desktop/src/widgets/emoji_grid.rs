//! The one emoji picker's body (ADR-027, #1452): today's one long list under group headings, or what the owner's search
//! box finds. The owner keeps the search box.
use super::tokens as t;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement as _, ListAlignment,
    ListState, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, list,
    prelude::FluentBuilder as _, px, rgb,
};
use pf_core::chat::emoji::{self, Emoji};

use super::a11y::focus_ring;
use crate::palette::current as pal;

/// Today's `.emoji-grid` in its 420 px dialog, less the padding: `auto-fill minmax(40px, 1fr)` over this less the
/// scrollbar, so 8 cells a row beside a classic Mac one and 9 otherwise.
const WIDE: f32 = 372.;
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
    /// The first one's place in the list, then up to a row's worth.
    Cells(usize, Vec<Emoji>),
}

/// Every emoji under its group's heading, or a search's finds with none.
fn lines(search: &str, room: &[Emoji], cols: usize) -> Vec<Line> {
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
        for row in group.chunks(cols) {
            out.push(Line::Cells(at, row.iter().map(|e| (*e).clone()).collect()));
            at += row.len();
        }
    }
    out
}

/// Where an arrow goes from the `i`th emoji: its place and its line. Up and down keep the column.
fn step(lines: &[Line], i: usize, key: &str) -> Option<(usize, usize)> {
    let rows: Vec<(usize, usize, usize)> = (lines.iter().enumerate())
        .filter_map(|(n, l)| match l {
            Line::Cells(first, row) => Some((n, *first, row.len())),
            Line::Head(_) => None,
        })
        .collect();
    let r = rows
        .iter()
        .position(|&(_, first, len)| (first..first + len).contains(&i))?;
    let col = i - rows[r].1;
    let (r, col) = match key {
        "left" if col > 0 => (r, col - 1),
        "left" => (r.checked_sub(1)?, usize::MAX),
        "right" if col + 1 < rows[r].2 => (r, col + 1),
        "right" => (r + 1, 0),
        "up" => (r.checked_sub(1)?, col),
        "down" => (r + 1, col),
        _ => return None,
    };
    let &(n, first, len) = rows.get(r)?;
    Some((first + col.min(len - 1), n))
}

/// The list as last built, and what it was built from.
struct Built {
    from: Option<(String, Vec<Emoji>, usize)>,
    lines: Rc<Vec<Line>>,
    /// One handle a line, never focused itself: the list goes on drawing a line that holds the focus after it is
    /// scrolled away, so the focused cell stays and Escape and the arrows still reach it.
    holds: Rc<Vec<FocusHandle>>,
    list: ListState,
    /// The emoji the arrows are on, and the focus they carry there (the list only draws what shows, so Tab alone
    /// stops at its edge).
    at: Option<usize>,
    focus: FocusHandle,
}

#[derive(Clone)]
struct Nav {
    built: Entity<Built>,
    lines: Rc<Vec<Line>>,
}

fn cell(
    i: usize,
    e: &Emoji,
    on: bool,
    pick: OnPick,
    face: &Face,
    nav: &Nav,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let held = Some(nav.built.read(cx))
        .filter(|b| b.at == Some(i))
        .map(|b| b.focus.clone());
    let nav = nav.clone();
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
        .hover(|d| d.bg(rgb(pal().row)))
        .focus_visible(|s| super::a11y::focused(s).bg(rgb(pal().row)))
        .on_click(move |_, w, cx| pick(&value, w, cx))
        .when_some(held, |d, f| d.track_focus(&f))
        .on_key_down(move |k, window, cx| {
            let Some((to, line)) = step(&nav.lines, i, &k.keystroke.key) else {
                return;
            };
            cx.stop_propagation();
            let focus = nav.built.update(cx, |b, cx| {
                b.at = Some(to);
                b.list.scroll_to_reveal_item(line);
                cx.notify();
                b.focus.clone()
            });
            window.focus(&focus, cx);
        })
        .child(art)
}

/// The list, at most half the window tall; `face` draws a room emoji's picture.
pub fn emoji_grid(at: &EmojiGrid<'_>, face: Face, window: &mut Window, cx: &mut App) -> gpui::Div {
    let built = window.use_keyed_state("emoji-list", cx, |_, cx| Built {
        at: None,
        focus: cx.focus_handle().tab_stop(true),
        from: None,
        lines: Rc::default(),
        holds: Rc::default(),
        // measured whole, so the thumb is as long as the list makes it
        list: ListState::new(0, ListAlignment::Top, px(200.)).measure_all(),
    });
    let gutter = super::gutter(cx);
    let cols = ((WIDE - gutter) / ROW) as usize;
    let from = (emoji::query_of(at.search), at.room.to_vec(), cols);
    let (lines, holds, state) = built.update(cx, |b, cx| {
        if b.from.as_ref() != Some(&from) {
            b.lines = Rc::new(lines(at.search, at.room, cols));
            b.holds = Rc::new(b.lines.iter().map(|_| cx.focus_handle()).collect());
            b.list.reset(b.lines.len());
            b.list
                .splice_focusable(0..b.lines.len(), b.holds.iter().cloned().map(Some));
            b.from = Some(from);
            b.at = None;
        }
        (b.lines.clone(), b.holds.clone(), b.list.clone())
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
    let nav = Nav {
        built,
        lines: lines.clone(),
    };
    let rows = list(state.clone(), move |i, _, cx| match &lines[i] {
        Line::Head(name) => div()
            .h(t::u(HEAD))
            .pt(t::S_2)
            .text_size(t::FS_SM)
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(pal().muted))
            .child(name.clone())
            .into_any_element(),
        Line::Cells(first, row) => div()
            .track_focus(&holds[i])
            .w_full()
            .grid()
            .pr(px(gutter))
            .grid_cols(cols as u16)
            .children(
                (row.iter().enumerate()).map(|(j, e)| cell(first + j, e, e.e == picked, pick.clone(), &face, &nav, cx)),
            )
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
        let all = lines("", &room, 9);
        assert!(matches!(&all[0], Line::Head(g) if g == "This room"));
        assert!(matches!(&all[1], Line::Cells(0, row) if row.len() == 1));
        assert!(matches!(&all[2], Line::Head(g) if g == "Smileys & Emotion"));
        assert!(matches!(&all[3], Line::Cells(1, row) if row.len() == 9));
        let found = lines("guitar", &room, 9);
        assert!(matches!(&found[0], Line::Cells(0, row) if row.iter().any(|e| e.e == "🎸")));
    }

    #[test]
    fn arrows_walk_the_cells_over_headings_and_stop_at_the_ends() {
        let room = emoji::room_emoji(&[("riff".into(), "data:".into())]);
        let all = lines("", &room, 9);
        // the room's one emoji, then a heading, then the first full row (1..=9)
        assert_eq!(step(&all, 0, "down"), Some((1, 3)));
        assert_eq!(step(&all, 4, "up"), Some((0, 1)), "a short row takes its last");
        assert_eq!(step(&all, 9, "right"), Some((10, 4)));
        assert_eq!(step(&all, 10, "left"), Some((9, 3)));
        assert_eq!(step(&all, 2, "down"), Some((11, 4)));
        assert_eq!(step(&all, 0, "up"), None);
        assert_eq!(step(&all, 0, "enter"), None);
    }
}

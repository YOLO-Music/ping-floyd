//! The one emoji picker's body (ADR-027, #1452): the groups as tabs, or what the owner's search box finds. The owner
//! keeps the search box and which tab is open.
use std::rc::Rc;

use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, rgb,
};
use pf_core::chat::emoji::{self, Emoji};

use super::a11y::focus_ring;
use crate::palette::current as pal;

/// The most a search shows.
const FOUND_MAX: usize = 160;
/// Each Unicode group's tab.
const TABS: [(&str, &str); 9] = [
    ("Smileys & Emotion", "😀"),
    ("People & Body", "👋"),
    ("Animals & Nature", "🐻"),
    ("Food & Drink", "🍔"),
    ("Travel & Places", "🚗"),
    ("Activities", "⚽"),
    ("Objects", "💡"),
    ("Symbols", "❤️"),
    ("Flags", "🏁"),
];
/// The room's own emoji, first when it has any.
const ROOM: (&str, &str) = ("This room", "⭐");

type OnTab = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type OnPick = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// What to draw it from.
pub struct EmojiGrid<'a> {
    /// The search box's text.
    pub search: &'a str,
    /// The room's own emoji.
    pub room: &'a [Emoji],
    /// The open tab.
    pub tab: usize,
    /// The one in use, marked.
    pub picked: &'a str,
    /// A tab was pressed.
    pub on_tab: OnTab,
    /// An emoji was.
    pub on_pick: OnPick,
}

/// The tabs there are.
fn tabs(room: &[Emoji]) -> Vec<(&'static str, &'static str)> {
    let own = (!room.is_empty()).then_some(ROOM);
    own.into_iter().chain(TABS).collect()
}

/// What the grid lists: the search's finds, else the tab's group.
fn listed<'a>(search: &str, room: &'a [Emoji], tab: usize) -> Vec<&'a Emoji> {
    let q = emoji::query_of(search);
    if !q.is_empty() {
        let mut found = emoji::find(&q, room, emoji::all());
        found.truncate(FOUND_MAX);
        return found;
    }
    let tabs = tabs(room);
    let group = tabs[tab.min(tabs.len() - 1)].0;
    room.iter().chain(emoji::all()).filter(|e| e.group == group).collect()
}

fn cell(id: (&'static str, usize), label: SharedString, on: bool) -> gpui::Stateful<gpui::Div> {
    focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(on)
        .focusable()
        .tab_stop(true)
        .size(gpui::rems(32. / 16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .text_size(gpui::rems(20. / 16.))
        .rounded(gpui::rems(4. / 16.))
        .when(on, |d| d.bg(rgb(pal().accent)))
        .hover(|d| d.bg(rgb(pal().row)))
}

/// The tabs (none while searching) over the grid; `face` draws a room emoji's picture.
pub fn emoji_grid(at: &EmojiGrid<'_>, mut face: impl FnMut(&Emoji) -> Option<AnyElement>) -> gpui::Div {
    let searching = !emoji::query_of(at.search).is_empty();
    let tabs = tabs(at.room);
    let open = at.tab.min(tabs.len() - 1);
    let row = (!searching).then(|| {
        div()
            .flex()
            .justify_between()
            .children(tabs.iter().enumerate().map(|(i, (name, icon))| {
                let go = at.on_tab.clone();
                cell(("emoji-tab", i), (*name).into(), i == open)
                    .child(*icon)
                    .on_click(move |_, w, cx| go(i, w, cx))
            }))
    });
    let found = listed(at.search, at.room, at.tab);
    let cells: Vec<_> = (found.iter().enumerate())
        .map(|(i, e)| {
            let art = face(e).unwrap_or_else(|| div().child(e.e.clone()).into_any_element());
            let (pick, go) = (e.e.clone(), at.on_pick.clone());
            cell(("emoji", i), e.name.clone().into(), e.e == at.picked)
                .child(art)
                .on_click(move |_, w, cx| go(&pick, w, cx))
        })
        .collect();
    let body = if cells.is_empty() {
        div()
            .text_color(rgb(pal().muted))
            .child("No emoji found")
            .into_any_element()
    } else {
        let grid = div()
            .id("emoji-grid")
            .flex()
            .flex_wrap()
            .max_h(gpui::rems(200. / 16.))
            .overflow_y_scroll()
            .children(cells);
        super::scroll("emoji-bar", grid).into_any_element()
    };
    let heading = if searching { "Search results" } else { tabs[open].0 };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(row)
        .child(
            div()
                .text_size(gpui::rems(11. / 16.))
                .text_color(rgb(pal().muted))
                .child(heading),
        )
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_lists_its_group_and_a_search_looks_through_all_of_them() {
        let room = emoji::room_emoji(&[("riff".into(), "data:".into())]);
        assert_eq!(tabs(&room)[0], ROOM);
        assert_eq!(tabs(&[]).len(), TABS.len());
        assert_eq!(listed("", &room, 0).len(), 1);
        for (i, (group, _)) in TABS.iter().enumerate() {
            let list = listed("", &[], i);
            assert!(!list.is_empty() && list.iter().all(|e| e.group == *group), "{group}");
        }
        // a tab past the end (the room's emoji went) is the last one
        assert_eq!(listed("", &[], 99)[0].group, "Flags");
        assert!(listed("guitar", &room, 0).iter().any(|e| e.e == "🎸"));
    }
}

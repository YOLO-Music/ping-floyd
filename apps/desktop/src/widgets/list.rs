//! Selectable lists. Rows are `ListBoxOption`s with a name, position in the set and selected state;
//! a click, or the screen reader's Click, selects. The virtual list builds only the visible rows
//! but still reports the full count, so a screen reader knows "row 4,200 of 5,000".
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement as _, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, rgb,
    uniform_list,
};

type OnSelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;
/// Runs when a row is chosen (clicked, or Enter on the selected one), as opposed to merely moved to.
type OnPick = Option<OnSelect>;

#[allow(clippy::too_many_arguments)]
fn row(
    id: &SharedString,
    i: usize,
    count: usize,
    label: SharedString,
    content: AnyElement,
    selected: bool,
    on_select: &OnSelect,
    pick: &OnPick,
) -> gpui::Stateful<gpui::Div> {
    let (on_select, pick) = (on_select.clone(), pick.clone());
    div()
        .id((id.clone(), i))
        .role(Role::ListBoxOption)
        .aria_label(label)
        .aria_position_in_set(i + 1)
        .aria_size_of_set(count)
        .aria_selected(selected)
        .on_click(move |_, w, cx| {
            on_select(i, w, cx);
            if let Some(p) = &pick {
                p(i, w, cx);
            }
        })
        .px_2()
        .min_h(px(24.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .when(selected, |d| d.bg(rgb(crate::palette::current().row)))
        .child(content)
}

/// The index after pressing Up or Down on `selected`, or `None` for any other key.
fn step(key: &str, selected: Option<usize>, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    match key {
        "down" => Some(selected.map_or(0, |s| (s + 1).min(last))),
        "up" => Some(selected.map_or(last, |s| s.saturating_sub(1))),
        "home" => Some(0),
        "end" => Some(last),
        _ => None,
    }
}

fn container(
    id: SharedString,
    label: &str,
    count: usize,
    selected: Option<usize>,
    on_select: &OnSelect,
    pick: &OnPick,
) -> gpui::Stateful<gpui::Div> {
    let (on_select, pick) = (on_select.clone(), pick.clone());
    div()
        .id(ElementId::from(id))
        .role(Role::ListBox)
        .aria_label(label.to_string())
        .aria_size_of_set(count)
        .focusable()
        .tab_stop(true)
        .on_key_down(move |e, w, cx| {
            if e.keystroke.key == "enter"
                && let (Some(p), Some(i)) = (&pick, selected)
            {
                p(i, w, cx);
                cx.stop_propagation();
                return;
            }
            if let Some(i) = step(e.keystroke.key.as_str(), selected, count) {
                on_select(i, w, cx);
                cx.stop_propagation();
            }
        })
        .flex()
        .flex_col()
}

/// A list of `items`, one selected.
pub fn list(
    id: impl Into<SharedString>,
    label: &str,
    items: &[SharedString],
    selected: Option<usize>,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    list_picking(
        id,
        label,
        items,
        selected,
        on_select,
        None::<fn(usize, &mut Window, &mut App)>,
    )
}

/// Like [`list`], but `on_pick` runs only when a row is clicked or Enter is pressed on the selected one: the arrow keys
/// move the selection through `on_select` without choosing anything.
pub fn list_picking(
    id: impl Into<SharedString>,
    label: &str,
    items: &[SharedString],
    selected: Option<usize>,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_pick: Option<impl Fn(usize, &mut Window, &mut App) + 'static>,
) -> gpui::Stateful<gpui::Div> {
    let pick: OnPick = on_pick.map(|f| Rc::new(f) as OnSelect);
    let id: SharedString = id.into();
    let on_select: OnSelect = Rc::new(on_select);
    let rows = items
        .iter()
        .enumerate()
        .map(|(i, l)| {
            row(
                &id,
                i,
                items.len(),
                l.clone(),
                l.clone().into_any_element(),
                selected == Some(i),
                &on_select,
                &pick,
            )
        })
        .collect::<Vec<_>>();
    container(id, label, items.len(), selected, &on_select, &pick).children(rows)
}

/// Like [`list`], with each row drawn by its own element (icons, badges); the names are what a screen reader reads.
pub fn list_rich(
    id: impl Into<SharedString>,
    label: &str,
    items: Vec<(SharedString, AnyElement)>,
    selected: Option<usize>,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let on_select: OnSelect = Rc::new(on_select);
    let count = items.len();
    let rows = items
        .into_iter()
        .enumerate()
        .map(|(i, (l, c))| row(&id, i, count, l, c, selected == Some(i), &on_select, &None))
        .collect::<Vec<_>>();
    container(id, label, count, selected, &on_select, &None).children(rows)
}

/// A scrolling list of `count` rows of which only the visible ones are built; `label_of` names row `i`.
/// The parent must give it a height (a fixed one, or a flex child with `min_h(0)`): the list fills it, and with none no
/// rows are laid out, so neither the screen nor UI Automation sees any.
pub fn virtual_list(
    id: impl Into<SharedString>,
    label: &str,
    count: usize,
    scroll: &UniformListScrollHandle,
    selected: Option<usize>,
    label_of: impl Fn(usize) -> SharedString + 'static,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let on_select: OnSelect = Rc::new(on_select);
    let (rows_id, rows_select) = (id.clone(), on_select.clone());
    let rows = uniform_list(
        ElementId::NamedChild(std::sync::Arc::new(ElementId::from(id.clone())), "rows".into()),
        count,
        move |range: Range<usize>, _, _| {
            range
                .map(|i| {
                    row(
                        &rows_id,
                        i,
                        count,
                        label_of(i),
                        label_of(i).into_any_element(),
                        selected == Some(i),
                        &rows_select,
                        &None,
                    )
                })
                .collect::<Vec<_>>()
        },
    )
    .track_scroll(scroll)
    .h_full();
    container(id, label, count, selected, &on_select, &None)
        .size_full()
        .child(rows)
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn arrows_move_and_clamp() {
        assert_eq!(step("down", None, 3), Some(0));
        assert_eq!(step("down", Some(2), 3), Some(2));
        assert_eq!(step("up", Some(0), 3), Some(0));
        assert_eq!(step("up", None, 3), Some(2));
        assert_eq!(step("end", Some(0), 3), Some(2));
        assert_eq!(step("x", Some(0), 3), None);
        assert_eq!(step("down", None, 0), None);
    }
}

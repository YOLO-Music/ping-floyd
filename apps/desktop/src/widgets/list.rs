//! Selectable lists. Rows are `ListBoxOption`s with a name, position in the set and selected state;
//! a click, or the screen reader's Click, selects. The virtual list builds only the visible rows
//! but still reports the full count, so a screen reader knows "row 4,200 of 5,000".
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, ElementId, InteractiveElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    UniformListScrollHandle, Window, div, rgba, uniform_list,
};

use super::motion::{Eased, Motion as _};

type OnSelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;
/// Runs when a row is chosen (clicked, or Enter on the selected one), as opposed to merely moved to.
type OnPick = Option<OnSelect>;

fn row(
    id: &SharedString,
    i: usize,
    count: usize,
    label: SharedString,
    selected: bool,
    on_select: &OnSelect,
    pick: &OnPick,
) -> Eased {
    let (on_select, pick) = (on_select.clone(), pick.clone());
    let wash = crate::palette::current().wash_2;
    div()
        .id((id.clone(), i))
        .role(Role::ListBoxOption)
        .aria_label(label.clone())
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
        .h(gpui::rems(24. / 16.))
        .flex()
        .items_center()
        .rounded(gpui::rems(4. / 16.))
        .hover_ease(move |s| s.bg(rgba(wash)))
        .selected_ease(selected, move |s| s.bg(rgba(wash)))
        .child(label)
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
    labels: Rc<Vec<SharedString>>,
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
            } else if let Some(i) =
                super::a11y::typeahead(e.keystroke.key_char.as_deref(), labels.iter().map(|l| &**l), selected)
            {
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
    list_picking_with(id, label, items, selected, on_select, on_pick, |_, row| row)
}

/// [`list_picking`], each row (by index) passed through `decorate`: an unread look, a right-click menu.
pub fn list_picking_with(
    id: impl Into<SharedString>,
    label: &str,
    items: &[SharedString],
    selected: Option<usize>,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_pick: Option<impl Fn(usize, &mut Window, &mut App) + 'static>,
    mut decorate: impl FnMut(usize, Eased) -> Eased,
) -> gpui::Stateful<gpui::Div> {
    let pick: OnPick = on_pick.map(|f| Rc::new(f) as OnSelect);
    let id: SharedString = id.into();
    let on_select: OnSelect = Rc::new(on_select);
    let rows = items
        .iter()
        .enumerate()
        .map(|(i, l)| {
            decorate(
                i,
                row(&id, i, items.len(), l.clone(), selected == Some(i), &on_select, &pick),
            )
        })
        .collect::<Vec<_>>();
    let labels = Rc::new(items.to_vec());
    container(id, label, items.len(), selected, &on_select, &pick, labels).children(rows)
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
    container(id, label, count, selected, &on_select, &None, Rc::new(Vec::new()))
        .accessibility_id(super::SCROLLS)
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

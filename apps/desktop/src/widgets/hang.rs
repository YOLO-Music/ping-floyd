//! What a button opens hangs off it (today's `uiPopover`): menus and popup pickers.
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Point, Position, Style, Window, point, px, size,
};

use super::motion::Pressed;

/// The button a menu asked for at `at` was clicked on, if it was one: the menu hangs off it, not off the pointer.
pub fn by_button_at(at: Point<Pixels>, cx: &App) -> Option<ByButton> {
    let button = cx.try_global::<Pressed>().and_then(|p| p.0)?.1;
    button
        .dilate(px(1.))
        .contains(&at)
        .then(|| ByButton::of(Rc::new(Cell::new(button))))
}

/// A menu under its button (over it when only that side has the room), left edges together, 4 px off, as today's
/// `uiPopover`: placed by the height it really lays out to.
#[derive(Clone)]
pub struct ByButton {
    button: Rc<Cell<Bounds<Pixels>>>,
    /// The side, taken as it first shows: a submenu makes it taller without moving it across.
    over: Rc<Cell<Option<bool>>>,
}

impl ByButton {
    /// `button`: where it is, kept up by whoever draws it.
    pub fn of(button: Rc<Cell<Bounds<Pixels>>>) -> Self {
        Self {
            button,
            over: Rc::default(),
        }
    }

    /// `menu`, hung off the button.
    pub fn hang(&self, menu: impl IntoElement) -> Hung {
        Hung {
            by: self.clone(),
            menu: menu.into_any_element(),
        }
    }
}

/// [`ByButton::hang`]'s element: no room of its own, its menu measured and then placed in the window.
pub struct Hung {
    by: ByButton,
    menu: AnyElement,
}

impl Element for Hung {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let size = self
            .menu
            .layout_as_root(size(AvailableSpace::MaxContent, AvailableSpace::MaxContent), window, cx);
        let view = window.viewport_size();
        let gap = px(4. * f32::from(window.rem_size()) / 16.);
        let b = self.by.button.get();
        let (at, over) = by_button(b, size.height, view.height, gap);
        let over = self.by.over.get().unwrap_or(over);
        self.by.over.set(Some(over));
        let y = if over {
            b.top() - gap - size.height
        } else {
            b.bottom() + gap
        };
        let origin = point(
            at.x.min(view.width - size.width).max(px(0.)),
            y.min(view.height - size.height).max(px(0.)),
        );
        self.menu.prepaint_at(origin, window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.menu.paint(window, cx);
    }
}

/// Under button `b` for a menu `tall` high in a view `view` high; over it when only that side has the room.
fn by_button(b: Bounds<Pixels>, tall: Pixels, view: Pixels, gap: Pixels) -> (Point<Pixels>, bool) {
    let under = view - b.bottom();
    if under < tall + gap && b.top() > under {
        (point(b.left(), b.top() - gap), true)
    } else {
        (point(b.left(), b.bottom() + gap), false)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_buttons_menu_opens_under_it_or_over_it_at_the_foot() {
        use gpui::{bounds, point, px, size};
        let at = |y: f32| bounds(point(px(10.), px(y)), size(px(32.), px(32.)));
        let place = |y| super::by_button(at(y), px(200.), px(600.), px(4.));
        assert_eq!(place(40.), (point(px(10.), px(76.)), false));
        assert_eq!(place(550.), (point(px(10.), px(546.)), true));
    }
}

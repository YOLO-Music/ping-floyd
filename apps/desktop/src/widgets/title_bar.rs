//! Our own slim title bar, like Discord's: no stock frame, the theme's darkest colour, the title at the left. Windows
//! gets our minimise, maximise and close (the OS still runs them: snap layouts on maximise, the resize edges, a
//! double-click on the bar); a Mac keeps its traffic lights, inset into the bar.
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AccessibleAction, AnyElement, App, Div, Global, IntoElement as _, ParentElement as _, Point, Role, SharedString,
    Styled as _, TitlebarOptions, Window, WindowControlArea, WindowId, div, point, prelude::*, px, rgb,
};

type Rule = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

/// Each window's close rule, for a close the OS doesn't ask about.
#[derive(Default)]
struct Rules(HashMap<WindowId, Rule>);
impl Global for Rules {}

/// `window.on_window_should_close`, asked by [`pressed_close`] too: `rule` answers whether the window goes.
pub fn on_should_close(window: &mut Window, cx: &mut App, rule: impl Fn(&mut Window, &mut App) -> bool + 'static) {
    let rule: Rule = Rc::new(rule);
    let id = window.window_handle().window_id();
    cx.default_global::<Rules>().0.insert(id, rule.clone());
    window.on_window_should_close(cx, move |w, cx| rule(w, cx));
}

/// The × pressed through accessibility: the same rules as the OS's close (`remove_window` alone asks nothing).
fn pressed_close(window: &mut Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    let rule = cx.try_global::<Rules>().and_then(|r| r.0.get(&id).cloned());
    if rule.is_none_or(|rule| rule(window, cx)) {
        window.remove_window();
    }
}

/// The bar's height: the traffic lights sit centred in it.
pub const HEIGHT: f32 = 32.;

/// The window's options for a window that draws [`title_bar`].
pub fn options(title: impl Into<SharedString>) -> TitlebarOptions {
    TitlebarOptions {
        title: Some(title.into()),
        appears_transparent: true,
        traffic_light_position: Some(traffic_lights()),
    }
}

fn traffic_lights() -> Point<gpui::Pixels> {
    point(px(12.), px((HEIGHT - 14.) / 2.))
}

/// The bar, to put first in a window's root column.
pub fn title_bar(title: impl Into<SharedString>, window: &Window) -> AnyElement {
    let p = crate::palette::current();
    let mut bar = div()
        .id("title-bar")
        .flex_none()
        .h(px(HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .bg(rgb(p.deep))
        .child(
            div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .pl(px(if cfg!(target_os = "macos") { 78. } else { 12. }))
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(p.muted))
                .truncate()
                .window_control_area(WindowControlArea::Drag)
                .child(title.into()),
        );
    if cfg!(target_os = "windows") {
        let max = if window.is_maximized() {
            ("copy", "Restore")
        } else {
            ("square", "Maximize")
        };
        bar = bar
            .child(caption("minus", "Minimize", WindowControlArea::Min, false))
            .child(caption(max.0, max.1, WindowControlArea::Max, false))
            .child(caption("x", "Close", WindowControlArea::Close, true));
    }
    bar.into_any_element()
}

/// One caption button. The mouse goes to the OS through its control area; a screen reader's click runs it here.
fn caption(icon: &'static str, label: &'static str, area: WindowControlArea, close: bool) -> gpui::Stateful<Div> {
    let p = crate::palette::current();
    div()
        .id(label)
        .role(Role::Button)
        .aria_label(label)
        .w(px(46.))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(p.muted))
        .hover(move |s| {
            if close {
                s.bg(rgb(crate::palette::RED)).text_color(rgb(0x00ff_ffff))
            } else {
                s.bg(rgb(p.row)).text_color(rgb(p.text))
            }
        })
        .window_control_area(area)
        .on_a11y_action(AccessibleAction::Click, move |_, w, cx| match area {
            WindowControlArea::Min => w.minimize_window(),
            WindowControlArea::Max => w.zoom_window(),
            WindowControlArea::Close => pressed_close(w, cx),
            WindowControlArea::Drag => {}
        })
        .group(label)
        .child(
            crate::widgets::icon(icon, 16., rgb(p.muted)).group_hover(label, move |s| {
                s.text_color(rgb(if close { 0x00ff_ffff } else { p.text }))
            }),
        )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod close_tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn the_accessible_x_follows_the_close_rule(cx: &mut TestAppContext) {
        let allow = Rc::new(std::cell::Cell::new(false));
        let ask = allow.clone();
        let window = cx.add_window(|window, cx| {
            on_should_close(window, cx, move |_, _| ask.get());
            gpui::Empty
        });
        window.update(cx, |_, w, cx| pressed_close(w, cx)).unwrap();
        cx.run_until_parked();
        assert!(window.update(cx, |_, _, _| ()).is_ok(), "the rule kept it");
        allow.set(true);
        window.update(cx, |_, w, cx| pressed_close(w, cx)).unwrap();
        cx.run_until_parked();
        assert!(window.update(cx, |_, _, _| ()).is_err());
    }
}

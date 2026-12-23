//! A search hit taken (today's `land`): its row is scrolled to the middle of the page, lit for a moment and its control
//! focused.
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, Global, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, RenderOnce, ScrollHandle, Styled as _, Window, canvas, div, point, px, rgb, rgba,
};

use crate::palette::current as pal;
use crate::widgets::tokens as t;

/// Today's `set-flash` lasts this long.
const FLASH: Duration = Duration::from_millis(1600);

/// The hit on its way: which control, and the page to scroll.
pub(super) struct Land {
    pub(super) control: &'static str,
    /// Another pick of the same control lands again.
    pub(super) serial: usize,
    pub(super) done: Rc<Cell<bool>>,
    pub(super) scroll: ScrollHandle,
}
impl Global for Land {}

/// The row (or card) a search names `control`.
pub(in crate::views) fn spot(control: &'static str, row: impl IntoElement) -> Spot {
    crate::widgets::found::tag(control);
    Spot {
        controls: vec![control],
        row: row.into_any_element(),
    }
}

/// [`spot`] for a card that answers to several names (all of its section's).
pub(super) fn spot_all(controls: Vec<&'static str>, row: AnyElement) -> Spot {
    Spot { controls, row }
}

#[derive(IntoElement)]
pub(in crate::views) struct Spot {
    controls: Vec<&'static str>,
    row: AnyElement,
}

impl RenderOnce for Spot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(land) = (cx.try_global::<Land>()).filter(|l| self.controls.contains(&l.control)) else {
            return self.row;
        };
        let (serial, done, scroll) = (land.serial, land.done.clone(), land.scroll.clone());
        let handle = window.use_keyed_state(("spot-focus", serial), cx, |_, cx| cx.focus_handle());
        let handle = handle.read(cx).clone();
        let at = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        if !done.replace(true) {
            let (at, handle) = (at.clone(), handle.clone());
            // once this frame is drawn: the row's place and the controls in it are known
            window.defer(cx, move |window, cx| {
                let (view, row, off) = (scroll.bounds(), at.get(), scroll.offset());
                let y = off.y + view.center().y - row.center().y;
                scroll.set_offset(point(off.x, y.min(px(0.)).max(-scroll.max_offset().y)));
                window.focus(&handle, cx);
                window.focus_next(cx);
                if !handle.contains_focused(window, cx) {
                    window.focus(&handle, cx); // nothing in it to press
                }
                window.refresh();
            });
        }
        // today's ring and wash, fading; with reduced motion there is none, as today's CSS
        let flash = (!cx.reduce_motion()).then(|| {
            let (ring, wash) = (pal().accent, pal().wash_2);
            div()
                .absolute()
                .top(px(-2.))
                .left(px(-2.))
                .right(px(-2.))
                .bottom(px(-2.))
                .rounded(t::R_SM)
                .border_2()
                .with_animation(
                    ("spot-flash", serial),
                    Animation::new(FLASH).with_easing(|d| 1. - (1. - d) * (1. - d)),
                    move |d, gone| {
                        let mut fill = rgba(wash);
                        fill.a *= 1. - gone;
                        let mut edge = rgb(ring);
                        edge.a = 1. - gone;
                        d.bg(fill).border_color(edge)
                    },
                )
        });
        div()
            .relative()
            .track_focus(&handle)
            .child(self.row)
            .child(
                canvas(move |b, _, _| at.set(b), |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            )
            .children(flash)
            .into_any_element()
    }
}

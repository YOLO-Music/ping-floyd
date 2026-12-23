//! A slim scrollbar over a scrolling element, so a list that goes on says so. It takes no room: it is drawn over the
//! element's right (and, for a sideways one, bottom) edge, can be dragged, and hides while the pointer is elsewhere
//! when the system says to (Windows' "Always show scrollbars", the Mac's "Show scroll bars").
use super::a11y::{Reveal, Revealing};
use gpui::{
    AnyElement, App, Axis, Bounds, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, IntoElement, LayoutId, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Rems, ScrollHandle, StatefulInteractiveElement, Styled, Window, fill, point, px, rgba, size,
};

/// The track along the edge (its thumb alone takes the mouse), the thumb drawn in it, and the shortest a thumb gets.
const STRIP: f32 = 10.;
const THUMB: f32 = 6.;
const MIN_THUMB: f32 = 28.;

/// The room today's page leaves beside a list that overflows, when its scrollbar is one that stays: the Mac's own
/// ("Show scroll bars: Always", 15 px) or Windows' styled one (10 px, always).
#[must_use]
pub fn gutter(cx: &App) -> f32 {
    match () {
        () if cfg!(windows) => STRIP,
        () if cfg!(target_os = "macos") && !cx.should_auto_hide_scrollbars() => CLASSIC,
        () => 0.,
    }
}

/// The Mac's classic scrollbar: its track, and the thumb in it.
const CLASSIC: f32 = 15.;
const CLASSIC_THUMB: f32 = 8.;

/// Marks a scrolling element that has no [`scroll`] around it, the same way for a script
/// (`.accessibility_id(SCROLLS)`, on an element with a role).
pub const SCROLLS: &str = "scrolls";

/// `el` with scrollbars. `el` scrolls itself (`overflow_*_scroll`) and has no `track_scroll` of its own.
pub fn scroll<E>(key: impl Into<ElementId>, el: E) -> Scrollbar
where
    E: StatefulInteractiveElement + IntoElement + 'static,
{
    Scrollbar::new(key, Box::new(move |h, _| tracked(el, &h)), None)
}

/// [`scroll`] for a list `pad` in from its sides: while it overflows, a scrollbar that stays gets its own room beside
/// the rows ([`gutter`]), as a page's does.
pub fn scroll_beside<E>(key: impl Into<ElementId>, pad: Rems, el: E) -> Scrollbar
where
    E: StatefulInteractiveElement + Styled + IntoElement + 'static,
{
    let build = move |h: ScrollHandle, right: Option<Pixels>| {
        let el = el.px(pad);
        tracked(if let Some(w) = right { el.pr(w) } else { el }, &h)
    };
    let mut bar = Scrollbar::new(key, Box::new(build), None);
    bar.pad = Some(pad);
    bar
}

fn tracked(el: impl StatefulInteractiveElement + IntoElement, h: &ScrollHandle) -> AnyElement {
    let shown = h.clone();
    el.track_scroll(h)
        .on_action(move |_: &Reveal, window, cx| {
            reveal(&shown, window, cx);
            cx.propagate(); // and any scroll around this one
        })
        .into_any_element()
}

/// Scrolls so the control the keyboard moved to (its [`Revealing`] place) shows, with a little room around it.
fn reveal(handle: &ScrollHandle, window: &mut Window, cx: &mut App) {
    let Some(&Revealing(to)) = cx.try_global::<Revealing>() else {
        return;
    };
    let view = handle.bounds();
    let mut at = handle.offset();
    let by = shift(
        f32::from(to.top()),
        f32::from(to.bottom()),
        f32::from(view.top()),
        f32::from(view.bottom()),
    );
    if by != 0. {
        at.y = (at.y + px(by)).clamp(-handle.max_offset().y, px(0.));
        handle.set_offset(at);
        window.refresh();
    }
}

fn classic(cx: &App) -> bool {
    cfg!(target_os = "macos") && !cx.should_auto_hide_scrollbars()
}

/// How far content must move down (negative: up) for `top..bottom` to show between `from` and `to`; its top wins when
/// it is taller than the view.
fn shift(top: f32, bottom: f32, from: f32, to: f32) -> f32 {
    const ROOM: f32 = 8.;
    if top - ROOM < from {
        from - top + ROOM
    } else if bottom + ROOM > to {
        (to - bottom - ROOM).max(from - top + ROOM)
    } else {
        0.
    }
}

/// [`scroll`] for an element that already tracks `handle`.
pub fn scroll_tracked(key: impl Into<ElementId>, handle: &ScrollHandle, el: impl IntoElement + 'static) -> Scrollbar {
    let el = el.into_any_element();
    Scrollbar::new(key, Box::new(move |_, _| el), Some(Scrolled::Handle(handle.clone())))
}

/// [`scroll`] for a `list` element and its state.
pub fn scroll_list(key: impl Into<ElementId>, list: &ListState, el: impl IntoElement + 'static) -> Scrollbar {
    let el = el.into_any_element();
    Scrollbar::new(key, Box::new(move |_, _| el), Some(Scrolled::List(list.clone())))
}

#[derive(Clone)]
enum Scrolled {
    Handle(ScrollHandle),
    List(ListState),
}

impl Scrolled {
    fn viewport(&self) -> Bounds<Pixels> {
        match self {
            Self::Handle(h) => h.bounds(),
            Self::List(l) => l.viewport_bounds(),
        }
    }

    /// How far it can scroll, and how far it has.
    fn extent(&self, axis: Axis) -> (Pixels, Pixels) {
        let (max, at): (Point<Pixels>, Point<Pixels>) = match self {
            Self::Handle(h) => (h.max_offset(), h.offset()),
            Self::List(l) => (l.max_offset_for_scrollbar(), l.scroll_px_offset_for_scrollbar()),
        };
        match axis {
            Axis::Vertical => (max.y, -at.y),
            Axis::Horizontal => (max.x, -at.x),
        }
    }

    fn scroll_to(&self, axis: Axis, to: Pixels) {
        match self {
            Self::Handle(h) => {
                let mut at = h.offset();
                match axis {
                    Axis::Vertical => at.y = -to,
                    Axis::Horizontal => at.x = -to,
                }
                h.set_offset(at);
            }
            Self::List(l) => l.set_offset_from_scrollbar(point(px(0.), -to)),
        }
    }

    fn dragging(&self, on: bool) {
        if let Self::List(l) = self {
            if on {
                l.scrollbar_drag_started();
            } else {
                l.scrollbar_drag_ended();
            }
        }
    }
}

/// The thumb's start and length along a track `view` long, when `max` more than that can be scrolled to.
fn thumb(view: f32, max: f32, at: f32) -> Option<(f32, f32)> {
    if max < 1. || view <= MIN_THUMB {
        return None;
    }
    let len = (view * view / (view + max)).max(MIN_THUMB);
    Some(((view - len) * (at / max).clamp(0., 1.), len))
}

/// How far to scroll for the thumb to start at `start` along the track.
fn scrolled_for(view: f32, max: f32, start: f32) -> f32 {
    let Some((_, len)) = thumb(view, max, 0.) else {
        return 0.;
    };
    (start / (view - len).max(1.)).clamp(0., 1.) * max
}

#[derive(Default)]
struct State {
    handle: ScrollHandle,
    /// The dragged bar, and where in its thumb the pointer holds it.
    drag: Option<(Axis, f32)>,
    over: bool,
}

/// Given what to track, and the right padding while the scrollbar needs its own room.
type Build = Box<dyn FnOnce(ScrollHandle, Option<Pixels>) -> AnyElement>;

/// See [`scroll`].
pub struct Scrollbar {
    key: ElementId,
    build: Option<Build>,
    child: Option<AnyElement>,
    of: Option<Scrolled>,
    /// [`scroll_beside`]'s padding, and whether this frame left the scrollbar room.
    pad: Option<Rems>,
    beside: bool,
}

impl Scrollbar {
    /// [`scroll`] on a handle the caller keeps, to read how far it has scrolled.
    #[must_use]
    pub fn on(mut self, handle: &ScrollHandle) -> Self {
        self.of = Some(Scrolled::Handle(handle.clone()));
        self
    }

    fn new(key: impl Into<ElementId>, build: Build, of: Option<Scrolled>) -> Self {
        Self {
            key: key.into(),
            build: Some(build),
            child: None,
            of,
            pad: None,
            beside: false,
        }
    }
}

pub struct Bar {
    axis: Axis,
    /// Where the thumb runs; only the thumb takes the pointer, so a button under the rest of the track still works.
    track: Bounds<Pixels>,
    hit: Hitbox,
    /// Thumb start and length along the track.
    thumb: (f32, f32),
}

/// The thumb's own box along `track`.
fn thumb_at(axis: Axis, track: Bounds<Pixels>, start: f32, len: f32) -> Bounds<Pixels> {
    match axis {
        Axis::Vertical => Bounds::new(
            point(track.left(), track.top() + px(start)),
            size(track.size.width, px(len)),
        ),
        Axis::Horizontal => Bounds::new(
            point(track.left() + px(start), track.top()),
            size(px(len), track.size.height),
        ),
    }
}

fn along(axis: Axis, p: Point<Pixels>, origin: Point<Pixels>) -> f32 {
    match axis {
        Axis::Vertical => f32::from(p.y - origin.y),
        Axis::Horizontal => f32::from(p.x - origin.x),
    }
}

impl Element for Scrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Vec<Bar>;

    fn id(&self) -> Option<ElementId> {
        Some(self.key.clone())
    }

    /// A node around what scrolls, so a screen reader (and a script, views/drive.rs) knows what is scrolled away.
    fn a11y_role(&self) -> Option<accesskit::Role> {
        Some(accesskit::Role::ScrollView)
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let state = window.use_keyed_state(self.key.clone(), cx, |_, _| State::default());
        let handle = match &self.of {
            Some(Scrolled::Handle(h)) => h.clone(),
            _ => state.read(cx).handle.clone(),
        };
        if let Some(build) = self.build.take() {
            self.beside = handle.max_offset().y > px(0.); // last frame's: `prepaint` asks for another when it changed
            let room = Some(gutter(cx)).filter(|w| self.beside && *w > 0.);
            let right = self
                .pad
                .zip(room)
                .map(|(pad, w)| pad.to_pixels(window.rem_size()) + px(w));
            self.child = Some(build(handle.clone(), right));
        }
        self.of.get_or_insert(Scrolled::Handle(handle));
        let id = match &mut self.child {
            Some(c) => c.request_layout(window, cx),
            None => window.request_layout(gpui::Style::default(), [], cx),
        };
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<Bar> {
        if let Some(c) = &mut self.child {
            c.prepaint(window, cx);
        }
        let Some(of) = &self.of else { return Vec::new() };
        if self.pad.is_some() && (of.extent(Axis::Vertical).0 > px(0.)) != self.beside {
            window.request_animation_frame();
        }
        let view = of.viewport();
        [Axis::Vertical, Axis::Horizontal]
            .into_iter()
            .filter_map(|axis| {
                let (max, at) = of.extent(axis);
                let w = if classic(cx) { CLASSIC } else { STRIP };
                let (strip, long) = match axis {
                    Axis::Vertical => (
                        Bounds::new(point(view.right() - px(w), view.top()), size(px(w), view.size.height)),
                        view.size.height,
                    ),
                    Axis::Horizontal => (
                        Bounds::new(point(view.left(), view.bottom() - px(w)), size(view.size.width, px(w))),
                        view.size.width,
                    ),
                };
                let (start, len) = thumb(long.into(), max.into(), at.into())?;
                // the wheel still reaches the list under the thumb
                let hit = window.insert_hitbox(
                    thumb_at(axis, strip, start, len),
                    HitboxBehavior::BlockMouseExceptScroll,
                );
                Some(Bar {
                    axis,
                    track: strip,
                    hit,
                    thumb: (start, len),
                })
            })
            .collect()
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        bars: &mut Vec<Bar>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(c) = &mut self.child {
            c.paint(window, cx);
        }
        let Some(of) = self.of.clone() else { return };
        if bars.is_empty() {
            return;
        }
        let state = window.use_keyed_state(self.key.clone(), cx, |_, _| State::default());
        let view = of.viewport();
        let over = view.contains(&window.mouse_position());
        let drag = state.read(cx).drag;
        state.update(cx, |s, _| s.over = over);
        // shortcut: scrolled from the keyboard with the pointer elsewhere, an auto-hiding bar stays hidden
        let shown = !cx.should_auto_hide_scrollbars() || over || drag.is_some();
        for bar in bars.drain(..) {
            let (axis, track, hit, (start, len)) = (bar.axis, bar.track, bar.hit, bar.thumb);
            if shown {
                let held = drag.is_some_and(|(a, _)| a == axis) || hit.is_hovered(window);
                paint_bar(axis, track, (start, len), held, window, cx);
            }
            let (s, h, o) = (state.clone(), hit.clone(), of.clone());
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !h.is_hovered(window) {
                    return;
                }
                let grab = along(axis, e.position, track.origin) - start;
                o.dragging(true);
                s.update(cx, |s, cx| {
                    s.drag = Some((axis, grab));
                    cx.notify();
                });
                window.prevent_default();
                cx.stop_propagation();
            });
            let (s, o) = (state.clone(), of.clone());
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let Some((a, grab)) = s.read(cx).drag else { return };
                if a != axis {
                    return;
                }
                if e.pressed_button != Some(MouseButton::Left) {
                    o.dragging(false);
                    s.update(cx, |s, cx| {
                        s.drag = None;
                        cx.notify();
                    });
                    return;
                }
                let long = along(axis, track.bottom_right(), track.origin);
                let start = along(axis, e.position, track.origin) - grab;
                o.scroll_to(axis, px(scrolled_for(long, o.extent(axis).0.into(), start)));
                s.update(cx, |_, cx| cx.notify());
            });
        }
        let (s, o) = (state.clone(), of.clone());
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && s.read(cx).drag.is_some() {
                o.dragging(false);
                s.update(cx, |s, cx| {
                    s.drag = None;
                    cx.notify();
                });
            }
        });
        // the pointer arriving or leaving repaints, to show or hide the bar
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && view.contains(&e.position) != state.read(cx).over {
                state.update(cx, |s, cx| {
                    s.over = !s.over;
                    cx.notify();
                });
            }
        });
    }
}

/// The thumb, over its track when the Mac shows its own.
fn paint_bar(axis: Axis, track: Bounds<Pixels>, (start, len): (f32, f32), held: bool, window: &mut Window, cx: &App) {
    let classic = classic(cx);
    let (wide, round) = if classic {
        (CLASSIC, CLASSIC_THUMB)
    } else {
        (STRIP, THUMB)
    };
    let inset = px((wide - round) / 2.);
    let b = track;
    let shape = match axis {
        Axis::Vertical => Bounds::new(point(b.left() + inset, b.top() + px(start)), size(px(round), px(len))),
        Axis::Horizontal => Bounds::new(point(b.left() + px(start), b.top() + inset), size(px(len), px(round))),
    };
    let color = if classic {
        // the Mac's own track with its edges, and thumb
        let light = crate::palette::pal().light();
        let [back, edge, thumb] = if light {
            [0xfafa_faff, 0xe8e8_e8ff, if held { 0x7d7d_7dff } else { 0xc1c1_c1ff }]
        } else {
            [0x2c2c_2cff, 0x3d3d_3dff, if held { 0x9393_93ff } else { 0x6b6b_6bff }]
        };
        window.paint_quad(fill(b, rgba(back)));
        let side = match axis {
            Axis::Vertical => size(px(1.), b.size.height),
            Axis::Horizontal => size(b.size.width, px(1.)),
        };
        window.paint_quad(fill(Bounds::new(b.origin, side), rgba(edge)));
        thumb
    } else {
        (crate::palette::pal().muted << 8) | if held { 0xe0 } else { 0x90 }
    };
    window.paint_quad(fill(shape, rgba(color)).corner_radii(px(round / 2.)));
}

#[cfg(test)]
mod tests {
    use super::{MIN_THUMB, scrolled_for, thumb};

    #[test]
    fn the_thumb_is_the_share_on_screen_and_dragging_it_is_the_inverse() {
        assert_eq!(thumb(100., 0., 0.), None); // nothing more: no bar
        assert_eq!(thumb(100., 100., 0.), Some((0., 50.)));
        assert_eq!(thumb(100., 100., 100.), Some((50., 50.)));
        assert_eq!(thumb(100., 100_000., 0.), Some((0., MIN_THUMB)));
        assert_eq!(scrolled_for(100., 100., 25.), 50.);
        assert_eq!(scrolled_for(100., 100., -9.), 0.);
        assert_eq!(scrolled_for(100., 100., 999.), 100.);
    }
}

#[cfg(test)]
mod reveal_tests {
    use gpui::{
        InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, TestAppContext,
        VisualTestContext, div, px,
    };

    struct Long;

    impl gpui::Render for Long {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            let rows = (0..10_usize).map(|i| {
                crate::widgets::a11y::focus_ring(div().id(("row", i)))
                    .debug_selector(move || format!("row-{i}"))
                    .focusable()
                    .tab_stop(true)
                    .flex_none()
                    .h(px(40.))
            });
            let list = div().id("list").h(px(100.)).flex().flex_col().overflow_y_scroll();
            div().child(super::scroll("list-bar", list.children(rows)))
        }
    }

    #[gpui::test]
    fn tab_scrolls_the_control_it_lands_on_into_view(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| Long);
        let mut v = VisualTestContext::from_window(window.into(), cx);
        v.run_until_parked();
        for _ in 0..8 {
            v.update(|w, cx| crate::widgets::a11y::tab(false, w, cx));
            v.run_until_parked();
        }
        let at = v.debug_bounds("row-7").unwrap();
        assert!(at.top() >= px(0.) && at.bottom() <= px(100.), "{at:?}");
        for _ in 0..7 {
            v.update(|w, cx| crate::widgets::a11y::tab(true, w, cx));
            v.run_until_parked();
        }
        let at = v.debug_bounds("row-0").unwrap();
        assert!(at.top() >= px(0.) && at.bottom() <= px(100.), "{at:?}");
    }
}

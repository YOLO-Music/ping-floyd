//! Today's motion (renderer/tokens.css and style.css) on GPUI. Translating a CSS rule, on any `div().id(..)`:
//!
//! - `button:hover { background: X }`      -> `.hover_ease(|s| s.bg(rgb(X)))`  (same closure as `.hover`)
//! - `:active { .. }`                      -> `.active_ease(|s| ..)`;  `:active { scale: .96 }` -> `.press_scale(0.96)`
//! - `[aria-selected] { .. }` that eases   -> `.selected_ease(on, |s| ..)`
//! - `:hover { translate: 0 -1px }`        -> `.lift(-1.)`
//! - `animation: pf-rise var(--t-2) var(--ease-emph)` -> `.enter(Enter::RISE, T_2)` (`FADE`, `DROP`, `POPOVER`, `Pop`)
//! - leaving (`--t-out`)                   -> keep it in a [`Presence`], draw it with `.leaving(closing)`
//! - an item moving to a new place in a layout    -> [`glide`]
//! - `transition: translate` of one number (a knob, a chevron, the rail's pill) -> [`tween`]
//!
//! Colours, opacity, corner radius and shadows ease; they start from where they are when the state turns back. A settled
//! element asks for no frames; with reduced motion everything jumps. GPUI has no transform for a div: `translate` is a
//! paint offset, and `scale` works only on an element with a set width and height (it resizes it about its middle).
#![allow(missing_docs)] // named after their CSS tokens
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    A11ySubtreeBuilder, AbsoluteLength, AnyElement, App, Background, Bounds, ContentMask, DefiniteLength,
    DispatchPhase, Div, Element, ElementId, Fill, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId,
    Instant, InteractiveElement, Interactivity, IntoElement, LayoutId, Length, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Refineable as _, Rgba, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, point, px,
};

pub const T_1: Duration = Duration::from_millis(120);
pub const T_2: Duration = Duration::from_millis(180);
pub const T_3: Duration = Duration::from_millis(240);
pub const T_OUT: Duration = Duration::from_millis(140);

#[cfg(feature = "smoke")]
thread_local! {
    /// A smoke run's `frames` step holds the motion clock here (`views/drive.rs`).
    pub(crate) static HELD: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// The motion clock: the app's, unless a smoke run holds it.
pub fn now(cx: &App) -> Instant {
    #[cfg(feature = "smoke")]
    if let Some(at) = HELD.get() {
        return at;
    }
    cx.background_executor().now()
}

/// The phase of a looping `with_animation` under a smoke run's held clock (GPUI times those itself); else `x`.
pub fn held_loop(x: f32, period: Duration) -> f32 {
    #[cfg(feature = "smoke")]
    if let Some(at) = HELD.get() {
        static FROM: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let into = at.saturating_duration_since(*FROM.get_or_init(|| at));
        return (into.as_secs_f32() / period.as_secs_f32()).fract();
    }
    let _ = period;
    x
}

/// A CSS `cubic-bezier(x1, y1, x2, y2)`.
#[derive(Debug, Clone, Copy)]
pub struct Ease(f32, f32, f32, f32);

/// --ease
pub const EASE: Ease = Ease(0.2, 0., 0., 1.);
/// --ease-emph
pub const EASE_EMPH: Ease = Ease(0.05, 0.7, 0.1, 1.);
/// --ease-out (for leaving)
pub const EASE_OUT: Ease = Ease(0.3, 0., 0.8, 0.15);

impl Ease {
    /// A curve of a rule's own.
    #[must_use]
    pub const fn css(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self(x1, y1, x2, y2)
    }

    /// The curve's height at time `x` (0..1).
    #[must_use]
    pub fn at(self, x: f32) -> f32 {
        if x <= 0. || x >= 1. {
            return x.clamp(0., 1.);
        }
        let bez = |a: f32, b: f32, t: f32| 3. * (1. - t) * (1. - t) * t * a + 3. * (1. - t) * t * t * b + t * t * t;
        // x(t) only rises, so halving finds it
        let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
        for _ in 0..20 {
            let mid = f32::midpoint(lo, hi);
            if bez(self.0, self.2, mid) < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        bez(self.1, self.3, f32::midpoint(lo, hi))
    }
}

/// One number on its way to a target; retargeting starts from where it is.
#[derive(Debug, Clone, Copy)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    dur: Duration,
    ease: Ease,
}

impl Tween {
    /// Settled at `v`.
    #[must_use]
    pub fn at(v: f32, now: Instant) -> Self {
        Self {
            from: v,
            to: v,
            start: now,
            dur: Duration::ZERO,
            ease: EASE,
        }
    }

    /// Heads for `to` (nothing changes if it already is), taking `dur`.
    pub fn go(&mut self, to: f32, now: Instant, dur: Duration, ease: Ease) {
        if (to - self.to).abs() > f32::EPSILON {
            *self = Self {
                from: self.value(now),
                to,
                start: now,
                dur,
                ease,
            };
        }
    }

    /// Where it is.
    #[must_use]
    pub fn value(&self, now: Instant) -> f32 {
        if self.done(now) {
            return self.to;
        }
        let x = now.duration_since(self.start).as_secs_f32() / self.dur.as_secs_f32();
        self.from + (self.to - self.from) * self.ease.at(x)
    }

    #[must_use]
    pub fn done(&self, now: Instant) -> bool {
        now.duration_since(self.start) >= self.dur
    }
}

/// How an element comes in: today's keyframes.
#[derive(Debug, Clone, Copy)]
pub enum Enter {
    /// Fades in from this many CSS px below (negative: above).
    Slide(f32),
    /// pf-rise on `--ease`, not the emphasized one: an arriving message, the reply bar, the jump pill, the new bar.
    Settle,
    /// A dialog's backdrop: fades only, on the card's `--ease-emph`.
    Dim,
    /// pf-pop: grows from 96% (needs a set width and height, else it only fades).
    Pop,
}

impl Enter {
    pub const FADE: Self = Self::Slide(0.);
    pub const RISE: Self = Self::Slide(8.);
    pub const DROP: Self = Self::Slide(-8.);
    /// A popover or menu under what opened it (`--from: -4px`).
    pub const POPOVER: Self = Self::Slide(-4.);

    fn ease(self) -> Ease {
        match self {
            // popovers and menus too: only dialogs and toasts come in on the emphasized curve
            Self::Slide(0.0 | -4.0) | Self::Settle => EASE,
            _ => EASE_EMPH,
        }
    }
}

/// What is open, kept for [`T_OUT`] after it closes so it can fade: `presence.set(Some(..))` / `set(None)`, then draw
/// [`Presence::get`] with `.leaving(closing)`.
#[derive(Debug)]
pub struct Presence<T> {
    now: Option<T>,
    left: Option<(T, Instant)>,
}

impl<T> Default for Presence<T> {
    fn default() -> Self {
        Self { now: None, left: None }
    }
}

impl<T> Presence<T> {
    pub fn set(&mut self, value: Option<T>, cx: &App) {
        let old = std::mem::replace(&mut self.now, value);
        if self.now.is_some() {
            self.left = None;
        } else if let Some(old) = old {
            self.left = Some((old, now(cx)));
        }
    }

    /// What just closed, for an owner that keeps its own `Option` of the open one. Draw [`Self::get`] with
    /// `.leaving(true)` and [`Self::clear`] it once that is `None`.
    pub fn dismiss(&mut self, value: T, cx: &App) {
        self.now = Some(value);
        self.set(None, cx);
    }

    /// Drops what left (it may hold an entity or a focus handle).
    pub fn clear(&mut self) {
        (self.now, self.left) = (None, None);
    }

    /// The open one.
    #[must_use]
    pub fn open(&self) -> Option<&T> {
        self.now.as_ref()
    }

    /// The open one, to change.
    pub fn open_mut(&mut self) -> Option<&mut T> {
        self.now.as_mut()
    }

    /// What to draw, and whether it is on its way out. While it is, the owner must render again after [`T_OUT`]; the
    /// `.leaving` fade's frames do that.
    #[must_use]
    pub fn get(&self, cx: &App) -> Option<(&T, bool)> {
        if let Some(v) = &self.now {
            return Some((v, false));
        }
        let (v, at) = self.left.as_ref()?;
        let gone = cx.reduce_motion() || now(cx).duration_since(*at) >= T_OUT;
        (!gone).then_some((v, true))
    }
}

#[derive(Default)]
struct Look {
    hover: Option<Box<StyleRefinement>>,
    active: Option<Box<StyleRefinement>>,
    selected: Option<(bool, Box<StyleRefinement>)>,
    scale: Option<f32>,
    lift: f32,
    enter: Option<(Enter, Duration)>,
    leaving: bool,
}

struct State {
    hover: Tween,
    active: Tween,
    selected: Tween,
    enter: Tween,
    leave: Tween,
    hovered: bool,
    pressed: bool,
}

/// A `div().id(..)` whose look eases. It chains like the element it wraps.
pub struct Eased {
    el: Stateful<Div>,
    look: Look,
    state: Option<Rc<RefCell<State>>>,
    offset: f32,
}

/// The motion methods, on a `Stateful<Div>` and on [`Eased`] itself.
pub trait Motion: Sized {
    fn eased(self) -> Eased;

    /// `.hover(..)` that eases over `--t-1`.
    fn hover_ease(self, f: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Eased {
        let mut e = self.eased();
        e.look.hover = Some(Box::new(f(StyleRefinement::default())));
        e
    }

    /// While the button is held on it.
    fn active_ease(self, f: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Eased {
        let mut e = self.eased();
        e.look.active = Some(Box::new(f(StyleRefinement::default())));
        e
    }

    /// While `on`; eases when `on` flips.
    fn selected_ease(self, on: bool, f: impl FnOnce(StyleRefinement) -> StyleRefinement) -> Eased {
        let mut e = self.eased();
        e.look.selected = Some((on, Box::new(f(StyleRefinement::default()))));
        e
    }

    /// Shrinks to `k` while pressed (a set width and height only).
    fn press_scale(self, k: f32) -> Eased {
        let mut e = self.eased();
        e.look.scale = Some(k);
        e
    }

    /// Moves `y` CSS px under the pointer.
    fn lift(self, y: f32) -> Eased {
        let mut e = self.eased();
        e.look.lift = y;
        e
    }

    /// Plays `how` once, when it first appears.
    fn enter(self, how: Enter, dur: Duration) -> Eased {
        let mut e = self.eased();
        e.look.enter = Some((how, dur));
        e
    }

    /// Fading out (`--t-out`) and taking no clicks. See [`Presence`].
    fn leaving(self, leaving: bool) -> Eased {
        let mut e = self.eased();
        e.look.leaving = leaving;
        e
    }
}

impl Motion for Stateful<Div> {
    fn eased(self) -> Eased {
        Eased {
            el: self,
            look: Look::default(),
            state: None,
            offset: 0.,
        }
    }
}

impl Motion for Eased {
    fn eased(self) -> Eased {
        self
    }
}

impl Styled for Eased {
    fn style(&mut self) -> &mut StyleRefinement {
        self.el.style()
    }
}

impl InteractiveElement for Eased {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.el.interactivity()
    }
}

impl StatefulInteractiveElement for Eased {}

impl ParentElement for Eased {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.el.extend(elements);
    }
}

/// CSS interpolates colours premultiplied: fading to transparent keeps the hue.
pub(crate) fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    let alpha = a.a + (b.a - a.a) * t;
    if alpha <= 0. {
        return Hsla::from(Rgba { a: 0., ..b });
    }
    let ch = |x: f32, y: f32| (x * a.a + (y * b.a - x * a.a) * t) / alpha;
    Rgba {
        r: ch(a.r, b.r),
        g: ch(a.g, b.g),
        b: ch(a.b, b.b),
        a: alpha,
    }
    .into()
}

fn solid(f: Option<&Fill>) -> Option<Hsla> {
    f.and_then(Fill::color).and_then(|b| b.as_solid())
}

/// `over` laid on `base`, `t` of the way. `ink` is the inherited text colour.
fn blend(base: &mut StyleRefinement, over: &StyleRefinement, t: f32, ink: Hsla, rem: Pixels) {
    if t <= 0. {
        return;
    }
    let from = base.clone();
    base.refine(over);
    if t >= 1. {
        return;
    }
    let clear = |c: Hsla| Hsla { a: 0., ..c };
    if let Some(to) = solid(over.background.as_ref()) {
        let a = solid(from.background.as_ref()).unwrap_or_else(|| clear(to));
        base.background = Some(Fill::Color(Background::from(mix(a, to, t))));
    }
    if let Some(to) = over.border_color {
        base.border_color = Some(mix(from.border_color.unwrap_or_else(|| clear(to)), to, t));
    }
    if let Some(to) = over.text.color {
        base.text.color = Some(mix(from.text.color.unwrap_or(ink), to, t));
    }
    if let Some(to) = over.opacity {
        let a = from.opacity.unwrap_or(1.);
        base.opacity = Some(a + (to - a) * t);
    }
    if let Some(to) = &over.box_shadow {
        let mut s = to.clone();
        for x in &mut s {
            x.color.a *= t;
        }
        if from.box_shadow.is_none() {
            base.box_shadow = Some(s);
        }
    }
    let radius = |a: Option<AbsoluteLength>, b: Option<AbsoluteLength>| {
        b.map(|b| {
            let a = a.map_or(0., |a| f32::from(a.to_pixels(rem)));
            AbsoluteLength::Pixels(px(a + (f32::from(b.to_pixels(rem)) - a) * t))
        })
        .or(a)
    };
    let (a, b, c) = (from.corner_radii, &over.corner_radii, &mut base.corner_radii);
    c.top_left = radius(a.top_left, b.top_left);
    c.top_right = radius(a.top_right, b.top_right);
    c.bottom_left = radius(a.bottom_left, b.bottom_left);
    c.bottom_right = radius(a.bottom_right, b.bottom_right);
}

/// CSS `scale` for an element with a set size: smaller, with margins that keep its neighbours where they are.
#[allow(clippy::many_single_char_names)] // width, height, offsets
fn scale(s: &mut StyleRefinement, k: f32, rem: Pixels) {
    let fixed = |l: Option<Length>| match l {
        Some(Length::Definite(DefiniteLength::Absolute(a))) => Some(f32::from(a.to_pixels(rem))),
        _ => None,
    };
    let (Some(w), Some(h)) = (fixed(s.size.width), fixed(s.size.height)) else {
        return;
    };
    let len = |v: f32| Some(Length::from(px(v)));
    s.size.width = len(w * k);
    s.size.height = len(h * k);
    let (x, y) = (w * (1. - k) / 2., h * (1. - k) / 2.);
    let add = |m: Option<Length>, d: f32| len(fixed(m).unwrap_or(0.) + d);
    s.margin.left = add(s.margin.left, x);
    s.margin.right = add(s.margin.right, x);
    s.margin.top = add(s.margin.top, y);
    s.margin.bottom = add(s.margin.bottom, y);
}

impl Eased {
    /// Writes this frame's look into the element, and asks for the next frame while anything moves.
    fn step(&mut self, id: &GlobalElementId, window: &mut Window, cx: &mut App) {
        let now = self::now(cx);
        let still = cx.reduce_motion();
        let dur = |d: Duration| if still { Duration::ZERO } else { d };
        let target = |on: bool| if on { 1. } else { 0. };
        let look = &self.look;
        let state = window.with_element_state(id, |old: Option<Rc<RefCell<State>>>, _| {
            let s = old.unwrap_or_else(|| {
                Rc::new(RefCell::new(State {
                    hover: Tween::at(0., now),
                    active: Tween::at(0., now),
                    // already picked when it appears: no fade
                    selected: Tween::at(target(look.selected.as_ref().is_some_and(|s| s.0)), now),
                    enter: Tween::at(target(look.enter.is_none()), now),
                    leave: Tween::at(0., now),
                    hovered: false,
                    pressed: false,
                }))
            });
            (s.clone(), s)
        });
        let rem = window.rem_size();
        let ink = window.text_style().color;
        let mut s = state.borrow_mut();
        let (hovered, pressed) = (s.hovered && !look.leaving, s.pressed);
        s.hover.go(target(hovered), now, dur(T_1), EASE);
        s.active.go(target(pressed), now, dur(T_1), EASE);
        if let Some((on, _)) = &look.selected {
            s.selected.go(target(*on), now, dur(T_1), EASE);
        }
        if let Some((how, d)) = look.enter {
            s.enter.go(1., now, dur(d), how.ease());
        }
        s.leave.go(target(look.leaving), now, dur(T_OUT), EASE_OUT);

        let style = self.el.style();
        if let Some((_, over)) = &look.selected {
            blend(style, over, s.selected.value(now), ink, rem);
        }
        let h = s.hover.value(now);
        if let Some(over) = &look.hover {
            blend(style, over, h, ink, rem);
        }
        let a = s.active.value(now);
        if let Some(over) = &look.active {
            blend(style, over, a, ink, rem);
        }
        if let Some(k) = look.scale
            && a > 0.
        {
            scale(style, 1. - (1. - k) * a, rem);
        }
        self.offset = look.lift * h;
        let (inn, out) = (s.enter.value(now), s.leave.value(now));
        let slide = match look.enter {
            Some((Enter::Slide(y), _)) => Some(y),
            Some((Enter::Settle, _)) => Some(8.),
            Some((Enter::Dim, _)) => Some(0.),
            _ => None,
        };
        match slide {
            Some(y) => {
                self.offset += y * (1. - inn) + y.clamp(-4., 4.) * out;
                if inn < 1. {
                    style.opacity = Some(style.opacity.unwrap_or(1.) * inn);
                }
            }
            None if matches!(look.enter, Some((Enter::Pop, _))) && inn < 1. => {
                scale(style, 0.96 + 0.04 * inn, rem);
                style.opacity = Some(style.opacity.unwrap_or(1.) * inn);
            }
            _ => {}
        }
        if out > 0. {
            style.opacity = Some(style.opacity.unwrap_or(1.) * (1. - out));
        }
        let moving = look.leaving
            || !(s.hover.done(now)
                && s.active.done(now)
                && s.selected.done(now)
                && s.enter.done(now)
                && s.leave.done(now));
        drop(s);
        if moving {
            window.request_animation_frame();
        }
        self.state = Some(state);
    }

    fn follows_the_pointer(&self) -> bool {
        self.look.hover.is_some() || self.look.active.is_some() || self.look.scale.is_some() || self.look.lift != 0.
    }
}

impl Element for Eased {
    type RequestLayoutState = <Stateful<Div> as Element>::RequestLayoutState;
    type PrepaintState = (<Stateful<Div> as Element>::PrepaintState, Option<Hitbox>);

    fn id(&self) -> Option<ElementId> {
        Element::id(&self.el)
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        self.el.source_location()
    }

    fn a11y_role(&self) -> Option<gpui::accesskit::Role> {
        self.el.a11y_role()
    }

    fn write_a11y_info(&self, node: &mut gpui::accesskit::Node) {
        self.el.write_a11y_info(node);
    }

    fn a11y_synthetic_children(&mut self, prepaint: &mut Self::PrepaintState, builder: &mut A11ySubtreeBuilder) {
        Element::a11y_synthetic_children(&mut self.el, &mut prepaint.0, builder);
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        if let Some(id) = id {
            self.step(id, window, cx);
        }
        self.el.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        mut bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let at = bounds;
        let by = point(px(0.), px(self.offset * f32::from(window.rem_size()) / 16.));
        bounds.origin += by;
        // on the way out it takes no clicks, today's `pointer-events: none`: its hitboxes get an empty mask, so
        // the pointer goes through to what is under it
        let mask = self.look.leaving.then(|| ContentMask {
            bounds: Bounds::new(point(px(-1e6), px(-1e6)), gpui::Size::default()),
        });
        let inner = window.with_content_mask(mask, |w| {
            w.with_element_offset(by, |w| self.el.prepaint(id, inspector, bounds, layout, w, cx))
        });
        // over the element: it only watches (where it is laid out, not lifted)
        let hitbox = (!self.look.leaving && self.follows_the_pointer())
            .then(|| window.insert_hitbox(at, HitboxBehavior::Normal));
        (inner, hitbox)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        mut bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        bounds.origin.y += px(self.offset * f32::from(window.rem_size()) / 16.);
        self.el
            .paint(id, inspector, bounds, layout, &mut prepaint.0, window, cx);
        let (Some(state), Some(hitbox)) = (self.state.clone(), prepaint.1.clone()) else {
            return;
        };
        // it may have appeared, or scrolled, under a pointer that never moved
        let over = hitbox.is_hovered(window) && !cx.has_active_drag();
        if state.borrow().hovered != over {
            state.borrow_mut().hovered = over;
            window.request_animation_frame();
        }
        let view = window.current_view();
        let (s, h) = (state.clone(), hitbox.clone());
        window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
            let over = h.is_hovered(window) && !cx.has_active_drag();
            if phase == DispatchPhase::Capture && s.borrow().hovered != over {
                s.borrow_mut().hovered = over;
                cx.notify(view);
            }
        });
        let s = state.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture && e.button != MouseButton::Left {
                cx.set_global(Pressed(None)); // a right-click's menu opens at the pointer
            } else if phase == DispatchPhase::Capture && hitbox.is_hovered(window) {
                Pressed::note(e.position, hitbox.bounds, cx);
                s.borrow_mut().pressed = true;
                cx.notify(view);
            }
        });
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && state.borrow().pressed {
                state.borrow_mut().pressed = false;
                cx.notify(view);
            }
        });
    }
}

/// The button under the last left press (the innermost one), for a menu to open under or over it.
#[derive(Default)]
pub struct Pressed(pub Option<(Point<Pixels>, Bounds<Pixels>)>);

impl gpui::Global for Pressed {}

impl Pressed {
    fn note(press: Point<Pixels>, bounds: Bounds<Pixels>, cx: &mut App) {
        let size = |b: Bounds<Pixels>| f32::from(b.size.width) * f32::from(b.size.height);
        let held = cx.try_global::<Self>().and_then(|p| p.0);
        if held.is_none_or(|(at, b)| at != press || size(bounds) < size(b)) {
            cx.set_global(Self(Some((press, bounds))));
        }
    }
}

/// One number that eases to `target` (from where it was): `build` draws with its value of this frame. It appears settled.
pub fn tween(
    id: impl Into<ElementId>,
    target: f32,
    dur: Duration,
    build: impl FnOnce(f32) -> AnyElement + 'static,
) -> Tweened {
    Tweened {
        id: id.into(),
        target,
        dur,
        build: Some(Box::new(build)),
    }
}

/// See [`tween`].
pub struct Tweened {
    id: ElementId,
    target: f32,
    dur: Duration,
    build: Option<Box<dyn FnOnce(f32) -> AnyElement>>,
}

impl Element for Tweened {
    type RequestLayoutState = Option<AnyElement>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let now = self::now(cx);
        let (target, dur) = (self.target, if cx.reduce_motion() { Duration::ZERO } else { self.dur });
        let value = id.map_or(target, |id| {
            let (value, done) = window.with_element_state(id, |old: Option<Tween>, _| {
                let mut t = old.unwrap_or_else(|| Tween::at(target, now));
                t.go(target, now, dur, EASE);
                ((t.value(now), t.done(now)), t)
            });
            if !done {
                window.request_animation_frame();
            }
            value
        });
        let mut child = self.build.take().map(|b| b(value));
        let layout = match &mut child {
            Some(c) => c.request_layout(window, cx),
            None => window.request_layout(gpui::Style::default(), [], cx),
        };
        (layout, child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(c) = child {
            c.prepaint(window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut Self::RequestLayoutState,
        (): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(c) = child {
            c.paint(window, cx);
        }
    }
}

/// Draws `child` gliding from where it was laid out last to where it is now (a call tile taking its new place). A first
/// appearance, a scroll or a change of `space` (the room it is laid out in) jumps.
pub fn glide(id: impl Into<ElementId>, space: (f32, f32), child: impl IntoElement) -> Glide {
    Glide {
        id: id.into(),
        space,
        child: child.into_any_element(),
    }
}

/// See [`glide`].
pub struct Glide {
    id: ElementId,
    space: (f32, f32),
    child: AnyElement,
}

/// Where an element was laid out, in how much room, and the way there on each axis.
#[derive(Debug, Clone, Copy)]
struct Place {
    space: (f32, f32),
    x: Tween,
    y: Tween,
}

impl Place {
    /// Takes this frame's layout position: how far from it to draw, and whether it has arrived.
    fn step(
        old: Option<Self>,
        space: (f32, f32),
        to: (f32, f32),
        now: Instant,
        dur: Duration,
    ) -> (Self, (f32, f32), bool) {
        let mut p = old.filter(|p| p.space == space).unwrap_or_else(|| Self {
            space,
            x: Tween::at(to.0, now),
            y: Tween::at(to.1, now),
        });
        p.x.go(to.0, now, dur, EASE);
        p.y.go(to.1, now, dur, EASE);
        let off = (p.x.value(now) - to.0, p.y.value(now) - to.1);
        (p, off, p.x.done(now) && p.y.done(now))
    }
}

impl Element for Glide {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let now = now(cx);
        let dur = if cx.reduce_motion() { Duration::ZERO } else { T_2 };
        // without the scroll offset, so scrolling doesn't count as a move
        let at = bounds.origin - window.element_offset();
        let space = self.space;
        let off = id.map_or((0., 0.), |id| {
            let (off, done) = window.with_element_state(id, |old: Option<Place>, _| {
                let (place, off, done) = Place::step(old, space, (f32::from(at.x), f32::from(at.y)), now, dur);
                ((off, done), place)
            });
            if !done {
                window.request_animation_frame();
            }
            off
        });
        window.with_element_offset(point(px(off.0), px(off.1)), |w| self.child.prepaint(w, cx));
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
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_start_and_end_where_css_does() {
        for e in [EASE, EASE_EMPH, EASE_OUT] {
            assert!(e.at(0.).abs() < 1e-3 && (e.at(1.) - 1.).abs() < 1e-3);
        }
        assert!(EASE.at(0.5) > 0.8, "--ease is mostly there half way");
        assert!(EASE_OUT.at(0.5) < 0.3, "--ease-out leaves late");
    }

    #[test]
    fn a_tween_turns_back_from_where_it_is() {
        let now = Instant::now();
        let mut t = Tween::at(0., now);
        t.go(1., now, T_1, EASE);
        let mid = now + T_1 / 4;
        let v = t.value(mid);
        assert!(v > 0. && v < 1. && !t.done(mid));
        t.go(0., mid, T_1, EASE);
        assert!((t.value(mid) - v).abs() < 1e-6);
        assert!(t.done(mid + T_1) && t.value(mid + T_1) == 0.);
    }

    #[gpui::test]
    fn what_closed_stays_for_t_out(cx: &mut gpui::TestAppContext) {
        let mut p = Presence::default();
        cx.update(|cx| p.set(Some(1), cx));
        cx.update(|cx| p.set(None, cx));
        assert_eq!(
            cx.read(|cx| p.get(cx).map(|(v, closing)| (*v, closing))),
            Some((1, true))
        );
        cx.executor().advance_clock(T_OUT);
        assert!(cx.read(|cx| p.get(cx).is_none()));
    }

    #[test]
    fn a_tile_that_moved_starts_where_it_was_and_arrives() {
        let now = Instant::now();
        let (p, off, done) = Place::step(None, (800., 600.), (10., 20.), now, T_2);
        assert!(off == (0., 0.) && done, "it appears in place");
        let (p, off, done) = Place::step(Some(p), (800., 600.), (110., 20.), now, T_2);
        assert!(off == (-100., 0.) && !done);
        let (p, off, done) = Place::step(Some(p), (800., 600.), (110., 20.), now + T_2, T_2);
        assert!(off == (0., 0.) && done);
        let (_, off, done) = Place::step(Some(p), (900., 600.), (300., 20.), now + T_2, T_2);
        assert!(off == (0., 0.) && done, "a resized area jumps");
    }

    #[test]
    fn a_half_faded_fill_keeps_its_hue() {
        let red: Hsla = gpui::rgb(0xff_0000).into();
        let c = Rgba::from(mix(Hsla { a: 0., ..red }, red, 0.5));
        assert!(c.r > 0.99 && c.g < 0.01 && (c.a - 0.5).abs() < 0.01);
    }
}

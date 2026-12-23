//! A horizontal slider. Mouse, arrow keys, and the screen-reader actions Increment, Decrement and
//! `SetValue` all call the same `on_change`.
use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AccessibleAction, App, Bounds, DispatchPhase, ElementId, InteractiveElement, MouseButton, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Role, StatefulInteractiveElement, Styled, Window, canvas, div, rgb,
};

/// A slider's range and step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slider {
    /// Smallest value.
    pub min: f64,
    /// Largest value.
    pub max: f64,
    /// Arrow-key and Increment/Decrement step.
    pub step: f64,
}

impl Slider {
    /// `value` moved by `steps` steps, kept in range.
    #[must_use]
    pub fn nudged(&self, value: f64, steps: f64) -> f64 {
        self.clamp(value + steps * self.step)
    }

    /// `v` kept in range; NaN becomes `min`.
    #[must_use]
    pub fn clamp(&self, v: f64) -> f64 {
        if v.is_nan() {
            self.min
        } else {
            v.clamp(self.min, self.max)
        }
    }

    /// The value at `x` pixels along a track `width` pixels wide.
    #[must_use]
    pub fn at(&self, x: f32, width: f32) -> f64 {
        if width <= 0.0 {
            return self.min;
        }
        self.clamp(self.min + f64::from((x / width).clamp(0.0, 1.0)) * (self.max - self.min))
    }
}

/// A slider named `label` showing `value`; `on_change` gets each new value.
pub fn slider(
    id: impl Into<ElementId>,
    label: &str,
    value: f64,
    range: Slider,
    on_change: impl Fn(f64, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    slider_tinted(
        id,
        label,
        value,
        range,
        on_change,
        window,
        cx,
        crate::palette::pal().accent,
    )
}

/// `slider` with its fill in `fill` (a jam track's colour).
#[allow(clippy::too_many_arguments)] // one control
pub fn slider_tinted(
    id: impl Into<ElementId>,
    label: &str,
    value: f64,
    range: Slider,
    on_change: impl Fn(f64, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
    fill: u32,
) -> gpui::Stateful<gpui::Div> {
    build(
        id.into(),
        label,
        value,
        range,
        &(Rc::new(on_change) as OnChange),
        window,
        cx,
        fill,
        false,
    )
}

/// `slider_tinted` with the mixer fader's cap, lying on its side, for a knob (a jam track's volume).
#[allow(clippy::too_many_arguments)] // one control
pub fn slider_capped(
    id: impl Into<ElementId>,
    label: &str,
    value: f64,
    range: Slider,
    on_change: impl Fn(f64, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
    fill: u32,
) -> gpui::Stateful<gpui::Div> {
    build(
        id.into(),
        label,
        value,
        range,
        &(Rc::new(on_change) as OnChange),
        window,
        cx,
        fill,
        true,
    )
}

/// A double-click on `slider` runs `reset`, as on a fader or a knob.
pub fn resets(
    slider: gpui::Stateful<gpui::Div>,
    reset: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let reset = Rc::new(reset);
    slider.on_mouse_down(MouseButton::Left, move |e, window, cx| {
        if e.click_count == 2 {
            let reset = reset.clone();
            // after the press has set the value under the pointer
            window.defer(cx, move |w, cx| reset(w, cx));
        }
    })
}

type OnChange = Rc<dyn Fn(f64, &mut Window, &mut App)>;

#[allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::fn_params_excessive_bools
)] // one control: track, thumb, keys, drag
fn build(
    id: ElementId,
    label: &str,
    value: f64,
    range: Slider,
    cb: &OnChange,
    window: &mut Window,
    cx: &mut App,
    fill: u32,
    capped: bool,
) -> gpui::Stateful<gpui::Div> {
    // The track's bounds: written by the canvas in prepaint, read by mouse events.
    let track = window
        .use_keyed_state(
            ElementId::NamedChild(std::sync::Arc::new(id.clone()), "track".into()),
            cx,
            |_, _| Rc::new(Cell::new(Bounds::<Pixels>::default())),
        )
        .read(cx)
        .clone();
    let frac = if range.max > range.min {
        ((value - range.min) / (range.max - range.min)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let at_mouse = {
        let (track, cb) = (track.clone(), cb.clone());
        move |x: Pixels, w: &mut Window, cx: &mut App| {
            let b = track.get();
            cb(range.at(f32::from(x - b.left()), f32::from(b.size.width)), w, cx);
        }
    };
    // A drag follows the pointer anywhere in the window until the button is released.
    // kept across renders: the press re-renders the slider, and the drag goes on in the frames after it
    let dragging = window
        .use_keyed_state(
            ElementId::NamedChild(std::sync::Arc::new(id.clone()), "drag".into()),
            cx,
            |_, _| Rc::new(Cell::new(false)),
        )
        .read(cx)
        .clone();
    let (up, down, set, keys) = (cb.clone(), cb.clone(), cb.clone(), cb.clone());
    div()
        .id(id)
        .key_context("Slider")
        .role(Role::Slider)
        .aria_label(label.to_string())
        .aria_numeric_value(value)
        .aria_min_numeric_value(range.min)
        .aria_max_numeric_value(range.max)
        .aria_numeric_value_step(range.step)
        .focusable()
        .tab_stop(true)
        .on_a11y_action(AccessibleAction::Increment, move |_, w, cx| {
            up(range.nudged(value, 1.0), w, cx);
        })
        .on_a11y_action(AccessibleAction::Decrement, move |_, w, cx| {
            down(range.nudged(value, -1.0), w, cx);
        })
        // UIA RangeValue.SetValue and VoiceOver's set-value both arrive as SetValue with a number
        .on_a11y_action(AccessibleAction::SetValue, move |data, w, cx| {
            if let Some(accesskit::ActionData::NumericValue(v)) = data {
                set(range.clamp(*v), w, cx);
            }
        })
        .on_key_down(move |e, w, cx| {
            let steps = match e.keystroke.key.as_str() {
                "right" | "up" => 1.0,
                "left" | "down" => -1.0,
                "pageup" => 10.0,
                "pagedown" => -10.0,
                _ => return,
            };
            keys(range.nudged(value, steps), w, cx);
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, {
            let (at, dragging) = (at_mouse.clone(), dragging.clone());
            move |e, w, cx| {
                dragging.set(true);
                at(e.position.x, w, cx);
            }
        })
        .w(gpui::rems(200. / 16.))
        .h(gpui::rems(24. / 16.))
        .relative()
        .rounded_full()
        .focus_visible(|s| s.shadow(vec![crate::mixer::look::ring()]))
        // the 4 px well the fill runs in
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(gpui::rems(10. / 16.))
                .h(gpui::rems(4. / 16.))
                .rounded_full()
                .overflow_hidden()
                .bg(rgb(crate::mixer::look::well_color()))
                .child(div().h_full().w(gpui::relative(frac as f32)).bg(rgb(fill))),
        )
        .child(
            canvas(
                move |b, _, _| track.set(b),
                move |_, (), window, _| {
                    let (d, at) = (dragging.clone(), at_mouse.clone());
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                        if phase == DispatchPhase::Capture && d.get() {
                            at(e.position.x, w, cx);
                        }
                    });
                    let d = dragging.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| d.set(false));
                },
            )
            .size_full()
            .absolute(),
        )
        .child(if capped { cap(frac as f32) } else { thumb(frac as f32) })
}

/// The 14 px thumb, kept inside the track.
fn thumb(frac: f32) -> gpui::Div {
    div()
        .absolute()
        .top(gpui::rems(5. / 16.))
        .left(gpui::relative(frac))
        .ml(gpui::rems(-7. * frac / 8.))
        .size(gpui::rems(14. / 16.))
        .rounded_full()
        .bg(rgb(0xff_ffff)) // --knob, in every theme
        // today's light ring, so a white knob shows on a white card
        .when(crate::mixer::look::light(), |d| {
            d.border_1().border_color(rgb(crate::palette::pal().secondary))
        })
        .shadow(vec![crate::mixer::look::shadow(1., 3., 0.4, false)])
}

/// The fader's metal cap on its side: 10 × 16, a dark reading line on the value.
fn cap(frac: f32) -> gpui::Div {
    let (top, bottom, rim) = if crate::mixer::look::light() {
        (0xff_ffff, 0xd5_d8dd, 0x8a_9099)
    } else {
        (0xe9_ebee, 0x9a_a0a8, 0x2a_2c30)
    };
    div()
        .absolute()
        .top(gpui::rems(0.))
        .bottom(gpui::rems(0.))
        .left(gpui::relative(frac))
        .ml(gpui::rems(-10. * frac / 16.))
        .w(gpui::rems(10. / 16.))
        .rounded(gpui::rems(3. / 16.))
        .border_1()
        .border_color(rgb(rim))
        .bg(gpui::linear_gradient(
            90.,
            gpui::linear_color_stop(rgb(top), 0.),
            gpui::linear_color_stop(rgb(bottom), 1.),
        ))
        .shadow(vec![crate::mixer::look::shadow(1., 3., 0.45, false)])
        .flex()
        .justify_center()
        .child(div().w(gpui::px(2.)).h_full().bg(rgb(0x1b_1d20)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Slider = Slider {
        min: 0.0,
        max: 100.0,
        step: 5.0,
    };

    #[test]
    fn nudges_and_clamps() {
        assert_eq!(S.nudged(50.0, 1.0), 55.0);
        assert_eq!(S.nudged(98.0, 1.0), 100.0);
        assert_eq!(S.nudged(2.0, -1.0), 0.0);
        assert_eq!(S.clamp(f64::NAN), 0.0);
        assert_eq!(S.clamp(80.0), 80.0);
    }

    #[test]
    fn maps_pixels_to_values() {
        assert_eq!(S.at(100.0, 200.0), 50.0);
        assert_eq!(S.at(-10.0, 200.0), 0.0);
        assert_eq!(S.at(500.0, 200.0), 100.0);
        assert_eq!(S.at(10.0, 0.0), 0.0);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod reset_tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{
        Context, InteractiveElement as _, IntoElement, Modifiers, MouseButton, MouseDownEvent, ParentElement as _,
        Render, Styled as _, TestAppContext, Window, div, point, px,
    };

    use super::{Slider, resets, slider};

    struct View(Rc<RefCell<Vec<f64>>>);

    impl Render for View {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let range = Slider {
                min: 0.0,
                max: 10.0,
                step: 1.0,
            };
            let (set, back) = (self.0.clone(), self.0.clone());
            let s = slider(
                "s",
                "S",
                3.0,
                range,
                move |v, _, _| set.borrow_mut().push(v),
                window,
                cx,
            );
            let s = resets(s.debug_selector(|| "s".into()), move |_, _| {
                back.borrow_mut().push(-1.0);
            });
            div().w(px(300.)).child(s)
        }
    }

    #[gpui::test]
    fn a_double_click_resets_after_the_press(cx: &mut TestAppContext) {
        let got = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view(|_, _| View(got.clone()));
        let at = cx.debug_bounds("s").unwrap().center();
        cx.simulate_click(point(at.x, at.y), Modifiers::none());
        assert!(!got.borrow().contains(&-1.0), "one click only sets");
        cx.simulate_event(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            click_count: 2,
            ..MouseDownEvent::default()
        });
        cx.run_until_parked();
        assert_eq!(got.borrow().last(), Some(&-1.0));
    }
}

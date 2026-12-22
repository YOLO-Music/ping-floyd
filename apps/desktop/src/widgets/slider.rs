//! A horizontal slider. Mouse, arrow keys, and the screen-reader actions Increment, Decrement and
//! `SetValue` all call the same `on_change`.
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AccessibleAction, App, Bounds, DispatchPhase, ElementId, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Role, StatefulInteractiveElement, Styled, Window, canvas, div,
    rgb,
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
#[allow(clippy::too_many_arguments)]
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
    let knob = |frac: f32| {
        // the 14 px thumb, kept inside the track
        div()
            .absolute()
            .top(gpui::rems(5. / 16.))
            .left(gpui::relative(frac))
            .ml(gpui::rems(-7. * frac / 8.))
            .size(gpui::rems(14. / 16.))
            .rounded_full()
            .bg(rgb(crate::palette::pal().text))
            .shadow(vec![crate::mixer::look::shadow(1., 3., 0.4, false)])
    };
    bar(id, label, value, range, on_change, window, cx, fill, knob)
}

/// A level: the console's fader cap lying down, where there is no height for `fader`. Its fill is `fill`.
#[allow(clippy::too_many_arguments)]
pub fn level_slider(
    id: impl Into<ElementId>,
    label: &str,
    value: f64,
    range: Slider,
    on_change: impl Fn(f64, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
    fill: u32,
) -> gpui::Stateful<gpui::Div> {
    let cap = |frac: f32| {
        super::fader::metal(false)
            .absolute()
            .top(gpui::rems(2. / 16.))
            .left(gpui::relative(frac))
            .ml(gpui::rems(-14. * frac / 16.))
            .w(gpui::rems(14. / 16.))
            .h(gpui::rems(20. / 16.))
            .flex()
            .justify_center()
            .child(div().w(gpui::px(2.)).h_full().bg(rgb(0x1b_1d20)))
    };
    bar(id, label, value, range, on_change, window, cx, fill, cap)
}

#[allow(clippy::too_many_lines, clippy::too_many_arguments)] // one control: track, thumb, keys, drag
fn bar<T: IntoElement>(
    id: impl Into<ElementId>,
    label: &str,
    value: f64,
    range: Slider,
    on_change: impl Fn(f64, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
    fill: u32,
    thumb: impl FnOnce(f32) -> T,
) -> gpui::Stateful<gpui::Div> {
    let id: ElementId = id.into();
    // The track's bounds: written by the canvas in prepaint, read by mouse events.
    let track = window
        .use_keyed_state(
            ElementId::NamedChild(std::sync::Arc::new(id.clone()), "track".into()),
            cx,
            |_, _| Rc::new(Cell::new(Bounds::<Pixels>::default())),
        )
        .read(cx)
        .clone();
    let cb = Rc::new(on_change);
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
        .child(thumb(frac as f32))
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

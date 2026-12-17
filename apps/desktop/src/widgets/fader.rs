//! A strip's vertical fader in dB, 30 × 240 at any window size (fader.ts `uiFader`): drag, arrow keys (Alt or
//! Option for fine steps), Page keys, a double-click back to 0 dB, and the screen-reader actions; its value text
//! is the pill's (`−∞`, `+3.0 dB`). A meter can sit in it, drawn on the same scale.
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AccessibleAction, AnyElement, App, Bounds, DispatchPhase, ElementId, InteractiveElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Role, StatefulInteractiveElement, Styled, Window, canvas, div,
    px, rgb,
};

/// The fader's bottom: −∞ (fader.ts `FLOOR`).
pub const FLOOR_DB: f64 = -60.0;
/// Its width and height.
pub const FADER_W: f32 = 30.0;
/// Its height.
pub const FADER_H: f32 = 240.0;
const STEP: f64 = 0.5;
const FINE: f64 = 0.1;

/// Where `db` sits from the bottom, 0 to 1, on a fader topping out at `max`: the meter uses the same scale.
#[must_use]
pub fn fraction(db: f64, max: f64) -> f64 {
    if db.is_nan() || max <= FLOOR_DB {
        return 0.0;
    }
    ((db - FLOOR_DB) / (max - FLOOR_DB)).clamp(0.0, 1.0)
}

/// The value `y` pixels from the top of a track `h` pixels tall, in half-dB steps.
#[must_use]
pub fn at(y: f32, h: f32, max: f64) -> f64 {
    if h <= 0.0 {
        return FLOOR_DB;
    }
    let up = 1.0 - f64::from((y / h).clamp(0.0, 1.0));
    ((FLOOR_DB + up * (max - FLOOR_DB)) / STEP).round() * STEP
}

/// `value` moved by `steps`, kept between −∞ and `max`.
#[must_use]
pub fn nudged(value: f64, steps: f64, fine: bool, max: f64) -> f64 {
    let step = if fine { FINE } else { STEP };
    let v = if value.is_nan() { 0.0 } else { value };
    (v + steps * step).clamp(FLOOR_DB, max)
}

/// A fader named `label`, at `value` dB (up to `max`), saying `text`; `on_change` gets each new dB value.
/// `inside` draws over the track (a meter).
#[allow(clippy::too_many_arguments)] // one widget call: a struct would only rename these
#[allow(clippy::too_many_lines)] // one control: track, thumb, keys, drag
pub fn fader(
    id: impl Into<ElementId>,
    label: &str,
    value: f64,
    max: f64,
    text: &str,
    inside: Option<AnyElement>,
    on_change: impl Fn(f64, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let id: ElementId = id.into();
    let keyed = |name: &'static str| ElementId::NamedChild(std::sync::Arc::new(id.clone()), name.into());
    let track = window
        .use_keyed_state(keyed("track"), cx, |_, _| {
            Rc::new(Cell::new(Bounds::<Pixels>::default()))
        })
        .read(cx)
        .clone();
    let dragging = window
        .use_keyed_state(keyed("drag"), cx, |_, _| Rc::new(Cell::new(false)))
        .read(cx)
        .clone();
    let cb = Rc::new(on_change);
    let at_mouse = {
        let (track, cb) = (track.clone(), cb.clone());
        move |y: Pixels, w: &mut Window, cx: &mut App| {
            let b = track.get();
            cb(at(f32::from(y - b.top()), f32::from(b.size.height), max), w, cx);
        }
    };
    let (up, down, set, keys, reset) = (cb.clone(), cb.clone(), cb.clone(), cb.clone(), cb.clone());
    let frac = fraction(value, max) as f32;
    let zero = 1.0 - fraction(0.0, max) as f32;
    div()
        .id(id)
        .role(Role::Slider)
        .aria_label(label.to_string())
        .aria_numeric_value(value)
        .aria_min_numeric_value(FLOOR_DB)
        .aria_max_numeric_value(max)
        .aria_numeric_value_step(STEP)
        .aria_value(text.to_string())
        .aria_orientation(accesskit::Orientation::Vertical)
        .focusable()
        .tab_stop(true)
        .on_a11y_action(AccessibleAction::Increment, move |_, w, cx| {
            up(nudged(value, 1.0, false, max), w, cx);
        })
        .on_a11y_action(AccessibleAction::Decrement, move |_, w, cx| {
            down(nudged(value, -1.0, false, max), w, cx);
        })
        .on_a11y_action(AccessibleAction::SetValue, move |data, w, cx| {
            if let Some(accesskit::ActionData::NumericValue(v)) = data {
                set(v.clamp(FLOOR_DB, max), w, cx);
            }
        })
        .on_key_down(move |e, w, cx| {
            let steps = match e.keystroke.key.as_str() {
                "up" | "right" => 1.0,
                "down" | "left" => -1.0,
                "pageup" => 12.0,
                "pagedown" => -12.0,
                _ => return,
            };
            keys(nudged(value, steps, e.keystroke.modifiers.alt, max), w, cx);
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, {
            let (at, dragging) = (at_mouse.clone(), dragging.clone());
            move |e, w, cx| {
                if e.click_count == 2 {
                    reset(0.0, w, cx); // a double-click: back to unity
                    return;
                }
                dragging.set(true);
                at(e.position.y, w, cx);
            }
        })
        .w(px(FADER_W))
        .h(px(FADER_H))
        .flex_none()
        .relative()
        .bg(rgb(crate::palette::pal().row))
        .child(
            canvas(
                move |b, _, _| track.set(b),
                move |_, (), window, _| {
                    let (d, at) = (dragging.clone(), at_mouse.clone());
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                        if phase == DispatchPhase::Capture && d.get() {
                            at(e.position.y, w, cx);
                        }
                    });
                    let d = dragging.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| d.set(false));
                },
            )
            .size_full()
            .absolute(),
        )
        .children(inside)
        // the 0 dB line, and the cap at the value
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(gpui::relative(zero))
                .h(gpui::rems(1. / 16.))
                .bg(rgb(crate::palette::pal().muted)),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(gpui::relative(frac))
                .h(gpui::rems(8. / 16.))
                .mb(gpui::rems(-4. / 16.))
                .bg(rgb(crate::palette::pal().text)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_is_shared_with_the_meter_and_steps_in_half_db() {
        assert_eq!(fraction(FLOOR_DB, 6.0), 0.0);
        assert_eq!(fraction(6.0, 6.0), 1.0);
        assert!((fraction(0.0, 6.0) - 60.0 / 66.0).abs() < 1e-9);
        assert_eq!(fraction(f64::NAN, 6.0), 0.0);
        assert_eq!(at(0.0, 240.0, 6.0), 6.0);
        assert_eq!(at(240.0, 240.0, 6.0), FLOOR_DB);
        assert_eq!(at(1000.0, 240.0, 18.0), FLOOR_DB);
        assert_eq!(at(10.0, 0.0, 18.0), FLOOR_DB);
        assert_eq!(nudged(0.0, 1.0, false, 6.0), 0.5);
        assert!((nudged(0.0, 1.0, true, 6.0) - 0.1).abs() < 1e-9, "Alt: fine");
        assert_eq!(nudged(5.8, 12.0, false, 6.0), 6.0);
        assert_eq!(nudged(f64::NAN, -1.0, false, 6.0), -0.5);
    }
}

//! A strip's vertical fader in dB, 34 wide and as tall as its row (240, down to 60 in a short window) (fader.ts `uiFader`): drag, arrow keys (Alt or
//! Option for fine steps), Page keys, a double-click back to 0 dB, and the screen-reader actions; its value text
//! is the pill's (`−∞`, `+3.0 dB`). A meter can sit in it, drawn on the same scale.
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AccessibleAction, AnyElement, App, Bounds, DispatchPhase, ElementId, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Role, StatefulInteractiveElement, Styled, Window, canvas, div,
    px, rgb,
};

use crate::mixer::look;

/// The fader's bottom: −∞ (fader.ts `FLOOR`).
pub const FLOOR_DB: f64 = -60.0;
/// Its width and height.
pub const FADER_W: f32 = 34.0;
/// Its height when there is room: the row it sits in is this tall and may shrink to [`FADER_MIN`] (the fader, its scale
/// and the meter beside it each fill that row).
pub const FADER_H: f32 = 240.0;
/// The least it shrinks to, so the mixer fits a 640 × 440 window without scrolling.
pub const FADER_MIN: f32 = 60.0;
/// The dB scale's width.
pub const SCALE_W: f32 = 26.0;
const STEP: f64 = 0.5;
const FINE: f64 = 0.1;

/// A fader's scale top, and the highest value it can be set to (a plain number is both). A friend's volume stops at 0 dB
/// on a scale that goes as high as the inputs' beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Travel {
    /// The top of the scale.
    pub top: f64,
    /// The highest value.
    pub limit: f64,
}

impl From<f64> for Travel {
    fn from(max: f64) -> Self {
        Self { top: max, limit: max }
    }
}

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
    travel: impl Into<Travel>,
    text: &str,
    inside: Option<AnyElement>,
    lit: u32,
    on_change: impl Fn(f64, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let Travel { top, limit: max } = travel.into();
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
            cb(
                at(f32::from(y - b.top()), f32::from(b.size.height), top).min(max),
                w,
                cx,
            );
        }
    };
    let (up, down, set, keys, reset) = (cb.clone(), cb.clone(), cb.clone(), cb.clone(), cb.clone());
    let frac = fraction(value, top) as f32;
    let zero = 1.0 - fraction(0.0, top) as f32;
    let held = dragging.get();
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
        .focus_visible(|s| s.shadow(vec![look::ring()]))
        .w(px(FADER_W))
        .h_full()
        .min_h(px(FADER_MIN))
        .flex_none()
        .relative()
        .rounded(px(5.))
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
        // the rail, lit in the strip's colour up to the cap
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px((FADER_W - 6.) / 2.))
                .w(px(6.))
                .rounded(px(3.))
                .bg(rgb(look::well_color()))
                .border_1()
                .border_color(rgb(look::line()))
                .shadow(vec![look::shadow(1., 2., 0.35, true)])
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(gpui::relative(frac))
                        .rounded(px(3.))
                        .bg(look::tint(lit, 0.85)),
                ),
        )
        // the 0 dB line, and the cap at the value
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(gpui::relative(zero))
                .h(px(1.))
                .bg(rgb(crate::palette::pal().muted)),
        )
        .child(cap(frac, held))
}

/// The cap's metal face: rim, gradient and shadow (grown and brighter while `lift`).
fn metal(lift: bool) -> gpui::Div {
    let light = look::light();
    let (top, bottom) = if light {
        (0xff_ffff, 0xd5_d8dd)
    } else {
        (0xe9_ebee, 0x9a_a0a8)
    };
    let rim = if light { 0x8a_9099 } else { 0x2a_2c30 };
    let (top, bottom) = if lift {
        (look::mix(top, 0xff_ffff, 0.1), look::mix(bottom, 0xff_ffff, 0.1))
    } else {
        (top, bottom)
    };
    div()
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(rim))
        .bg(gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(rgb(top), 0.),
            gpui::linear_color_stop(rgb(bottom), 1.),
        ))
        .shadow(vec![if lift {
            look::shadow(6., 12., if light { 0.3 } else { 0.5 }, false)
        } else {
            look::shadow(4., 8., if light { 0.25 } else { 0.45 }, false)
        }])
}

/// The cap: 34 × 22, a metal gradient with a grip texture and a dark reading line on the value. Held, its shadow grows
/// and it brightens (not when motion is reduced).
fn cap(frac: f32, held: bool) -> impl IntoElement {
    let mut c = metal(held && !look::calm())
        .absolute()
        .left_0()
        .bottom(gpui::relative(frac))
        .mb(px(-11.))
        .w(px(FADER_W))
        .h(px(22.));
    for y in [3.0, 6.0, 9.0] {
        c = c.child(
            div()
                .absolute()
                .top(px(y))
                .left(px(4.))
                .right(px(4.))
                .h(px(1.))
                .bg(look::tint(0x00_0000, 0.18)),
        );
    }
    c.child(
        div()
            .absolute()
            .top(px(9.))
            .left(px(2.))
            .right(px(2.))
            .h(px(2.))
            .bg(rgb(0x1b_1d20)),
    )
}

/// The labels that clear each other by 12 px on a track `h` px tall, top to bottom. 0, −∞, −12 and −24 take their
/// place first; the others fill what room is left.
fn marks(max: f64, limit: f64, h: f32) -> Vec<(f64, &'static str)> {
    let y = |db: f64| (1.0 - fraction(db, max) as f32) * h;
    let mut kept: Vec<(f64, &'static str)> = Vec::new();
    for (db, text) in [
        (0.0, "0"),
        (FLOOR_DB, "−∞"),
        (-12.0, "−12"),
        (-24.0, "−24"),
        (6.0, "+6"),
        (-36.0, "−36"),
        (-6.0, "−6"),
        (-48.0, "−48"),
    ] {
        if db <= limit && kept.iter().all(|&(k, _)| (y(k) - y(db)).abs() >= 12.0) {
            kept.push((db, text));
        }
    }
    kept.sort_by(|a, b| b.0.total_cmp(&a.0));
    kept
}

/// The dB numbers and ticks beside a fader, on its scale (`+6 0 −6 −12 −24 −36 −48 −∞`): a label within 12 px of
/// one already kept is dropped, as fitFaders does.
pub fn scale(travel: impl Into<Travel>) -> impl IntoElement {
    scale_at(travel, FADER_H)
}

/// [`scale`] for a fader `height` px tall: fewer labels on a short one.
pub fn scale_at(travel: impl Into<Travel>, height: f32) -> impl IntoElement {
    let Travel { top: max, limit } = travel.into();
    let muted = crate::palette::pal().muted;
    let mut s = div()
        .w(px(SCALE_W))
        .h_full()
        .min_h(px(FADER_MIN))
        .flex_none()
        .relative();
    for (db, text) in marks(max, limit, height) {
        let at = 1.0 - fraction(db, max) as f32;
        let zero = db == 0.0;
        s = s
            .child(
                div()
                    .absolute()
                    .top(gpui::relative(at))
                    .mt(px(-6.))
                    .right(px(if zero { 11. } else { 8. }))
                    .text_size(px(10.))
                    .whitespace_nowrap()
                    .text_color(rgb(if zero { crate::palette::pal().text } else { muted }))
                    .child(text),
            )
            .child(
                div()
                    .absolute()
                    .top(gpui::relative(at))
                    .right_0()
                    .w(px(if zero { 9. } else { 5. }))
                    .h(px(1.))
                    .bg(rgb(if zero { crate::palette::pal().text } else { muted })),
            );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_fader_has_fewer_marks_and_keeps_zero() {
        let texts = |h| marks(6.0, 6.0, h).into_iter().map(|m| m.1).collect::<Vec<_>>();
        assert_eq!(texts(FADER_H)[..3], ["+6", "0", "−6"]);
        assert_eq!(texts(120.), ["0", "−12", "−24", "−36", "−48", "−∞"]);
    }

    #[test]
    fn no_two_marks_touch_and_the_main_four_stay() {
        for top in [6.0, 12.0, 18.0] {
            #[allow(clippy::cast_precision_loss)] // small heights
            for h in (80..=240).map(|h| h as f32) {
                let kept = marks(top, top, h);
                for two in kept.windows(2) {
                    let gap = (fraction(two[0].0, top) - fraction(two[1].0, top)) as f32 * h;
                    assert!(
                        gap >= 12.0,
                        "{} and {} are {gap} apart at {h} (top {top})",
                        two[0].1,
                        two[1].1
                    );
                }
                for db in [0.0, -12.0, -24.0, FLOOR_DB] {
                    assert!(
                        kept.iter().any(|m| (m.0 - db).abs() < 0.1),
                        "{db} gone at {h} (top {top})"
                    );
                }
            }
        }
    }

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

//! A strip's vertical fader in dB, 34 wide and as tall as its row (240, down to 60 in a short window) (fader.ts `uiFader`): drag, arrow keys (Alt or
//! Option for fine steps), Page keys, a double-click back to 0 dB, and the screen-reader actions; its value text
//! is the pill's (`−∞`, `+3.0 dB`). A meter can sit in it, drawn on the same scale.
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AccessibleAction, AnyElement, App, Bounds, DispatchPhase, ElementId, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Role, StatefulInteractiveElement, Styled, TextAlign, TextRun,
    Window, canvas, div, fill, point, px, rgb, size,
};

use crate::mixer::look;
use crate::widgets::tokens::u;

/// The fader's bottom: −∞ (fader.ts `FLOOR`).
pub const FLOOR_DB: f64 = -60.0;
/// Its width and height.
pub const FADER_W: f32 = 34.0;
/// Its height when there is room: the row it sits in is this tall and may shrink to [`FADER_MIN`] (the fader, its scale
/// and the meter beside it each fill that row).
pub const FADER_H: f32 = 240.0;
/// The cap, and the well it rides in (fader.css `--fader-cap-*`, `--fader-well`).
const WELL: f32 = 6.0;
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

/// Where 0 dB sits from the bottom, whatever the top is, so it lines up on every strip and pinned fader.
const ZERO: f64 = 0.75;

/// Where `db` sits from the bottom, 0 to 1, on a fader topping out at `max`: the meter uses the same scale. Curved under
/// 0 dB as Logic's is, so the levels in use have the most travel.
#[must_use]
pub fn fraction(db: f64, max: f64) -> f64 {
    if db.is_nan() || max <= FLOOR_DB {
        0.0
    } else if db > 0.0 && max > 0.0 {
        ZERO + (1.0 - ZERO) * (db / max).min(1.0)
    } else {
        ZERO * (1.0 - db / FLOOR_DB).clamp(0.0, 1.0).powi(2)
    }
}

/// The value `y` pixels from the top of a track `h` pixels tall, in half-dB steps.
#[must_use]
pub fn at(y: f32, h: f32, max: f64) -> f64 {
    if h <= 0.0 {
        return FLOOR_DB;
    }
    let up = 1.0 - f64::from((y / h).clamp(0.0, 1.0));
    let db = if up > ZERO {
        max * (up - ZERO) / (1.0 - ZERO)
    } else {
        FLOOR_DB * (1.0 - (up / ZERO).sqrt())
    };
    (db / STEP).round() * STEP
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
        .key_context("Slider")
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
        .w(u(FADER_W))
        .h_full()
        .min_h(u(FADER_MIN))
        .flex_none()
        .relative()
        .rounded(u(5.))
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
                .left(u((FADER_W - WELL) / 2.))
                .w(u(WELL))
                .rounded(u(3.))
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
                        .rounded(u(3.))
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
                .bg(rgb(crate::palette::pal().text_2)),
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
        .rounded(u(5.))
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
        .mb(u(-11.))
        .w(u(FADER_W))
        .h(u(22.));
    for y in [3.0, 6.0, 9.0] {
        c = c.child(
            div()
                .absolute()
                .top(u(y))
                .left(u(4.))
                .right(u(4.))
                .h(px(1.))
                .bg(look::tint(0x00_0000, 0.18)),
        );
    }
    c.child(
        div()
            .absolute()
            .top(u(9.))
            .left(u(2.))
            .right(u(2.))
            .h(u(2.))
            .bg(rgb(0x1b_1d20)),
    )
}

/// The room between two labels of the scale: about an empty line.
const MARK_GAP: f32 = 20.0;

/// How far under the scale's top its first number is written: [`MARK_GAP`] from the peak readout, whose middle is 8 px
/// above. The tick stays at the top.
const TOP_CLEAR: f32 = 12.0;

/// Where a mark's number is written, px from the scale's top.
fn label_y(db: f64, max: f64, h: f32) -> f32 {
    ((1.0 - fraction(db, max) as f32) * h).max(TOP_CLEAR)
}

/// The labels of a scale `h` px tall, top to bottom, each [`MARK_GAP`] from the next: 0, −∞ and an even run between
/// them (−12 to −48, or what of it has the room), then the top's own number, +6, +12 and −6 where they have it too.
fn marks(max: f64, limit: f64, h: f32) -> Vec<(f64, &'static str)> {
    let y = |db: f64| label_y(db, max, h);
    let clear = |kept: &[(f64, &str)]| kept.windows(2).all(|w| y(w[1].0) - y(w[0].0) >= MARK_GAP);
    let (m12, m24, m36, m48) = ((-12.0, "−12"), (-24.0, "−24"), (-36.0, "−36"), (-48.0, "−48"));
    let runs: [&[(f64, &str)]; 5] = [&[m12, m24, m36, m48], &[m12, m24, m36], &[m12, m24], &[m24], &[]];
    let with = |run: &[(f64, &'static str)]| {
        let mut all = vec![(0.0, "0")];
        all.extend_from_slice(run);
        all.push((FLOOR_DB, "−∞"));
        all
    };
    let mut kept = (runs.iter().map(|r| with(r)))
        .find(|k| clear(k))
        .unwrap_or_else(|| with(&[]));
    let mut above = vec![(18.0, "+18"), (6.0, "+6"), (12.0, "+12"), (-6.0, "−6")];
    above.sort_by_key(|&(db, _)| db < max); // the top's own first
    for (db, text) in above {
        if db <= limit && kept.iter().all(|&(k, _)| (y(k) - y(db)).abs() >= MARK_GAP) {
            kept.push((db, text));
        }
    }
    kept.sort_by(|a, b| b.0.total_cmp(&a.0));
    kept
}

/// The dB numbers and ticks beside a fader, on its scale. Drawn for the height it really gets, so a fader squeezed by
/// its window has fewer numbers, never crowded ones.
pub fn scale(travel: impl Into<Travel>) -> impl IntoElement {
    let Travel { top: max, limit } = travel.into();
    let (text, muted) = (crate::palette::pal().text, crate::palette::pal().muted);
    canvas(
        |_, _, _| {},
        move |b, (), window, cx| {
            let z = f32::from(window.rem_size()) / 16.;
            let h = f32::from(b.size.height);
            let font = window.text_style().font();
            // which numbers fit is worked out in design px; they're drawn at the zoom
            for (db, label) in marks(max, limit, h / z) {
                let y = b.top() + px((1.0 - fraction(db, max) as f32) * h);
                let zero = db == 0.0;
                let color = rgb(if zero { text } else { muted });
                let run = TextRun {
                    len: label.len(),
                    font: font.clone(),
                    color: color.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(label.into(), px(10. * z), &[run], None);
                let at = point(
                    b.right() - px(if zero { 11. } else { 8. } * z) - line.width,
                    b.top() + px((label_y(db, max, h / z) - 6.) * z),
                );
                // a label that can't be painted is left out: the tick still marks the place
                let _ = line.paint(at, px(12. * z), TextAlign::Left, None, window, cx);
                let w = px(if zero { 9. } else { 5. } * z);
                window.paint_quad(fill(Bounds::new(point(b.right() - w, y), size(w, px(1.))), color));
            }
        },
    )
    .w(u(SCALE_W))
    .h_full()
    .min_h(u(FADER_MIN))
    .flex_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scales_numbers_have_a_line_between_them_and_show_the_top() {
        let texts = |top, limit, h| marks(top, limit, h).into_iter().map(|m| m.1).collect::<Vec<_>>();
        assert_eq!(texts(6.0, 6.0, 133.), ["+6", "0", "−12", "−24", "−∞"]);
        assert_eq!(texts(6.0, 6.0, FADER_H)[..3], ["+6", "0", "−6"]);
        assert_eq!(texts(12.0, 12.0, 133.)[..2], ["+12", "0"]);
        assert_eq!(texts(18.0, 18.0, 133.)[..2], ["+18", "0"]);
        assert_eq!(texts(6.0, 0.0, 133.)[0], "0", "a friend's volume stops at 0");
        for top in [6.0, 12.0, 18.0] {
            #[allow(clippy::cast_precision_loss)] // small heights
            for h in (60..=480).map(|h| h as f32) {
                let kept = marks(top, top, h);
                for two in kept.windows(2) {
                    let gap = label_y(two[1].0, top, h) - label_y(two[0].0, top, h);
                    assert!(gap >= 20.0, "{} and {}: {gap} at {h} (top {top})", two[0].1, two[1].1);
                }
                for text in ["0", "−∞"] {
                    assert!(kept.iter().any(|m| m.1 == text), "{text} gone at {h} (top {top})");
                }
                // the numbers under 0 (but −6, a half step at the top) are an even run
                let run: Vec<f64> = (kept.iter().map(|m| m.0))
                    .filter(|db| *db <= 0.0 && *db > FLOOR_DB && (*db + 6.0).abs() > 0.1)
                    .collect();
                assert!(
                    run.windows(2).all(|w| (w[0] - w[1] - (run[0] - run[1])).abs() < 0.1),
                    "{run:?} at {h}"
                );
            }
        }
    }

    #[test]
    fn a_drag_lands_on_the_value_drawn_there_and_zero_lines_up() {
        for top in [6.0, 12.0, 18.0] {
            assert_eq!(fraction(0.0, top), ZERO);
            for db in (0..=120 + (top * 2.0) as i32).map(|n| FLOOR_DB + f64::from(n) * STEP) {
                let y = (1.0 - fraction(db, top) as f32) * FADER_H;
                assert_eq!(at(y, FADER_H, top), db, "top {top}");
            }
        }
    }

    #[test]
    fn the_scale_is_shared_with_the_meter_and_steps_in_half_db() {
        assert_eq!(fraction(FLOOR_DB, 6.0), 0.0);
        assert_eq!(fraction(6.0, 6.0), 1.0);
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

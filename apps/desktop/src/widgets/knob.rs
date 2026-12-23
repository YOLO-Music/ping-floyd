//! The pan knob (#1146): a 34 px face with a 270 degree arc that fills from the centre toward the side. Vertical
//! drag, wheel, arrow keys (1 %), Home and a double-click centre it; the screen-reader actions match the slider's.
use std::cell::Cell;
use std::f32::consts::PI;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AccessibleAction, App, DispatchPhase, ElementId, InteractiveElement, MouseButton, MouseMoveEvent, MouseUpEvent,
    ParentElement, PathBuilder, Role, ScrollEvent, StatefulInteractiveElement, Styled, Window, canvas, div, point, px,
    rgb,
};

use super::Slider;
use crate::mixer::look;
use crate::palette::pal;

/// The knob's size.
pub const SIZE: f32 = 34.0;
/// Pixels of drag for the full range.
const THROW: f32 = 120.0;
/// A drag within this of the centre lands on it.
const SNAP: f64 = 0.03;

/// Knob tracks kept: one per knob on screen, with room to spare.
// shortcut: keyed by place, so a scrolling lane misses every frame (a hit is an Arc clone); key by size and
// paint at an offset if GPUI ever lets a built path move.
const TRACKS_KEPT: usize = 32;

/// A built track arc by the knob's centre and size (a GPUI path can't be moved once built).
type Track = ((gpui::Point<gpui::Pixels>, gpui::Pixels), gpui::Path);

thread_local! {
    static TRACKS: std::cell::RefCell<Vec<Track>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Where the arc ends for `v` in -1..1: screen angle, clockwise from the +x axis. The centre is straight up (270).
fn angle(v: f64) -> f32 {
    (270.0 + 135.0 * v.clamp(-1.0, 1.0) as f32) * PI / 180.0
}

/// A knob named `label` at `value` (-1 to 1); `on_change` gets each new value.
#[allow(clippy::too_many_lines, clippy::many_single_char_names)] // one control: arc, face, keys, drag
pub fn knob(
    id: impl Into<ElementId>,
    label: &str,
    value: f64,
    on_change: impl Fn(f64, &mut Window, &mut App) + 'static,
    wheel_turns: bool,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let range = Slider {
        min: -1.0,
        max: 1.0,
        step: 0.01,
    };
    let id: ElementId = id.into();
    // the press's y and value, kept across the re-renders a drag causes
    let drag = window
        .use_keyed_state(
            ElementId::NamedChild(std::sync::Arc::new(id.clone()), "drag".into()),
            cx,
            |_, _| Rc::new(Cell::new(None::<(f32, f64)>)),
        )
        .read(cx)
        .clone();
    // the value last shown or emitted: steps (wheel, keys, a11y) start from it, so several before a re-render add up
    let last = window
        .use_keyed_state(
            ElementId::NamedChild(std::sync::Arc::new(id.clone()), "last".into()),
            cx,
            |_, _| Rc::new(Cell::new(0.0_f64)),
        )
        .read(cx)
        .clone();
    last.set(value);
    let on_change = {
        let last = last.clone();
        move |v: f64, w: &mut Window, cx: &mut App| {
            last.set(v);
            on_change(v, w, cx);
        }
    };
    let cb = Rc::new(on_change);
    let (up, down, set, keys, wheel, press, mv) = (
        cb.clone(),
        cb.clone(),
        cb.clone(),
        cb.clone(),
        cb.clone(),
        cb.clone(),
        cb.clone(),
    );
    let (track, ring, thumb) = (look::line(), pal().accent, pal().text);
    let (face_top, face_bottom) = if look::light() {
        (0xff_ffff, 0xd5_d8dd)
    } else {
        (0x4a_4c_52, 0x2c_2e_33)
    };
    let (l_up, l_down, l_keys, l_wheel) = (last.clone(), last.clone(), last.clone(), last);
    let (press_drag, move_drag) = (drag.clone(), drag.clone());
    div()
        .id(id)
        .key_context("Slider")
        .role(Role::Slider)
        .aria_label(label.to_string())
        .aria_numeric_value(value)
        .aria_min_numeric_value(-1.0)
        .aria_max_numeric_value(1.0)
        .aria_numeric_value_step(range.step)
        .focusable()
        .tab_stop(true)
        .on_a11y_action(AccessibleAction::Increment, move |_, w, cx| {
            up(range.nudged(l_up.get(), 1.0), w, cx);
        })
        .on_a11y_action(AccessibleAction::Decrement, move |_, w, cx| {
            down(range.nudged(l_down.get(), -1.0), w, cx);
        })
        .on_a11y_action(AccessibleAction::SetValue, move |data, w, cx| {
            if let Some(accesskit::ActionData::NumericValue(v)) = data {
                set(range.clamp(*v), w, cx);
            }
        })
        .on_key_down(move |e, w, cx| {
            let v = match e.keystroke.key.as_str() {
                "right" | "up" => range.nudged(l_keys.get(), 1.0),
                "left" | "down" => range.nudged(l_keys.get(), -1.0),
                "pageup" => range.nudged(l_keys.get(), 10.0),
                "pagedown" => range.nudged(l_keys.get(), -10.0),
                "home" => 0.0,
                _ => return,
            };
            keys(v, w, cx);
            cx.stop_propagation();
        })
        .when(wheel_turns, |d| {
            d.on_scroll(move |e: &ScrollEvent, w, cx| {
                let dy = f32::from(e.delta.pixel_delta(px(16.)).y);
                wheel(
                    range.nudged(l_wheel.get(), f64::from((dy / 4.0).clamp(-5.0, 5.0))),
                    w,
                    cx,
                );
                cx.stop_propagation();
            })
        })
        .on_mouse_down(MouseButton::Left, move |e, w, cx| {
            if e.click_count == 2 {
                press(0.0, w, cx);
            } else {
                press_drag.set(Some((f32::from(e.position.y), value)));
            }
        })
        .focus_visible(|s| s.shadow(vec![look::ring()]))
        .w(crate::widgets::tokens::u(SIZE))
        .h(crate::widgets::tokens::u(SIZE))
        .flex_none()
        .relative()
        .rounded_full()
        .child(
            canvas(
                |_, _, _| (),
                move |b, (), window, _| {
                    let (d, mv) = (move_drag.clone(), mv.clone());
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        if e.pressed_button != Some(MouseButton::Left) {
                            d.set(None); // a lost mouse-up must not leave the drag stuck
                            return;
                        }
                        if let Some((y0, v0)) = d.get() {
                            let v = v0 + f64::from((y0 - f32::from(e.position.y)) / THROW) * 2.0;
                            mv(if v.abs() < SNAP { 0.0 } else { range.clamp(v) }, w, cx);
                        }
                    });
                    let d = drag.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| d.set(None));
                    // the arc: the whole sweep as a track, then the part from the centre to the value
                    let c = b.center();
                    let z = f32::from(window.rem_size()) / 16.;
                    let r = f32::from(b.size.width) / 2.0 - 1.5 * z;
                    let at = |a: f32, r: f32| point(c.x + px(r * a.cos()), c.y + px(r * a.sin()));
                    let arc = |from: f32, to: f32| {
                        let n = (((to - from).abs() * 12.0).ceil() as u32).max(1);
                        let mut p = PathBuilder::stroke(px(2.5 * z));
                        p.move_to(at(from, r));
                        for i in 1..=n {
                            p.line_to(at(from + (to - from) * i as f32 / n as f32, r));
                        }
                        p.build().ok()
                    };
                    // the track only changes when the knob moves on screen: kept by where it sits
                    let key = (c, b.size.width);
                    let track_path = TRACKS.with_borrow_mut(|cache| {
                        if let Some((_, p)) = cache.iter().find(|(k, _)| *k == key) {
                            return Some(p.clone());
                        }
                        let p = arc(angle(-1.0), angle(1.0))?;
                        if cache.len() >= TRACKS_KEPT {
                            cache.remove(0);
                        }
                        cache.push((key, p.clone()));
                        Some(p)
                    });
                    if let Some(p) = track_path {
                        window.paint_path(p, look::tint(track, 1.0));
                    }
                    if value.abs() > 0.005
                        && let Some(p) = arc(angle(0.0), angle(value))
                    {
                        window.paint_path(p, look::tint(ring, 1.0));
                    }
                },
            )
            .size_full()
            .absolute(),
        )
        // the face, with the indicator as a short stick pointing along the value
        .child(
            div()
                .absolute()
                .top(crate::widgets::tokens::u(5.))
                .left(crate::widgets::tokens::u(5.))
                .size(crate::widgets::tokens::u(SIZE - 10.))
                .rounded_full()
                .bg(gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(rgb(face_top), 0.),
                    gpui::linear_color_stop(rgb(face_bottom), 1.),
                ))
                .border_1()
                .border_color(rgb(track))
                .shadow(vec![look::shadow(2., 4., 0.4, false)]),
        )
        .child(
            canvas(
                |_, _, _| (),
                move |b, (), window, _| {
                    let c = b.center();
                    let z = f32::from(window.rem_size()) / 16.;
                    let a = angle(value);
                    let mut p = PathBuilder::stroke(px(2. * z));
                    p.move_to(point(c.x + px(4.5 * z * a.cos()), c.y + px(4.5 * z * a.sin())));
                    p.line_to(point(c.x + px(10.0 * z * a.cos()), c.y + px(10.0 * z * a.sin())));
                    if let Ok(p) = p.build() {
                        window.paint_path(p, look::tint(thumb, 1.0));
                    }
                },
            )
            .size_full()
            .absolute(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_centre_points_up_and_the_ends_sit_a_quarter_turn_either_side_of_down() {
        assert!((angle(0.0) - 1.5 * PI).abs() < 1e-5);
        assert!((angle(-1.0) - 0.75 * PI).abs() < 1e-5);
        assert!((angle(1.0) - 2.25 * PI).abs() < 1e-5);
        assert_eq!(angle(9.0), angle(1.0));
    }
}

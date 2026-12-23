//! The mixer's look (#1146): its own tokens (not the shared theme's) and the pieces strips and the master share:
//! lit lamps with a glow, the meter's colour zones, a well. Built from `pal()`, so every theme follows.
use gpui::{
    BoxShadow, Hsla, InteractiveElement as _, ParentElement as _, Role, Stateful, StatefulInteractiveElement as _,
    Styled as _, div, point, px, relative, rgb,
};

use crate::palette::{pal, reach_contrast};
use crate::widgets::fader::{FLOOR_DB, fraction};

/// The LED colours (tokens.css `--led-*`, the same in every theme).
pub const LED_GREEN: u32 = 0x3e_cf6e;
pub const LED_AMBER: u32 = 0xf2_b33d;
pub const LED_RED: u32 = 0xef_4d4d;
pub const LED_LISTEN: u32 = 0x00_a8fc;
/// A lamp's, and the name plate's, height.
pub const LAMP_H: f32 = 26.0;
/// The strip's rows share these heights so every strip, and the To call bus, lines up on the same rows.
pub const PAN_H: f32 = 34.0;
/// The peak and gain readouts.
pub const READOUT_H: f32 = 16.0;
/// The foot below the fader: a 4 px lead, the gain readout, two lamp rows, the name plate (4 px gaps).
pub const FOOT_H: f32 = READOUT_H + LAMP_H * 3. + 4. * 4.;
/// A compact strip's state lamp row.
pub const TAG_H: f32 = 16.0;
/// The compact foot: the readout, Mute and Hear, the lamps.
pub const FOOT_C: f32 = READOUT_H + LAMP_H + TAG_H + 3. * 4.;
/// The meter's width and the gap between fader, scale and meter.
pub const METER_W: f32 = 12.0;
pub const FADER_GAP: f32 = 4.0;
/// The fader row shrinks this many times faster than the rows around it, so a short window takes its height first.
pub const FADER_YIELDS: f32 = 100.0;
/// The meter's colour zones in dBFS: green to `GREEN_TO`, a blend to `AMBER_FROM`, amber to `RED_FROM`, red above.
const GREEN_TO: f64 = -18.0;
const AMBER_FROM: f64 = -6.0;
const RED_FROM: f64 = -1.0;

/// `a` moved `k` of the way to `b`, per channel.
#[must_use]
#[allow(clippy::many_single_char_names)] // a colour mix: a, b, k, x, y
pub fn mix(a: u32, b: u32, k: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |acc, s| {
        let (x, y) = (((a >> s) & 0xff) as f32, ((b >> s) & 0xff) as f32);
        (acc << 8) | ((x + (y - x) * k).round() as u32).min(255)
    })
}

/// The light themes.
#[must_use]
pub fn light() -> bool {
    pal().light()
}

/// Today's `--*-text` token for an LED or the accent: what a label in that colour is written in.
fn token_text(c: u32) -> Option<u32> {
    let p = pal();
    [
        (LED_GREEN, p.positive),
        (LED_AMBER, p.caution),
        (LED_RED, p.led_red_text),
        (LED_LISTEN, p.led_listen_text),
        (p.led_low, p.led_low_text),
        (p.accent, p.accent_text),
    ]
    .into_iter()
    .find_map(|(led, text)| (led == c).then_some(text))
}

/// A status colour for text: its token, else the colour, darkened on a light theme.
#[must_use]
pub fn ink(c: u32) -> u32 {
    token_text(c).unwrap_or_else(|| if light() { mix(c, 0x00_0000, 0.5) } else { c })
}

/// `c` at `alpha`.
#[must_use]
pub fn tint(c: u32, alpha: f32) -> Hsla {
    Hsla::from(rgb(c)).opacity(alpha)
}

/// Reduced motion: glows go off, nothing grows or moves. Set by the window each frame.
static CALM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_calm(on: bool) {
    CALM.store(on, std::sync::atomic::Ordering::Relaxed);
}

#[must_use]
pub fn calm() -> bool {
    CALM.load(std::sync::atomic::Ordering::Relaxed)
}

/// A soft glow of `c` (`0 0 blur`), the lit lamps' and the colour bar's; none when motion is reduced.
#[must_use]
pub fn glow(c: u32, blur: f32, alpha: f32) -> BoxShadow {
    BoxShadow {
        color: tint(c, if calm() { 0.0 } else { alpha }),
        offset: point(px(0.), px(0.)),
        blur_radius: px(blur / 2.), // GPUI's is the sigma, half of CSS's
        spread_radius: px(0.),
        inset: false,
    }
}

/// A drop shadow or, `inset`, a recess.
#[must_use]
pub fn shadow(y: f32, blur: f32, alpha: f32, inset: bool) -> BoxShadow {
    BoxShadow {
        color: tint(0x00_0000, alpha),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur / 2.), // GPUI's is the sigma, half of CSS's
        spread_radius: px(0.),
        inset,
    }
}

/// `--well`.
#[must_use]
pub fn well_color() -> u32 {
    pal().well
}

/// A hairline between surfaces: `--line-2` as it looks on a strip.
#[must_use]
pub fn line() -> u32 {
    let p = pal();
    #[allow(clippy::cast_precision_loss)] // an alpha byte
    let alpha = (p.line_2 & 0xff) as f32 / 255.;
    mix(p.panel, p.line_2 >> 8, alpha)
}

/// A lamp's text: the colour's `--*-text` token; another colour is pulled toward the text until it reads.
#[must_use]
pub fn lamp_text(c: u32) -> u32 {
    token_text(c).unwrap_or_else(|| reach_contrast(c, pal().panel, 4.5, if light() { 0x00_0000 } else { 0xff_ffff }))
}

/// A meter bar `w` px wide and as tall as its row (`_h`, the fader's nominal height, is unused now): zones coloured by position, a segment mask, a peak line and the clip LED. `max` is
/// the fader's top, so meter and fader share one scale. Built per render (a few small allocations); the paint itself allocates nothing.
#[allow(clippy::too_many_arguments, clippy::many_single_char_names)] // one call per meter: a struct would only rename these
pub fn meter(
    id: impl Into<gpui::ElementId>,
    label: String,
    now_db: f64,
    held_db: f64,
    clip: bool,
    max: f64,
    w: f32,
    _h: f32,
) -> Stateful<gpui::Div> {
    let at = |db: f64| fraction(db, max) as f32;
    let (g, a, r) = (at(GREEN_TO), at(AMBER_FROM), at(RED_FROM));
    let green = rgb(LED_GREEN);
    let amber = rgb(LED_AMBER);
    let red = rgb(LED_RED);
    // the full-height colour stack, clipped by the lit part's height
    let stack = div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .h(relative(1.0 / at(now_db).max(0.001))) // the lit part is that fraction of the bar: the stack is the whole bar
        .flex()
        .flex_col_reverse()
        .child(div().w_full().h(relative(g)).bg(green))
        .child(div().w_full().h(relative(a - g)).bg(gpui::linear_gradient(
            0.,
            gpui::linear_color_stop(green, 0.),
            gpui::linear_color_stop(amber, 1.),
        )))
        .child(div().w_full().h(relative(r - a)).bg(amber))
        .child(div().w_full().h(relative(1.0 - r)).bg(red));
    let mut bar = div()
        .id(id)
        .role(Role::Meter)
        .aria_label(label)
        .aria_numeric_value(now_db.max(FLOOR_DB))
        .aria_min_numeric_value(FLOOR_DB)
        .aria_max_numeric_value(max)
        .w(crate::widgets::tokens::u(w))
        .h_full()
        .min_h(crate::widgets::tokens::u(super::super::widgets::fader::FADER_MIN))
        .flex_none()
        .relative()
        .rounded(crate::widgets::tokens::u(3.))
        .bg(rgb(well_color()))
        .border_1()
        .border_color(rgb(line()))
        .shadow(vec![shadow(1., 3., 0.35, true)])
        .child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .h(relative(at(now_db)))
                .overflow_hidden()
                .rounded_b(crate::widgets::tokens::u(2.))
                .child(stack),
        )
        // the segment mask: 2 px gaps every 3 px over the whole bar, one cheap quad each
        .child(
            gpui::canvas(
                |_, _, _| (),
                move |b, (), window, _| {
                    let z = f32::from(window.rem_size()) / 16.;
                    let gap = rgb(mix(well_color(), 0x00_0000, if light() { 0. } else { 0.4 }));
                    let size = gpui::size(b.size.width - px(2.), px(2. * z));
                    let mut y = b.bottom() - px(4. * z);
                    while y > b.top() {
                        window.paint_quad(gpui::fill(gpui::Bounds::new(point(b.left() + px(1.), y), size), gap));
                        y -= px(3. * z);
                    }
                },
            )
            .size_full()
            .absolute(),
        );
    if held_db > FLOOR_DB {
        bar = bar.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(relative(at(held_db)))
                .h(crate::widgets::tokens::u(2.))
                .bg(rgb(pal().text))
                .shadow(vec![glow(pal().text, 4., 0.5)]),
        );
    }
    let mut led = div()
        .absolute()
        .top(crate::widgets::tokens::u(2.))
        .left(crate::widgets::tokens::u((w - 10.) / 2.))
        .w(crate::widgets::tokens::u(8.))
        .h(crate::widgets::tokens::u(5.))
        .rounded(px(1.))
        .bg(rgb(if clip {
            LED_RED
        } else {
            mix(well_color(), pal().text, 0.12)
        }));
    if clip {
        led = led.shadow(vec![glow(LED_RED, 8., 0.8)]);
    }
    bar.child(led)
}

/// The keyboard focus ring as a shadow layer: 2 px outside the control, so no parent's clip or layout sees it.
#[must_use]
pub fn ring() -> BoxShadow {
    BoxShadow {
        color: tint(pal().focus, 1.0),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(2.),
        inset: false,
    }
}

/// A rounded recess for slots and readouts.
pub fn well() -> gpui::Div {
    div()
        .rounded(crate::widgets::tokens::u(6.))
        .bg(rgb(well_color()))
        .border_1()
        .border_color(rgb(line()))
        .shadow(vec![shadow(1., 3., if light() { 0.15 } else { 0.35 }, true)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_sit_in_order_for_every_fader_top() {
        for max in [6.0, 12.0, 18.0] {
            let at = |db: f64| fraction(db, max);
            assert!(at(GREEN_TO) < at(AMBER_FROM) && at(AMBER_FROM) < at(RED_FROM) && at(RED_FROM) < 1.0);
        }
    }

    #[test]
    fn fader_then_gap_then_meter_without_overlap() {
        use crate::widgets::fader::{FADER_W, SCALE_W};
        let fader = (0.0, FADER_W);
        let scale = (fader.1 + FADER_GAP, fader.1 + FADER_GAP + SCALE_W);
        let meter = (scale.1 + FADER_GAP, scale.1 + FADER_GAP + METER_W);
        assert!(fader.1 < scale.0 && scale.1 < meter.0, "fader, gap, scale, gap, meter");
        // the strip's inner width: 116 px less its padding and border
        assert!(meter.1 <= crate::widgets::strip::WIDTH - 2.0 * 4.0 - 2.0);
    }

    #[test]
    fn mix_blends_per_channel() {
        assert_eq!(mix(0x00_0000, 0xff_ffff, 0.5), 0x80_8080);
        assert_eq!(mix(0x12_3456, 0x12_3456, 0.7), 0x12_3456);
    }
}

//! What each effect layer looks like `t` seconds into its life: today's style.css rules and keyframes (`.mw`,
//! `.beth`, `.baby`, `.choco`), as a list of things to draw. Pure, so tests can check where a bit is at a set time;
//! `art.rs` turns the list into pixels. Lengths are logical pixels, angles degrees clockwise, as in CSS.
#![allow(clippy::many_single_char_names, clippy::too_many_lines)] // x, y, t, w, h and a table of looks, as in the CSS
use std::rc::Rc;

mod chat;
use chat::{banner, fall, glass, splats};

/// A layer's kind: its particles' one CSS rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Wash(Tone),
    Flash,
    Rain,
    Float,
    Burst,
    Sweep,
    Zig,
    Walk,
    Stamp,
    Pop,
    Twinkle,
    Settle,
    Flames,
    Steam,
    Arc,
    Lights,
    Ball,
    Rays,
    Rocket,
    Clink,
    /// The `party` word's confetti: the rainbow party's, in every colour.
    Confetti,
    Party,
    Glass,
    Splats,
    Baby(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Grey,
    Dark,
    Warm,
    Fire,
    Space,
}

/// One particle, with the random numbers `magicLayer` (or `burst`) gave it.
#[derive(Debug, Clone, Default)]
pub(super) struct Bit {
    /// An emoji, a drawn one (`.drop` …) or the stamp's text.
    pub p: Rc<str>,
    pub x: f32,
    pub y: f32,
    pub f: f32,
    pub d: f32,
    pub t: f32,
    pub s: f32,
    pub dx: f32,
    pub r: f32,
    pub bx: f32,
    pub by: f32,
    pub h: f32,
    /// A splat's size and its eight lumpy radii.
    pub size: f32,
    pub tall: f32,
    pub radii: [f32; 8],
}

#[derive(Debug, Clone)]
pub(super) struct Layer {
    pub kind: Kind,
    pub bits: Vec<Bit>,
    /// The banner's words (the party and baby talk).
    pub text: Rc<str>,
    /// Reduced motion: still.
    pub still: bool,
}

/// The window, and the theme's colours the glass takes.
#[derive(Debug, Clone, Copy)]
pub(super) struct View {
    pub w: f32,
    pub h: f32,
    pub accent: u32,
    pub muted: u32,
    /// `--wash-2`, as `0xRRGGBBAA`.
    pub wash: u32,
    /// A style tile's preview (`.mw-mini`): every bit goes round again, at the tile's own sizes. 0 in the window,
    /// else how much bigger than the tile it is drawn.
    pub mini: f32,
}

/// A picture to draw (`art.rs` makes and keeps them).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Art {
    Emoji(Rc<str>),
    Stamp(Rc<str>),
    /// A line of a banner.
    Words(Rc<str>),
    Drop(u8),
    Warm(u16),
    Space(u16),
    Light(u8),
    Bubble,
    Steam,
    /// A snowflake's dot and a star's, by size in tenths: their glow is as wide round a big one as a small one.
    Flake(u8),
    Star(u8),
    Rays(u8),
    Flame,
    Paci,
    /// The milk's level, in twentieths.
    GlassShadow(u8),
}

/// What to draw, in order. Colours are `0xRRGGBBAA`.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Draw {
    /// A picture centred at `(x, y)`, `w` by `h` before it's turned.
    Art {
        art: Art,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        rot: f32,
        mirror: bool,
        o: f32,
    },
    /// A filled rectangle; `to` makes it a gradient at CSS `angle`.
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        from: u32,
        to: Option<(u32, f32)>,
        angle: f32,
        o: f32,
    },
    /// A filled shape, cut to `clip` (left, top, width, height).
    Poly {
        pts: Vec<(f32, f32)>,
        color: u32,
        clip: Option<(f32, f32, f32, f32)>,
        o: f32,
    },
    /// A stroked path; `dash` is on and off lengths.
    Line {
        pts: Vec<(f32, f32)>,
        width: f32,
        color: u32,
        dash: Option<(f32, f32)>,
        closed: bool,
        o: f32,
    },
    /// The party's or baby talk's banner: centred across, its top at `y`, scaled about its middle.
    Banner {
        text: Rc<str>,
        y: f32,
        scale: f32,
        baby: bool,
        /// Baby talk turning on: how far its two rattles are turned.
        rattle: Option<f32>,
        o: f32,
    },
}

impl Draw {
    /// The same drawing with every length `z` times as long: today's app zooms the whole page, its effects included.
    pub fn zoom(&mut self, z: f32) {
        let all = |v: &mut [&mut f32]| v.iter_mut().for_each(|v| **v *= z);
        match self {
            Self::Art { x, y, w, h, .. } => all(&mut [x, y, w, h]),
            Self::Rect { x, y, w, h, radius, .. } => all(&mut [x, y, w, h, radius]),
            Self::Poly { pts, clip, .. } => {
                for (x, y) in pts.iter_mut() {
                    all(&mut [x, y]);
                }
                if let Some((x, y, w, h)) = clip {
                    all(&mut [x, y, w, h]);
                }
            }
            Self::Line { pts, width, dash, .. } => {
                for (x, y) in pts.iter_mut() {
                    all(&mut [x, y]);
                }
                *width *= z;
                if let Some((on, off)) = dash {
                    all(&mut [on, off]);
                }
            }
            Self::Banner { y, .. } => *y *= z,
        }
    }
}

/// CSS timing functions.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ease(pub f32, pub f32, pub f32, pub f32);

pub(super) const LINEAR: Ease = Ease(0.0, 0.0, 1.0, 1.0);
pub(super) const EASE: Ease = Ease(0.25, 0.1, 0.25, 1.0);
const EASE_IN: Ease = Ease(0.42, 0.0, 1.0, 1.0);
const EASE_OUT: Ease = Ease(0.0, 0.0, 0.58, 1.0);
const EASE_IN_OUT: Ease = Ease(0.42, 0.0, 0.58, 1.0);

impl Ease {
    /// The eased value at `x` of the way (0..1); the control points may overshoot.
    pub fn at(self, x: f32) -> f32 {
        let Ease(x1, y1, x2, y2) = self;
        if x <= 0.0 || x >= 1.0 {
            return x.clamp(0.0, 1.0);
        }
        let bez = |a: f32, b: f32, t: f32| 3.0 * a * t * (1.0 - t).powi(2) + 3.0 * b * t * t * (1.0 - t) + t * t * t;
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..18 {
            let mid = f32::midpoint(lo, hi);
            if bez(x1, x2, mid) < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        bez(y1, y2, f32::midpoint(lo, hi))
    }
}

/// One property's keyframes at progress `p`: `(offset, value)`, eased between each pair as CSS does.
pub(super) fn kf(p: f32, ease: Ease, stops: &[(f32, f32)]) -> f32 {
    let first = stops.first().copied().unwrap_or_default();
    if p <= first.0 {
        return first.1;
    }
    for pair in stops.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if p <= b.0 {
            return a.1 + (b.1 - a.1) * ease.at((p - a.0) / (b.0 - a.0).max(1e-6));
        }
    }
    stops.last().map_or(0.0, |s| s.1)
}

/// `animation-direction: alternate` with no end (or `n` turns): the progress there and back.
fn alternate(t: f32, dur: f32, n: Option<f32>) -> f32 {
    let mut turns = (t / dur).max(0.0);
    if let Some(n) = n {
        turns = turns.min(n);
    }
    let k = turns % 2.0;
    if k <= 1.0 { k } else { 2.0 - k }
}

/// How far a bit is through its own animation (`both`: held at either end).
fn progress(b: &Bit, t: f32) -> f32 {
    ((t - b.d) / b.t.max(0.01)).clamp(0.0, 1.0)
}

/// `rgb` with `a` (0..1) as `0xRRGGBBAA`.
pub(super) fn rgba_of(rgb: u32, a: f32) -> u32 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a byte
    let a = (a.clamp(0.0, 1.0) * 255.0).round() as u32;
    (rgb << 8) | a
}

/// `p` turned `deg` about `o`.
fn turn(p: (f32, f32), o: (f32, f32), deg: f32) -> (f32, f32) {
    let (s, c) = deg.to_radians().sin_cos();
    let (x, y) = (p.0 - o.0, p.1 - o.1);
    (o.0 + x * c - y * s, o.1 + x * s + y * c)
}

fn art(art: Art, x: f32, y: f32, size: f32, rot: f32, o: f32) -> Draw {
    Draw::Art {
        art,
        x,
        y,
        w: size,
        h: size,
        rot,
        mirror: false,
        o,
    }
}

fn solid(x: f32, y: f32, w: f32, h: f32, radius: f32, color: u32, o: f32) -> Draw {
    Draw::Rect {
        x,
        y,
        w,
        h,
        radius,
        from: color,
        to: None,
        angle: 0.0,
        o,
    }
}

/// A hue (degrees) at today's confetti saturation and lightness (`hsl(h 90% 55%)`).
pub(super) fn hsl(h: f32, s: f32, l: f32) -> u32 {
    let a = s * l.min(1.0 - l);
    let f = |n: f32| {
        let k = (n + h / 30.0) % 12.0;
        let v = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a byte
        let v = (v * 255.0).round() as u32;
        v
    };
    (f(0.0) << 16) | (f(8.0) << 8) | f(4.0)
}

/// Everything `layer` shows `t` seconds after it appeared, added to `out`.
pub(super) fn draw(layer: &Layer, t: f32, v: &View, out: &mut Vec<Draw>) {
    match layer.kind {
        Kind::Wash(tone) => wash(tone, layer.still, t, v, out),
        Kind::Flash => {
            let o = kf(
                if v.mini > 0.0 { t % 1.6 / 1.6 } else { t / 1.6 },
                EASE,
                &[
                    (0.0, 0.0),
                    (0.3, 0.0),
                    (0.32, 0.85),
                    (0.36, 0.1),
                    (0.4, 0.7),
                    (0.52, 0.0),
                    (1.0, 0.0),
                ],
            );
            if o > 0.0 {
                out.push(solid(0.0, 0.0, v.w, v.h, 0.0, 0xffff_ffff, o));
            }
        }
        Kind::Party | Kind::Baby(_) => banner(layer, t, v, out),
        Kind::Confetti => fall(layer, t, v, out),
        Kind::Glass => glass(layer.still, t, v, out),
        Kind::Splats => splats(layer, t, v, out),
        _ => {
            // the whole layer of lights fades as a wash does (.mw-lights)
            let fade = if layer.kind == Kind::Lights { wash_fade(t) } else { 1.0 };
            for (i, b) in layer.bits.iter().enumerate() {
                if layer.still {
                    still(layer.kind, i, b, t, v, out);
                } else {
                    let t = if v.mini > 0.0 { again(layer.kind, b, t) } else { t };
                    moving(layer.kind, i, b, t, v, fade, out);
                }
            }
        }
    }
}

/// A mini's bit goes round again after its delay (`animation-iteration-count: infinite`).
fn again(kind: Kind, b: &Bit, t: f32) -> f32 {
    match kind {
        Kind::Stamp => t % 2.8,
        _ if t > b.d => b.d + (t - b.d) % b.t.max(0.01),
        _ => t,
    }
}

fn wash_fade(t: f32) -> f32 {
    kf(t / 4.0, EASE, &[(0.0, 0.0), (0.12, 1.0), (0.8, 1.0), (1.0, 0.0)])
}

fn wash(tone: Tone, still: bool, t: f32, v: &View, out: &mut Vec<Draw>) {
    // reduced motion stops the fade: the tint just sits there
    let o = if still { 1.0 } else { wash_fade(t) };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a shape
    let aspect = (v.h / v.w.max(1.0) * 100.0).round() as u16;
    let full = |from: u32, to: (u32, f32), angle: f32| Draw::Rect {
        x: 0.0,
        y: 0.0,
        w: v.w,
        h: v.h,
        radius: 0.0,
        from,
        to: Some(to),
        angle,
        o,
    };
    let radial = |a: Art| Draw::Art {
        art: a,
        x: v.w / 2.0,
        y: v.h / 2.0,
        w: v.w,
        h: v.h,
        rot: 0.0,
        mirror: false,
        o,
    };
    out.push(match tone {
        Tone::Grey => full(rgba_of(0x46_5064, 0.5), (rgba_of(0x46_5064, 0.15), 1.0), 180.0),
        Tone::Dark => full(rgba_of(0x0f_1428, 0.65), (rgba_of(0x0f_1428, 0.3), 1.0), 180.0),
        Tone::Fire => full(rgba_of(0xff_5a14, 0.5), (rgba_of(0xff_5a14, 0.0), 0.55), 0.0),
        Tone::Warm => radial(Art::Warm(aspect)),
        Tone::Space => radial(Art::Space(aspect)),
    });
}

/// The em a bit's lengths are in (`.mw i { font-size }` and its kinds' own).
fn em(kind: Kind, b: &Bit) -> f32 {
    match kind {
        Kind::Sweep => 46.0 * b.s,
        Kind::Zig => 26.0 * b.s,
        Kind::Walk => 56.0 * (0.8 + b.s * 0.4),
        Kind::Settle => 22.0 * b.s,
        Kind::Flames => 56.0 * b.s,
        _ => 30.0 * b.s,
    }
}

/// How wide a box an emoji `f` px big is laid out in, itself in the middle: Segoe UI Emoji's letters are wider than
/// their size. (Apple's too under 24 px, by 3 px at most: left out.)
pub(super) const WIDE: f32 = if cfg!(windows) { 1.374 } else { 1.0 };

/// A bit that moves, by its kind's rule.
fn moving(kind: Kind, i: usize, b: &Bit, t: f32, v: &View, fade: f32, out: &mut Vec<Draw>) {
    let (w, h) = (v.w, v.h);
    let vmin = w.min(h) / 100.0;
    // a mini's sizes are its own (`.mw-mini .mw i`: 15 px, the walkers 22)
    let f = match kind {
        Kind::Walk if v.mini > 0.0 => 22.0 * v.mini,
        _ if v.mini > 0.0 => 15.0 * b.s * v.mini,
        _ => em(kind, b),
    };
    let p = progress(b, t);
    let emoji = || Art::Emoji(b.p.clone());
    let mut push = |a: Art, x: f32, y: f32, size: f32, rot: f32, o: f32| {
        if o > 0.0 && size > 0.0 {
            out.push(art(a, x, y, size, rot, o));
        }
    };
    match kind {
        Kind::Rain if &*b.p == ".drop" => {
            // three falls, each 45 % of the bit's time, leaning with the wind
            let dur = b.t * 0.45;
            let turns = ((t - b.d) / dur).clamp(0.0, 3.0);
            let q = if turns >= 3.0 { 1.0 } else { turns.fract() };
            let x = b.x * w + 1.0 - h * 0.2 * q;
            let y = -36.0 * b.s + 12.0 * b.s + (h + 40.0) * q;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a size step
            let step = (((b.s - 0.6) / 0.15).floor().clamp(0.0, 5.0)) as u8;
            let tall = 24.0 * b.s;
            // turned 11°: the picture's own box
            let (sin, cos) = 11f32.to_radians().sin_cos();
            out.push(Draw::Art {
                art: Art::Drop(step),
                x,
                y,
                w: 2.0 * cos + tall * sin,
                h: tall * cos + 2.0 * sin,
                rot: 0.0,
                mirror: false,
                o: 1.0,
            });
        }
        Kind::Rain => {
            let o = kf(p, LINEAR, &[(0.0, 0.0), (0.06, 1.0)]);
            let y = -0.7 * f + (h + 2.4 * f) * p;
            push(emoji(), b.x * w + WIDE * f / 2.0 + b.dx * p, y, f, b.r * p, o);
        }
        Kind::Float if &*b.p == ".bubble" => {
            let size = 36.0 * b.s;
            let rise = -h * (0.3 + b.f * 0.55);
            let at = |end: f32| kf(p, EASE_OUT, &[(0.0, 0.0), (0.8, end), (1.0, end)]);
            let scale = kf(
                p,
                EASE_OUT,
                &[(0.0, 1.0), (0.8, 1.0), (0.86, 1.5), (0.92, 1.9), (1.0, 1.9)],
            );
            let o = kf(
                p,
                EASE_OUT,
                &[
                    (0.0, 0.0),
                    (0.08, 0.95),
                    (0.8, 0.95),
                    (0.86, 1.0),
                    (0.92, 0.0),
                    (1.0, 0.0),
                ],
            );
            let y = h + size / 2.0 + at(rise);
            push(Art::Bubble, b.x * w + size / 2.0 + at(b.dx), y, size * scale, 0.0, o);
        }
        Kind::Float => {
            let x = kf(
                p,
                EASE_OUT,
                &[(0.0, 0.0), (0.3, b.dx * 0.5), (0.6, b.dx * -0.3), (1.0, b.dx)],
            );
            let y = kf(
                p,
                EASE_OUT,
                &[(0.0, 0.0), (0.3, -0.3 * h), (0.6, -0.62 * h), (1.0, -h - 2.4 * f)],
            );
            let rot = kf(p, EASE_OUT, &[(0.0, 0.0), (0.3, -8.0), (0.6, 8.0), (1.0, 0.0)]);
            let o = kf(p, EASE_OUT, &[(0.0, 0.0), (0.08, 1.0), (0.85, 1.0), (1.0, 0.0)]);
            push(emoji(), b.x * w + WIDE * f / 2.0 + x, h + 0.7 * f + y, f, rot, o);
        }
        Kind::Burst => {
            let e = Ease(0.1, 0.8, 0.3, 1.0);
            let m = 50.0 * vmin * 1.6;
            let k = e.at(p);
            let o = kf(p, e, &[(0.0, 0.0), (0.08, 1.0), (0.7, 1.0), (1.0, 0.0)]);
            let scale = 0.2 + 0.9 * k;
            let (x, y) = (w / 2.0 + (WIDE - 1.0) * f / 2.0 + b.bx * m * k, h / 2.0 + b.by * m * k);
            // its first keyframe has no `rotate`, so CSS mixes the two as matrices: the short way round, no full turns
            let r = (b.r + 180.0).rem_euclid(360.0) - 180.0;
            push(emoji(), x, y, f * scale, r * k, o);
        }
        Kind::Sweep | Kind::Zig => {
            let e = if kind == Kind::Zig { LINEAR } else { EASE_IN_OUT };
            let x = kf(
                p,
                e,
                &[
                    (0.0, 0.0),
                    (0.25, w * 0.25),
                    (0.5, w * 0.5),
                    (0.75, w * 0.75),
                    (1.0, w + 3.0 * f),
                ],
            );
            let mut y = kf(
                p,
                e,
                &[
                    (0.0, 0.0),
                    (0.25, -0.7 * f),
                    (0.5, 0.5 * f),
                    (0.75, -0.5 * f),
                    (1.0, 0.0),
                ],
            );
            let top = if kind == Kind::Zig {
                // the buzz, from the start
                y += -0.7 * f + 1.4 * f * EASE_IN_OUT.at(alternate(t, 0.16, None));
                h * (0.15 + b.f * 0.45)
            } else {
                b.f * (h - 2.0 * f)
            };
            let o = kf(p, e, &[(0.0, 0.0), (0.1, 0.95), (0.9, 0.95), (1.0, 0.0)]);
            push(emoji(), (WIDE / 2.0 - 1.5) * f + x, top + f / 2.0 + y, f, 0.0, o);
        }
        Kind::Walk => {
            // in from past the right edge, out past the left (the cat and the dog face left), bobbing
            let x = w + (2.0 - WIDE / 2.0) * f - (w + 4.0 * f) * p;
            let rot = if t < b.d {
                0.0
            } else {
                -6.0 + 12.0 * EASE_IN_OUT.at(alternate(t - b.d, 0.3, None))
            };
            push(emoji(), x, h - 6.0 - f / 2.0, f, rot, 1.0);
        }
        Kind::Stamp => {
            let q = (t / 2.8).clamp(0.0, 1.0);
            let scale = kf(
                q,
                EASE,
                &[
                    (0.0, 4.0),
                    (0.14, 0.9),
                    (0.2, 1.08),
                    (0.26, 1.0),
                    (0.82, 1.0),
                    (1.0, 1.15),
                ],
            );
            let rot = kf(q, EASE, &[(0.0, -12.0), (0.14, -6.0)]);
            let o = kf(q, EASE, &[(0.0, 0.0), (0.14, 1.0), (0.82, 1.0), (1.0, 0.0)]);
            let size = if v.mini > 0.0 {
                26.0 * v.mini
            } else {
                (w * 0.26).min(160.0)
            };
            push(Art::Stamp(b.p.clone()), w / 2.0, h * 0.45, size * scale, rot, o);
        }
        Kind::Pop => {
            let q = (t / 3.6).clamp(0.0, 1.0);
            let size = (w * 0.3).min(150.0);
            let y = kf(
                q,
                EASE,
                &[(0.0, 1.1), (0.14, -0.12), (0.22, 0.0), (0.82, 0.0), (1.0, 1.1)],
            );
            let scale = kf(q, EASE, &[(0.0, 0.6), (0.14, 1.1), (0.22, 1.0)]);
            push(emoji(), w / 2.0, h - size / 2.0 + y * size, size * scale, 0.0, 1.0);
        }
        Kind::Twinkle => {
            let o = kf(p, EASE, &[(0.0, 0.0), (0.2, 1.0), (0.4, 0.3), (0.6, 1.0), (1.0, 0.0)]);
            let scale = kf(p, EASE, &[(0.0, 0.2), (0.2, 1.0), (0.6, 1.0), (1.0, 0.5)]);
            let rot = kf(p, EASE, &[(0.6, 0.0), (1.0, 40.0)]);
            let (a, size, dot) = small(b, f);
            push(a, b.x * w + dot.0 / 2.0, b.y * h + dot.1 / 2.0, size * scale, rot, o);
        }
        Kind::Settle => {
            let x = kf(
                p,
                LINEAR,
                &[(0.0, 0.0), (0.2, b.dx * 0.4), (0.38, b.dx * -0.2), (0.55, b.dx * 0.5)],
            );
            let floor = h + 0.2 * f - b.f * 0.8 * f;
            let y = kf(
                p,
                LINEAR,
                &[(0.0, 0.0), (0.2, h * 0.25), (0.38, h * 0.62), (0.55, floor)],
            );
            let rot = kf(
                p,
                LINEAR,
                &[(0.0, 0.0), (0.2, b.r * 0.25), (0.38, b.r * 0.6), (0.55, b.r)],
            );
            let o = kf(p, LINEAR, &[(0.0, 0.0), (0.05, 1.0), (0.9, 1.0), (1.0, 0.0)]);
            let (a, size, dot) = small(b, f);
            push(a, b.x * w + dot.0 / 2.0 + x, -1.2 * f + dot.1 / 2.0 + y, size, rot, o);
        }
        Kind::Flames => {
            let e = EASE_IN_OUT;
            let lift = |k: f32| -b.f * k * f;
            let ty = kf(
                p,
                e,
                &[
                    (0.0, f),
                    (0.3, lift(0.3)),
                    (0.45, lift(0.45)),
                    (0.6, lift(0.35)),
                    (0.75, lift(0.5)),
                    (1.0, f),
                ],
            );
            let sx = kf(
                p,
                e,
                &[
                    (0.0, 0.6),
                    (0.3, 1.0),
                    (0.45, 1.05),
                    (0.6, 0.95),
                    (0.75, 1.05),
                    (1.0, 0.7),
                ],
            );
            let sy = kf(
                p,
                e,
                &[
                    (0.0, 0.6),
                    (0.3, 1.15),
                    (0.45, 0.95),
                    (0.6, 1.2),
                    (0.75, 1.0),
                    (1.0, 0.7),
                ],
            );
            let o = kf(p, e, &[(0.0, 0.0), (0.15, 1.0), (0.75, 1.0), (1.0, 0.0)]);
            if o > 0.0 {
                // it stretches from its foot
                let foot = h + 0.6 * f;
                out.push(Draw::Art {
                    art: emoji(),
                    x: b.x * w + WIDE * f / 2.0,
                    y: foot + ty - f * sy / 2.0,
                    w: f * sx,
                    h: f * sy,
                    rot: 0.0,
                    mirror: false,
                    o,
                });
            }
        }
        Kind::Steam => {
            let e = EASE_OUT;
            let x = kf(p, e, &[(0.0, 0.0), (0.5, b.dx * 0.3), (1.0, b.dx)]);
            let y = kf(p, e, &[(0.0, 0.0), (0.5, -0.2 * h), (1.0, -0.45 * h)]);
            let scale = kf(p, e, &[(0.0, 1.0), (0.5, 2.0), (1.0, 4.0)]);
            let o = kf(p, e, &[(0.0, 0.0), (0.2, 0.8), (1.0, 0.0)]);
            let (cx, cy) = steam_at(b, v);
            // 34 px blurred by 8: the picture holds the blur around it
            push(Art::Steam, cx + x, cy + y, STEAM_BOX * scale, 0.0, o);
        }
        Kind::Lights => {
            let k = EASE_IN_OUT.at(alternate(t - b.d, 1.1, Some(4.0)));
            let x = b.x * w - 0.22 * w + 0.44 * w * k;
            let y = b.y * h + 0.12 * h - 0.24 * h * k;
            push(light(b), x, y, 46.0 * vmin, 0.0, fade);
        }
        Kind::Ball => {
            let q = (t / 4.0).clamp(0.0, 1.0);
            let ty = kf(
                q,
                EASE,
                &[(0.0, -1.3 * 76.0), (0.15, 12.0), (0.85, 12.0), (1.0, -1.3 * 76.0)],
            );
            let rot = -10.0 + 20.0 * EASE_IN_OUT.at(alternate(t, 1.0, None));
            // it hangs from a point 30 px above the window
            let (x, y) = turn((w / 2.0, 38.0 + ty), (w / 2.0, -30.0), rot);
            push(emoji(), x, y, 76.0, rot, 1.0);
        }
        Kind::Rocket => {
            let e = Ease(0.5, 0.0, 0.9, 0.6);
            let q = (t / 2.8).clamp(0.0, 1.0);
            let vh = h / 100.0;
            let x = kf(q, e, &[(0.0, 0.0), (0.15, 2.0 * vh), (0.2, 3.0 * vh), (1.0, h * 1.1)]);
            let y = kf(
                q,
                e,
                &[(0.0, 0.0), (0.15, -2.0 * vh), (0.2, -3.0 * vh), (1.0, -h * 1.2)],
            );
            let rot = kf(q, e, &[(0.0, 0.0), (0.15, -2.0), (0.2, 2.0), (1.0, 0.0)]);
            let (left, top) = (w * 0.12 + x, h + 16.0 + y);
            push(emoji(), left + WIDE * 40.0, top + 40.0, 80.0, rot, 1.0);
            // the flame: a blurred bar from under the rocket, down and to the left
            let long = h * 0.5;
            let (side, anchor) = flame_box(long);
            push(
                Art::Flame,
                left + WIDE * 8.0 + 8.0 - anchor.0 + side / 2.0,
                top + 56.0 - anchor.1 + side / 2.0,
                side,
                0.0,
                1.0,
            );
        }
        Kind::Clink => clink(i, b, t, v, out),
        Kind::Rays => {
            let q = (t / 4.0).clamp(0.0, 1.0);
            let o = kf(q, EASE_OUT, &[(0.0, 0.0), (0.2, 1.0), (0.8, 1.0), (1.0, 0.0)]);
            let scale = kf(q, EASE_OUT, &[(0.0, 0.4), (0.2, 1.0)]);
            rays(b, (t / 9.0 * 360.0) % 18.0, scale, o, v, out);
        }
        Kind::Arc => {
            let q = (t / 4.0).clamp(0.0, 1.0);
            let o = kf(q, EASE_OUT, &[(0.0, 0.0), (0.08, 0.85), (0.8, 0.85), (1.0, 0.0)]);
            // revealed from the left, the top half only
            arc(v, kf(q, EASE_OUT, &[(0.0, 0.0), (0.45, 1.0)]), false, o, out);
        }
        Kind::Wash(_) | Kind::Flash | Kind::Confetti | Kind::Party | Kind::Glass | Kind::Splats | Kind::Baby(_) => {}
    }
}

/// A star, a snowflake, or the emoji itself: its picture, the picture's size, and its box's (a dot's picture holds the
/// glow around it).
fn small(b: &Bit, f: f32) -> (Art, f32, (f32, f32)) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a size step
    let tenths = (b.s * 10.0).round() as u8;
    match &*b.p {
        ".star" => {
            let dot = 4.0 * f32::from(tenths) / 10.0;
            (Art::Star(tenths), dot + 2.0 * STAR_GLOW, (dot, dot))
        }
        ".flake" => {
            let dot = 9.0 * f32::from(tenths) / 10.0;
            (Art::Flake(tenths), dot + 2.0 * FLAKE_GLOW, (dot, dot))
        }
        _ => (Art::Emoji(b.p.clone()), f, (WIDE * f, f)),
    }
}

/// How far a star's and a flake's glows reach (`0 0 6px`, `0 0 4px`): three sigmas, a CSS blur being two.
pub(super) const STAR_GLOW: f32 = 9.0;
pub(super) const FLAKE_GLOW: f32 = 6.0;
/// The steam puff's picture: 34 px plus its blur.
pub(super) const STEAM_BOX: f32 = 66.0;

fn steam_at(b: &Bit, v: &View) -> (f32, f32) {
    let x = v.w / 2.0 - 40.0 + b.f * 80.0 + 17.0;
    (x, v.h - (v.w * 0.22).min(110.0) - 17.0)
}

/// A light's picture: its hue in 24 steps.
fn light(b: &Bit) -> Art {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a hue step
    let h = (b.h / 15.0) as u8;
    Art::Light(h.min(23))
}

/// The flame's picture (a square) for a bar `long` px, and where its top's middle is in it.
pub(super) fn flame_box(long: f32) -> (f32, (f32, f32)) {
    let side = long * std::f32::consts::FRAC_1_SQRT_2 + 40.0;
    (side, (side - 20.0, 20.0))
}

/// The two mugs meeting, mirrored, and the spark over them.
fn clink(i: usize, b: &Bit, t: f32, v: &View, out: &mut Vec<Draw>) {
    let (w, h) = (v.w, v.h);
    let q = (t / 2.9).clamp(0.0, 1.0);
    let spark = i == 2;
    let size = if spark { 64.0 } else { (w * 0.22).min(120.0) };
    let left = w / 2.0
        + size
            * match i {
                0 => -1.05,
                1 => 0.05,
                _ => -0.5,
            };
    let top = h * if spark { 0.26 } else { 0.38 };
    let wide = WIDE * size;
    let (c, o) = (
        (left + wide / 2.0, top + size / 2.0),
        (left + wide * 0.8, top + size * 0.9),
    );
    let e = EASE_IN_OUT;
    let (x, y, scale, rot, opacity) = if spark {
        let s = kf(q, e, &[(0.0, 0.2), (0.4, 0.2), (0.48, 1.4), (0.7, 1.0), (1.0, 1.0)]);
        let a = kf(q, e, &[(0.0, 0.0), (0.4, 0.0), (0.48, 1.0), (0.7, 1.0), (1.0, 0.0)]);
        (o.0 + (c.0 - o.0) * s, o.1 + (c.1 - o.1) * s, s, 0.0, a)
    } else {
        let tx = kf(
            q,
            e,
            &[(0.0, -0.6 * w), (0.35, -0.1 * wide), (0.42, 0.0), (0.52, -0.08 * wide)],
        );
        let rot = kf(q, e, &[(0.0, 0.0), (0.35, -10.0), (0.42, 16.0), (0.52, 0.0)]);
        let a = kf(q, e, &[(0.0, 0.0), (0.35, 1.0), (0.85, 1.0), (1.0, 0.0)]);
        let p = turn(c, o, rot);
        (p.0 + tx, p.1, 1.0, rot, a)
    };
    let mirror = i == 1;
    // mirrored about its own pivot: the same moves, from the other side
    let (x, rot) = if mirror { (2.0 * o.0 - x, -rot) } else { (x, rot) };
    if opacity > 0.0 {
        out.push(Draw::Art {
            art: Art::Emoji(b.p.clone()),
            x,
            y,
            w: size * scale,
            h: size * scale,
            rot,
            mirror,
            o: opacity,
        });
    }
}

fn rays(b: &Bit, spin: f32, scale: f32, o: f32, v: &View, out: &mut Vec<Draw>) {
    let vmin = v.w.min(v.h) / 100.0;
    let (x, y) = (v.w - 16.0 * vmin, 16.0 * vmin);
    if o <= 0.0 {
        return;
    }
    // the rays repeat every 18°: 12 pictures make the whole spin
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0..12
    let step = (spin / 1.5) as u8 % 12;
    out.push(art(Art::Rays(step), x, y, 56.0 * 1.9 * vmin * scale, 0.0, o));
    out.push(art(Art::Emoji(b.p.clone()), x, y, 20.0 * vmin * scale, 0.0, o));
}

/// The rainbow arc: six bands of a ring; `shown` from the left, the top half unless `whole`.
fn arc(v: &View, shown: f32, whole: bool, o: f32, out: &mut Vec<Draw>) {
    let vmin = v.w.min(v.h) / 100.0;
    let (cx, cy, r) = (v.w / 2.0, v.h - 10.0 * vmin, 55.0 * vmin);
    if shown <= 0.0 || o <= 0.0 {
        return;
    }
    let clip = (!whole).then_some((cx - r, cy - r, 2.0 * r * shown, r));
    let colors = [0xe4_0303, 0xff_8c00, 0xff_ed00, 0x00_8026, 0x00_4dff, 0x75_0787];
    for (n, color) in colors.into_iter().enumerate() {
        #[allow(clippy::cast_precision_loss)] // 0..6
        let inner = r * (0.62 + 0.04 * n as f32);
        let outer = inner + r * 0.04;
        let sweep = if whole { 360.0 } else { 180.0 };
        let steps = 64_u16;
        let at = |radius: f32, k: u16| {
            let a = (180.0 + sweep * f32::from(k) / f32::from(steps)).to_radians();
            (cx + radius * a.cos(), cy + radius * a.sin())
        };
        let pts = (0..=steps)
            .map(|k| at(outer, k))
            .chain((0..=steps).rev().map(|k| at(inner, k)))
            .collect();
        out.push(Draw::Poly {
            pts,
            color: rgba_of(color, 1.0),
            clip,
            o,
        });
    }
}

/// Reduced motion: the bit where it is, fading in and out, nothing moving.
fn still(kind: Kind, i: usize, b: &Bit, t: f32, v: &View, out: &mut Vec<Draw>) {
    let (w, h) = (v.w, v.h);
    let vmin = w.min(h) / 100.0;
    let o = kf(t / 2.5, EASE, &[(0.0, 0.0), (0.15, 1.0), (0.8, 1.0), (1.0, 0.0)]);
    if o <= 0.0 {
        return;
    }
    let f = em(kind, b);
    let mut push = |a: Art, x: f32, y: f32, size: f32| out.push(art(a, x, y, size, 0.0, o));
    let emoji = || Art::Emoji(b.p.clone());
    match kind {
        // scattered kinds sit at their own place
        Kind::Rain
        | Kind::Float
        | Kind::Burst
        | Kind::Sweep
        | Kind::Walk
        | Kind::Settle
        | Kind::Twinkle
        | Kind::Flames
        | Kind::Zig
        | Kind::Steam => {
            let (x, y) = (b.x * w, b.y * h);
            match &*b.p {
                ".drop" => {
                    let tall = 24.0 * b.s;
                    out.push(Draw::Rect {
                        x,
                        y,
                        w: 2.0,
                        h: tall,
                        radius: 1.0,
                        from: 0xa9d4_ff00,
                        to: Some((0xa9d4_ffff, 1.0)),
                        angle: 180.0,
                        o,
                    });
                }
                ".bubble" => push(Art::Bubble, x + 18.0 * b.s, y + 18.0 * b.s, 36.0 * b.s),
                ".steam" => push(Art::Steam, x + 17.0, y + 17.0, STEAM_BOX),
                _ => {
                    let (a, size, dot) = small(b, f);
                    push(a, x + dot.0 / 2.0, y + dot.1 / 2.0, size);
                }
            }
        }
        Kind::Stamp => push(Art::Stamp(b.p.clone()), w / 2.0, h * 0.45, (w * 0.26).min(160.0)),
        Kind::Pop => {
            let size = (w * 0.3).min(150.0);
            push(emoji(), w / 2.0, h - size / 2.0, size);
        }
        Kind::Ball => push(emoji(), w / 2.0, 38.0, 76.0),
        Kind::Rays => rays(b, 0.0, 1.0, o, v, out),
        // no reveal to stop it: the whole ring
        Kind::Arc => arc(v, 1.0, true, o, out),
        // waiting just under the window, as today's does with no flight
        Kind::Rocket => push(emoji(), w * 0.12 + WIDE * 40.0, h + 56.0, 80.0),
        Kind::Clink => {
            let spark = i == 2;
            let size = if spark { 64.0 } else { (w * 0.22).min(120.0) };
            let left = w / 2.0
                + size
                    * match i {
                        0 => -1.05,
                        1 => 0.05,
                        _ => -0.5,
                    };
            let top = h * if spark { 0.26 } else { 0.38 };
            out.push(Draw::Art {
                art: emoji(),
                x: left + WIDE * size * if i == 1 { 1.1 } else { 0.5 },
                y: top + size / 2.0,
                w: size,
                h: size,
                rot: 0.0,
                mirror: i == 1,
                o,
            });
        }
        Kind::Lights => push(light(b), b.x * w, b.y * h, 46.0 * vmin),
        Kind::Wash(_) | Kind::Flash | Kind::Confetti | Kind::Party | Kind::Glass | Kind::Splats | Kind::Baby(_) => {}
    }
}

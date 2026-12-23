//! The piano roll's canvas: rows, grid lines, notes, keyboard, ruler and velocity stalks.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::{Bounds, Pixels, Rgba, Window, fill, point, rgb, size};
use pf_core::jam::roll::{Id, Note, PPQ};

use super::geo::{Geo, KEYS_W, ROW, RULER_H, VEL_H, black};
use crate::mixer::look::{light, mix};
use crate::palette::pal;
use crate::views::jam::{alpha, u, un};

pub(super) struct Paint {
    pub(super) geo: Geo,
    pub(super) notes: Vec<Note>,
    pub(super) sel: BTreeSet<Id>,
    pub(super) length: i64,
    pub(super) origin: i64,
    pub(super) bar: i64,
    /// The grid's step, ticks.
    pub(super) step: i64,
    pub(super) color: u32,
    /// The playhead, region ticks.
    pub(super) head: i64,
    /// A marquee being drawn: (tick, y) corners.
    pub(super) marquee: Option<((i64, f32), (i64, f32))>,
    pub(super) bounds: Rc<Cell<Bounds<Pixels>>>,
}

#[allow(clippy::cast_precision_loss, clippy::too_many_lines)] // px; one canvas, back to front
pub(super) fn paint(b: Bounds<Pixels>, p: &Paint, window: &mut Window) {
    p.bounds.set(b);
    let mut g = p.geo;
    (g.w, g.h) = (un(b.size.width), un(b.size.height));
    let mut q = |x: f32, y: f32, w: f32, h: f32, c: Rgba| {
        if w > 0. && h > 0. {
            let r = Bounds::new(point(b.origin.x + u(x), b.origin.y + u(y)), size(u(w), u(h)));
            window.paint_quad(fill(r, c));
        }
    };
    let ground = if light() { pal().bg } else { pal().deep };
    let (w, h, grid_h) = (g.w, g.h, g.grid_h());
    let bottom = RULER_H + grid_h;
    q(0., 0., w, h, rgb(ground));
    // a clip to the grid by hand: what is outside it is simply not drawn
    let cut = |x: f32, y: f32, width: f32, height: f32| {
        let (x1, y1) = ((x + width).min(w), (y + height).min(bottom));
        let (x, y) = (x.max(KEYS_W), y.max(RULER_H));
        (x, y, x1 - x, y1 - y)
    };
    for key in g.key(bottom)..=g.key(RULER_H) {
        let y = g.y(key);
        let (x, y2, width, height) = cut(KEYS_W, y, w, ROW);
        if black(key) {
            q(x, y2, width, height, alpha(pal().row, 0.45));
        }
        // a line under every row, a stronger one under each C
        let (x, y2, width, height) = cut(KEYS_W, y + ROW - 1., w, 1.);
        q(
            x,
            y2,
            width,
            height,
            alpha(pal().row, if key % 12 == 0 { 1.0 } else { 0.4 }),
        );
    }
    // the song's beats and bars, and the chosen grid where its lines aren't too close
    let step = if f64::from(p.step as f32) * g.ppt >= 6. {
        p.step
    } else {
        PPQ
    };
    let first = (g.tick(KEYS_W) + p.origin).div_euclid(step) * step - p.origin;
    let mut t = first;
    while g.x(t) < w {
        let x = g.x(t);
        let song = t + p.origin;
        if x >= KEYS_W {
            let k = if song.rem_euclid(p.bar) == 0 {
                1.0
            } else if song.rem_euclid(PPQ) == 0 {
                0.75
            } else {
                0.4
            };
            q(x, RULER_H, 1., h - RULER_H, alpha(pal().muted, k * 0.5));
        }
        t += step;
    }
    // outside the region: shaded
    for (a, z) in [(g.x(0).min(KEYS_W), g.x(0)), (g.x(p.length), w)] {
        let (x, y, width, height) = cut(a, RULER_H, z - a, grid_h);
        q(x, y, width, height, alpha(0, 0.28));
    }
    for n in &p.notes {
        let (a, z) = (g.x(n.at), g.x(n.end()));
        let (x, y, width, height) = cut(a, g.y(n.key) + 1., (z - a - 1.).max(3.), ROW - 2.);
        if width <= 0. || height <= 0. {
            continue;
        }
        // velocity as brightness
        let hue = mix(ground, p.color, 0.4 + 0.6 * f32::from(n.vel) / 127.);
        q(x, y, width, height, rgb(hue));
        if p.sel.contains(&n.id()) {
            let ink = rgb(pal().text);
            q(x, y, width, 2., ink);
            q(x, y + height - 2., width, 2., ink);
            q(x, y, 2., height, ink);
            q(x + width - 2., y, 2., height, ink);
        }
    }
    if let Some(((t0, y0), (t1, y1))) = p.marquee {
        let (a, z) = (g.x(t0.min(t1)), g.x(t0.max(t1)));
        let (x, y, width, height) = cut(a, y0.min(y1), z - a, (y1 - y0).abs());
        q(x, y, width, height, alpha(pal().accent, 0.25));
    }
    let head = g.x(p.head);
    if head >= KEYS_W && p.head <= p.length {
        q(head, 0., 1.5, h, rgb(crate::palette::pal().hi_line));
    }
    // the ruler
    q(0., 0., w, RULER_H - 1., rgb(pal().panel));
    let first_bar = (g.tick(KEYS_W) + p.origin).div_euclid(p.bar) * p.bar - p.origin;
    let mut t = first_bar;
    while g.x(t) < w {
        if g.x(t) >= KEYS_W {
            q(g.x(t), 4., 1., RULER_H - 5., rgb(pal().muted));
        }
        t += p.bar;
    }
    if head >= KEYS_W && p.head <= p.length {
        q(head - 2., 0., 5., 6., rgb(crate::palette::pal().hi_line));
    }
    // the keyboard
    q(0., RULER_H, KEYS_W, grid_h, rgb(0x00e8_e8ea));
    for key in g.key(bottom)..=g.key(RULER_H) {
        let y = g.y(key);
        let (y0, y1) = (y.max(RULER_H), (y + ROW).min(bottom));
        if black(key) {
            q(0., y0, KEYS_W * 0.62, y1 - y0, rgb(0x002b_2d31));
        } else if y + ROW - 1. > RULER_H && y + ROW <= bottom && matches!(key % 12, 0 | 5) {
            q(0., y + ROW - 1., KEYS_W, 1., rgb(0x008a_8d93));
        }
    }
    q(KEYS_W - 1., RULER_H, 1., grid_h, rgb(pal().row));
    if g.vel {
        let top = h - VEL_H;
        q(0., top, KEYS_W, VEL_H, rgb(pal().panel));
        q(0., top, w, 1., rgb(pal().muted));
        for n in &p.notes {
            let x = g.x(n.at);
            if x < KEYS_W || x > w {
                continue;
            }
            let tall = (VEL_H - 8.) * f32::from(n.vel) / 127.;
            let c = if p.sel.contains(&n.id()) {
                rgb(pal().text)
            } else {
                rgb(p.color)
            };
            q(x, h - 4. - tall, 2., tall, c);
            q(x - 2., h - 4. - tall - 2., 6., 5., c);
        }
    }
}

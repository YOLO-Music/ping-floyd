//! What the chat's own effects look like at a time: the party's confetti and banner, baby talk's banner, rain and
//! pacifier, and chocolate milk's glass and splats (style.css `.beth`, `.baby`, `.choco`).
use super::{Art, Draw, EASE, EASE_IN, EASE_IN_OUT, EASE_OUT, Ease, Kind, Layer, View, WIDE};
use super::{alternate, art, hsl, kf, rgba_of, solid, turn};

/// An 8 by 14 confetti piece (corners rounded by 2) centred at `c`, turned.
fn confetti(c: (f32, f32), rot: f32, color: u32) -> Draw {
    let pts = [
        (-2.0, -7.0),
        (2.0, -7.0),
        (4.0, -5.0),
        (4.0, 5.0),
        (2.0, 7.0),
        (-2.0, 7.0),
        (-4.0, 5.0),
        (-4.0, -5.0),
    ]
    .map(|p: (f32, f32)| turn((c.0 + p.0, c.1 + p.1), c, rot));
    Draw::Poly {
        pts: pts.to_vec(),
        color: rgba_of(color, 1.0),
        clip: None,
        o: 1.0,
    }
}

/// The confetti (`burst`'s bits falling and spinning), and baby talk's rain.
pub(super) fn fall(layer: &Layer, t: f32, v: &View, out: &mut Vec<Draw>) {
    let e = Ease(0.3, 0.5, 0.6, 1.0);
    for (i, b) in layer.bits.iter().enumerate() {
        let k = e.at(((t - b.d) / 2.5).clamp(0.0, 1.0));
        let (x, rot) = (b.x * v.w + b.dx * k, b.r * k);
        match layer.kind {
            Kind::Baby(_) => {
                // in the middle of a line 1.4 em high
                let y = -40.0 + 19.6 + (v.h + 32.0) * k;
                out.push(art(Art::Emoji(b.p.clone()), x + WIDE * 14.0, y, 28.0, rot, 1.0));
            }
            Kind::Party => {
                let colors = [0xe4_0303, 0xff_8c00, 0xff_ed00, 0x00_8026, 0x00_4dff, 0x75_0787];
                let y = -16.0 + 7.0 + (v.h + 32.0) * k;
                out.push(confetti((x + 4.0, y), rot, colors[i % colors.len()]));
            }
            _ => {
                let y = -16.0 + 7.0 + (v.h + 32.0) * k;
                out.push(confetti((x + 4.0, y), rot, hsl(b.h, 0.9, 0.55)));
            }
        }
    }
}

pub(super) fn banner(layer: &Layer, t: f32, v: &View, out: &mut Vec<Draw>) {
    let baby = matches!(layer.kind, Kind::Baby(_));
    let q = (t / 3.0).clamp(0.0, 1.0);
    let (o, scale, down) = if layer.still {
        (1.0, 1.0, 0.0)
    } else if baby {
        let o = kf(q, EASE, &[(0.0, 0.0), (0.14, 1.0), (0.8, 1.0), (1.0, 0.0)]);
        let y = kf(q, EASE, &[(0.0, -0.6 * v.h), (0.14, 0.0), (0.2, -40.0), (0.26, 0.0)]);
        (o, 1.0, y)
    } else {
        let o = kf(q, EASE, &[(0.0, 0.0), (0.12, 1.0), (0.75, 1.0), (1.0, 0.0)]);
        (o, kf(q, EASE, &[(0.0, 0.5), (0.12, 1.0)]), 0.0)
    };
    let rattle = (layer.kind == Kind::Baby(true)).then(|| {
        if layer.still {
            0.0
        } else {
            -30.0 + 60.0 * EASE_IN_OUT.at(alternate(t, 0.18, None))
        }
    });
    let banner = Draw::Banner {
        text: layer.text.clone(),
        y: v.h * 0.3 + down,
        scale,
        baby,
        rattle,
        o,
    };
    // today's order: the party's confetti is added after its banner, baby talk's pacifier and rain after theirs
    if o > 0.0 {
        out.push(banner);
    }
    if layer.kind == Kind::Baby(false) && !layer.still {
        paci(t, v, out);
    }
    fall(layer, t, v, out);
}

/// The pacifier popping off (`baby-paci`).
fn paci(t: f32, v: &View, out: &mut Vec<Draw>) {
    let q = ((t - 0.3) / 2.6).clamp(0.0, 1.0);
    let y = kf(q, EASE_IN, &[(0.0, 0.0), (0.15, -70.0), (1.0, v.h)]);
    let rot = kf(q, EASE_IN, &[(0.0, 0.0), (0.15, -25.0), (1.0, 260.0)]);
    let o = kf(q, EASE_IN, &[(0.15, 1.0), (1.0, 0.6)]);
    out.push(art(Art::Paci, v.w / 2.0, v.h * 0.3 - 48.0 + 32.0 + y, 64.0, rot, o));
}

/// The glass: rises, wobbles, drains through its straw with bubbles, a sparkle, fades (`.choco`). The points are the
/// template's 120 by 200 drawing, shown 150 by 250.
pub(super) fn glass(still: bool, t: f32, v: &View, out: &mut Vec<Draw>) {
    let q = (t / 3.0).clamp(0.0, 1.0);
    let (left, top) = (v.w / 2.0 - 75.0, v.h - 96.0 - 250.0);
    let (o, ty, rot) = if still {
        (1.0, 0.0, 0.0)
    } else {
        let o = kf(q, EASE, &[(0.0, 0.0), (0.12, 1.0), (0.88, 1.0), (1.0, 0.0)]);
        let ty = kf(q, EASE, &[(0.0, 275.0), (0.12, 0.0)]);
        let rot = kf(
            q,
            EASE,
            &[
                (0.0, 0.0),
                (0.18, -7.0),
                (0.24, 6.0),
                (0.3, -3.0),
                (0.35, 0.0),
                (0.88, 0.0),
            ],
        );
        (o, ty, rot)
    };
    if o <= 0.0 {
        return;
    }
    let mid = (v.w / 2.0, top + 125.0);
    let at = |x: f32, y: f32| turn((left + x * 1.25, top + y * 1.25 + ty), mid, rot);
    // the milk sinks to the bottom
    let drain = if still {
        1.0
    } else {
        kf(((t - 1.1) / 1.5).clamp(0.0, 1.0), EASE_IN, &[(0.0, 1.0), (1.0, 0.02)])
    };
    // its shadow, turning with it
    let (x, y) = at(60.0, 104.8);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0..=20
    let level = (drain * 20.0).round() as u8;
    out.push(Draw::Art {
        art: Art::GlassShadow(level),
        x,
        y,
        w: 248.0,
        h: 348.0,
        rot,
        mirror: false,
        o,
    });
    let milk = |x: f32, y: f32| at(x, 186.0 + (y - 186.0) * drain);
    let poly = |pts: &[(f32, f32)], color: u32| Draw::Poly {
        pts: pts.iter().map(|p| milk(p.0, p.1)).collect(),
        color,
        clip: None,
        o,
    };
    out.push(poly(
        &[(25.5, 52.0), (94.5, 52.0), (87.0, 186.0), (33.0, 186.0)],
        0x7b4a_2dff,
    ));
    out.push(poly(
        &[(25.5, 52.0), (94.5, 52.0), (94.1, 59.0), (25.9, 59.0)],
        0xa871_4fff,
    ));
    // bubbles: waiting, then up twice
    let q = ((t - 1.2) / 0.8).clamp(0.0, 2.0);
    let q = if q >= 2.0 { 1.0 } else { q.fract() };
    let (bo, up) = (0.8 * (1.0 - EASE_OUT.at(q)), -70.0 * EASE_OUT.at(q));
    if !still && bo > 0.0 {
        for (x, y, r) in [(45.0, 160.0, 4.0), (62.0, 172.0, 3.0), (76.0, 150.0, 3.5)] {
            let (cx, cy) = at(x, y + up);
            let r = r * 1.25;
            out.push(solid(cx - r, cy - r, 2.0 * r, 2.0 * r, r, 0xffff_ffff, bo * o));
        }
    }
    // the bendy straw, striped
    let mut straw = vec![at(74.0, 178.0), at(78.0, 44.0)];
    for k in 1..=12_u8 {
        let s = f32::from(k) / 12.0;
        let bend = |a: f32, c: f32, b: f32| (1.0 - s).powi(2) * a + 2.0 * s * (1.0 - s) * c + s * s * b;
        straw.push(at(bend(78.0, 80.0, 100.0), bend(44.0, 22.0, 14.0)));
    }
    straw.push(at(116.0, 8.0));
    for (color, dash) in [(rgba_of(v.accent, 1.0), None), (0xffff_ffff, Some((7.5, 11.25)))] {
        out.push(Draw::Line {
            pts: straw.clone(),
            width: 8.75,
            color,
            dash,
            closed: false,
            o,
        });
    }
    let glass: Vec<_> = [(22.0, 22.0), (98.0, 22.0), (88.0, 190.0), (32.0, 190.0)]
        .iter()
        .map(|p| at(p.0, p.1))
        .collect();
    out.push(Draw::Poly {
        pts: glass.clone(),
        color: v.wash,
        clip: None,
        o,
    });
    out.push(Draw::Line {
        pts: glass,
        width: 5.0,
        color: rgba_of(v.muted, 1.0),
        dash: None,
        closed: true,
        o,
    });
    let q = ((t - 2.5) / 0.5).clamp(0.0, 1.0);
    let so = kf(q, EASE, &[(0.0, 0.0), (0.6, 1.0)]);
    if !still && so > 0.0 {
        let scale = kf(q, EASE, &[(0.0, 0.3), (0.6, 1.25), (1.0, 1.0)]);
        let (x, y) = turn((left + 158.0, top + 14.0), mid, rot);
        out.push(art(Art::Emoji("✨".into()), x, y, 32.0 * scale, rot, so * o));
    }
}

/// A splat's lumpy outline in a `w` by `h` box: CSS elliptical corners from its eight radii (percent).
fn blob(w: f32, h: f32, radii: &[f32; 8]) -> Vec<(f32, f32)> {
    // as CSS: radii that overlap shrink together
    let [a, b, c, d, e, f, g, i] = radii.map(|r| r / 100.0);
    let k = [a + b, d + c, e + i, f + g].iter().fold(1.0f32, |k, s| k.min(1.0 / s));
    let (rx, ry) = ([a, b, c, d].map(|r| r * w * k), [e, f, g, i].map(|r| r * h * k));
    let corners = [
        (rx[0], ry[0], 180.0),
        (w - rx[1], ry[1], 270.0),
        (w - rx[2], h - ry[2], 0.0),
        (rx[3], h - ry[3], 90.0),
    ];
    let mut pts = Vec::with_capacity(36);
    for (n, (cx, cy, from)) in corners.into_iter().enumerate() {
        for step in 0..=8_u8 {
            let t = (from + 90.0 * f32::from(step) / 8.0_f32).to_radians();
            pts.push((cx + rx[n] * t.cos(), cy + ry[n] * t.sin()));
        }
    }
    pts
}

pub(super) fn splats(layer: &Layer, t: f32, v: &View, out: &mut Vec<Draw>) {
    let e = Ease(0.2, 0.9, 0.3, 1.0);
    for (i, b) in layer.bits.iter().enumerate() {
        let (left, top) = (b.x * v.w, b.y * v.h);
        let (w, h) = (b.size, b.size * b.tall);
        let drips = i % 4 == 0;
        let q = ((t - b.d) / 3.0).clamp(0.0, 1.0);
        let (scale, down, o, rot) = if layer.still {
            (1.0, 0.0, 0.92, 0.0)
        } else {
            (
                kf(q, e, &[(0.0, 0.0), (0.1, 1.2), (0.18, 1.0)]),
                kf(q, e, &[(0.55, 0.0), (1.0, 24.0)]),
                kf(q, e, &[(0.55, 0.92), (1.0, 0.0)]),
                b.r,
            )
        };
        if scale <= 0.0 || o <= 0.0 {
            continue;
        }
        let mid = (left + w / 2.0, top + h / 2.0);
        let place = |x: f32, y: f32| {
            let p = turn((mid.0 + (x - w / 2.0) * scale, mid.1 + (y - h / 2.0) * scale), mid, rot);
            (p.0, p.1 + down)
        };
        let color = [0x7b4a_2dff, 0x5a33_20ff, 0xa871_4fff][i % 3];
        let poly = |pts: Vec<(f32, f32)>| Draw::Poly {
            pts,
            color,
            clip: None,
            o,
        };
        out.push(poly(
            blob(w, h, &b.radii).into_iter().map(|p| place(p.0, p.1)).collect(),
        ));
        // a quarter run down
        let long = 70.0 * EASE_IN.at(((t - 0.4) / 2.0).clamp(0.0, 1.0));
        if drips && !layer.still && long > 0.0 {
            let (x, y) = (w * 0.42, h * 0.7);
            let tip = [
                (x + 6.0, y + long),
                (x + 4.5, y + long + 2.0),
                (x + 1.5, y + long + 2.0),
                (x, y + long),
            ];
            let pts = [(x, y), (x + 6.0, y)].into_iter().chain(tip);
            out.push(poly(pts.map(|p| place(p.0, p.1)).collect()));
        }
    }
}

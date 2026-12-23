//! Drawing the timeline: the ruler, lanes, regions, waveforms and notes.
use super::dragging::ghost_row;
use super::groups::paint_groups;
use super::model::{CYCLE_H, Clip, Geo, LANE_H, MARK_H, NAME_H, PUNCH_H, RULER_H, Row, Song, peak_span, ticks};
use super::others::Other;
use super::xfer::Ghost;
use super::{CYCLE, HEAD, INK, alpha, color_of, u, un};
use crate::mixer::look::{light, mix};
use crate::palette::pal;
use gpui::{Bounds, Pixels, Rgba, Window, fill, point, px, rgb, size};
use serde_json::Value;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

/// What the canvas paints, taken by value (it runs after render).
pub(super) struct Paint {
    pub(super) song: Rc<Song>,
    /// The notes over a range: from, to, and their lane's row (none: every track).
    pub(super) bands: Vec<(f64, f64, Option<usize>)>,
    pub(super) geo: Geo,
    pub(super) rows: Vec<Row>,
    /// Each row's y (a lifted track's regions travel with its header).
    pub(super) tops: Vec<f32>,
    /// The track lifted for reordering, if any.
    pub(super) lifted: Option<usize>,
    pub(super) y0: f32,
    pub(super) sel: BTreeSet<String>,
    pub(super) folders: BTreeSet<String>,
    pub(super) cycle: Option<(f64, f64)>,
    pub(super) cycle_on: bool,
    /// The punch range while Punch is on.
    pub(super) punch: Option<(f64, f64)>,
    /// A marquee being drawn: samples across, content y down.
    pub(super) marquee: Option<(f64, f64, f32, f32)>,
    pub(super) head: f64,
    pub(super) swipe: Option<(usize, usize, usize, f64, f64)>,
    pub(super) peaks: HashMap<String, Arc<[i8]>>,
    pub(super) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) loading: BTreeMap<String, Option<f32>>,
    pub(super) ghosts: Vec<Ghost>,
    /// What friends are dragging (#697), drawn under the regions.
    pub(super) others: Vec<Other>,
    /// 0..1 round the ring and the shimmer.
    pub(super) phase: f32,
    /// New regions on their way in, and waveforms fading in (0..1 by region key).
    pub(super) rise: HashMap<String, f32>,
    pub(super) drawn: HashMap<String, f32>,
    /// Take folders just opened, fading in.
    pub(super) opening: HashMap<String, f32>,
}

/// A rectangle in the canvas: from its origin, in pixels.
#[derive(Clone, Copy)]
pub(super) struct Area(gpui::Point<Pixels>);

impl Area {
    fn r(self, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(self.0.x + u(x), self.0.y + u(y)), size(u(w), u(h)))
    }
}

#[allow(clippy::too_many_lines)] // the whole tracks area, back to front
pub(super) fn paint(b: Bounds<Pixels>, p: &Paint, window: &mut Window) {
    p.bounds.set(b);
    let a = Area(b.origin);
    let (w, h) = (un(b.size.width), un(b.size.height));
    let g = p.geo;
    // (corner radius, border width) in design pixels: set around a region's own quads, else square fills
    let st = Cell::new((0f32, 0f32));
    // nothing of the lanes paints above this (the ruler's foot while they're drawn)
    let floor = Cell::new(Pixels::MIN);
    // (opacity, design px lower): what is on its way in
    let fade = Cell::new((1f32, 0f32));
    let mut q = |mut r: Bounds<Pixels>, mut c: Rgba| {
        let (alpha, dy) = fade.get();
        c.a *= alpha;
        r.origin.y += u(dy);
        let cut = floor.get() - r.origin.y;
        if cut > Pixels::ZERO {
            if cut >= r.size.height {
                return;
            }
            r.origin.y = floor.get();
            r.size.height -= cut;
        }
        let (rad, bw) = st.get();
        let pq = if bw > 0. {
            fill(r, gpui::transparent_black()).border_widths(u(bw)).border_color(c)
        } else {
            fill(r, c)
        };
        window.paint_quad(pq.corner_radii(u(rad)));
    };
    q(a.r(0., 0., w, h), rgb(if light() { pal().bg } else { pal().deep }));
    q(a.r(0., 0., w, CYCLE_H + PUNCH_H), rgb(pal().panel));
    q(
        a.r(0., CYCLE_H + PUNCH_H, w, RULER_H - CYCLE_H - PUNCH_H),
        rgb(pal().panel),
    );
    q(a.r(0., RULER_H - 1., w, 1.), rgb(pal().row));
    // the grid: bars across the tracks, beats in the ruler
    for (s, label, on_bar) in ticks(&p.song, &g) {
        let x = g.x(s) as f32;
        if on_bar {
            // every 4th bar a step stronger
            let k = if label.is_some_and(|n| (n - 1) % 4 == 0) {
                1.0
            } else {
                0.55
            };
            q(a.r(x, RULER_H, 1., h - RULER_H), alpha(pal().row, k));
            q(
                a.r(x, CYCLE_H + PUNCH_H, 1., RULER_H - MARK_H - CYCLE_H - PUNCH_H),
                rgb(pal().muted),
            );
        } else {
            q(a.r(x, RULER_H - MARK_H - 6., 1., 6.), rgb(pal().row));
        }
    }
    // a note over a range with no lane: shaded across the tracks (a lane's own is drawn over its regions, below)
    for &(n0, n1, _) in p.bands.iter().filter(|b| b.2.is_none()) {
        let (xa, xb) = (g.x(n0) as f32, g.x(n1) as f32);
        q(a.r(xa, RULER_H, xb - xa, h - RULER_H), alpha(pal().link, 0.08));
    }
    if let Some((p0, p1)) = p.punch {
        // Punch's own brace under the cycle's, and its span tinted red across the tracks (Logic's)
        let (xa, xb) = (g.x(p0) as f32, g.x(p1) as f32);
        q(a.r(xa, CYCLE_H + 1., xb - xa, PUNCH_H - 2.), rgb(pal().error));
        q(a.r(xa, RULER_H, xb - xa, h - RULER_H), alpha(pal().error, 0.07));
    }
    if let Some((c0, c1)) = p.cycle {
        let (xa, xb) = (g.x(c0) as f32, g.x(c1) as f32);
        q(
            a.r(xa, 2., xb - xa, CYCLE_H - 4.),
            if p.cycle_on { rgb(CYCLE) } else { rgb(pal().muted) },
        );
        if p.cycle_on {
            q(a.r(xa, RULER_H, xb - xa, h - RULER_H), alpha(CYCLE, 0.06));
        }
    }
    floor.set(a.r(0., RULER_H, 0., 0.).origin.y);
    let mut band = |(x, y, w, h): (f32, f32, f32, f32), c| q(a.r(x, y, w, h), c);
    paint_groups(&p.song, &p.rows, &g, |y| RULER_H + y - p.y0, &mut band);
    for o in &p.others {
        let (Some(r), Some(y)) = (p.rows.get(o.row), p.tops.get(o.row)) else {
            continue;
        };
        let top = RULER_H + y - p.y0;
        let (l, rr) = (g.x(o.start).max(0.0) as f32, g.x(o.end).min(g.width) as f32);
        // none for a folded group's track: it has no row
        if rr > l && r.h > 0. && top + r.h > RULER_H && top < h {
            let top = top.max(RULER_H);
            let height = RULER_H + y - p.y0 + r.base - 2. - top;
            st.set((REGION_R.min((rr - l) / 2.), 0.));
            q(a.r(l, top + 1., rr - l, height), alpha(o.color, 0.1));
            st.set((REGION_R.min((rr - l) / 2.), 1.5));
            q(a.r(l, top + 1., rr - l, height), alpha(o.color, 0.6));
            st.set((0., 0.));
        }
    }
    // the lifted track is painted last, over the rows it passes
    let order = (0..p.song.tracks.len())
        .filter(|k| Some(*k) != p.lifted)
        .chain(p.lifted);
    for ti in order {
        let (t, r, y) = (&p.song.tracks[ti], &p.rows[ti], &p.tops[ti]);
        let top = RULER_H + y - p.y0;
        if r.h <= 0. || top + r.h < RULER_H || top > h {
            continue;
        }
        q(a.r(0., top + r.h - 1., w, 1.), rgb(pal().row));
        let hue = color_of(t);
        let tab = if t.mute { mix(hue, 0x0080_8080, 0.5) } else { hue };
        for (ci, c) in t.clips.iter().enumerate() {
            let (x0, x1) = (g.x(c.start), g.x(c.end()));
            if x1 < 0.0 || x0 > g.width {
                continue;
            }
            let span = (x0.max(0.0) as f32, x1.min(g.width) as f32);
            let (l, rr) = span;
            let bh = r.base - 3.;
            // rounded like Logic's: the gradient's end colour as the base, the gradient between the corners, a rounded tab
            let rad = REGION_R.min((rr - l) / 2.);
            let rising = p.rise.get(&c.key).copied().unwrap_or(1.);
            fade.set((rising, 8. * (1. - rising)));
            st.set((rad, 0.));
            q(a.r(l, top + 1., rr - l, bh), rgb(region_base(hue, t.mute)));
            q(a.r(l, top + 1., rr - l, NAME_H), rgb(tab));
            st.set((0., 0.));
            region_fill(
                &mut q,
                a.r(l, top + 1. + NAME_H / 2., rr - l, bh - NAME_H / 2. - rad),
                hue,
                t.mute,
            );
            q(a.r(l, top + 1. + NAME_H / 2., rr - l, NAME_H / 2.), rgb(tab));
            st.set((rad, 1.));
            q(a.r(l, top + 1., rr - l, bh), alpha(hue, 0.85));
            st.set((0., 0.));
            let body = (top + 1. + NAME_H, bh - NAME_H);
            let drawn = p.drawn.get(&c.key).copied().unwrap_or(1.);
            fade.set((rising * drawn, 8. * (1. - rising)));
            wave(&mut q, a, p, c, None, span, body);
            fade.set((rising, 8. * (1. - rising)));
            fades(&mut q, a, &g, c, span, body);
            if p.sel.contains(&c.key) {
                st.set((rad, 2.));
                q(a.r(l, top + 1., rr - l, bh), rgb(pal().text)); // white on dark, ink on light
                st.set((0., 0.));
            }
            fade.set((1., 0.));
            if let Some(done) = p.loading.get(&c.key) {
                // still downloading: a pale band sweeps across under the name strip, a bar along the bottom
                let (bw, y) = ((rr - l) * 0.3, top + 1. + NAME_H);
                let x = l - bw + (rr - l + bw) * p.phase;
                let (xa, xb) = (x.max(l), (x + bw).min(rr));
                if xb > xa {
                    q(a.r(xa, y, xb - xa, bh - NAME_H), alpha(0x00ff_ffff, 0.16));
                }
                if let Some(d) = done {
                    q(a.r(l, top + bh - 3., (rr - l) * d, 3.), alpha(0x00ff_ffff, 0.7));
                }
            }
            if !p.folders.contains(&c.key) || c.lanes.len() < 2 {
                continue;
            }
            fade.set((p.opening.get(&c.key).copied().unwrap_or(1.), 0.));
            for (row, k) in (0..c.lanes.len()).rev().enumerate() {
                let ly = top + r.base + row as f32 * LANE_H;
                q(a.r(l, ly, rr - l, LANE_H - 1.), rgb(pal().panel));
                // the comp lit on each lane: where this pass plays
                for x in (l as i32)..(rr as i32) {
                    if c.lane_at(g.at(f64::from(x)) - c.start) == Some(k) {
                        q(a.r(x as f32, ly, 1., LANE_H - 1.), alpha(hue, 0.35));
                    }
                }
                wave(&mut q, a, p, c, Some(k), span, (ly + 12., LANE_H - 14.));
                if let Some((st, sc, sk, s0, s1)) = p.swipe
                    && (st, sc, sk) == (ti, ci, k)
                {
                    let (xa, xb) = (g.x(s0.min(s1)) as f32, g.x(s0.max(s1)) as f32);
                    q(a.r(xa, ly, xb - xa, LANE_H - 1.), alpha(pal().accent, 0.35));
                }
            }
            fade.set((1., 0.));
        }
        for &(n0, n1, _) in p.bands.iter().filter(|b| b.2 == Some(ti)) {
            let (xa, xb) = (g.x(n0) as f32, g.x(n1) as f32);
            let y0 = top.max(RULER_H);
            q(
                a.r(xa, y0, xb - xa, (top + r.base - y0).max(0.0)),
                alpha(pal().link, 0.22),
            );
        }
    }
    // your takes on their way up: a ghost where each lands, with a ring turning (a pulse) at its corner
    for &Ghost {
        ti,
        start: s0,
        len,
        wait,
        p: done,
        ..
    } in &p.ghosts
    {
        let (y, bh) = ghost_row(&p.rows, ti);
        let hue = ti.map_or(pal().accent, |i| color_of(&p.song.tracks[i]));
        let (x0, x1) = (g.x(s0), g.x(s0 + len).max(g.x(s0) + 24.));
        if x1 < 0.0 || x0 > g.width {
            continue;
        }
        let (l, rr) = (x0.max(0.0) as f32, x1.min(g.width) as f32);
        let top = RULER_H + y - p.y0;
        st.set((REGION_R, 1.));
        q(a.r(l, top + 1., rr - l, bh - 3.), alpha(hue, 0.8));
        st.set((0., 0.));
        q(
            a.r(l, top + 1., rr - l, bh - 3.),
            alpha(hue, if wait { 0.08 } else { 0.18 }),
        );
        if let Some(d) = done {
            q(a.r(l, top + bh - 5., (rr - l) * d, 3.), alpha(hue, 0.9));
        }
        if !wait {
            st.set((6., 2.));
            q(
                a.r((rr - 17.).max(l), top + 4., 12., 12.),
                alpha(hue, 0.35 + 0.65 * (p.phase * std::f32::consts::TAU).sin().abs()),
            );
            st.set((0., 0.));
        }
    }
    if let Some((m0, m1, y0, y1)) = p.marquee {
        let (xa, xb) = (g.x(m0.min(m1)) as f32, g.x(m0.max(m1)) as f32);
        let (ya, yb) = ((RULER_H + y0.min(y1) - p.y0).max(RULER_H), RULER_H + y0.max(y1) - p.y0);
        let r = a.r(xa, ya, (xb - xa).max(1.), (yb - ya).max(1.));
        q(r, alpha(pal().accent, 0.12));
        outline(&mut q, r, alpha(pal().accent, 0.8), 1.);
    }
    floor.set(Pixels::MIN);
    let x = (g.x(p.head) as f32).round();
    if (0.0..=w).contains(&x) {
        // a soft glow, the 1 px line, and its head sitting on the ruler (12×9, pointing down)
        q(a.r(x - 3., 0., 7., h), alpha(HEAD, 0.1));
        q(a.r(x, 0., 1., h), rgb(HEAD));
        for i in 0..9 {
            let hw = 12. - i as f32 * 1.25;
            q(
                a.r(x + 0.5 - hw / 2., RULER_H - MARK_H - 9. + i as f32, hw, 1.),
                rgb(HEAD),
            );
        }
    }
}

/// The corner radius of a region (design pixels).
pub(super) const REGION_R: f32 = 5.;

/// The gradient's bottom colour: what a region's rounded base is filled with.
pub(super) fn region_base(hue: u32, muted: bool) -> u32 {
    let hue = if muted { mix(hue, 0x0080_8080, 0.6) } else { hue };
    if light() {
        mix(hue, 0x00ff_ffff, 0.7)
    } else {
        mix(hue, 0x0000_0000, 0.58)
    }
}

/// A region's body: a vertical gradient of its track colour (toward black in the dark themes, white in the light
/// ones), drawn as 2 px bands; a muted track's at 40% of its colour.
pub(super) fn region_fill(q: &mut impl FnMut(Bounds<Pixels>, Rgba), r: Bounds<Pixels>, hue: u32, muted: bool) {
    let hue = if muted { mix(hue, 0x0080_8080, 0.6) } else { hue };
    let (to, k0, k1) = if light() {
        (0x00ff_ffff, 0.55, 0.7)
    } else {
        (0x0000_0000, 0.3, 0.58)
    };
    let (top, h) = (f32::from(r.origin.y), f32::from(r.size.height));
    let bands = (h / 2.).ceil().max(1.) as i32;
    for i in 0..bands {
        let y = i as f32 * 2.;
        let c = mix(hue, to, k0 + (k1 - k0) * (y / h.max(1.)));
        let band = Bounds::new(point(r.origin.x, px(top + y)), size(r.size.width, px((h - y).min(2.))));
        q(band, rgb(c));
    }
}

/// A rectangle's edges, `t` pixels thick.
pub(super) fn outline(q: &mut impl FnMut(Bounds<Pixels>, Rgba), r: Bounds<Pixels>, c: Rgba, t: f32) {
    let (o, s, t) = (r.origin, r.size, px(t));
    q(Bounds::new(o, size(s.width, t)), c);
    q(Bounds::new(point(o.x, o.y + s.height - t), size(s.width, t)), c);
    q(Bounds::new(o, size(t, s.height)), c);
    q(Bounds::new(point(o.x + s.width - t, o.y), size(t, s.height)), c);
}

/// Region `c`'s waveform (or its lane `k`'s) in pixel columns `[l, r)`, scaled by the region's gain.
pub(super) fn wave(
    q: &mut impl FnMut(Bounds<Pixels>, Rgba),
    a: Area,
    p: &Paint,
    c: &Clip,
    lane: Option<usize>,
    (l, r): (f32, f32),
    (y, hh): (f32, f32),
) {
    let g = p.geo;
    if c.midi && lane.is_none() {
        let notes = c
            .raw
            .get("notes")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let heard = heard_notes(notes, c.length, p.song.bpm);
        let (low, high) = key_span(&heard);
        let row = hh / f32::from(high - low + 1);
        let old = c.raw.get("stale").and_then(Value::as_bool) == Some(true);
        let none = c.raw.get("blob").is_none_or(Value::is_null);
        // an empty region has nothing to bounce
        if (old || none) && !(none && heard.is_empty()) {
            // not bounced yet, or out of date: striped (today's)
            let mut x = l;
            while x < r {
                q(a.r(x, y, 4.0_f32.min(r - x), hh), alpha(0x00ff_ffff, 0.12));
                x += 10.;
            }
        }
        for n in &heard {
            let (x0, x1) = (g.x(c.start + n.on) as f32, g.x(c.start + n.on + n.len) as f32);
            let (x0, x1) = (x0.max(l), (x1 - 0.5).min(r));
            if x1 < l || x0 > r {
                continue;
            }
            let ny = y + f32::from(high - n.key) * row;
            q(
                a.r(x0, ny, (x1 - x0).max(1.), (row - 0.5).max(1.)),
                alpha(INK, 0.45 + 0.55 * n.vel),
            );
        }
        return;
    }
    let mid = y + hh / 2.;
    let gain = c.gain as f32;
    for x in (l as i32)..(r as i32) {
        let (u0, u1) = (g.at(f64::from(x)) - c.start, g.at(f64::from(x + 1)) - c.start);
        let (blob, off) = match lane.and_then(|k| c.lanes.get(k)) {
            // a lane plays its own file: file sample = timeline − lane start + lane in
            Some(ln) => (&ln.blob, ln.at - ln.start + c.start),
            None => match c.segs.iter().find(|s| u0 >= s.from && u0 < s.to) {
                Some(s) => (&s.blob, s.off),
                None => continue,
            },
        };
        let Some((lo, hi)) = p.peaks.get(blob).and_then(|pk| peak_span(pk, u0 + off, u1 + off)) else {
            continue;
        };
        let top = (f32::from(hi) / 127. * gain).clamp(-1., 1.);
        let bot = (f32::from(lo) / 127. * gain).clamp(-1., 1.);
        let (y0, y1) = (mid - top * hh / 2., mid - bot * hh / 2.);
        if y1 - y0 < 1. {
            // silence (or peaks not in yet): a faint centre line, not a hard dark band (light themes)
            q(a.r(x as f32, mid - 0.5, 1., 1.), alpha(INK, 0.2));
            continue;
        }
        // two passes: a light highlight half a pixel up, then the dark stroke
        q(a.r(x as f32, y0 - 0.5, 1., (y1 - y0).max(1.)), alpha(0x00ff_ffff, 0.4));
        q(a.r(x as f32, y0, 1., (y1 - y0).max(1.)), alpha(INK, 0.75));
    }
}

/// A note a MIDI region plays: when (samples from the region's start), how long, its key and how hard (0 to 1).
pub(super) struct Heard {
    pub(super) on: f64,
    pub(super) len: f64,
    pub(super) key: u8,
    pub(super) vel: f32,
}

/// Today's `notesHeard`: the notes (flat [tick, ticks, key, velocity], 480 a beat) that start inside the region's
/// `length` samples, each cut at its end.
pub(super) fn heard_notes(notes: &[Value], length: f64, bpm: f64) -> Vec<Heard> {
    let samples = |ticks: f64| ticks * 6000.0 / bpm; // 48 kHz
    notes
        .as_chunks::<4>()
        .0
        .iter()
        .filter_map(|n| {
            let v = |i: usize| n[i].as_f64();
            let on = samples(v(0)?);
            (on >= 0.0 && on < length).then_some(Heard {
                on,
                len: samples(v(1)?).min(length - on),
                key: v(2)?.clamp(0.0, 127.0) as u8,
                vel: (v(3)? / 127.0).clamp(0.0, 1.0) as f32,
            })
        })
        .collect()
}

/// The keys the drawing spans, lowest and highest: at least an octave.
pub(super) fn key_span(notes: &[Heard]) -> (u8, u8) {
    let low = notes.iter().map(|n| n.key).min().unwrap_or(60);
    let mut high = notes.iter().map(|n| n.key).max().unwrap_or(60);
    if high - low < 12 {
        high = (high + (12 - (high - low)).div_ceil(2)).min(127);
    }
    (high.saturating_sub(12).min(low), high)
}

/// The fades: a shade over the region where its level is below full (linear ramps, as the engine plays them).
pub(super) fn fades(
    q: &mut impl FnMut(Bounds<Pixels>, Rgba),
    a: Area,
    g: &Geo,
    c: &Clip,
    (l, r): (f32, f32),
    (y, hh): (f32, f32),
) {
    if c.fade_in <= 0.0 && c.fade_out <= 0.0 {
        return;
    }
    for x in (l as i32)..(r as i32) {
        let u = g.at(f64::from(x) + 0.5) - c.start;
        let k_in = if c.fade_in > 0.0 { (u / c.fade_in).min(1.0) } else { 1.0 };
        let k_out = if c.fade_out > 0.0 {
            ((c.length - u) / c.fade_out).min(1.0)
        } else {
            1.0
        };
        let k = k_in.min(k_out).clamp(0.0, 1.0) as f32;
        if k < 1.0 {
            q(a.r(x as f32, y, 1., hh * (1. - k)), alpha(INK, 0.55));
        }
    }
}

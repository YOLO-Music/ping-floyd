//! Puts a frame's [`Draw`]s on the window: pictures, gradients, paths and the banners' text. One canvas with no hit
//! box and nothing in the accessibility tree.
#![allow(clippy::many_single_char_names)] // x, y, w, h
use gpui::{
    AnyElement, App, Background, Bounds, BoxShadow, ContentMask, Corners, FontWeight, IntoElement as _, LineCap,
    LineJoin, ParentElement as _, PathBuilder, PathStyle, Pixels, Rgba, ShapedLine, StrokeOptions, Styled as _,
    TextRun, Window, canvas, div, fill, linear_color_stop, linear_gradient, point, px, rgba, size,
};

use super::art::Picture;
use super::scene::Draw;

const RAINBOW: [u32; 6] = [0xe4_0303, 0xff_8c00, 0xff_ed00, 0x00_8026, 0x00_4dff, 0x75_0787];
const PASTEL: [u32; 5] = [0xa7_d8ff, 0xff_b3c7, 0xff_e08a, 0xc3_f0ca, 0xd7_c4ff];

/// One thing to paint, its picture (and a banner's rattle) made.
pub(super) struct Cmd {
    pub draw: Draw,
    pub picture: Option<Picture>,
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// `0xRRGGBBAA` with `o` over its alpha.
fn ink(c: u32, o: f32) -> Rgba {
    let mut c = rgba(c);
    c.a *= o.clamp(0.0, 1.0);
    c
}

fn image(p: &Picture, x: f32, y: f32, w: f32, h: f32, window: &mut Window) {
    let (w, h) = (w * p.kx, h * p.ky);
    let b = rect(x - w / 2.0, y - h / 2.0, w, h);
    if let Err(e) = window.paint_image(b, b, Corners::default(), p.image.clone(), 0, false) {
        tracing::debug!("an effect's picture: {e}");
    }
}

/// How faded a draw's whole layer is: pictures and banners fade as a layer (GPUI only takes a picture's opacity from
/// its element), the rest carry it in their colours. In 32 steps, so neighbours share a layer.
fn faded(d: &Draw) -> f32 {
    match d {
        Draw::Art { o, .. } | Draw::Banner { o, .. } => (o.clamp(0.0, 1.0) * 32.0).round() / 32.0,
        _ => 1.0,
    }
}

/// The frame's element: one canvas for each run of draws as faded as each other, with no hit box and nothing in the
/// accessibility tree.
pub(super) fn element(cmds: Vec<Cmd>, zoom: f32) -> AnyElement {
    let mut layers: Vec<(f32, Vec<Cmd>)> = Vec::new();
    for c in cmds {
        let o = faded(&c.draw);
        match layers.last_mut() {
            Some((last, run)) if (*last - o).abs() < f32::EPSILON => run.push(c),
            _ => layers.push((o, vec![c])),
        }
    }
    let layers = layers.into_iter().map(move |(o, run)| {
        let c = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                let origin = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                paint(&run, origin, zoom, window, cx);
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        if o < 1.0 {
            div().absolute().inset_0().opacity(o).child(c).into_any_element()
        } else {
            c.into_any_element()
        }
    });
    div().absolute().inset_0().children(layers).into_any_element()
}

fn path(pts: &[(f32, f32)], mut b: PathBuilder, closed: bool, color: Rgba, window: &mut Window) {
    let pts: Vec<_> = pts.iter().map(|(x, y)| point(px(*x), px(*y))).collect();
    b.add_polygon(&pts, closed);
    if let Ok(p) = b.build() {
        window.paint_path(p, color);
    }
}

fn paint(cmds: &[Cmd], origin: (f32, f32), zoom: f32, window: &mut Window, cx: &mut App) {
    let (ox, oy) = origin;
    let moved = |pts: &[(f32, f32)]| pts.iter().map(|(x, y)| (x + ox, y + oy)).collect::<Vec<_>>();
    for c in cmds {
        match &c.draw {
            Draw::Art { x, y, w, h, .. } => {
                if let Some(p) = &c.picture {
                    image(p, ox + x, oy + y, *w, *h, window);
                }
            }
            Draw::Rect {
                x,
                y,
                w,
                h,
                radius,
                from,
                to,
                angle,
                o,
            } => {
                let bg: Background = match to {
                    Some((to, place)) => linear_gradient(
                        *angle,
                        linear_color_stop(ink(*from, *o), 0.0),
                        linear_color_stop(ink(*to, *o), *place),
                    ),
                    None => ink(*from, *o).into(),
                };
                let q = fill(rect(ox + x, oy + y, *w, *h), bg).corner_radii(Corners::all(px(*radius)));
                window.paint_quad(q);
            }
            Draw::Poly { pts, color, clip, o } => {
                let color = ink(*color, *o);
                let pts = moved(pts);
                match clip {
                    Some((x, y, w, h)) => {
                        let mask = ContentMask {
                            bounds: rect(ox + x, oy + y, *w, *h),
                        };
                        window.with_content_mask(Some(mask), |window| {
                            path(&pts, PathBuilder::fill(), true, color, window);
                        });
                    }
                    None => path(&pts, PathBuilder::fill(), true, color, window),
                }
            }
            Draw::Line {
                pts,
                width,
                color,
                dash,
                closed,
                o,
            } => {
                // a striped straw's dashes end square, everything else rounds off
                let cap = if dash.is_some() { LineCap::Butt } else { LineCap::Round };
                let mut b = PathBuilder::stroke(px(*width)).with_style(PathStyle::Stroke(StrokeOptions {
                    line_width: *width,
                    line_cap: cap,
                    line_join: LineJoin::Round,
                    ..StrokeOptions::default()
                }));
                if let Some((on, off)) = dash {
                    b = b.dash_array(&[px(*on), px(*off)]);
                }
                path(&moved(pts), b, *closed, ink(*color, *o), window);
            }
            Draw::Banner {
                text,
                y,
                scale,
                baby,
                rattle,
                ..
            } => banner(
                &Banner {
                    text,
                    mid: ox + f32::from(window.viewport_size().width) / 2.0,
                    top: oy + y,
                    scale: *scale,
                    baby: *baby,
                    zoom,
                    rattle: rattle.and(c.picture.as_ref()),
                },
                window,
                cx,
            ),
        }
    }
}

struct Banner<'a> {
    text: &'a str,
    mid: f32,
    top: f32,
    scale: f32,
    baby: bool,
    zoom: f32,
    rattle: Option<&'a Picture>,
}

fn shape(text: &str, font_px: f32, window: &mut Window) -> ShapedLine {
    let mut font = gpui::font(".SystemUIFont");
    // CSS's 800: Segoe UI has no 800 and Chrome takes its Black; on a Mac, GPUI picks the heavier cut for Bold
    font.weight = if cfg!(windows) {
        FontWeight::BLACK
    } else {
        FontWeight::BOLD
    };
    let run = TextRun {
        len: text.len(),
        font,
        color: rgba(0xffff_ffff).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_owned().into(), px(font_px), &[run], None)
}

/// Words wrapped to `most` px, as CSS does: as many on each line as fit.
fn wrap(text: &str, font_px: f32, most: f32, window: &mut Window) -> Vec<ShapedLine> {
    let mut lines = Vec::new();
    let mut held = String::new();
    for word in text.split_whitespace() {
        let next = if held.is_empty() {
            word.to_owned()
        } else {
            format!("{held} {word}")
        };
        if !held.is_empty() && f32::from(shape(&next, font_px, window).width) > most {
            lines.push(shape(&held, font_px, window));
            word.clone_into(&mut held);
        } else {
            held = next;
        }
    }
    lines.push(shape(&held, font_px, window));
    lines
}

/// The dark pill with a many-coloured border (`.beth-banner`, `.baby-banner`), its words centred.
fn banner(b: &Banner<'_>, window: &mut Window, cx: &mut App) {
    // the page's width, and its sizes drawn `zoom` times as large
    let view = f32::from(window.viewport_size().width) / b.zoom;
    let full = if b.baby {
        (view * 0.045).clamp(20.0, 40.0)
    } else {
        (view * 0.06).clamp(22.0, 44.0)
    };
    // whole even sizes only: each new size is a new set of glyphs kept
    let font_px = ((full * b.zoom * b.scale) / 2.0).round().max(1.0) * 2.0;
    let k = font_px / full;
    let (pad_x, pad_y, edge) = (24.0 * k, 12.0 * k, 4.0 * k);
    let line_h = font_px * 1.4;
    let rattles = if b.rattle.is_some() { 2.0 * font_px } else { 0.0 };
    let lines = if b.baby {
        let most = view * 0.9 * font_px / full - 2.0 * (pad_x + edge) - rattles;
        wrap(b.text, font_px, most, window)
    } else {
        vec![shape(b.text, font_px, window)]
    };
    let text_w = lines.iter().map(|l| f32::from(l.width)).fold(0.0, f32::max);
    // the words' own space beside each rattle
    let gap = if b.rattle.is_some() { font_px * 0.25 } else { 0.0 };
    let w = text_w + rattles + 2.0 * gap + 2.0 * (pad_x + edge);
    #[allow(clippy::cast_precision_loss)] // a line or two
    let h = line_h * lines.len() as f32 + 2.0 * (pad_y + edge);
    // it grows about its middle, where it would sit full size
    let full_h = h * b.zoom / k;
    let (x, y) = (b.mid - w / 2.0, b.top + (full_h - h) / 2.0);
    let radius = Corners::all(px(16.0 * k));
    window.paint_drop_shadows(
        rect(x, y, w, h),
        radius,
        &[BoxShadow {
            color: rgba(0x0000_00aa).into(),
            offset: point(px(0.0), px(8.0 * k)),
            blur_radius: px(32.0 * k),
            spread_radius: px(0.0),
            inset: false,
        }],
    );
    let colors: &[u32] = if b.baby { &PASTEL } else { &RAINBOW };
    // the border and the dark inside never overlap: GPUI fades each on its own, so a border under the inside would
    // tint it while the banner fades
    let inner = rect(x + edge, y + edge, w - 2.0 * edge, h - 2.0 * edge);
    window.paint_quad(fill(inner, rgba(0x1e1f_22ff)).corner_radii(Corners::all(px(12.0 * k))));
    let r = (16.0 * k).min(w / 2.0);
    // the gradient runs across, so each end is one colour
    for (from, color) in [(x, colors[0]), (x + w - r, colors[colors.len() - 1])] {
        let mask = ContentMask {
            bounds: rect(from, y, r, h),
        };
        window.with_content_mask(Some(mask), |window| {
            let ring = fill(rect(x, y, w, h), rgba(0))
                .corner_radii(radius)
                .border_widths(px(edge))
                .border_color(rgba((color << 8) | 0xff));
            window.paint_quad(ring);
        });
    }
    #[allow(clippy::cast_precision_loss)] // 4 or 5 parts
    let parts = (colors.len() - 1) as f32;
    for (i, pair) in colors.windows(2).enumerate() {
        #[allow(clippy::cast_precision_loss)] // 0..5
        let (a, z) = (i as f32 / parts, (i as f32 + 1.0) / parts);
        let (from, to) = ((x + w * a).max(x + r), (x + w * z).min(x + w - r));
        let stop = |c: u32, at: f32| linear_color_stop(rgba((c << 8) | 0xff), at);
        let mask = ContentMask {
            bounds: rect(from, y, to - from, h),
        };
        window.with_content_mask(Some(mask), |window| {
            let bg = linear_gradient(90.0, stop(pair[0], a), stop(pair[1], z));
            for top in [y, y + h - edge] {
                let mask = ContentMask {
                    bounds: rect(x, top, w, edge),
                };
                window.with_content_mask(Some(mask), |window| window.paint_quad(fill(rect(x, y, w, h), bg)));
            }
        });
    }
    let mut line_y = y + edge + pad_y;
    for line in &lines {
        let at = point(px(b.mid - f32::from(line.width) / 2.0), px(line_y));
        if let Err(e) = line.paint(at, px(line_h), gpui::TextAlign::Left, None, window, cx) {
            tracing::debug!("an effect's banner: {e}");
        }
        line_y += line_h;
    }
    if let Some(p) = b.rattle {
        let y = y + h / 2.0;
        for x in [x + edge + pad_x + font_px / 2.0, x + w - edge - pad_x - font_px / 2.0] {
            image(p, x, y, font_px, font_px, window);
        }
    }
}

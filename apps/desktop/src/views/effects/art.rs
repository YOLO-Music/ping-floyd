//! The effects' pictures: emoji as bitmaps (so they can spin, scale and mirror, which GPUI's text can't), the stamp,
//! and the gradients and blurs CSS has and GPUI doesn't. Made on first use, turned in steps of 3°, and all dropped
//! when nothing plays. Bitmaps here are premultiplied RGBA.
#![allow(clippy::many_single_char_names, clippy::similar_names)] // pixels: x, y, w, h, u, v
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)] // pixel maths
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, ImageFrame, RenderImage, SvgSize, Window};
use image::RgbaImage;
use image::imageops::{FilterType, flip_horizontal, resize, thumbnail};

use super::scene::{self, Art, WIDE};

/// The most pictures kept while something plays; past it they're all made again.
const KEEP: usize = 1500;
/// A turn's step, degrees.
const STEP: f32 = 3.0;

#[derive(PartialEq, Eq, Hash)]
struct Key {
    art: Art,
    px: u32,
    turn: i16,
    mirror: bool,
}

/// A ready picture: draw it `kx` by `ky` times the size asked for (turning and padding grow its box).
#[derive(Clone)]
pub(super) struct Picture {
    pub image: Arc<RenderImage>,
    pub kx: f32,
    pub ky: f32,
}

/// An upright bitmap, and the pixels in it that stand for the size asked for.
#[derive(Clone)]
struct Base {
    bmp: Rc<RgbaImage>,
    unit: (f32, f32),
}

#[derive(Default)]
pub(super) struct Gallery {
    base: HashMap<(Art, u32), Option<Base>>,
    turned: HashMap<Key, Picture>,
}

/// The raster sizes an emoji is kept at.
fn bucket(px: f32) -> u32 {
    [48, 64, 96, 128, 160, 200, 240, 320]
        .into_iter()
        .find(|b| *b as f32 >= px)
        .unwrap_or(320)
}

impl Gallery {
    pub fn clear(&mut self, window: &mut Window) {
        self.base.clear();
        for (_, p) in self.turned.drain() {
            let _ = window.drop_image(p.image);
        }
    }

    /// The picture of `art`, `size` logical pixels wide, turned `rot` degrees clockwise.
    pub fn picture(
        &mut self,
        art: &Art,
        size: f32,
        rot: f32,
        mirror: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Picture> {
        let px = match art {
            Art::Emoji(_) => bucket(size * window.scale_factor()),
            // sized by the window, and soft: at logical pixels, one kept
            Art::Flame => (size / 64.0).ceil() as u32 * 64,
            _ => 0,
        };
        let turn = (rot / STEP).round().rem_euclid(360.0 / STEP) as i16;
        let key = Key {
            art: art.clone(),
            px,
            turn,
            mirror,
        };
        if let Some(p) = self.turned.get(&key) {
            return Some(p.clone());
        }
        if self.turned.len() >= KEEP {
            self.clear(window);
        }
        let base = self
            .base
            .entry((art.clone(), px))
            .or_insert_with(|| base(art, px, window, cx))
            .clone()?;
        let flipped;
        let src = if mirror {
            flipped = flip_horizontal(base.bmp.as_ref());
            &flipped
        } else {
            base.bmp.as_ref()
        };
        // a whole-window wash fills its box exactly; the rest get an empty rim, so their edges stay clean
        let bmp = if matches!(art, Art::Warm(_) | Art::Space(_)) {
            src.clone()
        } else {
            turned(src, f32::from(turn) * STEP)
        };
        let picture = Picture {
            kx: bmp.width() as f32 / base.unit.0,
            ky: bmp.height() as f32 / base.unit.1,
            image: Arc::new(image_of(bmp)?),
        };
        self.turned.insert(key, picture.clone());
        Some(picture)
    }
}

/// A premultiplied bitmap as GPUI takes it: straight-alpha BGRA.
fn image_of(mut bmp: RgbaImage) -> Option<RenderImage> {
    for p in bmp.pixels_mut() {
        let [r, g, b, a] = p.0;
        let un = |c: u8| {
            if a == 0 {
                0
            } else {
                (u32::from(c) * 255 / u32::from(a)).min(255) as u8
            }
        };
        p.0 = [un(b), un(g), un(r), a];
    }
    let (w, h) = bmp.dimensions();
    let frame = ImageFrame::from_bgra(w, h, bmp.into_raw(), Duration::ZERO).ok()?;
    Some(RenderImage::from_frames([frame]))
}

/// `src` turned `deg` clockwise about its middle, in a box that holds it with a pixel to spare.
fn turned(src: &RgbaImage, deg: f32) -> RgbaImage {
    let (w, h) = (src.width() as f32, src.height() as f32);
    let (sin, cos) = deg.to_radians().sin_cos();
    // the sine of a half turn isn't quite 0: don't let that add a pixel
    let nw = (w * cos.abs() + h * sin.abs() - 0.01).ceil() as u32 + 2;
    let nh = (w * sin.abs() + h * cos.abs() - 0.01).ceil() as u32 + 2;
    let get = |x: i64, y: i64| -> [f32; 4] {
        if x < 0 || y < 0 || x >= i64::from(src.width()) || y >= i64::from(src.height()) {
            return [0.0; 4];
        }
        src.get_pixel(x as u32, y as u32).0.map(f32::from)
    };
    RgbaImage::from_fn(nw, nh, |x, y| {
        let (dx, dy) = (x as f32 + 0.5 - nw as f32 / 2.0, y as f32 + 0.5 - nh as f32 / 2.0);
        // back to the source's pixel centres
        let sx = dx * cos + dy * sin + w / 2.0 - 0.5;
        let sy = -dx * sin + dy * cos + h / 2.0 - 0.5;
        let (x0, y0) = (sx.floor(), sy.floor());
        let (fx, fy) = (sx - x0, sy - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let (a, b, c, d) = (get(x0, y0), get(x0 + 1, y0), get(x0, y0 + 1), get(x0 + 1, y0 + 1));
        image::Rgba(std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let low = c[i] + (d[i] - c[i]) * fx;
            (top + (low - top) * fy).round() as u8
        }))
    })
}

/// A `w` by `h` bitmap from straight colours (0..255) and alpha (0..1) per pixel centre.
fn paint(w: u32, h: u32, f: impl Fn(f32, f32) -> ([f32; 3], f32)) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let (c, a) = f(x as f32 + 0.5, y as f32 + 0.5);
        let a = a.clamp(0.0, 1.0);
        image::Rgba([
            (c[0] * a) as u8,
            (c[1] * a) as u8,
            (c[2] * a) as u8,
            (a * 255.0).round() as u8,
        ])
    })
}

/// A CSS gradient's colour at `t`: stops `(place, rgb, alpha)`, mixed premultiplied as CSS does.
fn stops(t: f32, s: &[(f32, [f32; 3], f32)]) -> ([f32; 3], f32) {
    let first = s[0];
    if t <= first.0 {
        return (first.1, first.2);
    }
    for pair in s.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t <= b.0 {
            let k = (t - a.0) / (b.0 - a.0).max(1e-6);
            let alpha = a.2 + (b.2 - a.2) * k;
            let c = std::array::from_fn(|i| (a.1[i] * a.2 * (1.0 - k) + b.1[i] * b.2 * k) / alpha.max(1e-6));
            return (c, alpha);
        }
    }
    let last = s[s.len() - 1];
    (last.1, last.2)
}

/// How much of a soft edge is inside, `d` px from it (positive inside): a Gaussian blur of `sigma`.
fn inside(d: f32, sigma: f32) -> f32 {
    let x = d / (sigma * std::f32::consts::SQRT_2);
    // erf, close enough for a blur
    let t = 1.0 / (1.0 + 0.47047 * x.abs());
    let e = 1.0 - t * (0.34802 + t * (-0.09588 + t * 0.74786)) * (-x * x).exp();
    f32::midpoint(1.0, e.copysign(x))
}

const WHITE: [f32; 3] = [255.0, 255.0, 255.0];

fn rgb(c: u32) -> [f32; 3] {
    [16, 8, 0].map(|s| ((c >> s) & 0xff) as f32)
}

fn base(art: &Art, px: u32, window: &mut Window, cx: &mut App) -> Option<Base> {
    let square = |bmp: RgbaImage| {
        let unit = (bmp.width() as f32, bmp.height() as f32);
        Some(Base {
            bmp: Rc::new(bmp),
            unit,
        })
    };
    match art {
        Art::Emoji(e) => {
            let (bmp, em) = emoji(e, px, window, cx)?.into_iter().next()?;
            Some(Base {
                bmp: Rc::new(bmp),
                unit: (em as f32, em as f32),
            })
        }
        Art::Stamp(text) => stamp(text, window, cx),
        Art::Words(text) => words(text, window, cx),
        Art::Drop(step) => {
            // one size step's bar, 2 px by 24·s, leaning 11°, at twice the size
            let tall = 24.0 * (0.675 + 0.15 * f32::from(*step));
            let (sin, cos) = 11f32.to_radians().sin_cos();
            let (w, h) = (2.0 * cos + tall * sin, tall * cos + 2.0 * sin);
            let bmp = paint((w * 2.0).ceil() as u32, (h * 2.0).ceil() as u32, |x, y| {
                let (dx, dy) = (x / 2.0 - w / 2.0, y / 2.0 - h / 2.0);
                // turning 11° clockwise leans its foot to the left
                let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
                // 2 px across with round ends (half a pixel of soft edge at the raster's twice the size)
                let off = u.hypot((v.abs() - (tall / 2.0 - 1.0)).max(0.0));
                let cover = ((1.0 - off) * 2.0 + 0.5).clamp(0.0, 1.0);
                (rgb(0xa9_d4ff), (v / tall + 0.5).clamp(0.0, 1.0) * cover)
            });
            square(bmp)
        }
        Art::Warm(aspect) => {
            let h = (128.0 * f32::from(*aspect) / 100.0).clamp(16.0, 256.0);
            let diagonal = 128f32.hypot(h);
            square(paint(128, h as u32, |x, y| {
                let t = (128.0 - x).hypot(y) / diagonal;
                stops(
                    t,
                    &[
                        (0.0, rgb(0xff_c446), 0.55),
                        (0.55, rgb(0xff_9632), 0.12),
                        (0.75, rgb(0xff_9632), 0.0),
                    ],
                )
            }))
        }
        Art::Space(aspect) => {
            let h = (128.0 * f32::from(*aspect) / 100.0).clamp(16.0, 256.0);
            // CSS's farthest-corner ellipse at 50 % 40 %
            let (rx, ry) = (64.0 * std::f32::consts::SQRT_2, 0.6 * h * std::f32::consts::SQRT_2);
            square(paint(128, h as u32, |x, y| {
                let t = ((x - 64.0) / rx).hypot((y - 0.4 * h) / ry);
                stops(t, &[(0.0, rgb(0x28_145a), 0.75), (1.0, rgb(0x05_0514), 0.88)])
            }))
        }
        Art::Light(h) => {
            let c = rgb(scene::hsl(f32::from(*h) * 15.0 + 7.5, 1.0, 0.6));
            square(paint(64, 64, |x, y| {
                (c, 0.75 * (1.0 - (x - 32.0).hypot(y - 32.0) / 32.0))
            }))
        }
        Art::Bubble => square(bubble()),
        Art::Steam => square(paint(132, 132, |x, y| {
            // 34 px, blurred by 8, at twice the size
            (WHITE, 0.55 * inside(34.0 - (x - 66.0).hypot(y - 66.0), 16.0))
        })),
        Art::Flake(tenths) => square(dot(0.9 * f32::from(*tenths), scene::FLAKE_GLOW, 0.8)),
        Art::Star(tenths) => square(dot(0.4 * f32::from(*tenths), scene::STAR_GLOW, 1.0)),
        Art::Rays(step) => square(rays(f32::from(*step) * 1.5)),
        Art::Flame => square(flame(px as f32)),
        Art::Paci => square(paci(cx)?),
        Art::GlassShadow(level) => square(glass_shadow(*level)),
    }
}

/// A white dot `d` px wide with its glow (`box-shadow: 0 0 …` at `alpha`) reaching `glow` px, at 4x.
fn dot(d: f32, glow: f32, alpha: f32) -> RgbaImage {
    let side = d + 2.0 * glow;
    let px = (side * 4.0).ceil() as u32;
    let k = px as f32 / side;
    let disc = |a: f32| {
        paint(px, px, |x, y| {
            let out = (x - px as f32 / 2.0).hypot(y - px as f32 / 2.0) - d / 2.0 * k;
            (WHITE, a * (0.5 - out).clamp(0.0, 1.0))
        })
    };
    let mut bmp = image::imageops::blur(&disc(alpha), glow / 3.0 * k);
    over(&mut bmp, &disc(1.0), 0, 0);
    bmp
}

/// The bubble: a sheen up and to the left, a violet rim.
fn bubble() -> RgbaImage {
    let size = 128.0;
    paint(128, 128, |x, y| {
        let r = (x - 64.0).hypot(y - 64.0);
        // CSS's `circle at 32% 30%`: out to the farthest corner
        let t = (x - 0.32 * size).hypot(y - 0.30 * size) / (0.68 * size).hypot(0.70 * size);
        let (c, a) = stops(
            t,
            &[
                (0.0, WHITE, 0.95),
                (0.08, WHITE, 0.95),
                (0.22, WHITE, 0.12),
                (0.6, rgb(0x8c_c8ff), 0.18),
                (1.0, rgb(0xc8_a0ff), 0.6),
            ],
        );
        // the white glow inside its rim, over that
        let glow = 0.6 * (1.0 - inside(64.0 - r, 8.0));
        let out = glow + a * (1.0 - glow);
        let c = std::array::from_fn(|i| (WHITE[i] * glow + c[i] * a * (1.0 - glow)) / out.max(1e-6));
        (c, out * (64.5 - r).clamp(0.0, 1.0))
    })
}

/// The sun's rays turned `spin` degrees: every 18°, 7° lit, faded from a quarter out to the rim.
fn rays(spin: f32) -> RgbaImage {
    let half = 192.0;
    paint(384, 384, |x, y| {
        let (dx, dy) = (x - half, y - half);
        let r = dx.hypot(dy) / half;
        if r > 1.0 {
            return ([0.0; 3], 0.0);
        }
        let mask = ((1.0 - r) / 0.75).min(1.0);
        // degrees clockwise from the top, with a soft edge a pixel wide
        let a = (dx.atan2(-dy).to_degrees() - spin).rem_euclid(18.0);
        let edge = if a < 7.0 {
            a.min(7.0 - a)
        } else {
            -(a - 7.0).min(18.0 - a)
        };
        let lit = (edge * r * half * 0.01745 + 0.5).clamp(0.0, 1.0);
        (rgb(0xff_d65a), 0.5 * lit * mask)
    })
}

/// The rocket's flame: a 16 px bar `side·√2` long, blurred, from near the picture's top right, down and to the left.
fn flame(side: f32) -> RgbaImage {
    let (side, anchor) = (side.max(64.0), scene::flame_box(0.0).1);
    let long = (side - 40.0) * std::f32::consts::SQRT_2;
    let top = (side - anchor.0, anchor.1);
    let k = std::f32::consts::FRAC_1_SQRT_2;
    paint(side as u32, side as u32, |x, y| {
        let (dx, dy) = (x - top.0, y - top.1);
        let (along, across) = (-dx * k + dy * k, dx * k + dy * k);
        let (c, a) = stops(
            along / long,
            &[(0.0, rgb(0xff_aa3c), 0.95), (0.12, WHITE, 0.4), (1.0, WHITE, 0.0)],
        );
        (
            c,
            a * inside(8.0 - across.abs(), 4.0) * inside(along, 4.0) * inside(long - along, 4.0),
        )
    })
}

/// The glass's shadow (`drop-shadow(0 6px 16px)`, whose blur is a sigma) at a quarter size with 49 px around it: what
/// is solid casts it (the outline, the straw and the milk, `level` twentieths full), the clear glass hardly.
fn glass_shadow(level: u8) -> RgbaImage {
    let top = 186.0 - 134.0 * f32::from(level) / 20.0;
    let all = paint(62, 87, |x, y| {
        // in the template's 120 by 200 drawing
        let (x, y) = ((x * 4.0 - 49.0) / 1.25, (y * 4.0 - 49.0) / 1.25);
        let side = (y - 22.0) / 168.0 * 10.0;
        let edge = (x - 22.0 - side).min(98.0 - side - x).min(y - 22.0).min(190.0 - y);
        let straw = if y > 44.0 {
            (y < 178.0).then_some(x - 78.0 + (y - 44.0) * 0.03)
        } else {
            (78.0..116.0).contains(&x).then_some(y - 44.0 + (x - 78.0).sqrt() * 5.8)
        };
        let solid = edge.abs() < 2.0 || (edge > 0.0 && y > top) || straw.is_some_and(|d| d.abs() < 3.5);
        let a = if solid {
            1.0
        } else if edge > 0.0 {
            0.09
        } else {
            0.0
        };
        ([0.0; 3], 0.35 * a)
    });
    image::imageops::blur(&all, 4.0)
}

/// `svg` drawn `w` by `h` (GPUI draws SVGs at twice their size, to be smooth).
fn svg_bmp(svg: &str, (w, h): (u32, u32), cx: &mut App) -> Option<RgbaImage> {
    let parsed = cx.svg_renderer().parse_svg(svg.as_bytes()).ok()?;
    let image = cx
        .svg_renderer()
        .render_parsed(&parsed, SvgSize::ScaleFactor(1.0))
        .ok()?;
    let size = image.size(0);
    let mut bytes = image.as_bytes(0)?.to_vec();
    // back from straight BGRA
    for p in bytes.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        let pre = |c: u8| (u32::from(c) * a / 255) as u8;
        let (b, g, r) = (pre(p[0]), pre(p[1]), pre(p[2]));
        *p = [r, g, b, p[3]];
    }
    let big = RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, bytes)?;
    Some(thumbnail(&big, w, h))
}

/// Baby talk's pacifier (style.css `.baby-paci`), at 128 px.
fn paci(cx: &mut App) -> Option<RgbaImage> {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='64' height='64' viewBox='0 0 64 64'>\
        <ellipse cx='32' cy='16' rx='7' ry='10' fill='#ffe08a'/>\
        <circle cx='32' cy='46' r='12' fill='none' stroke='#f6a8c0' stroke-width='5'/>\
        <ellipse cx='32' cy='30' rx='24' ry='10' fill='#7ec8e3'/></svg>";
    svg_bmp(svg, (128, 128), cx)
}

/// The emoji in `text`, one bitmap each with the px of its em square (which sits in its middle), `px` or less: Apple's own bitmaps on a Mac (what Chrome draws), read
/// from the font by glyph, so the 180 MB file is never loaded.
#[cfg(target_os = "macos")]
fn emoji(text: &str, px: u32, window: &mut Window, _: &mut App) -> Option<Vec<(RgbaImage, u32)>> {
    // the system's font: an emoji falls back to Apple's (GPUI won't load that one by name)
    let run = gpui::TextRun {
        len: text.len(),
        font: gpui::font(".SystemUIFont"),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.to_owned().into(), gpui::px(32.), &[run], None);
    let mut out = Vec::new();
    for glyph in line.runs.iter().flat_map(|r| r.glyphs.iter()).filter(|g| g.is_emoji) {
        let png = sbix(glyph.id.0)?;
        let mut bmp = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .ok()?
            .into_rgba8();
        for p in bmp.pixels_mut() {
            let a = u32::from(p.0[3]);
            for c in &mut p.0[..3] {
                *c = (u32::from(*c) * a / 255) as u8;
            }
        }
        let px = px.min(bmp.width());
        out.push((thumbnail(&bmp, px, px), px));
    }
    (!out.is_empty()).then_some(out)
}

/// A glyph's largest PNG in Apple Color Emoji's `sbix` table.
#[cfg(target_os = "macos")]
fn sbix(glyph: u32) -> Option<Vec<u8>> {
    use std::os::unix::fs::FileExt as _;
    let file = std::fs::File::open("/System/Library/Fonts/Apple Color Emoji.ttc").ok()?;
    let bytes = |at: u64, n: usize| {
        let mut b = vec![0; n];
        file.read_exact_at(&mut b, at).ok()?;
        Some(b)
    };
    let u32_at = |at: u64| Some(u64::from(u32::from_be_bytes(bytes(at, 4)?.try_into().ok()?)));
    let u16_at = |at: u64| Some(u64::from(u16::from_be_bytes(bytes(at, 2)?.try_into().ok()?)));
    // a collection: the first face
    let face = if bytes(0, 4)? == b"ttcf" { u32_at(12)? } else { 0 };
    let table = (0..u16_at(face + 4)?).find_map(|i| {
        let record = face + 12 + 16 * i;
        (bytes(record, 4)? == b"sbix").then(|| u32_at(record + 8))?
    })?;
    let strikes = u32_at(table + 4)?;
    let (_, strike) = (0..strikes)
        .filter_map(|i| {
            let at = table + u32_at(table + 8 + 4 * i)?;
            Some((u16_at(at)?, at))
        })
        .max()?;
    let entry = strike + 4 + 4 * u64::from(glyph);
    let (from, to) = (u32_at(entry)?, u32_at(entry + 4)?);
    // 8 bytes of origin and type, then the PNG; an empty or "dupe" glyph has none
    let len = usize::try_from(to.checked_sub(from)?.checked_sub(8)?).ok()?;
    if len > 1 << 20 || bytes(strike + from + 4, 4)? != b"png " {
        return None;
    }
    bytes(strike + from + 8, len)
}

/// Elsewhere the system's colour font draws it through GPUI's SVG renderer (Segoe UI Emoji's layers), at the font
/// size and baseline Chrome gives it in a box one line high (`.mw i`): the glyphs reach past their em, so the bitmap
/// has room round it.
#[cfg(not(target_os = "macos"))]
fn emoji(text: &str, px: u32, _: &mut Window, cx: &mut App) -> Option<Vec<(RgbaImage, u32)>> {
    // one picture for the whole text, as wide as it draws: a custom stamp has up to three emoji
    let (w, h) = (px * 6, px * 3 / 2);
    let text = text.replace('&', "&amp;").replace('<', "&lt;");
    // Segoe's baseline is .414 em under the middle of its line (ascent 1.079, descent .251)
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'><text x='{}' y='{}' text-anchor='middle' \
         font-family='Segoe UI Emoji' font-size='{px}'>{text}</text></svg>",
        w / 2,
        h as f32 / 2.0 + px as f32 * 0.414,
    );
    Some(vec![(inked(&svg_bmp(&svg, (w, h), cx)?, px), px)])
}

/// `pic` cut to the columns it draws in, evenly about its middle, never narrower than `least`.
#[cfg(any(not(target_os = "macos"), test))]
fn inked(pic: &RgbaImage, least: u32) -> RgbaImage {
    let (w, h) = pic.dimensions();
    let ink = |x: &u32| (0..h).any(|y| pic.get_pixel(*x, y).0[3] > 0);
    let mid = w / 2;
    let left = (0..w).find(ink).map_or(0, |x| mid.saturating_sub(x));
    let right = (0..w).rfind(ink).map_or(0, |x| (x + 1).saturating_sub(mid));
    let half = left.max(right).max(least / 2).min(mid);
    image::imageops::crop_imm(pic, mid - half, 0, half * 2, h).to_image()
}

/// Today's system font, as the SVG renderer finds it, and how far (em) its baseline is under a line's middle. It picks
/// any weight of San Francisco, which GPUI's own text can't; Segoe UI's 800 and 900 are both its Black, as in Chrome.
const FACE: (&str, f32) = if cfg!(target_os = "macos") {
    ("'.SF NS', 'System Font'", 0.378)
} else {
    ("'Segoe UI'", 0.414)
};

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// How wide `text` is in the banners' heavy type, in em.
fn wide(text: &str, window: &mut Window) -> f32 {
    let mut font = gpui::font(".SystemUIFont");
    font.weight = if cfg!(windows) {
        gpui::FontWeight::BLACK
    } else {
        gpui::FontWeight::BOLD
    };
    let run = gpui::TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.to_owned().into(), gpui::px(44.), &[run], None);
    // San Francisco's 800 is this much wider a letter than the 700 GPUI measures
    let more = if cfg!(target_os = "macos") { 0.011 } else { 0.0 };
    f32::from(line.width) / 44.0 + more * text.chars().count() as f32
}

/// A space in that type, em.
pub(super) const SPACE: f32 = if cfg!(windows) { 0.274 } else { 0.204 };

fn is_emoji(word: &str) -> bool {
    word.chars()
        .next()
        .is_some_and(|c| c >= '\u{2190}' && !c.is_alphanumeric())
}

/// A banner's words in lines at most `most` em wide, as CSS wraps them: as many on each as fit.
pub(super) fn lines(text: &str, most: f32, window: &mut Window) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut x = 0.0;
    for word in text.split_whitespace() {
        let w = if is_emoji(word) { WIDE } else { wide(word, window) };
        match lines.last_mut() {
            Some(line) if x + SPACE + w <= most => {
                x += SPACE + w;
                line.push(' ');
                line.push_str(word);
            }
            _ => {
                x = w;
                lines.push(word.to_owned());
            }
        }
    }
    lines
}

/// One line of a banner (`font-weight: 800`, white) at twice 44 px: the words, and its emoji in their boxes.
fn words(text: &str, window: &mut Window, cx: &mut App) -> Option<Base> {
    const F: u32 = 88;
    let f = F as f32;
    // runs of words between the emoji
    let mut parts: Vec<(bool, String)> = Vec::new();
    for word in text.split_whitespace() {
        match parts.last_mut() {
            Some((false, held)) if !is_emoji(word) => {
                held.push(' ');
                held.push_str(word);
            }
            _ => parts.push((is_emoji(word), word.to_owned())),
        }
    }
    let parts: Vec<_> = parts
        .into_iter()
        .map(|(pic, t)| (pic, if pic { WIDE * f } else { wide(&t, window) * f }, t))
        .collect();
    let gaps = parts.len().saturating_sub(1) as f32 * SPACE * f;
    let width = parts.iter().map(|p| p.1).sum::<f32>() + gaps;
    let (w, h) = (width.ceil() as u32, F * 3 / 2);
    let mut out = RgbaImage::new(w, h);
    let mut x = 0.0;
    for (pic, wide, t) in &parts {
        let mid = x + wide / 2.0;
        if *pic {
            if let Some((bmp, em)) = emoji(t, F, window, cx).and_then(|v| v.into_iter().next()) {
                let bmp = resize(&bmp, bmp.width() * F / em, bmp.height() * F / em, FilterType::Triangle);
                let (left, top) = (mid - bmp.width() as f32 / 2.0, (h as f32 - bmp.height() as f32) / 2.0);
                over(&mut out, &bmp, left.round() as i64, top.round() as i64);
            }
        } else {
            let svg = format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}'><text x='{mid}' y='{}' fill='#fff' \
                 text-anchor='middle' font-family=\"{}\" font-weight='800' font-size='{F}' letter-spacing='{}' \
                 font-variation-settings=\"'opsz' 44\">{}</text></svg>",
                h as f32 / 2.0 + FACE.1 * f,
                FACE.0,
                // the font's own tracking at this size, which the SVG renderer leaves out
                if cfg!(target_os = "macos") { 0.0083 * f } else { 0.0 },
                escaped(t),
            );
            over(&mut out, &svg_bmp(&svg, (w, h), cx)?, 0, 0);
        }
        x += wide + SPACE * f;
    }
    Some(Base {
        unit: (f, f),
        bmp: Rc::new(out),
    })
}

/// The stamp at twice 160 px: its words or emoji with a hard drop and a soft shadow (`.mw-stamp i`).
fn stamp(text: &str, window: &mut Window, cx: &mut App) -> Option<Base> {
    const F: u32 = 320;
    let face = if text.is_ascii() {
        // yellow, outlined, heavy
        let w = F * 2;
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{F}'><text x='{}' y='{}' text-anchor='middle' \
             font-family=\"{}\" font-weight='900' font-size='{F}' letter-spacing='-12.8' fill='#ffd23f' \
             stroke='#1b1b1f' stroke-width='8'>{}</text></svg>",
            // CSS counts the last letter's spacing too, so the letters sit half of it to the right
            w as f32 / 2.0 + 6.4,
            F as f32 * (0.5 + FACE.1),
            FACE.0,
            escaped(text),
        );
        svg_bmp(&svg, (w, F), cx)?
    } else {
        // Apple's largest is 160 px: stretched to the size the words are made at
        let each: Vec<_> = emoji(text, F, window, cx)?
            .iter()
            .map(|(e, em)| resize(e, e.width() * F / em, e.height() * F / em, FilterType::Triangle))
            .collect();
        // letter-spacing -.04em
        let gap = F * 4 / 100;
        let tall = each.iter().map(RgbaImage::height).max()?;
        let mut row = RgbaImage::new(each.iter().map(|e| e.width() - gap).sum(), tall);
        let mut x = 0;
        for e in &each {
            over(&mut row, e, x, 0);
            x += i64::from(e.width() - gap);
        }
        row
    };
    let pad = 110;
    let mut out = RgbaImage::new(face.width() + 2 * pad, face.height() + 2 * pad);
    let shadow = |alpha: f32| {
        let mut s = RgbaImage::new(out.width(), out.height());
        for (x, y, p) in face.enumerate_pixels() {
            let a = (f32::from(p.0[3]) * alpha) as u8;
            // #1b1b1f for the hard one, black for the soft one
            let c = |c: u32| {
                if alpha < 1.0 { 0 } else { (c * u32::from(a) / 255) as u8 }
            };
            s.put_pixel(x + pad, y + pad, image::Rgba([c(27), c(27), c(31), a]));
        }
        s
    };
    // blurred small and stretched back: cheap, and it's soft anyway
    let soft = shadow(0.4);
    let small = thumbnail(&soft, soft.width() / 8, soft.height() / 8);
    let small = image::imageops::blur(&small, 3.75);
    let soft = resize(&small, soft.width(), soft.height(), FilterType::Triangle);
    let hard = shadow(1.0);
    over(&mut out, &soft, 0, 28);
    over(&mut out, &hard, 0, 16);
    over(&mut out, &face, i64::from(pad), i64::from(pad));
    Some(Base {
        unit: (F as f32, F as f32),
        bmp: Rc::new(out),
    })
}

/// `top` over `to` at `(x, y)`, both premultiplied.
fn over(to: &mut RgbaImage, top: &RgbaImage, x: i64, y: i64) {
    for (tx, ty, p) in top.enumerate_pixels() {
        let (dx, dy) = (x + i64::from(tx), y + i64::from(ty));
        if p.0[3] == 0 || dx < 0 || dy < 0 || dx >= i64::from(to.width()) || dy >= i64::from(to.height()) {
            continue;
        }
        let d = to.get_pixel_mut(dx as u32, dy as u32);
        let k = 255 - u32::from(p.0[3]);
        d.0 = std::array::from_fn(|i| (u32::from(p.0[i]) + u32::from(d.0[i]) * k / 255).min(255) as u8);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_picture_turns_about_its_middle_clockwise() {
        // a bar across the top turns to the right side
        let src = RgbaImage::from_fn(8, 8, |_, y| image::Rgba(if y < 2 { [255; 4] } else { [0; 4] }));
        let right = turned(&src, 90.0);
        assert_eq!(right.dimensions(), (10, 10), "a pixel to spare all round");
        assert_eq!(right.get_pixel(8, 5).0[3], 255);
        assert_eq!(right.get_pixel(1, 5).0[3], 0);
        assert!(turned(&src, 45.0).width() > 12, "a turned box holds the corners");
    }

    #[test]
    fn a_text_picture_is_cut_to_its_ink_about_its_middle() {
        let mut pic = RgbaImage::new(12, 2);
        pic.put_pixel(6, 1, image::Rgba([9, 9, 9, 255]));
        assert_eq!(inked(&pic, 4).dimensions(), (4, 2), "never narrower than one emoji");
        pic.put_pixel(1, 0, image::Rgba([9, 9, 9, 255]));
        let cut = inked(&pic, 4);
        // ink 5 px left of the middle: as much is kept right of it, so the middle stays the middle
        assert_eq!((cut.width(), cut.get_pixel(0, 0).0[3]), (10, 255));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn emoji_bitmaps_come_out_of_apples_font() {
        // the glyph ids are the font's own; any glyph with a picture will do
        let found = (700..760).find_map(sbix).unwrap();
        let bmp = image::load_from_memory(&found).unwrap();
        assert_eq!((bmp.width(), bmp.height()), (160, 160));
        assert!(sbix(u32::MAX).is_none());
    }
}

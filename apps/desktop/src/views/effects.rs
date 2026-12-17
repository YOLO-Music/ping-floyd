//! Room effects over the whole window (today's effects.ts and magic.ts): what a live message sets off (the rainbow
//! party, chocolate milk, magic words) and baby talk's fanfare, each a click-through layer of moving bits gone after a
//! few seconds, at most one of a kind every 10 s. Reduced motion: still bits, fewer, for 2 to 2.6 s, and nothing that
//! shakes or flashes. Also baby talk's pictures, which every avatar draws while it's on.
//! Each returns the sounds of what played (`views::sounds` makes and plays them). shortcut: the screen shake and the
//! party's colouring of the message itself are left out.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Image, ImageFormat, IntoElement, ParentElement, SharedString, Styled, Window, div, px, rgb, rgba,
};
use pf_core::helpers::beth::{Effect, baby_face};
use pf_proto::Fx;

use super::Shell;
use super::sounds::{FxSound, magic_sound};
use crate::widgets::a11y::reduced_motion;

/// One of a kind at most this often (each effect's own clock, as today).
const GAP: Duration = Duration::from_secs(10);

/// How a layer's bits move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Motion {
    Fall,
    Rise,
    Burst,
    Sweep,
    Walk,
    Settle,
    Twinkle,
    Zig,
    /// One big bit in the middle that pops in and fades.
    Pop,
    /// A tint over everything; `Flash` a quick white one.
    Wash,
    Flash,
    /// Where it was put, the whole time (reduced motion).
    Still,
}

/// What a bit looks like: a glyph (emoji or text) or a coloured blob.
#[derive(Debug, Clone, PartialEq)]
enum Look {
    Text(SharedString, f32),
    Blob(u32, f32, f32),
}

#[derive(Debug, Clone, PartialEq)]
struct Bit {
    look: Look,
    /// Where it starts, as fractions of the window.
    x: f32,
    y: f32,
    /// Seconds before it moves, and how long its trip takes.
    delay: f32,
    dur: f32,
    /// Its sideways drift (fraction of the width) and its direction out of a burst.
    dx: f32,
    bx: f32,
    by: f32,
}

struct Layer {
    born: Instant,
    life: Duration,
    motion: Motion,
    bits: Vec<Bit>,
    /// A banner across the middle (plain text), or a wash's colour.
    banner: Option<SharedString>,
    tint: u32,
    /// Which effect it is, so a newer baby fanfare replaces the older one.
    key: &'static str,
}

/// The effects playing now, and when each kind last started.
#[derive(Default)]
pub(crate) struct RoomFx {
    layers: Vec<Layer>,
    last: BTreeMap<String, Instant>,
    seed: Cell<u64>,
}

impl RoomFx {
    /// A pseudo-random fraction (looks only: an xorshift seeded by the clock).
    fn r(&self) -> f32 {
        let mut x = self.seed.get();
        if x == 0 {
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            x = u64::from(t.subsec_nanos()) | 0x9e37_79b9;
        }
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.seed.set(x);
        #[allow(clippy::cast_precision_loss)] // 24 bits fit an f32
        let f = (x >> 40) as f32 / (1u64 << 24) as f32;
        f
    }

    /// Whether `key` may play now (not within 10 s of its last), and marks it played.
    fn gate(&mut self, key: &str, now: Instant) -> bool {
        if self.last.get(key).is_some_and(|t| now.duration_since(*t) < GAP) {
            return false;
        }
        self.last.insert(key.to_owned(), now);
        true
    }

    /// `n` bits of `looks` (one each in turn) scattered for `motion`, each with its own start, length and drift.
    fn bits(&self, motion: Motion, looks: &[Look], n: usize, t0: f32, spread: f32) -> Vec<Bit> {
        (0..n)
            .map(|i| {
                let a = self.r() * std::f32::consts::TAU;
                let far = 0.5 + self.r() * 0.6;
                Bit {
                    look: looks[i % looks.len().max(1)].clone(),
                    x: self.r(),
                    y: if motion == Motion::Still {
                        self.r() * 0.9
                    } else {
                        0.05 + self.r() * 0.85
                    },
                    delay: self.r() * if motion == Motion::Walk { 2.0 } else { 1.2 },
                    dur: t0 + self.r() * spread,
                    dx: (self.r() - 0.5) * 0.2,
                    bx: a.cos() * far * 0.5,
                    by: a.sin() * far * 0.5,
                }
            })
            .collect()
    }

    fn push(&mut self, key: &'static str, motion: Motion, bits: Vec<Bit>, banner: Option<String>, life_ms: u64) {
        self.layers.push(Layer {
            born: Instant::now(),
            life: Duration::from_millis(life_ms),
            motion,
            bits,
            banner: banner.map(Into::into),
            tint: 0,
            key,
        });
    }

    /// Plays what a live message set off; the sounds of those that played (each kind at most every 10 s).
    pub(crate) fn play(&mut self, effects: &[Effect]) -> Vec<FxSound> {
        let still = reduced_motion();
        let now = Instant::now();
        let mut sounds = Vec::new();
        for e in effects {
            match e {
                Effect::Beth { text } if self.gate("party", now) => {
                    sounds.push(FxSound::Party);
                    let banner = format!(
                        "🏳️‍🌈 {} 🏳️‍🌈",
                        text.as_deref()
                            .map_or_else(|| "BETH IS GAY".to_owned(), str::to_uppercase)
                    );
                    let colors = [0xe4_0303, 0xff_8c00, 0xff_ed00, 0x00_8026, 0x00_4dff, 0x75_0787];
                    let looks: Vec<Look> = colors.iter().map(|c| Look::Blob(*c, 8., 14.)).collect();
                    let bits = if still {
                        Vec::new()
                    } else {
                        self.bits(Motion::Fall, &looks, 90, 2.2, 0.8)
                    };
                    self.push("party", Motion::Fall, bits, Some(banner), 3000);
                }
                Effect::Choco if self.gate("choco", now) => {
                    sounds.push(FxSound::Choco);
                    let glass = vec![Look::Text("🥛".into(), 160.)];
                    let mut g = self.bits(Motion::Pop, &glass, 1, 3.0, 0.0);
                    if let Some(b) = g.first_mut() {
                        b.delay = 0.;
                    }
                    self.push(
                        "choco",
                        if still { Motion::Still } else { Motion::Pop },
                        g,
                        None,
                        if still { 2000 } else { 3000 },
                    );
                    // then it splatters: brown blobs, a quarter dripping
                    let splat: Vec<Look> = [0x7b_4a2d, 0x5a_3320, 0xa8_714f]
                        .iter()
                        .map(|c| Look::Blob(*c, 14. + self.r() * 50., 14. + self.r() * 40.))
                        .collect();
                    let mut s = self.bits(Motion::Still, &splat, if still { 6 } else { 28 }, 3.0, 0.0);
                    if !still {
                        for b in &mut s {
                            b.delay += 2.4;
                        }
                    }
                    self.push("choco", Motion::Still, s, None, if still { 2000 } else { 5400 });
                }
                Effect::Magic { fx } => sounds.extend(self.magic(fx, still, now)),
                _ => {}
            }
        }
        sounds
    }

    /// Baby talk turned on or off just now: a banner (and on, a rain of 🍼👶🧸) over the chat for 3 s; the newest only.
    pub(crate) fn baby(&mut self, on: bool) -> FxSound {
        let still = reduced_motion();
        self.layers.retain(|l| l.key != "baby");
        let banner = if on {
            "🪇 🍼 BABY TAWK ACTIVATED 🍼 🪇"
        } else {
            "🎓 Baby talk is over. Everyone has grown up."
        };
        let looks: Vec<Look> = ["🍼", "👶", "🧸"]
            .iter()
            .map(|e| Look::Text((*e).into(), 28.))
            .collect();
        let bits = if on && !still {
            self.bits(Motion::Fall, &looks, 45, 2.0, 0.8)
        } else {
            Vec::new()
        };
        self.push(
            "baby",
            Motion::Fall,
            bits,
            Some(banner.into()),
            if still { 2000 } else { 3000 },
        );
        if on { FxSound::BabyOn } else { FxSound::BabyOff }
    }

    /// A magic word's marker (`{ id }` or `{ style, emoji, sound }`, as JSON); its sound, if it played.
    fn magic(&mut self, marker: &str, still: bool, now: Instant) -> Option<FxSound> {
        let m = serde_json::from_str::<Fx>(marker).ok()?;
        let (key, layers) = look_of(&m)?;
        if !self.gate(&format!("mw:{key}"), now) {
            return None;
        }
        let sound = match &m.id {
            Some(id) => magic_sound(id).map(str::to_owned),
            None => m.sound.clone().filter(|s| !s.is_empty()), // "None" in Room settings
        };
        for (kind, bits, n) in layers {
            let Some((motion, t0, spread)) = motion_of(&kind) else {
                continue;
            };
            if still && (motion == Motion::Flash || kind == "confetti" || kind == "lights") {
                continue;
            }
            let life = if still {
                2600
            } else if kind == "settle" {
                7600
            } else {
                5000
            };
            if motion == Motion::Wash || motion == Motion::Flash {
                let tint = if motion == Motion::Flash {
                    0xffff_ff99
                } else {
                    wash_of(bits.first().map_or("", String::as_str))
                };
                self.layers.push(Layer {
                    born: Instant::now(),
                    life: Duration::from_millis(if motion == Motion::Flash { 600 } else { life }),
                    motion,
                    bits: Vec::new(),
                    banner: None,
                    tint,
                    key: "magic",
                });
                continue;
            }
            let size = if matches!(motion, Motion::Pop) { 140. } else { 30. };
            let looks: Vec<Look> = if bits.is_empty() {
                // confetti in every colour
                (0..12).map(|i| Look::Blob(hue(i * 30), 8., 14.)).collect()
            } else {
                bits.iter().map(|b| bit_look(b, size)).collect()
            };
            let n = if still { n.min(12) } else { n };
            let m = if still { Motion::Still } else { motion };
            let bits = self.bits(m, &looks, n, t0, spread);
            self.push("magic", m, bits, None, life);
        }
        sound.map(FxSound::Magic)
    }

    /// Draws the layers still playing (and drops the ended ones); asks for the next frame while any plays.
    #[allow(clippy::many_single_char_names)] // x, y, t, w, h as in the TS
    pub(crate) fn render(&mut self, window: &mut Window) -> Option<AnyElement> {
        let now = Instant::now();
        self.layers.retain(|l| now.duration_since(l.born) < l.life);
        if self.layers.is_empty() {
            return None;
        }
        window.request_animation_frame();
        let size = window.viewport_size();
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        let mut root = div().absolute().inset_0().overflow_hidden();
        for l in &self.layers {
            let t = now.duration_since(l.born).as_secs_f32();
            let life = l.life.as_secs_f32();
            if l.tint != 0 {
                let fade = (1.0 - t / life).clamp(0.0, 1.0);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // an alpha byte
                let a = ((l.tint & 0xff) as f32 * fade) as u32;
                root = root.child(div().absolute().inset_0().bg(rgba((l.tint & 0xffff_ff00) | a)));
            }
            for b in &l.bits {
                let Some((x, y, o)) = place(l.motion, b, t) else {
                    continue;
                };
                let bit = match &b.look {
                    Look::Text(s, sz) => div().text_size(px(*sz)).child(s.clone()),
                    Look::Blob(c, bw, bh) => div().w(px(*bw)).h(px(*bh)).rounded(px(bw.min(*bh) / 2.)).bg(rgb(*c)),
                };
                root = root.child(bit.absolute().left(px(x * w)).top(px(y * h)).opacity(o));
            }
            if let Some(text) = &l.banner {
                root = root.child(
                    div().absolute().inset_0().flex().items_center().justify_center().child(
                        div()
                            .px_4()
                            .py_2()
                            .rounded(gpui::rems(12. / 16.))
                            .bg(rgba(0xffff_ffe6))
                            .text_color(rgb(0x002a_1a3a))
                            .text_size(gpui::rems(28. / 16.))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(text.clone()),
                    ),
                );
            }
        }
        // the message itself is already in the chat: nothing here for a screen reader, and no mouse handlers
        Some(root.into_any_element())
    }
}

/// Where a bit is `t` seconds into its layer: fractions of the window and its opacity; `None` before it starts or
/// once its trip is over.
fn place(motion: Motion, b: &Bit, t: f32) -> Option<(f32, f32, f32)> {
    let p = (t - b.delay) / b.dur.max(0.1);
    if motion == Motion::Still {
        return (t >= b.delay).then_some((b.x, b.y, 1.0));
    }
    if !((0.0..=1.0).contains(&p) || motion == Motion::Settle && p > 1.0) {
        return None;
    }
    let fade = if p > 0.8 { (1.0 - p) * 5.0 } else { 1.0 };
    Some(match motion {
        Motion::Fall => (b.x + b.dx * p, -0.1 + 1.2 * p, 1.0),
        Motion::Rise => (b.x + b.dx * p, 1.05 - 1.2 * p, fade),
        Motion::Burst => (0.5 + b.bx * p, 0.5 + b.by * p, fade),
        Motion::Sweep => (-0.1 + 1.2 * p, b.y + b.dx * p, 1.0),
        Motion::Walk => (-0.1 + 1.2 * p, 0.85, 1.0),
        Motion::Settle => (b.x + b.dx * p.min(1.0), -0.1 + p.min(1.0) * (b.y + 0.1).max(0.75), 1.0),
        Motion::Twinkle => (b.x, b.y, (p * std::f32::consts::PI).sin()),
        Motion::Zig => (-0.1 + 1.2 * p, b.y + 0.05 * (p * 18.0).sin(), 1.0),
        Motion::Pop => (0.42, 0.3, (p * 4.0).min(1.0) * fade),
        Motion::Wash | Motion::Flash | Motion::Still => (b.x, b.y, 1.0),
    })
}

/// A layer kind's motion, trip length and its spread (effects.ts `MW_TIME`); `None` for those not drawn here.
fn motion_of(kind: &str) -> Option<(Motion, f32, f32)> {
    Some(match kind {
        "rain" | "confetti" => (Motion::Fall, 1.6, 1.0),
        "float" | "steam" | "flames" | "rocket" => (Motion::Rise, 2.6, 1.2),
        "burst" => (Motion::Burst, 1.5, 0.7),
        "sweep" => (Motion::Sweep, 3.0, 1.0),
        "walk" => (Motion::Walk, 3.6, 0.4),
        "settle" => (Motion::Settle, 5.0, 1.4),
        "twinkle" | "lights" | "arc" => (Motion::Twinkle, 1.6, 1.2),
        "zig" => (Motion::Zig, 2.6, 0.9),
        "pop" | "stamp" | "rays" | "ball" | "clink" => (Motion::Pop, 3.0, 0.0),
        "wash" => (Motion::Wash, 0.0, 0.0),
        "flash" => (Motion::Flash, 0.0, 0.0),
        _ => return None, // shake
    })
}

/// A wash's colour by its tone (style.css `.mw-wash[data-tone]`), with its alpha.
fn wash_of(tone: &str) -> u32 {
    match tone {
        "grey" => 0x5a60_6a55,
        "dark" => 0x1018_2a88,
        "warm" => 0xffb3_4740,
        "fire" => 0xff57_2240,
        "space" => 0x0a0a_2aaa,
        _ => 0x0000_0040,
    }
}

/// A drawn bit (`.drop`, `.flake` …) as a blob; anything else is a glyph of `size`.
fn bit_look(b: &str, size: f32) -> Look {
    match b {
        ".drop" => Look::Blob(0x009f_c4e7, 3., 16.),
        ".flake" | ".star" => Look::Blob(0x00ff_ffff, 6., 6.),
        ".bubble" => Look::Blob(0x00bf_e6ff, 22., 22.),
        ".steam" => Look::Blob(0x00dd_dddd, 10., 18.),
        s => Look::Text(SharedString::from(s.to_owned()), size),
    }
}

fn hue(deg: u32) -> u32 {
    let gpui::Rgba { r, g, b, .. } = gpui::Hsla {
        #[allow(clippy::cast_precision_loss)] // a degree
        h: deg as f32 / 360.,
        s: 0.85,
        l: 0.6,
        a: 1.,
    }
    .to_rgb();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0..=1 to a byte
    let byte = |v: f32| (v * 255.) as u32;
    (byte(r) << 16) | (byte(g) << 8) | byte(b)
}

type Layers = Vec<(String, Vec<String>, usize)>;

/// A marker's look (magic.ts `magicLook`): its key (one gate each) and its layers `(kind, bits, count)`; a custom word
/// is its style with up to 3 of its emoji. `None` when it isn't one.
fn look_of(m: &Fx) -> Option<(String, Layers)> {
    let l = |k: &str, b: &[&str], n: usize| (k.to_owned(), b.iter().map(|s| (*s).to_owned()).collect(), n);
    if let Some(id) = &m.id {
        let layers = match id.as_str() {
            "rain" => vec![l("wash", &["grey"], 0), l("rain", &[".drop"], 90)],
            "storm" => vec![
                l("wash", &["dark"], 0),
                l("rain", &[".drop"], 110),
                l("flash", &[], 0),
                l("shake", &[], 0),
            ],
            "snow" => vec![l("settle", &["❄️", ".flake", ".flake"], 70)],
            "pizza" => vec![l("rain", &["🍕"], 40)],
            "sun" => vec![l("wash", &["warm"], 0), l("rays", &["☀️"], 1)],
            "rainbow" => vec![l("arc", &["🌈"], 1), l("twinkle", &["✨"], 14)],
            "fire" => vec![
                l("wash", &["fire"], 0),
                l("flames", &["🔥"], 26),
                l("float", &["✨"], 12),
            ],
            "love" => vec![l("float", &["❤️", "💖", "💕", "💗"], 36)],
            "party" => vec![l("confetti", &[], 90)],
            "birthday" => vec![l("float", &["🎈", "🎈", "🎁"], 26), l("pop", &["🎂"], 1)],
            "money" => vec![l("rain", &["💸", "💵", "💵"], 40)],
            "ghost" => vec![l("wash", &["dark"], 0), l("sweep", &["👻"], 7)],
            "space" => vec![
                l("wash", &["space"], 0),
                l("twinkle", &["✨", "⭐", ".star", ".star", ".star"], 70),
            ],
            "bubbles" => vec![l("float", &[".bubble"], 34)],
            "earthquake" => vec![l("shake", &["big"], 0)],
            "disco" => vec![l("wash", &["space"], 0), l("lights", &["✨"], 7), l("ball", &["🪩"], 1)],
            "rocket" => vec![l("rocket", &["🚀"], 1), l("float", &["💨"], 10)],
            "boom" => vec![
                l("flash", &[], 0),
                l("burst", &["💥", "🔥", "✨", "⭐"], 36),
                l("shake", &[], 0),
            ],
            "taco" => vec![l("rain", &["🌮"], 36)],
            "donut" => vec![l("rain", &["🍩"], 36)],
            "cookie" => vec![l("rain", &["🍪"], 36)],
            "icecream" => vec![l("rain", &["🍦", "🍨"], 36)],
            "coffee" => vec![l("pop", &["☕"], 1), l("steam", &[".steam"], 14)],
            "cheers" => vec![l("clink", &["🍺"], 3)],
            "cat" => vec![l("walk", &["🐈"], 1)],
            "dog" => vec![l("walk", &["🐕"], 1)],
            "bees" => vec![l("zig", &["🐝"], 16)],
            "gg" => vec![l("stamp", &["GG"], 1), l("burst", &["⭐"], 16)],
            _ => return None,
        };
        return Some((id.clone(), layers));
    }
    let emoji: Vec<&str> = m
        .emoji
        .iter()
        .flatten()
        .map(String::as_str)
        .filter(|e| e.chars().count() <= 16)
        .take(3)
        .collect();
    let style = m.style.as_deref()?;
    if emoji.is_empty() {
        return None;
    }
    let layers = match style {
        "rain" => vec![l("rain", &emoji, 40)],
        "float" => vec![l("float", &emoji, 32)],
        "burst" => vec![l("burst", &emoji, 36)],
        "sweep" => vec![l("sweep", &emoji, 8)],
        "shake" => vec![l("shake", &[], 0), l("burst", &emoji, 14)],
        "flash" => vec![l("flash", &[], 0), l("twinkle", &emoji, 26)],
        "stamp" => vec![l("stamp", &[&emoji.concat()], 1)],
        "walk" => vec![l("walk", &emoji, 3)],
        _ => return None,
    };
    Some((format!("{style}:{}", emoji.concat()), layers))
}

thread_local! {
    /// Baby talk's seed while it's on (set each frame by the shell; every avatar reads it), and the pictures made.
    static BABY: Cell<Option<u32>> = const { Cell::new(None) };
    static BABIES: RefCell<BTreeMap<(u32, String), Arc<Image>>> = const { RefCell::new(BTreeMap::new()) };
}

/// The picture `name` has while baby talk is on, the same for everyone in the room; `None` when it's off.
pub(crate) fn baby_pic(name: &str) -> Option<Arc<Image>> {
    let seed = BABY.with(Cell::get)?;
    BABIES.with(|b| {
        let mut b = b.borrow_mut();
        if b.len() > 256 {
            b.clear(); // a new seed each time it's turned on: the old ones are never drawn again
        }
        let svg = || {
            Arc::new(Image::from_bytes(
                ImageFormat::SVG,
                baby_face(f64::from(seed), name).into_bytes(),
            ))
        };
        Some(b.entry((seed, name.to_owned())).or_insert_with(svg).clone())
    })
}

impl Shell {
    /// Tells this frame's avatars whether baby talk is on: before anything draws one.
    pub(super) fn baby_frame(&self) {
        // an older server says only `true`: its seed is 1 (`babySeedOf`)
        BABY.with(|b| b.set(self.room.babytalk.then(|| self.room.baby_seed.unwrap_or(1))));
    }

    /// The overlay, drawn over everything.
    pub(super) fn render_effects(&mut self, window: &mut Window) -> Option<AnyElement> {
        self.notify_ui.fx.render(window)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn bit() -> Bit {
        Bit {
            look: Look::Blob(0, 1., 1.),
            x: 0.5,
            y: 0.4,
            delay: 0.5,
            dur: 2.0,
            dx: 0.0,
            bx: 0.2,
            by: -0.2,
        }
    }

    #[test]
    fn bits_wait_their_turn_move_and_go() {
        let b = bit();
        assert_eq!(place(Motion::Fall, &b, 0.2), None, "before its delay");
        let (_, y0, _) = place(Motion::Fall, &b, 0.6).unwrap();
        let (_, y1, _) = place(Motion::Fall, &b, 2.0).unwrap();
        assert!(y1 > y0, "rain falls");
        let (_, r0, _) = place(Motion::Rise, &b, 0.6).unwrap();
        assert!(place(Motion::Rise, &b, 2.0).unwrap().1 < r0, "floats rise");
        assert_eq!(place(Motion::Fall, &b, 3.0), None, "its trip is over");
        assert!(place(Motion::Settle, &b, 9.0).is_some(), "snow stays where it settled");
        assert_eq!(
            place(Motion::Still, &b, 1.0),
            Some((0.5, 0.4, 1.0)),
            "reduced motion: where it was put"
        );
        let (x, y, _) = place(Motion::Burst, &b, 2.5).unwrap();
        assert!(x > 0.5 && y < 0.5, "a burst flies out its way");
    }

    #[test]
    fn markers_become_looks_and_each_kind_waits_10_s() {
        let fx = |j: &str| look_of(&serde_json::from_str::<Fx>(j).unwrap());
        let (key, layers) = fx(r#"{"id":"rain"}"#).unwrap();
        assert_eq!((key.as_str(), layers[1].0.as_str(), layers[1].2), ("rain", "rain", 90));
        let (key, layers) = fx(r#"{"style":"stamp","emoji":["🎸","🔥","✨","💯"],"sound":"pop"}"#).unwrap();
        assert_eq!(key, "stamp:🎸🔥✨", "at most 3 emoji");
        assert_eq!(layers[0].1, ["🎸🔥✨"]);
        assert!(fx(r#"{"id":"nope"}"#).is_none() && fx(r#"{"style":"rain","emoji":[]}"#).is_none());
        assert!(fx(r#"{"style":"bogus","emoji":["🎸"]}"#).is_none());
        assert_eq!(motion_of("shake"), None, "the shake isn't drawn");

        let mut f = RoomFx::default();
        let t = Instant::now();
        assert!(f.gate("choco", t) && !f.gate("choco", t + Duration::from_secs(9)));
        assert!(f.gate("party", t), "each kind has its own clock");
        assert!(f.gate("choco", t + Duration::from_secs(10)));
    }

    #[test]
    fn a_fanfare_replaces_the_last_and_the_party_banner_is_the_phrase() {
        let mut f = RoomFx::default();
        assert_eq!(f.baby(true), FxSound::BabyOn);
        assert_eq!(f.baby(false), FxSound::BabyOff);
        let banners: Vec<_> = f.layers.iter().filter_map(|l| l.banner.clone()).collect();
        assert_eq!(banners, ["🎓 Baby talk is over. Everyone has grown up."]);
        let sounds = f.play(&[
            Effect::Beth {
                text: Some("pizza time".into()),
            },
            Effect::Magic {
                fx: r#"{"id":"cat"}"#.into(),
            },
            Effect::Magic {
                fx: r#"{"style":"rain","emoji":["🎸"],"sound":"boom"}"#.into(),
            },
        ]);
        assert_eq!(
            sounds,
            [
                FxSound::Party,
                FxSound::Magic("meow".into()),
                FxSound::Magic("boom".into())
            ]
        );
        assert!(f.layers.iter().any(|l| l.banner.as_deref() == Some("🏳️‍🌈 PIZZA TIME 🏳️‍🌈")));
        let n = f.layers.len();
        let again = f.play(&[
            Effect::Beth { text: None },
            Effect::Magic {
                fx: r#"{"id":"cat"}"#.into(),
            },
        ]);
        assert_eq!(f.layers.len(), n, "within 10 s: not again");
        assert!(again.is_empty(), "nor its sound");
        let none = f.play(&[Effect::Magic {
            fx: r#"{"style":"float","emoji":["🎸"],"sound":""}"#.into(),
        }]);
        assert!(none.is_empty(), "a word set to no sound makes none");
    }
}

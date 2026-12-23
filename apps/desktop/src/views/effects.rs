//! Room effects over the whole window (today's effects.ts and magic.ts): what a live message sets off (the rainbow
//! party, chocolate milk, magic words) and baby talk's fanfare, each a click-through layer gone after a few seconds, at
//! most one of a kind every 10 s. Reduced motion: still bits, fewer, for 2 to 2.6 s, and nothing that shakes, flashes
//! or sweeps light. Also baby talk's pictures (`effects/baby.rs`).
//! What a layer looks like at a time is `effects/scene.rs` (style.css's rules and keyframes), its pictures
//! `effects/art.rs`, and `effects/paint.rs` puts them on the window. One frame is asked for at a time while something
//! plays; with nothing playing there is no work and nothing is kept.
//! Each returns the sounds of what played (`views::sounds` makes and plays them).
mod art;
mod baby;
mod paint;
mod scene;
#[cfg(feature = "smoke")]
mod stage;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Window};
use pf_core::chat::beth::Effect;
use pf_proto::{Fx, MsgId};

pub(crate) use self::baby::avatar_pic;
use self::scene::{Bit, Draw, Kind, Layer, Tone, View};
use super::Shell;
use super::sounds::{FxSound, magic_sound};
use crate::widgets::a11y::reduced_motion;

/// One of a kind at most this often (each effect's own clock, as today).
const GAP: Duration = Duration::from_secs(10);
/// The party messages still wearing their rainbow, at most.
const RAINBOWS: usize = 32;

/// A layer on the window: from `start` to `start + life` seconds after `born`, over those with a lower `z`.
struct Playing {
    born: Instant,
    start: f32,
    life: f32,
    z: u8,
    layer: Layer,
}

/// The screen shaking: a random place at each fourteenth of `dur`, ending where it was.
struct Shake {
    born: Instant,
    dur: f32,
    at: [(f32, f32); 15],
}

impl Shake {
    #[allow(clippy::many_single_char_names)] // t, k, i, f, a, b: one interpolation
    fn offset(&self, t: f32) -> (f32, f32) {
        let k = (t / self.dur).clamp(0.0, 1.0) * 14.0;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0..=14
        let i = (k as usize).min(13);
        #[allow(clippy::cast_precision_loss)] // 0..14
        let f = k - i as f32;
        let (a, b) = (self.at[i], self.at[i + 1]);
        (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f)
    }
}

/// The effects playing now, and when each kind last started.
#[derive(Default)]
pub(crate) struct RoomFx {
    playing: Vec<Playing>,
    shakes: Vec<Shake>,
    last: BTreeMap<String, Instant>,
    seed: Cell<u32>,
    gallery: art::Gallery,
    /// The messages that set off the party, by room: their rows carry a rainbow.
    rainbows: Vec<(Option<String>, MsgId)>,
    /// Baby talk turned on or off just now, with its pictures rippling.
    ripple: Option<(Instant, bool)>,
    /// When the last chat effect's fanfare ends (two at once play one after the other).
    pub(super) fanfare_until: Option<Instant>,
    /// A test copy's still picture (`effects/stage.rs`).
    #[cfg(feature = "smoke")]
    stage: Option<stage::Stage>,
    /// A test copy's live frames: when each was drawn, and the ms spent making its pictures.
    #[cfg(feature = "smoke")]
    pub(crate) frames: Vec<(Instant, f32)>,
}

impl RoomFx {
    /// A pseudo-random fraction (looks only: mulberry32, seeded by the clock).
    fn r(&self) -> f32 {
        let mut a = self.seed.get();
        if a == 0 {
            let t = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            a = t.subsec_nanos() | 1;
        }
        a = a.wrapping_add(0x6d2b_79f5);
        self.seed.set(a);
        let mut t = (a ^ (a >> 15)).wrapping_mul(a | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 0x3d));
        #[allow(clippy::cast_precision_loss)] // 24 bits fit an f32
        let f = ((t ^ (t >> 14)) >> 8) as f32 / (1u32 << 24) as f32;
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

    #[cfg_attr(not(feature = "smoke"), allow(clippy::unused_self))] // a test copy's still picture
    fn still(&self) -> bool {
        #[cfg(feature = "smoke")]
        if let Some(s) = self.stage {
            return s.still;
        }
        reduced_motion()
    }

    /// Adds a layer above those with its `z` or a lower one, as the page stacks them.
    #[allow(clippy::too_many_arguments)] // one layer's parts
    fn push(&mut self, z: u8, start: f32, life: f32, kind: Kind, bits: Vec<Bit>, text: &str, still: bool) {
        let layer = Layer {
            kind,
            bits,
            text: text.into(),
            still,
        };
        let at = self.playing.iter().position(|p| p.z > z).unwrap_or(self.playing.len());
        let playing = Playing {
            born: Instant::now(),
            start,
            life,
            z,
            layer,
        };
        self.playing.insert(at, playing);
    }

    /// `burst`'s bits: each from a random place across, after a delay, with a drift and a spin, then its `paint`.
    fn burst(&self, n: usize, paint: impl Fn(&Self, usize, &mut Bit)) -> Vec<Bit> {
        (0..n)
            .map(|i| {
                let mut b = Bit {
                    x: self.r(),
                    d: self.r() * 0.4,
                    dx: (self.r() - 0.5) * 200.0,
                    r: (self.r() - 0.5) * 1440.0,
                    ..Bit::default()
                };
                paint(self, i, &mut b);
                b
            })
            .collect()
    }

    /// `magicLayer`'s bits: `looks` one each in turn, each with its own place, start, length, size and drift.
    fn bits(&self, kind: Kind, looks: &[Rc<str>], n: usize, t0: f32, spread: f32) -> Vec<Bit> {
        let two = |v: f32| (v * 100.0).round() / 100.0;
        (0..n)
            .map(|i| {
                let a = self.r() * std::f32::consts::TAU;
                let far = 0.5 + self.r() * 0.6;
                Bit {
                    p: looks.get(i % looks.len().max(1)).cloned().unwrap_or_default(),
                    x: self.r(),
                    y: 0.05 + self.r() * 0.85,
                    f: two(self.r()),
                    d: two(self.r() * if kind == Kind::Walk { 2.0 } else { 1.2 }),
                    t: two(t0 + self.r() * spread),
                    s: two(0.6 + self.r() * 0.9),
                    dx: ((self.r() - 0.5) * 180.0).trunc(),
                    r: ((self.r() - 0.5) * 900.0).trunc(),
                    bx: two(a.cos() * far),
                    by: two(a.sin() * far),
                    h: (self.r() * 360.0).trunc(),
                    ..Bit::default()
                }
            })
            .collect()
    }

    /// Plays what a live message set off; the sounds of those that played (each kind at most every 10 s).
    pub(crate) fn play(&mut self, effects: &[Effect]) -> Vec<FxSound> {
        let still = self.still();
        let now = Instant::now();
        let mut sounds = Vec::new();
        for e in effects {
            match e {
                Effect::Beth { text, .. } if self.gate("party", now) => {
                    sounds.push(FxSound::Party);
                    let banner = format!(
                        "🏳️‍🌈 {} 🏳️‍🌈",
                        text.as_deref()
                            .map_or_else(|| "BETH IS GAY".to_owned(), str::to_uppercase)
                    );
                    let bits = if still {
                        Vec::new()
                    } else {
                        self.burst(90, |_, _, _| {})
                    };
                    self.push(0, 0.0, 3.0, Kind::Party, bits, &banner, still);
                }
                Effect::Choco if self.gate("choco", now) => {
                    sounds.push(FxSound::Choco);
                    let life = if still { 2.0 } else { 3.0 };
                    self.push(1, 0.0, life, Kind::Glass, Vec::new(), "", still);
                    // then it splatters: brown blobs, a quarter running down
                    let bits = self.burst(if still { 6 } else { 28 }, |fx, i, b| {
                        b.size = 14.0 + fx.r() * 50.0;
                        b.y = 0.05 + fx.r() * 0.8;
                        b.tall = 0.7 + fx.r() * 0.5;
                        b.radii = std::array::from_fn(|_| 35.0 + fx.r() * 30.0);
                        if i % 4 == 0 {
                            b.r = (fx.r() - 0.5) * 30.0;
                        }
                    });
                    let after = if still { 0.0 } else { 2.4 };
                    self.push(2, after, life, Kind::Splats, bits, "", still);
                }
                Effect::Magic { fx } => sounds.extend(self.magic(fx, still, Some(now))),
                _ => {}
            }
        }
        sounds
    }

    /// Baby talk turned on or off just now: a banner over the chat for 3 s (on, rattles shaking and 🍼👶🧸 raining; off,
    /// a pacifier popping off) and the pictures rippling; the newest only.
    pub(crate) fn baby(&mut self, on: bool) -> FxSound {
        let still = self.still();
        self.playing.retain(|p| !matches!(p.layer.kind, Kind::Baby(_)));
        let banner = if on {
            "🍼 BABY TAWK ACTIVATED 🍼"
        } else {
            "🎓 Baby talk is over. Everyone has grown up."
        };
        let rain = |_: &Self, i: usize, b: &mut Bit| b.p = ["🍼", "👶", "🧸"][i % 3].into();
        let bits = if on && !still { self.burst(45, rain) } else { Vec::new() };
        let life = if still { 2.0 } else { 3.0 };
        self.push(0, 0.0, life, Kind::Baby(on), bits, banner, still);
        self.ripple = (!still).then(|| (Instant::now(), on));
        if on { FxSound::BabyOn } else { FxSound::BabyOff }
    }

    /// An admin's Preview of a marker, only here: never rationed, and it doesn't use up the next real one.
    pub(crate) fn preview(&mut self, marker: &str) -> Option<FxSound> {
        self.magic(marker, self.still(), None)
    }

    /// A magic word's marker (`{ id }` or `{ style, emoji, sound }`, as JSON); its sound, if it played. A live one
    /// says `now`, for its gate.
    fn magic(&mut self, marker: &str, still: bool, now: Option<Instant>) -> Option<FxSound> {
        let m = serde_json::from_str::<Fx>(marker).ok()?;
        let (key, layers) = look_of(&m)?;
        if now.is_some_and(|now| !self.gate(&format!("mw:{key}"), now)) {
            return None;
        }
        let sound = match &m.id {
            Some(id) => magic_sound(id).map(str::to_owned),
            // a custom word's: one of the four Room settings offers, or none
            None => m
                .sound
                .clone()
                .filter(|s| ["whoosh", "pop", "chime", "drumroll"].contains(&s.as_str())),
        };
        for (kind, looks, n) in layers {
            let tone = looks.first().map(|s| &**s);
            if kind == "shake" {
                if !still {
                    self.shake(tone == Some("big"));
                }
                continue;
            }
            let Some((kind, t0, spread)) = kind_of(&kind, tone) else {
                continue;
            };
            if still && matches!(kind, Kind::Flash | Kind::Confetti | Kind::Lights) {
                continue;
            }
            let life = match kind {
                _ if still => 2.6,
                Kind::Settle => 7.6,
                _ => 5.0,
            };
            let bits = match kind {
                Kind::Confetti => self.burst(n, |fx, _, b| b.h = (fx.r() * 360.0).trunc()),
                Kind::Wash(_) | Kind::Flash => Vec::new(),
                _ => self.bits(kind, &looks, if still { n.min(12) } else { n }, t0, spread),
            };
            self.push(0, 0.0, life, kind, bits, "", still);
        }
        sound.map(FxSound::Magic)
    }

    /// The window shakes (a short one, or a big one).
    fn shake(&mut self, big: bool) {
        let k = if big { 14.0 } else { 7.0 };
        let mut at = [(0.0, 0.0); 15];
        for p in at.iter_mut().take(14) {
            *p = (
                ((self.r() - 0.5) * 2.0 * k).trunc(),
                ((self.r() - 0.5) * 2.0 * k).trunc(),
            );
        }
        self.shakes.push(Shake {
            born: Instant::now(),
            dur: if big { 1.6 } else { 0.8 },
            at,
        });
    }

    #[cfg_attr(not(feature = "smoke"), allow(clippy::unused_self))] // a test copy's still picture
    fn age(&self, born: Instant, now: Instant) -> f32 {
        #[cfg(feature = "smoke")]
        if let Some(s) = self.stage {
            return s.at;
        }
        now.duration_since(born).as_secs_f32()
    }

    /// How far the window's content sits from its place just now (the newest shake still going).
    pub(crate) fn shaken(&self) -> (f32, f32) {
        let now = Instant::now();
        self.shakes
            .iter()
            .rev()
            .map(|s| (s, self.age(s.born, now)))
            .find(|(s, t)| *t < s.dur)
            .map_or((0.0, 0.0), |(s, t)| s.offset(t))
    }

    /// The frame's drawing list; drops what has ended. `None` when nothing is left.
    fn frame(&mut self, view: &View, now: Instant) -> Option<Vec<Draw>> {
        let mut playing = std::mem::take(&mut self.playing);
        playing.retain(|p| self.age(p.born, now) < p.start + p.life);
        let mut shakes = std::mem::take(&mut self.shakes);
        shakes.retain(|s| self.age(s.born, now) < s.dur);
        (self.playing, self.shakes) = (playing, shakes);
        if self.playing.is_empty() && self.shakes.is_empty() {
            return None;
        }
        let mut out = Vec::new();
        for p in &self.playing {
            let t = self.age(p.born, now) - p.start;
            if t >= 0.0 {
                scene::draw(&p.layer, t, view, &mut out);
            }
        }
        Some(out)
    }

    /// Lets go of what is playing: the next [`Self::mini`] starts with its new marker.
    pub(crate) fn stop(&mut self) {
        self.playing.clear();
        self.shakes.clear();
    }

    /// A style tile's loop (today's `.mw-mini`): `marker` over and over in a `w`×`h` box (page px). Drawn as if the box
    /// were 2.5 times as big, so the particles fit; asks for frames while it is drawn. `still` (reduced motion): the bits
    /// where they are, nothing moving.
    pub(crate) fn mini(
        &mut self,
        marker: &str,
        still: bool,
        (w, h): (f32, f32),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        const K: f32 = 2.5;
        let p = crate::views::pal();
        let view = View {
            w: w * K,
            h: h * K,
            accent: p.accent,
            muted: p.muted,
            wash: 0xffff_ff17,
            mini: K,
        };
        if self.playing.is_empty() {
            self.magic(marker, still, None); // the sound it names isn't played
            self.shakes.clear(); // a tile doesn't shake the window
            for p in &mut self.playing {
                p.life = f32::INFINITY; // until the tiles are stopped
                if !still {
                    p.layer.bits.truncate(8); // today's mini: eight of each
                }
            }
        }
        let now = if still {
            self.playing.first()?.born + Duration::from_secs(1) // faded in
        } else {
            window.request_animation_frame();
            Instant::now()
        };
        let mut draws = self.frame(&view, now)?;
        let z = f32::from(window.rem_size()) / 16.0 / K;
        for d in &mut draws {
            d.zoom(z);
        }
        let cmds = draws
            .into_iter()
            .map(|draw| {
                let picture = match &draw {
                    Draw::Art {
                        art, w, rot, mirror, ..
                    } => self.gallery.picture(art, *w, *rot, *mirror, window, cx),
                    _ => None,
                };
                paint::Cmd {
                    draw,
                    picture,
                    lines: Vec::new(),
                }
            })
            .collect();
        Some(paint::element(cmds, z))
    }

    /// Draws the layers still playing; asks for the next frame while any plays, and lets the pictures go after.
    pub(crate) fn render(&mut self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        // laid out in the page's own px, as today's zoomed page is, and drawn the app's zoom times as large
        let z = f32::from(window.rem_size()) / 16.0;
        let size = window.viewport_size();
        let p = crate::views::pal();
        let light = scene::hsl(0.0, 0.0, 0.5) < p.bg;
        #[allow(unused_mut)] // a test copy's still picture takes its own
        let mut view = View {
            w: f32::from(size.width) / z,
            h: f32::from(size.height) / z,
            accent: p.accent,
            muted: p.muted,
            // today's --wash-2
            wash: if light { 0x0000_000f } else { 0xffff_ff17 },
            mini: 0.0,
        };
        #[cfg(feature = "smoke")]
        if self.stage.is_some() {
            stage::dark(&mut view);
        }
        #[allow(unused_mut)] // a test copy's still picture goes over a plain ground
        let Some(mut draws) = self.frame(&view, Instant::now()) else {
            self.gallery.clear(window);
            return None;
        };
        #[cfg(feature = "smoke")]
        match self.stage {
            Some(s) => s.ground(&view, &mut draws),
            None => window.request_animation_frame(),
        }
        #[cfg(not(feature = "smoke"))]
        window.request_animation_frame();
        for d in &mut draws {
            d.zoom(z);
        }
        #[cfg(feature = "smoke")]
        let made = Instant::now();
        let cmds: Vec<paint::Cmd> = draws
            .into_iter()
            .map(|draw| {
                let picture = match &draw {
                    Draw::Art {
                        art, w, rot, mirror, ..
                    } => self.gallery.picture(art, *w, *rot, *mirror, window, cx),
                    Draw::Banner { rattle: Some(rot), .. } => {
                        self.gallery
                            .picture(&scene::Art::Emoji("🪇".into()), 40.0, *rot, false, window, cx)
                    }
                    _ => None,
                };
                let lines = match &draw {
                    Draw::Banner { text, baby, rattle, .. } => {
                        art::lines(text, paint::most(*baby, rattle.is_some(), view.w), window)
                            .iter()
                            .filter_map(|l| {
                                self.gallery.picture(
                                    &scene::Art::Words(l.as_str().into()),
                                    88.0,
                                    0.0,
                                    false,
                                    window,
                                    cx,
                                )
                            })
                            .collect()
                    }
                    _ => Vec::new(),
                };
                paint::Cmd { draw, picture, lines }
            })
            .collect();
        #[cfg(feature = "smoke")]
        self.frames.push((made, made.elapsed().as_secs_f32() * 1000.0));
        // the message itself is already in the chat: nothing here for a screen reader, and no mouse handlers
        Some(paint::element(cmds, z))
    }

    /// How many layers are playing.
    #[cfg(test)]
    pub(crate) fn layers(&self) -> usize {
        self.playing.len()
    }

    /// The party set off by message `id` in `room`: its row carries a rainbow.
    pub(crate) fn rainbow(&mut self, room: Option<&str>, id: MsgId) {
        if self.rainbows.len() >= RAINBOWS {
            self.rainbows.remove(0);
        }
        self.rainbows.push((room.map(str::to_owned), id));
    }

    pub(crate) fn rainbows(&self, room: Option<&str>) -> Vec<MsgId> {
        self.rainbows
            .iter()
            .filter(|(r, _)| r.as_deref() == room)
            .map(|(_, id)| id.clone())
            .collect()
    }
}

/// A layer kind's rule, trip length and spread (effects.ts `MW_TIME`); a wash's colour is its tone.
fn kind_of(kind: &str, tone: Option<&str>) -> Option<(Kind, f32, f32)> {
    Some(match kind {
        "rain" => (Kind::Rain, 1.6, 1.0),
        "float" => (Kind::Float, 2.6, 1.2),
        "burst" => (Kind::Burst, 1.5, 0.7),
        "sweep" => (Kind::Sweep, 3.0, 1.0),
        "walk" => (Kind::Walk, 3.6, 0.4),
        "settle" => (Kind::Settle, 5.0, 1.4),
        "twinkle" => (Kind::Twinkle, 1.6, 1.2),
        "flames" => (Kind::Flames, 2.4, 1.0),
        "zig" => (Kind::Zig, 2.6, 0.9),
        "steam" => (Kind::Steam, 2.4, 0.8),
        "pop" => (Kind::Pop, 2.0, 0.0),
        "stamp" => (Kind::Stamp, 2.0, 0.0),
        "rays" => (Kind::Rays, 2.0, 0.0),
        "arc" => (Kind::Arc, 2.0, 0.0),
        "lights" => (Kind::Lights, 2.0, 0.0),
        "ball" => (Kind::Ball, 2.0, 0.0),
        "rocket" => (Kind::Rocket, 2.0, 0.0),
        "clink" => (Kind::Clink, 2.0, 0.0),
        "confetti" => (Kind::Confetti, 2.0, 0.0),
        "flash" => (Kind::Flash, 0.0, 0.0),
        "wash" => (
            Kind::Wash(match tone? {
                "grey" => Tone::Grey,
                "dark" => Tone::Dark,
                "warm" => Tone::Warm,
                "fire" => Tone::Fire,
                "space" => Tone::Space,
                _ => return None,
            }),
            0.0,
            0.0,
        ),
        _ => return None,
    })
}

type Layers = Vec<(String, Vec<Rc<str>>, usize)>;

/// A marker's look (magic.ts `magicLook`): its key (one gate each) and its layers `(kind, bits, count)`; a custom word
/// is its style with up to 3 of its emoji. `None` when it isn't one.
fn look_of(m: &Fx) -> Option<(String, Layers)> {
    let l = |k: &str, b: &[&str], n: usize| (k.to_owned(), b.iter().map(|s| Rc::from(*s)).collect(), n);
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
            "rainbow" => vec![l("arc", &[""], 1), l("twinkle", &["✨"], 14)],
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
            "disco" => vec![l("wash", &["space"], 0), l("lights", &[""], 7), l("ball", &["🪩"], 1)],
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

impl Shell {
    /// Tells this frame's avatars whether baby talk is on, and how far its ripple is: before anything draws one.
    pub(super) fn baby_frame(&self) {
        let fx = &self.notify_ui.fx;
        let ripple = fx.ripple.and_then(|(born, on)| {
            let age = fx.age(born, Instant::now());
            (age < 3.0).then_some(baby::Ripple { age, on })
        });
        // an older server says only `true`: its seed is 1 (`babySeedOf`)
        baby::frame(self.room.babytalk.then(|| self.room.baby_seed.unwrap_or(1)), ripple);
    }

    /// The overlay, drawn over everything.
    pub(super) fn render_effects(&mut self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.notify_ui.fx.render(window, cx)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::scene::Art;
    use super::*;

    const VIEW: View = View {
        w: 1000.0,
        h: 600.0,
        accent: 0x58_65f2,
        muted: 0x94_9ba4,
        wash: 0xffff_ff17,
        mini: 0.0,
    };

    fn word(fx: &mut RoomFx, marker: &str) -> Option<FxSound> {
        fx.magic(marker, false, Some(Instant::now()))
    }

    /// One emoji bit of `kind`, drawn `t` seconds in: its centre and turn.
    fn at(kind: Kind, t: f32) -> (f32, f32, f32, bool) {
        let bit = Bit {
            p: "🐈".into(),
            x: 0.5,
            y: 0.4,
            f: 0.5,
            d: 0.0,
            t: 4.0,
            s: 1.0,
            ..Bit::default()
        };
        let layer = Layer {
            kind,
            bits: vec![bit],
            text: "".into(),
            still: false,
        };
        let mut out = Vec::new();
        scene::draw(&layer, t, &VIEW, &mut out);
        match out.first() {
            Some(Draw::Art { x, y, rot, mirror, .. }) => (*x, *y, *rot, *mirror),
            other => panic!("{kind:?} at {t}: {other:?}"),
        }
    }

    #[test]
    fn each_kind_moves_as_its_css_does() {
        // walk: in from the right, out past the left, bobbing
        let (early, late) = (at(Kind::Walk, 0.5), at(Kind::Walk, 3.5));
        assert!(early.0 > late.0 + 500.0, "right to left: {} then {}", early.0, late.0);
        assert!((at(Kind::Walk, 0.0).2 + 6.0).abs() < 0.1 && (at(Kind::Walk, 0.3).2 - 6.0).abs() < 0.1);
        // rain falls, floats rise, a sweep crosses, a burst leaves the middle
        assert!(at(Kind::Rain, 3.0).1 > at(Kind::Rain, 1.0).1 + 100.0);
        assert!(at(Kind::Float, 3.0).1 < at(Kind::Float, 1.0).1 - 100.0);
        assert!(at(Kind::Sweep, 3.0).0 > at(Kind::Sweep, 1.0).0 + 300.0);
        // the rocket holds still shaking, then flies up and across
        let (pad, gone) = (at(Kind::Rocket, 0.3), at(Kind::Rocket, 2.6));
        assert!(gone.0 > pad.0 + 300.0 && gone.1 < pad.1 - 300.0, "{pad:?} {gone:?}");
        // the ball swings both ways
        assert!(at(Kind::Ball, 1.0).2 > 5.0 && at(Kind::Ball, 2.0).2 < -5.0);
    }

    #[test]
    fn washes_hold_and_reduced_motion_keeps_bits_where_they_are() {
        let layer = |still| Layer {
            kind: Kind::Wash(Tone::Grey),
            bits: Vec::new(),
            text: "".into(),
            still,
        };
        let o = |still, t| {
            let mut out = Vec::new();
            scene::draw(&layer(still), t, &VIEW, &mut out);
            match out.first() {
                Some(Draw::Rect { o, to: Some(_), .. }) => *o,
                other => panic!("{other:?}"),
            }
        };
        assert!(o(false, 1.0) > 0.99 && o(false, 3.0) > 0.99, "it holds before fading");
        assert!(o(false, 3.9) < 0.6 && o(true, 3.9) > 0.99);

        let mut f = RoomFx::default();
        f.magic(r#"{"id":"pizza"}"#, true, Some(Instant::now()));
        assert_eq!(f.playing[0].layer.bits.len(), 12, "fewer, still");
        let b = &f.playing[0].layer;
        let draws = |t| {
            let mut out = Vec::new();
            scene::draw(b, t, &VIEW, &mut out);
            out.iter()
                .map(|d| match d {
                    Draw::Art { x, y, rot, .. } => (*x, *y, *rot),
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(draws(0.5), draws(1.5), "nothing moves");
        // no shake, flash, confetti or lights
        f.magic(r#"{"id":"storm"}"#, true, Some(Instant::now()));
        f.magic(r#"{"id":"party"}"#, true, Some(Instant::now()));
        assert!(f.shakes.is_empty());
        assert!(
            f.playing
                .iter()
                .all(|p| !matches!(p.layer.kind, Kind::Flash | Kind::Confetti))
        );
    }

    #[test]
    fn a_shake_moves_the_window_and_brings_it_back() {
        let mut f = RoomFx::default();
        assert_eq!(f.shaken(), (0.0, 0.0));
        word(&mut f, r#"{"id":"earthquake"}"#);
        let s = &f.shakes[0];
        assert!((s.dur - 1.6).abs() < 1e-6, "big");
        for k in 0..=20_u8 {
            let (x, y) = s.offset(f32::from(k) * 0.08);
            assert!(x.abs() <= 14.0 && y.abs() <= 14.0, "{x} {y}");
        }
        assert!(s.at.iter().any(|p| p.0.abs() > 7.0 || p.1.abs() > 7.0), "a big one");
        assert_eq!(s.offset(1.6), (0.0, 0.0), "back in place");
        // the custom Shake is the small one, with its burst
        let mut f = RoomFx::default();
        word(&mut f, r#"{"style":"shake","emoji":["🎸"]}"#);
        assert!((f.shakes[0].dur - 0.8).abs() < 1e-6);
        assert!(f.shakes[0].at.iter().all(|p| p.0.abs() <= 7.0 && p.1.abs() <= 7.0));
        assert_eq!(f.playing[0].layer.bits.len(), 14);
    }

    #[test]
    fn markers_become_looks_and_each_kind_waits_10_s() {
        let fx = |j: &str| look_of(&serde_json::from_str::<Fx>(j).unwrap());
        let (key, layers) = fx(r#"{"id":"rain"}"#).unwrap();
        assert_eq!((key.as_str(), layers[1].0.as_str(), layers[1].2), ("rain", "rain", 90));
        let (key, layers) = fx(r#"{"style":"stamp","emoji":["🎸","🔥","✨","💯"],"sound":"pop"}"#).unwrap();
        assert_eq!(key, "stamp:🎸🔥✨", "at most 3 emoji");
        assert_eq!(&*layers[0].1[0], "🎸🔥✨");
        assert!(fx(r#"{"id":"nope"}"#).is_none() && fx(r#"{"style":"rain","emoji":[]}"#).is_none());
        assert!(fx(r#"{"style":"bogus","emoji":["🎸"]}"#).is_none());
        // every built-in's every layer is one the scene draws
        for id in [
            "rain",
            "storm",
            "snow",
            "pizza",
            "sun",
            "rainbow",
            "fire",
            "love",
            "party",
            "birthday",
            "money",
            "ghost",
            "space",
            "bubbles",
            "earthquake",
            "disco",
            "rocket",
            "boom",
            "taco",
            "donut",
            "cookie",
            "icecream",
            "coffee",
            "cheers",
            "cat",
            "dog",
            "bees",
            "gg",
        ] {
            for (kind, looks, _) in fx(&format!(r#"{{"id":"{id}"}}"#)).unwrap().1 {
                assert!(
                    kind == "shake" || kind_of(&kind, looks.first().map(|s| &**s)).is_some(),
                    "{id} {kind}"
                );
            }
        }

        let mut f = RoomFx::default();
        let t = Instant::now();
        assert!(f.gate("choco", t) && !f.gate("choco", t + Duration::from_secs(9)));
        assert!(f.gate("party", t), "each kind has its own clock");
        assert!(f.gate("choco", t + Duration::from_secs(10)));
    }

    #[test]
    fn baby_talk_replaces_its_last_and_the_party_banner_is_the_phrase() {
        let mut f = RoomFx::default();
        assert_eq!(f.baby(true), FxSound::BabyOn);
        assert_eq!(f.baby(false), FxSound::BabyOff);
        let banners: Vec<_> = f.playing.iter().map(|p| p.layer.text.to_string()).collect();
        assert_eq!(banners, ["🎓 Baby talk is over. Everyone has grown up."]);
        let beth = |t: Option<&str>| Effect::Beth {
            text: t.map(str::to_owned),
            msg: None,
        };
        let cat = || Effect::Magic {
            fx: r#"{"id":"cat"}"#.into(),
        };
        let custom = |sound: &str| Effect::Magic {
            fx: format!(r#"{{"style":"rain","emoji":["{sound}"],"sound":"{sound}"}}"#),
        };
        // a custom word has one of the four sounds Room settings offers, or none
        let sounds = f.play(&[
            beth(Some("pizza time")),
            cat(),
            custom("boom"),
            custom("chime"),
            custom(""),
        ]);
        assert_eq!(
            sounds,
            [
                FxSound::Party,
                FxSound::Magic("meow".into()),
                FxSound::Magic("chime".into())
            ]
        );
        assert!(f.playing.iter().any(|p| &*p.layer.text == "🏳️‍🌈 PIZZA TIME 🏳️‍🌈"));
        let n = f.playing.len();
        assert!(f.play(&[beth(None), cat()]).is_empty(), "within 10 s: not again");
        assert_eq!(f.playing.len(), n);
    }

    #[test]
    fn layers_stack_as_the_page_does_and_end() {
        let mut f = RoomFx::default();
        f.play(&[Effect::Choco]);
        word(&mut f, r#"{"id":"sun"}"#);
        let order: Vec<_> = f.playing.iter().map(|p| p.layer.kind).collect();
        assert_eq!(
            order,
            [Kind::Wash(Tone::Warm), Kind::Rays, Kind::Glass, Kind::Splats],
            "the glass and its splats over the words"
        );
        let born = f.playing[0].born;
        let later = |s| born + Duration::from_secs_f32(s);
        let out = f.frame(&VIEW, later(3.5)).unwrap();
        assert!(!out.is_empty(), "the splats and the words outlast the glass");
        assert!(f.playing.iter().all(|p| p.layer.kind != Kind::Glass));
        assert!(
            f.frame(&VIEW, later(6.0)).is_none() && f.playing.is_empty(),
            "nothing kept"
        );
    }

    #[test]
    fn the_partys_message_keeps_its_rainbow_in_its_room() {
        let mut f = RoomFx::default();
        f.rainbow(Some("lair"), MsgId(3));
        assert_eq!(f.rainbows(Some("lair")), [MsgId(3)]);
        assert!(f.rainbows(Some("other")).is_empty() && f.rainbows(None).is_empty());
        for n in 0..100 {
            f.rainbow(Some("lair"), MsgId(n));
        }
        assert_eq!(f.rainbows(Some("lair")).len(), RAINBOWS, "bounded");
    }

    #[test]
    fn a_preview_is_never_rationed_and_uses_up_no_real_one() {
        let mut f = RoomFx::default();
        let cat = r#"{"id":"cat"}"#;
        let meow = || Some(FxSound::Magic("meow".into()));
        assert_eq!(f.preview(cat), meow());
        assert_eq!(f.preview(cat), meow(), "not rationed");
        assert_eq!(
            f.play(&[Effect::Magic { fx: cat.into() }]),
            [meow().unwrap()],
            "the real one still plays"
        );
        assert_eq!(f.preview(cat), meow(), "nor after a real one");
        assert_eq!(f.playing.len(), 4);
    }

    #[test]
    fn the_heaviest_lists_are_the_size_of_todays() {
        let mut f = RoomFx::default();
        for m in [r#"{"id":"storm"}"#, r#"{"id":"space"}"#, r#"{"id":"snow"}"#] {
            word(&mut f, m);
        }
        let born = f.playing[0].born;
        let out = f.frame(&VIEW, born + Duration::from_secs(2)).unwrap();
        assert!(out.len() <= 3 + 110 + 70 + 70, "{}", out.len());
        assert!(out.iter().any(|d| matches!(d, Draw::Art { art: Art::Drop(_), .. })));
    }

    #[test]
    fn the_apps_zoom_scales_every_length_of_an_effect() {
        let mut f = RoomFx::default();
        f.play(&[Effect::Choco, Effect::Beth { text: None, msg: None }]);
        let born = f.playing[0].born;
        for mut d in f.frame(&VIEW, born + Duration::from_secs(1)).unwrap() {
            let was = d.clone();
            d.zoom(1.5);
            let same = |a: f32, b: f32| assert!((a * 1.5 - b).abs() < 0.01, "{was:?}");
            match (&was, &d) {
                (
                    Draw::Rect { x, w, radius, .. },
                    Draw::Rect {
                        x: x2,
                        w: w2,
                        radius: r2,
                        ..
                    },
                ) => {
                    same(*x, *x2);
                    same(*w, *w2);
                    same(*radius, *r2);
                }
                (Draw::Line { width, .. }, Draw::Line { width: w2, .. }) => same(*width, *w2),
                (Draw::Banner { y, scale, .. }, Draw::Banner { y: y2, scale: s2, .. }) => {
                    same(*y, *y2);
                    assert!((scale - s2).abs() < 1e-6, "the pop is a ratio");
                }
                (Draw::Art { w, o, .. }, Draw::Art { w: w2, o: o2, .. }) => {
                    same(*w, *w2);
                    assert!((o - o2).abs() < 1e-6);
                }
                (Draw::Poly { pts, .. }, Draw::Poly { pts: p2, .. }) => same(pts[0].0, p2[0].0),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn pictures_ripple_one_after_the_other() {
        // 0.3 s, then 80 ms apart, popping from 0.4; many are quicker, all within 1.5 s
        assert_eq!(baby::pop(0, 4, 0.29), (false, 1.0));
        let (changed, size) = baby::pop(0, 4, 0.301);
        assert!(changed && size < 0.45, "{size}");
        assert_eq!(baby::pop(3, 4, 0.5), (false, 1.0), "its turn is at 0.54 s");
        assert!(baby::pop(3, 4, 0.55).0);
        assert!(baby::pop(99, 100, 0.3 + 1.5).0, "the last of a hundred");
        assert_eq!(baby::pop(0, 4, 2.0), (true, 1.0));
    }
}

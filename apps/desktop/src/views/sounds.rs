//! The chat's sounds (today's cues.ts and msg-sound.ts): the message sound (Uh-oh, Classic or a file of your own), the
//! room effects' and magic words' sounds, synthesized here like the voice cues (no sound files) and played once through
//! the engine's cue path (`call::Cues`). Pure but for the `Shell` glue: tests check the samples and never play them.
#![allow(clippy::many_single_char_names)] // synth code: t, b, n, f as cues.ts names them
use gpui::Context;
use pf_core::Storage as _;
use pf_core::notify::Switch;

use super::Shell;
use super::call_model::cues::{Biquad, Buf, Noise, Thump};

/// The engine's rate: every sound is made at it.
pub(super) const RATE: u32 = 48_000;
/// A file of your own: at most this many bytes, and this many seconds once decoded (msg-sound.ts).
const FILE_MAX: usize = 200 * 1024;
const SEC_MAX: f32 = 3.0;
/// The kept file, in the settings folder (this device only, never synced).
const FILE: &str = "msg-sound";
/// Its name as picked, for the settings' note (a device-only key: `account::sync` doesn't list it).
const NAME_KEY: &str = "msgSoundFile";
/// The synced choice, today's key and values.
const KIND_KEY: &str = "msgSoundKind";

/// The message sound's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Uhoh,
    Classic,
    Custom,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Uhoh, Self::Classic, Self::Custom];

    pub fn key(self) -> &'static str {
        match self {
            Self::Uhoh => "uhoh",
            Self::Classic => "classic",
            Self::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Uhoh => "Uh-oh",
            Self::Classic => "Classic",
            Self::Custom => "Custom file",
        }
    }

    /// What plays (msg-sound.ts `msgSoundKind`): a synced "custom" on a device without the file is Uh-oh.
    pub fn of(stored: Option<&str>, has_file: bool) -> Self {
        match stored {
            Some("classic") => Self::Classic,
            Some("custom") if has_file => Self::Custom,
            _ => Self::Uhoh,
        }
    }
}

/// A sound a room effect asks for (today's `playCue` kinds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FxSound {
    /// The rainbow party's fanfare.
    Party,
    /// Chocolate milk: the fanfare, the slurp, the splat.
    Choco,
    BabyOn,
    BabyOff,
    /// A magic word's sound, by its name (`MW_SOUNDS`).
    Magic(String),
}

/// What silences the effects' sounds: the party obeys Deafen and never goes into a take; the rest also the message
/// sound's switch and Do Not Disturb (effects.ts).
#[allow(clippy::fn_params_excessive_bools)] // the four switches effects.ts reads
pub(super) fn fx_allowed(s: &FxSound, message_sound: bool, dnd: bool, deafened: bool, taking: bool) -> bool {
    !deafened && !taking && (*s == FxSound::Party || (message_sound && !dnd))
}

/// A built-in magic word's sound (magic.ts `MAGIC`), by its id.
pub(super) fn magic_sound(id: &str) -> Option<&'static str> {
    Some(match id {
        "rain" => "rain",
        "storm" | "earthquake" => "rumble",
        "snow" | "sun" | "rainbow" | "love" | "space" => "chime",
        "pizza" | "party" | "bubbles" | "taco" | "donut" | "cookie" | "icecream" => "pop",
        "fire" | "rocket" | "coffee" => "whoosh",
        "birthday" => "birthday",
        "money" => "kaching",
        "ghost" => "ghost",
        "disco" => "disco",
        "boom" => "boom",
        "cheers" => "clink",
        "cat" => "meow",
        "dog" => "woof",
        "bees" => "buzz",
        "gg" => "drumroll",
        _ => return None,
    })
}

#[derive(Clone, Copy)]
enum Wave {
    Sine,
    Tri,
    Saw,
}

fn wave(w: Wave, phase: f32) -> f32 {
    match w {
        Wave::Sine => (std::f32::consts::TAU * phase).sin(),
        Wave::Tri => 1.0 - 4.0 * (phase - 0.5).abs(),
        Wave::Saw => 2.0 * phase - 1.0,
    }
}

/// A running oscillator's phase (0 to 1).
struct Osc(f32);

impl Osc {
    fn next(&mut self, w: Wave, freq: f32) -> f32 {
        let v = wave(w, self.0);
        self.0 = (self.0 + freq / RATE as f32).fract();
        v
    }
}

/// Web Audio's ramps: linear from 0 to `peak` over `rise`, then exponential to 0.0001 at `end`.
fn ad(x: f32, rise: f32, peak: f32, end: f32) -> f32 {
    if x < rise {
        peak * x / rise
    } else {
        exp(peak, 0.0001, (x - rise) / (end - rise))
    }
}

/// An exponential ramp from `a` to `b`, `k` of the way (held at `b` after).
fn exp(a: f32, b: f32, k: f32) -> f32 {
    a * (b / a).powf(k.clamp(0.0, 1.0))
}

fn cents(c: f32) -> f32 {
    2f32.powf(c / 1200.0)
}

struct Tone {
    freq: f32,
    to: f32,
    wave: Wave,
    gain: f32,
    len: f32,
    rise: f32,
}

const TONE: Tone = Tone {
    freq: 440.0,
    to: 440.0,
    wave: Wave::Sine,
    gain: 0.1,
    len: 0.3,
    rise: 0.005,
};

/// A glide from `freq` to `to` (cues.ts `tone`).
fn tone(b: &mut Buf, t: f32, o: &Tone) {
    let mut osc = Osc(0.0);
    b.add(t, o.len + 0.05, |x| {
        let f = exp(o.freq, o.to, x / o.len);
        ad(x, o.rise, o.gain, o.len) * osc.next(o.wave, f)
    });
}

struct Hiss {
    freq: f32,
    to: f32,
    q: f32,
    gain: f32,
    len: f32,
    rise: f32,
}

/// A band of noise sweeping from `freq` to `to` (cues.ts `hiss`).
fn hiss(b: &mut Buf, t: f32, h: &Hiss, noise: &mut Noise) {
    let mut f = Biquad::band(h.freq, h.q, b.rate);
    b.add(t, h.len + 0.05, |x| {
        f.tune(exp(h.freq, h.to, x / h.len));
        ad(x, h.rise, h.gain, h.len) * f.run(noise.next())
    });
}

/// One soft brass note: two detuned saws through a low-pass (cues.ts `brass`).
fn brass(b: &mut Buf, t: f32, freq: f32, len: f32, gain: f32) {
    // both from Web Audio's start (a saw at 0, rising): out of phase they'd cancel the note's start
    let (mut lp, mut o1, mut o2) = (Biquad::low(2400.0, 1.0, b.rate), Osc(0.5), Osc(0.5));
    b.add(t, len + 0.2, |x| {
        let v = o1.next(Wave::Saw, freq * cents(-8.0)) + o2.next(Wave::Saw, freq * cents(8.0));
        ad(x, 0.02, gain, len + 0.15) * lp.run(v)
    });
}

/// A thump's shape (cues.ts `thump`'s options).
const fn th(freq: f32, drop: f32, decay: f32, band: f32, q: f32, gain: f32) -> Thump {
    Thump {
        freq,
        drop,
        decay,
        band,
        q,
        gain,
    }
}

/// Ta-ta-ta-taaa: a C major arpeggio on soft brass, ~1.5 s.
fn fanfare(b: &mut Buf, t: f32) {
    for (at, freq, len) in [
        (0.0, 523.25, 0.12),
        (0.13, 659.25, 0.12),
        (0.26, 783.99, 0.12),
        (0.39, 1046.5, 0.9),
    ] {
        brass(b, t + at, freq, len, 0.08);
    }
}

/// Through a straw: noise in a wobbling band-pass sinking as the glass empties, then the last bloops.
fn slurp(b: &mut Buf, t: f32, n: &mut Noise) {
    let mut f = Biquad::band(1300.0, 4.0, b.rate);
    b.add(t, 1.15, |x| {
        let centre = 1300.0 - 600.0 * (x / 1.1).min(1.0);
        f.tune(centre + 400.0 * (std::f32::consts::TAU * 9.0 * x).sin());
        let g = if x < 0.08 {
            0.25 * x / 0.08
        } else if x < 0.9 {
            0.25
        } else {
            exp(0.25, 0.0001, (x - 0.9) / 0.2)
        };
        g * f.run(n.next())
    });
    for (at, freq) in [(1.15, 420.0), (1.27, 330.0), (1.36, 500.0), (1.5, 280.0)] {
        b.thump(t + at, th(freq, 1.6, 0.06, freq * 2.0, 5.0, 0.25), n);
    }
}

fn splat(b: &mut Buf, t: f32, n: &mut Noise) {
    for (at, freq) in [(0.0, 140.0), (0.05, 110.0), (0.11, 170.0)] {
        b.thump(t + at, th(freq, 0.5, 0.12, 700.0, 1.2, 0.35), n);
    }
}

/// A music box: Brahms' lullaby's opening, plinked high.
fn lullaby(b: &mut Buf, t: f32) {
    let notes = [1318.5, 1318.5, 1568.0, 1318.5, 1318.5, 1568.0, 1318.5, 1568.0, 2093.0];
    let at = [0.0, 0.14, 0.28, 0.56, 0.7, 0.84, 1.12, 1.26, 1.4];
    for (freq, at) in notes.into_iter().zip(at) {
        for (mult, peak, len) in [(1.0, 0.09, 0.8), (4.0, 0.02, 0.2)] {
            let o = Tone {
                freq: freq * mult,
                to: freq * mult,
                gain: peak,
                len,
                rise: 0.004,
                ..TONE
            };
            tone(b, t + at, &o);
        }
    }
}

/// A baby's giggle: five quick "he"s, each sliding down.
fn giggle(b: &mut Buf, t: f32) {
    for (i, freq) in [950.0, 900.0, 870.0, 820.0, 760.0].into_iter().enumerate() {
        let mut osc = Osc(0.0);
        b.add(t + i as f32 * 0.11, 0.1, |x| {
            ad(x, 0.01, 0.12, 0.09) * osc.next(Wave::Tri, exp(freq, freq * 0.75, x / 0.08))
        });
    }
}

/// "Waaah": a wobbly saw through an "ah" band-pass, up a little then sinking as it fades.
fn waah(b: &mut Buf, t: f32) {
    let (mut osc, mut f) = (Osc(0.0), Biquad::band(1100.0, 3.0, b.rate));
    b.add(t, 1.25, |x| {
        let base = if x < 0.25 {
            480.0 + 80.0 * x / 0.25
        } else {
            exp(560.0, 330.0, (x - 0.25) / 0.85)
        };
        let v = osc.next(Wave::Saw, base + 18.0 * (std::f32::consts::TAU * 6.0 * x).sin());
        ad(x, 0.12, 0.2, 1.2) * f.run(v)
    });
}

/// A graduation ta-da: a short G chord, then a long C one.
fn tada(b: &mut Buf, t: f32) {
    for freq in [392.0, 493.88, 587.33] {
        brass(b, t, freq, 0.12, 0.05);
    }
    for freq in [523.25, 659.25, 783.99, 1046.5] {
        brass(b, t + 0.16, freq, 1.0, 0.05);
    }
}

/// "Uh-oh", ~350 ms, our own design (msg-sound.ts `uhoh`): two voice-like blips a falling fourth apart.
fn uhoh(b: &mut Buf, t: f32) {
    for (at, f, form, len) in [(0.0, 480.0, 900.0, 0.15), (0.19, 360.0, 560.0, 0.16)] {
        let (mut o1, mut o2, mut bp) = (Osc(0.5), Osc(0.5), Biquad::band(form * 1.15, 4.0, b.rate));
        b.add(t + at, len + 0.02, |x| {
            bp.tune(exp(form * 1.15, form * 0.85, x / len));
            let freq = exp(f * 1.07, f * 0.95, x / 0.09);
            let v = o1.next(Wave::Saw, freq * cents(-7.0)) + o2.next(Wave::Saw, freq * cents(7.0));
            let g = if x < 0.025 {
                x / 0.025
            } else if x < len * 0.55 {
                1.0
            } else {
                exp(1.0, 0.001, (x - len * 0.55) / (len * 0.45))
            };
            0.32 * g * bp.run(v) // today's 0.33 peaks right at −12 dBFS here; its promise is under
        });
    }
}

/// A magic word's sound (cues.ts `MW_SOUNDS`); an unknown name adds nothing.
#[allow(clippy::too_many_lines)] // a table of today's sounds
fn magic(b: &mut Buf, t: f32, name: &str, n: &mut Noise) {
    let tri = |freq, gain, len| Tone {
        freq,
        to: freq,
        wave: Wave::Tri,
        gain,
        len,
        ..TONE
    };
    let h = |freq, to, q, gain, len, rise| Hiss {
        freq,
        to,
        q,
        gain,
        len,
        rise,
    };
    match name {
        "whoosh" => hiss(b, t, &h(300.0, 3200.0, 1.5, 0.35, 1.0, 0.5), n),
        "pop" => {
            for (i, d) in [0.0, 0.11, 0.19, 0.32, 0.4].into_iter().enumerate() {
                let i = i as f32;
                let o = Tone {
                    freq: 500.0 + i * 80.0,
                    to: 1300.0 + i * 120.0,
                    gain: 0.14,
                    len: 0.07,
                    ..TONE
                };
                tone(b, t + d, &o);
            }
        }
        "chime" => {
            for (i, freq) in [1568.0, 2093.0, 2637.0, 3136.0].into_iter().enumerate() {
                tone(b, t + i as f32 * 0.09, &tri(freq, 0.06, 1.3));
            }
        }
        "drumroll" => {
            for i in 0..18 {
                let i = i as f32;
                b.thump(t + i * 0.045, th(190.0, 0.8, 0.05, 2500.0, 2.0, 0.1 + i * 0.012), n);
            }
            b.thump(t + 0.85, th(90.0, 0.5, 0.35, 4000.0, 2.0, 0.6), n);
            hiss(b, t + 0.85, &h(7000.0, 7000.0, 0.7, 0.12, 0.9, 0.005), n); // the cymbal
        }
        "rain" => {
            hiss(b, t, &h(5000.0, 5000.0, 0.4, 0.1, 3.0, 0.6), n);
            for _ in 0..12 {
                let (at, f) = ((n.next() + 1.0) * 1.2, 1200.0 + (n.next() + 1.0) * 800.0);
                let o = Tone {
                    freq: f,
                    to: f,
                    gain: 0.03,
                    len: 0.04,
                    ..TONE
                };
                tone(b, t + at, &o);
            }
        }
        "rumble" => {
            b.thump(t + 0.45, th(55.0, 0.7, 1.2, 200.0, 0.7, 0.8), n);
            hiss(b, t + 0.4, &h(140.0, 50.0, 0.8, 0.9, 2.6, 0.1), n);
        }
        "boom" => {
            b.thump(t, th(70.0, 0.4, 0.9, 300.0, 0.7, 1.0), n);
            hiss(b, t, &h(1500.0, 150.0, 0.6, 0.5, 1.3, 0.01), n);
        }
        "clink" => {
            for (i, freq) in [2900.0, 4300.0, 6100.0].into_iter().enumerate() {
                let i = i as f32;
                tone(b, t + 1.15, &tri(freq, 0.08 / (i + 1.0), 0.6 - i * 0.12));
            }
        }
        "meow" => {
            let up = Tone {
                to: 900.0,
                rise: 0.05,
                ..tri(480.0, 0.1, 0.25)
            };
            tone(b, t + 0.4, &up);
            tone(
                b,
                t + 0.62,
                &Tone {
                    to: 420.0,
                    ..tri(900.0, 0.1, 0.45)
                },
            );
        }
        "woof" => {
            for d in [0.5, 0.78] {
                b.thump(t + d, th(260.0, 0.5, 0.14, 800.0, 1.0, 0.6), n);
                let o = Tone {
                    freq: 420.0,
                    to: 200.0,
                    wave: Wave::Saw,
                    gain: 0.04,
                    len: 0.12,
                    ..TONE
                };
                tone(b, t + d, &o);
            }
        }
        "buzz" => {
            let (mut osc, mut lp) = (Osc(0.0), Biquad::low(1400.0, 1.0, b.rate));
            b.add(t, 2.65, |x| {
                let g = if x < 0.4 {
                    0.035 * x / 0.4
                } else if x < 2.0 {
                    0.035
                } else {
                    exp(0.035, 0.0001, (x - 2.0) / 0.6)
                };
                g * lp.run(osc.next(Wave::Saw, 210.0 + 18.0 * (std::f32::consts::TAU * 23.0 * x).sin()))
            });
        }
        "kaching" => {
            b.thump(t, th(300.0, 0.8, 0.05, 3000.0, 2.0, 0.3), n);
            for (i, freq) in [2637.0, 3520.0].into_iter().enumerate() {
                tone(b, t + 0.08 + i as f32 * 0.05, &tri(freq, 0.08, 0.7));
            }
        }
        "ghost" => {
            let o = Tone {
                freq: 330.0,
                to: 520.0,
                gain: 0.08,
                len: 1.8,
                rise: 0.6,
                ..TONE
            };
            tone(b, t, &o);
        }
        "disco" => {
            for d in [0.0, 0.5, 1.0, 1.5] {
                b.thump(t + d, th(95.0, 0.5, 0.2, 150.0, 2.0, 0.7), n);
                hiss(b, t + d + 0.25, &h(8000.0, 8000.0, 1.0, 0.08, 0.06, 0.003), n);
            }
        }
        // the opening line of "Happy Birthday" (traditional, public domain)
        "birthday" => {
            let notes = [
                (0.0, 392.0),
                (0.27, 392.0),
                (0.36, 440.0),
                (0.72, 392.0),
                (1.08, 523.25),
                (1.44, 493.88),
            ];
            for (i, (at, freq)) in notes.into_iter().enumerate() {
                tone(b, t + 0.3 + at, &tri(freq, 0.1, if i == 5 { 0.8 } else { 0.34 }));
            }
        }
        _ => {}
    }
}

/// Clamps a finished sound into the output's range.
fn done(b: Buf) -> Vec<f32> {
    b.out.into_iter().map(|v| v.clamp(-1.0, 1.0)).collect()
}

/// The message sound: `custom` is the decoded file of your own (played at half, as today); none or empty is Uh-oh.
pub(super) fn message(kind: Kind, custom: Option<&[f32]>) -> Vec<f32> {
    let mut b = Buf::new(RATE);
    match (kind, custom) {
        (Kind::Custom, Some(s)) if !s.is_empty() => return s.iter().map(|v| v * 0.5).collect(),
        (Kind::Classic, _) => {
            b.blip(0.0, 880.0);
            b.blip(0.08, 1320.0);
        }
        _ => uhoh(&mut b, 0.0),
    }
    done(b)
}

/// Every effect's sound set off together, mixed into one (the cue path plays one at a time); a second fanfare waits for
/// the first's, else the two sound as one.
/// `fanfare_at`: seconds from now until a fanfare already playing ends; the next one waits for it (cues.ts, #735),
/// and it comes back as when the last one here ends.
pub(super) fn effects(sounds: &[FxSound], fanfare_at: &mut f32) -> Vec<f32> {
    let (mut b, mut n) = (Buf::new(RATE), Noise(0x2545_f491));
    for s in sounds {
        match s {
            FxSound::Party | FxSound::Choco => {
                let t = *fanfare_at;
                *fanfare_at += 1.3;
                fanfare(&mut b, t);
                if *s == FxSound::Choco {
                    slurp(&mut b, t + 1.2, &mut n);
                    splat(&mut b, t + 2.6, &mut n);
                }
            }
            FxSound::BabyOn => {
                lullaby(&mut b, 0.0);
                giggle(&mut b, 1.5);
            }
            FxSound::BabyOff => {
                waah(&mut b, 0.0);
                tada(&mut b, 1.0);
            }
            FxSound::Magic(name) => magic(&mut b, 0.0, name, &mut n),
        }
    }
    done(b)
}

/// Today's words for a file over [`FILE_MAX`].
fn too_big(len: usize) -> Result<(), String> {
    if len > FILE_MAX {
        return Err(format!(
            "That file is {} KB: pick one under {} KB.",
            len.div_ceil(1024),
            FILE_MAX / 1024
        ));
    }
    Ok(())
}

/// A picked file as the message sound: mono at [`RATE`], or today's words for why not.
pub(super) fn custom_file(bytes: Vec<u8>, ext: Option<&str>) -> Result<Vec<f32>, String> {
    too_big(bytes.len())?;
    let ch = pf_files::decode_48k(bytes, ext).map_err(|e| format!("That file can't be played: {e}."))?;
    let n = ch.first().map_or(0, Vec::len);
    let secs = n as f32 / RATE as f32;
    if secs <= 0.0 || secs > SEC_MAX {
        return Err(format!(
            "That sound is {secs:.1} s: pick one of {SEC_MAX} seconds or less."
        ));
    }
    let k = 1.0 / ch.len() as f32;
    Ok((0..n).map(|i| ch.iter().map(|c| c[i]).sum::<f32>() * k).collect())
}

impl Shell {
    /// Plays mono samples at [`RATE`] once on the cue path (nothing without an engine, and nothing for silence: it
    /// would hold the device and the one cue for nothing).
    pub(super) fn play_sound(&self, samples: &[f32]) {
        if let Some(out) = self.voice_ui.cue_out.as_ref().filter(|_| !samples.is_empty()) {
            out.play(pf_engine::Kind::Cue, &[samples]);
        }
    }

    /// The message sound's choice, as it plays on this device.
    pub(super) fn msg_kind(&self) -> Kind {
        let st = self.notify_ui.core.store();
        Kind::of(st.get(KIND_KEY).as_deref(), st.get(NAME_KEY).is_some())
    }

    /// The file of our own's name, when this device keeps one.
    pub(super) fn msg_file_name(&self) -> Option<String> {
        self.notify_ui.core.store().get(NAME_KEY)
    }

    pub(super) fn set_msg_kind(&mut self, k: Kind) {
        self.notify_ui.core.store().set(KIND_KEY, k.key());
    }

    /// Plays the message sound (also the settings' ▶).
    pub(super) fn message_sound(&mut self) {
        let kind = self.msg_kind();
        if kind == Kind::Custom && self.notify_ui.custom.is_none() {
            // once a run (≤ 200 KB, ≤ 3 s: a few ms); a failure is kept too, so it isn't tried on every message
            let ext = self.msg_file_name().and_then(|n| {
                let p = std::path::Path::new(&n);
                p.extension().and_then(|e| e.to_str()).map(str::to_owned)
            });
            let kept = std::fs::read(self.settings.join(FILE)).map_err(|e| e.to_string());
            self.notify_ui.custom = Some(kept.and_then(|b| custom_file(b, ext.as_deref())).unwrap_or_default());
        }
        self.play_sound(&message(kind, self.notify_ui.custom.as_deref()));
    }

    /// Room effects that fired: their sounds, by the rules, mixed and played.
    pub(super) fn fx_sounds(&mut self, sounds: &[FxSound], cx: &gpui::App) {
        let (msg, dnd, deaf) = (
            self.notify_ui.core.switch(Switch::MessageSound),
            self.people_ui.me.me.status.dnd(),
            self.room.call.deafened,
        );
        let taking = self.jam.read(cx).taking();
        let ok: Vec<FxSound> = sounds
            .iter()
            .filter(|s| fx_allowed(s, msg, dnd, deaf, taking))
            .cloned()
            .collect();
        if ok.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        let wait = self
            .notify_ui
            .fx
            .fanfare_until
            .map_or(0.0, |u| u.saturating_duration_since(now).as_secs_f32());
        let mut at = wait;
        let buf = effects(&ok, &mut at);
        if at > wait {
            self.notify_ui.fx.fanfare_until = Some(now + std::time::Duration::from_secs_f32(at));
        }
        self.play_sound(&buf);
    }

    /// User settings' Choose file…: checks the file, keeps a copy on this device and makes it the message sound.
    pub(super) fn pick_msg_file(cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let ext = path.extension().and_then(|e| e.to_str()).map(str::to_owned);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().chars().take(80).collect::<String>());
            let Ok(keep) = this.read_with(cx, |s, _| s.settings.join(FILE)) else {
                return;
            };
            let read = cx
                .background_executor()
                .spawn(async move {
                    // the size first: a big video picked by mistake is never read
                    too_big(std::fs::metadata(&path).map_err(|e| e.to_string())?.len() as usize)?;
                    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                    let samples = custom_file(bytes.clone(), ext.as_deref())?;
                    Ok::<_, String>((bytes, samples))
                })
                .await;
            this.update(cx, |s, cx| {
                // kept here, with the name, so the last pick to finish wins both (≤ 200 KB: a quick write)
                let kept = read.and_then(|(bytes, samples)| {
                    std::fs::write(&keep, bytes).map_err(|e| format!("The file couldn't be kept: {e}."))?;
                    Ok(samples)
                });
                match kept {
                    Ok(samples) => {
                        s.notify_ui.core.store().set(NAME_KEY, &name.unwrap_or_default());
                        s.notify_ui.custom = Some(samples);
                        s.notify_ui.sound_error = None;
                        s.set_msg_kind(Kind::Custom);
                    }
                    Err(e) => s.notify_ui.sound_error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn peak(s: &[f32]) -> f32 {
        s.iter().fold(0.0f32, |m, x| m.max(x.abs()))
    }

    fn secs(s: &[f32]) -> f32 {
        s.len() as f32 / RATE as f32
    }

    fn mixed(s: &[FxSound]) -> Vec<f32> {
        effects(s, &mut 0.0)
    }

    #[test]
    fn a_fanfare_waits_for_one_still_playing() {
        let mut at = 0.0;
        let first = effects(&[FxSound::Party], &mut at);
        assert!((at - 1.3).abs() < 1e-6, "{at}");
        // the next message, half a second on: its fanfare starts where the first ends
        let mut at = 0.8;
        let next = effects(&[FxSound::Party], &mut at);
        assert!((at - 2.1).abs() < 1e-6, "{at}");
        assert!((secs(&next) - secs(&first) - 0.8).abs() < 0.01, "{}", secs(&next));
        assert!(peak(&next[..(RATE / 2) as usize]) < 1e-6, "silent until then");
        // a sound with no fanfare doesn't move it
        let mut at = 0.4;
        effects(&[FxSound::Magic("pop".into())], &mut at);
        assert!((at - 0.4).abs() < 1e-9);
    }

    #[test]
    fn the_choice_falls_back_to_uh_oh() {
        assert_eq!(Kind::of(None, false), Kind::Uhoh);
        assert_eq!(Kind::of(Some("classic"), false), Kind::Classic);
        assert_eq!(
            Kind::of(Some("custom"), false),
            Kind::Uhoh,
            "a synced custom without the file"
        );
        assert_eq!(Kind::of(Some("custom"), true), Kind::Custom);
        assert_eq!(Kind::of(Some("nope"), true), Kind::Uhoh);
    }

    #[test]
    fn uh_oh_is_short_and_under_minus_12_db() {
        let s = message(Kind::Uhoh, None);
        assert!((0.36..0.4).contains(&secs(&s)), "{}", secs(&s));
        let p = peak(&s);
        assert!(p > 0.02 && p < 0.25, "{p}");
        assert!(peak(&s[s.len() - 240..]) < 0.01, "silent by the end");
        assert_eq!(message(Kind::Uhoh, None), s, "the same every time");
        let c = message(Kind::Classic, None);
        assert!((0.37..0.4).contains(&secs(&c)) && peak(&c) <= 0.25);
        assert_eq!(
            message(Kind::Custom, Some(&[0.8, -0.4])),
            vec![0.4, -0.2],
            "half, as today"
        );
        assert_eq!(message(Kind::Custom, None), s, "a file not read yet: Uh-oh");
        assert_eq!(message(Kind::Custom, Some(&[])), s, "a file that won't decode: Uh-oh");
    }

    #[test]
    fn effects_follow_todays_rules() {
        let magic = FxSound::Magic("pop".into());
        assert!(
            fx_allowed(&FxSound::Party, false, true, false, false),
            "the party obeys only Deafen"
        );
        assert!(!fx_allowed(&FxSound::Party, true, false, true, false));
        assert!(fx_allowed(&magic, true, false, false, false));
        assert!(
            !fx_allowed(&magic, false, false, false, false),
            "the message sound's switch"
        );
        assert!(!fx_allowed(&FxSound::Choco, true, true, false, false), "Do Not Disturb");
        assert!(!fx_allowed(&FxSound::BabyOn, true, false, true, false), "Deafen");
        for s in [&FxSound::Party, &magic, &FxSound::Choco, &FxSound::BabyOff] {
            assert!(!fx_allowed(s, true, false, false, true), "never into a take: {s:?}");
        }
    }

    #[test]
    fn every_magic_word_has_a_sound_and_each_sounds() {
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
            let name = magic_sound(id).unwrap();
            let s = mixed(&[FxSound::Magic(name.into())]);
            assert!(s.iter().all(|v| v.is_finite()), "{name}");
            assert!(peak(&s) > 0.01, "{name} is heard: {}", peak(&s));
            assert!(secs(&s) < 3.2, "{name}: {}", secs(&s));
        }
        assert_eq!(magic_sound("nope"), None);
        assert!(
            mixed(&[FxSound::Magic("nope".into())]).is_empty(),
            "an unknown sound adds nothing"
        );
    }

    #[test]
    fn two_fanfares_play_one_after_the_other() {
        let party = mixed(&[FxSound::Party]);
        assert!((1.4..1.6).contains(&secs(&party)), "{}", secs(&party));
        let both = mixed(&[FxSound::Party, FxSound::Choco]);
        // chocolate milk's fanfare starts 1.3 s in, its splat 2.6 s after that
        assert!((4.0..4.3).contains(&secs(&both)), "{}", secs(&both));
        let at = |t: f32| peak(&both[(t * RATE as f32) as usize..((t + 0.05) * RATE as f32) as usize]);
        assert!(at(1.3) > 0.01, "the second fanfare");
        let choco = mixed(&[FxSound::Choco]);
        assert!((2.7..3.0).contains(&secs(&choco)), "{}", secs(&choco));
        for s in [mixed(&[FxSound::BabyOn]), mixed(&[FxSound::BabyOff])] {
            assert!(
                peak(&s) > 0.02 && peak(&s) <= 1.0 && secs(&s) < 2.5,
                "{} {}",
                peak(&s),
                secs(&s)
            );
        }
    }

    #[test]
    fn a_picked_file_is_checked() {
        let e = custom_file(vec![0; FILE_MAX + 1], Some("mp3")).unwrap_err();
        assert_eq!(e, "That file is 201 KB: pick one under 200 KB.");
        assert!(custom_file(b"not audio".to_vec(), Some("mp3")).is_err());
        // a stereo WAV at `rate`: mono at 48 kHz
        let wav = |secs: u32, rate: u32| {
            let n = rate * secs;
            let mut w = Vec::new();
            w.extend_from_slice(b"RIFF");
            w.extend_from_slice(&(36 + n * 4).to_le_bytes());
            w.extend_from_slice(b"WAVEfmt ");
            w.extend_from_slice(&16u32.to_le_bytes());
            w.extend_from_slice(&1u16.to_le_bytes());
            w.extend_from_slice(&2u16.to_le_bytes());
            w.extend_from_slice(&rate.to_le_bytes());
            w.extend_from_slice(&(rate * 4).to_le_bytes());
            w.extend_from_slice(&4u16.to_le_bytes());
            w.extend_from_slice(&16u16.to_le_bytes());
            w.extend_from_slice(b"data");
            w.extend_from_slice(&(n * 4).to_le_bytes());
            for _ in 0..n {
                w.extend_from_slice(&8192i16.to_le_bytes());
                w.extend_from_slice(&0i16.to_le_bytes());
            }
            w
        };
        let s = custom_file(wav(1, 24_000), Some("wav")).unwrap();
        assert!(s.len().abs_diff(48_000) < 100, "{}", s.len());
        assert!(
            (s[24_000] - 0.125).abs() < 0.01,
            "the two channels averaged: {}",
            s[24_000]
        );
        let long = custom_file(wav(4, 8_000), Some("wav")).unwrap_err();
        assert_eq!(long, "That sound is 4.0 s: pick one of 3 seconds or less.");
    }
}

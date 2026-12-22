//! The built-in synth that bounces a MIDI region to audio (#1134, today's PfSynth): the four General MIDI families
//! `.mid` import maps to (keys, bass, pad, drums), written fresh and kept small. Offline only: a region's notes in,
//! mono 48 kHz samples out, its release ringing into the tail.

use std::f64::consts::TAU;

const RATE: f64 = 48_000.0;
/// The release every bounce leaves room for after the region's end, in samples (the pad's is the longest).
pub const TAIL: f64 = 1.5 * RATE;

fn hz(key: f64) -> f64 {
    440.0 * 2f64.powf((key - 69.0) / 12.0)
}

/// A linear attack, then hold, then an exponential release of `release` samples' time constant after `len`.
fn env(t: f64, len: f64, attack: f64, decay: f64, release: f64) -> f64 {
    let a = (t / attack).min(1.0);
    let held = (-t.min(len) / decay).exp();
    let r = if t > len { (-(t - len) / release).exp() } else { 1.0 };
    a * held * r
}

/// A deterministic white noise (xorshift), −1 to 1.
struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        f64::from(self.0) / f64::from(u32::MAX) * 2.0 - 1.0
    }
}

/// One drum hit of GM `key`, `t` samples in.
fn drum(key: u32, t: f64, noise: &mut Noise) -> f64 {
    let s = t / RATE;
    match key {
        35 | 36 => {
            // kick: a sine falling from 150 to 50 Hz
            let phase = TAU * (50.0 * s + 100.0 * 0.04 * (1.0 - (-s / 0.04).exp()));
            phase.sin() * (-s / 0.25).exp()
        }
        37..=40 => 0.5 * (TAU * 190.0 * s).sin() * (-s / 0.08).exp() + 0.6 * noise.next() * (-s / 0.12).exp(),
        42 | 44 => 0.35 * noise.next() * (-s / 0.03).exp(),
        46 => 0.35 * noise.next() * (-s / 0.2).exp(),
        41 | 43 | 45 | 47 | 48 | 50 => {
            let f = 80.0 + 12.0 * f64::from(key - 41);
            (TAU * f * s).sin() * (-s / 0.2).exp()
        }
        _ => 0.3 * noise.next() * (-s / 0.6).exp(), // cymbals and the rest
    }
}

/// One tone of `kind` at `f` Hz, `t` samples in, held `len`.
fn tone(kind: &str, f: f64, t: f64, len: f64) -> f64 {
    let s = t / RATE;
    match kind {
        "bass" => {
            let v = (TAU * f * s).sin() + 0.3 * (TAU * 2.0 * f * s).sin();
            0.7 * v * env(t, len, 0.005 * RATE, 1.5 * RATE, 0.05 * RATE)
        }
        "pad" => {
            let v: f64 = [0.997, 1.0, 1.003].iter().map(|d| saw(f * d * s)).sum::<f64>() / 3.0;
            0.4 * v * env(t, len, 0.3 * RATE, 1e9, 0.3 * RATE)
        }
        _ => {
            // keys: a decaying sine with a little bell on top
            let v = (TAU * f * s).sin() + 0.25 * (TAU * 3.0 * f * s).sin() * (-s / 0.3).exp();
            0.5 * v * env(t, len, 0.002 * RATE, 1.2 * RATE, 0.15 * RATE)
        }
    }
}

/// A band-limited-enough saw: its first 8 harmonics.
fn saw(cycles: f64) -> f64 {
    (1..=8)
        .map(|k| (TAU * f64::from(k) * cycles).sin() / f64::from(k))
        .sum::<f64>()
        * 0.55
}

/// `notes` (`[on, length, key, velocity, …]` in samples from the region's start, as `pass::render_notes` gives
/// them) rendered with `kind`'s sound into `frames` samples.
#[must_use]
pub fn render(notes: &[f64], kind: &str, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f64; frames];
    let mut noise = Noise(0x9E37_79B9);
    for q in notes.as_chunks::<4>().0 {
        let (on, len, key, vel) = (q[0].max(0.0), q[1].max(1.0), q[2], q[3] / 127.0);
        let ring = if kind == "drums" { RATE } else { len + TAIL };
        let from = on as usize;
        let to = (on + ring).min(frames as f64) as usize;
        for (i, x) in out.iter_mut().enumerate().take(to).skip(from) {
            let t = (i - from) as f64;
            *x += vel
                * if kind == "drums" {
                    drum(key as u32, t, &mut noise)
                } else {
                    tone(kind, hz(key), t, len)
                };
        }
    }
    // a soft clip, so a chord never wraps
    out.iter().map(|&x| (x * 0.6).tanh() as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::render;

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn each_sound_plays_its_notes_and_is_silent_elsewhere() {
        for kind in ["keys", "bass", "pad", "drums"] {
            let notes = [4_800.0, 24_000.0, 36.0, 100.0];
            let out = render(&notes, kind, 96_000);
            assert!(
                out[..4_800].iter().all(|&s| s == 0.0),
                "{kind}: nothing before its note"
            );
            assert!(rms(&out[4_800..14_400]) > 0.02, "{kind}: its note sounds");
            assert!(out.iter().all(|s| s.abs() < 1.0), "{kind}: never past full scale");
        }
        let keys = render(&[0.0, 4_800.0, 60.0, 100.0], "keys", 96_000);
        assert!(rms(&keys[90_000..]) < 1e-3, "the release dies away");
        assert_eq!(render(&[], "pad", 10), vec![0.0; 10]);
    }
}

#[cfg(test)]
mod jobs {
    use serde_json::json;

    use crate::jam::pass::{bounce_job, bounce_jobs};

    #[test]
    fn my_unbounced_regions_are_due_once_per_version() {
        let song = |v: u32| {
            json!({ "id": "s", "bpm": 120, "tracks": [
                { "id": 1, "name": "Keys", "sound": {"kind": "keys"}, "clips": [
                    { "id": 10, "by": "me", "start": 0, "length": 48000, "v": v, "notes": [0, 480, 60, 100] },
                    { "id": 11, "by": "bob", "start": 0, "length": 48000, "v": 1, "notes": [0, 480, 62, 100] },
                ]},
                { "id": 2, "name": "Synth", "sound": {"kind": "plugin"}, "clips": [
                    { "id": 20, "by": "me", "start": 0, "length": 48000, "v": 1, "notes": [0, 480, 60, 100] },
                ]},
            ]})
        };
        let jobs = bounce_jobs(None, &song(1), "me");
        assert_eq!(jobs.len(), 2, "{jobs:?}");
        assert_eq!((jobs[1].clip.clone(), jobs[1].kind.as_str()), (json!(20), "plugin"));
        assert_eq!((jobs[0].clip.clone(), jobs[0].kind.as_str()), (json!(10), "keys"));
        assert_eq!(jobs[0].notes, vec![0.0, 24_000.0, 60.0, 100.0], "a quarter at 120 bpm");
        assert!(
            bounce_jobs(Some(&song(1)), &song(1), "me").is_empty(),
            "unchanged: nothing"
        );
        assert_eq!(bounce_jobs(Some(&song(1)), &song(2), "me").len(), 1, "an edit: again");
        assert_eq!(
            bounce_job(&song(1), &json!(11)).map(|j| j.v),
            Some(1.0),
            "Bounce now: bob's too"
        );
    }

    /// #1387: a region just made, and one whose notes were all deleted.
    #[test]
    fn an_empty_region_is_bounced_only_over_an_old_bounce_and_by_no_plug_in() {
        for kind in ["keys", "plugin"] {
            let song = |notes: serde_json::Value, blob: serde_json::Value| {
                json!({ "id": "s", "bpm": 120, "tracks": [{ "id": 1, "name": "T", "sound": {"kind": kind}, "clips": [
                    { "id": 10, "by": "me", "start": 0, "length": 96000, "v": 1, "stale": true, "blob": blob, "notes": notes },
                ]}]})
            };
            let made = song(json!([]), json!(null));
            assert_eq!(bounce_jobs(None, &made, "me"), []);
            assert_eq!(bounce_job(&made, &json!(10)), None, "no Bounce now either");
            let drawn = song(json!([0, 480, 60, 100]), json!(null));
            assert_eq!(bounce_jobs(None, &drawn, "me")[0].kind, kind);
            let cleared = &bounce_jobs(None, &song(json!([]), json!("old")), "me")[0];
            assert_eq!((cleared.kind.as_str(), cleared.notes.len()), ("keys", 0));
        }
    }
}

//! The offline mixdown of a song for Export, as today's `renderer/jam-export.ts` mixdown renders it in an
//! `OfflineAudioContext`: each track's clips (gain and fades as `levelPoints` ramps) summed into the track's gain (a mono
//! track down-mixes each clip to (L + R) / 2), times the track's gain, then its pan as a balance, summed in f32.
// shortcut: no track EQ yet (a flat EQ passes audio as is); upgrade: run pf-dsp's EQ per track once it exists.

use crate::Error;

/// The jam room's sample rate: every position here is in samples at it.
pub const RATE: u32 = 48_000;
/// main's cap on an Export (export-file.js MAX): 30 minutes.
pub const MAX: u64 = RATE as u64 * 60 * 30;

/// A piece of a track that plays (jam-pass.ts `playable`'s `Played`), with its decoded audio at [`RATE`].
pub struct MixClip<'a> {
    /// 1 (played on both sides) or 2 channels.
    pub audio: &'a [Vec<f32>],
    /// Where it starts on the timeline, in samples.
    pub start: u64,
    /// Where in `audio` it starts, in samples.
    pub in_: u64,
    /// How long it plays, in samples (cut at the audio's end).
    pub length: u64,
    /// Linear gain.
    pub gain: f64,
    /// Linear fade-in from its start, in samples.
    pub fade_in: u64,
    /// Linear fade-out to its end, in samples.
    pub fade_out: u64,
}

/// A track that plays (muted and unsoloed ones left out by the caller), with its clips.
pub struct MixTrack<'a> {
    /// Linear gain.
    pub gain: f64,
    /// -1 (left) to 1 (right), as a balance: centre is unity on both sides.
    pub pan: f64,
    /// Mono tracks down-mix their clips.
    pub stereo: bool,
    /// The pieces it plays.
    pub clips: Vec<MixClip<'a>>,
}

/// The song from sample `from` to `to` (at least 1 sample, at most 30 minutes) as [left, right].
pub fn mixdown(tracks: &[MixTrack<'_>], from: u64, to: u64) -> Result<[Vec<f32>; 2], Error> {
    let span = to.saturating_sub(from).max(1);
    let n = usize::try_from(span)
        .ok()
        .filter(|_| span <= MAX)
        .ok_or(Error::Unsupported("mixdown over 30 minutes"))?;
    let mut out = [vec![0f32; n], vec![0f32; n]];
    let mut acc = [vec![0f32; n], vec![0f32; n]];
    for t in tracks {
        for a in &mut acc {
            a.fill(0.0);
        }
        let mut heard = false;
        for c in &t.clips {
            heard |= clip_into(c, t.stereo, from, to, &mut acc)?;
        }
        if !heard {
            continue;
        }
        let g = t.gain as f32;
        let bal = [(1.0 - t.pan).min(1.0) as f32, (1.0 + t.pan).min(1.0) as f32];
        for (ch, o) in out.iter_mut().enumerate() {
            let src = &acc[if t.stereo { ch } else { 0 }];
            for (o, x) in o.iter_mut().zip(src) {
                *o += x * g * bal[ch];
            }
        }
    }
    Ok(out)
}

/// Adds clip `c` (cut to its audio's end) into a track's input `acc` (only `acc[0]` for a mono track); false if
/// nothing of it is in [from, to).
fn clip_into(c: &MixClip<'_>, stereo: bool, from: u64, to: u64, acc: &mut [Vec<f32>; 2]) -> Result<bool, Error> {
    let Some(frames) = c.audio.iter().map(Vec::len).min() else {
        return Ok(false);
    };
    let length = c.length.min((frames as u64).saturating_sub(c.in_));
    let end = c
        .start
        .checked_add(length)
        .ok_or(Error::Unsupported("clip past the timeline's end"))?;
    let (a, b) = (c.start.max(from), end.min(to));
    if b <= a {
        return Ok(false);
    }
    let pts = level_points(c, end, a);
    let [l, r] = acc;
    for s in a..b {
        let g = ramp(&pts, s) as f32;
        let (k, i) = ((s - from) as usize, (c.in_ + (s - c.start)) as usize);
        let x0 = c.audio[0][i] * g;
        match (stereo, c.audio.get(1).map(|x| x[i] * g)) {
            (true, x1) => {
                l[k] += x0;
                r[k] += x1.unwrap_or(x0);
            }
            (false, None) => l[k] += x0,
            (false, Some(x1)) => {
                // Web Audio's speakers down-mix, accumulated a side at a time
                l[k] += 0.5 * x0;
                l[k] += 0.5 * x1;
            }
        }
    }
    Ok(true)
}

/// jam-pass.ts `levelPoints`: the clip's level from sample `a` on as (sample, level) points, straight lines between,
/// sorted as Web Audio's timeline sorts them, and none past `end` (a fade longer than a cut clip).
fn level_points(c: &MixClip<'_>, end: u64, a: u64) -> Vec<(u64, f64)> {
    let level = |s: u64| {
        let (u, r) = (s - c.start, end.saturating_sub(s));
        c.gain
            * if u < c.fade_in {
                u as f64 / c.fade_in as f64
            } else {
                1.0
            }
            * if r < c.fade_out {
                r as f64 / c.fade_out as f64
            } else {
                1.0
            }
    };
    let mut at = vec![c.start.saturating_add(c.fade_in), end.saturating_sub(c.fade_out), end];
    at.retain(|&s| a < s && s <= end);
    at.sort_unstable();
    at.dedup();
    at.insert(0, a);
    at.into_iter().map(|s| (s, level(s))).collect()
}

/// The level at sample `s` (at or after the first point): Web Audio's setValueAtTime then linearRampToValueAtTime.
fn ramp(pts: &[(u64, f64)], s: u64) -> f64 {
    let mut i = 0;
    while i + 1 < pts.len() && pts[i + 1].0 <= s {
        i += 1;
    }
    match pts.get(i + 1) {
        Some(&(s1, v1)) => {
            let (s0, v0) = pts[i];
            v0 + (v1 - v0) * (s - s0) as f64 / (s1 - s0) as f64
        }
        None => pts[i].1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_clip(audio: &[Vec<f32>], length: u64, fade_in: u64, fade_out: u64, to: u64) -> Vec<f32> {
        let clip = MixClip {
            audio,
            start: 0,
            in_: 0,
            length,
            gain: 1.0,
            fade_in,
            fade_out,
        };
        let track = MixTrack {
            gain: 1.0,
            pan: 0.0,
            stereo: true,
            clips: vec![clip],
        };
        let [l, _] = mixdown(&[track], 0, to).unwrap();
        l
    }

    #[test]
    fn a_fade_in_past_a_short_file_stays_a_line() {
        // 4800 long with a 2000 fade-in, but the file is 1000: was -inf (r / 0 at a point past the end)
        let l = one_clip(&[vec![1.0; 1000]], 4800, 2000, 0, 1200);
        for (s, &x) in l.iter().enumerate() {
            let want = if s < 1000 { s as f32 / 2000.0 } else { 0.0 };
            assert!((x - want).abs() < 1e-6, "{s}: {x} vs {want}");
        }
    }

    #[test]
    fn overlapping_fades_after_the_cut_end_ramp_without_a_jump() {
        // 96000 long with 48000 fades, cut to a 57600 file: points 48000 then 9600 out of order made a 0.2 -> 0.04 jump
        let l = one_clip(&[vec![1.0; 57_600]], 96_000, 48_000, 48_000, 57_600);
        assert!(l.windows(2).all(|w| (w[1] - w[0]).abs() < 1e-4));
        assert!((l[9600] - 0.2).abs() < 1e-6 && (l[48_000] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn refuses_what_it_cant_hold() {
        assert!(mixdown(&[], 0, MAX + 1).is_err() && mixdown(&[], 1, u64::MAX).is_err());
        let audio = [vec![1.0; 10]];
        let clip = MixClip {
            audio: &audio,
            start: u64::MAX - 5,
            in_: 0,
            length: 10,
            gain: 1.0,
            fade_in: 0,
            fade_out: 0,
        };
        let track = MixTrack {
            gain: 1.0,
            pan: 0.0,
            stereo: true,
            clips: vec![clip],
        };
        assert!(mixdown(&[track], 0, 10).is_err());
    }
}

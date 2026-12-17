//! The offline mixdown of a song for Export, as today's `renderer/jam-export.ts` mixdown renders it in an
//! `OfflineAudioContext`: each track's clips (gain and fades as `levelPoints` ramps) summed into the track's gain (a mono
//! track down-mixes each clip to (L + R) / 2), times the track's gain, then its pan as a balance, summed in f32.
// shortcut: no track EQ yet (a flat EQ passes audio as is); upgrade: run pf-dsp's EQ per track once it exists.

/// The jam room's sample rate: every position here is in samples at it.
pub const RATE: u32 = 48_000;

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

/// The song from sample `from` to `to` (at least 1 sample) as [left, right].
pub fn mixdown(tracks: &[MixTrack<'_>], from: u64, to: u64) -> [Vec<f32>; 2] {
    let n = to.saturating_sub(from).max(1) as usize;
    let mut out = [vec![0f32; n], vec![0f32; n]];
    let mut acc = [vec![0f32; n], vec![0f32; n]];
    for t in tracks {
        for a in &mut acc {
            a.fill(0.0);
        }
        let mut heard = false;
        for c in &t.clips {
            heard |= clip_into(c, t.stereo, from, to, &mut acc);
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
    out
}

/// Adds clip `c` (cut to its audio's end) into a track's input `acc` (only `acc[0]` for a mono track); false if
/// nothing of it is in [from, to).
fn clip_into(c: &MixClip<'_>, stereo: bool, from: u64, to: u64, acc: &mut [Vec<f32>; 2]) -> bool {
    let Some(frames) = c.audio.iter().map(Vec::len).min() else {
        return false;
    };
    let length = c.length.min((frames as u64).saturating_sub(c.in_));
    let (a, b) = (c.start.max(from), (c.start + length).min(to));
    if b <= a {
        return false;
    }
    let pts = level_points(c, length, a);
    let [l, r] = acc;
    for s in a..b {
        let g = ramp(&pts, s) as f32;
        let (k, i) = ((s - from) as usize, (c.in_ + s - c.start) as usize);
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
    true
}

/// jam-pass.ts `levelPoints`: the clip's level from sample `a` on as (sample, level) points, straight lines between.
fn level_points(c: &MixClip<'_>, length: u64, a: u64) -> Vec<(i64, f64)> {
    let (start, end) = (c.start as i64, (c.start + length) as i64);
    let (fade_in, fade_out) = (c.fade_in as i64, c.fade_out as i64);
    let level = |s: i64| {
        let (u, r) = (s - start, end - s);
        c.gain
            * if u < fade_in { u as f64 / fade_in as f64 } else { 1.0 }
            * if r < fade_out { r as f64 / fade_out as f64 } else { 1.0 }
    };
    let a = a as i64;
    let mut at: Vec<i64> = vec![a];
    for s in [start + fade_in, end - fade_out, end] {
        if s > a && !at.contains(&s) {
            at.push(s);
        }
    }
    at.into_iter().map(|s| (s, level(s))).collect()
}

/// The level at sample `s` (at or after the first point): Web Audio's setValueAtTime then linearRampToValueAtTime.
fn ramp(pts: &[(i64, f64)], s: u64) -> f64 {
    let s = s as i64;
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

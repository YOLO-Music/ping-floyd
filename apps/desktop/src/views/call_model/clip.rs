//! The clip buffer (#1011, today's clip.ts and clip-ring.ts): the last few minutes of each person in our call, kept on
//! this computer only, 16-bit mono at 48 kHz (5.76 MB a minute a person). Nobody is recorded without knowing: no ring
//! fills until the roster shows our "● clip buffer on" to everyone, and the buffer turns off when it can't.
//! Pure: the call's audio taps feed `Ring::put`; Clip that lines the rings up (`align`) and saves them (`wav16`).

/// The rate the rings keep.
pub const RATE: u32 = 48_000;
/// The most rings at once (us and five friends): at 5 min, ~173 MB.
pub const STREAMS: usize = 6;
/// How long the roster has to show our clip before the buffer gives up.
pub const CONFIRM_MS: u64 = 5_000;

/// One person's ring: the last `capacity` samples of their tracks summed to mono, as 16-bit.
#[derive(Debug, Clone)]
pub struct Ring {
    pcm: Vec<i16>,
    /// The next write.
    w: usize,
    filled: usize,
    /// The clock frame just after the newest sample, so rings made at different times line up.
    end: u64,
}

/// A ring's answer: its last samples, oldest first, and the frame just after the newest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Take {
    pub end: u64,
    pub pcm: Vec<i16>,
}

impl Ring {
    /// A ring of `minutes` at [`RATE`].
    #[must_use]
    pub fn new(minutes: u32) -> Self {
        Self::with_capacity(minutes as usize * 60 * RATE as usize)
    }

    fn with_capacity(n: usize) -> Self {
        Self {
            pcm: vec![0; n.max(1)],
            w: 0,
            filled: 0,
            end: 0,
        }
    }

    /// A block of 1–2 channels ending at clock frame `end`, as `(L + R) / 2` clamped; no channels keeps time with
    /// silence (their track went).
    pub fn put(&mut self, chans: &[&[f32]], frames: usize, end: u64) {
        for i in 0..frames {
            let v = match chans {
                [l] => l[i],
                [l, r, ..] => f32::midpoint(l[i], r[i]),
                [] => 0.0,
            };
            self.pcm[self.w] = (v.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            self.w = (self.w + 1) % self.pcm.len();
        }
        self.filled = (self.filled + frames).min(self.pcm.len());
        self.end = end;
    }

    /// The last `n` samples it has (fewer when it hasn't filled yet), oldest first.
    #[must_use]
    pub fn last(&self, n: usize) -> Take {
        let n = n.min(self.filled);
        let len = self.pcm.len();
        let from = (self.w + len - n) % len;
        let pcm = (0..n).map(|i| self.pcm[(from + i) % len]).collect();
        Take { end: self.end, pcm }
    }
}

/// Rings' takes as one window: ending at the earliest end, as long as the longest and at most `frames`; a shorter one
/// (a friend who joined later) is padded with silence at the start, so every track starts at the same instant.
#[must_use]
pub fn align(takes: &[Take], frames: usize) -> Vec<Vec<i16>> {
    let Some(end) = takes.iter().map(|t| t.end).min() else {
        return Vec::new();
    };
    let upto: Vec<&[i16]> = takes
        .iter()
        .map(|t| {
            let extra = usize::try_from(t.end - end).unwrap_or(usize::MAX);
            &t.pcm[..t.pcm.len().saturating_sub(extra)]
        })
        .collect();
    let length = upto.iter().map(|u| u.len()).max().unwrap_or(0).min(frames);
    upto.iter()
        .map(|u| {
            let take = &u[u.len().saturating_sub(length)..];
            let mut out = vec![0; length - take.len()];
            out.extend_from_slice(take);
            out
        })
        .collect()
}

/// A 16-bit mono WAV of the samples.
#[must_use]
pub fn wav16(pcm: &[i16], rate: u32) -> Vec<u8> {
    let bytes = u32::try_from(pcm.len() * 2).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(44 + pcm.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Where our clip buffer stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipState {
    Off,
    /// Turned on; waiting for the roster to show it to everyone. Nothing is kept yet.
    Asking,
    /// Everyone sees it: the rings fill.
    Recording,
    /// The room's server never showed it: off, and say why.
    Refused,
    /// The roster showed it, then dropped it: off at once (today's "The room stopped showing your clip buffer").
    Stopped,
}

/// The clip buffer's state: `on` is our switch (turned on at `since_ms`), `shown` whether the roster shows our clip
/// now, `was_shown` whether it has since we turned it on.
#[must_use]
pub fn clip_state(on: bool, since_ms: u64, shown: bool, was_shown: bool, now_ms: u64) -> ClipState {
    match (on, shown) {
        (false, _) => ClipState::Off,
        (true, true) => ClipState::Recording,
        (true, false) if was_shown => ClipState::Stopped,
        (true, false) if now_ms.saturating_sub(since_ms) > CONFIRM_MS => ClipState::Refused,
        (true, false) => ClipState::Asking,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_keeps_the_last_samples_as_16_bit_mono() {
        let mut r = Ring::with_capacity(4);
        r.put(&[&[0.5, 2.0, -2.0]], 3, 3);
        assert_eq!(r.last(10).pcm, [16384, 32767, -32767], "clamped, only what it has");
        r.put(&[&[1.0, 0.0], &[0.0, 0.0]], 2, 5);
        assert_eq!(
            r.last(4),
            Take {
                end: 5,
                pcm: vec![32767, -32767, 16384, 0]
            }
        );
        r.put(&[], 1, 6);
        assert_eq!(r.last(2).pcm, [0, 0], "no input keeps time with silence");
        assert_eq!(Ring::new(1).pcm.len(), 2_880_000);
    }

    #[test]
    fn takes_line_up_on_the_clock() {
        let a = Take {
            end: 10,
            pcm: vec![1, 2, 3, 4],
        };
        let late = Take {
            end: 11,
            pcm: vec![7, 8, 9],
        }; // asked a frame later: one more sample
        assert_eq!(align(&[a.clone(), late], 10), [vec![1, 2, 3, 4], vec![0, 0, 7, 8]]);
        assert_eq!(align(&[a], 2), [vec![3, 4]], "at most the length asked");
        assert_eq!(align(&[], 5), Vec::<Vec<i16>>::new());
    }

    #[test]
    fn the_wav_header_is_right() {
        let w = wav16(&[1, -1], 48_000);
        assert_eq!(w.len(), 48);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes([w[4], w[5], w[6], w[7]]), 40);
        assert_eq!(u32::from_le_bytes([w[24], w[25], w[26], w[27]]), 48_000);
        assert_eq!(&w[44..], [1, 0, 0xff, 0xff]);
    }

    #[test]
    fn nothing_is_kept_until_everyone_can_see_it() {
        assert_eq!(clip_state(false, 0, true, true, 0), ClipState::Off);
        assert_eq!(clip_state(true, 1_000, false, false, 3_000), ClipState::Asking);
        assert_eq!(clip_state(true, 1_000, true, false, 3_000), ClipState::Recording);
        assert_eq!(clip_state(true, 1_000, false, false, 7_000), ClipState::Refused);
        assert_eq!(
            clip_state(true, 1_000, false, true, 2_000),
            ClipState::Stopped,
            "dropped: off at once"
        );
    }
}

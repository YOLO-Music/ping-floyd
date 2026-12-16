//! Deinterleaved audio blocks, borrowed from buffers allocated before the stream starts.

/// One block of deinterleaved audio: `channels` planes of `frames` samples, back to back.
///
/// Borrowed, never owned, so building one on the audio thread allocates nothing (ADR-032).
#[derive(Debug)]
pub struct Planar<'a> {
    data: &'a mut [f32],
    frames: usize,
}

impl<'a> Planar<'a> {
    /// Wraps `data` as planes of `frames` samples. `None` if `frames` is 0 or doesn't divide `data`.
    #[must_use]
    pub fn try_new(data: &'a mut [f32], frames: usize) -> Option<Self> {
        (frames > 0 && data.len().is_multiple_of(frames)).then_some(Self { data, frames })
    }

    /// Samples per channel in this block.
    #[must_use]
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// How many channels the block holds.
    #[must_use]
    pub fn channels(&self) -> usize {
        self.data.len() / self.frames
    }

    /// Channel `i`'s samples, or `None` past the last channel.
    #[must_use]
    pub fn channel(&self, i: usize) -> Option<&[f32]> {
        self.data.get(i * self.frames..(i + 1) * self.frames)
    }

    /// Channel `i`'s samples, writable, or `None` past the last channel.
    pub fn channel_mut(&mut self, i: usize) -> Option<&mut [f32]> {
        self.data.get_mut(i * self.frames..(i + 1) * self.frames)
    }

    /// Every channel in order, writable.
    pub fn channels_mut(&mut self) -> impl Iterator<Item = &mut [f32]> {
        self.data.chunks_exact_mut(self.frames)
    }

    /// Sets every sample to 0.
    pub fn silence(&mut self) {
        self.data.fill(0.0);
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point of these tests
mod tests {
    use super::Planar;

    #[test]
    fn planes_are_back_to_back() {
        let mut data = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let mut p = Planar::try_new(&mut data, 3).unwrap();
        assert_eq!((p.channels(), p.frames()), (2, 3));
        assert_eq!(p.channel(1), Some(&[4.0, 5.0, 6.0][..]));
        assert_eq!(p.channel(2), None);
        p.channel_mut(0).unwrap()[0] = 9.0;
        assert_eq!(p.channels_mut().count(), 2);
        assert_eq!(data[0], 9.0);
    }

    #[test]
    fn rejects_ragged_or_empty() {
        assert!(Planar::try_new(&mut [0.0; 5], 2).is_none());
        assert!(Planar::try_new(&mut [0.0; 4], 0).is_none());
    }
}

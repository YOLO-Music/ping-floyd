//! What can sit in a strip's insert slot (ADR-030).

use crate::Planar;

/// A processor in an insert slot: one of our built-in effects, or a hosted plug-in wired in by
/// `pf-desktop` (`pf-plugins` depends on nothing of ours, ADR-020). Called on the audio thread,
/// so ADR-032's rules apply to every method.
pub trait Insert: Send {
    /// Processes one block in place, of any size up to [`crate::MAX_BLOCK`] frames.
    fn process(&mut self, audio: &mut Planar<'_>);

    /// Frames of delay this insert adds, for the strip's latency compensation. Called every block on the
    /// audio thread, so it returns a cached value: a plug-in adapter keeps the plug-in's latency in a field
    /// (an atomic, say) that it updates off the audio thread when the plug-in reports a change.
    fn latency_frames(&self) -> usize {
        0
    }

    /// Bypasses or restores the insert, as a plug-in's soft bypass: the engine still calls
    /// [`process`](Self::process) every block, and a bypassed insert passes its input through delayed by
    /// [`latency_frames`](Self::latency_frames) and lets its tails die out, so bypassing never moves the
    /// strip's timing or leaves a stale tail for later.
    fn set_bypass(&mut self, on: bool);

    /// Clears tails and delay lines without allocating, e.g. after a transport jump.
    fn reset(&mut self) {}
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point of these tests
mod tests {
    use super::Insert;
    use crate::Planar;

    struct Gain(f32);
    impl Insert for Gain {
        fn process(&mut self, audio: &mut Planar<'_>) {
            audio.channels_mut().flatten().for_each(|s| *s *= self.0);
        }
        fn set_bypass(&mut self, _: bool) {}
    }

    #[test]
    fn an_insert_processes_in_place_without_allocating() {
        let mut data = [1.0_f32; 256];
        let mut insert: Box<dyn Insert> = Box::new(Gain(0.5));
        let mut audio = Planar::try_new(&mut data, 128).unwrap();
        assert_no_alloc::assert_no_alloc(|| insert.process(&mut audio));
        assert_eq!(insert.latency_frames(), 0);
        assert!(data.iter().all(|&s| s == 0.5));
    }
}

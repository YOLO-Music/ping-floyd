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

/// Our own DSP in a slot (ADR-020: `pf-dsp` can't name this trait, so the glue lives here). The first two planes
/// are left and right; a mono block runs as one side. No latency, so bypassing never moves the strip's timing.
impl<K: pf_dsp::Kernel> Insert for pf_dsp::Fx<K> {
    fn process(&mut self, audio: &mut Planar<'_>) {
        let mut planes = audio.channels_mut();
        if let Some(left) = planes.next() {
            pf_dsp::Fx::process(self, left, planes.next());
        }
    }

    fn set_bypass(&mut self, on: bool) {
        pf_dsp::Fx::set_bypass(self, on);
    }

    fn reset(&mut self) {
        pf_dsp::Fx::reset(self);
    }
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

    #[test]
    fn a_pf_dsp_processor_is_an_insert_whose_bypass_keeps_the_timing() {
        let params = pf_dsp::ProtectParams::default();
        let mut fx: Box<dyn Insert> = Box::new(pf_dsp::Fx::new(pf_dsp::Protect::new(48_000.0, params)));
        // +6 dBFS on the left, half that on the right: Protect lands the louder side on the ceiling, stereo linked
        let mut data = [[2.0_f32; 64], [1.0; 64]].concat();
        let mut audio = Planar::try_new(&mut data, 64).unwrap();
        assert_no_alloc::assert_no_alloc(|| fx.process(&mut audio));
        assert_eq!((data[0], data[64]), (1.0, 0.5), "the first two planes are L and R");

        // bypassed: after the 5 ms crossfade the dry input comes out sample for sample, never shifted
        fx.set_bypass(true);
        fx.reset();
        let ramp: Vec<f32> = (0..512).map(|i| (i as f32 / 512.0) * 4.0 - 2.0).collect();
        let mut block = [ramp.clone(), ramp.clone()].concat();
        let mut audio = Planar::try_new(&mut block, 512).unwrap();
        assert_no_alloc::assert_no_alloc(|| fx.process(&mut audio));
        assert_eq!(fx.latency_frames(), 0);
        assert_eq!(block[240..512], ramp[240..], "dry and on time once faded");

        let mut mono = [3.0_f32; 16];
        let mut audio = Planar::try_new(&mut mono, 16).unwrap();
        fx.set_bypass(false);
        assert_no_alloc::assert_no_alloc(|| fx.process(&mut audio)); // one plane: runs as one side, no panic
        assert!(mono.iter().all(|s| s.is_finite()));
    }
}

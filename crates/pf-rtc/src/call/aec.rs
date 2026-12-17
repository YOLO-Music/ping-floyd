//! Voice mode's echo cancelling: AEC3 through libwebrtc's standalone APM, with our own output as the reference
//! (ADR-014: `NativeAudioSource` skips WebRTC's voice processing, so the source's own option does nothing).

use libwebrtc::native::apm::AudioProcessingModule;

use crate::Source;
use crate::frame::{SAMPLES, pop_frame};

const RATE: i32 = 48_000;
const STEREO: i32 = 2;

pub(crate) struct Aec {
    apm: AudioProcessingModule,
    reference: Option<Box<dyn Source>>,
    far: [i16; SAMPLES],
}

impl Aec {
    /// `reference`: what the engine plays, 48 kHz interleaved stereo; without it nothing is cancelled.
    pub(crate) fn new(reference: Option<Box<dyn Source>>) -> Self {
        Self {
            apm: AudioProcessingModule::new(true, false, true, false),
            reference,
            far: [0; SAMPLES],
        }
    }

    /// Takes in everything the engine played since the last tick, whether or not a voice frame came, so a
    /// start-up backlog or a starved voice bus never leaves the reference running ahead (AEC3's delay range is
    /// limited). Off (music mode) it only drains, so turning it on starts from what plays now.
    pub(crate) fn render(&mut self, on: bool) {
        let Some(reference) = self.reference.as_mut() else {
            return;
        };
        while pop_frame(&mut **reference, &mut self.far) {
            if on {
                let _ = self.apm.process_reverse_stream(&mut self.far, RATE, STEREO);
            }
        }
    }

    /// Cancels our output's echo from one 10 ms frame of what we send.
    pub(crate) fn process(&mut self, near: &mut [i16; SAMPLES], on: bool) {
        if on {
            let _ = self.apm.process_stream(near, RATE, STEREO);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Aec;
    use crate::frame::{SAMPLES, to_i16};

    fn energy(x: &[i16]) -> f64 {
        x.iter().map(|&s| f64::from(s).powi(2)).sum()
    }

    /// Spike M0a's offline check: speech-band noise played and heard back 30 ms later at −6 dB.
    #[test]
    fn cancels_a_delayed_echo_of_our_output() {
        let (mut push, reference) = rtrb::RingBuffer::new(SAMPLES * 8);
        let mut aec = Aec::new(Some(Box::new(reference)));
        let delay = 1440;
        let mut played = vec![0f32; delay + SAMPLES / 2];
        let (mut seed, mut lp) = (1u32, 0f32);
        let (mut before, mut after) = (0.0, 0.0);
        for i in 0..600 {
            played.drain(..SAMPLES / 2);
            let mut far = [0f32; SAMPLES];
            for f in far.chunks_mut(2) {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                lp += 0.3 * ((seed >> 9) as f32 / (1 << 23) as f32 * 2.0 - 1.0 - lp);
                f.fill(lp * 0.5);
                played.push(lp * 0.5);
            }
            for s in far {
                push.push(s).unwrap();
            }
            let mut near = [0i16; SAMPLES];
            for (j, f) in near.chunks_mut(2).enumerate() {
                f.fill(to_i16(played[j] * 0.5));
            }
            let raw = energy(&near);
            aec.render(true);
            aec.process(&mut near, true);
            if (300..600).contains(&i) {
                before += raw;
                after += energy(&near);
            }
        }
        let erle = 10.0 * (before / after.max(1.0)).log10();
        assert!(erle > 20.0, "only {erle:.1} dB of echo removed");
    }

    #[test]
    fn off_leaves_the_frame_and_drains_the_reference() {
        let (mut push, reference) = rtrb::RingBuffer::new(SAMPLES * 2);
        let mut aec = Aec::new(Some(Box::new(reference)));
        for _ in 0..SAMPLES {
            push.push(0.5).unwrap();
        }
        let mut near = [123i16; SAMPLES];
        aec.render(false);
        aec.process(&mut near, false);
        assert!(near.iter().all(|&s| s == 123));
        assert_eq!(push.slots(), SAMPLES * 2);
    }

    /// The #951 review: a backlog of what played, with no voice frame at all, is drained every tick, not one
    /// reference frame per voice frame (which made it a lasting lead).
    #[test]
    fn the_reference_drains_without_voice_frames() {
        let (mut push, reference) = rtrb::RingBuffer::new(SAMPLES * 8);
        let mut aec = Aec::new(Some(Box::new(reference)));
        for _ in 0..SAMPLES * 6 {
            push.push(0.25).unwrap();
        }
        aec.render(true);
        assert_eq!(push.slots(), SAMPLES * 8);
    }
}

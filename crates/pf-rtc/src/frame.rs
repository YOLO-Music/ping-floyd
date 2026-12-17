//! WebRTC's unit of audio: exactly 10 ms of 48 kHz stereo (ADR-014), re-blocked from the engine's callbacks.

use crate::audio::Source;

/// Frames in 10 ms at the engine's 48 kHz.
pub const FRAME: usize = 480;
/// Calls are stereo both ways (the SDP munge asks stereo on every Opus line).
pub const CHANNELS: usize = 2;
/// Interleaved samples in one 10 ms frame.
pub const SAMPLES: usize = FRAME * CHANNELS;

/// Pops exactly one 10 ms frame of interleaved f32 into `out` as the `i16` `NativeAudioSource` takes.
/// False, popping nothing, while the source holds less.
pub fn pop_frame(source: &mut (impl Source + ?Sized), out: &mut [i16; SAMPLES]) -> bool {
    let mut frame = [0f32; SAMPLES];
    if !source.read_frame(&mut frame) {
        return false;
    }
    for (o, s) in out.iter_mut().zip(frame) {
        *o = to_i16(s);
    }
    true
}

/// One sample to 16 bits, clamped (the engine's guard allows ±64 on the call bus).
pub fn to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0) as i16
}

#[cfg(test)]
mod tests {
    use super::{CHANNELS, FRAME, SAMPLES, pop_frame, to_i16};

    #[test]
    fn callbacks_of_128_give_whole_frames_in_order() {
        let (mut push, mut pop) = rtrb::RingBuffer::<f32>::new(SAMPLES * 4);
        let mut out = [0i16; SAMPLES];
        let (mut n, mut got) = (0usize, 0usize);
        for _ in 0..15 {
            for _ in 0..128 * CHANNELS {
                n += 1;
                push.push(n as f32 / 1e5).unwrap();
            }
            while pop_frame(&mut pop, &mut out) {
                assert_eq!(out[0], to_i16((got * SAMPLES + 1) as f32 / 1e5));
                got += 1;
            }
        }
        assert_eq!(got, 15 * 128 / FRAME); // 1920 frames: 4 whole 10 ms frames, the rest waits
        assert_eq!(pop.slots(), (15 * 128 - 4 * FRAME) * CHANNELS);
        assert_eq!(to_i16(2.0), i16::MAX);
        assert_eq!(to_i16(-2.0), -i16::MAX);
    }
}

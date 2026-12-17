//! Strong noise suppression: `RNNoise` (BSD-3, through the pure-Rust `nnnoiseless` port). It works in 10 ms frames
//! (480 samples at 48 kHz), so it adds 10 ms of delay: input is gathered a frame at a time and the last
//! finished frame is played out meanwhile. The model is compiled in, so loading can't fail.

use std::cell::Cell;

use crate::Kernel;
use nnnoiseless::DenoiseState;

thread_local! {
    /// The network has run on this thread, so its FFT plans are made.
    static WARM: Cell<bool> = const { Cell::new(false) };
}

/// `RNNoise`'s frame: 10 ms at 48 kHz.
const FRAME: usize = DenoiseState::FRAME_SIZE;
/// `RNNoise` wants samples in 16-bit range.
const SCALE: f32 = 32_768.0;

/// `RNNoise` on both channels (each its own state). shortcut: a mono strip runs the second channel too, for the
/// same sound twice; split it when a mic strip's CPU shows up in a profile.
pub struct Denoise {
    state: [Box<DenoiseState<'static>>; 2],
    input: [[f32; FRAME]; 2],
    output: [[f32; FRAME]; 2],
    at: usize,
}

impl Denoise {
    /// Frames of delay it adds.
    pub const LATENCY: usize = FRAME;

    /// A denoiser. Allocates (the RNN's state and, the first time, the model): build it off the audio thread.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: [DenoiseState::new(), DenoiseState::new()],
            input: [[0.0; FRAME]; 2],
            output: [[0.0; FRAME]; 2],
            at: 0,
        }
    }
}

impl Denoise {
    /// Runs the network once on this thread. `nnnoiseless`'s FFT planner is per thread and allocates the first time
    /// it runs there, so an audio thread calls this as its stream starts, not at a strip's first Strong frame
    /// (#979). Allocates, the first time on a thread only.
    pub fn warm_thread() {
        if WARM.get() {
            return; // nothing to do, and nothing allocated
        }
        let mut state = DenoiseState::new();
        let input: [f32; FRAME] = std::array::from_fn(|i| 1_000.0 * (i as f32 * 0.05).sin());
        let mut output = [0.0; FRAME];
        state.process_frame(&mut output, &input);
        WARM.set(true);
    }
}

impl Default for Denoise {
    fn default() -> Self {
        Self::new()
    }
}

impl Kernel for Denoise {
    fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let out = (self.output[0][self.at] / SCALE, self.output[1][self.at] / SCALE);
        self.input[0][self.at] = l * SCALE;
        self.input[1][self.at] = r * SCALE;
        self.at += 1;
        if self.at == FRAME {
            self.at = 0;
            for ((state, input), output) in self.state.iter_mut().zip(&self.input).zip(&mut self.output) {
                // a bypassed strip feeds silence: skip the network, so "off" costs nothing
                if input.iter().all(|&s| s == 0.0) {
                    output.fill(0.0);
                } else {
                    state.process_frame(output, input);
                    WARM.set(true);
                }
            }
        }
        out
    }

    fn reset(&mut self) {
        self.input = [[0.0; FRAME]; 2];
        self.output = [[0.0; FRAME]; 2];
        self.at = 0;
    }
}

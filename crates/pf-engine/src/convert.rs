//! A device that won't run at 48 kHz (#1078: a driver held at 44.1 by another app, a 96 kHz interface): it opens at
//! its own rate and the engine still runs at 48 kHz, converted at the device's edge both ways. Everything inside Ping
//! Floyd (the mix, calls, songs, takes) stays at 48 kHz.
//!
//! Each block, the device's input is converted up into a queue the engine reads, and the engine runs in whole chunks
//! of the output converter until the device's output is covered. The delays are fixed (see [`Converted::delays`]), so
//! a take still lands on its sample once they're counted.

use pf_audio::{AudioCallback, Planar, SampleRate, StreamConfig};
use rubato::audioadapter_buffers::direct::SequentialSlice;
use rubato::{Fft, FixedSync, Resampler};

/// The engine's rate.
const RATE: usize = SampleRate::ENGINE.0 as usize;
/// The converters' chunk (device frames in, rounded to the rates' ratio): small, so the added delay stays a few ms.
const CHUNK: usize = 128;
/// The most frames a queue holds; a device block past it is cut (never allocated in the callback).
const QUEUE: usize = 16_384;

/// Planar frames waiting, `channels` × [`QUEUE`].
struct Queue {
    buf: Vec<Vec<f32>>,
    len: usize,
}

impl Queue {
    fn new(channels: usize) -> Self {
        Self {
            buf: vec![vec![0.0; QUEUE]; channels],
            len: 0,
        }
    }

    /// Appends `frames` frames, channel `c` from `get(c)`; what doesn't fit is dropped.
    fn push<'a>(&mut self, frames: usize, mut get: impl FnMut(usize) -> Option<&'a [f32]>) {
        let n = frames.min(QUEUE - self.len);
        for (c, ch) in self.buf.iter_mut().enumerate() {
            let to = &mut ch[self.len..self.len + n];
            match get(c) {
                Some(from) => to.copy_from_slice(&from[..n]),
                None => to.fill(0.0),
            }
        }
        self.len += n;
    }

    /// Moves the first `frames` into `out` (planar, `frames` per channel), silence past what it holds.
    fn pop_into(&mut self, frames: usize, out: &mut [f32]) {
        let n = frames.min(self.len);
        for (c, ch) in self.buf.iter_mut().enumerate() {
            let side = &mut out[c * frames..(c + 1) * frames];
            side[..n].copy_from_slice(&ch[..n]);
            side[n..].fill(0.0);
            ch.copy_within(n..self.len, 0);
        }
        self.len -= n;
    }
}

/// An engine callback (`inner`, at 48 kHz) on a device at another rate.
pub(crate) struct Converted {
    inner: Box<dyn AudioCallback>,
    /// Device in → 48 kHz, and 48 kHz → device out.
    up: Fft<f32>,
    down: Fft<f32>,
    ins: usize,
    outs: usize,
    /// Device input waiting for a whole chunk; 48 kHz input waiting for the engine; device output waiting.
    device_in: Queue,
    engine_in: Queue,
    device_out: Queue,
    /// Scratch, planar: a chunk in, the engine's block in and out, a chunk out.
    chunk_in: Vec<f32>,
    chunk_up: Vec<f32>,
    block_in: Vec<f32>,
    block_out: Vec<f32>,
    chunk_out: Vec<f32>,
    /// Silence put ahead of the engine's input, so it never waits on a chunk.
    prime: usize,
}

impl Converted {
    /// `inner` on a device running `config` (its own rate); `inner` back for a rate the converters can't take.
    pub(crate) fn new(inner: Box<dyn AudioCallback>, config: StreamConfig) -> Result<Self, Box<dyn AudioCallback>> {
        let rate = config.sample_rate.0 as usize;
        // at least one channel each way: the engine always gets a block, and silence converts as well as sound
        let (ins, outs) = (usize::from(config.inputs).max(1), usize::from(config.outputs).max(1));
        let made = Fft::<f32>::new(rate, RATE, CHUNK, ins, FixedSync::Both).and_then(|up| {
            Ok((
                up,
                Fft::<f32>::new(RATE, rate, CHUNK * RATE / rate.max(1), outs, FixedSync::Both)?,
            ))
        });
        let Ok((up, down)) = made else {
            return Err(inner);
        };
        let (up_in, up_out) = (up.input_frames_next(), up.output_frames_next());
        let (down_in, down_out) = (down.input_frames_next(), down.output_frames_next());
        // what the engine may read ahead of what's come in: a chunk each side and a block, at 48 kHz
        let prime = ((up_in + down_out) * RATE).div_ceil(rate) + down_in;
        let mut engine_in = Queue::new(ins);
        engine_in.len = prime.min(QUEUE);
        Ok(Self {
            inner,
            up,
            down,
            ins,
            outs,
            device_in: Queue::new(ins),
            engine_in,
            device_out: Queue::new(outs),
            chunk_in: vec![0.0; ins * up_in],
            chunk_up: vec![0.0; ins * up_out],
            block_in: vec![0.0; ins * down_in],
            block_out: vec![0.0; outs * down_in],
            chunk_out: vec![0.0; outs * down_out],
            prime,
        })
    }

    /// What converting adds, in 48 kHz frames: (input, output). A device sample reaches the engine `input` frames
    /// later than at 48 kHz, and the engine's output reaches the device `output` frames later.
    pub(crate) fn delays(&self, rate: u32) -> (u64, u64) {
        let out = self.down.output_delay() * RATE / rate.max(1) as usize;
        ((self.prime + self.up.output_delay()) as u64, out as u64)
    }
}

/// Converting's added delays at `config` (see [`Converted::delays`]); none at 48 kHz.
pub(crate) fn delays(config: StreamConfig) -> (u64, u64) {
    struct Nothing;
    impl AudioCallback for Nothing {
        fn process(&mut self, _: &Planar<'_>, _: &mut Planar<'_>) {}
    }
    if config.sample_rate == SampleRate::ENGINE {
        return (0, 0);
    }
    Converted::new(Box::new(Nothing), config).map_or((0, 0), |c| c.delays(config.sample_rate.0))
}

impl AudioCallback for Converted {
    fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
        let n = output.frames();
        let real_ins = input.channels();
        self.device_in
            .push(n, |c| if c < real_ins { input.channel(c) } else { None });
        let (up_in, up_out) = (self.up.input_frames_next(), self.up.output_frames_next());
        while self.device_in.len >= up_in {
            self.device_in.pop_into(up_in, &mut self.chunk_in);
            let (Ok(from), Ok(mut to)) = (
                SequentialSlice::new(&self.chunk_in[..], self.ins, up_in),
                SequentialSlice::new_mut(&mut self.chunk_up[..], self.ins, up_out),
            ) else {
                return;
            };
            if self.up.process_into_buffer(&from, &mut to, None).is_err() {
                self.chunk_up.fill(0.0);
            }
            let up = &self.chunk_up;
            self.engine_in.push(up_out, |c| up.get(c * up_out..(c + 1) * up_out));
        }
        let (down_in, down_out) = (self.down.input_frames_next(), self.down.output_frames_next());
        while self.device_out.len < n {
            self.engine_in.pop_into(down_in, &mut self.block_in);
            if let (Some(i), Some(mut o)) = (
                Planar::try_new(&mut self.block_in, down_in),
                Planar::try_new(&mut self.block_out, down_in),
            ) {
                self.inner.process(&i, &mut o);
            }
            let (Ok(from), Ok(mut to)) = (
                SequentialSlice::new(&self.block_out[..], self.outs, down_in),
                SequentialSlice::new_mut(&mut self.chunk_out[..], self.outs, down_out),
            ) else {
                return;
            };
            if self.down.process_into_buffer(&from, &mut to, None).is_err() {
                self.chunk_out.fill(0.0);
            }
            let out = &self.chunk_out;
            self.device_out
                .push(down_out, |c| out.get(c * down_out..(c + 1) * down_out));
        }
        let held = &mut self.device_out;
        let k = n.min(held.len);
        for (c, ch) in output.channels_mut().enumerate() {
            match held.buf.get(c) {
                Some(from) => {
                    ch[..k].copy_from_slice(&from[..k]);
                    ch[k..].fill(0.0);
                }
                None => ch.fill(0.0),
            }
        }
        for ch in &mut held.buf {
            ch.copy_within(k..held.len, 0);
        }
        held.len -= k;
    }
}

#[cfg(test)]
#[allow(clippy::cast_precision_loss)] // test frame counts
mod tests {
    use std::sync::{Arc, Mutex};

    use assert_no_alloc::assert_no_alloc;
    use pf_audio::{AudioCallback, BufferSize, Planar, SampleRate, StreamConfig};

    use super::Converted;

    /// At 48 kHz: plays a click at frame `click`, and keeps what comes in on input 1.
    struct Echo {
        at: usize,
        click: usize,
        heard: Arc<Mutex<Vec<f32>>>,
        tone: bool,
    }

    impl AudioCallback for Echo {
        fn process(&mut self, input: &Planar<'_>, output: &mut Planar<'_>) {
            let n = output.frames();
            if let (Some(i), Ok(mut h)) = (input.channel(0), self.heard.try_lock())
                && h.capacity() - h.len() >= n
            {
                h.extend_from_slice(i); // capacity was reserved: no allocation
            }
            for ch in output.channels_mut() {
                for (k, x) in ch.iter_mut().enumerate() {
                    let t = self.at + k;
                    *x = if self.tone {
                        0.5 * (t as f32 * 1_000.0 * std::f32::consts::TAU / 48_000.0).sin()
                    } else if t == self.click {
                        0.8
                    } else {
                        0.0
                    };
                }
            }
            self.at += n;
        }
    }

    /// `secs` of a device at `rate` whose output comes back on its input a block later (the null loopback): what
    /// the engine heard, and the converter's delays.
    fn looped(rate: u32, tone: bool, secs: usize) -> (Vec<f32>, (u64, u64)) {
        let heard = Arc::new(Mutex::new(Vec::with_capacity(48_000 * (secs + 1))));
        // Apple's std Mutex allocates its pthread mutex on first lock: do that here, not under assert_no_alloc
        drop(heard.lock().unwrap());
        let echo = Echo {
            at: 0,
            click: 4_800,
            heard: Arc::clone(&heard),
            tone,
        };
        let config = StreamConfig {
            sample_rate: SampleRate(rate),
            buffer: BufferSize::F128,
            inputs: 2,
            outputs: 2,
        };
        let Ok(mut c) = Converted::new(Box::new(echo), config) else {
            panic!("no converter at {rate}")
        };
        let n = 128;
        let (mut input, mut output) = (vec![0.0; 2 * n], vec![0.0; 2 * n]);
        for _ in 0..(rate as usize * secs / n) {
            input.copy_from_slice(&output);
            let i = Planar::try_new(&mut input, n).unwrap();
            let mut o = Planar::try_new(&mut output, n).unwrap();
            assert_no_alloc(|| c.process(&i, &mut o));
        }
        let got = heard.lock().unwrap().clone();
        (got, c.delays(rate))
    }

    #[test]
    fn a_click_comes_back_late_by_the_block_and_the_converters_delays() {
        for rate in [44_100, 96_000, 88_200] {
            let (heard, (din, dout)) = looped(rate, false, 1);
            let back = heard
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
                .map(|(i, _)| i)
                .unwrap();
            let block = 128.0 * 48_000.0 / f64::from(rate);
            let want = 4_800.0 + block + (din + dout) as f64;
            assert!(
                (back as f64 - want).abs() <= 3.0,
                "at {rate}: back at {back}, want {want} ({din} + {dout})"
            );
        }
    }

    #[test]
    fn the_engine_keeps_its_speed_both_ways() {
        let (heard, _) = looped(44_100, true, 2);
        // a second of the looped tone, well after it started: 1 kHz at 48 kHz is 2,000 sign changes
        let second = &heard[24_000..72_000];
        let changes = second.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        assert!(changes.abs_diff(2_000) <= 2, "{changes} sign changes");
        let peak = second.iter().fold(0.0_f32, |m, x| m.max(x.abs()));
        assert!((peak - 0.5).abs() < 0.02, "level kept: {peak}");
    }
}

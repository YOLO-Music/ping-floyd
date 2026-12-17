//! A take's files as the engine records them, written block by block off the audio thread: FLAC for a Low latency
//! strip, WAV for the others (parity.md), and the WAV is also the crash file. Both are 24-bit, samples clamped to ±1
//! (NaN as 0) and rounded as [`crate::wav_bytes`] and [`crate::flac_bytes`] do, so a take reads back the same either way.
use std::io::{Seek, SeekFrom, Write};

use crate::Error;
use crate::error::check_channels;
use crate::flac::{BLOCK, check_rate, frame_bytes, header};
use crate::wav::{Depth, js_round, wav_header};

const TOP: f64 = 8_388_607.0; // 2^23 - 1

/// The channel count a writer was opened with, or `Error::Channels`.
fn channel_count(channels: usize) -> Result<usize, Error> {
    (1..=2).contains(&channels).then_some(channels).ok_or(Error::Channels)
}

/// A block of `channels` (the writer's count, one length), or `Error::Channels`.
fn block<C: AsRef<[f32]>>(channels: &[C], want: usize) -> Result<usize, Error> {
    if channels.len() != want {
        return Err(Error::Channels);
    }
    check_channels(channels)
}

/// A 24-bit WAV growing as it records. Its header says 0 bytes of data until [`WavTake::sync`] or
/// [`WavTake::finish`] rewrites it, and a reader that finds 0 counts the frames from the file's length (pf-core's
/// `wav_frames`), so a take cut off by a crash still reads as everything written.
pub struct WavTake<W: Write + Seek> {
    w: W,
    channels: usize,
    rate: u32,
    data: u64,
    bytes: Vec<u8>,
}

impl<W: Write + Seek> WavTake<W> {
    /// A take of 1 or 2 channels at `rate` Hz into `w`, its header written.
    pub fn new(mut w: W, channels: usize, rate: u32) -> Result<Self, Error> {
        let channels = channel_count(channels)?;
        w.write_all(&wav_header(0, channels as u16, Depth::Int24, rate))?;
        Ok(Self {
            w,
            channels,
            rate,
            data: 0,
            bytes: Vec::new(),
        })
    }

    /// The next block, one slice per channel.
    pub fn write<C: AsRef<[f32]>>(&mut self, channels: &[C]) -> Result<(), Error> {
        let n = block(channels, self.channels)?;
        self.bytes.clear();
        for i in 0..n {
            for c in channels {
                let x = c.as_ref()[i];
                let v = if x.is_nan() {
                    0
                } else {
                    js_round(f64::from(x.clamp(-1.0, 1.0)) * TOP) as i32
                };
                self.bytes.extend_from_slice(&v.to_le_bytes()[..3]);
            }
        }
        self.w.write_all(&self.bytes)?;
        self.data += self.bytes.len() as u64;
        Ok(())
    }

    /// The header rewritten for what's written so far (a cut-off take then reads right in any player).
    pub fn sync(&mut self) -> Result<(), Error> {
        // shortcut: RIFF can't describe >4 GiB (~8 h of stereo); past it the header stays 0 and readers count the file
        let size = u32::try_from(self.data)
            .ok()
            .filter(|s| *s <= u32::MAX - 36)
            .unwrap_or(0);
        self.w.seek(SeekFrom::Start(0))?;
        self.w
            .write_all(&wav_header(size, self.channels as u16, Depth::Int24, self.rate))?;
        self.w.seek(SeekFrom::End(0))?;
        self.w.flush()?;
        Ok(())
    }

    /// Frames written.
    pub fn frames(&self) -> u64 {
        self.data / (3 * self.channels as u64)
    }

    /// The header made right; `w` back.
    pub fn finish(mut self) -> Result<W, Error> {
        self.sync()?;
        Ok(self.w)
    }
}

/// A 24-bit FLAC encoded as it records: a frame each 4096 samples, the last one shorter at [`FlacTake::finish`],
/// which also writes the length into STREAMINFO (0 until then, "not known", which the format allows, or what
/// [`FlacTake::sync`] last wrote).
pub struct FlacTake<W: Write + Seek> {
    w: W,
    rate: u32,
    buf: Vec<Vec<f32>>,
    number: u64,
    total: u64,
    out: Vec<u8>,
}

impl<W: Write + Seek> FlacTake<W> {
    /// A take of 1 or 2 channels at `rate` Hz into `w`, its STREAMINFO written.
    pub fn new(mut w: W, channels: usize, rate: u32) -> Result<Self, Error> {
        let channels = channel_count(channels)?;
        check_rate(rate, 0)?;
        w.write_all(&header(channels, rate, 0))?;
        Ok(Self {
            w,
            rate,
            buf: vec![Vec::with_capacity(BLOCK); channels],
            number: 0,
            total: 0,
            out: Vec::new(),
        })
    }

    /// The next block, one slice per channel, any length.
    pub fn write<C: AsRef<[f32]>>(&mut self, channels: &[C]) -> Result<(), Error> {
        let n = block(channels, self.buf.len())?;
        check_rate(self.rate, self.total + n as u64)?;
        let mut at = 0;
        while at < n {
            let take = (BLOCK - self.buf[0].len()).min(n - at);
            for (b, c) in self.buf.iter_mut().zip(channels) {
                b.extend_from_slice(&c.as_ref()[at..at + take]);
            }
            at += take;
            if self.buf[0].len() == BLOCK {
                self.flush_frame()?;
            }
        }
        self.total += n as u64;
        Ok(())
    }

    fn flush_frame(&mut self) -> Result<(), Error> {
        let len = self.buf[0].len();
        if len == 0 {
            return Ok(());
        }
        self.out.clear();
        frame_bytes(&self.buf, self.number, 0..len, self.rate, &mut self.out);
        self.w.write_all(&self.out)?;
        self.number += 1;
        for b in &mut self.buf {
            b.clear();
        }
        Ok(())
    }

    /// Samples a channel written.
    pub fn frames(&self) -> u64 {
        self.total
    }

    /// STREAMINFO rewritten for the whole frames written so far, so a take cut off by a crash reads up to there (the
    /// samples still waiting for a whole frame stay out: only the last frame may be short).
    pub fn sync(&mut self) -> Result<(), Error> {
        self.head(self.number * BLOCK as u64)
    }

    fn head(&mut self, n: u64) -> Result<(), Error> {
        let end = self.w.stream_position()?;
        self.w.seek(SeekFrom::Start(0))?;
        self.w.write_all(&header(self.buf.len(), self.rate, n))?;
        self.w.seek(SeekFrom::Start(end))?;
        self.w.flush()?;
        Ok(())
    }

    /// The last frame and the length written; `w` back.
    pub fn finish(mut self) -> Result<W, Error> {
        self.flush_frame()?;
        self.head(self.total)?;
        Ok(self.w)
    }
}

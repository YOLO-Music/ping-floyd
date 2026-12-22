//! A file on disk read a stretch at a time, from any frame, as the jam room plays it: planar at [`RATE`], [left] or
//! [left, right]. The engine's streamed playback (#1078) decodes ahead with it on its reader thread.
use rubato::audioadapter_buffers::direct::SequentialSliceOfVecs;
use rubato::{Fft, FixedSync, Resampler};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymErr;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::{Error, RATE};

const ERR: Error = Error::Decode("the file's sample rate can't be converted");
/// The resampler's input chunk.
const CHUNK: usize = 1024;

/// An open file, read at [`RATE`] from where it was last sought.
pub struct Reader {
    format: Box<dyn FormatReader>,
    dec: Box<dyn Decoder>,
    track: u32,
    rate: u32,
    /// Kept channels: 1 or 2 (a 3+ channel file keeps its first two, as [`crate::decode_48k`]).
    channels: usize,
    frames: Option<u64>,
    resampler: Option<Fft<f32>>,
    /// Source frames waiting for the resampler.
    input: Vec<Vec<f32>>,
    /// Its output, reused.
    output: Vec<Vec<f32>>,
    /// Source frames to drop (an accurate seek lands before its frame), then output frames (the resampler's delay).
    skip_in: u64,
    skip_out: usize,
    sb: Option<SampleBuffer<f32>>,
    /// The file ended (and the resampler was flushed).
    done: bool,
    /// The next frame out, at [`RATE`]: the resampler's flushed tail stops at [`Self::frames`].
    pos: u64,
}

impl Reader {
    /// Opens `path`; reads from its first frame.
    pub fn open(path: &std::path::Path) -> Result<Self, Error> {
        let f = std::fs::File::open(path).map_err(|_| Error::Decode("the file can't be read"))?;
        let mut hint = Hint::new();
        if let Some(e) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(e);
        }
        let fmt = FormatOptions {
            enable_gapless: true,
            ..FormatOptions::default()
        };
        let mss = MediaSourceStream::new(Box::new(f), MediaSourceStreamOptions::default());
        let format = symphonia::default::get_probe()
            .format(&hint, mss, &fmt, &MetadataOptions::default())
            .map_err(|_| Error::Decode("not an audio file this app reads"))?
            .format;
        let track = format.default_track().ok_or(Error::Decode("no audio in the file"))?;
        let p = &track.codec_params;
        let rate = p
            .sample_rate
            .filter(|&r| r > 0)
            .ok_or(Error::Decode("no audio in the file"))?;
        if !crate::RATES.contains(&rate) {
            return Err(ERR);
        }
        let channels = p.channels.map_or(1, |c| c.count().clamp(1, 2));
        let frames = p
            .n_frames
            .map(|n| (u128::from(n) * u128::from(RATE) / u128::from(rate)) as u64);
        let dec = symphonia::default::get_codecs()
            .make(p, &DecoderOptions::default())
            .map_err(|_| Error::Decode("an audio format this app can't decode"))?;
        let resampler = (rate != RATE)
            .then(|| Fft::<f32>::new(rate as usize, RATE as usize, CHUNK, channels, FixedSync::Input))
            .transpose()
            .map_err(|_| Error::Decode("the file's sample rate can't be converted"))?;
        let output = vec![Vec::new(); channels];
        let skip_out = resampler.as_ref().map_or(0, Resampler::output_delay);
        Ok(Self {
            track: track.id,
            format,
            dec,
            rate,
            channels,
            frames,
            resampler,
            input: vec![Vec::new(); channels],
            output,
            skip_in: 0,
            skip_out,
            sb: None,
            done: false,
            pos: 0,
        })
    }

    /// Its length at [`RATE`], when the file says.
    pub fn frames(&self) -> Option<u64> {
        self.frames
    }

    /// 1 or 2.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Reads from `frame` (at [`RATE`]) on. Past the end, [`Self::read`] gives nothing.
    pub fn seek(&mut self, frame: u64) -> Result<(), Error> {
        let mut src = frame * u64::from(self.rate) / u64::from(RATE);
        self.pos = frame;
        // the resampler starts a little before, its output there dropped, so its filter is full at `frame`
        let pre = if self.resampler.is_some() {
            src.min(2 * CHUNK as u64)
        } else {
            0
        };
        src -= pre;
        let tb = self
            .format
            .tracks()
            .iter()
            .find(|t| t.id == self.track)
            .and_then(|t| t.codec_params.time_base);
        // a timestamp, exact; a float time can land a frame early
        let to = match tb {
            Some(tb) if tb.numer > 0 => SeekTo::TimeStamp {
                ts: (u128::from(src) * u128::from(tb.denom) / (u128::from(tb.numer) * u128::from(self.rate))) as u64,
                track_id: self.track,
            },
            _ => SeekTo::Time {
                time: Time::from(src as f64 / f64::from(self.rate)),
                track_id: Some(self.track),
            },
        };
        for v in &mut self.input {
            v.clear();
        }
        self.dec.reset();
        if let Some(r) = &mut self.resampler {
            r.reset();
            self.skip_out =
                r.output_delay() + ((pre * u64::from(RATE) + u64::from(self.rate) / 2) / u64::from(self.rate)) as usize;
        }
        match self.format.seek(SeekMode::Accurate, to) {
            Ok(s) => {
                let early = s.required_ts.saturating_sub(s.actual_ts);
                self.skip_in = tb.map_or(early, |tb| {
                    (u128::from(early) * u128::from(tb.numer) * u128::from(self.rate) / u128::from(tb.denom.max(1)))
                        as u64
                });
                self.done = false;
            }
            Err(SymErr::SeekError(_)) => self.done = true, // past the end
            Err(_) => return Err(Error::Decode("the file is damaged")),
        }
        Ok(())
    }

    /// Appends the next stretch (a packet's worth or so) to `out` ([left] or [left, right]); 0: the end.
    pub fn read(&mut self, out: &mut [Vec<f32>]) -> Result<usize, Error> {
        loop {
            if self.resampler.is_some() && self.input[0].len() >= self.need() {
                let n = self.resample()?;
                if let Some(n) = self.emit(out, n) {
                    return Ok(n);
                }
                continue;
            }
            if self.done {
                return Ok(0);
            }
            if !self.packet()? {
                self.done = true;
                if self.resampler.is_some() && !self.input[0].is_empty() {
                    // flush the tail: zeros up to a whole chunk, then one more for its delay
                    let need = self.need();
                    for v in &mut self.input {
                        v.resize(need + need, 0.0);
                    }
                    let mut total = 0;
                    while self.input[0].len() >= self.need() {
                        let n = self.resample()?;
                        total += self.emit(out, n).unwrap_or(0);
                    }
                    return Ok(total);
                }
                return Ok(0);
            }
            if self.resampler.is_none() {
                let n = self.input[0].len();
                if n > 0 {
                    for (o, i) in out.iter_mut().zip(&mut self.input) {
                        o.extend_from_slice(i);
                        i.clear();
                    }
                    return Ok(n);
                }
            }
        }
    }

    fn need(&self) -> usize {
        self.resampler.as_ref().map_or(0, Resampler::input_frames_next)
    }

    /// One chunk through the resampler into `output`; how many frames came out.
    fn resample(&mut self) -> Result<usize, Error> {
        let Some(r) = &mut self.resampler else { return Ok(0) };
        let (need, max) = (r.input_frames_next(), r.output_frames_max());
        for o in &mut self.output {
            o.resize(max, 0.0);
        }
        let input = SequentialSliceOfVecs::new(&self.input, self.channels, need).map_err(|_| ERR)?;
        let mut output = SequentialSliceOfVecs::new_mut(&mut self.output, self.channels, max).map_err(|_| ERR)?;
        let (_, made) = r.process_into_buffer(&input, &mut output, None).map_err(|_| ERR)?;
        for i in &mut self.input {
            i.drain(..need);
        }
        Ok(made)
    }

    /// `output`'s first `n` frames into `out`, less the resampler's delay: none left after it is `None`.
    fn emit(&mut self, out: &mut [Vec<f32>], n: usize) -> Option<usize> {
        let skip = self.skip_out.min(n);
        self.skip_out -= skip;
        let left = self.frames.map_or(u64::MAX, |f| f.saturating_sub(self.pos));
        let n = n.min(skip + usize::try_from(left).unwrap_or(usize::MAX));
        (n > skip).then(|| {
            for (o, v) in out.iter_mut().zip(&self.output) {
                o.extend_from_slice(&v[skip..n]);
            }
            self.pos += (n - skip) as u64;
            n - skip
        })
    }

    /// The next packet's frames into `input` (less any a seek skips); false at the end.
    fn packet(&mut self) -> Result<bool, Error> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymErr::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
                Err(SymErr::ResetRequired) => return Ok(false),
                Err(_) => return Err(Error::Decode("the file is damaged")),
            };
            if packet.track_id() != self.track {
                continue;
            }
            let buf = match self.dec.decode(&packet) {
                Ok(b) => b,
                Err(SymErr::DecodeError(_)) => continue, // a bad frame is skipped, as in `decode`
                Err(_) => return Err(Error::Decode("the file is damaged")),
            };
            let spec = *buf.spec();
            let n = spec.channels.count().max(1);
            if self.sb.as_ref().is_none_or(|s| s.capacity() < buf.capacity() * n) {
                self.sb = Some(SampleBuffer::<f32>::new(buf.capacity() as u64, spec));
            }
            let Some(sb) = self.sb.as_mut() else { continue };
            sb.copy_interleaved_ref(buf);
            let s = sb.samples();
            let skip = (self.skip_in as usize).min(s.len() / n);
            self.skip_in -= skip as u64;
            for (c, v) in self.input.iter_mut().enumerate() {
                v.extend(s.iter().skip(skip * n + c.min(n - 1)).step_by(n));
            }
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::Reader;
    use crate::{Depth, decode_48k_file, flac_bytes, wav_bytes};

    fn all(r: &mut Reader) -> Vec<Vec<f32>> {
        let mut out = vec![Vec::new(); r.channels()];
        while r.read(&mut out).unwrap() > 0 {}
        out
    }

    #[test]
    fn reads_like_the_whole_file_decoder_and_seeks_to_a_frame() {
        let dir = std::env::temp_dir();
        let ramp: Vec<f32> = (0..20_000).map(|i| (i % 1000) as f32 / 2000.0).collect();
        let two = [ramp.clone(), ramp.iter().map(|x| -x).collect()];
        let flac = dir.join(format!("pf-reader-{}.flac", std::process::id()));
        std::fs::write(&flac, flac_bytes(&two, 48_000).unwrap()).unwrap();
        let mut r = Reader::open(&flac).unwrap();
        assert_eq!((r.frames(), r.channels()), (Some(20_000), 2));
        let whole = decode_48k_file(&flac, u32::MAX).unwrap();
        assert_eq!(all(&mut r), whole);
        r.seek(12_345).unwrap();
        let got = all(&mut r);
        assert_eq!(got[1][..], whole[1][12_345..], "sample-accurate");
        r.seek(30_000).unwrap();
        assert!(all(&mut r)[0].is_empty(), "past the end");
        std::fs::remove_file(&flac).unwrap();

        // another rate goes through the resampler, and a seek lands within a frame or so of the whole decode
        let tone: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
        let wav = dir.join(format!("pf-reader-{}.wav", std::process::id()));
        std::fs::write(&wav, wav_bytes(&[tone], Depth::Int24, 44_100, &mut || 0.0).unwrap()).unwrap();
        let whole = decode_48k_file(&wav, u32::MAX).unwrap();
        let mut r = Reader::open(&wav).unwrap();
        assert_eq!(r.frames(), Some(48_000));
        let got = all(&mut r);
        assert!(
            got[0].len().abs_diff(whole[0].len()) < 2,
            "{} vs {}",
            got[0].len(),
            whole[0].len()
        );
        assert!(
            got[0][..40_000]
                .iter()
                .zip(&whole[0])
                .all(|(a, b)| (a - b).abs() < 5e-3),
            "within half a frame"
        );
        r.seek(24_000).unwrap();
        let got = all(&mut r);
        // primed: from its first frame on, within half a frame of the whole decode, as at the top
        assert!(
            (0..2000).all(|i| (got[0][i] - whole[0][24_000 + i]).abs() < 5e-3),
            "a seek starts warm"
        );
        std::fs::remove_file(&wav).unwrap();
    }
}

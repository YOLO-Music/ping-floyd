//! Audio files read back: WAV, AIFF, FLAC, Ogg Vorbis or MP3 (the jam room's `JAM.EXTS`) as interleaved f32, on
//! symphonia (MPL-2.0). One decoder for the app: Export, takes, the engine.
use std::io::Cursor;

use rubato::audioadapter_buffers::direct::SequentialSliceOfVecs;
use rubato::{Fft, FixedSync, Resampler};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymErr;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::{Error, RATE};

/// The most samples (every channel's) one file decodes to: two hours of 48 kHz stereo. A few MB of a compressed file can
/// claim far more, and most callers hold it all.
const SAMPLES_MAX: u64 = 2 * 3600 * 48_000 * 2;

/// A decoded file.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    /// Interleaved samples, nominally ±1.
    pub samples: Vec<f32>,
    /// Its own sample rate.
    pub rate: u32,
    /// How many channels `samples` interleaves (at least 1).
    pub channels: u16,
}

/// A whole file's bytes decoded. `ext` (`"wav"`, `"mp3"`…) is a hint: the bytes decide. A bad frame is skipped, as
/// browsers do; a file with no audio this reads is [`Error::Decode`].
pub fn decode(bytes: Vec<u8>, ext: Option<&str>) -> Result<Decoded, Error> {
    decode_max(bytes, ext, u32::MAX)
}

/// A file read from disk a packet at a time, so only the decoded audio is in memory, never the compressed file:
/// `sink(rate, channels, interleaved)` gets each decoded chunk and stops the read by returning an error. A bad frame
/// is skipped, as in [`decode`].
pub fn decode_chunks(
    path: &std::path::Path,
    sink: impl FnMut(u32, u16, &[f32]) -> Result<(), Error>,
) -> Result<(), Error> {
    let f = std::fs::File::open(path).map_err(|_| Error::Decode("the file can't be read"))?;
    let ext = path.extension().and_then(|e| e.to_str());
    chunks(Box::new(f), ext, SAMPLES_MAX, sink)
}

fn chunks(
    src: Box<dyn symphonia::core::io::MediaSource>,
    ext: Option<&str>,
    samples_max: u64, // `SAMPLES_MAX`; a test's is small
    mut to: impl FnMut(u32, u16, &[f32]) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut total = 0;
    let mut sink = |rate: u32, channels: u16, s: &[f32]| {
        if !crate::RATES.contains(&rate) {
            return Err(Error::Decode("the file's sample rate can't be converted"));
        }
        total += s.len() as u64;
        if total > samples_max {
            return Err(Error::Decode("too long to play here"));
        }
        to(rate, channels, s)
    };
    let mut hint = Hint::new();
    if let Some(e) = ext {
        hint.with_extension(e);
    }
    let fmt = FormatOptions {
        enable_gapless: true,
        ..FormatOptions::default()
    };
    let mss = MediaSourceStream::new(src, MediaSourceStreamOptions::default());
    let mut format = symphonia::default::get_probe()
        .format(&hint, mss, &fmt, &MetadataOptions::default())
        .map_err(|_| Error::Decode("not an audio file this app reads"))?
        .format;
    let track = format.default_track().ok_or(Error::Decode("no audio in the file"))?;
    let id = track.id;
    // the header's own format first, as an empty chunk: a valid file of 0 frames is silence, not an error
    let (hr, hc) = (
        track.codec_params.sample_rate,
        track.codec_params.channels.map(|c| c.count() as u16),
    );
    if let (Some(r), Some(c)) = (hr, hc) {
        sink(r, c, &[])?;
    }
    let mut dec = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| Error::Decode("an audio format this app can't decode"))?;
    let mut sb: Option<SampleBuffer<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymErr::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymErr::ResetRequired) => break,
            Err(_) => return Err(Error::Decode("the file is damaged")),
        };
        if packet.track_id() != id {
            continue;
        }
        let buf = match dec.decode(&packet) {
            Ok(b) => b,
            Err(SymErr::DecodeError(_)) => continue,
            Err(_) => return Err(Error::Decode("the file is damaged")),
        };
        let spec = *buf.spec();
        if sb
            .as_ref()
            .is_none_or(|s| s.capacity() < buf.capacity() * spec.channels.count())
        {
            sb = Some(SampleBuffer::<f32>::new(buf.capacity() as u64, spec));
        }
        let Some(sb) = sb.as_mut() else { continue };
        sb.copy_interleaved_ref(buf);
        sink(spec.rate, spec.channels.count() as u16, sb.samples())?;
    }
    Ok(())
}

/// [`decode`], stopping with an error past `max_secs` (a long file is GBs decoded).
fn decode_max(bytes: Vec<u8>, ext: Option<&str>, max_secs: u32) -> Result<Decoded, Error> {
    let mut out = Decoded {
        samples: Vec::new(),
        rate: 0,
        channels: 0,
    };
    chunks(Box::new(Cursor::new(bytes)), ext, SAMPLES_MAX, |rate, channels, s| {
        collect(&mut out, rate, channels, s, max_secs)
    })?;
    finish(out)
}

fn collect(out: &mut Decoded, rate: u32, channels: u16, s: &[f32], max_secs: u32) -> Result<(), Error> {
    out.channels = channels;
    out.rate = rate;
    out.samples.extend_from_slice(s);
    if out.samples.len() as u64 > u64::from(max_secs) * u64::from(rate) * u64::from(channels) {
        return Err(Error::Decode("too long to play here"));
    }
    Ok(())
}

fn finish(out: Decoded) -> Result<Decoded, Error> {
    if out.channels == 0 || out.rate == 0 {
        return Err(Error::Decode("no audio in the file"));
    }
    Ok(out)
}

/// [`decode_48k_max`] of a file on disk, read a packet at a time: the compressed file and an interleaved copy are
/// never in memory, only the decoded planar audio (what the engine plays).
pub fn decode_48k_file(path: &std::path::Path, max_secs: u32) -> Result<Vec<Vec<f32>>, Error> {
    let mut ch: Vec<Vec<f32>> = Vec::new();
    let mut rate = 0;
    decode_chunks(path, |r, n, s| {
        rate = r;
        let n = usize::from(n.max(1));
        if ch.is_empty() {
            ch = vec![Vec::new(); n.min(2)];
        }
        for (c, v) in ch.iter_mut().enumerate() {
            v.extend(s.iter().skip(c).step_by(n));
        }
        if ch[0].len() as u64 > u64::from(max_secs) * u64::from(r) {
            return Err(Error::Decode("too long to play here"));
        }
        Ok(())
    })?;
    if ch.is_empty() || rate == 0 {
        return Err(Error::Decode("no audio in the file"));
    }
    resample(ch, rate).map_err(|_| Error::Decode("the file's sample rate can't be converted"))
}

/// A whole file as the jam room plays it: planar at [`RATE`] (as today's `decodeAudioData` on a 48 kHz context gives
/// it), [left] or [left, right].
// shortcut: a file of 3+ channels keeps its first two (today's Web Audio down-mixes 5.1 into them); down-mix if
// imports of surround files turn up.
pub fn decode_48k(bytes: Vec<u8>, ext: Option<&str>) -> Result<Vec<Vec<f32>>, Error> {
    decode_48k_max(bytes, ext, u32::MAX)
}

/// [`decode_48k`] of a file at most `max_secs` long; a longer one is [`Error::Decode`] as soon as the decoder gets
/// past that, not after all of it.
pub fn decode_48k_max(bytes: Vec<u8>, ext: Option<&str>, max_secs: u32) -> Result<Vec<Vec<f32>>, Error> {
    let d = decode_max(bytes, ext, max_secs)?;
    let n = usize::from(d.channels);
    let ch: Vec<Vec<f32>> = (0..n.min(2))
        .map(|c| d.samples.iter().skip(c).step_by(n).copied().collect())
        .collect();
    let rate = d.rate;
    drop(d); // not three copies of a long file at once
    resample(ch, rate).map_err(|_| Error::Decode("the file's sample rate can't be converted"))
}

/// `ch` at `rate` to [`RATE`].
fn resample(ch: Vec<Vec<f32>>, rate: u32) -> Result<Vec<Vec<f32>>, Box<dyn std::error::Error>> {
    let (nch, n) = (ch.len(), ch.first().map_or(0, Vec::len));
    if rate == RATE || n == 0 {
        return Ok(ch);
    }
    let mut r = Fft::<f32>::new(rate as usize, RATE as usize, 1024, nch, FixedSync::Both)?;
    let len = r.process_all_needed_output_len(n);
    let mut out = vec![vec![0f32; len]; nch];
    let input = SequentialSliceOfVecs::new(&ch, nch, n)?;
    let mut output = SequentialSliceOfVecs::new_mut(&mut out, nch, len)?;
    let (_, produced) = r.process_all_into_buffer(&input, &mut output, n, None)?;
    for o in &mut out {
        o.truncate(produced);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::{Depth, encode_mp3, flac_bytes, wav_bytes};

    /// 0.1 s of a stereo tone, the right side half the left.
    fn tone(n: usize) -> [Vec<f32>; 2] {
        let l: Vec<f32> = (0..n).map(|i| (i as f32 * 0.03).sin() * 0.5).collect();
        let r = l.iter().map(|x| x * 0.5).collect();
        [l, r]
    }

    fn close(got: &Decoded, want: &[Vec<f32>], tol: f32) {
        assert_eq!(usize::from(got.channels), want.len());
        assert_eq!(got.samples.len(), want.len() * want[0].len());
        for (i, x) in got.samples.iter().enumerate() {
            let w = want[i % want.len()][i / want.len()];
            assert!((x - w).abs() < tol, "sample {i}: {x} vs {w}");
        }
    }

    #[test]
    fn a_file_on_disk_decodes_in_chunks_like_its_bytes() {
        let t = tone(4800);
        let bytes = wav_bytes(&t, Depth::Int16, 44_100, &mut || 0.0).unwrap();
        let path = std::env::temp_dir().join(format!("pf-files-chunks-{}.wav", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        let want = decode_48k(bytes, Some("wav")).unwrap();
        let got = decode_48k_file(&path, u32::MAX).unwrap();
        assert_eq!(got, want);
        assert!(decode_48k_file(&path, 0).is_err(), "past the length cap");
        let mut n = 0;
        decode_chunks(&path, |_, _, s| {
            n += s.len();
            Ok(())
        })
        .unwrap();
        assert_eq!(n, 2 * 4800);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn reads_back_wav_and_flac() {
        let t = tone(4800);
        let wav = decode(wav_bytes(&t, Depth::Int24, 48_000, &mut || 0.0).unwrap(), Some("wav")).unwrap();
        assert_eq!(wav.rate, 48_000);
        close(&wav, &t, 1e-6);
        let wav16 = decode(wav_bytes(&t[..1], Depth::Int16, 44_100, &mut || 0.0).unwrap(), None).unwrap();
        assert_eq!(wav16.rate, 44_100);
        close(&wav16, &t[..1], 1e-4);
        let flac = decode(flac_bytes(&t, 48_000).unwrap(), Some("flac")).unwrap();
        close(&flac, &t, 1e-6);
    }

    #[test]
    fn a_file_past_the_cap_stops_with_an_error() {
        let two_secs = wav_bytes(&tone(96_000), Depth::Int16, 48_000, &mut || 0.0).unwrap();
        assert!(decode_48k_max(two_secs.clone(), Some("wav"), 1).is_err());
        assert_eq!(decode_48k_max(two_secs, Some("wav"), 2).unwrap()[0].len(), 96_000);
    }

    #[test]
    fn a_file_past_two_hours_of_samples_stops_with_an_error() {
        assert_eq!(SAMPLES_MAX, 2 * 3600 * 48_000 * 2);
        let bytes = wav_bytes(&tone(4800), Depth::Int16, 48_000, &mut || 0.0).unwrap(); // 9600 samples
        let read = |max| chunks(Box::new(Cursor::new(bytes.clone())), Some("wav"), max, |_, _, _| Ok(()));
        assert!(matches!(read(9599), Err(Error::Decode("too long to play here"))));
        assert!(read(9600).is_ok());
    }

    #[test]
    fn reads_back_mp3() {
        let t = tone(48_000);
        let mp3 = decode(encode_mp3(&t, 48_000, 320, &mut |_| {}).unwrap(), Some("mp3")).unwrap();
        assert_eq!((mp3.rate, mp3.channels), (48_000, 2));
        // no gapless tag: the encoder's and decoder's delay come first, then the tone
        let n = mp3.samples.len() / 2;
        assert!((48_000..48_000 + 3 * 1152).contains(&n), "{n} frames");
        let energy: f32 = mp3.samples.iter().step_by(2).map(|x| x * x).sum::<f32>() / n as f32;
        assert!((energy - 0.125).abs() < 0.01, "{energy}"); // a 0.5 sine's mean square
    }

    #[test]
    fn an_empty_file_is_silence() {
        let none: [Vec<f32>; 2] = [vec![], vec![]];
        let d = decode(
            wav_bytes(&none, Depth::Int24, 48_000, &mut || 0.0).unwrap(),
            Some("wav"),
        )
        .unwrap();
        assert_eq!((d.samples.len(), d.channels, d.rate), (0, 2, 48_000));
    }

    #[test]
    fn decodes_planar_at_48k() {
        let tone: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let one = std::slice::from_ref(&tone);
        let got = decode_48k(wav_bytes(one, Depth::Int24, 48_000, &mut || 0.0).unwrap(), Some("wav")).unwrap();
        assert_eq!((got.len(), got[0].len()), (1, 44_100));
        assert!(got[0].iter().zip(&tone).all(|(a, b)| (a - b).abs() < 1e-5));

        let two = [tone.clone(), tone];
        let got = decode_48k(wav_bytes(&two, Depth::Int16, 44_100, &mut || 0.0).unwrap(), None).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got[0].len().abs_diff(48_000) < 64, "{}", got[0].len());
        // shorter than one of the resampler's chunks
        let short = wav_bytes(&[vec![0.1f32; 100]], Depth::Int24, 44_100, &mut || 0.0).unwrap();
        assert!(decode_48k(short, None).unwrap()[0].len().abs_diff(109) <= 2);
    }

    #[test]
    fn refuses_a_rate_no_recorder_has() {
        let path = std::env::temp_dir().join(format!("pf-files-rate-{}.wav", std::process::id()));
        for (rate, ok) in [
            (1, false),
            (7_999, false),
            (8_000, true),
            (384_000, true),
            (384_001, false),
            (4_000_000_000, false),
        ] {
            let mut wav = crate::wav_header(9_600, 1, Depth::Int16, 48_000).to_vec();
            wav[24..28].copy_from_slice(&u32::to_le_bytes(rate));
            wav.resize(44 + 9_600, 1);
            std::fs::write(&path, &wav).unwrap();
            assert_eq!(decode(wav, Some("wav")).is_ok(), ok, "{rate} Hz whole");
            assert_eq!(crate::Reader::open(&path).is_ok(), ok, "{rate} Hz streamed");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn refuses_what_isnt_audio() {
        assert!(matches!(
            decode(b"not audio at all".to_vec(), Some("wav")),
            Err(Error::Decode(_))
        ));
        assert!(decode(Vec::new(), None).is_err());
    }
}

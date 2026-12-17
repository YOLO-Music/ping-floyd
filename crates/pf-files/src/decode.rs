//! Audio files read back: WAV, AIFF, FLAC, Ogg Vorbis or MP3 (the jam room's `JAM.EXTS`) as interleaved f32, on
//! symphonia (MPL-2.0). One decoder for the app: Export, takes, the engine.
use std::io::Cursor;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymErr;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::Error;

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
    let mut hint = Hint::new();
    if let Some(e) = ext {
        hint.with_extension(e);
    }
    let fmt = FormatOptions {
        enable_gapless: true,
        ..FormatOptions::default()
    };
    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), MediaSourceStreamOptions::default());
    let mut format = symphonia::default::get_probe()
        .format(&hint, mss, &fmt, &MetadataOptions::default())
        .map_err(|_| Error::Decode("not an audio file this app reads"))?
        .format;
    let track = format.default_track().ok_or(Error::Decode("no audio in the file"))?;
    let (id, rate) = (track.id, track.codec_params.sample_rate);
    // from the header: a valid file of 0 frames decodes to silence, not an error
    let channels = track.codec_params.channels.map_or(0, |c| c.count() as u16);
    let mut dec = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| Error::Decode("an audio format this app can't decode"))?;
    let mut out = Decoded {
        samples: Vec::new(),
        rate: rate.unwrap_or(0),
        channels,
    };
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
        let mut sb = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
        sb.copy_interleaved_ref(buf);
        out.channels = spec.channels.count() as u16;
        out.rate = spec.rate;
        out.samples.extend_from_slice(sb.samples());
    }
    if out.channels == 0 || out.rate == 0 {
        return Err(Error::Decode("no audio in the file"));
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
    fn refuses_what_isnt_audio() {
        assert!(matches!(
            decode(b"not audio at all".to_vec(), Some("wav")),
            Err(Error::Decode(_))
        ));
        assert!(decode(Vec::new(), None).is_err());
    }
}

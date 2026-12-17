//! A cached jam file as Export mixes it: decoded by `pf_files::decode`, at the jam room's 48 kHz (as today's
//! `decodeAudioData` on a 48 kHz context gives it), [left] or [left, right].
// shortcut: a file of 3+ channels keeps its first two (today's Web Audio down-mixes 5.1 into them); down-mix if
// imports of surround files turn up.
use std::path::Path;

use anyhow::Context as _;
use pf_files::RATE;
use rubato::audioadapter_buffers::direct::SequentialSliceOfVecs;
use rubato::{Fft, FixedSync, Resampler};

/// The file at `path`, planar at 48 kHz.
pub fn load(path: &Path) -> anyhow::Result<Vec<Vec<f32>>> {
    let bytes = std::fs::read(path).context("the file is gone")?;
    let d = pf_files::decode(bytes, path.extension().and_then(|e| e.to_str()))?;
    let n = usize::from(d.channels);
    let ch: Vec<Vec<f32>> = (0..n.min(2))
        .map(|c| d.samples.iter().skip(c).step_by(n).copied().collect())
        .collect();
    let rate = d.rate;
    drop(d); // not three copies of a long file at once
    resample(ch, rate)
}

/// `ch` at `rate` to 48 kHz.
fn resample(ch: Vec<Vec<f32>>, rate: u32) -> anyhow::Result<Vec<Vec<f32>>> {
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
    use pf_files::{Depth, wav_bytes};

    #[test]
    fn loads_planar_at_48k() {
        let dir = std::env::temp_dir().join(format!("pf-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tone: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let f = dir.join("a.wav");
        let one = std::slice::from_ref(&tone);
        std::fs::write(&f, wav_bytes(one, Depth::Int24, 48_000, &mut || 0.0).unwrap()).unwrap();
        let got = load(&f).unwrap();
        assert_eq!((got.len(), got[0].len()), (1, 44_100));
        assert!(got[0].iter().zip(&tone).all(|(a, b)| (a - b).abs() < 1e-5));

        let two = [tone.clone(), tone];
        std::fs::write(&f, wav_bytes(&two, Depth::Int16, 44_100, &mut || 0.0).unwrap()).unwrap();
        let got = load(&f).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got[0].len().abs_diff(48_000) < 64, "{}", got[0].len());
        assert!(load(&dir.join("gone.wav")).is_err());
        // shorter than one of the resampler's chunks
        std::fs::write(
            &f,
            wav_bytes(&[vec![0.1f32; 100]], Depth::Int24, 44_100, &mut || 0.0).unwrap(),
        )
        .unwrap();
        assert!(load(&f).unwrap()[0].len().abs_diff(109) <= 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

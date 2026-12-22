//! The FLAC writer, read back by another decoder (claxon, which checks both CRCs): the 24-bit samples it was given,
//! clamped and rounded, for every subframe kind and block size code.
use pf_files::{Error, dither, flac_bytes, flac_bytes_16};

/// What the file should hold: clamped, NaN as 0, rounded half up as the WAV writer does.
fn pcm24(x: f32) -> i32 {
    if x.is_nan() {
        0
    } else {
        (f64::from(x.clamp(-1.0, 1.0)) * f64::from((1 << 23) - 1) + 0.5).floor() as i32
    }
}

#[allow(clippy::unwrap_used, reason = "a test helper")]
fn read_back(channels: &[Vec<f32>], rate: u32) -> usize {
    let n = channels[0].len();
    let bytes = flac_bytes(channels, rate).unwrap();
    let mut flac = claxon::FlacReader::new(&bytes[..]).unwrap();
    let info = flac.streaminfo();
    let want_info = (rate, channels.len() as u32, 24, Some(n as u64));
    assert_eq!(
        (info.sample_rate, info.channels, info.bits_per_sample, info.samples),
        want_info
    );
    let got: Vec<i32> = flac.samples().map(Result::unwrap).collect();
    let want: Vec<i32> = (0..n).flat_map(|i| channels.iter().map(move |c| pcm24(c[i]))).collect();
    let at = got.iter().zip(&want).position(|(a, b)| a != b);
    assert!(
        at.is_none() && got.len() == want.len(),
        "{} samples vs {}, first difference at {at:?}",
        got.len(),
        want.len()
    );
    bytes.len()
}

#[test]
fn flac_reads_back_as_24_bit() {
    let mut s = 1u32;
    let mut noise = move || {
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(s >> 8) / 8_388_608.0 - 1.0
    };
    let sine = |n: usize, f: f32| (0..n).map(|i| (i as f32 * f).sin() * 0.5).collect::<Vec<f32>>();
    // a sine (fixed predictors), full-scale noise (verbatim), silence (constant), ±1 alternating (wide Rice parameters)
    let mut edgy: Vec<f32> = (0..9000)
        .map(|i| ((i * 7919 % 2003) as f32 / 1001.5 - 1.0) * 0.8)
        .collect();
    edgy[3..7].copy_from_slice(&[f32::NAN, 1.5, -2.0, 1.0]);
    let small = read_back(&[edgy, sine(9000, 0.01)], 48000);
    assert!(small < 9000 * 2 * 3, "compressed: {small} bytes");
    read_back(&[(0..5000).map(|_| noise() as f32).collect()], 44100);
    read_back(&[vec![0.0; 4097], vec![0.25; 4097]], 48000);
    read_back(
        &[(0..300).map(|i| if i % 2 == 0 { 1.0 } else { -1.0 }).collect()],
        96000,
    );
    for n in [1, 17, 200, 256, 257, 4096] {
        read_back(&[sine(n, 0.03), sine(n, 0.07)], 48000);
    }
}

#[test]
fn a_16_bit_flac_is_within_its_dither_and_about_half_the_size() {
    let mut s = 1u32;
    let music: Vec<f32> = (0..48_000)
        .map(|i| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (i as f32 * 0.02).sin() * 0.5 + (s >> 8) as f32 / 8_388_608.0 * 0.01
        })
        .collect();
    let two = [music.clone(), vec![1.0; 48_000]];
    let bytes = flac_bytes_16(&two, 48_000, &mut dither()).unwrap();
    let mut flac = claxon::FlacReader::new(&bytes[..]).unwrap();
    assert_eq!(flac.streaminfo().bits_per_sample, 16);
    let got: Vec<i32> = flac.samples().map(Result::unwrap).collect();
    for (pair, x) in got.chunks(2).zip(&music) {
        assert!((f64::from(pair[0]) - f64::from(*x) * 32_767.0).abs() <= 1.5);
        assert!((32_766..=32_767).contains(&pair[1]), "full scale never wraps");
    }
    let whole = flac_bytes(&[&music, &music], 48_000).unwrap().len();
    let half = flac_bytes_16(&[&music, &music], 48_000, &mut dither()).unwrap().len();
    assert!(half * 100 < whole * 65, "{half} of {whole}");
}

#[test]
fn flac_refuses_what_it_cant_hold() {
    let z = vec![0f32; 4];
    assert!(matches!(flac_bytes(&[&z, &z, &z], 48000), Err(Error::Channels)));
    assert!(matches!(flac_bytes(&[&z], 0), Err(Error::Unsupported(_))));
}

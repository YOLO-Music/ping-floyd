//! pf-files against today's TypeScript: the fixtures `tests/fixtures/gen.mjs` wrote by running `renderer/mp3.ts`,
//! `desktop/export-file.ts` and the jam Export's mixdown on the same integer-made inputs as here.
use std::collections::HashMap;
use std::path::PathBuf;

use pf_files::{Depth, MixClip, MixTrack, clamp, encode_mp3, mixdown, wav_bytes};

fn fixture(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// The same bytes, or where they first differ.
fn same(name: &str, got: &[u8]) {
    let want = fixture(name);
    let at = got.iter().zip(&want).position(|(a, b)| a != b);
    assert!(
        at.is_none() && got.len() == want.len(),
        "{name}: {} bytes vs {}, first difference at {at:?}",
        got.len(),
        want.len()
    );
}

fn lcg(seed: u32) -> impl FnMut() -> u32 {
    let mut s = seed;
    move || {
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        s
    }
}
fn noise(r: &mut impl FnMut() -> u32) -> f64 {
    f64::from(r() >> 8) / 8_388_608.0 - 1.0
}
fn saw(i: usize, p: usize) -> f64 {
    ((i % p) as f64 / p as f64) * 2.0 - 1.0
}

fn mp3_input(nch: usize, n: usize, seed: u32) -> Vec<Vec<f32>> {
    let mut r = lcg(seed);
    let mut ch = vec![vec![0f32; n]; nch];
    for i in 0..n {
        let part = i * 4 / n;
        for (c, x) in ch.iter_mut().enumerate() {
            x[i] = match part {
                0 => 0.0,
                1 => 0.5 * saw(i, 109) + 0.1 * noise(&mut r),
                2 => 0.4 * noise(&mut r),
                _ => 0.9 * saw(i, 37 + 10 * c),
            } as f32;
        }
    }
    ch
}

#[test]
fn mp3_matches_mp3_ts() {
    for (name, nch, rate, kbps, n, seed) in [
        ("mp3-a", 2, 48000, 192, 19200, 1),
        ("mp3-b", 1, 44100, 128, 11025, 2),
        ("mp3-c", 2, 44100, 320, 8820, 3),
        ("mp3-d", 2, 48000, 256, 1, 4),
        ("mp3-e", 1, 48000, 320, 4800, 5),
    ] {
        let mut ch = mp3_input(nch, n, seed);
        if name == "mp3-c" {
            ch[0][100] = f32::NAN;
            ch[1][200] = 1.75;
            ch[0][300] = f32::INFINITY;
        }
        let mut last = 0.0;
        let mp3 = encode_mp3(&ch, rate, kbps, &mut |p| last = p).unwrap();
        same(&format!("{name}.mp3"), &mp3);
        assert!((last - 1.0f64).abs() < f64::EPSILON, "{name}: progress ends at 1");
    }
}

#[test]
fn mp3_refuses_what_it_cant_encode() {
    let ch = vec![vec![0f32; 10]; 3];
    assert!(encode_mp3(&ch, 48000, 192, &mut |_| {}).is_err());
    assert!(encode_mp3(&[vec![0f32; 10], vec![0f32; 9]], 48000, 192, &mut |_| {}).is_err());
    assert!(encode_mp3(&[vec![0f32; 10]], 32000, 192, &mut |_| {}).is_err());
    assert!(encode_mp3(&[vec![0f32; 10]], 48000, 160, &mut |_| {}).is_err());
}

fn wav_input(nch: usize, n: usize, seed: u32) -> Vec<Vec<f32>> {
    let mut r = lcg(seed);
    let mut ch = vec![vec![0f32; n]; nch];
    for i in 0..n {
        for x in &mut ch {
            x[i] = (1.3 * noise(&mut r)) as f32;
        }
    }
    ch[0][5..10].copy_from_slice(&[f32::NAN, -0.0, 1.0, -1.0, f32::INFINITY]);
    clamp(&mut ch);
    ch
}

#[test]
fn wav_matches_export_file_ts() {
    let mut r = lcg(99);
    let mut rand = || f64::from(r()) / 4_294_967_296.0;
    let none = &mut || unreachable!("no dither at 24 bits");
    same(
        "wav-16.wav",
        &wav_bytes(&wav_input(2, 300, 6), Depth::Int16, 48000, &mut rand).unwrap(),
    );
    same(
        "wav-24.wav",
        &wav_bytes(&wav_input(2, 300, 6), Depth::Int24, 48000, none).unwrap(),
    );
    same(
        "wav-24m.wav",
        &wav_bytes(&wav_input(1, 100, 7), Depth::Int24, 48000, none).unwrap(),
    );
}

#[test]
fn mixdown_matches_jam_export() {
    let json: serde_json::Value = serde_json::from_slice(&fixture("mix.json")).unwrap();
    let num = |v: &serde_json::Value| v.as_f64().unwrap();
    let int = |v: &serde_json::Value| v.as_u64().unwrap();
    let mut bufs = HashMap::new();
    for (k, v) in json["buffers"].as_object().unwrap() {
        let (nch, n, seed) = (int(&v[0]) as usize, int(&v[1]) as usize, int(&v[2]) as u32);
        let mut r = lcg(seed);
        let mut ch = vec![vec![0f32; n]; nch];
        for i in 0..n {
            for x in &mut ch {
                x[i] = (0.5 * noise(&mut r)) as f32;
            }
        }
        bufs.insert(k.clone(), ch);
    }
    let tracks: Vec<MixTrack> = json["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| MixTrack {
            gain: num(&t["gain"]),
            pan: num(&t["pan"]),
            stereo: t["stereo"].as_bool().unwrap(),
            clips: t["clips"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| MixClip {
                    audio: &bufs[c["blob"].as_str().unwrap()],
                    start: int(&c["start"]),
                    in_: int(&c["in"]),
                    length: int(&c["length"]),
                    gain: num(&c["gain"]),
                    fade_in: int(&c["fadeIn"]),
                    fade_out: int(&c["fadeOut"]),
                })
                .collect(),
        })
        .collect();
    let [l, r] = mixdown(&tracks, int(&json["from"]), int(&json["to"])).unwrap();
    let got: Vec<u8> = l.iter().chain(&r).flat_map(|x| x.to_le_bytes()).collect();
    same("mix.f32", &got);
}

//! The jam room's Export and drag out (#1007) against today's: the mixdown of a song in today's JSON matches the
//! render pf-files' `tests/fixtures/gen.mjs` made with today's jam Export (playable, levelPoints, the track chain).
#![allow(clippy::unwrap_used)]
use std::collections::HashMap;

use pf_core::jam::export::{
    ExportError, Format, cycle, encode, file_name, jobs, normalize, parts, peak, plain_clip, region, render, song_end,
    write_new,
};
use serde_json::{Value, json};

fn lcg(seed: u32) -> impl FnMut() -> u32 {
    let mut s = seed;
    move || {
        s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        s
    }
}

/// gen.mjs's buffers: 0.5 × LCG noise, `nch` channels of `n` samples.
fn bufs() -> HashMap<String, Vec<Vec<f32>>> {
    [
        ("s1", 2, 2500, 10),
        ("s2", 2, 2000, 11),
        ("m1", 1, 1500, 12),
        ("m2", 1, 1500, 13),
    ]
    .into_iter()
    .map(|(k, nch, n, seed)| {
        let mut r = lcg(seed);
        let mut ch = vec![vec![0f32; n]; nch];
        for i in 0..n {
            for x in &mut ch {
                x[i] = (0.5 * (f64::from(r() >> 8) / 8_388_608.0 - 1.0)) as f32;
            }
        }
        (k.to_owned(), ch)
    })
    .collect()
}

/// gen.mjs's song, as the room keeps it.
fn song() -> Value {
    json!({ "name": "Tune", "bpm": 120, "beats": 4, "tracks": [
        { "id": 1, "name": "Gtr", "gain": 0.8, "pan": -0.3, "stereo": true, "mute": false, "clips": [
            { "id": 11, "blob": "s1", "start": 500, "in": 100, "length": 2000, "gain": 1.5, "fadeIn": 300, "fadeOut": 400 },
            { "id": 12, "blob": "m1", "start": 2600, "in": 0, "length": 5000 }] },
        { "id": 2, "name": "Vox", "gain": 1.2, "pan": 0.5, "stereo": false, "mute": false, "clips": [
            { "id": 21, "blob": "s2", "start": 1200, "in": 0, "length": 1800, "fadeOut": 250 },
            { "id": 22, "blob": "m2", "start": 1500, "in": 50, "length": 1000, "gain": 0.7, "fadeIn": 100 },
            { "id": 23, "blob": "s1", "start": 2800, "in": 0, "length": 1200, "fadeIn": 50, "fadeOut": 80,
              "lanes": [{ "start": 2800, "in": 0, "length": 1200 }, { "start": 2800, "in": 0, "length": 1200, "blob": "s2" }],
              "comp": [{ "lane": 0, "from": 0 }, { "lane": 1, "from": 600 }] }] },
        { "id": 4, "name": "Keys", "gain": 0.9, "pan": 0.2, "stereo": true, "mute": false, "clips": [
            { "id": 41, "blob": "m2", "start": 1000, "in": 0, "length": 4800, "fadeIn": 2000 },
            { "id": 42, "blob": "s2", "start": 3000, "in": 0, "length": 4000, "fadeIn": 1500, "fadeOut": 1500 }] },
        { "id": 3, "name": "Muted", "gain": 1, "pan": 0, "stereo": true, "mute": true, "clips": [
            { "id": 31, "blob": "s1", "start": 1000, "in": 0, "length": 1000 }] }
    ]})
}

fn mix(song: &Value, only: Option<&Value>, solo: &[Value], from: u64, to: u64) -> [Vec<f32>; 2] {
    let b = bufs();
    render(song, &parts(song, only, solo, from, to), from, to, |p| {
        b.get(&p.blob).map(Vec::as_slice)
    })
    .unwrap()
}

#[test]
fn the_mixdown_matches_todays_render() {
    let [l, r] = mix(&song(), None, &[], 1000, 4000);
    let got: Vec<u8> = l.iter().chain(&r).flat_map(|x| x.to_le_bytes()).collect();
    let want = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pf-files/tests/fixtures/mix.f32"
    ))
    .unwrap();
    assert!(got == want, "the mixdown differs from today's render");
}

#[test]
fn stems_solo_and_ranges() {
    let s = song();
    // a stem per track with audio in the range, the muted one too; the mixdown is one file
    let names: Vec<_> = jobs(&s, true, 1000, 4000, &[])
        .unwrap()
        .into_iter()
        .map(|j| j.name)
        .collect();
    assert_eq!(names, ["Tune - Gtr", "Tune - Vox", "Tune - Keys", "Tune - Muted"]);
    assert_eq!(jobs(&s, false, 1000, 4000, &[]).unwrap().len(), 1);
    assert!(matches!(jobs(&s, true, 100, 400, &[]), Err(ExportError::Nothing)));
    assert!(matches!(
        jobs(&s, false, 0, 30 * 60 * 48_000 + 1, &[]),
        Err(ExportError::TooLong)
    ));

    // the stems sum to the mixdown (the muted one aside)
    let all = mix(&s, None, &[], 1000, 4000);
    let mut sum = [vec![0f32; 3000], vec![0f32; 3000]];
    for id in [1, 2, 4] {
        let stem = mix(&s, Some(&json!(id)), &[], 1000, 4000);
        for ch in 0..2 {
            for (o, x) in sum[ch].iter_mut().zip(&stem[ch]) {
                *o += x;
            }
        }
    }
    for ch in 0..2 {
        assert!(sum[ch].iter().zip(&all[ch]).all(|(a, b)| (a - b).abs() < 1e-6));
    }
    // a muted track's stem plays; your solo is the mixdown's
    assert!(peak(&mix(&s, Some(&json!(3)), &[], 1000, 4000)) > 0.0);
    assert_eq!(
        mix(&s, None, &[json!(4)], 1000, 4000),
        mix(&s, Some(&json!(4)), &[], 1000, 4000)
    );

    assert_eq!(song_end(&s), 7600);
    // 120 bpm 4/4: a bar is 96000 samples; bars 2 to 3.5
    assert_eq!(cycle(&s, 2.0, 3.5), (96_000, 240_000));
}

#[test]
fn a_missing_file_is_refused() {
    let s = song();
    let p = parts(&s, None, &[], 0, 7000);
    assert!(matches!(
        render(&s, &p, 0, 7000, |_| None),
        Err(ExportError::Missing(_))
    ));
}

#[test]
fn normalize_clip_and_encode() {
    let loud = [vec![0.5f32, -2.0, 0.25], vec![0.0, 1.5, f32::NAN]];
    // over 0 dBFS: clipped, clamped
    let (wav, clipped) = encode(loud.clone(), Format::Wav24, false, &mut |_| {}).unwrap();
    assert!(clipped);
    assert_eq!(wav.len(), 44 + 3 * 2 * 3);
    assert_eq!(&wav[44 + 6..44 + 9], &[0x01, 0x00, 0x80]); // -2 clamped to -1: -(2^23 - 1)
    // normalized: the peak at −1 dBFS, not clipped
    let mut n = loud.to_vec();
    normalize(&mut n, -1.0);
    assert!((f64::from(peak(&n)) - 10f64.powf(-0.05)).abs() < 1e-6);
    assert!(!encode(loud.clone(), Format::Mp3(192), true, &mut |_| {}).unwrap().1);
    // silence stays silence
    // an infinite sample can't zero the file
    let mut inf = vec![vec![0.5f32, f32::INFINITY]];
    normalize(&mut inf, -1.0);
    assert!((inf[0][0] - 0.5).abs() < 1e-9);
    let mut quiet = vec![vec![1e-6f32; 4]];
    normalize(&mut quiet, -1.0);
    assert!(quiet[0].iter().all(|&x| x.to_bits() == 1e-6f32.to_bits()));
    // MP3 gives its progress; a bitrate it can't make is an error
    let mut last = 0.0;
    let (mp3, _) = encode(loud.clone(), Format::Mp3(320), false, &mut |p| last = p).unwrap();
    assert!(mp3.len() > 100 && (last - 1.0f64).abs() < 1e-9);
    assert!(encode(loud, Format::Mp3(100), false, &mut |_| {}).is_err());
    assert_eq!((Format::Wav16.ext(), Format::Mp3(128).ext()), ("wav", "mp3"));
}

#[test]
fn a_region_dragged_out() {
    let s = song();
    let t = &s["tracks"][1];
    assert!(plain_clip(&json!({ "blob": "x", "start": 5, "length": 10 })));
    assert!(!plain_clip(&t["clips"][0]) && !plain_clip(&t["clips"][2]));
    assert!(!plain_clip(
        &json!({ "blob": "x", "start": 5, "length": 10, "notes": [[0, 480, 60, 100]] })
    ));
    // its window, fades and comp at unity and centre: the track's own gain, pan and mono don't apply
    let (name, one, from, to) = region(&s, t, &t["clips"][2]);
    assert_eq!((name.as_str(), from, to), ("Tune - Vox - bar 1", 2800, 4000));
    let [l, r] = mix(&one, None, &[], from, to);
    assert_eq!(l.len(), 1200);
    assert!(l != r && peak(std::slice::from_ref(&l)) > 0.0);
    let (_, _, from, _) = region(&s, t, &json!({ "start": 96_000 * 3, "length": 1 }));
    assert_eq!(from, 288_000);
    assert_eq!(region(&s, t, &json!({ "start": 96_000 * 3 })).0, "Tune - Vox - bar 4");
}

#[test]
fn file_names_as_export_file_ts() {
    for (a, b) in [
        ("My song", "My song"),
        ("a/b\\c:d*e?f\"g<h>i|j", "a_b_c_d_e_f_g_h_i_j"),
        ("../../etc/passwd", "_.._etc_passwd"),
        ("  ..hidden. ", "hidden"),
        ("", "Song"),
        ("...", "Song"),
        ("CON", "_CON"),
        ("nul.x", "_nul.x"),
        ("Com1 .tar.gz", "_Com1 .tar.gz"),
        ("lpt²", "_lpt²"),
        ("conout$", "_conout$"),
        ("console", "console"),
        ("com10", "com10"),
        ("tab\there\nnew", "tab_here_new"),
    ] {
        assert_eq!(file_name(a), b, "{a:?}");
    }
    assert_eq!(file_name(&"x".repeat(200)).len(), 80);
    assert_eq!(file_name(&"🎸".repeat(100)).chars().count(), 40);
}

#[test]
fn write_new_never_overwrites() {
    let dir = std::env::temp_dir().join(format!("pf-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let names: Vec<_> = [b"a", b"b", b"c"]
        .iter()
        .map(|b| write_new(&dir, "Song", "wav", *b).unwrap())
        .collect();
    let base: Vec<_> = names
        .iter()
        .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(base, ["Song.wav", "Song (2).wav", "Song (3).wav"]);
    assert_eq!(std::fs::read(&names[0]).unwrap(), b"a");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn pieces_split_at_a_fraction_still_meet() {
    let one = vec![vec![1f32; 3000]];
    let s = json!({ "tracks": [{ "id": 1, "gain": 1, "pan": 0, "stereo": true, "clips": [
        { "id": 1, "blob": "a", "start": 0.4, "in": 0, "length": 1000.2 },
        { "id": 2, "blob": "a", "start": 1000.6, "in": 0, "length": 999.4 }] }] });
    let [l, _] = render(&s, &parts(&s, None, &[], 0, 2000), 0, 2000, |_| Some(one.as_slice())).unwrap();
    assert!(
        l[1..2000].iter().all(|&x| x > 0.0),
        "a gap at {:?}",
        l.iter().position(|&x| x == 0.0)
    );
    assert_eq!(song_end(&s), 2000);
}

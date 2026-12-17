//! Decoding a clip Media Foundation's own encoder makes here (H.264 + AAC in MP4), and broken files. Nothing plays.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT,
    MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSinkWriterFromURL, MFMediaType_Audio, MFMediaType_Video, MFVideoFormat_H264, MFVideoFormat_RGB32,
    MFVideoInterlace_Progressive,
};
use windows::core::HSTRING;

use super::*;

const W: u32 = 64;
const H: u32 = 48;
const FPS: u32 = 10;
const FRAMES: u32 = 10;
/// The source's own rate: the reader resamples it to 48 kHz.
const SRC_RATE: u32 = 44_100;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pf-win-video-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn media(major: &GUID, sub: &GUID) -> IMFMediaType {
    // SAFETY: a new media type; GUID pointers to statics.
    unsafe {
        let m = MFCreateMediaType().unwrap();
        m.SetGUID(&MF_MT_MAJOR_TYPE, major).unwrap();
        m.SetGUID(&MF_MT_SUBTYPE, sub).unwrap();
        m
    }
}

fn video_type(sub: &GUID) -> IMFMediaType {
    let m = media(&MFMediaType_Video, sub);
    // SAFETY: GUID pointers to statics.
    unsafe {
        m.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(W) << 32) | u64::from(H))
            .unwrap();
        m.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(FPS) << 32) | 1).unwrap();
        m.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1).unwrap();
        m.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .unwrap();
    }
    m
}

fn audio_type(sub: &GUID, bytes_per_sec: u32) -> IMFMediaType {
    let m = media(&MFMediaType_Audio, sub);
    // SAFETY: GUID pointers to statics.
    unsafe {
        m.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SRC_RATE).unwrap();
        m.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2).unwrap();
        m.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).unwrap();
        m.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_sec).unwrap();
        if *sub == MFAudioFormat_PCM {
            m.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4).unwrap();
        }
    }
    m
}

/// One sample of `bytes` at `at`, lasting `len` (100 ns units).
fn sample(bytes: &[u8], at: i64, len: i64) -> windows::Win32::Media::MediaFoundation::IMFSample {
    // SAFETY: the buffer is locked for exactly its own length while we copy into it.
    unsafe {
        let buf = MFCreateMemoryBuffer(bytes.len() as u32).unwrap();
        let mut data = std::ptr::null_mut();
        buf.Lock(&raw mut data, None, None).unwrap();
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        buf.Unlock().unwrap();
        buf.SetCurrentLength(bytes.len() as u32).unwrap();
        let s = MFCreateSample().unwrap();
        s.AddBuffer(&buf).unwrap();
        s.SetSampleTime(at).unwrap();
        s.SetSampleDuration(len).unwrap();
        s
    }
}

/// A 1 s clip: the top half red, the bottom half blue, and a 440 Hz tone in stereo.
fn make_clip(path: &Path) {
    mf().unwrap();
    // SAFETY: every interface is live; the writer finalizes the file before it drops.
    unsafe {
        let w = MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, None).unwrap();
        let out = video_type(&MFVideoFormat_H264);
        out.SetUINT32(&MF_MT_AVG_BITRATE, 400_000).unwrap();
        let v = w.AddStream(&out).unwrap();
        let input = video_type(&MFVideoFormat_RGB32);
        input.SetUINT32(&MF_MT_DEFAULT_STRIDE, W * 4).unwrap(); // top down
        w.SetInputMediaType(v, &input, None).unwrap();
        let a = w.AddStream(&audio_type(&MFAudioFormat_AAC, 16_000)).unwrap();
        w.SetInputMediaType(a, &audio_type(&MFAudioFormat_PCM, SRC_RATE * 4), None)
            .unwrap();
        w.BeginWriting().unwrap();
        let mut frame = Vec::new();
        for y in 0..H {
            for _ in 0..W {
                frame.extend_from_slice(if y < H / 2 {
                    &[0, 0, 220, 255]
                } else {
                    &[220, 0, 0, 255]
                });
            }
        }
        let tick = 10_000_000 / i64::from(FPS);
        for i in 0..i64::from(FRAMES) {
            w.WriteSample(v, &sample(&frame, i * tick, tick)).unwrap();
        }
        let pcm: Vec<u8> = (0..SRC_RATE)
            .flat_map(|n| {
                let s = ((f64::from(n) * 440.0 * std::f64::consts::TAU / f64::from(SRC_RATE)).sin() * 8000.0) as i16;
                [s.to_le_bytes(), s.to_le_bytes()].concat()
            })
            .collect();
        w.WriteSample(a, &sample(&pcm, 0, 10_000_000)).unwrap();
        w.Finalize().unwrap();
    }
}

fn near(px: &[u8], want: [u8; 3]) -> bool {
    px.iter().zip(want).all(|(&a, b)| a.abs_diff(b) <= 48)
}

#[test]
fn decodes_a_clip_mf_made_frame_by_frame_with_its_sound() {
    let path = scratch("clip.mp4");
    make_clip(&path);
    let mut v = ClipReader::open(&path, 0.0, 640).unwrap();
    assert_eq!(v.size(), (W, H));
    assert!((v.fps() - f64::from(FPS)).abs() < 0.5, "{}", v.fps());
    assert!((v.length - 1.0).abs() < 0.15, "{}", v.length);
    let mut times = Vec::new();
    while let Some(f) = v.next_frame() {
        assert_eq!((f.width, f.height, f.bgra.len()), (W, H, (W * H * 4) as usize));
        if times.is_empty() {
            let at_xy = |x: u32, y: u32| &f.bgra[((y * W + x) * 4) as usize..][..4];
            assert!(near(at_xy(W / 2, H / 4), [0, 0, 220]), "top {:?}", at_xy(W / 2, H / 4));
            assert!(
                near(at_xy(W / 2, 3 * H / 4), [220, 0, 0]),
                "bottom {:?}",
                at_xy(W / 2, 3 * H / 4)
            );
            assert_eq!(at_xy(0, 0)[3], 255);
        }
        times.push(f.at_ms);
    }
    assert_eq!(times.len(), FRAMES as usize);
    assert!(times.windows(2).all(|t| t[0] < t[1]), "{times:?}");
    // back to the start: the first picture again; from 0.5 s: the picture showing at 0.5 s first
    v.seek(0.0).unwrap();
    assert_eq!(v.next_frame().map(|f| f.at_ms), Some(times[0]));
    let mut half = ClipReader::open(&path, 0.5, 640).unwrap();
    assert_eq!(half.next_frame().map(|f| f.at_ms), Some(500));
    // scaled to fit the long side
    let mut small = ClipReader::open(&path, 0.0, 32).unwrap();
    assert_eq!(small.size(), (32, 24));
    let f = small.next_frame().unwrap();
    assert_eq!((f.width, f.height, f.bgra.len()), (32, 24, 32 * 24 * 4));
    let [l, r] = clip_sound(&path, 60).unwrap().expect("the clip has sound");
    assert_eq!(l.len(), r.len());
    // AAC adds priming and pads the end: about a second at 48 kHz
    assert!((40_000..60_000).contains(&l.len()), "{}", l.len());
    let peak = l.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!((0.1..0.5).contains(&peak), "{peak}");
    assert_eq!(clip_sound(&path, 0), Err("Too long to play here: download it".into()));
    drop((v, half, small));
    let _ = std::fs::remove_file(path);
}

#[test]
fn broken_files_are_errors_not_panics() {
    assert!(ClipReader::open(&scratch("missing.mp4"), 0.0, 640).is_err());
    assert!(clip_sound(&scratch("missing.mp4"), 60).is_err());
    let empty = scratch("empty.mp4");
    std::fs::write(&empty, b"").unwrap();
    assert!(ClipReader::open(&empty, 0.0, 640).is_err());
    let junk = scratch("junk.mp4");
    let bytes: Vec<u8> = (0..20_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    std::fs::write(&junk, bytes).unwrap();
    let err = ClipReader::open(&junk, 0.0, 640).err().unwrap();
    assert!(err.starts_with("This file doesn't play here"), "{err}");
    assert!(clip_sound(&junk, 60).is_err());
    // a real clip cut short, and one with its middle scrambled: an error or fewer pictures, never a panic
    let whole = scratch("whole.mp4");
    make_clip(&whole);
    let bytes = std::fs::read(&whole).unwrap();
    let cut = scratch("cut.mp4");
    std::fs::write(&cut, &bytes[..bytes.len() / 2]).unwrap();
    let mut scrambled = bytes.clone();
    for b in scrambled.iter_mut().skip(bytes.len() / 3).take(bytes.len() / 3) {
        *b ^= 0x5a;
    }
    let bad = scratch("scrambled.mp4");
    std::fs::write(&bad, scrambled).unwrap();
    for p in [&cut, &bad] {
        if let Ok(mut v) = ClipReader::open(p, 0.0, 640) {
            for _ in 0..100 {
                let Some(f) = v.next_frame() else { break };
                assert_eq!(f.bgra.len(), (f.width * f.height * 4) as usize);
            }
        }
        let _ = clip_sound(p, 60);
    }
    for p in [empty, junk, whole, cut, bad] {
        let _ = std::fs::remove_file(p);
    }
}

#[test]
fn rows_are_copied_only_from_inside_the_buffer() {
    let src: Vec<u8> = (0..32).collect();
    let mut out = Vec::new();
    // 2 rows of 8 bytes, 16 apart
    assert!(copy_rows(&src, 0, 16, 8, 2, &mut out));
    assert_eq!(out, [0, 1, 2, 3, 4, 5, 6, 7, 16, 17, 18, 19, 20, 21, 22, 23]);
    // bottom up: the top row is last
    assert!(copy_rows(&src, 16, -16, 8, 2, &mut out));
    assert_eq!(out[..2], [16, 17]);
    assert!(!copy_rows(&src, 0, 16, 8, 3, &mut out)); // a row past the end
    assert!(!copy_rows(&src, 0, 4, 8, 2, &mut out)); // a pitch under the row
    assert!(!copy_rows(&src, 8, -16, 8, 2, &mut out)); // before the start
    assert!(!copy_rows(&src, isize::MAX, 16, 8, 2, &mut out));
}

#[test]
fn a_picture_turns_clockwise() {
    // 2×1: a, b
    let (a, b) = ([1u8, 1, 1, 1], [2u8, 2, 2, 2]);
    let src = [a, b].concat();
    let mut out = Vec::new();
    turn(&src, 2, 1, 90, &mut out);
    assert_eq!(out, [a, b].concat()); // 1×2: a over b
    turn(&src, 2, 1, 180, &mut out);
    assert_eq!(out, [b, a].concat());
    turn(&src, 2, 1, 270, &mut out);
    assert_eq!(out, [b, a].concat()); // 1×2: b over a
    assert!(fits(MAX_SIDE, 1).is_ok() && fits(MAX_SIDE + 1, 1).is_err() && fits(0, 5).is_err());
    assert_eq!(
        say(&fits(MAX_SIDE + 1, 1).unwrap_err()),
        "Too big to play here: download it"
    );
    assert_eq!(
        (fit(1920, 1080, 640), fit(1080, 1920, 640), fit(320, 200, 640)),
        ((640, 360), (360, 640), (320, 200))
    );
    assert_eq!(fit(5000, 1, 640), (640, 1));
}

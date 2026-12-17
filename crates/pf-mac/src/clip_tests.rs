#![allow(clippy::unwrap_used, clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
//! Decode tests on short clips made here: the pictures by `AVFoundation`'s own writer (H.264 in MP4), the sound as a
//! plain WAV. Nothing plays.
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::{
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVAssetWriterStatus, AVFileTypeMPEG4,
    AVMediaTypeVideo, AVVideoCodecKey, AVVideoCodecTypeH264, AVVideoHeightKey, AVVideoWidthKey,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::CMTime;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};

use super::*;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pf-mac-clip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    let _ = std::fs::remove_file(&p);
    p
}

/// Frame `i`'s colour: red rises, blue falls (BGRA).
fn colour(i: usize, n: usize) -> [u8; 4] {
    let r = (i * 255 / (n - 1).max(1)) as u8;
    [255 - r, 0, r, 255]
}

/// `n` frames of `w` × `h` at `fps`, each one flat colour, H.264 in MP4.
fn write_clip(path: &Path, w: usize, h: usize, n: usize, fps: i32) {
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap()));
    // SAFETY: a writer, its input and adaptor made here, used as documented, on this thread only.
    unsafe {
        let writer = AVAssetWriter::assetWriterWithURL_fileType_error(&url, AVFileTypeMPEG4.unwrap()).unwrap();
        let (wn, hn) = (NSNumber::new_usize(w), NSNumber::new_usize(h));
        let keys = [
            AVVideoCodecKey.unwrap(),
            AVVideoWidthKey.unwrap(),
            AVVideoHeightKey.unwrap(),
        ];
        let codec: &AnyObject = AVVideoCodecTypeH264.unwrap().as_ref();
        let values: [&AnyObject; 3] = [codec, wn.as_ref(), hn.as_ref()];
        let settings: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::from_slices(&keys, &values);
        let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
            AVMediaTypeVideo.unwrap(),
            Some(&settings),
        );
        let adaptor =
            AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(
                &input, None,
            );
        writer.addInput(&input);
        assert!(writer.startWriting());
        writer.startSessionAtSourceTime(CMTime::new(0, fps));
        for i in 0..n {
            while !input.isReadyForMoreMediaData() {
                assert_ne!(writer.status(), AVAssetWriterStatus::Failed, "{:?}", writer.error());
                std::thread::sleep(Duration::from_millis(1));
            }
            let pb = pixel_buffer(w, h, colour(i, n));
            assert!(adaptor.appendPixelBuffer_withPresentationTime(&pb, CMTime::new(i as i64, fps)));
        }
        input.markAsFinished();
        let (tx, rx) = std::sync::mpsc::channel();
        let done = block2::RcBlock::new(move || {
            let _ = tx.send(());
        });
        writer.finishWritingWithCompletionHandler(&done);
        rx.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(writer.status(), AVAssetWriterStatus::Completed);
    }
}

fn pixel_buffer(w: usize, h: usize, px: [u8; 4]) -> CFRetained<CVPixelBuffer> {
    let mut out: *mut CVPixelBuffer = std::ptr::null_mut();
    // SAFETY: a new BGRA buffer of `w` × `h`, locked while its rows (`stride` bytes apart, `w * 4` used) are filled.
    unsafe {
        assert_eq!(
            CVPixelBufferCreate(None, w, h, kCVPixelFormatType_32BGRA, None, NonNull::from(&mut out)),
            0
        );
        let pb = CFRetained::from_raw(NonNull::new(out).unwrap());
        assert_eq!(CVPixelBufferLockBaseAddress(&pb, CVPixelBufferLockFlags(0)), 0);
        let (base, stride) = (
            CVPixelBufferGetBaseAddress(&pb).cast::<u8>(),
            CVPixelBufferGetBytesPerRow(&pb),
        );
        for y in 0..h {
            let row = std::slice::from_raw_parts_mut(base.add(y * stride), w * 4);
            for p in row.as_chunks_mut::<4>().0 {
                *p = px;
            }
        }
        CVPixelBufferUnlockBaseAddress(&pb, CVPixelBufferLockFlags(0));
        pb
    }
}

/// A mono 16-bit WAV at `rate` of `secs` of a 440 Hz tone at half scale.
fn write_wav(path: &Path, rate: u32, secs: f64) {
    let n = (f64::from(rate) * secs) as u32;
    let mut b = Vec::new();
    let data = n * 2;
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for i in 0..n {
        let v = (f64::from(i) / f64::from(rate) * 440.0 * std::f64::consts::TAU).sin() * 16_384.0;
        b.extend_from_slice(&(v as i16).to_le_bytes());
    }
    std::fs::write(path, b).unwrap();
}

#[test]
fn a_clip_decodes_frame_by_frame_in_order_scaled_to_fit() {
    let p = scratch("ten.mp4");
    write_clip(&p, 320, 240, 10, 10);
    let mut r = ClipReader::open(&p, 0.0, 160).unwrap();
    assert!((r.length - 1.0).abs() < 0.05, "a second long: {}", r.length);
    let mut frames = Vec::new();
    while let Some(f) = r.next_frame() {
        frames.push(f);
    }
    assert_eq!(frames.len(), 10);
    for (i, f) in frames.iter().enumerate() {
        assert_eq!((f.width, f.height), (160, 120), "fit into 160 px");
        assert_eq!(f.bgra.len(), 160 * 120 * 4);
        assert_eq!(f.at_ms, i as u64 * 100);
        // H.264 is lossy: the middle pixel is near the frame's colour
        let mid = &f.bgra[(60 * 160 + 80) * 4..][..4];
        let want = colour(i, 10);
        assert!(
            mid.iter().zip(want).all(|(&a, b)| a.abs_diff(b) < 24),
            "frame {i}: {mid:?} vs {want:?}"
        );
    }
    std::fs::remove_file(&p).unwrap();
}

#[test]
fn a_seek_opens_the_clip_from_that_second() {
    let p = scratch("seek.mp4");
    write_clip(&p, 64, 48, 20, 10);
    let mut r = ClipReader::open(&p, 1.0, 640).unwrap();
    let f = r.next_frame().unwrap();
    assert_eq!((f.width, f.height), (64, 48), "small stays its size");
    assert!((900..=1000).contains(&f.at_ms), "starts near 1 s: {}", f.at_ms);
    assert_eq!(
        std::iter::from_fn(|| r.next_frame()).count() + 1,
        (2000 - f.at_ms as usize) / 100
    );
    // a clip has no sound: none, not an error
    assert_eq!(clip_sound(&p, 60).unwrap(), None);
    std::fs::remove_file(&p).unwrap();
}

#[test]
fn the_sound_comes_whole_at_48_khz_stereo_and_a_long_one_is_refused() {
    let p = scratch("tone.wav");
    write_wav(&p, 44_100, 1.5);
    let [l, r] = clip_sound(&p, 60).unwrap().unwrap();
    assert!((l.len() as i64 - 72_000).abs() < 600, "1.5 s at 48 kHz: {}", l.len());
    assert_eq!(l, r, "mono on both sides");
    let peak = l.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!((0.45..0.55).contains(&peak), "half scale: {peak}");
    assert!(ClipReader::open(&p, 0.0, 640).is_err(), "no picture");
    assert!(clip_sound(&p, 1).unwrap_err().starts_with("Too long"));
    assert!(ClipReader::open(&scratch("missing.mp4"), 0.0, 640).is_err());
    std::fs::remove_file(&p).unwrap();
}

#[test]
fn quarter_turns_stand_a_phone_clip_upright() {
    // 2 × 1: A B, stored on its side
    let (a, b) = ([1, 1, 1, 1], [2, 2, 2, 2]);
    let px: Vec<u8> = [a, b].concat();
    assert_eq!(Turn::of(0., 1., -1., 0.), Turn::Right);
    assert_eq!(Turn::of(0., -1., 1., 0.), Turn::Left);
    assert_eq!(Turn::of(-1., 0., 0., -1.), Turn::Half);
    assert_eq!(Turn::Right.apply(2, 1, px.clone()), (1, 2, [a, b].concat()));
    assert_eq!(Turn::Left.apply(2, 1, px.clone()), (1, 2, [b, a].concat()));
    assert_eq!(Turn::Half.apply(2, 1, px.clone()), (2, 1, [b, a].concat()));
    assert_eq!(Turn::of(1., 0., 0., 1.).apply(2, 1, px.clone()), (2, 1, px));
    assert_eq!(fit(1920., 1080., 640), (640, 360));
    assert_eq!(fit(64., 48., 640), (64, 48));
}

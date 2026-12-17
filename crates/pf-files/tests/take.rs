//! The take writers: fed in odd blocks as the engine's disk thread would, they end as the whole-file writers' bytes.
#![allow(clippy::unwrap_used, reason = "tests")]
use std::io::Cursor;

use pf_files::{Depth, Error, FlacTake, WavTake, flac_bytes, wav_bytes};

fn music(n: usize) -> Vec<Vec<f32>> {
    let mut s = 7u32;
    let mut noise = move || {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        (s as f32 / u32::MAX as f32 - 0.5) * 0.01
    };
    let l: Vec<f32> = (0..n).map(|i| (i as f32 * 0.03).sin() * 0.6 + noise()).collect();
    let mut r: Vec<f32> = l.iter().map(|x| -x * 0.5).collect();
    r[10] = f32::NAN;
    r[11] = 3.0; // clamped
    vec![l, r]
}

/// The channels in blocks of the sizes given, round and round.
fn blocks(ch: &[Vec<f32>], sizes: &[usize], mut put: impl FnMut(&[&[f32]])) {
    let (mut at, mut k) = (0, 0);
    while at < ch[0].len() {
        let n = sizes[k % sizes.len()].min(ch[0].len() - at);
        let b: Vec<&[f32]> = ch.iter().map(|c| &c[at..at + n]).collect();
        put(&b);
        at += n;
        k += 1;
    }
}

#[test]
fn a_flac_take_in_blocks_is_the_whole_files_bytes() {
    for n in [0, 100, 4096, 4097, 3 * 4096 + 1234] {
        let ch = music(n.max(12));
        let ch: Vec<Vec<f32>> = ch.into_iter().map(|c| c[..n].to_vec()).collect();
        let mut t = FlacTake::new(Cursor::new(Vec::new()), 2, 48_000).unwrap();
        blocks(&ch, &[64, 1000, 4096, 7], |b| t.write(b).unwrap());
        assert_eq!(t.frames(), n as u64);
        let got = t.finish().unwrap().into_inner();
        assert_eq!(got, flac_bytes(&ch, 48_000).unwrap(), "{n} samples");
        let flac = claxon::FlacReader::new(&got[..]).unwrap();
        assert_eq!(flac.streaminfo().samples, (n > 0).then_some(n as u64)); // 0 reads as "not known"
    }
}

#[test]
fn a_cut_off_flac_take_reads_back_its_synced_frames() {
    let ch = music(3 * 4096 + 500);
    let mut file = Cursor::new(Vec::new());
    let mut t = FlacTake::new(&mut file, 2, 48_000).unwrap();
    t.write(&ch).unwrap();
    t.sync().unwrap();
    drop(t); // a crash: the last 500 samples never made a frame
    let bytes = file.into_inner();
    let mut flac = claxon::FlacReader::new(&bytes[..]).unwrap();
    assert_eq!(flac.streaminfo().samples, Some(3 * 4096));
    let got: Vec<i32> = flac.samples().map(Result::unwrap).collect();
    assert_eq!(got.len(), 2 * 3 * 4096, "every whole frame, read to the end");
}

#[test]
fn a_wav_take_is_the_whole_files_bytes_and_a_cut_off_one_says_nothing_wrong() {
    let ch = music(5000);
    let mut t = WavTake::new(Cursor::new(Vec::new()), 2, 48_000).unwrap();
    blocks(&ch, &[128, 999], |b| t.write(b).unwrap());
    assert_eq!(t.frames(), 5000);
    let want = wav_bytes(&ch, Depth::Int24, 48_000, &mut || 0.0).unwrap();
    // before the end: the header says 0 bytes of data (a crash leaves that; readers count the file), the samples are in
    let mut file = Cursor::new(Vec::new());
    let mut crashed = WavTake::new(&mut file, 2, 48_000).unwrap();
    crashed.write(&ch).unwrap();
    drop(crashed); // never finished
    let file = file.into_inner();
    assert_eq!((&file[40..44], &file[44..]), (&[0u8; 4][..], &want[44..]));
    let mut synced = WavTake::new(Cursor::new(Vec::new()), 2, 48_000).unwrap();
    synced.write(&ch).unwrap();
    synced.sync().unwrap();
    synced.write(&[&ch[0][..1], &ch[1][..1]]).unwrap(); // after a sync it goes on at the end
    let synced = synced.finish().unwrap().into_inner();
    assert_eq!(&synced[..want.len()][44..], &want[44..]);
    assert_eq!(synced.len(), want.len() + 6);
    assert_eq!(t.finish().unwrap().into_inner(), want);
}

#[test]
fn takes_refuse_what_they_cant_hold() {
    let z = [0.0f32; 4];
    assert!(matches!(
        WavTake::new(Cursor::new(Vec::new()), 3, 48_000),
        Err(Error::Channels)
    ));
    assert!(matches!(
        FlacTake::new(Cursor::new(Vec::new()), 0, 48_000),
        Err(Error::Channels)
    ));
    assert!(matches!(
        FlacTake::new(Cursor::new(Vec::new()), 1, 0),
        Err(Error::Unsupported(_))
    ));
    let mut t = FlacTake::new(Cursor::new(Vec::new()), 2, 48_000).unwrap();
    assert!(
        matches!(t.write(&[&z[..]]), Err(Error::Channels)),
        "the channels it was opened with"
    );
    assert!(
        matches!(t.write(&[&z[..], &z[..2]]), Err(Error::Channels)),
        "one length"
    );
}

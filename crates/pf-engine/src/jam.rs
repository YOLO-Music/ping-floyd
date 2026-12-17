//! The jam room's song in the engine (#1023): the loader decodes each piece's file off the audio thread
//! (`pf_files::decode_48k`, kept by path across songs), and the [`Player`] mixes the song onto the monitor pair in
//! the callback, with the transport (play, stop, seek, the cycle) and the playhead. Nothing on the audio thread
//! allocates or frees: a song arrives as an `Arc` through a ring and the one it replaces goes back through another.
// shortcut: whole files decoded in memory, as today's Web Audio does; stream from disk if long songs run out of memory.
// shortcut: the playhead is what the callback renders, not what is heard (output latency not taken off); subtract
// the device's output latency once recording (PR C) needs it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::wire::{JamTrack, Request};

/// Messages the ring to the callback holds: far more than the main thread sends between two blocks.
const MESSAGES: usize = 256;
/// Old songs waiting to be dropped by the main thread.
const GARBAGE: usize = 16;

/// A file decoded: planar at 48 kHz, 1 or 2 channels.
type Audio = Arc<Vec<Vec<f32>>>;

/// The song as the callback plays it; positions in samples at 48 kHz.
#[derive(Default)]
pub(crate) struct Song {
    tracks: Vec<Track>,
}

struct Track {
    gain: f32,
    /// `pf_files::mixdown`'s balance: [left, right].
    bal: [f32; 2],
    mono: bool,
    pieces: Vec<Piece>,
}

struct Piece {
    audio: Audio,
    start: u64,
    at: u64,
    /// Cut at the file's end.
    len: u64,
    gain: f64,
    fade_in: u64,
    fade_out: u64,
}

/// To the callback.
pub(crate) enum Msg {
    Song(Arc<Song>),
    Play(f64),
    Stop,
    Seek(f64),
    Loop(Option<(f64, f64)>),
}

/// A position from the wire: a negative or NaN one is 0.
fn sample(x: f64) -> u64 {
    x.round() as u64 // saturates: NaN and below 0 are 0
}

/// Decodes songs' files, keeping each file's audio while a song plays it.
#[derive(Default)]
pub(crate) struct Loader {
    files: HashMap<PathBuf, Audio>,
}

impl Loader {
    /// The song for `tracks`: muted tracks and pieces whose file won't decode are left out (logged; tried again
    /// with the next song).
    pub(crate) fn song(&mut self, tracks: &[JamTrack]) -> Song {
        let (mut files, mut failed) = (HashMap::new(), std::collections::HashSet::new());
        let mut song = Song::default();
        for t in tracks.iter().filter(|t| !t.mute) {
            let mut pieces = Vec::new();
            for p in &t.pieces {
                let audio = match files.get(&p.path) {
                    Some(a) => Some(Arc::clone(a)),
                    None if failed.contains(&p.path) => None,
                    None => self.files.remove(&p.path).or_else(|| decode(&p.path)),
                };
                let Some(audio) = audio else {
                    failed.insert(p.path.clone());
                    continue;
                };
                files.insert(p.path.clone(), Arc::clone(&audio));
                let (at, frames) = (sample(p.at), audio.iter().map(Vec::len).min().unwrap_or(0) as u64);
                pieces.push(Piece {
                    start: sample(p.start),
                    at,
                    len: sample(p.len).min(frames.saturating_sub(at)),
                    gain: p.gain,
                    fade_in: sample(p.fade_in),
                    fade_out: sample(p.fade_out),
                    audio,
                });
            }
            song.tracks.push(Track {
                gain: t.gain as f32,
                bal: [(1.0 - t.pan).min(1.0) as f32, (1.0 + t.pan).min(1.0) as f32],
                mono: t.mono,
                pieces,
            });
        }
        self.files = files; // files no song plays now go
        song
    }
}

fn decode(path: &std::path::Path) -> Option<Audio> {
    let got = std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|b| pf_files::decode_48k(b, path.extension().and_then(|e| e.to_str())).map_err(|e| e.to_string()));
    match got {
        Ok(ch) if !ch.is_empty() => Some(Arc::new(ch)),
        Ok(_) => None,
        Err(e) => {
            eprintln!("jam: {} plays silence: {e}", path.display()); // stderr is engine.log
            None
        }
    }
}

/// The main thread's ends of a callback's [`Player`].
pub(crate) struct Ends {
    pub(crate) tx: Producer<Msg>,
    pub(crate) garbage: Consumer<Arc<Song>>,
}

/// The jam song on the engine's main thread: the loader thread's ends, the running callback's player, and what a
/// reopened device's player gets again (the song, the cycle, the playhead and whether it plays).
pub(crate) struct Control {
    load: Sender<Vec<JamTrack>>,
    loaded: Receiver<Arc<Song>>,
    ends: Option<Ends>,
    song: Option<Arc<Song>>,
    playing: bool,
    cycle: Option<(f64, f64)>,
}

impl Control {
    /// Starts the loader thread: files are decoded there, never on the main thread (the watchdog) or the audio one.
    pub(crate) fn start() -> std::io::Result<Self> {
        let (load, songs) = mpsc::channel::<Vec<JamTrack>>();
        let (done, loaded) = mpsc::channel();
        std::thread::Builder::new()
            .name("pf-engine-jam".into())
            .spawn(move || {
                let mut files = Loader::default();
                while let Ok(mut tracks) = songs.recv() {
                    while let Ok(newer) = songs.try_recv() {
                        tracks = newer; // only the newest is worth decoding
                    }
                    if done.send(Arc::new(files.song(&tracks))).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self {
            load,
            loaded,
            ends: None,
            song: None,
            playing: false,
            cycle: None,
        })
    }

    /// A `Jam…` request; others are ignored.
    pub(crate) fn request(&mut self, request: Request) {
        match request {
            Request::JamSong { tracks } => {
                let _ = self.load.send(tracks); // the loader lives as long as the process
            }
            Request::JamPlay { from } => {
                self.playing = true;
                self.send(Msg::Play(from));
            }
            Request::JamStop => {
                self.playing = false;
                self.send(Msg::Stop);
            }
            Request::JamSeek { to } => self.send(Msg::Seek(to)),
            Request::JamLoop { span } => {
                self.cycle = span;
                self.send(Msg::Loop(span));
            }
            _ => {}
        }
    }

    /// A new device's player, given the song, the cycle and the playhead `pos` where the last one left them.
    pub(crate) fn opened(&mut self, ends: Ends, pos: u64) {
        self.ends = Some(ends);
        if let Some(s) = self.song.clone() {
            self.send(Msg::Song(s));
        }
        self.send(Msg::Loop(self.cycle));
        let pos = pos as f64;
        self.send(if self.playing { Msg::Play(pos) } else { Msg::Seek(pos) });
    }

    /// The device closed: its player went with it.
    pub(crate) fn closed(&mut self) {
        self.ends = None;
    }

    /// Hands decoded songs to the player and drops the ones it gave back.
    pub(crate) fn tick(&mut self) {
        while let Ok(song) = self.loaded.try_recv() {
            self.song = Some(Arc::clone(&song));
            self.send(Msg::Song(song));
        }
        if let Some(e) = &mut self.ends {
            while e.garbage.pop().is_ok() {}
        }
    }

    fn send(&mut self, m: Msg) {
        if let Some(e) = &mut self.ends {
            let _ = e.tx.push(m); // full only if the callback stopped running: a reopen sends the state again
        }
    }
}

/// The song and transport on the audio thread.
pub(crate) struct Player {
    rx: Consumer<Msg>,
    garbage: Producer<Arc<Song>>,
    song: Option<Arc<Song>>,
    pos: u64,
    playing: bool,
    cycle: Option<(u64, u64)>,
}

/// A player and its main-thread ends.
pub(crate) fn player() -> (Ends, Player) {
    let (tx, rx) = RingBuffer::new(MESSAGES);
    let (garbage, old) = RingBuffer::new(GARBAGE);
    let player = Player {
        rx,
        garbage,
        song: None,
        pos: 0,
        playing: false,
        cycle: None,
    };
    (Ends { tx, garbage: old }, player)
}

impl Player {
    /// Takes the transport's messages, then mixes `frames` frames of the song into the pair (when playing); returns
    /// the playhead after them and whether it plays.
    pub(crate) fn process(
        &mut self,
        mut l: Option<&mut [f32]>,
        mut r: Option<&mut [f32]>,
        frames: usize,
    ) -> (u64, bool) {
        self.take_messages();
        if !self.playing {
            return (self.pos, false);
        }
        let mut done = 0;
        while done < frames {
            let mut n = (frames - done) as u64;
            let wrap = self.cycle.filter(|&(a, b)| b > a && self.pos < b);
            if let Some((_, b)) = wrap {
                n = n.min(b - self.pos);
            }
            if let Some(song) = &self.song {
                mix(song, self.pos, n as usize, done, &mut l, &mut r);
            }
            self.pos += n;
            done += n as usize;
            if let Some((a, b)) = wrap
                && self.pos >= b
            {
                self.pos = a;
            }
        }
        for x in l.into_iter().flatten().chain(r.into_iter().flatten()) {
            *x = x.clamp(-1.0, 1.0);
        }
        (self.pos, true)
    }

    fn take_messages(&mut self) {
        while let Ok(m) = self.rx.peek() {
            // a song swaps in only when the old one has a way back to the main thread: never freed here
            if matches!(m, Msg::Song(_)) && self.song.is_some() && self.garbage.slots() == 0 {
                return;
            }
            let Ok(m) = self.rx.pop() else { return };
            match m {
                Msg::Song(s) => {
                    if let Some(old) = self.song.replace(s) {
                        let _ = self.garbage.push(old); // room was checked above
                    }
                }
                Msg::Play(from) => {
                    self.pos = sample(from);
                    self.playing = true;
                }
                Msg::Stop => self.playing = false,
                Msg::Seek(to) => self.pos = sample(to),
                Msg::Loop(span) => self.cycle = span.map(|(a, b)| (sample(a), sample(b))),
            }
        }
    }
}

/// Adds song samples `[from, from + frames)` into the pair's frames from `offset` on.
fn mix(
    song: &Song,
    from: u64,
    frames: usize,
    offset: usize,
    left: &mut Option<&mut [f32]>,
    right: &mut Option<&mut [f32]>,
) {
    for track in &song.tracks {
        for piece in &track.pieces {
            let end = piece.start + piece.len;
            for at in piece.start.max(from)..end.min(from + frames as u64) {
                let (into, to_end) = (at - piece.start, end - at);
                let mut level = piece.gain;
                if into < piece.fade_in {
                    level *= into as f64 / piece.fade_in as f64;
                }
                if to_end < piece.fade_out {
                    level *= to_end as f64 / piece.fade_out as f64;
                }
                let (level, i) = (level as f32 * track.gain, (piece.at + into) as usize);
                let first = piece.audio[0][i] * level;
                let second = piece.audio.get(1).map(|ch| ch[i] * level);
                let pair = if track.mono {
                    let both = second.map_or(first, |second| f32::midpoint(first, second));
                    [both, both]
                } else {
                    [first, second.unwrap_or(first)]
                };
                let frame = offset + (at - from) as usize;
                if let Some(out) = left.as_deref_mut().and_then(|side| side.get_mut(frame)) {
                    *out += pair[0] * track.bal[0];
                }
                if let Some(out) = right.as_deref_mut().and_then(|side| side.get_mut(frame)) {
                    *out += pair[1] * track.bal[1];
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // exact values are the point
mod tests {
    use std::sync::Arc;

    use assert_no_alloc::assert_no_alloc;

    use super::{Msg, Piece, Song, Track, player};

    fn piece(audio: Vec<Vec<f32>>, start: u64, at: u64, len: u64) -> Piece {
        Piece {
            audio: Arc::new(audio),
            start,
            at,
            len,
            gain: 1.0,
            fade_in: 0,
            fade_out: 0,
        }
    }

    fn track(pieces: Vec<Piece>) -> Track {
        Track {
            gain: 1.0,
            bal: [1.0, 1.0],
            mono: false,
            pieces,
        }
    }

    /// One block of `n` frames; the pair and the playhead.
    fn block(p: &mut super::Player, n: usize) -> (Vec<f32>, Vec<f32>, u64, bool) {
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        let (pos, on) = assert_no_alloc(|| p.process(Some(&mut l), Some(&mut r), n));
        (l, r, pos, on)
    }

    #[test]
    fn a_piece_plays_its_window_with_gain_fades_and_balance() {
        let (mut ends, mut p) = player();
        let ramp: Vec<f32> = (0..100).map(|i| i as f32 / 100.0).collect();
        let mut clip = piece(vec![ramp.clone()], 10, 20, 40);
        clip.gain = 0.5;
        clip.fade_in = 4;
        let mut t = track(vec![clip]);
        t.bal = [1.0, 0.5]; // pan 0.5
        t.gain = 2.0;
        assert!(ends.tx.push(Msg::Song(Arc::new(Song { tracks: vec![t] }))).is_ok());
        assert!(ends.tx.push(Msg::Play(0.0)).is_ok());
        let (left, right, pos, on) = block(&mut p, 64);
        assert_eq!((pos, on), (64, true));
        assert!(left[..10].iter().all(|&x| x == 0.0), "silence before it starts");
        assert_eq!(left[10], 0.0, "the fade starts at 0");
        assert_eq!(left[12], ramp[22] * 0.5 * 0.5 * 2.0, "halfway up the fade");
        assert_eq!(left[30], ramp[40] * 0.5 * 2.0);
        assert_eq!(right[30], left[30] * 0.5);
        assert!(left[50..].iter().all(|&x| x == 0.0), "its 40 samples end at 50");
    }

    #[test]
    fn a_mono_track_downmixes_and_the_sum_is_clamped() {
        let (mut ends, mut p) = player();
        let mut t = track(vec![piece(vec![vec![0.2; 8], vec![0.6; 8]], 0, 0, 8)]);
        t.mono = true;
        let loud = track(vec![piece(vec![vec![0.9; 8]], 0, 0, 8)]);
        assert!(ends.tx.push(Msg::Song(Arc::new(Song { tracks: vec![t] }))).is_ok());
        assert!(ends.tx.push(Msg::Play(0.0)).is_ok());
        let (l, r, ..) = block(&mut p, 4);
        assert_eq!((l[0], r[0]), (0.4, 0.4));
        // a song swapped mid-play keeps the playhead; the old one comes back to be dropped
        let mut t = track(vec![piece(vec![vec![0.9; 8]], 0, 0, 8)]);
        t.mono = true;
        assert!(
            ends.tx
                .push(Msg::Song(Arc::new(Song { tracks: vec![t, loud] })))
                .is_ok()
        );
        let (l, _, pos, _) = block(&mut p, 4);
        assert_eq!((l[0], pos), (1.0, 8));
        assert!(ends.garbage.pop().is_ok());
    }

    #[test]
    fn stop_seek_and_the_cycle_move_the_playhead() {
        let (mut ends, mut p) = player();
        assert_eq!(block(&mut p, 32).2, 0, "stopped, it stays");
        assert!(ends.tx.push(Msg::Loop(Some((100.0, 150.0)))).is_ok());
        assert!(ends.tx.push(Msg::Play(90.0)).is_ok());
        assert_eq!(block(&mut p, 32).2, 122);
        assert_eq!(block(&mut p, 32).2, 100 + (154 - 150), "wrapped at the cycle's end");
        assert!(ends.tx.push(Msg::Seek(200.0)).is_ok());
        assert_eq!(block(&mut p, 32).2, 232, "after the cycle, it plays on");
        assert!(ends.tx.push(Msg::Stop).is_ok());
        assert_eq!(block(&mut p, 32), (vec![0.0; 32], vec![0.0; 32], 232, false));
        assert!(ends.tx.push(Msg::Seek(-5.0)).is_ok());
        assert_eq!(block(&mut p, 32).2, 0);
    }

    #[test]
    fn a_full_garbage_ring_holds_the_new_song_back() {
        let (mut ends, mut p) = player();
        for _ in 0..=super::GARBAGE + 1 {
            assert!(ends.tx.push(Msg::Song(Arc::new(Song::default()))).is_ok());
        }
        block(&mut p, 1);
        assert_eq!(ends.garbage.slots(), super::GARBAGE);
        assert_eq!(ends.tx.slots(), super::MESSAGES - 1, "one waits");
        while ends.garbage.pop().is_ok() {}
        block(&mut p, 1);
        assert_eq!(ends.tx.slots(), super::MESSAGES);
    }

    #[test]
    fn the_loader_keeps_decoded_files_and_skips_bad_ones() {
        let dir = std::env::temp_dir().join(format!("pf-jam-loader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("a.wav");
        let bytes = pf_files::wav_bytes(&[vec![0.5; 480]], pf_files::Depth::Int24, 48_000, &mut || 0.0);
        std::fs::write(&wav, bytes.unwrap()).unwrap();
        let piece = |path: std::path::PathBuf| crate::wire::JamPiece {
            path,
            start: 0.0,
            at: 0.0,
            len: 1e9,
            gain: 1.0,
            fade_in: 0.0,
            fade_out: 0.0,
        };
        let t = crate::wire::JamTrack {
            gain: 1.0,
            pan: 0.0,
            mono: false,
            mute: false,
            pieces: vec![piece(wav.clone()), piece(dir.join("gone.wav"))],
        };
        let mut loader = super::Loader::default();
        let song = loader.song(std::slice::from_ref(&t));
        assert_eq!(song.tracks[0].pieces.len(), 1, "the missing file is left out");
        assert_eq!(song.tracks[0].pieces[0].len, 480, "cut at the file's end");
        let a = Arc::clone(&song.tracks[0].pieces[0].audio);
        std::fs::remove_file(&wav).unwrap();
        let again = loader.song(std::slice::from_ref(&t));
        assert!(Arc::ptr_eq(&a, &again.tracks[0].pieces[0].audio), "decoded once");
        let muted = crate::wire::JamTrack { mute: true, ..t };
        assert!(loader.song(&[muted]).tracks.is_empty());
        assert!(loader.files.is_empty(), "nothing plays it now");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! A .mid file read into the jam room's MIDI parts (`.mid` import): one part per track and channel that has notes,
//! its notes in the room's ticks (PPQ 480), channel 10 as Drums.
use std::collections::BTreeMap;

use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};

/// The room's ticks to a quarter note.
const PPQ: f64 = 480.0;

/// One instrument's notes from the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// The track's name in the file, else "Drums" or "Part n".
    pub name: String,
    /// Channel 10.
    pub drums: bool,
    /// The sound it gets: `keys`, `bass`, `pad` or `drums` (from the General MIDI program).
    pub kind: &'static str,
    /// `[tick, length, key, velocity, …]` as the room's `midi` op takes them.
    pub notes: Vec<f64>,
    /// The tick the last note ends at: the region's length.
    pub end: f64,
}

/// A Standard MIDI File as the room takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct MidiFile {
    pub parts: Vec<Part>,
    /// Its first tempo, and the beats in its first bar's time signature: an empty song takes them.
    pub bpm: Option<f64>,
    pub beats: Option<u32>,
    /// What the room has no word for, in the user's words: said after the import.
    pub left_out: Vec<String>,
}

/// One part as a .mid (today's `writeMid`): a tempo track, then its notes (flat `[tick, ticks, key, velocity, …]`, 480
/// a beat) on channel 10 for Drums, else 1.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to each field's range
pub fn write(name: &str, drums: bool, notes: &[f64], bpm: f64, beats: u32) -> Vec<u8> {
    let event = |delta: u32, kind| TrackEvent {
        delta: delta.into(),
        kind,
    };
    let end = TrackEventKind::Meta(MetaMessage::EndOfTrack);
    let us = (60_000_000.0 / bpm.clamp(20.0, 300.0)).round() as u32;
    let meter = MetaMessage::TimeSignature(beats.clamp(1, 16) as u8, 2, 24, 8);
    let tempo = vec![
        event(0, TrackEventKind::Meta(MetaMessage::Tempo(us.into()))),
        event(0, TrackEventKind::Meta(meter)),
        event(0, end),
    ];
    // (tick, on, key, velocity): a note's off sorts before the next one's on at the same tick
    let mut at: Vec<(u32, bool, u8, u8)> = Vec::new();
    let mut all: Vec<(u32, u32, u8, u8)> = notes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[tick, ticks, key, vel]| {
            let tick = tick.clamp(0.0, 1e8);
            let end = (tick + ticks.clamp(1.0, 1e8)) as u32;
            (
                tick as u32,
                end,
                key.clamp(0.0, 127.0) as u8,
                vel.clamp(1.0, 127.0) as u8,
            )
        })
        .collect();
    all.sort_by_key(|n| n.0);
    // today's writeMid: a note ends at the next strike of its key, and a second strike on one tick is left out
    let mut last: BTreeMap<u8, (u32, u32)> = BTreeMap::new(); // key -> its note sounding: (tick, end)
    for (tick, end, key, vel) in all {
        match last.get(&key) {
            Some(&(was, _)) if was == tick => continue,
            Some(&(_, ends)) => at.push((ends.min(tick), false, key, 0)),
            None => {}
        }
        at.push((tick, true, key, vel));
        last.insert(key, (tick, end));
    }
    at.extend(last.into_iter().map(|(key, (_, end))| (end, false, key, 0)));
    at.sort_unstable();
    let channel = if drums { 9 } else { 0 };
    let mut track = vec![event(0, TrackEventKind::Meta(MetaMessage::TrackName(name.as_bytes())))];
    let mut now = 0;
    for (tick, on, key, vel) in at {
        let (key, vel) = (key.into(), vel.into());
        let message = if on {
            MidiMessage::NoteOn { key, vel }
        } else {
            MidiMessage::NoteOff { key, vel }
        };
        let kind = TrackEventKind::Midi {
            channel: channel.into(),
            message,
        };
        track.push(event(tick - now, kind));
        now = tick;
    }
    track.push(event(0, end));
    let mut smf = Smf::new(Header::new(Format::Parallel, Timing::Metrical(480.into())));
    smf.tracks = vec![tempo, track];
    let mut bytes = Vec::new();
    let _ = smf.write(&mut bytes); // into memory: nothing to fail
    bytes
}

/// The parts of a Standard MIDI File, or why not.
pub fn parts(bytes: &[u8]) -> Result<Vec<Part>, String> {
    read(bytes).map(|f| f.parts)
}

/// A Standard MIDI File read, or why not.
pub fn read(bytes: &[u8]) -> Result<MidiFile, String> {
    let smf = Smf::parse(bytes).map_err(|e| format!("not a MIDI file ({e})"))?;
    let Timing::Metrical(ppq) = smf.header.timing else {
        return Err("time-code MIDI files aren't supported".into());
    };
    let scale = PPQ / f64::from(ppq.as_int().max(1));
    let mut out = Vec::new();
    let (mut tempos, mut beats, mut controls) = (Vec::new(), None, false);
    for (ti, track) in smf.tracks.iter().enumerate() {
        let mut title = String::new();
        let mut at = 0u64;
        // (channel, key) -> (start tick, velocity) of a note held
        let mut held: BTreeMap<(u8, u8), (u64, u8)> = BTreeMap::new();
        let mut chans: BTreeMap<u8, (Vec<f64>, u8)> = BTreeMap::new(); // notes, program
        for ev in track {
            at += u64::from(ev.delta.as_int());
            let TrackEventKind::Midi { channel, message } = ev.kind else {
                match ev.kind {
                    TrackEventKind::Meta(MetaMessage::TrackName(n)) => {
                        String::from_utf8_lossy(n).trim().clone_into(&mut title);
                    }
                    TrackEventKind::Meta(MetaMessage::Tempo(us)) => tempos.push((at, us.as_int())),
                    TrackEventKind::Meta(MetaMessage::TimeSignature(n, ..)) if beats.is_none() => {
                        beats = Some(u32::from(n));
                    }
                    _ => {}
                }
                continue;
            };
            let ch = channel.as_int();
            let mut end = |key: u8, held: &mut BTreeMap<(u8, u8), (u64, u8)>| {
                if let Some((from, vel)) = held.remove(&(ch, key)) {
                    let e = chans.entry(ch).or_default();
                    #[allow(clippy::cast_precision_loss)] // ticks
                    e.0.extend([
                        (from as f64 * scale).round(),
                        ((at - from) as f64 * scale).round().max(1.0),
                        f64::from(key),
                        f64::from(vel),
                    ]);
                }
            };
            match message {
                MidiMessage::NoteOn { key, vel } if vel.as_int() > 0 => {
                    end(key.as_int(), &mut held); // a retrigger ends the old one
                    held.insert((ch, key.as_int()), (at, vel.as_int()));
                }
                MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. } => end(key.as_int(), &mut held),
                MidiMessage::ProgramChange { program } => chans.entry(ch).or_default().1 = program.as_int(),
                // sustain, the mod wheel and bends change what's heard; volume, pan and bank selects don't matter here
                MidiMessage::PitchBend { .. } => controls = true,
                MidiMessage::Controller { controller, .. } if matches!(controller.as_int(), 1 | 64) => controls = true,
                _ => {}
            }
        }
        // a note still on at the track's end stops there
        for (ch, key) in held.keys().copied().collect::<Vec<_>>() {
            if let Some((from, vel)) = held.remove(&(ch, key)) {
                #[allow(clippy::cast_precision_loss)] // ticks
                chans.entry(ch).or_default().0.extend([
                    (from as f64 * scale).round(),
                    ((at - from) as f64 * scale).round().max(1.0),
                    f64::from(key),
                    f64::from(vel),
                ]);
            }
        }
        let (n_ch, mut k) = (chans.values().filter(|c| !c.0.is_empty()).count(), 0);
        for (ch, (mut notes, program)) in chans {
            if notes.is_empty() {
                continue;
            }
            k += 1;
            let drums = ch == 9;
            notes
                .as_chunks_mut::<4>()
                .0
                .sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[2].total_cmp(&b[2])));
            let end = notes.chunks(4).map(|n| n[0] + n[1]).fold(0.0, f64::max);
            let name = match (title.is_empty(), drums) {
                (_, true) if title.is_empty() => "Drums".to_owned(),
                (false, _) if n_ch == 1 => title.clone(),
                (false, _) => format!("{title} {k}"),
                _ if n_ch > 1 => format!("Part {}.{k}", ti + 1),
                _ => format!("Part {}", ti + 1),
            };
            let kind = kind_of(drums, program);
            out.push(Part {
                name,
                drums,
                kind,
                notes,
                end,
            });
        }
    }
    if out.is_empty() {
        return Err("it has no notes".into());
    }
    Ok(finish(out, tempos, beats, controls))
}

/// The sound a part gets from its General MIDI program.
fn kind_of(drums: bool, program: u8) -> &'static str {
    match (drums, program) {
        (true, _) => "drums",
        (_, 32..=39) => "bass",
        (_, 88..=95) => "pad",
        _ => "keys",
    }
}

/// The file's parts with its first tempo and meter, naming what it had that the room has no word for.
fn finish(parts: Vec<Part>, mut tempos: Vec<(u64, u32)>, beats: Option<u32>, controls: bool) -> MidiFile {
    tempos.sort_unstable();
    let bpm = tempos
        .first()
        .map(|&(_, us)| (60_000_000.0 / f64::from(us.max(1)) * 100.0).round() / 100.0);
    let mut left_out = Vec::new();
    if tempos.iter().any(|&(_, us)| Some(us) != tempos.first().map(|t| t.1)) {
        left_out.push("tempo changes (it plays at its first tempo)".to_owned());
    }
    if controls {
        left_out.push("pitch bends, the sustain pedal and the mod wheel".to_owned());
    }
    MidiFile {
        parts,
        bpm: bpm.filter(|b| (20.0..=300.0).contains(b)),
        beats: beats.filter(|b| (1..=12).contains(b)),
        left_out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_part_reads_back_as_it_was() {
        // the second note starts where the first ends, on the same key
        let notes = vec![
            0.0, 480.0, 60.0, 100.0, 480.0, 240.0, 60.0, 90.0, 960.0, 120.0, 64.0, 1.0,
        ];
        let f = read(&write("Keys", false, &notes, 90.0, 7)).unwrap();
        assert_eq!((f.bpm.map(f64::round), f.beats), (Some(90.0), Some(7)));
        assert_eq!(f.parts.len(), 1);
        assert_eq!((f.parts[0].name.as_str(), f.parts[0].drums), ("Keys", false));
        assert_eq!(f.parts[0].notes, notes);
        assert!(read(&write("Kit", true, &notes, 120.0, 4)).unwrap().parts[0].drums);
        // overlapping on one key: the long one ends where the next strikes, a second strike on a tick is left out
        let over = [
            0.0, 960.0, 60.0, 100.0, 480.0, 120.0, 60.0, 90.0, 480.0, 60.0, 60.0, 80.0,
        ];
        let got = read(&write("Keys", false, &over, 90.0, 4)).unwrap();
        assert_eq!(got.parts[0].notes, [0.0, 480.0, 60.0, 100.0, 480.0, 120.0, 60.0, 90.0]);
    }

    /// A format-1 file at 96 PPQ: track 1 a C4 for a quarter then an E4 note-off by zero velocity, on channel 1 with
    /// program 33 (bass); track 2 a kick on channel 10.
    fn file() -> Vec<u8> {
        let mut b = b"MThd\0\0\0\x06\0\x01\0\x03\0\x60".to_vec();
        let t1 = [
            0x00, 0xFF, 0x03, 0x04, b'B', b'a', b's', b's', // name
            0x00, 0xC0, 33, // program
            0x00, 0x90, 60, 100, 0x60, 0x80, 60, 0, // C4 quarter
            0x00, 0x90, 64, 90, 0x30, 0x90, 64, 0, // E4 eighth, ended by velocity 0
            0x00, 0xFF, 0x2F, 0x00,
        ];
        let t2 = [0x60, 0x99, 36, 127, 0x18, 0x89, 36, 0, 0x00, 0xFF, 0x2F, 0x00];
        for t in [&t1[..], &t2[..]] {
            b.extend(b"MTrk");
            b.extend((t.len() as u32).to_be_bytes());
            b.extend(t);
        }
        b
    }

    #[test]
    fn a_file_becomes_a_part_per_track_and_channel_in_room_ticks() {
        // tracks: tempo-less track 0 is the first MTrk above; the header says 3 but two exist, so fix the count
        let mut f = file();
        f[11] = 2;
        let p = parts(&f).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].name.as_str(), p[0].kind, p[0].drums), ("Bass", "bass", false));
        // 96 PPQ -> 480: x5
        assert_eq!(p[0].notes, [0.0, 480.0, 60.0, 100.0, 480.0, 240.0, 64.0, 90.0]);
        assert_eq!(p[0].end, 720.0);
        assert_eq!((p[1].name.as_str(), p[1].kind, p[1].drums), ("Drums", "drums", true));
        assert_eq!(p[1].notes, [480.0, 120.0, 36.0, 127.0]);
    }

    #[test]
    fn a_note_left_on_ends_with_the_track_and_channels_of_one_track_are_named_apart() {
        let mut b = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0".to_vec(); // format 0, 480 PPQ
        let t = [0x00, 0x90, 60, 100, 0x00, 0x91, 62, 100, 0x83, 0x60, 0x80, 60, 0]; // ch 2's note never ends
        b.extend(b"MTrk");
        b.extend((t.len() as u32).to_be_bytes());
        b.extend(t);
        let p = parts(&b).unwrap();
        assert_eq!(
            p.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
            ["Part 1.1", "Part 1.2"]
        );
        assert_eq!(p[1].notes, [0.0, 480.0, 62.0, 100.0]);
    }

    #[test]
    fn its_first_tempo_and_meter_are_read_and_what_is_left_out_is_named() {
        let mut b = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0".to_vec(); // format 0, 480 PPQ
        let t = [
            0x00, 0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20, // 120 bpm
            0x00, 0xFF, 0x58, 0x04, 3, 2, 24, 8, // 3/4
            0x00, 0x90, 60, 100, 0x00, 0xE0, 0, 0x40, // a note, a pitch bend
            0x83, 0x60, 0x80, 60, 0, //
            0x00, 0xFF, 0x51, 0x03, 0x0F, 0x42, 0x40, // 60 bpm later
            0x00, 0xFF, 0x2F, 0x00,
        ];
        b.extend(b"MTrk");
        b.extend((t.len() as u32).to_be_bytes());
        b.extend(t);
        let f = read(&b).unwrap();
        assert_eq!((f.bpm, f.beats), (Some(120.0), Some(3)));
        assert_eq!(f.left_out.len(), 2, "{:?}", f.left_out);
    }

    #[test]
    fn garbage_and_empty_files_say_why() {
        assert!(parts(b"nope").is_err());
        let mut f = file();
        f.truncate(14);
        f[11] = 0;
        assert!(parts(&f).unwrap_err().contains("no notes"));
    }
}

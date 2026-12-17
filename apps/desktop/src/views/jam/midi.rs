//! .mid import (#1134): a file dropped or picked in Import becomes a track per part (an instrument track with its
//! notes as one MIDI region), channel 10 as Drums. pf-core's `midi_file` reads it; the room's `midi` op takes it.

use std::path::Path;

use std::fmt::Write as _;

use pf_core::jam::midi_file;
use pf_core::jam::pass::tick_samples;
use pf_core::jam::rules;
use serde_json::json;

use super::JamView;

impl JamView {
    /// The file's parts as new instrument tracks at `start` (samples); an empty song takes its tempo. A bad or too
    /// big file says why in the status line and sends nothing; what the room can't keep is said after.
    pub(super) fn import_midi(&mut self, path: &Path, name: &str, start: f64) {
        let Some(song) = self.song.as_ref() else {
            return;
        };
        let read = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| midi_file::read(&b));
        let notes_now = self.src.as_deref().map_or(0.0, rules::notes_in);
        let file = match read.and_then(|f| fits(&f, song.tracks.len(), notes_now).map(|()| f)) {
            Ok(f) => f,
            Err(e) => {
                self.status = Some(format!("Couldn't import {name}: {e}."));
                return;
            }
        };
        let mut ops = Vec::new();
        let mut bpm = song.bpm;
        if song.tracks.is_empty()
            && let Some(b) = file.bpm
        {
            bpm = b;
            let mut edit = json!({"do": "edit", "bpm": b});
            if let Some(beats) = file.beats {
                edit["beats"] = json!(beats);
            }
            ops.push(edit);
        }
        ops.extend(file.parts.iter().map(|p| {
            json!({
                "do": "midi", "name": p.name, "sound": {"kind": p.kind},
                "start": start.max(0.0).round(),
                "length": tick_samples(bpm, p.end).max(1.0),
                "notes": p.notes,
            })
        }));
        self.ops(ops);
        let mut said = format!("{name}: {} MIDI track(s) added.", file.parts.len());
        if !file.left_out.is_empty() {
            let _ = write!(said, " Left out: {}.", file.left_out.join("; "));
        }
        self.status = Some(said);
    }
}

/// Whether `f`'s parts fit beside a song's `tracks` and `notes` (the room's caps), or why not.
fn fits(f: &midi_file::MidiFile, tracks: usize, notes: f64) -> Result<(), String> {
    let added: usize = f.parts.iter().map(|p| p.notes.len() / 4).sum();
    if (tracks + f.parts.len()) as f64 > rules::TRACKS {
        return Err(format!(
            "it has {} parts and a song holds {} tracks",
            f.parts.len(),
            rules::TRACKS
        ));
    }
    if let Some(p) = f.parts.iter().find(|p| p.notes.len() / 4 > rules::NOTES) {
        return Err(format!("{} has more than {} notes", p.name, rules::NOTES));
    }
    if notes + added as f64 > rules::SONG_NOTES {
        return Err(format!("a song holds {} notes", rules::SONG_NOTES));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use pf_core::jam::midi_file::{MidiFile, Part};

    fn file(parts: usize, notes: usize) -> MidiFile {
        let part = Part {
            name: "P".into(),
            drums: false,
            kind: "keys",
            notes: vec![0.0; 4 * notes],
            end: 1.0,
        };
        MidiFile {
            parts: vec![part; parts],
            bpm: None,
            beats: None,
            left_out: Vec::new(),
        }
    }

    #[test]
    fn too_many_parts_or_notes_are_refused_before_sending() {
        assert!(super::fits(&file(2, 10), 14, 0.0).is_ok());
        assert!(super::fits(&file(3, 10), 14, 0.0).unwrap_err().contains("16 tracks"));
        assert!(super::fits(&file(1, 4097), 0, 0.0).unwrap_err().contains("4096 notes"));
        assert!(
            super::fits(&file(2, 4000), 0, 500.0)
                .unwrap_err()
                .contains("8192 notes")
        );
    }
}

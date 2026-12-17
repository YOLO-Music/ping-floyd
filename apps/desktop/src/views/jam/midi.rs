//! .mid import (#1134): a file dropped or picked in Import becomes a track per part (an instrument track with its
//! notes as one MIDI region), channel 10 as Drums. pf-core's `midi_file` reads it; the room's `midi` op takes it.

use std::path::Path;

use pf_core::jam::midi_file;
use pf_core::jam::pass::tick_samples;
use serde_json::json;

use super::JamView;

impl JamView {
    /// The file's parts as new instrument tracks at `start` (samples); a bad file says why in the status line.
    pub(super) fn import_midi(&mut self, path: &Path, name: &str, start: f64) {
        let Some(bpm) = self.song.as_ref().map(|s| s.bpm) else {
            return;
        };
        let parts = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| midi_file::parts(&b));
        match parts {
            Ok(parts) => {
                let ops = parts
                    .iter()
                    .map(|p| {
                        json!({
                            "do": "midi", "name": p.name, "sound": {"kind": p.kind},
                            "start": start.max(0.0).round(),
                            "length": tick_samples(bpm, p.end).max(1.0),
                            "notes": p.notes,
                        })
                    })
                    .collect();
                self.ops(ops);
                self.status = Some(format!("{name}: {} MIDI track(s) added.", parts.len()));
            }
            Err(e) => self.status = Some(format!("Couldn't read {name}: {e}.")),
        }
    }
}

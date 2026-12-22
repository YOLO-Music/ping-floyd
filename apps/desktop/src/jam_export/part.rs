//! What a track's VST3 instrument plays (#1387): its regions' notes, for the engine and for an Export.
use pf_core::jam::pass::render_notes;
use pf_engine::JamNote;
use serde_json::Value;

/// `flat` (`render_notes`: on, length, key, velocity, …) `from` samples on.
pub fn notes(flat: &[f64], from: f64) -> Vec<JamNote> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // the room keeps both within 0 to 127
    let note = |q: &[f64; 4]| JamNote {
        start: from + q[0],
        len: q[1],
        key: q[2] as u8,
        velocity: q[3] as u8,
    };
    flat.as_chunks::<4>().0.iter().map(note).collect()
}

/// Every note of the song's track `t`, from the song's start.
// shortcut: a region's own gain and fades aren't on its live notes, only on its bounce; a gain per note on the wire
// when someone uses them on a plug-in's region
pub fn of_track(t: &Value, bpm: f64) -> Vec<JamNote> {
    let clips = t.get("clips").and_then(Value::as_array).into_iter().flatten();
    clips
        .flat_map(|c| {
            notes(
                &render_notes(c, bpm),
                c.get("start").and_then(Value::as_f64).unwrap_or(0.0),
            )
        })
        .collect()
}

/// The song's tempo.
pub fn bpm(song: &Value) -> f64 {
    song.get("bpm")
        .and_then(Value::as_f64)
        .filter(|b| *b > 0.0)
        .unwrap_or(120.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tracks_notes_count_from_the_songs_start_at_its_tempo() {
        let t = json!({ "clips": [
            { "start": 48_000, "length": 48_000, "notes": [0, 480, 60, 100, 1_900, 480, 62, 90] },
            { "start": 0, "length": 24_000, "notes": [0, 9_600, 40, 1] },
            { "start": 0, "length": 24_000, "blob": "audio" },
        ] });
        let got: Vec<_> = of_track(&t, 120.0)
            .iter()
            .map(|n| (n.start, n.len, n.key, n.velocity))
            .collect();
        assert_eq!(
            got,
            [(48_000.0, 24_000.0, 60, 100), (0.0, 24_000.0, 40, 1)],
            "cut at the region's end"
        );
        assert_eq!(of_track(&t, 60.0)[0].len, 48_000.0);
    }
}

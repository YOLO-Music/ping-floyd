//! The jam room's song on the page: what the song plays (pf-core's `playable`), as JSON the page schedules on Web Audio.

use pf_core::jam::pass::playable;

/// Per track, the pieces it plays (a file's window on the timeline, gain and fades, in samples); `[]` for text that
/// isn't a song.
pub fn plan(song: &str) -> String {
    let song = serde_json::from_str(song).unwrap_or(serde_json::Value::Null);
    serde_json::to_string(&playable(&song, &[])).unwrap_or_else(|_| "[]".into())
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = jamPlan)]
pub fn jam_plan(song: &str) -> String {
    plan(song)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_song_plans_its_pieces_per_track_and_junk_plans_none() {
        let song = r#"{"tracks":[{"id":1,"clips":[{"id":2,"blob":"b1","ext":"flac","start":0,"in":10,"length":96000}]},{"id":3,"clips":[]}]}"#;
        let v: serde_json::Value = serde_json::from_str(&super::plan(song)).unwrap();
        assert_eq!(
            (
                v[0][0]["blob"].as_str(),
                v[0][0]["in"].as_f64(),
                v[1].as_array().map(Vec::len)
            ),
            (Some("b1"), Some(10.0), Some(0))
        );
        assert_eq!(super::plan("nope"), "[]");
    }
}

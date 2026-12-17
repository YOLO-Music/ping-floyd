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

/// A scheduled jam as a calendar file (pf-core's .ics builder): `{"name": "<title>.ics", "text": "BEGIN:VCALENDAR…"}`.
pub fn ics_file(id: &str, title: &str, when: f64, voice: Option<String>, room: &str, now: f64) -> String {
    let e = pf_core::schedule::JamEventVm {
        id: id.to_owned(),
        title: title.to_owned(),
        when: pf_proto::Ms(when as u64),
        voice,
        by: String::new(),
        going: Vec::new(),
        me: None,
        mine: false,
    };
    let (name, text) = (
        pf_core::schedule::file_name(title),
        pf_core::schedule::ics(&e, room, now as u64),
    );
    serde_json::json!({ "name": name, "text": text }).to_string()
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = icsFile)]
#[allow(clippy::needless_pass_by_value)] // wasm-bindgen hands over an owned Option
pub fn ics_file_js(id: &str, title: &str, when: f64, voice: Option<String>, room: &str, now: f64) -> String {
    ics_file(id, title, when, voice, room, now)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_jam_becomes_a_calendar_file() {
        let v: serde_json::Value = serde_json::from_str(&super::ics_file(
            "e1",
            "Riff, night",
            1_800_000_000_000.0,
            Some("Stage".into()),
            "band",
            1_700_000_000_000.0,
        ))
        .unwrap();
        let text = v["text"].as_str().unwrap();
        assert_eq!(v["name"], "Riff night.ics");
        assert!(text.starts_with("BEGIN:VCALENDAR\r\n") && text.contains("SUMMARY:Riff\\, night\r\n"));
        assert!(text.contains("LOCATION:Ping Floyd: band\\, Stage"));
    }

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

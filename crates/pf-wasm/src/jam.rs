//! The jam room's song on the page: what the song plays (pf-core's `playable`), as JSON the page schedules on Web Audio.

use pf_core::jam::pass::{Span, passes_of, playable, take_place};
use pf_core::jam::record;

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

/// Where the song ends, in samples: the last region's end, whether or not it can play yet (a MIDI one not bounced).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = jamEnd)]
pub fn jam_end(song: &str) -> f64 {
    pf_core::jam::export::song_end(&serde_json::from_str(song).unwrap_or(serde_json::Value::Null)) as f64
}

fn span(start: f64, end: f64) -> Option<Span> {
    (end > start).then_some(Span { start, end })
}

/// How a browser take starts (pf-core's `record::start`, from a stop): `{"from", "lead"}`, where the song plays from and
/// the click alone before it. Samples; `loop_end` not past `loop_start`: no loop; `bars` of count-in.
#[allow(clippy::too_many_arguments)]
pub fn start(now: f64, bar: f64, bars: u32, loop_start: f64, loop_end: f64) -> String {
    let s = record::start(&record::Transport {
        now,
        playing: false,
        bar,
        count_in: bars,
        snap: true,
        cycle: span(loop_start, loop_end),
        punch: None,
    });
    serde_json::json!({ "from": s.from, "lead": s.lead, "at": s.cut.map(|c| c.start) }).to_string()
}

/// Where a browser take lands (pf-core's `passes_of` and `take_place`): the upload's `start`, `in` and `length` (and
/// `lanes`, `lane` for a loop take). Frame `head` of the file was recorded as the playhead passed `at`, `recorded`
/// frames follow it, `latency` is the round trip. `"null"`: stopped during the count-in.
pub fn place(at: f64, recorded: f64, latency: f64, loop_start: f64, loop_end: f64, head: f64) -> String {
    let passes = passes_of(at, recorded, latency, span(loop_start, loop_end), head);
    let t = take_place(&passes, span(at, f64::MAX)); // cut to the record point, as desktop's takes are
    let Some(p) = t.place else { return "null".into() };
    let mut v = serde_json::json!(p);
    if let Some(lanes) = t.lanes {
        v["lanes"] = serde_json::json!(lanes);
        v["lane"] = serde_json::json!(t.lane);
    }
    v.to_string()
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = takeStart)]
pub fn take_start_js(now: f64, bar: f64, bars: u32, loop_start: f64, loop_end: f64) -> String {
    start(now, bar, bars, loop_start, loop_end)
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = takePlace)]
pub fn take_place_js(at: f64, recorded: f64, latency: f64, loop_start: f64, loop_end: f64, head: f64) -> String {
    place(at, recorded, latency, loop_start, loop_end, head)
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
    fn a_take_counts_in_and_lands_where_it_was_heard() {
        let v: serde_json::Value = serde_json::from_str(&super::start(0.0, 96000.0, 1, 0.0, 0.0)).unwrap();
        assert_eq!(
            (v["from"].as_f64(), v["lead"].as_f64(), v["at"].as_f64()),
            (Some(0.0), Some(96000.0), Some(0.0))
        );
        // the record point is frame 1000 of the file and the round trip 480: the sound for bar 1 is at frame 1480
        let p: serde_json::Value =
            serde_json::from_str(&super::place(96000.0, 48000.0, 480.0, 0.0, 0.0, 1000.0)).unwrap();
        assert_eq!(
            (p["start"].as_f64(), p["in"].as_f64(), p["length"].as_f64()),
            (Some(96000.0), Some(1480.0), Some(47520.0))
        );
        assert_eq!(super::place(0.0, 0.0, 480.0, 0.0, 0.0, 1000.0), "null");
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

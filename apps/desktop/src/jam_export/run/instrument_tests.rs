//! An Export of a track played by a VST3 instrument (#1387), through the engine's stand-in: key / 128 on the left at
//! each note-on and on the right at each note-off, and half that 4,800 frames later.
use pf_core::jam::export::jobs;
use pf_files::{Depth, wav_bytes};
use serde_json::json;

use super::*;

#[test]
fn an_instruments_track_exports_its_notes_bounced_or_not_and_its_bounce_without_the_instrument() {
    let dir = std::env::temp_dir().join(format!("pf-export-synth-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("cache")).unwrap();
    let wav = wav_bytes(&[vec![0.125_f32; 48_000]], Depth::Int24, 48_000, &mut || 0.0).unwrap();
    std::fs::write(dir.join("cache/old.wav"), wav).unwrap();
    let (_engine, rack) = crate::views::harness::stand_in(&dir.join("engine"), "synth", true);
    // 120 bpm: a tick is 50 samples; the second region isn't bounced
    let song = Arc::new(json!({ "name": "Tune", "bpm": 120, "tracks": [
        { "id": 1, "name": "Lead", "gain": 1, "pan": 0, "stereo": true, "sound": { "kind": "plugin" }, "clips": [
            { "id": 7, "blob": "old", "ext": "wav", "start": 0, "length": 48_000, "notes": [0, 48, 64, 100] },
            { "id": 8, "start": 48_000, "length": 48_000, "notes": [480, 48, 32, 100] }] }] }));
    let export = |racks: Vec<(String, Rack)>, from: u64| {
        let heard = Heard {
            racks,
            ..Heard::default()
        };
        let ask = Ask {
            jobs: jobs(&song, true, from, 96_000, &heard.live(&song)).unwrap(),
            song: song.clone(),
            from,
            to: 96_000,
            heard,
            tail: true,
            format: Format::Flac,
            normalize: false,
            dir: dir.clone(),
            cancel: Arc::default(),
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut saved = Vec::new();
        work(&ask, &Dest::Folder(dir.clone()), &tx, &mut saved)
            .unwrap()
            .unwrap();
        load(&saved[0]).unwrap()
    };
    let near = |got: f32, want: f32| assert!((got - want).abs() < 1e-3, "{got} for {want}");
    let live = || vec![("1".to_owned(), rack.clone())];
    let all = export(live(), 0);
    near(all[0][0], 0.5);
    near(all[0][100], 0.0); // not its old bounce
    near(all[1][2_400], 0.5);
    near(all[0][72_000], 0.25);
    let part = export(live(), 24_000);
    near(part[0][0], 0.0); // a note from before isn't started
    near(part[0][48_000], 0.25);
    near(export(Vec::new(), 0)[0][100], 0.125); // no instrument here: the bounce
    std::fs::remove_dir_all(&dir).ok();
}

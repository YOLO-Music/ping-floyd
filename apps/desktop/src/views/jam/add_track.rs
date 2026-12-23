//! The Add a track list (today's addTrackItems): an audio track, one with its input armed, a built-in sound, or a VST3
//! instrument this computer has.
use std::time::{Duration, Instant};

use gpui::{AppContext as _, ClickEvent, Context, Window};
use pf_core::jam::instrument::sound_of;
use pf_core::jam::state::JamCmd;
use serde_json::{Value, json};

use super::JamView;
use crate::widgets::picker::{Choice, Content, Picked, Picker, Section};

/// The built-in sounds, as the song names them and as they read.
const SOUNDS: [(&str, &str); 4] = [("keys", "Keys"), ("bass", "Bass"), ("pad", "Pad"), ("drums", "Drums")];
/// The rows' keys: an audio track, one recording this input, a built-in sound; a plug-in's is its uid.
const AUDIO: &str = "audio";
const INPUT: &str = "input:";
const SOUND: &str = "sound:";
/// How long the new track has to arrive for its instrument's window to open by itself.
const ARRIVES: Duration = Duration::from_secs(15);

impl JamView {
    pub(super) fn add_track_menu(&mut self, e: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.mix.new_track = true;
        self.want_scan(cx);
        let content = self.track_list();
        let (me, back) = (cx.weak_entity(), w.focused(cx));
        let on_pick = move |picked, w: &mut Window, cx: &mut gpui::App| {
            me.update(cx, |s, cx| match picked {
                Picked::Row(key) => s.add_track(&key, cx),
                Picked::Foot(_) => s.rescan(cx),
                Picked::Closed => {
                    s.plugin_pick = None;
                    if let Some(f) = &back {
                        w.focus(f, cx);
                    }
                    cx.notify();
                }
                Picked::Chip(_) => {}
            })
            .ok();
        };
        let at = e.position();
        self.plugin_pick = Some(cx.new(|cx| Picker::popup(content, Some(at), on_pick, w, cx)));
        cx.notify();
    }

    /// What + Track lists.
    pub(super) fn track_list(&self) -> Content {
        // today's + Track icons: audio, an input's mic, the built-ins' metronome and notes
        let row = |icon: &'static str, key: String, name: String| Choice {
            label: format!("Add a track: {name}"),
            key,
            name,
            icon: Some(icon),
            ..Choice::default()
        };
        // today's `addTrackItems`: the inputs, then No input; with none, a plain Audio track
        let mut audio: Vec<_> = (self.player.strips().into_iter())
            .map(|(k, n)| row("mic", format!("{INPUT}{k}"), n))
            .collect();
        audio.push(if audio.is_empty() {
            row("audio-lines", AUDIO.into(), "Audio track".into())
        } else {
            row("mic-off", AUDIO.into(), "No input".into())
        });
        let section = |heading: &str, rows| Section {
            heading: heading.into(),
            rows,
            ..Section::default()
        };
        let mut sections = vec![
            section("Audio track", audio),
            section(
                "Instrument",
                SOUNDS
                    .map(|(kind, name)| {
                        let icon = if kind == "drums" { "metronome" } else { "music" };
                        row(icon, format!("{SOUND}{kind}"), name.into())
                    })
                    .into(),
            ),
        ];
        let plugins = crate::mixer::by_maker(&self.mix.plugins, true);
        let note = plugins.is_empty().then(|| {
            if self.mix.scanned {
                "No VST3 instruments found on this computer"
            } else {
                "Your VST3 instruments show here once found"
            }
            .into()
        });
        sections.extend(plugins);
        Content {
            title: "Add a track".into(),
            sections,
            note,
            foot: vec!["Rescan plug-ins".into()],
            ..Content::default()
        }
    }

    pub(super) fn add_track(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(strip) = key.strip_prefix(INPUT) {
            return self.add_armed_track(strip, cx);
        }
        let sound = match key.strip_prefix(SOUND) {
            Some(kind) => Some(json!({ "kind": kind })),
            None => (self.mix.plugins.iter()).find(|p| p.uid == key).and_then(sound_of),
        };
        self.rec.arm_next = None; // this track is a plain one
        let op = match sound {
            Some(sound) => {
                if sound["kind"] == "plugin" {
                    let had: Vec<Value> = (self.song.iter().flat_map(|s| &s.tracks))
                        .map(|t| t.id.clone())
                        .collect();
                    self.mix.window = Some((had, Instant::now() + ARRIVES));
                }
                json!({ "do": "addtrack", "sound": sound })
            }
            None if key == AUDIO => json!({ "do": "addtrack" }),
            None => return, // a plug-in gone since the list was drawn
        };
        self.send(JamCmd::Op(op));
        cx.notify();
    }
}

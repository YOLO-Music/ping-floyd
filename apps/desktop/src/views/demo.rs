//! Test copies only (`--mute-audio`): open screens by themselves, so an on-screen check needs no mouse.
use std::time::Duration;

use gpui::Context;
use pf_core::jam::state::JamCmd;
use pf_core::{Command, Phase};
use serde_json::json;

use super::{Demo, Pane, Shell};
use crate::settings_nav::Section;

impl Shell {
    /// Waits for the room, then opens what `demo` asks: User settings at a section, and/or a new song with the
    /// folder's files on tracks (and Mix mode). A poll, not a watcher: it only runs in test copies.
    pub(super) fn start_demo(demo: Demo, cx: &mut Context<Self>) {
        if demo.settings.is_none() && demo.jam.is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let (mut asked, mut opened, mut loaded, mut edited) = (false, false, false, false);
            let mut settings = demo.settings;
            for _ in 0..120 {
                // a minute, then give up: a folder with under 3 files, or a song that already has tracks, never finishes
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let step = this.update(cx, |s, cx| {
                    if s.room.phase != Phase::Joined {
                        return false; // not done: wait for the room
                    }
                    if let Some(name) = settings.take() {
                        let found = Section::ALL.into_iter().find(|x| x.label().to_lowercase() == name);
                        s.open_settings(found.unwrap_or(Section::Account), cx);
                    }
                    let Some(dir) = &demo.jam else { return true }; // done
                    let vm = s.jam_vm.borrow().clone();
                    if vm.songs.is_empty() {
                        if !asked {
                            asked = true;
                            s.send_command(Command::Jam(JamCmd::New {
                                name: Some("Demo".into()),
                                bpm: Some(100.0),
                                beats: Some(4),
                            }));
                        }
                    } else if !opened {
                        opened = true;
                        s.pane = Pane::Jam;
                        s.send_command(Command::Jam(JamCmd::Open(vm.songs[0].id.clone())));
                    } else if loaded && !edited {
                        // a region moved two bars and one pasted (a copy), once the files' tracks are in
                        let song = vm.open.as_ref().and_then(|o| o.song.clone());
                        let tracks = song
                            .as_ref()
                            .and_then(|v| v["tracks"].as_array().cloned())
                            .unwrap_or_default();
                        let id = |t: usize, f: &str| tracks.get(t).and_then(|t| t["clips"][0].get(f).cloned());
                        if tracks.len() >= 3 && (0..3).all(|t| id(t, "id").is_some()) {
                            edited = true;
                            let bar = 115_200;
                            for op in [
                                json!({"do": "clip", "track": tracks[0]["id"], "clip": id(0, "id"), "start": 2 * bar}),
                                json!({"do": "copy", "track": tracks[2]["id"], "clip": id(2, "id"), "start": 3 * bar}),
                            ] {
                                s.send_command(Command::Jam(JamCmd::Op(op)));
                            }
                        }
                    } else if !loaded
                        && vm.open.as_ref().is_some_and(|o| {
                            o.song
                                .as_ref()
                                .is_some_and(|v| v["tracks"].as_array().is_some_and(Vec::is_empty))
                        })
                    {
                        loaded = true;
                        let mut files: Vec<_> = std::fs::read_dir(dir)
                            .into_iter()
                            .flat_map(|d| d.flatten().map(|e| e.path()))
                            .collect();
                        files.sort();
                        let mode = demo.mode.clone();
                        s.jam.update(cx, |j, cx| j.demo_load(&files, mode.as_deref(), cx));
                        for op in [
                            json!({"do": "marker", "at": 4, "name": "Verse"}),
                            json!({"do": "comment", "at": 8, "text": "Tighten this bar @Ann"}),
                        ] {
                            s.send_command(Command::Jam(JamCmd::Op(op)));
                        }
                    }
                    cx.notify();
                    edited
                });
                if step.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
    }
}

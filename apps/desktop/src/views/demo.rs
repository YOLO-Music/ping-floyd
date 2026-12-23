//! Test copies only (`--mute-audio`): open screens by themselves, so an on-screen check needs no mouse.
use std::time::Duration;

use gpui::{Context, Focusable as _};
use pf_core::jam::state::JamCmd;
use pf_core::{Command, Phase};
use serde_json::json;

use super::{Demo, Pane, Shell};
use crate::settings_nav::Section;

impl Shell {
    /// Waits for the room, then opens what `demo` asks: User settings at a section, and/or a new song with the
    /// folder's files on tracks (and Mix mode). A poll, not a watcher: it only runs in test copies.
    pub(super) fn start_demo(demo: Demo, cx: &mut Context<Self>) {
        if let Some(file) = &demo.smoke {
            Self::start_script(file, cx);
        }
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
                        s.demo_show_jam(cx);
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

    /// The jam room in the main window with the keyboard in it, as a click on a song leaves it (`go_to_song`).
    fn demo_show_jam(&mut self, cx: &mut Context<Self>) {
        self.pane = Pane::Jam;
        let jam = self.jam.clone();
        // a poll has no window in hand: focus once this update is over
        cx.defer(move |cx| {
            if let Some(w) = cx.windows().iter().find_map(gpui::AnyWindowHandle::downcast::<Shell>) {
                drop(w.update(cx, |_, w, cx| w.focus(&jam.focus_handle(cx), cx)));
            }
        });
    }

    /// `--smoke file.json`: `[{"at": ms, "do": "chat"|"file"|"react"|"voice"|"mixer"|"settings"|"join"|"click"|"stopclick"|
    /// "playall"|"stopplay"|"deafen"|"chatpane"|"select"|"probe"|"jam-open"|"plays-for"|"play"|"notes"|"note"|"quality"|"max-all"|
    /// "buffer", ...}]`, each step `at` ms after the room accepted us (the steps in order). Test copies only.
    ///
    /// Input steps (`views/drive.rs`, a `--features smoke` build): `tap`, `drag`, `scroll`, `type`, `key`, `wait`,
    /// `shot`, `quit`. They need no room, and a script that starts with one counts `at` from the launch. A step that
    /// fails ends the run with exit code 1; `quit` ends it with 0.
    #[allow(clippy::too_many_lines)] // one script loop: the room steps and their gate
    fn start_script(file: &std::path::Path, cx: &mut Context<Self>) {
        let steps: Vec<serde_json::Value> = std::fs::read_to_string(file)
            .map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
            .unwrap_or_else(|e| failed(&format!("{}: {e}", file.display())));
        // the whole script, before any of it runs: a misspelt step must not pass as one that did nothing
        if let Some((n, st)) = steps.iter().enumerate().find(|(_, st)| !is_input(st) && !is_room(st)) {
            failed(&format!("step {} {st} failed: unknown step", n + 1));
        }
        cx.spawn(async move |this, cx| {
            let mut joined_at = steps
                .first()
                .filter(|st| is_input(st))
                .map(|_| std::time::Instant::now());
            let mut next = 0;
            let mut waiting = None; // since when a room step has had no room
            while next < steps.len() {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let st = &steps[next];
                #[cfg(feature = "smoke")]
                if steps.get(next + 1).is_some_and(|s| s["do"] == "frames") {
                    // what this step sets off starts on a held clock, for the pictures after it
                    super::drive::hold(cx);
                }
                if is_input(st) {
                    if joined_at.is_some_and(|t| due(st, t)) {
                        next += 1;
                        take_input(next, st, cx).await;
                    }
                    continue;
                }
                let Ok(phase) = this.read_with(cx, |s, _| s.room.phase.clone()) else {
                    break;
                };
                if phase == Phase::Joined {
                    waiting = None;
                } else {
                    let limit = Duration::from_millis(st["for"].as_u64().unwrap_or(JOIN_PATIENCE));
                    if waiting.get_or_insert_with(std::time::Instant::now).elapsed() >= limit {
                        failed(&format!("step {} {st} failed: not in the room ({phase:?})", next + 1));
                    }
                }
                let done = this.update(cx, |s, cx| {
                    if s.room.phase != Phase::Joined {
                        return;
                    }
                    let t0 = *joined_at.get_or_insert_with(std::time::Instant::now);
                    if t0.elapsed().as_millis() < u128::from(st["at"].as_u64().unwrap_or(0)) {
                        return;
                    }
                    next += 1;
                    let text = st["text"].as_str().unwrap_or_default().to_string();
                    let channel = s.chat.channels.first().map_or_default(|c| c.name.clone());
                    match st["do"].as_str().unwrap_or_default() {
                        "chat" => s.send_command(Command::SendChat {
                            channel,
                            text,
                            reply: None,
                        }),
                        "file" => s.share_paths(&[st["path"].as_str().unwrap_or_default().into()], cx),
                        "react" => {
                            let id = s
                                .chat
                                .channels
                                .first()
                                .and_then(|c| c.messages.iter().rev().find_map(|m| m.id.clone()));
                            if let Some(id) = id {
                                s.send_command(Command::React {
                                    channel,
                                    id,
                                    emoji: st["emoji"].as_str().unwrap_or("👍").into(),
                                });
                            }
                        }
                        "voice" => {
                            let v = s
                                .room
                                .voice_channels
                                .first()
                                .cloned()
                                .filter(|_| st["on"].as_bool() != Some(false));
                            s.send_command(Command::SetVoice(v));
                        }
                        "mixer" => s.toggle_mixer(cx),
                        // the jam room by script: open the first song, Plays for, Play, the Notes panel and a note
                        "jam-open" => {
                            let first = s.jam_vm.borrow().songs.first().map(|s| s.id.clone());
                            if let Some(id) = first {
                                s.demo_show_jam(cx);
                                s.send_command(Command::Jam(JamCmd::Open(id)));
                            }
                        }
                        "plays-for" | "play" | "notes" | "note" => s.jam.update(cx, |j, cx| j.smoke_step(st, cx)),
                        // Voice and audio in User settings: what its chips and switch send (a script has no mouse)
                        "quality" | "max-all" | "buffer" => s.smoke_setting(st, cx),
                        "settings" => {
                            let name = st["section"].as_str().unwrap_or("account");
                            let found = Section::ALL.into_iter().find(|x| x.label().to_lowercase() == name);
                            s.open_settings(found.unwrap_or(Section::Account), cx);
                        }
                        "join" => {
                            s.address
                                .update(cx, |t, cx| t.set_text(st["room"].as_str().unwrap_or_default(), cx));
                            s.join_typed(cx);
                        }
                        // playing together (#1171): the click and the open song for everyone, Deafen, and a log line of
                        // the engine's playhead
                        "click" => s.send_command(Command::Jam(JamCmd::Click {
                            bpm: st["bpm"].as_f64(),
                            beats: st["beats"].as_u64().and_then(|b| u32::try_from(b).ok()),
                        })),
                        "stopclick" => s.send_command(Command::Jam(JamCmd::StopClick)),
                        "playall" => s.send_command(Command::Jam(JamCmd::PlayEveryone {
                            from: st["from"].as_f64().unwrap_or(0.0),
                            loop_: None,
                        })),
                        "stopplay" => s.send_command(Command::Jam(JamCmd::StopPlay)),
                        "deafen" => s.toggle_deafen(),
                        "chatpane" => s.pane = Pane::Chat,
                        "select" => s.jam.update(cx, super::jam::JamView::demo_select),
                        x if x.starts_with("jam-") => s.jam.update(cx, |j, cx| j.smoke_step(st, cx)),
                        "probe" => s.jam.read(cx).probe(),
                        other => tracing::warn!("smoke: unknown step {other}"),
                    }
                    cx.notify();
                });
                if done.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Voice and audio in User settings, by script: what its chips and switch send (a script has no mouse).
    fn smoke_setting(&mut self, st: &serde_json::Value, cx: &mut Context<Self>) {
        match st["do"].as_str().unwrap_or_default() {
            "quality" => {
                let q = match st["to"].as_str() {
                    Some("high") => pf_core::AudioQuality::High,
                    Some("data") => pf_core::AudioQuality::DataSaver,
                    _ => pf_core::AudioQuality::Max,
                };
                self.send_command(Command::SetAudioQuality(q));
                self.set_prefs(|p| p.audio_quality = q, cx);
            }
            "max-all" => {
                let on = st["on"].as_bool().unwrap_or(true);
                self.send_command(Command::SetMaxEverything(on));
                self.set_prefs(|p| p.max_all = on, cx);
            }
            _ => {
                let b = if st["to"].as_str() == Some("smoothest") {
                    pf_core::VoiceBuffer::Smoothest
                } else {
                    pf_core::VoiceBuffer::Lowest
                };
                self.send_command(Command::SetVoiceBuffer(b));
                self.set_prefs(|p| p.voice_buffer = b, cx);
            }
        }
    }
}

/// How long a room step waits for the room, unless it says (`for`, ms).
const JOIN_PATIENCE: u64 = 30_000;

fn is_input(st: &serde_json::Value) -> bool {
    matches!(
        st["do"].as_str(),
        Some(
            "tap"
                | "hover"
                | "drag"
                | "scroll"
                | "type"
                | "key"
                | "wait"
                | "shot"
                | "frames"
                | "hold"
                | "fx"
                | "share"
                | "speak"
                | "resize"
                | "quit"
        )
    )
}

/// The steps the loop above runs once the room is joined.
fn is_room(st: &serde_json::Value) -> bool {
    const STEPS: &str = "chat file react voice mixer settings join click stopclick playall stopplay deafen chatpane \
        select probe quality max-all buffer jam-open plays-for play notes note jam-at jam-loop jam-punch jam-count \
        jam-arm jam-rec jam-undo jam-dump";
    st["do"]
        .as_str()
        .is_some_and(|d| STEPS.split_whitespace().any(|s| s == d))
}

#[cfg(feature = "smoke")]
async fn input_step(st: &serde_json::Value, cx: &mut gpui::AsyncApp) -> Result<(), String> {
    super::drive::run(st, cx).await
}

#[cfg(not(feature = "smoke"))]
#[allow(clippy::unused_async)] // the signature of the one above
async fn input_step(_: &serde_json::Value, _: &mut gpui::AsyncApp) -> Result<(), String> {
    Err("this build takes no input: cargo build -p pf-desktop --features smoke".into())
}

fn due(st: &serde_json::Value, since: std::time::Instant) -> bool {
    since.elapsed().as_millis() >= u128::from(st["at"].as_u64().unwrap_or(0))
}

/// The `n`th step, an input one: `quit` passes the run, a failure ends it.
async fn take_input(n: usize, st: &serde_json::Value, cx: &mut gpui::AsyncApp) {
    if st["do"] == "quit" {
        eprintln!("smoke: PASS, {n} steps");
        crate::mixer::flush_saves(); // exit() skips the quit hooks
        std::process::exit(0);
    }
    if let Err(why) = input_step(st, cx).await {
        failed(&format!("step {n} {st} failed: {why}"));
    }
}

/// The run's clear result when it can't go on.
fn failed(why: &str) -> ! {
    tracing::error!("smoke: {why}");
    eprintln!("smoke: FAIL: {why}");
    std::process::exit(1)
}

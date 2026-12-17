//! Recording in the jam room (#1028): the arms (a strip onto a new track from the bar's R, or onto a track from its
//! R), Click, Count-in and Punch, and a take: the room's record lock first, then the engine arms a FLAC per strip,
//! counts in or pre-rolls, records, and writes `<file>.done`, which lands it (`JamCmd::TakeDone`) and frees the lock.
//! Where and how it starts and lands is pf-core's `jam::record`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{Context, IntoElement, StatefulInteractiveElement, Styled, prelude::*, rgb};
use pf_core::jam::files::take_file;
use pf_core::jam::pass::Span;
use pf_core::jam::record::{self, Transport};
use pf_core::jam::rules::RATE;
use pf_core::jam::state::JamCmd;
use pf_core::jam::take::Sidecar;
use pf_engine::{JamArmTake, JamTakeDone};
use serde_json::Value;

use super::model::Track;
use super::{BG, JamView, btn, lamp};

const REC: u32 = 0x00f3_8ba8;
/// How long the room has to give the lock, and the engine to close a take's files.
const LOCK_WAIT: Duration = Duration::from_secs(5);
const DONE_WAIT: Duration = Duration::from_secs(15);

/// The arms, the record settings and the take under way.
#[derive(Default)]
pub(super) struct Rec {
    /// Strip key → the track it records onto (`None`: a new track).
    arms: Vec<(String, Option<Value>)>,
    click: bool,
    /// Bars of count-in: 0, 1 or 2.
    count_in: u32,
    punch: bool,
    phase: Phase,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Locking(Instant),
    Recording {
        takes: Vec<Take>,
        punch_at: Option<f64>,
    },
    Stopping {
        takes: Vec<Take>,
        since: Instant,
    },
}

struct Take {
    id: String,
    path: PathBuf,
    done: bool,
}

impl Rec {
    pub(super) fn busy(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }
}

impl JamView {
    /// The armed strips as (engine place, key, track); arms whose strip is gone are left out.
    fn armed(&self) -> Vec<(usize, String, Option<Value>)> {
        let strips = self.player.strips();
        self.rec
            .arms
            .iter()
            .filter_map(|(k, t)| Some((strips.iter().position(|s| &s.0 == k)?, k.clone(), t.clone())))
            .collect()
    }

    /// Record (R): takes the lock, or stops the take, or gives up waiting for the lock.
    pub(super) fn record(&mut self, cx: &mut Context<Self>) {
        match self.rec.phase {
            Phase::Idle => self.rec_start(cx),
            Phase::Locking(_) => {
                self.send(JamCmd::Unlock);
                self.rec.phase = Phase::Idle;
            }
            Phase::Recording { .. } => self.play_stop(cx),
            Phase::Stopping { .. } => {}
        }
        cx.notify();
    }

    fn rec_start(&mut self, cx: &mut Context<Self>) {
        let say = |s: &mut Self, m: &str| s.status = Some(m.to_owned());
        if !self.player.can_record() {
            return say(self, "Recording needs the audio engine.");
        }
        if self.read_only() {
            return say(self, "Offline: recording waits for the room.");
        }
        let (Some(src), Some(_)) = (self.src.clone(), &self.dir) else {
            return;
        };
        if self.armed().is_empty() {
            // nothing armed: the first strip, onto a new track (today's default arm)
            let Some((key, _)) = self.player.strips().into_iter().next() else {
                return say(self, "Add an input in the mixer to record.");
            };
            self.rec.arms = vec![(key, None)];
        }
        let routes: Vec<Option<Value>> = self.armed().into_iter().map(|a| a.2).collect();
        let locks = self.vm.open.as_ref().map_or_else(Vec::new, |o| o.locks.clone());
        if let Some(no) = record::refusal(&src, &routes, &locks) {
            return say(self, &no);
        }
        self.status = None;
        #[allow(clippy::cast_possible_truncation)] // at most the mixer's strips
        let takes = routes.len() as u32;
        self.send(JamCmd::Lock {
            tracks: routes.into_iter().flatten().collect(),
            takes,
        });
        self.rec.phase = Phase::Locking(Instant::now());
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                if !this.update(cx, Self::rec_tick).unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The lock is ours: arm, then record from the record point (counting in, pre-rolling, or where it plays).
    fn rec_begin(&mut self) -> Phase {
        let (Some(song), Some(dir)) = (self.song.clone(), self.dir.clone()) else {
            self.send(JamCmd::Unlock);
            return Phase::Idle;
        };
        let span = |(start, end)| Span { start, end };
        let t = Transport {
            now: self.now(),
            playing: self.transport.playing(),
            bar: song.bar(),
            count_in: self.rec.count_in,
            snap: self.snap,
            cycle: self.loop_span().map(span),
            punch: self.cycle.filter(|_| self.rec.punch).map(span),
        };
        let st = record::start(&t);
        if let Err(e) = std::fs::create_dir_all(dir.join("takes")) {
            self.status = Some(format!("Couldn't record: {e}"));
            self.send(JamCmd::Unlock);
            return Phase::Idle;
        }
        let (mut takes, mut arm) = (Vec::new(), Vec::new());
        for (strip, key, track) in self.armed() {
            let id = record::take_id();
            let Some(path) = take_file(&dir, &id, "flac") else {
                continue;
            };
            #[allow(clippy::cast_possible_truncation)] // samples
            let start = st.cut.map_or(t.now, |c| c.start).round() as i64;
            self.send(JamCmd::TakeArmed(Sidecar {
                id: id.clone(),
                room: String::new(),
                song: song.id.clone(),
                track: track.unwrap_or(Value::Null),
                start,
                punch: st.cut,
                strip: key,
                ext: "flac".into(),
                dry: None,
                passes: Vec::new(),
                done: false,
                offline: false,
            }));
            arm.push(JamArmTake {
                strip,
                path: path.clone(),
            });
            takes.push(Take { id, path, done: false });
        }
        self.player.arm(arm);
        self.player.record(true);
        if st.restart {
            self.player.cycle(self.loop_span());
            self.transport.pos = st.from;
            self.transport.play(Instant::now(), f64::INFINITY);
            self.player.play_lead(st.from, st.lead);
            self.head_was = None;
        }
        // shortcut: a quarter second stands in for the strips' latency, as the playhead is seen; the landing cuts exactly
        let punch_at = record::punch_out_at(t.punch, t.cycle, RATE / 4.0);
        Phase::Recording { takes, punch_at }
    }

    /// Stop was pressed while recording: the engine's stop ends the take, its files close.
    pub(super) fn rec_stopped(&mut self) {
        if let Phase::Recording { takes, .. } = std::mem::take(&mut self.rec.phase) {
            self.rec.phase = Phase::Stopping {
                takes,
                since: Instant::now(),
            };
        } else if let Phase::Locking(_) = self.rec.phase {
            self.send(JamCmd::Unlock);
            self.rec.phase = Phase::Idle;
        }
    }

    /// Every 50 ms while a take is under way; false once it's over.
    fn rec_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let phase = match std::mem::take(&mut self.rec.phase) {
            Phase::Idle => return false,
            Phase::Locking(since) if self.vm.open.as_ref().is_some_and(|o| o.locks.iter().any(|l| l.mine)) => {
                let _ = since;
                self.rec_begin()
            }
            Phase::Locking(since) if since.elapsed() > LOCK_WAIT => {
                self.send(JamCmd::Unlock); // also a lock that comes after we stopped waiting
                if self.vm.status.is_none() {
                    self.status = Some("Couldn't start recording: the room server didn't answer.".into());
                }
                Phase::Idle
            }
            Phase::Recording { takes, punch_at } if punch_at.is_some_and(|p| self.now() > p) => {
                self.player.record(false); // the punch-out: the take ends, playing goes on
                Phase::Stopping {
                    takes,
                    since: Instant::now(),
                }
            }
            Phase::Stopping { mut takes, since } => {
                for t in takes.iter_mut().filter(|t| !t.done) {
                    let mut f = t.path.clone().into_os_string();
                    f.push(".done");
                    let Ok(b) = std::fs::read(&f) else { continue };
                    t.done = true;
                    let _ = std::fs::remove_file(&f);
                    match serde_json::from_slice::<JamTakeDone>(&b) {
                        Ok(d) => {
                            if let Some(e) = &d.error {
                                self.status = Some(format!("A take couldn't be saved: {e}"));
                            }
                            #[allow(clippy::cast_precision_loss)] // samples
                            let passes =
                                record::passes(d.at as f64, d.head as f64, d.frames as f64, d.latency, d.cycle);
                            self.send(JamCmd::TakeDone {
                                id: t.id.clone(),
                                passes,
                            });
                        }
                        Err(e) => self.status = Some(format!("A take couldn't be read back: {e}")),
                    }
                }
                if takes.iter().all(|t| t.done) || since.elapsed() > DONE_WAIT {
                    if !takes.iter().all(|t| t.done) {
                        self.status = Some("A take didn't finish: the audio engine stopped answering.".into());
                    }
                    self.send(JamCmd::Unlock);
                    Phase::Idle
                } else {
                    Phase::Stopping { takes, since }
                }
            }
            p => p,
        };
        let going = !matches!(phase, Phase::Idle);
        self.rec.phase = phase;
        cx.notify();
        going
    }

    /// The bar's record controls: Record, Click, Count-in, Punch, then an R per mixer strip (onto a new track).
    pub(super) fn render_rec(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let (label, tip) = match self.rec.phase {
            Phase::Idle => ("● Record", "Record the armed inputs (R)"),
            Phase::Locking(_) => ("● Waiting…", "Waiting for the room's record lock: click to give up"),
            Phase::Recording { .. } => ("■ Recording", "Stop recording (R or Space)"),
            Phase::Stopping { .. } => ("● Saving…", "Saving the take"),
        };
        let on = self.rec.busy();
        let mut out = vec![
            btn("jam-rec", label, tip)
                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                .when(on, |d| d.bg(rgb(REC)).text_color(rgb(BG)))
                .on_click(cx.listener(|s, _, _, cx| s.record(cx)))
                .into_any_element(),
            lamp("jam-click", "Click", "The metronome", self.rec.click, REC)
                .on_click(cx.listener(|s, _, _, cx| {
                    s.rec.click = !s.rec.click;
                    cx.notify();
                }))
                .into_any_element(),
        ];
        let count = match self.rec.count_in {
            0 => "Count-in off",
            1 => "Count-in 1 bar",
            _ => "Count-in 2 bars",
        };
        out.push(
            btn("jam-count-in", count, "Bars counted in before a take (none, 1, 2)")
                .on_click(cx.listener(|s, _, _, cx| {
                    s.rec.count_in = (s.rec.count_in + 1) % 3;
                    cx.notify();
                }))
                .into_any_element(),
        );
        out.push(
            lamp(
                "jam-punch",
                "Punch",
                "Punch: record only inside the cycle brace, after a bar of pre-roll",
                self.rec.punch,
                REC,
            )
            .on_click(cx.listener(|s, _, _, cx| {
                s.rec.punch = !s.rec.punch;
                cx.notify();
            }))
            .into_any_element(),
        );
        let strips = self.player.strips();
        for (i, (key, name)) in strips.into_iter().enumerate() {
            let arm = self.rec.arms.iter().find(|a| a.0 == key);
            let on = arm.is_some();
            let to = arm.and_then(|a| a.1.as_ref()).and_then(|t| {
                self.song
                    .as_ref()
                    .and_then(|s| s.tracks.iter().find(|x| &x.id == t).map(|x| x.name.clone()))
            });
            let text = match &to {
                Some(t) => format!("R {name} → {t}"),
                None => format!("R {name}"),
            };
            let k = key.clone();
            out.push(
                btn(("jam-arm", i), text, &format!("Arm {name} to record onto a new track"))
                    .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                    .when(on, |d| d.bg(rgb(REC)).text_color(rgb(BG)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.rec.busy() {
                            if s.rec.arms.iter().any(|a| a.0 == k) {
                                s.rec.arms.retain(|a| a.0 != k);
                            } else {
                                s.rec.arms.push((k.clone(), None));
                            }
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        out
    }

    /// A track's R: records the next mixer strip onto it (each click the next strip, then off), like "Record <name>
    /// here". Not on an instrument track.
    pub(super) fn track_arm(&self, t: &Track, i: usize, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if t.instrument || self.read_only() {
            return None;
        }
        let strips = self.player.strips();
        let here = self
            .rec
            .arms
            .iter()
            .find(|a| a.1.as_ref() == Some(&t.id))
            .map(|a| a.0.clone());
        let name = here
            .as_ref()
            .and_then(|k| strips.iter().find(|s| &s.0 == k))
            .map(|s| s.1.clone());
        let next = match &here {
            None => strips.first(),
            Some(k) => strips.iter().skip_while(|s| &s.0 != k).nth(1),
        }
        .cloned();
        let tip = match &next {
            Some((_, n)) => format!("Record {n} here"),
            None => "Disarm this track".to_owned(),
        };
        let id = t.id.clone();
        let label = name.map_or_else(|| "R".to_owned(), |n| format!("R ← {n}"));
        Some(
            btn(("jam-track-arm", i), label, &tip)
                .aria_toggled(if here.is_some() {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .when(here.is_some(), |d| d.bg(rgb(REC)).text_color(rgb(BG)))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if !s.rec.busy() {
                        s.rec.arms.retain(|a| a.1.as_ref() != Some(&id));
                        if let Some((k, _)) = &next {
                            // one strip records onto one place
                            s.rec.arms.retain(|a| &a.0 != k);
                            s.rec.arms.push((k.clone(), Some(id.clone())));
                        }
                    }
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    /// The click as set, for the engine (sent only when it changes).
    pub(super) fn sync_click(&mut self) {
        if let Some(s) = &self.song {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 1 to 12 beats
            let beats = s.beats.round().clamp(1.0, 12.0) as u32;
            self.player.click(self.rec.click, s.bpm, beats);
        }
    }
}

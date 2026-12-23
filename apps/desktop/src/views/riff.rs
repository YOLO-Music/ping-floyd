//! Recording a riff (today's riff.ts): the 🎤 by the message box takes up to 60 s of our own mix (what friends hear,
//! `call::Recording`), with a meter and timer; Stop makes an MP3 you play (the chat's riff card), send or discard.
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    Context, InteractiveElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, div, rgb,
};
use pf_core::{Command, RiffVm};
use pf_engine::Kind;

use super::player::riff_card;
use super::{Shell, button, pal};
use crate::call::Recording;
use crate::widgets::motion::T_2;
use crate::widgets::tokens::{self as t, u};
use crate::widgets::{Enter, Motion as _};

const RATE: usize = 48_000;
/// rules.ts `RIFF`: seconds at most, and the waveform's bars.
const SECONDS: usize = 60;
const PEAKS: usize = 100;
const KBPS: u32 = 192;
/// Nothing at all from the device this long: give up.
const SILENT_DEVICE: Duration = Duration::from_secs(5);
/// The room's ticket for a send, at most this long (today's `roomAsk`).
const TICKET_WAIT: Duration = Duration::from_secs(15);
/// The whole MP3 went and no answer came: the room may have posted it, so say so before a Retry posts it twice.
const MAY_HAVE_LANDED: &str = "Your riff may not have reached the room: check the chat before you Retry.";

/// The recording, and then the take to play, send or discard. One at a time.
#[derive(Default)]
pub(super) struct Riffs {
    rec: Option<Rec>,
    take: Option<Take>,
    n: u32,
}

struct Rec {
    channel: String,
    room: Option<String>,
    mix: Recording,
    started: Instant,
}

struct Take {
    /// Names the upload and the player's copy.
    id: String,
    channel: String,
    room: Option<String>,
    /// Its card and MP3, once encoded.
    ready: Option<(RiffVm, Arc<Vec<u8>>)>,
    sending: bool,
    /// Sends so far, and whether the last one's ticket is still to come (a late one is ignored).
    asked: u32,
    awaiting: bool,
    /// The last send didn't arrive: the button says Retry.
    failed: bool,
}

/// `n` peaks (0 to 1, two decimals): each slice's largest sample of either channel.
fn peaks(channels: &[Vec<f32>], n: usize) -> Vec<f64> {
    let len = channels.first().map_or(0, Vec::len);
    (0..n)
        .map(|i| {
            let p = channels
                .iter()
                .flat_map(|c| &c[i * len / n..(i + 1) * len / n])
                .fold(0f32, |p, v| p.max(v.abs()));
            (f64::from(p.min(1.0)) * 100.0).round() / 100.0
        })
        .collect()
}

/// Why a post failed: with every byte gone and no answer, the room may have it (as files.rs guards a file).
fn landed_or(why: String, sent: u64, len: u64) -> String {
    if sent >= len && why == pf_core::jam::net::NO_ROOM {
        MAY_HAVE_LANDED.into()
    } else {
        why
    }
}

/// A take ready to play and send.
struct Made {
    card: RiffVm,
    channels: Vec<Vec<f32>>,
    mp3: Vec<u8>,
}

/// The recording's samples as a take, or why there isn't one.
fn make(mut samples: Vec<f32>, id: String) -> Result<Made, String> {
    samples.truncate(SECONDS * RATE * 2);
    // under half a second
    if samples.len() < RATE {
        return Err("Too short: record at least half a second.".into());
    }
    let channels = channels(&samples);
    let mp3 = pf_files::encode_mp3(&channels, RATE as u32, KBPS, &mut |_| {})
        .map_err(|e| format!("Couldn't make the riff: {e}"))?;
    let card = RiffVm {
        blob: id,
        ext: "mp3".into(),
        length: channels[0].len() as f64 / RATE as f64,
        peaks: peaks(&channels, PEAKS),
        url: String::new(),
    };
    Ok(Made { card, channels, mp3 })
}

/// Interleaved stereo as one channel when both sides are the same (a mono source: a mono MP3), else two.
fn channels(samples: &[f32]) -> Vec<Vec<f32>> {
    let side = |k: usize| samples.as_chunks::<2>().0.iter().map(|f| f[k]).collect::<Vec<f32>>();
    let (l, r) = (side(0), side(1));
    if l == r { vec![l] } else { vec![l, r] }
}

fn clock(secs: usize) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

impl Shell {
    /// Something a switch or a leave would lose.
    pub(super) fn riff_unsent(&self) -> bool {
        self.riffs.rec.is_some() || self.riffs.take.is_some()
    }

    pub(super) fn riff_recording(&self) -> bool {
        self.riffs.rec.is_some()
    }

    /// A kick, a lost or a refused room: the recording goes, a finished take waits for that room.
    pub(super) fn riff_drop_recording(&mut self) {
        self.riffs.rec = None;
    }

    /// The rule: a riff records only while its bar is on screen; anything that takes it off stops it and keeps the take.
    pub(super) fn riff_only_on_screen(&mut self, cx: &mut Context<Self>) {
        if !(self.entered && !self.adding && self.settings_ui.is_none()) {
            self.riff_stop(cx);
        }
    }

    pub(super) fn riff_drop(&mut self) {
        self.riffs.rec = None;
        self.riff_forget();
    }

    /// Lets go of the take and its samples.
    fn riff_forget(&mut self) {
        if self.riffs.take.take().is_some() {
            if let Some(out) = &self.voice_ui.cue_out {
                out.stop_kind(Kind::Riff);
            }
            self.player_forget();
        }
    }

    /// Mute or Deafen: friends hear nothing, so neither does a riff.
    fn riff_silent(&self) -> bool {
        self.room.call.muted || self.room.call.deafened
    }

    /// The 🎤 button: start, or stop.
    pub(super) fn riff_button(&mut self, cx: &mut Context<Self>) {
        if self.riffs.rec.is_some() {
            return self.riff_stop(cx);
        }
        if self.riffs.take.is_some() {
            return self.riff_notice("Send or discard the riff you recorded first.", cx);
        }
        let Some(channel) = self.open_name() else { return };
        self.riff_start(channel, cx);
    }

    fn riff_start(&mut self, channel: String, cx: &mut Context<Self>) {
        if self.riff_silent() {
            return self.riff_notice(
                "Couldn't record: You're muted, and a riff records what friends would hear. Unmute, then record.",
                cx,
            );
        }
        let Some(mix) = self.voice_ui.cue_out.as_ref().and_then(crate::call::Cues::record) else {
            return self.riff_notice("Couldn't record: the audio engine isn't running.", cx);
        };
        self.riffs.rec = Some(Rec {
            channel,
            room: self.current_url.clone(),
            mix,
            started: Instant::now(),
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if !this.update(cx, Shell::riff_record_tick).unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn riff_notice(&mut self, text: &str, cx: &mut Context<Self>) {
        self.notice = Some(text.into());
        cx.notify();
    }

    /// Every 100 ms while recording: 60 s ends it (so does the bar going off screen), another room drops it. False when
    /// done. Mute and Deafen silence it in the audio path (`call.rs`).
    fn riff_record_tick(&mut self, cx: &mut Context<Self>) -> bool {
        self.riff_only_on_screen(cx);
        let Some(rec) = &self.riffs.rec else { return false };
        if rec.room != self.current_url {
            self.riffs.rec = None;
        } else if rec.mix.frames() >= SECONDS * RATE {
            self.riff_stop(cx);
        } else if rec.mix.frames() == 0 && rec.started.elapsed() > SILENT_DEVICE {
            self.riffs.rec = None;
            self.riff_notice("Couldn't record: nothing came from the audio device.", cx);
        }
        cx.notify();
        self.riffs.rec.is_some()
    }

    pub(super) fn riff_stop(&mut self, cx: &mut Context<Self>) {
        let Some(rec) = self.riffs.rec.take() else { return };
        rec.mix.stop();
        self.riffs.n += 1;
        let id = format!("riff-take-{}", self.riffs.n);
        self.riffs.take = Some(Take {
            id: id.clone(),
            channel: rec.channel,
            room: rec.room,
            ready: None,
            sending: false,
            asked: 0,
            awaiting: false,
            failed: false,
        });
        let (mix, blob) = (rec.mix, id.clone());
        cx.spawn(async move |this, cx| {
            // up to 23 MB of samples: split, measured and encoded off the UI thread (ADR-025)
            let made = cx
                .background_executor()
                .spawn(async move { make(mix.finish(), blob) })
                .await;
            this.update(cx, |s, cx| s.riff_made(&id, made, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    fn riff_made(&mut self, id: &str, made: Result<Made, String>, cx: &mut Context<Self>) {
        let Some(take) = self.riffs.take.as_mut().filter(|t| t.id == id) else {
            return; // discarded meanwhile
        };
        match made {
            Ok(m) => {
                take.ready = Some((m.card, Arc::new(m.mp3)));
                self.player_keep(id, m.channels);
            }
            Err(why) => {
                self.riffs.take = None;
                self.notice = Some(why);
            }
        }
        cx.notify();
    }

    fn riff_discard(&mut self, cx: &mut Context<Self>) {
        self.stop_players(None, cx);
        self.riff_forget();
        self.focus = Some(super::Focus::Message);
        cx.notify();
    }

    fn riff_send(&mut self, cx: &mut Context<Self>) {
        let Some(take) = self.riffs.take.as_mut().filter(|t| !t.sending) else {
            return;
        };
        let Some((card, mp3)) = &take.ready else { return };
        let Ok(size) = u32::try_from(mp3.len()) else { return };
        let ask = Command::StoreRiff {
            id: take.id.clone(),
            channel: take.channel.clone(),
            size,
            length: card.length,
            peaks: card.peaks.clone(),
        };
        take.sending = true;
        take.awaiting = true;
        take.asked += 1;
        let (id, asked) = (take.id.clone(), take.asked);
        self.send_command(ask);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TICKET_WAIT).await;
            this.update(cx, |s, cx| {
                let waiting = (s.riffs.take.as_ref()).is_some_and(|t| t.id == id && t.awaiting && t.asked == asked);
                if waiting {
                    s.riff_ticket(&id, &Err("The room didn't answer.".into()), cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The room's answer for a riff: upload the MP3 to the ticket (the room then posts the message). False when `id`
    /// isn't the take's.
    pub(super) fn riff_ticket(&mut self, id: &str, answer: &Result<String, String>, cx: &mut Context<Self>) -> bool {
        let Some(take) = self.riffs.take.as_mut().filter(|t| t.id == id) else {
            return false;
        };
        if !std::mem::take(&mut take.awaiting) {
            return true; // too late: this send already gave up
        }
        let (Ok(url), Some((_, mp3))) = (answer, take.ready.clone()) else {
            self.riff_sent(id, answer.clone().map(drop), cx);
            return true;
        };
        let (url, id) = (url.clone(), id.to_owned());
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let len = mp3.len() as u64;
                    let body = std::io::Cursor::new(mp3.to_vec());
                    let sent = Arc::new(AtomicU64::new(0));
                    let steps = Arc::clone(&sent);
                    pf_core::jam::net::post_reader(&url, body, len, move |n| steps.store(n, Ordering::Relaxed))
                        .map(drop)
                        .map_err(|why| landed_or(why, sent.load(Ordering::Relaxed), len))
                })
                .await;
            this.update(cx, |s, cx| s.riff_sent(&id, done, cx)).ok();
        })
        .detach();
        true
    }

    fn riff_sent(&mut self, id: &str, done: Result<(), String>, cx: &mut Context<Self>) {
        let Some(take) = self.riffs.take.as_mut().filter(|t| t.id == id) else {
            return;
        };
        match done {
            Ok(()) => {
                self.riff_forget();
                self.focus = Some(super::Focus::Message);
            }
            Err(why) => {
                take.sending = false;
                take.failed = true;
                self.notice = Some(if why == MAY_HAVE_LANDED {
                    why
                } else {
                    format!("Couldn't send the riff: {why}")
                });
            }
        }
        cx.notify();
    }

    /// The bar over the message box while recording or holding a take.
    pub(super) fn riff_bar(&mut self, cx: &mut Context<Self>) -> Option<crate::widgets::motion::Eased> {
        if self.riffs.take.as_ref().is_some_and(|t| t.room != self.current_url) {
            self.riff_forget();
        }
        let p = pal();
        let bar = div()
            .id("riff-bar")
            .debug_selector(|| "riff-bar".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(t::S_2)
            .py(u(6.))
            .pl(t::S_3)
            .pr(t::S_2)
            .rounded_t(t::R_MD)
            .text_size(t::FS_MD)
            .text_color(rgb(p.muted))
            .bg(rgb(p.panel));
        let acts = || div().ml_auto().flex().gap(t::S_2);
        let status = |text: String| {
            div()
                .id("riff-state")
                .role(Role::Status)
                .aria_label(SharedString::from(text.clone()))
                .child(text)
        };
        if let Some(rec) = &self.riffs.rec {
            let level = rec.mix.level().min(1.0);
            let text = format!(
                "Recording for #{}: {} of {}",
                rec.channel,
                clock(rec.mix.frames() / RATE),
                clock(SECONDS)
            );
            let meter = div()
                .id("riff-level")
                .role(Role::Meter)
                .aria_label("Riff level")
                .aria_numeric_value(f64::from(level))
                .aria_min_numeric_value(0.)
                .aria_max_numeric_value(1.)
                .w(u(120.))
                .h(u(8.))
                .rounded_full()
                .bg(rgb(p.row))
                .child(div().h_full().w(gpui::relative(level)).rounded_full().bg(rgb(p.accent)));
            let stop = button("riff-stop", "Stop").on_click(cx.listener(|s, _, _, cx| s.riff_stop(cx)));
            let bar = bar.child(status(text)).child(meter).child(acts().child(stop));
            return Some(bar.enter(Enter::RISE, T_2));
        }
        let take = self.riffs.take.as_ref()?;
        let text = match (take.sending, take.ready.is_some()) {
            (true, _) => "Sending…".into(),
            (false, true) => format!("Riff for #{}", take.channel),
            (false, false) => "Getting it ready…".into(),
        };
        let card = take.ready.as_ref().map(|(card, _)| card.clone());
        let send = if take.failed { "Retry" } else { "Send" };
        let mut bar = bar.child(status(text));
        if let Some(card) = card {
            bar = bar
                .child(riff_card(&card, &self.riff_now(), "take", &cx.weak_entity()))
                .child(
                    acts()
                        .child(
                            button("riff-discard", "Discard")
                                .bg(rgb(p.row))
                                .text_color(rgb(p.text))
                                .on_click(cx.listener(|s, _, _, cx| s.riff_discard(cx))),
                        )
                        .child(button("riff-send", send).on_click(cx.listener(|s, _, _, cx| s.riff_send(cx)))),
                );
        }
        Some(bar.enter(Enter::RISE, T_2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_take_the_louder_side_of_each_slice() {
        let p = peaks(&[vec![0.1, -0.5, 0.0, 0.0], vec![0.0, 0.0, 2.0, 0.25]], 2);
        assert_eq!(p, [0.5, 1.0]);
    }

    #[test]
    fn a_post_whose_answer_was_lost_says_to_look_before_a_retry() {
        let lost = pf_core::jam::net::NO_ROOM.to_owned();
        assert_eq!(landed_or(lost.clone(), 10, 10), MAY_HAVE_LANDED);
        assert_eq!(landed_or(lost.clone(), 4, 10), lost, "cut off midway: a Retry is safe");
        assert_eq!(landed_or("Too big.".into(), 10, 10), "Too big.");
    }

    #[test]
    fn a_mono_source_makes_one_channel() {
        assert_eq!(channels(&[0.5, 0.5, -0.5, -0.5]), [[0.5, -0.5]]);
        assert_eq!(channels(&[0.5, 0.0]), [[0.5], [0.0]]);
    }
}

#[cfg(test)]
mod shell_tests {
    use std::rc::Rc;

    use gpui::{TestAppContext, VisualTestContext};
    use pf_core::{ChatVm, Command, DmVm, PeopleVm, PersonVm, Phase, Problem};
    use pf_proto::{MemberId, Voice};

    use super::super::Pane;
    use super::super::harness::{Harness, shell};
    use super::super::shortcuts::Place;
    use super::*;
    use crate::rooms::SavedRoom;
    use crate::settings_nav::Section;

    /// In `#general` of a room, as after a join.
    fn enter(h: &Harness, cx: &mut TestAppContext) {
        cx.run_until_parked(); // the first (empty) room view applies before ours
        h.window
            .update(cx, |s, _, _| {
                s.current_url = Some("ws://x/room/a".into());
                s.entered = true;
            })
            .unwrap();
    }

    #[gpui::test]
    fn deafened_refuses_a_riff(cx: &mut TestAppContext) {
        let h = shell("deaf", false, cx);
        enter(&h, cx);
        h.window
            .update(cx, |s, _, cx| {
                s.room.call.deafened = true;
                s.riff_start("general".into(), cx);
                assert!(!s.riff_recording());
                assert!(s.notice.as_deref().unwrap().contains("You're muted"), "{:?}", s.notice);
            })
            .unwrap();
    }

    #[gpui::test]
    #[ignore = "needs the engine built"]
    fn a_kick_ends_the_recording_even_muted(cx: &mut TestAppContext) {
        let h = shell("kick", true, cx);
        enter(&h, cx);
        h.window
            .update(cx, |s, _, cx| {
                s.riff_start("general".into(), cx);
                assert!(s.riff_recording(), "{:?}", s.notice);
            })
            .unwrap();
        // muted first: a rejoin clears Mute, so the kick itself must end it
        h.window.update(cx, |s, _, _| s.room.call.muted = true).unwrap();
        h.room.send_modify(|r| {
            r.phase = Phase::Removed(Problem {
                message: "You were kicked.".into(),
                code: None,
            });
        });
        cx.run_until_parked();
        h.window.update(cx, |s, _, _| assert!(!s.riff_unsent())).unwrap();
    }

    #[gpui::test]
    #[ignore = "needs the engine built"]
    fn a_refused_send_keeps_the_take_and_offers_retry(cx: &mut TestAppContext) {
        let mut h = shell("retry", true, cx);
        enter(&h, cx);
        h.window
            .update(cx, |s, _, cx| s.riff_start("general".into(), cx))
            .unwrap();
        std::thread::sleep(Duration::from_secs(2));
        h.window.update(cx, |s, _, cx| s.riff_stop(cx)).unwrap();
        cx.run_until_parked(); // encoded
        h.window
            .update(cx, |s, _, cx| {
                s.riff_send(cx);
                let id = s
                    .riffs
                    .take
                    .as_ref()
                    .unwrap_or_else(|| panic!("no take: {:?}", s.notice))
                    .id
                    .clone();
                assert!(s.riff_ticket(&id, &Err("The connection to the room was lost.".into()), cx));
                let take = s.riffs.take.as_ref().unwrap();
                assert!(take.failed && !take.sending && take.ready.is_some());
                s.riff_discard(cx);
                assert!(!s.player_keeps_takes(), "a discarded take's samples are freed");
            })
            .unwrap();
        let sent = std::iter::from_fn(|| h.commands.try_recv().ok());
        assert_eq!(sent.filter(|c| matches!(c, Command::StoreRiff { .. })).count(), 1);
    }

    fn recording(h: &Harness, cx: &mut TestAppContext) {
        h.window
            .update(cx, |s, _, cx| {
                s.riff_start("general".into(), cx);
                assert!(s.riff_recording(), "{:?}", s.notice);
            })
            .unwrap();
        std::thread::sleep(Duration::from_secs(1));
    }

    fn stopped_and_kept(h: &Harness, cx: &mut TestAppContext) {
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, _| {
                assert!(!s.riff_recording());
                assert!(
                    s.riffs.take.as_ref().is_some_and(|t| t.ready.is_some()),
                    "{:?}",
                    s.notice
                );
            })
            .unwrap();
    }

    #[gpui::test]
    #[ignore = "needs the engine built"]
    fn a_join_settings_or_the_tray_stop_the_riff_and_keep_the_take(cx: &mut TestAppContext) {
        let h = shell("cover", true, cx);
        enter(&h, cx);
        recording(&h, cx);
        // the quick switcher, acct.rejoin: every path goes through join, which clears Mute
        h.window
            .update(cx, |s, _, cx| s.join("ann", "a", "pw", false, cx))
            .unwrap();
        stopped_and_kept(&h, cx);
        let again = |cx: &mut TestAppContext| {
            h.window
                .update(cx, |s, _, cx| {
                    s.riff_discard(cx);
                    s.entered = true;
                })
                .unwrap();
            recording(&h, cx);
        };
        again(cx);
        h.window
            .update(cx, |s, _, cx| s.open_settings(Section::Account, cx))
            .unwrap();
        stopped_and_kept(&h, cx);
        h.window.update(cx, |s, _, cx| s.close_settings(cx)).unwrap();
        again(cx);
        // the window's close button hides to the tray
        h.window.update(cx, |s, _, cx| assert!(!s.close_main(cx))).unwrap();
        stopped_and_kept(&h, cx);
    }

    fn take(s: &mut Shell) {
        s.riffs.take = Some(Take {
            id: "riff-take-1".into(),
            channel: "general".into(),
            room: s.current_url.clone(),
            ready: None,
            sending: false,
            asked: 0,
            awaiting: false,
            failed: false,
        });
    }

    #[gpui::test]
    fn a_refused_reconnect_keeps_the_finished_take(cx: &mut TestAppContext) {
        let h = shell("refused", false, cx);
        enter(&h, cx);
        h.window.update(cx, |s, _, _| take(s)).unwrap();
        h.room.send_modify(|r| {
            r.phase = Phase::Failed(Problem {
                message: "Wrong password.".into(),
                code: None,
            });
        });
        cx.run_until_parked();
        h.window.update(cx, |s, _, _| assert!(s.riffs.take.is_some())).unwrap();
    }

    #[gpui::test]
    fn the_switcher_asks_before_another_room_takes_the_riff(cx: &mut TestAppContext) {
        let mut h = shell("switch", false, cx);
        enter(&h, cx);
        h.window
            .update(cx, |s, _, cx| {
                take(s);
                s.current = Some("a".into());
                s.saved.rooms = vec![SavedRoom {
                    p: None,
                    address: "other".into(),
                    password: "pw".into(),
                    t: 0,
                }];
                s.go_place(Place::Room(0), cx);
                assert!(s.riffs.take.is_some());
                assert!(s.confirm.is_some(), "asks first");
            })
            .unwrap();
        let sent = std::iter::from_fn(|| h.commands.try_recv().ok());
        assert_eq!(sent.filter(|c| matches!(c, Command::Join(_))).count(), 0);
    }

    #[gpui::test]
    fn a_ticket_that_never_comes_gives_up_and_a_late_one_is_ignored(cx: &mut TestAppContext) {
        let h = shell("limit", false, cx);
        enter(&h, cx);
        h.window
            .update(cx, |s, _, cx| {
                take(s);
                let card = RiffVm {
                    blob: "riff-take-1".into(),
                    ext: "mp3".into(),
                    length: 1.0,
                    peaks: vec![0.5],
                    url: String::new(),
                };
                s.riffs.take.as_mut().unwrap().ready = Some((card, Arc::new(vec![0; 8])));
                s.riff_send(cx);
            })
            .unwrap();
        cx.executor().advance_clock(TICKET_WAIT + Duration::from_secs(1));
        cx.run_until_parked();
        h.window
            .update(cx, |s, _, cx| {
                let t = s.riffs.take.as_ref().unwrap();
                assert!(t.failed && !t.sending, "{:?}", s.notice);
                assert!(s.riff_ticket("riff-take-1", &Ok("http://127.0.0.1:1/late".into()), cx));
                assert!(!s.riffs.take.as_ref().unwrap().sending, "a late ticket uploads nothing");
            })
            .unwrap();
    }

    #[gpui::test]
    fn the_bar_shows_over_a_dm_the_call_and_the_jam_room(cx: &mut TestAppContext) {
        let h = shell("bar", false, cx);
        enter(&h, cx);
        h.room.send_modify(|r| r.phase = Phase::Joined);
        cx.run_until_parked();
        let show = |cx: &mut TestAppContext, what: &str, set: fn(&mut Shell)| {
            h.window
                .update(cx, |s, _, cx| {
                    set(s);
                    cx.notify();
                })
                .unwrap();
            cx.run_until_parked();
            let mut window = VisualTestContext::from_window(h.window.into(), cx);
            assert!(window.debug_bounds("riff-bar").is_some(), "no bar over {what}");
        };
        show(cx, "a DM", |s| {
            take(s);
            let with = MemberId(2);
            s.chat = Rc::new(ChatVm {
                dms: vec![DmVm {
                    with: with.clone(),
                    name: "bob".into(),
                    messages: Vec::new(),
                    unread: 0,
                    gone: false,
                }],
                ..ChatVm::default()
            });
            s.inbox.shown = true;
        });
        show(cx, "the call", |s| {
            s.inbox.shown = false;
            s.voice_ui.show_chat = false;
            s.people = Rc::new(PeopleVm {
                members: vec![me_in_voice()],
                ..PeopleVm::default()
            });
        });
        show(cx, "the jam room", |s| s.pane = Pane::Jam);
    }

    fn me_in_voice() -> PersonVm {
        PersonVm {
            id: MemberId(5),
            name: "ann".into(),
            is_me: true,
            admin: false,
            voice: Voice::In("lounge".into()),
            muted: false,
            deafened: false,
            status: None,
            emoji: None,
            presence: None,
            activity: None,
            ghost: false,
            pic: None,
            profile: None,
            guest: true,
            ears: pf_core::Ears::default(),
            devices: Vec::new(),
            who: None,
            lite: false,
        }
    }

    #[gpui::test]
    #[ignore = "needs the engine built"]
    fn add_a_room_stops_the_riff_and_keeps_the_take(cx: &mut TestAppContext) {
        let h = shell("adding", true, cx);
        enter(&h, cx);
        recording(&h, cx);
        h.window
            .update(cx, |s, _, cx| {
                s.adding = true;
                cx.notify();
            })
            .unwrap();
        stopped_and_kept(&h, cx);
    }
}

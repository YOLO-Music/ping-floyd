//! Recording a riff (today's riff.ts): the 🎤 by the message box takes up to 60 s of our own mix (what friends hear,
//! `call::Recording`), with a meter and timer; Stop makes an MP3 you play (the chat's riff card), send or discard.
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Context, InteractiveElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, div, rgb,
};
use pf_core::{Command, RiffVm};

use super::player::riff_card;
use super::{Shell, button, pal};
use crate::call::Recording;

const RATE: usize = 48_000;
/// rules.ts `RIFF`: seconds at most, and the waveform's bars.
const SECONDS: usize = 60;
const PEAKS: usize = 100;
const KBPS: u32 = 192;
/// Nothing at all from the device this long: give up.
const SILENT_DEVICE: Duration = Duration::from_secs(5);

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
    card: RiffVm,
    /// The MP3, once encoded.
    mp3: Option<Arc<Vec<u8>>>,
    sending: bool,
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

    pub(super) fn riff_drop(&mut self) {
        self.riffs.rec = None;
        self.riffs.take = None;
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
        if self.room.call.muted {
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

    /// Every 100 ms while recording: Mute follows, 60 s ends it, another room drops it. False when done.
    fn riff_record_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(rec) = &self.riffs.rec else { return false };
        rec.mix.mute(self.room.call.muted);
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

    fn riff_stop(&mut self, cx: &mut Context<Self>) {
        let Some(rec) = self.riffs.rec.take() else { return };
        let mut samples = rec.mix.finish();
        samples.truncate(SECONDS * RATE * 2);
        // under half a second
        if samples.len() < RATE {
            return self.riff_notice("Too short: record at least half a second.", cx);
        }
        let channels = channels(&samples);
        self.riffs.n += 1;
        let id = format!("riff-take-{}", self.riffs.n);
        let card = RiffVm {
            blob: id.clone(),
            ext: "mp3".into(),
            length: channels[0].len() as f64 / RATE as f64,
            peaks: peaks(&channels, PEAKS),
            url: String::new(),
        };
        self.player_keep(&id, channels.clone());
        self.riffs.take = Some(Take {
            id: id.clone(),
            channel: rec.channel,
            room: rec.room,
            card,
            mp3: None,
            sending: false,
        });
        cx.spawn(async move |this, cx| {
            let mp3 = cx
                .background_executor()
                .spawn(async move { pf_files::encode_mp3(&channels, RATE as u32, KBPS, &mut |_| {}) })
                .await;
            this.update(cx, |s, cx| {
                let Some(take) = s.riffs.take.as_mut().filter(|t| t.id == id) else {
                    return; // discarded meanwhile
                };
                match mp3 {
                    Ok(bytes) => take.mp3 = Some(Arc::new(bytes)),
                    Err(e) => {
                        s.riffs.take = None;
                        s.notice = Some(format!("Couldn't make the riff: {e}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn riff_discard(&mut self, cx: &mut Context<Self>) {
        self.stop_players(None, cx);
        self.riffs.take = None;
        self.focus = Some(super::Focus::Message);
        cx.notify();
    }

    fn riff_send(&mut self, cx: &mut Context<Self>) {
        let Some(take) = self.riffs.take.as_mut().filter(|t| !t.sending) else {
            return;
        };
        let Some(size) = take.mp3.as_ref().and_then(|b| u32::try_from(b.len()).ok()) else {
            return;
        };
        take.sending = true;
        let ask = Command::StoreRiff {
            id: take.id.clone(),
            channel: take.channel.clone(),
            size,
            length: take.card.length,
            peaks: take.card.peaks.clone(),
        };
        self.send_command(ask);
        cx.notify();
    }

    /// The room's answer for a riff: upload the MP3 to the ticket (the room then posts the message). False when `id`
    /// isn't the take's.
    pub(super) fn riff_ticket(&mut self, id: &str, answer: &Result<String, String>, cx: &mut Context<Self>) -> bool {
        let Some(take) = self.riffs.take.as_ref().filter(|t| t.id == id) else {
            return false;
        };
        let (Ok(url), Some(mp3)) = (answer, take.mp3.clone()) else {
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
                    pf_core::jam::net::post_reader(&url, body, len, |_| {}).map(drop)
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
                self.riffs.take = None;
                self.focus = Some(super::Focus::Message);
            }
            Err(why) => {
                take.sending = false;
                self.notice = Some(format!("Couldn't send the riff: {why}"));
            }
        }
        cx.notify();
    }

    /// The bar over the message box while recording or holding a take.
    pub(super) fn riff_bar(&mut self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        if self.riffs.take.as_ref().is_some_and(|t| t.room != self.current_url) {
            self.riffs.take = None;
        }
        let p = pal();
        let bar = div()
            .id("riff-bar")
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .bg(rgb(p.panel));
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
                .w(gpui::rems(6.))
                .h(gpui::rems(0.5))
                .rounded_full()
                .bg(rgb(p.row))
                .child(div().h_full().w(gpui::relative(level)).rounded_full().bg(rgb(p.accent)));
            let stop = button("riff-stop", "Stop").on_click(cx.listener(|s, _, _, cx| s.riff_stop(cx)));
            return Some(bar.child(status(text)).child(meter).child(stop));
        }
        let take = self.riffs.take.as_ref()?;
        let ready = take.mp3.is_some();
        let text = match (take.sending, ready) {
            (true, _) => "Sending…".into(),
            (false, true) => format!("Riff for #{}", take.channel),
            (false, false) => "Getting it ready…".into(),
        };
        let card = ready.then(|| take.card.clone());
        let mut bar = bar.child(status(text));
        if let Some(card) = card {
            bar = bar
                .child(riff_card(&card, &self.riff_now(), "take", &cx.weak_entity()))
                .child(
                    button("riff-discard", "Discard")
                        .bg(rgb(p.row))
                        .text_color(rgb(p.text))
                        .on_click(cx.listener(|s, _, _, cx| s.riff_discard(cx))),
                )
                .child(button("riff-send", "Send").on_click(cx.listener(|s, _, _, cx| s.riff_send(cx))));
        }
        Some(bar)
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
    fn a_mono_source_makes_one_channel() {
        assert_eq!(channels(&[0.5, 0.5, -0.5, -0.5]), [[0.5, -0.5]]);
        assert_eq!(channels(&[0.5, 0.0]), [[0.5], [0.0]]);
    }
}

//! The riff player in chat and the desktop soundboard (today's riff.ts player and soundboard.ts), both on the engine's
//! voices (`call::Cues`): a riff is `Kind::Riff` (one at a time), a board sound `Kind::Board` (3 at once, a fourth stops
//! the oldest). Audio downloads and decodes off the UI thread into `settings/player/`; the pure rules are at the top
//! and tested without ever playing a sound.
use crate::widgets::motion::Eased;
use crate::widgets::{Motion as _, tokens as t};
use gpui::prelude::FluentBuilder as _;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, hsla,
    pulsating_between, px, rems, rgb, rgba,
};
use pf_core::{Command, RiffVm};
use pf_engine::{Kind, Sound};
use pf_proto::{BoardReq, MemberId};

use super::{Shell, pal};
use crate::widgets::button::icon_btn;
use crate::widgets::tokens::u;
use crate::widgets::{
    TextInput,
    a11y::{focus_ring, reduced_motion},
};

const RATE: usize = 48_000;
/// Board sounds playing at once; a fourth stops the oldest (soundboard.ts `MAX_PLAYING`).
pub(super) const BOARD_MAX: usize = 3;
/// Each board sound is cut at 15 s.
const BOARD_CUT: usize = 15 * RATE;
/// A longer file isn't decoded (riffs are far shorter; a board sound is cut long before).
const MAX_SECS: u32 = 10 * 60;
/// Decoded sounds kept for the next press; an older one is decoded again from its file.
const KEEP: usize = 8;

/// Marks `key` as just used; the one used longest ago, when more than [`KEEP`] are held.
fn keep_last(order: &mut Vec<String>, key: &str) -> Option<String> {
    order.retain(|k| k != key);
    order.push(key.to_owned());
    (order.len() > KEEP).then(|| order.remove(0))
}
const MEDIA: &str = "https://www.myinstants.com/media/sounds/";

/// Makes room for one more of `live` (oldest first): the one to stop when `max` already play.
pub(super) fn make_room<S: Copy>(live: &mut Vec<S>, max: usize) -> Option<S> {
    (live.len() >= max).then(|| live.remove(0))
}

/// How far a sound of `total` frames is, 0 to 1.
pub(super) fn fraction(at: usize, total: usize) -> f32 {
    if total == 0 {
        0.
    } else {
        (at as f32 / total as f32).min(1.)
    }
}

/// The frame a click at `frac` of the bar seeks to.
pub(super) fn seek_frame(frac: f32, total: usize) -> usize {
    (frac.clamp(0., 1.) * total as f32) as usize
}

/// A board sound's address as the servers build it: only myinstants' media, an MP3, never a query or a `..`.
pub(super) fn board_url_ok(url: &str) -> bool {
    url.strip_prefix(MEDIA).is_some_and(|rest| {
        std::path::Path::new(rest)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp3"))
            && rest.len() <= 200
            && !rest.contains(['?', '#', '\\'])
            && !rest.contains("..")
            && !rest.contains("//")
    })
}

/// What a new player stops, `but` one kind: [riffs, audio files and videos, the board preview].
fn stops(but: Option<Kind>) -> [bool; 3] {
    [Kind::Riff, Kind::File, Kind::Board].map(|k| but != Some(k))
}

/// Friends' sounds only while "Soundboard sounds from friends" is on; your own always play.
pub(super) fn board_sound_plays(me: Option<&MemberId>, from: &MemberId, friends_on: bool) -> bool {
    me == Some(from) || friends_on
}

/// `played / whole`. The whole is rounded as the room's "Riff (m:ss)" text is, and reached at the end.
pub(super) fn times(at: f64, length: f64) -> String {
    let whole = length.round();
    format!("{} / {}", clock(if at >= length { whole } else { at }), clock(whole))
}

/// `m:ss`.
fn clock(secs: f64) -> String {
    let s = secs.max(0.) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A file name for a download: letters, digits, `-` and `_` of the last path piece.
fn file_name(s: &str) -> String {
    let last = s.rsplit('/').next().unwrap_or(s);
    let stem = last.rsplit_once('.').map_or(last, |(a, _)| a);
    stem.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}

type Pcm = Arc<Vec<Vec<f32>>>;

enum Load {
    Busy,
    Ready(Pcm),
    Failed,
}

/// Why a download was asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Riff,
    Board,
    Preview,
}

/// The board dialog's two tabs.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Tab {
    #[default]
    Board,
    Add,
}

#[derive(Default)]
pub(super) struct Player {
    loads: HashMap<String, Load>,
    wants: Vec<(String, Want)>,
    /// The downloaded sounds held decoded, the one used longest ago first.
    used: Vec<String>,
    riff: Option<(String, Sound)>,
    /// Where a riff that isn't playing was moved to (its blob, 0 to 1): Play starts there.
    cued: Option<(String, f32)>,
    /// Board sounds playing, oldest first, with their address.
    board: Vec<(Sound, String)>,
    preview: Option<(String, Sound)>,
    ended: Option<Receiver<Sound>>,
    ticking: bool,
    pub(super) tab: Tab,
    pub(super) edit: bool,
    pub(super) query: Option<Entity<TextInput>>,
}

/// What the rows need of the riff player each frame.
#[derive(Clone, Default)]
pub(super) struct RiffNow {
    blob: Option<String>,
    at: usize,
    paused: bool,
    busy: Vec<String>,
    failed: Vec<String>,
    cued: Option<(String, f32)>,
}

impl Shell {
    /// The riff player's state for this frame.
    pub(super) fn riff_now(&self) -> RiffNow {
        let p = &self.player;
        let mut now = RiffNow {
            cued: p.cued.clone(),
            ..RiffNow::default()
        };
        for (k, l) in &p.loads {
            match l {
                Load::Busy => now.busy.push(k.clone()),
                Load::Failed => now.failed.push(k.clone()),
                Load::Ready(_) => {}
            }
        }
        if let (Some((blob, sound)), Some(out)) = (&p.riff, &self.voice_ui.cue_out)
            && let Some(played) = out.state(*sound)
        {
            now.blob = Some(blob.clone());
            (now.at, now.paused) = (played.at, played.paused);
        }
        now
    }

    /// A riff is sounding now (not paused).
    #[cfg(test)]
    pub(super) fn player_riff_sounding(&self) -> bool {
        let out = self.voice_ui.cue_out.as_ref();
        self.player
            .riff
            .as_ref()
            .zip(out)
            .and_then(|((_, s), o)| o.state(*s))
            .is_some_and(|p| !p.paused)
    }

    #[cfg(test)]
    pub(super) fn player_keeps_takes(&self) -> bool {
        self.player.loads.keys().any(|k| k.starts_with("riff-take-"))
    }

    /// Frees the recorded take's samples.
    pub(super) fn player_forget(&mut self) {
        self.player.loads.retain(|k, _| !k.starts_with("riff-take-"));
    }

    /// Keeps a recorded take's samples under `key`, so its card plays without a download (one take at a time).
    pub(super) fn player_keep(&mut self, key: &str, channels: Vec<Vec<f32>>) {
        self.player_forget();
        self.player
            .loads
            .insert(key.to_owned(), Load::Ready(Arc::new(channels)));
    }

    fn player_dir(&self) -> std::path::PathBuf {
        self.settings.join("player")
    }

    /// Downloads and decodes `url` once (a failure is tried again on the next press), then `player_loaded`.
    fn player_load(&mut self, key: String, url: String, name: String, ext: String, want: Want, cx: &mut Context<Self>) {
        self.player.wants.push((key.clone(), want));
        if matches!(self.player.loads.get(&key), Some(Load::Busy)) {
            return;
        }
        if matches!(self.player.loads.get(&key), Some(Load::Ready(_))) {
            keep_last(&mut self.player.used, &key);
            return self.player_loaded(&key, cx);
        }
        self.player.loads.insert(key.clone(), Load::Busy);
        let dir = self.player_dir();
        let cut = if want == Want::Riff { usize::MAX } else { BOARD_CUT };
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { fetch_decode(&url, &dir, &name, &ext, cut) })
                .await;
            this.update(cx, |s, cx| {
                let l = match got {
                    Ok(pcm) => Load::Ready(Arc::new(pcm)),
                    Err(e) => {
                        tracing::warn!("player: {e}");
                        Load::Failed
                    }
                };
                if matches!(l, Load::Ready(_))
                    && let Some(old) = keep_last(&mut s.player.used, &key)
                {
                    s.player.loads.remove(&old);
                }
                s.player.loads.insert(key.clone(), l);
                s.player_loaded(&key, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// A download ended: start what waited for it.
    fn player_loaded(&mut self, key: &str, cx: &mut Context<Self>) {
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.player.wants)
            .into_iter()
            .partition(|(k, _)| k == key);
        self.player.wants = rest;
        let Some(Load::Ready(pcm)) = self.player.loads.get(key) else {
            if mine.is_empty() {
                return;
            }
            return cx.notify();
        };
        let pcm = pcm.clone();
        for (_, want) in mine {
            self.player_start(key, &pcm, want, cx);
        }
        cx.notify();
    }

    fn player_start(&mut self, key: &str, pcm: &Pcm, want: Want, cx: &mut Context<Self>) {
        let Some(out) = self.voice_ui.cue_out.clone() else {
            return;
        };
        self.player.ended.get_or_insert_with(|| out.ended());
        match want {
            Want::Riff => {
                self.stop_players(None, cx);
                self.player.riff = out.play(Kind::Riff, pcm).map(|s| (key.to_owned(), s));
                if let Some((_, frac)) = self.player.cued.take_if(|(k, _)| k == key)
                    && let Some((_, sound)) = &self.player.riff
                {
                    out.seek(*sound, seek_frame(frac, pcm.first().map_or(0, Vec::len)));
                }
            }
            // a sound that came in while we left voice or deafened is skipped (pf-core checked when it arrived)
            Want::Board if !super::in_voice(self.voice_people()) || self.room.call.deafened => {}
            Want::Board => {
                self.player.board.retain(|(s, _)| out.state(*s).is_some());
                let mut live: Vec<Sound> = self.player.board.iter().map(|(s, _)| *s).collect();
                if let Some(oldest) = make_room(&mut live, BOARD_MAX) {
                    out.stop(oldest);
                    self.player.board.retain(|(s, _)| *s != oldest);
                }
                if let Some(s) = out.play(Kind::Board, pcm) {
                    self.player.board.push((s, key.to_owned()));
                }
            }
            Want::Preview => {
                self.stop_players(None, cx);
                self.player.preview = out.play(Kind::Board, pcm).map(|s| (key.to_owned(), s));
            }
        }
        self.riff_tick_on(cx);
    }

    /// One player at a time across riffs, audio files, videos and board previews (riff.ts `riffNow`): a new one stops
    /// the rest, `but` one kind playing on (a preview is `Kind::Board`). A video is paused, so its picture stops with its
    /// sound. The handles clear on their ends.
    pub(super) fn stop_players(&mut self, but: Option<Kind>, cx: &mut Context<Self>) {
        let [riff, file, preview] = stops(but);
        if file
            && !self.pause_clip(cx)
            && let Some(out) = &self.voice_ui.cue_out
        {
            out.stop_kind(Kind::File);
        }
        let Some(out) = &self.voice_ui.cue_out else {
            return;
        };
        if riff {
            out.stop_kind(Kind::Riff);
        }
        if preview && let Some((_, s)) = self.player.preview.take() {
            out.stop(s);
        }
    }

    /// The riff's button: play it, or pause and play on (one riff at a time).
    pub(super) fn riff_press(&mut self, r: &RiffVm, cx: &mut Context<Self>) {
        let Some(out) = self.voice_ui.cue_out.clone() else {
            return;
        };
        if let Some((blob, sound)) = &self.player.riff
            && *blob == r.blob
            && let Some(p) = out.state(*sound)
        {
            let sound = *sound;
            if p.paused {
                self.stop_players(Some(Kind::Riff), cx);
            }
            out.pause(sound, !p.paused);
            return cx.notify();
        }
        out.stop_kind(Kind::Riff);
        self.player.riff = None;
        self.player.loads.retain(|_, l| !matches!(l, Load::Failed));
        self.player.wants.retain(|(_, w)| *w != Want::Riff);
        self.player_load(
            r.blob.clone(),
            r.url.clone(),
            file_name(&r.blob),
            r.ext.clone(),
            Want::Riff,
            cx,
        );
    }

    /// A click or key on the bar at `frac`: seeks this riff; one that isn't playing only moves its place (riff.ts
    /// `seek`).
    pub(super) fn riff_seek(&mut self, r: &RiffVm, frac: f32, cx: &mut Context<Self>) {
        if let (Some((blob, sound)), Some(out)) = (&self.player.riff, &self.voice_ui.cue_out)
            && *blob == r.blob
            && out.state(*sound).is_some()
        {
            out.seek(*sound, seek_frame(frac, (r.length * RATE as f64) as usize));
            cx.notify();
        } else {
            self.player.cued = Some((r.blob.clone(), frac.clamp(0., 1.)));
            cx.notify();
        }
    }

    /// Every 80 ms while anything plays: ends (the engine's `ended()`) clear the handles, the bar repaints.
    fn riff_tick_on(&mut self, cx: &mut Context<Self>) {
        if self.player.ticking {
            return;
        }
        self.player.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(80)).await;
                if !this.update(cx, Shell::riff_tick).unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn riff_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let p = &mut self.player;
        for s in p.ended.iter().flat_map(Receiver::try_iter) {
            p.board.retain(|(b, _)| *b != s);
            if p.riff.as_ref().is_some_and(|(_, r)| *r == s) {
                p.riff = None;
            }
            if p.preview.as_ref().is_some_and(|(_, r)| *r == s) {
                p.preview = None;
            }
        }
        let on = p.riff.is_some() || !p.board.is_empty() || p.preview.is_some();
        p.ticking = on;
        cx.notify();
        on
    }

    /// A board sound to play for us now (pf-core already checked voice, Deafen and Mute for me).
    pub(super) fn board_play(&mut self, url: String, cx: &mut Context<Self>) {
        if !board_url_ok(&url) {
            tracing::warn!("soundboard: refused an address");
            return;
        }
        let name = file_name(&url);
        self.player_load(url.clone(), url, name, "mp3".into(), Want::Board, cx);
    }

    fn board_preview(&mut self, url: String, cx: &mut Context<Self>) {
        if let (Some((u, s)), Some(out)) = (self.player.preview.take(), &self.voice_ui.cue_out) {
            out.stop(s);
            if u == url {
                return cx.notify();
            }
        }
        if board_url_ok(&url) {
            let name = file_name(&url);
            self.player_load(url.clone(), url, name, "mp3".into(), Want::Preview, cx);
        }
    }

    /// The dock's Soundboard: the dialog, on Add sounds while the board is empty.
    pub(super) fn open_board(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.player.tab = if self.room.board.is_empty() {
            Tab::Add
        } else {
            Tab::Board
        };
        self.player.edit = false;
        if self.player.query.is_none() {
            let this = cx.weak_entity();
            self.player.query = Some(cx.new(|cx| {
                TextInput::new("Search sounds", "Search MyInstants", cx)
                    .search()
                    .on_submit(move |q, _, cx| {
                        let q = q.to_owned();
                        this.update(cx, |s, _| s.send_command(Command::Sounds { q })).ok();
                    })
            }));
        }
        if self.room.sounds.is_none() {
            self.send_command(Command::Sounds { q: String::new() });
        }
        self.open_modal("Soundboard", board_body, window, cx);
    }

    fn stop_board(&mut self, cx: &mut Context<Self>) {
        if let Some(out) = &self.voice_ui.cue_out {
            out.stop_kind(Kind::Board);
        }
        self.player.board.clear();
        self.player.preview = None;
        cx.notify();
    }
}

/// Reads `url` into the player's folder once (blob ids and `MyInstants` files never change), then decodes it at 48 kHz.
fn fetch_decode(url: &str, dir: &std::path::Path, name: &str, ext: &str, cut: usize) -> Result<Vec<Vec<f32>>, String> {
    let ext: String = ext.chars().filter(char::is_ascii_alphanumeric).collect();
    if name.is_empty() || ext.is_empty() {
        return Err("a file with no name".into());
    }
    let to = dir.join(format!("{name}.{ext}"));
    if !to.exists() {
        pf_core::jam::net::fetch(url, &dir.join(format!("{name}.{ext}.part")), &to)?;
    }
    let mut pcm = pf_files::decode_48k_file(&to, MAX_SECS).map_err(|e| {
        let _ = std::fs::remove_file(&to); // a bad copy isn't kept
        e.to_string()
    })?;
    for c in &mut pcm {
        c.truncate(cut);
        c.shrink_to_fit(); // a cut board sound gives the rest back
    }
    Ok(pcm)
}

// ---------- the views

#[allow(clippy::too_many_lines)] // one card, top to bottom
/// A riff's card in chat: play or pause, its peaks as the bar (click one to seek there) and the time.
pub(super) fn riff_card(r: &RiffVm, now: &RiffNow, key: &str, this: &WeakEntity<Shell>) -> AnyElement {
    let mine = now.blob.as_deref() == Some(r.blob.as_str());
    let playing = mine && !now.paused;
    let total = (r.length * RATE as f64) as usize;
    let cued = (now.cued.as_ref())
        .filter(|(blob, _)| !mine && *blob == r.blob)
        .map_or(0., |(_, f)| *f);
    let frac = if mine { fraction(now.at, total) } else { cued };
    let busy = now.busy.contains(&r.blob);
    let failed = now.failed.contains(&r.blob);
    let (label, glyph) = if playing {
        ("Pause riff", "pause")
    } else {
        ("Play riff", "play")
    };
    let (t, rr) = (this.clone(), r.clone());
    let (keys, rk) = (this.clone(), r.clone());
    let button = round_play(format!("riff-play-{key}"), label.into(), glyph)
        .on_click(move |_, _, cx| {
            let rr = rr.clone();
            t.update(cx, |s, cx| s.riff_press(&rr, cx)).ok();
        })
        // ← → 5 s, Home and End (riff.ts' player)
        .aria_keyshortcuts("ArrowLeft ArrowRight Home End")
        .on_key_down(move |e: &gpui::KeyDownEvent, _, cx| {
            let step = 5. / rk.length.max(0.1) as f32;
            let to = match e.keystroke.key.as_str() {
                "left" => frac - step,
                "right" => frac + step,
                "home" => 0.,
                "end" => 1.,
                _ => return,
            };
            let rk = rk.clone();
            keys.update(cx, |s, cx| s.riff_seek(&rk, to, cx)).ok();
            cx.stop_propagation();
        });
    let (t, rr) = (this.clone(), r.clone());
    let bars = wave(key, "Riff position", &r.peaks, frac, move |at, cx| {
        t.update(cx, |s, cx| s.riff_seek(&rr, at, cx)).ok();
    });
    let at = if mine {
        now.at as f64 / RATE as f64
    } else {
        f64::from(cued) * r.length
    };
    let time = time_text(failed, busy, at, r.length);
    let p = pal();
    div()
        .mt(t::S_1)
        .flex()
        .self_start()
        .max_w_full()
        .items_center()
        .gap(t::S_2)
        .py(u(6.))
        .pl(u(6.))
        .pr(t::S_3)
        .rounded(t::R_LG)
        .shadow(t::elev_1())
        .bg(rgb(p.panel))
        .child(button)
        .child(bars)
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(t::FS_SM)
                .text_color(rgb(p.muted))
                .font_features(crate::views::rich::tabular())
                .child(time),
        )
        .into_any_element()
}

/// Today's `.riff-play`: a round accent button.
pub(super) fn round_play(id: String, label: SharedString, glyph: &'static str) -> Eased {
    let on = pal();
    crate::widgets::button::face_btn(SharedString::from(id), label, false)
        .rounded_full()
        .bg(rgb(on.accent))
        .child(crate::widgets::icon(glyph, 16., rgb(on.on_accent)))
        .hover_ease(move |s| s.bg(rgb(crate::palette::brightness(on.accent, 1.1))))
}

/// Today's `.riff-wave` (riff.ts `paint`): a bar a peak, as tall as it is of the loudest (1 to 32 px), played ones in
/// the accent; a click on one goes there. No peaks yet: a flat line.
pub(super) fn wave(
    key: &str,
    label: &'static str,
    peaks: &[f64],
    frac: f32,
    seek: impl Fn(f32, &mut gpui::App) + Clone + 'static,
) -> gpui::Stateful<gpui::Div> {
    let mut bars = div()
        .id(SharedString::from(format!("riff-bar-{key}")))
        .role(Role::Slider)
        .aria_label(label)
        .flex()
        .items_center()
        .h(u(32.))
        .w(u(200.))
        .flex_shrink_1()
        .min_w(u(40.))
        // a narrow column squeezes the bars rather than pushing the time out
        .overflow_hidden();
    // the unplayed part: --muted at 55% (45% of a darker grey on light)
    let unplayed = if pal().light() { 0x5c5e_6673 } else { 0x949b_a48c };
    let peaks = if peaks.is_empty() { &[0.][..] } else { peaks };
    let n = peaks.len();
    for (i, h) in heights(peaks).enumerate() {
        let at = (i as f32 + 0.5) / n as f32;
        let seek = seek.clone();
        bars = bars.child(
            div()
                .id(SharedString::from(format!("riff-{key}-{i}")))
                .cursor_pointer()
                .flex_1()
                .min_w(gpui::px(0.))
                .h_full()
                .flex()
                .items_center()
                .pr(gpui::px(1.))
                .on_click(move |_, _, cx| seek(at, cx))
                .child(div().w_full().min_w(gpui::px(1.)).h(u(h)).bg(if at <= frac {
                    rgb(pal().accent)
                } else {
                    rgba(unplayed)
                })),
        );
    }
    bars
}

/// Each peak's bar, CSS px: of the loudest (a quiet riff still shows its shape; silence stays flat).
fn heights(peaks: &[f64]) -> impl Iterator<Item = f32> + '_ {
    let top = peaks.iter().fold(0.1f64, |a, &p| a.max(p));
    peaks.iter().map(move |p| ((p / top) as f32 * 32.).max(1.))
}

/// Beside the bars: why there's nothing to play, or `0:12 / 0:42`.
fn time_text(failed: bool, busy: bool, at: f64, length: f64) -> String {
    if failed {
        "Couldn't load it. Press play to try again.".to_owned()
    } else if busy {
        "Loading…".to_owned()
    } else {
        times(at, length)
    }
}

fn segment(id: &'static str, label: &'static str, on: bool) -> Eased {
    crate::widgets::segmented::face(id, label, on)
        .role(Role::Tab)
        .aria_toggled(on.into())
        .flex_1()
}

/// A tile's colour by its name, as the old board's.
fn hue(name: &str) -> gpui::Hsla {
    let h = name
        .bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    hsla((h % 360) as f32 / 360., 0.45, 0.35, 1.)
}

fn board_body(s: &mut Shell, _: &mut Window, cx: &mut Context<Shell>) -> AnyElement {
    let this = cx.weak_entity();
    let in_voice = super::in_voice(&s.people);
    let tab = s.player.tab;
    let playing = !s.player.board.is_empty() || s.player.preview.is_some();
    let t = this.clone();
    let tabs = crate::widgets::segmented::seg_track()
        .flex_1()
        .child(segment("board-tab", "Board", tab == Tab::Board).on_click({
            let t = t.clone();
            move |_, _, cx| {
                t.update(cx, |s, cx| {
                    s.player.tab = Tab::Board;
                    cx.notify();
                })
                .ok();
            }
        }))
        .child(segment("add-tab", "Add sounds", tab == Tab::Add).on_click({
            let t = t.clone();
            move |_, _, cx| {
                t.update(cx, |s, cx| {
                    s.player.tab = Tab::Add;
                    cx.notify();
                })
                .ok();
            }
        }));
    let mut head = div().flex().items_center().gap_2().child(tabs);
    if tab == Tab::Board {
        let on = s.player.edit;
        let t = t.clone();
        head = head.child(
            icon_btn("board-edit", "pencil", "Edit", Some(on)).on_click(move |_, _, cx| {
                t.update(cx, |s, cx| {
                    s.player.edit = !s.player.edit;
                    cx.notify();
                })
                .ok();
            }),
        );
    }
    if playing {
        let t = t.clone();
        head = head.child(
            icon_btn("board-stop", "square", "Stop", None).on_click(move |_, _, cx| {
                t.update(cx, Shell::stop_board).ok();
            }),
        );
    }
    let mut col = div().flex().flex_col().gap_2().child(head);
    if !in_voice {
        col = col.child(
            div()
                .text_size(rems(13. / 16.))
                .text_color(rgb(pal().muted))
                .child("Join a voice channel to play sounds for everyone there."),
        );
    }
    col.child(if tab == Tab::Board {
        tiles(s, &this, in_voice)
    } else {
        add_sounds(s, &this)
    })
    .into_any_element()
}

fn tiles(s: &Shell, this: &WeakEntity<Shell>, in_voice: bool) -> AnyElement {
    if s.room.board.is_empty() {
        return div()
            .text_color(rgb(pal().muted))
            .child("The board is empty. Add sounds from MyInstants.")
            .into_any_element();
    }
    let mut grid = div().flex().flex_wrap().gap_2();
    for (i, snd) in s.room.board.iter().enumerate() {
        let lit = s.player.board.iter().any(|(_, u)| *u == snd.url);
        let (t, url) = (this.clone(), snd.url.clone());
        // today's tile: its colour washed over the surface, stronger under the pointer and while it plays
        let (surface, c) = (gpui::Hsla::from(rgb(pal().panel)), hue(&snd.name));
        let wash = move |k| crate::widgets::motion::mix(surface, c, k);
        let mut tile = focus_ring(
            div()
                .id(("sound", i))
                .role(Role::Button)
                .aria_label(SharedString::from(format!("Play {}", snd.name)))
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .flex_1()
                .h(t::u(64.))
                .px(t::u(10.))
                .py(t::u(6.))
                .rounded(t::R_MD)
                .border_1()
                .border_color(wash(0.45))
                .bg(wash(if lit { 0.55 } else { 0.22 }))
                .text_size(t::FS_UI)
                .line_height(gpui::relative(t::LH_TIGHT))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                // dimmed where it can't play; not in Edit, which would dim Remove with it
                .opacity(if in_voice || s.player.edit { 1. } else { 0.5 })
                .flex()
                .items_center()
                .justify_center()
                .gap_1(),
        )
        .when(lit, |d| d.border_2().border_color(c))
        .hover_ease(move |s| s.bg(wash(if lit { 0.55 } else { 0.34 })))
        .on_click(move |_, _, cx| {
            if in_voice {
                let url = url.clone();
                t.update(cx, |s, _| s.send_command(Command::PlaySound { url })).ok();
            }
        })
        .child(
            div()
                .min_w(px(0.))
                .overflow_hidden()
                .text_center()
                .line_clamp(2)
                .child(snd.name.clone()),
        );
        if s.player.edit {
            let (t, name, url) = (this.clone(), snd.name.clone(), snd.url.clone());
            tile = tile.child(
                icon_btn(("sound-x", i), "trash-2", "Remove", None)
                    .size(rems(24. / 16.))
                    .bg(rgb(pal().panel)) // the tile is the sound's own colour
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let (name, url) = (name.clone(), url.clone());
                        t.update(cx, |s, cx| {
                            // the whole room's board, and an uploaded sound can't be fetched again
                            let text = format!("Remove {name} from the room's soundboard?");
                            let then = move |s: &mut Shell, _: &mut Context<Shell>| {
                                s.send_command(Command::Board(BoardReq::Remove { name, url: Some(url) }));
                            };
                            s.ask(text, "Remove", then, cx);
                        })
                        .ok();
                    }),
            );
        }
        // today's `sb-pulse`: the ring around a playing tile breathes (still with reduced motion, as there)
        let ring = (lit && !reduced_motion()).then(|| {
            let breathe = Animation::new(Duration::from_secs(1))
                .repeat()
                .with_easing(pulsating_between(0., 1.));
            let halo = div()
                .absolute()
                .inset(t::u(-6.))
                .rounded(t::R_LG)
                .border_4()
                .border_color(c.opacity(0.4));
            halo.with_animation(("sound-pulse", i), breathe, Styled::opacity)
        });
        let tile = if lit { tile } else { tile.lift(-1.) };
        grid = grid.child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_w(t::u(116.))
                .max_w(t::u(170.))
                .child(tile)
                .children(ring),
        );
    }
    grid.into_any_element()
}

fn add_sounds(s: &Shell, this: &WeakEntity<Shell>) -> AnyElement {
    let mut col = div().flex().flex_col().gap_2();
    if let Some(q) = &s.player.query {
        col = col.child(q.clone());
    }
    let Some(v) = &s.room.sounds else {
        return col.into_any_element();
    };
    if v.loading {
        col = col.child(div().text_color(rgb(pal().muted)).child("Searching…"));
    }
    if let Some(e) = &v.error {
        col = col.child(div().text_color(rgb(pal().error)).child(e.clone()));
    }
    for (i, snd) in v.results.iter().enumerate() {
        let previewing = s.player.preview.as_ref().is_some_and(|(u, _)| *u == snd.url);
        let added = s.room.board.iter().any(|b| b.url == snd.url);
        let (t, url) = (this.clone(), snd.url.clone());
        let preview = icon_btn(
            ("preview", i),
            if previewing { "square" } else { "play" },
            if previewing { "Stop preview" } else { "Preview" },
            None,
        )
        .on_click(move |_, _, cx| {
            let url = url.clone();
            t.update(cx, |s, cx| s.board_preview(url, cx)).ok();
        });
        let (t, name, url) = (this.clone(), snd.name.clone(), snd.url.clone());
        let add = icon_btn(
            ("add", i),
            "plus",
            if added { "On the board" } else { "Add to the board" },
            None,
        )
        .opacity(if added { 0.4 } else { 1. })
        .on_click(move |_, _, cx| {
            if !added {
                let (name, url) = (name.clone(), url.clone());
                t.update(cx, |s, _| s.send_command(Command::Board(BoardReq::Add { name, url })))
                    .ok();
            }
        });
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(preview)
                .child(div().flex_1().min_w(px(0.)).overflow_hidden().child(snd.name.clone()))
                .child(add),
        );
    }
    col.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fourth_board_sound_stops_the_oldest() {
        let mut live = vec![1, 2, 3];
        assert_eq!(make_room(&mut live, BOARD_MAX), Some(1));
        assert_eq!(live, [2, 3]);
        assert_eq!(make_room(&mut live, BOARD_MAX), None);
    }

    #[test]
    fn the_bar_follows_the_frames_and_a_click_seeks_there() {
        assert_eq!(fraction(24_000, 48_000), 0.5);
        assert_eq!(fraction(10, 0), 0.);
        assert_eq!(fraction(60_000, 48_000), 1.);
        assert_eq!(seek_frame(0.25, 48_000), 12_000);
        assert_eq!(seek_frame(2., 48_000), 48_000);
    }

    #[test]
    fn only_myinstants_mp3s_play() {
        assert!(board_url_ok("https://www.myinstants.com/media/sounds/a-b_c.mp3"));
        for bad in [
            "http://www.myinstants.com/media/sounds/a.mp3",
            "https://evil.example/media/sounds/a.mp3",
            "https://www.myinstants.com/media/sounds/../a.mp3",
            "https://www.myinstants.com/media/sounds/a.mp3?x=1",
            "https://www.myinstants.com/media/sounds/a.wav",
        ] {
            assert!(!board_url_ok(bad), "{bad}");
        }
    }

    #[test]
    fn a_new_player_stops_every_other_kind() {
        // [riffs, audio files and videos, board preview]
        assert_eq!(stops(None), [true, true, true]);
        assert_eq!(stops(Some(Kind::Riff)), [false, true, true]);
        assert_eq!(stops(Some(Kind::File)), [true, false, true]);
        assert_eq!(stops(Some(Kind::Board)), [true, true, false]);
    }

    #[test]
    fn friends_board_sounds_follow_the_switch_and_yours_always_play() {
        let (me, friend) = (MemberId(1), MemberId(2));
        assert!(board_sound_plays(Some(&me), &me, false));
        assert!(!board_sound_plays(Some(&me), &friend, false));
        assert!(board_sound_plays(Some(&me), &friend, true));
    }

    #[test]
    fn names_and_times() {
        assert_eq!(file_name("https://www.myinstants.com/media/sounds/a b-1.mp3"), "ab-1");
        assert_eq!(clock(65.4), "1:05");
        assert_eq!(times(0., 7.6), "0:00 / 0:08");
        assert_eq!(times(7.6, 7.6), "0:08 / 0:08");
    }

    #[test]
    fn the_board_cap_is_three_and_voice_kinds_are_the_players() {
        assert_eq!(BOARD_MAX, 3);
        assert_eq!(BOARD_CUT, 15 * 48_000, "each cut at 15 s");
        assert_ne!(Kind::Board, Kind::Riff);
    }

    #[test]
    fn only_the_last_few_decoded_sounds_are_kept() {
        let mut order = Vec::new();
        for i in 0..KEEP {
            assert_eq!(keep_last(&mut order, &i.to_string()), None);
        }
        assert_eq!(keep_last(&mut order, "0"), None, "used again: kept");
        assert_eq!(
            keep_last(&mut order, "new"),
            Some("1".into()),
            "the one used longest ago goes"
        );
    }

    #[test]
    fn a_sound_past_the_length_limit_is_not_decoded() {
        let dir = std::env::temp_dir().join(format!("pf-long-sound-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let long = vec![0.0f32; 8_000 * (MAX_SECS as usize + 1)];
        let wav = pf_files::wav_bytes(&[long], pf_files::Depth::Int16, 8_000, &mut || 0.0).unwrap();
        std::fs::write(dir.join("long.wav"), wav).unwrap();
        assert!(fetch_decode("", &dir, "long", "wav", usize::MAX).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

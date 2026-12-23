//! A video file's card plays it (#1304): the OS decodes it (`platform::clip`) on a thread of its own, a picture at a
//! time from the file on disk, at the wall clock; the card shows the newest as a GPUI image with Play/Pause, a seek
//! slider and a mute toggle. Its sound goes whole to the voices as a `File` sound (Deafen holds it, one file plays at
//! a time) and is pulled back in step when it drifts. The card pauses once it has been off screen a moment.
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, ImageFrame, InteractiveElement, IntoElement, ParentElement, RenderImage,
    Role, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, WeakEntity, Window, canvas, div, img,
    prelude::FluentBuilder as _, rgb,
};
use pf_engine::{Kind, Sound};

use super::{PLAY_SECS, length};
use crate::platform::clip::{ClipDecoder, Frame, clip_sound, open_clip};
use crate::views::{Shell, pal};
use crate::widgets::button::icon_btn;
use crate::widgets::tokens::{self as t, u};
use crate::widgets::{Slider, slider};

/// Pictures are decoded to fit this on their long side (the card is at most 440 px wide, at 2× on Retina... less).
const SIDE: u32 = 640;
/// How often the card takes the newest picture (30 a second).
const TICK: Duration = Duration::from_millis(33);
/// Off screen this long, the clip pauses.
const UNSEEN_MS: u64 = 700;
/// The sound is pulled back in step past this.
const DRIFT_MS: u64 = 150;
/// The decoding thread says where it is at least this often.
const STEP: Duration = Duration::from_millis(100);
/// The card's picture at most this wide.
/// The width inside a file's card, CSS px: 432 less its padding.
const WIDE: f32 = 410.;

enum Ctl {
    Play(bool),
    Seek(u64),
}

/// What the decoding thread tells the card.
#[derive(Default)]
struct Out {
    frame: Option<Frame>,
    at_ms: u64,
    length_ms: u64,
    ended: bool,
    error: Option<String>,
}

/// Where the clock is: `base` plus the time playing since `since`.
fn clock(base: u64, since: Option<Instant>) -> u64 {
    base + since.map_or(0, |s| s.elapsed().as_millis() as u64)
}

/// Whether a video file plays in its card here: the formats the OS decoder reads (`AVFoundation` on the Mac, Media
/// Foundation on Windows).
pub(super) fn plays_here(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    cfg!(any(target_os = "macos", windows)) && matches!(ext.as_deref(), Some("mp4" | "m4v" | "mov"))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Milliseconds on one clock for the whole run (when the card was last drawn on screen).
fn clock_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    #[cfg(test)]
    if let Some(now) = TEST_CLOCK.get() {
        return now;
    }
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

#[cfg(test)]
thread_local!(static TEST_CLOCK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) });

/// The playing clip's look, drawn by its card.
#[derive(Clone)]
pub(super) struct ClipCard {
    pub(super) id: String,
    image: Option<Arc<RenderImage>>,
    pub(super) at_ms: u64,
    pub(super) length_ms: u64,
    pub(super) paused: bool,
    muted: bool,
    /// When the card was last drawn on screen, and when the window was last drawn at all ([`clock_ms`]). A window
    /// that draws nothing (covered, slow) says nothing about where the card is.
    seen: Arc<AtomicU64>,
    drawn: Arc<AtomicU64>,
}

impl ClipCard {
    /// The window is being drawn (before its cards are).
    fn frame(&self) {
        self.drawn.store(clock_ms(), Ordering::Relaxed);
    }

    /// The window has been drawing without the card for a moment.
    fn away(&self) -> bool {
        let drawn = self.drawn.load(Ordering::Relaxed);
        drawn.saturating_sub(self.seen.load(Ordering::Relaxed)) > UNSEEN_MS
    }
}

/// The playing clip: its decoding thread (it ends when `ctl` drops), its sound, the copy of a fetched file.
pub(super) struct Clip {
    /// Which start this is: its tick loop ends when another takes over.
    start: u64,
    id: String,
    ctl: mpsc::Sender<Ctl>,
    out: Arc<Mutex<Out>>,
    sound: Option<Sound>,
    /// Kept for unmute and starting over. shortcut: a 20-minute clip holds ~460 MB here besides the voices' copy;
    /// stream the sound to the voices if long clips get common.
    samples: Option<Arc<[Vec<f32>; 2]>>,
    temp: Option<PathBuf>,
}

impl Drop for Clip {
    fn drop(&mut self) {
        if let Some(t) = &self.temp {
            let _ = std::fs::remove_file(t);
        }
    }
}

/// The decoding thread: shows each picture at its time on the wall clock (a late one is skipped for the next),
/// paused or playing as told; a seek opens the file again there (`open(ms)`). The place it reports is the clock's, so
/// the sound and the seek bar move on between sparse pictures. It ends once the pictures and the stated length are
/// both through: a file may hold pictures past that length (Windows' encoder), or stop short of it.
fn run(open: impl Fn(u64) -> Result<Box<dyn ClipDecoder>, String>, ctl: &mpsc::Receiver<Ctl>, out: &Mutex<Out>) {
    let mut dec = match open(0) {
        Ok(d) => d,
        Err(e) => return lock(out).error = Some(e),
    };
    let length_ms = (dec.length() * 1000.0) as u64;
    lock(out).length_ms = length_ms;
    let (mut base, mut since) = (0u64, Some(Instant::now()));
    let mut next = dec.next_frame();
    let mut shown = Instant::now();
    loop {
        let now = clock(base, since);
        if since.is_some() {
            lock(out).at_ms = now.min(length_ms); // only what shows is capped: a picture past the length is still due
        }
        let wait = match (&next, since) {
            (_, None) => None,
            // woken at least every 100 ms, so the place moves on through a long still
            (Some(f), Some(_)) if f.at_ms > now => Some(Duration::from_millis(f.at_ms - now).min(STEP)),
            (Some(_), Some(_)) => {
                let f = next.take();
                next = dec.next_frame();
                if next.as_ref().is_some_and(|n| n.at_ms <= now) && shown.elapsed() < STEP {
                    continue; // late: the next is due already (a slow decode still shows one every 100 ms)
                }
                shown = Instant::now();
                lock(out).frame = f;
                continue;
            }
            // the last picture holds while the length (and its sound) runs on
            (None, Some(_)) if now < length_ms => Some(Duration::from_millis(length_ms - now).min(STEP)),
            (None, Some(_)) => {
                // the end: held there until a seek or Play
                (base, since) = (length_ms, None);
                let mut o = lock(out);
                (o.ended, o.at_ms) = (true, length_ms);
                continue;
            }
        };
        let mut msg = match wait {
            None => ctl.recv().ok(),
            Some(d) => match ctl.recv_timeout(d) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => None,
            },
        };
        // a drag on the seek bar sends many: only the last seek counts (a Play or Pause among them still does)
        let mut play = None;
        while matches!(msg, Some(Ctl::Seek(_)))
            && let Ok(m) = ctl.try_recv()
        {
            match m {
                Ctl::Play(on) => play = Some(on),
                seek @ Ctl::Seek(_) => msg = Some(seek),
            }
        }
        match play {
            Some(true) => since = since.or_else(|| Some(Instant::now())),
            Some(false) => (base, since) = (clock(base, since), None),
            None => {}
        }
        match msg {
            None => return, // the card let it go
            Some(Ctl::Play(true)) => since = since.or_else(|| Some(Instant::now())),
            Some(Ctl::Play(false)) => (base, since) = (clock(base, since), None),
            Some(Ctl::Seek(ms)) => {
                match open(ms) {
                    Ok(d) => dec = d,
                    Err(e) => return lock(out).error = Some(e),
                }
                base = ms;
                since = since.map(|_| Instant::now());
                next = dec.next_frame();
                let mut o = lock(out);
                (o.ended, o.at_ms) = (false, ms);
                if since.is_none() {
                    o.frame.clone_from(&next); // paused: the picture there shows at once
                }
            }
        }
    }
}

impl Shell {
    /// Plays a video file from `path` (`temp`: our copy of a fetched one, deleted when it stops), stopping whatever
    /// file played before. Its sound is read first, off the UI thread.
    pub(super) fn start_clip(&mut self, id: String, path: PathBuf, temp: Option<PathBuf>, cx: &mut Context<Self>) {
        self.stop_file_sound();
        self.stop_clip(cx);
        self.note(&id, "Loading…", cx);
        self.files_ui.clip_gen += 1;
        self.files_ui.clip_loading = Some(id.clone());
        let start = self.files_ui.clip_gen;
        let p = path.clone();
        let sound = cx.background_spawn(async move { clip_sound(&p, PLAY_SECS) });
        cx.spawn(async move |this, cx| {
            let sound = sound.await;
            this.update(cx, |s, cx| match sound {
                // a later Play (this file's or another's) took over: this one is dropped
                _ if s.files_ui.clip_gen != start => {
                    if let Some(t) = temp {
                        let _ = std::fs::remove_file(t);
                    }
                }
                Ok(samples) => s.clip_ready(id, path, temp, samples.map(Arc::new), cx),
                Err(e) => {
                    s.files_ui.clip_loading = None;
                    if let Some(t) = temp {
                        let _ = std::fs::remove_file(t);
                    }
                    s.note(&id, e, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn clip_ready(
        &mut self,
        id: String,
        path: PathBuf,
        temp: Option<PathBuf>,
        samples: Option<Arc<[Vec<f32>; 2]>>,
        cx: &mut Context<Self>,
    ) {
        self.files_ui.clip_loading = None;
        self.stop_file_sound();
        self.stop_clip(cx);
        self.stop_players(Some(Kind::File), cx);
        let start = self.files_ui.clip_gen;
        let (tx, rx) = mpsc::channel();
        let out = Arc::new(Mutex::new(Out::default()));
        let o = out.clone();
        let started = std::thread::Builder::new()
            .name("pf-clip".into())
            .spawn(move || run(|ms| open_clip(&path, ms as f64 / 1000.0, SIDE), &rx, &o));
        if started.is_err() {
            if let Some(t) = temp {
                let _ = std::fs::remove_file(t);
            }
            return self.note(&id, "This file doesn't play here", cx);
        }
        let sound = samples
            .as_ref()
            .and_then(|s| self.voice_ui.cue_out.as_ref()?.play(Kind::File, &s[..]));
        self.files_ui.clip = Some(Clip {
            start,
            id: id.clone(),
            ctl: tx,
            out,
            sound,
            samples,
            temp,
        });
        let cards = std::rc::Rc::make_mut(&mut self.files_ui.cards);
        cards.notes.remove(&id);
        cards.clip = Some(ClipCard {
            id,
            image: None,
            at_ms: 0,
            length_ms: 0,
            paused: false,
            muted: false,
            seen: Arc::new(AtomicU64::new(clock_ms())),
            drawn: Arc::default(),
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let going = this.update(cx, |s, cx| {
                    s.files_ui.clip.as_ref().is_some_and(|c| c.start == start) && s.clip_tick(cx)
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// The window is being drawn: what the clip's card says it saw is measured against this.
    pub(in crate::views) fn clip_frame(&self) {
        if let Some(card) = &self.files_ui.cards.clip {
            card.frame();
        }
    }

    /// Stops the clip (its sound, its thread, its picture).
    pub(super) fn stop_clip(&mut self, cx: &mut Context<Self>) {
        let Some(clip) = self.files_ui.clip.take() else {
            return;
        };
        if let (Some(sound), Some(out)) = (clip.sound, &self.voice_ui.cue_out) {
            out.stop(sound);
        }
        if let Some(c) = std::rc::Rc::make_mut(&mut self.files_ui.cards).clip.take()
            && let Some(old) = c.image
        {
            cx.drop_image(old, None);
        }
        cx.notify();
    }

    /// The newest picture, the clip's place, the end, the card off screen, and the sound kept in step. False once it
    /// stopped.
    fn clip_tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(clip) = &mut self.files_ui.clip else {
            return false;
        };
        let (frame, at_ms, length_ms, ended, error) = {
            let mut o = lock(&clip.out);
            (o.frame.take(), o.at_ms, o.length_ms, o.ended, o.error.take())
        };
        if let Some(e) = error {
            let id = clip.id.clone();
            self.stop_clip(cx);
            self.note(&id, e, cx);
            return false;
        }
        let Some(card) = self.files_ui.cards.clip.clone() else {
            return false;
        };
        if (ended || card.away()) && !card.paused {
            self.clip_pause(true, cx); // at the end, or scrolled away
        }
        let Some(clip) = &mut self.files_ui.clip else {
            return false;
        };
        let card = self.files_ui.cards.clip.clone().unwrap_or(card);
        if let (Some(sound), Some(out)) = (clip.sound, &self.voice_ui.cue_out)
            && !card.paused
        {
            match out.state(sound) {
                None => clip.sound = None, // played out, or Leave stopped it
                Some(st) if !st.paused && (st.at as u64 / 48).abs_diff(at_ms) > DRIFT_MS => {
                    out.seek(sound, at_ms as usize * 48);
                }
                Some(_) => {}
            }
        }
        let image = frame.and_then(|f| {
            let frame = ImageFrame::from_bgra(f.width, f.height, f.bgra, Duration::ZERO).ok()?;
            Some(Arc::new(RenderImage::from_frames([frame])))
        });
        if image.is_none() && card.at_ms == at_ms && card.length_ms == length_ms {
            return true;
        }
        let cards = std::rc::Rc::make_mut(&mut self.files_ui.cards);
        if let Some(c) = &mut cards.clip {
            (c.at_ms, c.length_ms) = (at_ms, length_ms);
            if let Some(image) = image
                && let Some(old) = c.image.replace(image)
            {
                cx.drop_image(old, None);
            }
        }
        cx.notify();
        true
    }

    /// Pauses or plays on; Play at the end starts over.
    pub(super) fn clip_pause(&mut self, paused: bool, cx: &mut Context<Self>) {
        if !paused {
            self.stop_players(Some(Kind::File), cx); // a riff or a preview playing
        }
        let (Some(clip), Some(card)) = (&self.files_ui.clip, &self.files_ui.cards.clip) else {
            return;
        };
        let restart = {
            let mut o = lock(&clip.out);
            let restart = !paused && o.ended;
            if restart {
                (o.ended, o.at_ms) = (false, 0); // or the next tick sees the end again before the thread starts over
            }
            restart
        };
        if restart {
            let _ = clip.ctl.send(Ctl::Seek(0));
        }
        let _ = clip.ctl.send(Ctl::Play(!paused));
        let at = if restart { 0 } else { card.at_ms };
        match (clip.sound, &self.voice_ui.cue_out) {
            (Some(sound), Some(out)) if !restart => out.pause(sound, paused),
            // played out, stopped by Leave, or starting over: again from the picture's place
            _ if !paused && !card.muted => self.clip_sound_on(at),
            _ => {}
        }
        let cards = std::rc::Rc::make_mut(&mut self.files_ui.cards);
        if let Some(c) = &mut cards.clip {
            c.paused = paused;
            // drawn again now, or a paused card off screen would pause again at once on Play
            c.seen.store(clock_ms(), Ordering::Relaxed);
        }
        cx.notify();
    }

    /// The clip's sound from `at_ms` (unmuted, or played out and started over).
    fn clip_sound_on(&mut self, at_ms: u64) {
        let (Some(clip), Some(out)) = (&mut self.files_ui.clip, &self.voice_ui.cue_out) else {
            return;
        };
        if let Some(s) = clip.sound.take() {
            out.stop(s);
        }
        clip.sound = clip.samples.as_ref().and_then(|s| out.play(Kind::File, &s[..]));
        if let Some(s) = clip.sound {
            out.seek(s, at_ms as usize * 48);
        }
    }

    pub(super) fn clip_toggle(&mut self, cx: &mut Context<Self>) {
        let paused = self.files_ui.cards.clip.as_ref().is_some_and(|c| c.paused);
        self.clip_pause(!paused, cx);
    }

    fn clip_seek(&mut self, ms: u64, cx: &mut Context<Self>) {
        let Some(clip) = &self.files_ui.clip else { return };
        let _ = clip.ctl.send(Ctl::Seek(ms));
        lock(&clip.out).ended = false;
        if let (Some(sound), Some(out)) = (clip.sound, &self.voice_ui.cue_out) {
            out.seek(sound, ms as usize * 48);
        } else if let Some(card) = self.files_ui.cards.clip.clone()
            && !card.muted
        {
            self.clip_sound_on(ms);
            if card.paused
                && let (Some(clip), Some(out)) = (&self.files_ui.clip, &self.voice_ui.cue_out)
                && let Some(s) = clip.sound
            {
                out.pause(s, true);
            }
        }
        if let Some(c) = &mut std::rc::Rc::make_mut(&mut self.files_ui.cards).clip {
            c.at_ms = ms;
        }
        cx.notify();
    }

    fn clip_mute(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.files_ui.cards.clip.clone() else {
            return;
        };
        if card.muted {
            if !card.paused {
                self.stop_players(Some(Kind::File), cx);
            }
            self.clip_sound_on(card.at_ms);
            if card.paused
                && let (Some(clip), Some(out)) = (&self.files_ui.clip, &self.voice_ui.cue_out)
                && let Some(s) = clip.sound
            {
                out.pause(s, true);
            }
        } else if let (Some(clip), Some(out)) = (&mut self.files_ui.clip, &self.voice_ui.cue_out)
            && let Some(s) = clip.sound.take()
        {
            out.stop(s);
        }
        if let Some(c) = &mut std::rc::Rc::make_mut(&mut self.files_ui.cards).clip {
            c.muted = !card.muted;
        }
        cx.notify();
    }
}

/// The clip's picture over its card: the seek slider, its place, and the mute toggle.
#[allow(clippy::many_single_char_names)] // the card's c, p, t, w and h, as the other cards
pub(super) fn clip_view(
    c: &ClipCard,
    name: &str,
    this: &WeakEntity<Shell>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = pal();
    // `.file-card > video`: the card's width, as tall as the video makes it up to 360 (bars at the sides past that)
    let shape = c.image.as_ref().map_or(9. / 16., |image| {
        let size = crate::images::size_of(image);
        size.height / size.width.max(1.)
    });
    let h = (WIDE * shape).min(360.);
    let seen = c.seen.clone();
    // marks the card seen while any of it is on screen (the chat's list draws only rows near the view)
    let mark = canvas(
        move |bounds, window, _| {
            if window.content_mask().bounds.intersects(&bounds) {
                seen.store(clock_ms(), Ordering::Relaxed);
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0() // or it sits below the picture, clipped away, and the card reads as off screen
    .size_full();
    let picture = div()
        .relative()
        .w_full()
        .h(u(h))
        .rounded(t::R_XS)
        .overflow_hidden()
        .bg(gpui::black())
        .when_some(c.image.clone(), |d, i| {
            d.child(
                img(gpui::ImageSource::Render(i))
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            )
        })
        .child(mark);
    let t = this.clone();
    let secs = |ms: u64| ms as f64 / 1000.;
    let seek_bar = slider(
        SharedString::from(format!("clip-seek-{}", c.id)),
        &format!("Seek {name}"),
        secs(c.at_ms),
        Slider {
            min: 0.,
            max: secs(c.length_ms).max(0.001),
            step: 5.,
        },
        move |v, _, cx| {
            t.update(cx, |s, cx| s.clip_seek((v * 1000.) as u64, cx)).ok();
        },
        window,
        cx,
    )
    .flex_1();
    let t = this.clone();
    let (icon, label) = if c.muted {
        ("volume-x", format!("Unmute {name}"))
    } else {
        ("volume-2", format!("Mute {name}"))
    };
    let mute = icon_btn(SharedString::from(format!("clip-mute-{}", c.id)), icon, label, None)
        .aria_toggled(if c.muted {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .on_click(move |_, _, cx| {
            t.update(cx, Shell::clip_mute).ok();
        });
    let place = format!("{} / {}", length(secs(c.at_ms)), length(secs(c.length_ms)));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(picture)
        .child(
            div()
                .id(SharedString::from(format!("clip-bar-{}", c.id)))
                .flex()
                .items_center()
                .gap_2()
                .child(seek_bar)
                .child(
                    div()
                        .id(SharedString::from(format!("clip-place-{}", c.id)))
                        .role(Role::Status)
                        .text_size(gpui::rems(12. / 16.))
                        .text_color(rgb(p.muted))
                        .aria_label(place.clone())
                        .child(place),
                )
                .child(mute),
        )
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use gpui::px;

    /// Pictures 30 ms apart from the first field on, up to the second; the third is the stated length (all ms).
    struct Fake(u64, u64, u64);

    impl ClipDecoder for Fake {
        fn length(&self) -> f64 {
            self.2 as f64 / 1000.
        }

        fn next_frame(&mut self) -> Option<Frame> {
            (self.0 < self.1).then(|| {
                self.0 += 30;
                Frame {
                    at_ms: self.0 - 30,
                    width: 1,
                    height: 1,
                    bgra: vec![0; 4],
                }
            })
        }
    }

    fn at(out: &Mutex<Out>) -> (u64, bool) {
        let o = lock(out);
        (o.at_ms, o.ended)
    }

    /// Waits up to 5 s for `ok`, then says where the clip is.
    fn until(out: &Mutex<Out>, ok: impl Fn((u64, bool)) -> bool) -> (u64, bool) {
        let t = std::time::Instant::now();
        while !ok(at(out)) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        at(out)
    }

    #[test]
    fn pictures_follow_the_clock_pause_holds_seek_moves_and_the_end_holds() {
        let (tx, rx) = mpsc::channel();
        let out = Arc::new(Mutex::new(Out::default()));
        let o = out.clone();
        let began = std::time::Instant::now();
        let t = std::thread::spawn(move || {
            // 3 s: long enough that a slow CI machine doesn't reach the end by itself
            run(
                |ms| Ok(Box::new(Fake(ms - ms % 30, 3000, 3000)) as Box<dyn ClipDecoder>),
                &rx,
                &o,
            );
        });
        let (a, _) = until(&out, |(ms, _)| ms >= 60);
        let real = began.elapsed().as_millis() as u64;
        assert!(a >= 60 && a <= real, "on the clock: {a} after {real} ms");
        assert_eq!(lock(&out).length_ms, 3000);
        tx.send(Ctl::Play(false)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let held = at(&out).0;
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(at(&out).0, held, "paused holds");
        tx.send(Ctl::Seek(2940)).unwrap();
        let place = until(&out, |(ms, _)| ms == 2940);
        assert_eq!(place, (2940, false), "a seek while paused shows its place");
        tx.send(Ctl::Play(true)).unwrap();
        let end = until(&out, |(_, ended)| ended);
        assert_eq!(end, (3000, true), "played to the end and held there");
        drop(tx);
        t.join().unwrap(); // the card let it go: the thread ends
    }

    /// Plays a clip of `length` whose last picture is before `pictures`, twice (Play after the end): each time it
    /// ends, shows `length`, and not before both have gone by.
    fn ends_and_starts_over(pictures: u64, length: u64) {
        let (tx, rx) = mpsc::channel();
        let out = Arc::new(Mutex::new(Out::default()));
        let o = out.clone();
        let t = std::thread::spawn(move || {
            run(
                |ms| Ok(Box::new(Fake(ms - ms % 30, pictures, length)) as Box<dyn ClipDecoder>),
                &rx,
                &o,
            );
        });
        let whole = Duration::from_millis(length.max(pictures.saturating_sub(30)));
        for round in 0..2 {
            let began = std::time::Instant::now();
            if round > 0 {
                lock(&out).ended = false; // as the card's Play does
                tx.send(Ctl::Seek(0)).unwrap();
                tx.send(Ctl::Play(true)).unwrap();
            }
            let end = until(&out, |(_, ended)| ended);
            assert_eq!(end, (length, true), "round {round}");
            // (a little under: the thread's clock started before ours)
            let took = began.elapsed() + Duration::from_millis(20);
            assert!(took >= whole, "round {round} ended after {took:?}");
        }
        drop(tx);
        t.join().unwrap();
    }

    #[test]
    fn pictures_past_the_stated_length_still_end() {
        ends_and_starts_over(600, 300);
    }

    #[test]
    fn pictures_short_of_the_stated_length_are_held_to_it() {
        ends_and_starts_over(150, 600);
    }

    #[test]
    fn a_stated_length_of_nothing_still_ends() {
        ends_and_starts_over(150, 0);
    }

    /// The card alone, in a list it can be scrolled out of.
    struct CardView(ClipCard, WeakEntity<Shell>, gpui::ScrollHandle);

    impl gpui::Render for CardView {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.frame(); // as the shell does
            div()
                .id("list")
                .size(px(500.))
                .overflow_y_scroll()
                .track_scroll(&self.2)
                .child(clip_view(&self.0, "a.mp4", &self.1, window, cx))
                .child(div().h(px(2000.)))
        }
    }

    /// Plays a card for longer than [`UNSEEN_MS`], scrolled down by `scrolled`, the window drawing or not (`draws`):
    /// whether it paused itself.
    fn paused_after_a_while(scrolled: f32, draws: bool, cx: &mut gpui::TestAppContext) -> bool {
        let h = crate::views::harness::shell(&format!("clip{scrolled}{draws}"), false, cx);
        TEST_CLOCK.set(Some(0)); // the test's own time: a busy machine changes nothing
        let image = ImageFrame::from_bgra(640, 360, vec![0; 640 * 360 * 4], Duration::ZERO).unwrap();
        let card = ClipCard {
            id: "a".into(),
            image: Some(Arc::new(RenderImage::from_frames([image]))),
            at_ms: 0,
            length_ms: 0,
            paused: false,
            muted: false,
            seen: Arc::new(AtomicU64::new(clock_ms())),
            drawn: Arc::default(),
        };
        let (ctl, _ctl) = mpsc::channel();
        h.window
            .update(cx, |s, _, _| {
                s.files_ui.clip = Some(Clip {
                    start: 1,
                    id: "a".into(),
                    ctl,
                    out: Arc::default(),
                    sound: None,
                    samples: None,
                    temp: None,
                });
                std::rc::Rc::make_mut(&mut s.files_ui.cards).clip = Some(card.clone());
            })
            .unwrap();
        let shell = h.window.entity(cx).unwrap().downgrade();
        let scroll = gpui::ScrollHandle::new();
        let list = scroll.clone();
        let view = cx.add_window(move |_, _| CardView(card, shell, list));
        cx.run_until_parked();
        scroll.set_offset(gpui::point(px(0.), px(-scrolled)));
        for _ in 0..3 {
            TEST_CLOCK.set(TEST_CLOCK.get().map(|t| t + UNSEEN_MS / 2));
            if draws {
                view.update(cx, |_, _, cx| cx.notify()).unwrap(); // as each new picture does
                cx.run_until_parked();
            }
        }
        h.window
            .update(cx, |s, _, cx| {
                assert!(s.clip_tick(cx));
                s.files_ui.cards.clip.as_ref().unwrap().paused
            })
            .unwrap()
    }

    #[gpui::test]
    fn a_card_on_screen_plays_on(cx: &mut gpui::TestAppContext) {
        assert!(!paused_after_a_while(0., true, cx));
    }

    #[gpui::test]
    fn a_card_scrolled_out_of_view_pauses(cx: &mut gpui::TestAppContext) {
        assert!(paused_after_a_while(1000., true, cx));
    }

    #[gpui::test]
    fn a_window_that_stops_drawing_does_not_pause_it(cx: &mut gpui::TestAppContext) {
        assert!(!paused_after_a_while(0., false, cx));
    }
}

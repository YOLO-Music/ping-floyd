//! Recording in the jam room (#1028): the arms (a strip onto a new track from the bar's R, or onto a track from its
//! R), Click, Count-in and Punch, and a take: the room's record lock first, then the engine arms a FLAC per strip,
//! counts in or pre-rolls, records, and writes `<file>.done`, which lands it (`JamCmd::TakeDone`) and frees the lock.
//! Where and how it starts and lands is pf-core's `jam::record`.

mod arm;
mod controls;
mod take;
pub(super) use arm::ArmNext;
pub(crate) use arm::Kept;
#[cfg(test)]
use arm::{any_gone, drop_gone, unroute};
#[cfg(test)]
use take::bluetooth;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{Context, Entity, EventEmitter};
use pf_core::jam::pass::Span;
use pf_core::jam::record;
use pf_core::jam::state::JamCmd;
use pf_engine::DeviceState;
use serde_json::Value;

use super::JamView;
use crate::mixer::meter::Meter;
use crate::widgets::TextInput;

pub(super) const REC: u32 = crate::mixer::look::LED_RED;
/// How long the room has to give the lock, and the engine to close a take's files.
const LOCK_WAIT: Duration = Duration::from_secs(5);
const DONE_WAIT: Duration = Duration::from_secs(15);
/// An armed strip this long silent says No signal (today's 3 s).
const QUIET: Duration = Duration::from_secs(3);
/// Its level under this (RMS, about −60 dBFS) is silence.
const HEARD: f32 = 1e-3;

/// The song's ← was pressed mid-take: the shell asks "Stop recording? The take so far is kept." first (today's
/// `closeSongView`), as leaving or switching rooms does. With a song: another one was clicked, and opens after Stop.
pub struct StopAsk(pub Option<String>);

impl EventEmitter<StopAsk> for JamView {}

/// The arms, the record settings and the take under way.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools)] // each its own fact
pub(super) struct Rec {
    /// Strip key → the track it records onto (`None`: a new track).
    pub(super) arms: Vec<(String, Option<Value>)>,
    /// Track id → the strip it was last armed with.
    pub(super) inputs: BTreeMap<String, String>,
    /// An armed track's id was a guess when the arms were kept: to be kept again once the room has answered.
    pub(super) save_due: bool,
    pub(super) click: bool,
    /// Your click's volume (none picked: the usual).
    pub(super) click_level: Option<f64>,
    /// Upload takes: ask each time (#1515), and the take under way's recording id while it does.
    pub(super) ask_upload: bool,
    asking: Option<String>,
    /// The song to open once the take under way has landed (Stop, asked by a click on it).
    then_open: Option<String>,
    /// Bars of count-in: 0, 1 or 2.
    pub(super) count_in: u32,
    pub(super) punch: bool,
    /// The punch brace (in samples), its own range apart from the cycle's (Logic's and today's).
    pub(super) range: Option<(f64, f64)>,
    /// The count-in clicks until the playhead gets here, Click on or not (Logic's).
    click_until: Option<f64>,
    /// The recording offset per device (ms; + places takes earlier): today's `jamOffset:<device>`, for delay the
    /// driver doesn't report and Measure didn't find.
    offsets: BTreeMap<String, f64>,
    /// Its field, made on first show, and the device whose offset it shows.
    offset_field: OnceCell<Entity<TextInput>>,
    offset_shown: RefCell<Option<String>>,
    /// The Bluetooth hint was said (once ever).
    bt_said: bool,
    /// The status line says why this recording lost or cut a take: nothing lesser replaces it.
    lost: bool,
    /// It says where a take has a short silence: the take is safe, but nothing lesser replaces that either.
    silence: bool,
    phase: Phase,
    /// When each armed strip was last heard and whether it says No signal; whether that's being listened for.
    heard: RefCell<BTreeMap<String, (Instant, bool)>>,
    /// Each armed strip's input meter (peak hold and clip lamp, as the mixer's).
    levels: RefCell<BTreeMap<String, Meter>>,
    /// + Track with an input, until our new track is confirmed.
    pub(super) arm_next: Option<ArmNext>,
    listening: Cell<bool>,
}

/// Today's offset field's range, in ms.
pub(crate) const OFFSET_MAX: f64 = 1_000.0;

/// One armed strip's tick: `h` is when it was last heard and whether it says No signal. True when that flips: compared
/// with what it last showed, not now against now (that never flipped, so No signal waited for some other repaint).
fn hear(h: &mut (Instant, bool), loud: bool, now: Instant) -> bool {
    if loud {
        h.0 = now;
    }
    let quiet = now - h.0 > QUIET;
    std::mem::replace(&mut h.1, quiet) != quiet
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Locking(Instant),
    Recording {
        takes: Vec<Take>,
        /// The punch-out, where the engine ends it by itself.
        until: Option<f64>,
        /// The record point and punch the takes are cut to.
        cut: Option<Span>,
    },
    Stopping {
        takes: Vec<Take>,
        since: Instant,
    },
}

struct Take {
    id: String,
    /// The strip it records.
    key: String,
    path: PathBuf,
    done: bool,
    /// Its dry copy (it lands with the take, by the take's id).
    dry: bool,
}

/// What a take under way does this tick.
#[derive(Debug, PartialEq)]
enum Next {
    /// Still going, or the song stopped meanwhile: Stop ends it.
    Wait,
    /// Cut short (#1227, #1245) while the song plays on: into new files, held by the engine until the device is
    /// back. Each piece lands where it was played, a punch's up to its punch-out.
    GoOn,
    /// Its punch-out came.
    Over,
}

/// Why Record can't start now: only a running device records (#1281).
fn cant_record(device: Option<DeviceState>) -> Option<&'static str> {
    match device {
        Some(DeviceState::Running) => None,
        Some(DeviceState::Opening) => Some("The audio device is still opening: press Record again in a moment."),
        Some(DeviceState::Closed) => {
            Some("Recording needs an audio device, and none is running: pick one in the mixer.")
        }
        None => Some("Recording needs the audio engine, and it isn't running now."),
    }
}

/// Why Play can't start now: the device didn't open, or stopped for good. With no engine the playhead runs on the clock.
pub(super) fn cant_play(device: Option<DeviceState>) -> Option<&'static str> {
    (device == Some(DeviceState::Closed)).then_some(
        "No audio device is running: trying it again, so press Play in a moment, or pick another in the mixer.",
    )
}

/// A play for everyone goes on for the others while no device runs here.
const UNHEARD: &str =
    "No audio device is running, so you don't hear the song: pick one in the mixer, or play it again.";

/// The status line during a play for everyone, `said` until now: [`UNHEARD`] while the device is closed, over nothing
/// else that's said.
fn unheard(device: Option<DeviceState>, said: Option<String>) -> Option<String> {
    match (cant_play(device), said) {
        (Some(_), None) => Some(UNHEARD.into()),
        (None, Some(s)) if s == UNHEARD => None,
        (_, said) => said,
    }
}

/// What to say when the transport must stop: the engine died, or the device went and isn't coming back.
fn cut_off(died: bool, recording: bool, device: Option<DeviceState>) -> Option<&'static str> {
    match (died, recording) {
        (true, true) => Some("The audio engine stopped while you recorded: the take so far is kept."),
        (true, false) => Some("The audio engine stopped: press Play to go on."),
        (false, false) if device == Some(DeviceState::Closed) => {
            Some("The audio device stopped, and the song with it: press Play to try it again.")
        }
        (false, true) if device == Some(DeviceState::Closed) => {
            Some("The audio device stopped while you recorded: the take so far is kept. Pick a device in the mixer.")
        }
        _ => None,
    }
}

/// `ended`: every file of the take is closed. `up`: the device it plays on runs or is coming back; not, the next
/// `engine_check` stops the song and the take, and a new piece would never record (#1281).
fn next(ended: bool, playing: bool, up: bool, until: Option<f64>, now: f64) -> Next {
    match until {
        _ if !ended || (playing && !up) => Next::Wait,
        _ if playing && until.is_none_or(|u| now < u) => Next::GoOn,
        Some(_) => Next::Over,
        None => Next::Wait,
    }
}

impl Rec {
    pub(super) fn busy(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }
}

impl JamView {
    /// A take of ours is starting or under way (not one being landed).
    pub fn taking(&self) -> bool {
        matches!(self.rec.phase, Phase::Locking(_) | Phase::Recording { .. })
    }

    /// Someone took the lock while we were away: the take goes on, and goes up once theirs is done. Read off the locks
    /// each draw, so it goes when theirs or ours ends.
    pub(super) fn taken_over(&self) -> Option<String> {
        if !matches!(self.rec.phase, Phase::Recording { .. }) {
            return None;
        }
        let locks = &self.vm.open.as_ref()?.locks;
        let routes: Vec<Option<Value>> = self.armed().into_iter().map(|a| a.2).collect();
        let no = record::refusal(self.src.as_ref()?, &routes, locks)?;
        Some(format!("{no} Yours is still recording, and is saved."))
    }

    /// For the shell's tests: a take under way, without an engine.
    #[cfg(test)]
    pub fn pretend_taking(&mut self) {
        self.rec.phase = Phase::Locking(Instant::now());
    }

    /// The names of your takes still going up (they wait in the outbox when you leave).
    pub fn uploading(&self) -> Vec<String> {
        (self.vm.transfers.iter())
            .filter(|t| t.up)
            .map(|t| self.transfer_name(t))
            .collect()
    }

    /// What an upload or download is called: its track's name; a new take has no name yet, only an id.
    pub(super) fn transfer_name(&self, t: &pf_core::jam::vm::TransferVm) -> String {
        let song = self.song.as_ref().filter(|_| self.song_id.as_ref() == Some(&t.song));
        let track = (t.track.as_ref()).and_then(|id| song?.tracks.iter().find(|x| &x.id == id));
        match track {
            Some(x) => x.name.clone(),
            None if t.name.len() >= 12 && t.name.chars().all(|c| c.is_ascii_hexdigit() || c == '-') => {
                "your take".into()
            }
            None => t.name.clone(),
        }
    }

    /// Before opening `id` over what is open: mid-take another song is not opened, and the shell asks (`StopAsk`).
    pub fn may_open(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let held = self.taking() && self.song_id.as_deref() != Some(id);
        if held {
            cx.emit(StopAsk(Some(id.to_owned())));
        }
        !held
    }

    /// Stop, on the question: the take ends and is kept. Then `then` opens (once the take is saved; one that fails
    /// leaves you here with why), else the song closes.
    pub fn stop_take(&mut self, then: Option<String>, cx: &mut Context<Self>) {
        let Some(id) = then else {
            return self.close_song();
        };
        self.stop_playing();
        if self.rec.busy() {
            self.rec.then_open = Some(id);
        } else if !self.rec.lost {
            // one cut while the question was up stays here, saying why
            self.open_asked(&id, cx);
        }
    }

    /// A click on a song in the jam room's own list or menu.
    pub(super) fn open_asked(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.may_open(id, cx) {
            self.show(Some(id), cx);
            self.send(JamCmd::Open(id.to_owned()));
        }
    }

    /// The song's ←: mid-take it asks first (the shell's `StopAsk`).
    pub(super) fn close_asked(&mut self, cx: &mut Context<Self>) {
        if self.taking() {
            cx.emit(StopAsk(None));
        } else {
            self.close_song();
        }
    }

    /// Whether strip `key`, armed on a track, has been silent 3 s (a wrong input, its fader down); listens for it
    /// while any track is armed.
    fn rec_quiet(&self, key: &str, cx: &mut Context<Self>) -> bool {
        if !self.rec.listening.replace(true) {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(60)).await;
                    if !this.update(cx, Self::rec_hear).unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
        }
        (self.rec.heard.borrow().get(key)).is_some_and(|h| h.1)
    }

    /// Each armed strip's level: heard now, or how long it's been; a repaint when one goes quiet or comes back.
    fn rec_hear(&mut self, cx: &mut Context<Self>) -> bool {
        let armed: Vec<String> = (self.rec.arms.iter())
            .filter(|a| a.1.is_some())
            .map(|a| a.0.clone())
            .collect();
        let mut heard = self.rec.heard.borrow_mut();
        heard.retain(|k, _| armed.contains(k));
        if armed.is_empty() || !self.has_song() {
            self.rec.listening.set(false);
            return false;
        }
        let strips = self.player.strips();
        let now = Instant::now();
        let mut flipped = false;
        for k in armed {
            let Some(i) = strips.iter().position(|s| s.0 == k) else {
                continue;
            };
            let armed_key = k.clone();
            let h = heard.entry(k).or_insert((now, false));
            flipped |= hear(h, self.player.rms(i) > HEARD, now);
            let mut levels = self.rec.levels.borrow_mut();
            let m = levels.entry(armed_key).or_default();
            let was = m.held_db;
            m.feed(self.player.peak(i), now, false);
            flipped |= m.now_db > -60.0 || was > -60.0; // a moving meter repaints
        }
        if flipped {
            cx.notify();
        }
        true
    }

    pub(super) fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        self.follow = !self.follow;
        self.rec_save();
        cx.notify();
    }

    pub(super) fn set_count_in(&mut self, bars: u32, cx: &mut Context<Self>) {
        if self.song_count_in().is_some() {
            self.status = Some("The song sets the count-in (Song settings).".into());
            cx.notify();
            return;
        }
        self.rec.count_in = bars;
        self.rec_save();
        cx.notify();
    }

    /// Your click's volume, kept on this computer.
    pub(super) fn set_click_level(&mut self, level: f64, cx: &mut Context<Self>) {
        self.rec.click_level = Some(level);
        self.rec_save();
        cx.notify();
    }

    pub(super) fn set_ask_upload(&mut self, ask: bool, cx: &mut Context<Self>) {
        self.rec.ask_upload = ask;
        self.rec_save();
        cx.notify();
    }

    pub(super) fn toggle_metronome(&mut self, cx: &mut Context<Self>) {
        self.rec.click = !self.rec.click;
        self.rec_save();
        cx.notify();
    }

    /// The armed strip of track `id` and whether it records a dry copy too (none: not armed, or it can't).
    pub(super) fn dry_of(&self, id: &Value) -> Option<(pf_core::StripId, bool)> {
        let key = &self.rec.arms.iter().find(|a| a.1.as_ref() == Some(id))?.0;
        let (_, v) = self.player.strip_vm(key)?;
        Some((v.id, v.record_dry?))
    }

    /// The recording offset on this device, as the latency row says it.
    pub(super) fn offset_ms(&self) -> f64 {
        let ms = self.player.device().and_then(|d| self.rec.offsets.get(&d).copied());
        ms.unwrap_or(0.0)
    }

    /// A take's count-in (or pre-roll) is playing: the LCD says so.
    pub(super) fn counting_in(&self) -> bool {
        matches!(self.rec.phase, Phase::Recording { .. }) && self.rec.click_until.is_some_and(|p| self.now() < p - 1.0)
    }

    /// The click as set, for the engine (sent only when it changes): on with Click, and through a take's count-in.
    pub(super) fn sync_click(&mut self) {
        let counting = self.counting_in();
        if !counting {
            self.rec.click_until = None;
        }
        if let Some(s) = &self.song {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 1 to 12 beats
            let beats = s.beats.round().clamp(1.0, 12.0) as u32;
            let level = self.rec.click_level.unwrap_or(super::settings::CLICK_LEVEL);
            self.player.click(self.rec.click || counting, s.bpm, beats, level);
        }
    }

    /// The punch brace when Punch turns on with none: the cycle's, else two bars from the playhead's bar.
    pub(super) fn punch_default(&mut self) {
        if self.rec.range.is_none()
            && let Some(s) = &self.song
        {
            let bar = s.bar();
            let a = (self.now() / bar).floor() * bar;
            self.rec.range = Some(self.cycle.unwrap_or((a, a + 2.0 * bar)));
        }
    }
}
#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui::TestAppContext;
    use pf_core::Command;
    use pf_core::jam::state::JamCmd;

    use super::{Phase, Take};
    use crate::views::harness::{Harness, shell};
    use pf_core::jam::pass::Span;
    use pf_core::jam::record;

    fn sent(h: &mut Harness) -> Vec<&'static str> {
        std::iter::from_fn(|| h.commands.try_recv().ok())
            .filter_map(|c| match c {
                Command::Jam(JamCmd::Unlock) => Some("unlock"),
                Command::Jam(JamCmd::TakeDone { .. }) => Some("take"),
                _ => None,
            })
            .collect()
    }

    #[gpui::test]
    fn leaving_the_song_while_the_record_lock_is_asked_gives_it_up(cx: &mut TestAppContext) {
        let mut h = shell("jam-close-locking", false, cx);
        sent(&mut h);
        h.window
            .update(cx, |s, _, cx| {
                s.jam.update(cx, |j, _| {
                    j.rec.phase = Phase::Locking(Instant::now());
                    j.close_song();
                    assert!(matches!(j.rec.phase, Phase::Idle));
                });
            })
            .unwrap();
        assert_eq!(sent(&mut h), ["unlock"]);
    }

    #[gpui::test]
    fn a_take_still_saving_as_the_song_closes_lands_and_unlocks_once(cx: &mut TestAppContext) {
        let mut h = shell("jam-close-stopping", false, cx);
        let dir = std::env::temp_dir().join(format!("pf-close-stopping-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("t.flac.done"),
            r#"{"at":0,"head":0,"frames":4800,"latency":0.0,"cycle":null,"dropped":0,"error":null}"#,
        )
        .unwrap();
        let take = Take {
            id: "t".into(),
            key: "mic".into(),
            path: dir.join("t.flac"),
            done: false,
            dry: false,
        };
        sent(&mut h);
        h.window
            .update(cx, |s, _, cx| {
                s.jam.update(cx, |j, cx| {
                    j.rec.phase = Phase::Recording {
                        takes: vec![take],
                        until: None,
                        cut: None,
                    };
                    j.close_song(); // stops it
                    j.close_song(); // and again before the file is closed
                    assert!(!j.rec_tick(cx));
                    assert!(!j.rec_tick(cx));
                });
            })
            .unwrap();
        assert_eq!(sent(&mut h), ["take", "unlock"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn stop_stays_on_the_song_when_the_take_cannot_be_saved(cx: &mut TestAppContext) {
        let cases = [
            ("null", false, true),
            (r#""disk full""#, false, false),
            ("null", true, false),
        ];
        for (n, (error, cut, opens)) in cases.into_iter().enumerate() {
            let mut h = shell(&format!("jam-stop-open-{n}"), false, cx);
            let dir = std::env::temp_dir().join(format!("pf-stop-open-{n}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let done =
                format!(r#"{{"at":0,"head":0,"frames":4800,"latency":0.0,"cycle":null,"dropped":0,"error":{error}}}"#);
            std::fs::write(dir.join("t.flac.done"), done).unwrap();
            let take = Take {
                id: "t".into(),
                key: "mic".into(),
                path: dir.join("t.flac"),
                done: false,
                dry: false,
            };
            sent(&mut h);
            let opened = h
                .window
                .update(cx, |s, _, cx| {
                    s.jam.update(cx, |j, cx| {
                        j.rec.phase = Phase::Recording {
                            takes: vec![take],
                            until: None,
                            cut: None,
                        };
                        j.stop_take(Some("s2".into()), cx);
                        // the device stopping marks the take as `engine_check` does
                        j.rec.lost |= cut;
                        assert!(!j.rec_tick(cx));
                        // and one cut before the answer keeps you here too
                        if cut {
                            j.stop_take(Some("s2".into()), cx);
                        }
                        j.status.clone()
                    })
                })
                .unwrap();
            let sent: Vec<Command> = std::iter::from_fn(|| h.commands.try_recv().ok()).collect();
            let open = sent.contains(&Command::Jam(JamCmd::Open("s2".into())));
            assert_eq!(open, opens, "{sent:?}");
            assert_eq!(opened.is_some_and(|s| s.contains("disk full")), error != "null");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// #1515: what Upload takes said when Record started holds for all of that recording.
    #[gpui::test]
    fn a_recordings_takes_are_marked_to_ask_about_as_one(cx: &mut TestAppContext) {
        let mut h = shell("jam-ask-arm", false, cx);
        let vm = pf_core::Mixer::load(&pf_core::testing::MemStorage::default()).vm();
        let key = vm.strips[0].arm.clone();
        let dir = std::env::temp_dir().join(format!("pf-ask-arm-{}", std::process::id()));
        sent(&mut h);
        h.window
            .update(cx, |s, _, cx| {
                s.jam.update(cx, |j, _| {
                    j.player = super::super::play::Player::new(None, None, Some(tokio::sync::watch::channel(vm).1));
                    j.rec.arms = vec![(key.clone(), None)];
                    j.rec_arm("s1", &dir, 0, None, &[]);
                    j.rec.ask_upload = true;
                    j.rec_arm("s1", &dir, 0, None, &[]);
                    j.rec.ask_upload = false; // changed mid-take: this recording still asks
                    j.rec_arm("s1", &dir, 0, None, &[(key.clone(), "first".into())]);
                });
            })
            .unwrap();
        let asked: Vec<Option<String>> = std::iter::from_fn(|| h.commands.try_recv().ok())
            .filter_map(|c| match c {
                Command::Jam(JamCmd::TakeArmed(s)) => Some(s.ask),
                _ => None,
            })
            .collect();
        assert_eq!(asked.len(), 3, "{asked:?}");
        assert!(
            asked[0].is_none() && asked[1].is_some() && asked[1] == asked[2],
            "{asked:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui::test]
    fn a_tracks_rack_lists_its_inserts_and_one_to_add(cx: &mut TestAppContext) {
        let h = shell("jam-rack-rows", false, cx);
        let vm = pf_core::Mixer::load(&pf_core::testing::MemStorage::default()).vm();
        let key = vm.strips[0].arm.clone();
        h.window
            .update(cx, |s, _, cx| {
                s.jam.update(cx, |j, cx| {
                    j.player = super::super::play::Player::new(None, None, Some(tokio::sync::watch::channel(vm).1));
                    assert_eq!(j.rack_items(&key, cx).len(), 1);
                });
            })
            .unwrap();
    }

    /// #1420's review: moved headphones never hide why a take was lost or cut off, whichever file lands first.
    #[gpui::test]
    fn an_error_outlasts_the_moved_headphones_line(cx: &mut TestAppContext) {
        let h = shell("jam-moved", false, cx);
        let dir = std::env::temp_dir().join(format!("pf-moved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let done = |name: &str, moved: u32, error: &str| {
            std::fs::write(
                dir.join(format!("{name}.done")),
                format!(
                    r#"{{"at":0,"head":0,"frames":4800,"latency":0.0,"cycle":null,"dropped":0,"error":{error},"moved":{moved}}}"#
                ),
            )
            .unwrap();
            Take {
                id: name.into(),
                key: "mic".into(),
                path: dir.join(name),
                done: false,
                dry: false,
            }
        };
        h.window
            .update(cx, |s, _, cx| {
                s.jam.update(cx, |j, _| {
                    let mut takes = [done("bad", 0, "\"disk full\""), done("moved", 960, "null")];
                    j.rec_landed(&mut takes);
                    let said = j.status.clone().unwrap();
                    assert!(said.contains("couldn't be saved"), "{said}");
                    // a new take starts clean, and then the headphones line shows over the Bluetooth hint
                    j.rec.lost = false;
                    j.status = Some("a hint".into());
                    j.rec_landed(&mut [done("moved", 960, "null")]);
                    assert!(j.status.as_ref().unwrap().starts_with("Your headphones changed"));
                });
            })
            .unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// #1448: a take with a gap says where in the song, under a lost take's reason and over moved headphones'.
    #[gpui::test]
    fn a_take_with_a_gap_says_where_in_the_song(cx: &mut TestAppContext) {
        let h = shell("jam-gap", false, cx);
        let dir = std::env::temp_dir().join(format!("pf-gap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let done = |name: &str, gap: &str, error: &str| {
            let json = format!(
                r#"{{"at":3840000,"head":4800,"frames":480000,"latency":0.0,"cycle":null,"dropped":960,"error":{error},"moved":960,"gap":{gap}}}"#
            );
            std::fs::write(dir.join(format!("{name}.done")), json).unwrap();
            Take {
                id: name.into(),
                key: "mic".into(),
                path: dir.join(name),
                done: false,
                dry: name == "dry",
            }
        };
        h.window
            .update(cx, |s, _, cx| {
                s.jam.update(cx, |j, _| {
                    let mut said = |takes: &mut [Take]| {
                        (j.rec.lost, j.rec.silence, j.status) = (false, false, None);
                        j.rec_landed(takes);
                        let failed = j.status.as_ref().is_some_and(|s| s.contains("couldn't"));
                        assert_eq!(j.rec.lost, failed, "a take with a gap is safe: another song may open");
                        j.status.clone().unwrap()
                    };
                    let slow = "The disk was too slow for a moment, so this take";
                    let at = "148800"; // 144,000 frames past the count-in: 3 s after 1:20
                    assert_eq!(
                        said(&mut [done("wet", at, "null"), done("moved", "null", "null")]),
                        format!("{slow} has a short silence at 1:23.")
                    );
                    assert_eq!(
                        said(&mut [done("dry", at, "null")]),
                        format!("{slow}'s dry copy has a short silence at 1:23.")
                    );
                    let both = said(&mut [done("bad", "null", "\"disk full\""), done("wet", at, "null")]);
                    assert!(both.contains("couldn't be saved"), "{both}");
                    let counted = said(&mut [done("wet", "2400", "null")]);
                    assert!(counted.starts_with("Your headphones"), "in the count-in: {counted}");
                });
            })
            .unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A punch over a playing song restarts it before the Record (the engine's
    /// `a_record_ahead_of_its_restart_is_placed_at_the_old_playhead`); stopped, the Record goes first.
    #[gpui::test]
    fn a_punch_over_a_playing_song_restarts_it_before_recording(cx: &mut TestAppContext) {
        let h = shell("jam-punch-order", false, cx);
        h.window
            .update(cx, |s, _, cx| {
                s.jam.update(cx, |j, _| {
                    let mut order = |playing: bool| {
                        j.player.log.borrow_mut().clear();
                        let st = record::Start {
                            from: 0.0,
                            lead: 0.0,
                            cut: Some(Span { start: 0.0, end: 1.0 }),
                            restart: true,
                        };
                        j.record_from(st, playing, None);
                        let log = j.player.log.borrow();
                        let at = |what: &str| log.iter().position(|r| r.starts_with(what)).unwrap();
                        (at("JamPlay"), at("JamRecord"))
                    };
                    let (play, record) = order(false);
                    assert!(record < play, "stopped");
                    let (play, record) = order(true);
                    assert!(play < record, "playing");
                });
            })
            .unwrap();
    }

    /// #1400: Stop on a play for everyone (yours or a friend's) ends the take too.
    #[gpui::test]
    fn the_rooms_stop_ends_a_take(cx: &mut TestAppContext) {
        let mut h = shell("jam-room-stop", false, cx);
        sent(&mut h);
        h.window
            .update(cx, |s, _, cx| {
                s.jam.update(cx, |j, cx| {
                    j.rec.phase = Phase::Recording {
                        takes: Vec::new(),
                        until: None,
                        cut: None,
                    };
                    j.transport.play_cycled(Instant::now(), 0., None);
                    j.together(pf_core::jam::together::TogetherEvent::Stopped, cx);
                    assert!(!j.rec_tick(cx));
                });
            })
            .unwrap();
        assert_eq!(sent(&mut h), ["unlock"]);
    }

    #[test]
    fn record_needs_a_running_device_and_says_what_is_missing() {
        use super::{DeviceState as D, cant_record};
        assert_eq!(cant_record(Some(D::Running)), None);
        let why = |d| cant_record(d).unwrap();
        assert!(why(Some(D::Opening)).contains("still opening"));
        assert!(why(Some(D::Closed)).contains("needs an audio device"));
        assert!(why(None).contains("needs the audio engine"));
    }

    #[test]
    fn a_take_stops_when_its_device_goes_for_good_but_not_while_it_comes_back() {
        use super::{DeviceState as D, cut_off};
        assert!(
            cut_off(false, true, Some(D::Closed))
                .unwrap()
                .contains("device stopped")
        );
        assert!(cut_off(true, true, None).unwrap().contains("engine stopped while"));
        assert!(cut_off(true, false, Some(D::Opening)).unwrap().contains("press Play"));
        for d in [Some(D::Opening), Some(D::Running), None] {
            for recording in [true, false] {
                assert_eq!(
                    cut_off(false, recording, d),
                    None,
                    "{d:?}: a reset, or the engine's end not counted yet"
                );
            }
        }
    }

    #[test]
    fn a_failed_output_stops_the_song_and_says_so_and_play_tries_it_again() {
        use super::{DeviceState as D, cant_play, cut_off};
        let stopped = cut_off(false, false, Some(D::Closed)).unwrap();
        assert!(stopped.contains("press Play to try it again"));
        assert!(cant_play(Some(D::Closed)).unwrap().contains("trying it again"));
        for d in [Some(D::Opening), Some(D::Running), None] {
            assert_eq!(cant_play(d), None, "{d:?}: it plays, or as soon as the device runs");
        }
    }

    #[test]
    fn a_play_for_everyone_with_a_failed_output_says_it_isnt_heard_here() {
        use super::{DeviceState as D, UNHEARD, unheard};
        let said = |s: &str| Some(s.to_owned());
        assert_eq!(unheard(Some(D::Closed), None), said(UNHEARD));
        assert_eq!(unheard(Some(D::Closed), said(UNHEARD)), said(UNHEARD));
        assert_eq!(unheard(Some(D::Closed), said("A take failed")), said("A take failed"));
        for d in [Some(D::Opening), Some(D::Running), None] {
            assert_eq!(unheard(d, said(UNHEARD)), None, "{d:?}: tried again");
            assert_eq!(unheard(d, said("A take failed")), said("A take failed"));
        }
    }

    #[test]
    fn a_take_cut_short_goes_on_only_on_an_engine_that_still_runs() {
        use super::{Next, next};
        for until in [None, Some(100.0)] {
            assert_eq!(next(true, true, true, until, 50.0), Next::GoOn, "the device reopens");
            assert_eq!(
                next(true, true, false, until, 50.0),
                Next::Wait,
                "the engine or the device is gone"
            );
            assert_eq!(next(false, true, true, until, 50.0), Next::Wait, "still going");
        }
        assert_eq!(next(true, true, true, Some(100.0), 100.0), Next::Over, "the punch-out");
        assert_eq!(next(true, false, true, Some(100.0), 50.0), Next::Over);
        assert_eq!(next(true, false, true, None, 50.0), Next::Wait, "Stop ends it");
    }

    #[test]
    fn no_signal_shows_after_3_s_of_silence_and_clears_on_signal() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut h = (t0, false);
        assert!(!super::hear(&mut h, false, at(2_900)), "not yet");
        assert!(
            super::hear(&mut h, false, at(3_100)) && h.1,
            "3 s of silence: it shows, a repaint"
        );
        assert!(!super::hear(&mut h, false, at(3_400)), "one repaint, not one a tick");
        assert!(super::hear(&mut h, true, at(3_600)) && !h.1, "signal: it clears");
    }

    #[test]
    fn bluetooth_looking_names() {
        for n in [
            "AirPods Pro",
            "Galaxy Buds2",
            "Headset (Bluetooth Hands-Free)",
            "JBL (BT)",
        ] {
            assert!(super::bluetooth(n), "{n}");
        }
        for n in ["Focusrite USB", "MacBook Pro Microphone", "Rosebuds Interface"] {
            assert!(!super::bluetooth(n), "{n}");
        }
    }
}

#[cfg(test)]
mod unroute_tests {
    #[test]
    fn an_arm_on_a_strip_that_is_gone_stays_until_an_arm_is_picked() {
        let mut arms = vec![("a".to_owned(), None), ("0".to_owned(), None)];
        let strips = [
            ("b".to_owned(), "Mic".to_owned()),
            ("a".to_owned(), "Guitar".to_owned()),
        ];
        // Record refuses as long as it is there, however often it is pressed
        assert!(super::any_gone(&arms, &strips) && super::any_gone(&arms, &strips));
        assert!(!super::any_gone(&arms, &[]), "no engine, nothing to tell by");
        assert!(super::drop_gone(&mut arms, &strips));
        assert_eq!(arms, [("a".to_owned(), None)]);
        assert!(!super::drop_gone(&mut arms, &strips));
    }

    use super::unroute;
    use serde_json::json;

    #[test]
    fn a_deleted_tracks_arm_keeps_its_strip_on_a_new_track() {
        let mut arms = vec![("gtr".to_owned(), Some(json!(3))), ("mic".to_owned(), Some(json!(1)))];
        assert!(unroute(&mut arms, |t| *t == json!(1)));
        assert_eq!(arms, [("gtr".to_owned(), None), ("mic".to_owned(), Some(json!(1)))]);
        assert!(!unroute(&mut arms, |t| *t == json!(1)));
    }
}

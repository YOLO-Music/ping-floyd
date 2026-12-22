//! Recording in the jam room (#1028): the arms (a strip onto a new track from the bar's R, or onto a track from its
//! R), Click, Count-in and Punch, and a take: the room's record lock first, then the engine arms a FLAC per strip,
//! counts in or pre-rolls, records, and writes `<file>.done`, which lands it (`JamCmd::TakeDone`) and frees the lock.
//! Where and how it starts and lands is pf-core's `jam::record`.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, Focusable, IntoElement, Length, Role, StatefulInteractiveElement,
    Styled, Window, div, prelude::*, rgb,
};
use pf_core::jam::files::{dry_file, take_file};
use pf_core::jam::pass::Span;
use pf_core::jam::record::{self, Transport};
use pf_core::jam::state::JamCmd;
use pf_core::jam::take::Sidecar;
use pf_core::{MixerCommand, StripVm};
use pf_engine::{DeviceState, JamArmTake, JamTakeDone};
use serde_json::Value;

use super::keymap::{self, Do};
use super::model::Track;
use super::{JamView, btn, u};
use crate::mixer::meter::Meter;
use crate::palette::pal;
use crate::widgets::button::tool_btn;
use crate::widgets::{MenuItem, TextInput};

const REC: u32 = 0x00f3_8ba8;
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
    pub(super) click: bool,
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
    phase: Phase,
    /// When each armed strip was last heard and whether it says No signal; whether that's being listened for.
    heard: RefCell<BTreeMap<String, (Instant, bool)>>,
    /// Each armed strip's input meter (peak hold and clip lamp, as the mixer's).
    levels: RefCell<BTreeMap<String, Meter>>,
    /// + Track with an input, until our new track is confirmed.
    pub(super) arm_next: Option<ArmNext>,
    listening: Cell<bool>,
}

/// What `rec.json` in the jam folder keeps across launches: Click, Count-in, each song's arms and
/// each device's recording offset.
#[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Kept {
    pub(crate) click: bool,
    pub(crate) count_in: u32,
    /// Song id → its arms (strip key, the track's id or none for a new track).
    pub(crate) songs: BTreeMap<String, Vec<(String, Option<Value>)>>,
    #[serde(default)]
    pub(crate) offsets: BTreeMap<String, f64>,
    #[serde(default)]
    pub(crate) bt_said: bool,
    /// Follow the playhead is off (it starts on).
    #[serde(default)]
    pub(crate) follow_off: bool,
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

/// + Track with an input: the strip, the tracks there were, and when to give up (the room or we refused it).
pub(super) struct ArmNext {
    pub key: String,
    pub had: Vec<Value>,
    pub until: Instant,
}

/// Whether an arm's strip is no longer in the mixer (none while the engine has no strips to tell by).
fn any_gone(arms: &[(String, Option<Value>)], strips: &[(String, String)]) -> bool {
    !strips.is_empty() && arms.iter().any(|a| !strips.iter().any(|s| s.0 == a.0))
}

/// Takes out the arms whose strip the mixer no longer has: true when there were any.
fn drop_gone(arms: &mut Vec<(String, Option<Value>)>, strips: &[(String, String)]) -> bool {
    let n = arms.len();
    arms.retain(|a| strips.iter().any(|s| s.0 == a.0));
    arms.len() != n
}

/// A track head's recording parts: its R, what an armed input adds beside it, and "No signal".
pub(super) struct Arm {
    pub(super) r: gpui::AnyElement,
    pub(super) extras: Vec<gpui::AnyElement>,
    pub(super) quiet: Option<gpui::AnyElement>,
}

fn kept(dir: &std::path::Path) -> Kept {
    std::fs::read(dir.join("rec.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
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

    /// A song opened: Click, Count-in and its arms as they were last.
    pub(super) fn rec_load(&mut self, song: Option<&str>) {
        let Some(dir) = &self.dir else { return };
        let k = kept(dir);
        self.rec.click = k.click;
        self.rec.count_in = k.count_in.min(2);
        self.rec.arms = song.and_then(|s| k.songs.get(s).cloned()).unwrap_or_default();
        self.rec.offsets = k.offsets;
        self.rec.offset_shown.take(); // the field shows what was kept
        self.rec.bt_said = k.bt_said;
        self.follow = !k.follow_off;
    }

    /// Keeps Click, Count-in and this song's arms for the next launch (written whole, then renamed).
    pub(super) fn rec_save(&self) {
        let (Some(dir), Some(song)) = (&self.dir, &self.song_id) else {
            return;
        };
        let mut k = kept(dir);
        k.click = self.rec.click;
        k.count_in = self.rec.count_in;
        k.offsets.clone_from(&self.rec.offsets);
        k.bt_said = self.rec.bt_said;
        k.follow_off = !self.follow;
        if self.rec.arms.is_empty() {
            k.songs.remove(song);
        } else {
            k.songs.insert(song.clone(), self.rec.arms.clone());
        }
        let tmp = dir.join("rec.json.tmp");
        let ok = serde_json::to_vec(&k)
            .ok()
            .and_then(|b| std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&tmp, b)).ok())
            .and_then(|()| std::fs::rename(&tmp, dir.join("rec.json")).ok());
        if ok.is_none() {
            tracing::warn!("couldn't keep the jam room's arms");
        }
    }

    /// A track is being recorded on (someone's lock holds it, or the whole song).
    pub(super) fn track_recording(&self, t: &Track) -> bool {
        self.vm.open.as_ref().is_some_and(|o| {
            o.locks
                .iter()
                .any(|l| l.tracks.as_ref().is_none_or(|ts| ts.contains(&t.id)))
        })
    }

    /// The track + Track asked for with an input is the room's now: armed with it. Ours only (a friend's added at the
    /// same moment is theirs), and only once nothing of ours is on the way (a guessed id can change).
    pub(super) fn arm_new(&mut self, v: &pf_core::jam::vm::JamVm) {
        let Some(next) = &self.rec.arm_next else { return };
        if Instant::now() > next.until {
            self.rec.arm_next = None;
            return;
        }
        let (Some(s), Some(o)) = (&self.song, &v.open) else {
            return;
        };
        let new = |t: &&Track| !t.instrument && t.by == v.me && !next.had.contains(&t.id);
        let Some(id) = (o.pending == 0)
            .then(|| s.tracks.iter().find(new))
            .flatten()
            .map(|t| t.id.clone())
        else {
            return;
        };
        let key = next.key.clone();
        self.rec.arm_next = None;
        self.drop_dead_arms();
        self.rec.arms.retain(|a| a.0 != key);
        self.rec.arms.push((key, Some(id)));
        self.rec_save();
    }

    /// An arm choice by hand: arms on strips that are gone go with it (until then Record refuses, and says so).
    pub(super) fn drop_dead_arms(&mut self) -> bool {
        let strips = self.player.strips();
        !strips.is_empty() && drop_gone(&mut self.rec.arms, &strips)
    }

    #[cfg(test)]
    pub(super) fn wait_for_lock(&mut self) {
        self.rec.phase = Phase::Locking(Instant::now());
    }

    /// A strip's R in the bar: arm it onto a new track, or disarm it.
    pub(super) fn press_arm(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.rec.busy() {
            // Record asked for this press after a lost input: it must not turn this one off
            let lost = self.drop_dead_arms();
            if !self.rec.arms.iter().any(|a| a.0 == key) {
                self.rec.arms.push((key.to_owned(), None));
            } else if !lost {
                self.rec.arms.retain(|a| a.0 != key);
            }
            self.rec_save();
        }
        cx.notify();
    }

    /// The strip armed onto track `id`, while the mixer still has it (else its R is not lit).
    pub(super) fn armed_here(&self, id: &Value) -> Option<String> {
        let strips = self.player.strips();
        (self.rec.arms.iter())
            .find(|a| a.1.as_ref() == Some(id) && strips.iter().any(|s| s.0 == a.0))
            .map(|a| a.0.clone())
    }

    /// An arm on a track the song no longer has moves to a new track: its strip stays the one that records.
    pub(super) fn prune_arms(&mut self) {
        let Some(s) = self.song.clone() else { return };
        if unroute(&mut self.rec.arms, |t| s.tracks.iter().any(|k| &k.id == t)) {
            self.rec_save();
        }
    }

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
        if let Some(no) = cant_record(self.player.device_state()) {
            return say(self, no);
        }
        if self.read_only() {
            return say(self, "Offline: recording waits for the room.");
        }
        let (Some(src), Some(_)) = (self.src.clone(), &self.dir) else {
            return;
        };
        if self.mix.on {
            self.set_mix(false, cx); // a take is recorded against the song as everyone hears it: back to Jam
        }
        // an armed input that isn't there any more: say so, never record another in its place
        let strips = self.player.strips();
        if any_gone(&self.rec.arms, &strips) {
            return say(
                self,
                "An input you armed is no longer in the mixer: nothing was recorded. Press R on the one to record.",
            );
        }
        if self.armed().is_empty() {
            // nothing armed: the first Low latency strip (what you hear is what you record), else the first, onto a
            // new track (today's default arm)
            let Some(key) = self.player.default_strip() else {
                return say(self, "Add an input in the mixer to record.");
            };
            self.rec.arms = vec![(key, None)];
        }
        let routes: Vec<Option<Value>> = self.armed().into_iter().map(|a| a.2).collect();
        if routes.is_empty() {
            // whatever the cause: a take with no file must never roll
            return say(
                self,
                "No input could be armed: nothing was recorded. Press R on an input.",
            );
        }
        let locks = self.vm.open.as_ref().map_or_else(Vec::new, |o| o.locks.clone());
        if let Some(no) = record::refusal(&src, &routes, &locks) {
            return say(self, &no);
        }
        self.status = None;
        self.rec.lost = false;
        self.bt_hint();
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

    /// Bluetooth adds 100–300 ms the system often doesn't report (today's #534): said once, on Record with a
    /// Bluetooth-looking mic or output.
    fn bt_hint(&mut self) {
        let Some(vm) = self.player.mixer_vms().map(|v| v.borrow().clone()) else {
            return;
        };
        let picked = vm.devices.iter().chain(&vm.output_devices).filter(|d| d.picked);
        if self.rec.bt_said || !picked.into_iter().any(|d| bluetooth(&d.name)) {
            return;
        }
        self.rec.bt_said = true;
        self.rec_save();
        self.status = Some(
            "Bluetooth adds delay: use wired headphones or Low latency for recording. How to record: \
             github.com/YOLO-Music/ping-floyd#how-to-record"
                .into(),
        );
    }

    /// The lock is ours: arm, then record from the record point (counting in, pre-rolling, or where it plays).
    fn rec_begin(&mut self) -> Phase {
        let (Some(song), Some(dir)) = (self.song.clone(), self.dir.clone()) else {
            self.send(JamCmd::Unlock);
            return Phase::Idle;
        };
        if let Some(no) = cant_record(self.player.device_state()) {
            self.status = Some(no.into()); // it stopped while we waited for the lock
            self.send(JamCmd::Unlock);
            return Phase::Idle;
        }
        let span = |(start, end)| Span { start, end };
        let t = Transport {
            now: self.now(),
            playing: self.transport.playing(),
            bar: song.bar(),
            count_in: self.count_in(),
            snap: self.snap,
            cycle: self.loop_span().map(span),
            punch: self.rec.range.filter(|_| self.rec.punch).map(span),
        };
        let st = record::start(&t);
        tracing::info!(now = t.now, playing = t.playing, from = st.from, lead = st.lead, cut = ?st.cut.map(|c| (c.start, c.end)), "take starts");
        // the count-in and pre-roll click whether Click is on or not, up to the record point
        self.rec.click_until = st.cut.map(|c| c.start).filter(|p| st.restart && *p > st.from);
        if let Err(e) = std::fs::create_dir_all(dir.join("takes")) {
            self.status = Some(format!("Couldn't record: {e}"));
            self.send(JamCmd::Unlock);
            return Phase::Idle;
        }
        #[allow(clippy::cast_possible_truncation)] // samples
        let start = st.cut.map_or(t.now, |c| c.start).round() as i64;
        let takes = self.rec_arm(&song.id, &dir, start, st.cut, &[]);
        // the engine ends a punch by itself, its strips' latency past the punch-out (#1120)
        let until = record::punch_out(t.punch, t.cycle);
        self.record_from(st, t.playing, until);
        Phase::Recording {
            takes,
            until,
            cut: st.cut,
        }
    }

    /// Asks the engine to record, restarting the song where the take needs it. A song already playing restarts before
    /// the Record: a block between the two would tap from the old playhead. Stopped, the Record goes first, so the take
    /// has its first frame.
    fn record_from(&mut self, st: record::Start, playing: bool, until: Option<f64>) {
        let from = st.cut.map(|c| c.start);
        if !playing {
            self.player.record(true, until, from);
        }
        if st.restart {
            self.player.cycle(self.loop_span());
            self.transport.pos = st.from;
            self.transport.play(Instant::now(), f64::INFINITY);
            self.player.play_lead(st.from, st.lead);
            self.head_was = None;
        }
        if playing {
            self.player.record(true, until, from);
        }
    }

    /// Arms the armed strips, each into a new take (and its dry copy where that's on), whose sidecars go to the room;
    /// `after`: each strip's take before these (a device reopen cut it), whose new track they join.
    fn rec_arm(
        &mut self,
        song: &str,
        dir: &std::path::Path,
        start: i64,
        cut: Option<Span>,
        after: &[(String, String)],
    ) -> Vec<Take> {
        let (mut takes, mut arm) = (Vec::new(), Vec::new());
        for (strip, key, track) in self.armed() {
            let join = (track.is_none())
                .then(|| after.iter().find(|a| a.0 == key).map(|a| a.1.clone()))
                .flatten();
            let id = record::take_id();
            let Some(path) = take_file(dir, &id, "flac") else {
                continue;
            };
            let dry = (self
                .player
                .strip_vm(&key)
                .is_some_and(|(_, v)| v.record_dry == Some(true)))
            .then(|| dry_file(dir, &id, "flac"))
            .flatten()
            .filter(|d| d.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()));
            self.send(JamCmd::TakeArmed(Sidecar {
                id: id.clone(),
                room: String::new(),
                song: song.to_owned(),
                track: track.unwrap_or(Value::Null),
                start,
                punch: cut,
                strip: key.clone(),
                ext: "flac".into(),
                dry: dry.as_ref().map(|_| id.clone()),
                passes: Vec::new(),
                done: false,
                offline: false,
                join,
            }));
            arm.push(JamArmTake {
                strip,
                path: path.clone(),
                dry: false,
            });
            if let Some(d) = dry {
                arm.push(JamArmTake {
                    strip,
                    path: d.clone(),
                    dry: true,
                });
                takes.push(Take {
                    id: id.clone(),
                    key: key.clone(),
                    path: d,
                    done: false,
                    dry: true,
                });
            }
            takes.push(Take {
                id,
                key,
                path,
                done: false,
                dry: false,
            });
        }
        let ms = self.player.device().and_then(|d| self.rec.offsets.get(&d).copied());
        self.player.arm(arm, ms.unwrap_or(0.0) * 48.0);
        takes
    }

    /// The offset field changed: kept for this device once it reads as a number (a lone "-" doesn't yet; empty is
    /// none). Past ±1000 the field shows the limit it keeps.
    fn rec_offset(&mut self, text: &str) {
        let text = text.trim();
        let typed = if text.is_empty() { Ok(0.0) } else { text.parse::<f64>() };
        let (Some(dev), Ok(typed)) = (self.player.device(), typed) else {
            return;
        };
        let ms = if typed.is_finite() {
            typed.clamp(-OFFSET_MAX, OFFSET_MAX)
        } else {
            0.0
        };
        if ms != typed {
            self.rec.offset_shown.take(); // the next render writes what's kept
        }
        if ms == 0.0 {
            self.rec.offsets.remove(&dev);
        } else {
            self.rec.offsets.insert(dev, ms);
        }
        self.rec_save();
    }

    /// Stop was pressed while recording: the engine's stop ends the take, its files close.
    pub(super) fn rec_stopped(&mut self) {
        match std::mem::take(&mut self.rec.phase) {
            Phase::Recording { takes, .. } => {
                self.rec.phase = Phase::Stopping {
                    takes,
                    since: Instant::now(),
                };
            }
            // a lock granted late would hold the tracks and keep us muted in voice
            Phase::Locking(_) => self.send(JamCmd::Unlock),
            // already saving (the song is closing): the tick still lands it and unlocks
            p => self.rec.phase = p,
        }
    }

    /// The engine died and comes back stopped (#1245's leftovers), or a take's device went: the transport stops where
    /// it was, as today's, and a take under way ends with what reached the disk (its `.done`) and lands.
    pub(super) fn engine_check(&mut self) {
        let recording = matches!(self.rec.phase, Phase::Recording { .. });
        let died = self.player.engine_died();
        // a play for everyone goes on with the others, unheard here
        let theirs = !died && !recording && self.vm.together.play.as_ref().is_some_and(|p| p.joined);
        if theirs {
            if self.transport.playing() {
                self.status = unheard(self.player.device_state(), self.status.take());
            }
            return;
        }
        let Some(why) = cut_off(died, recording, self.player.device_state()) else {
            return;
        };
        if self.transport.playing() {
            let at = self.now();
            self.transport.stop(Instant::now(), self.loop_span());
            self.transport.pos = at;
            self.player.stop(); // the engine doesn't play on by itself once a device opens
            self.status = Some(why.into());
        }
        if recording {
            self.player.stop(); // the engine doesn't play on by itself once a device opens
            self.status = Some(why.into());
            self.rec.lost = true;
            self.rec_stopped();
        }
    }

    /// Lands each take whose `<file>.done` the engine wrote (a dry copy only says if it failed).
    fn rec_landed(&mut self, takes: &mut [Take]) {
        for t in takes.iter_mut().filter(|t| !t.done) {
            let mut f = t.path.clone().into_os_string();
            f.push(".done");
            let Ok(b) = std::fs::read(&f) else { continue };
            t.done = true;
            let _ = std::fs::remove_file(&f);
            match serde_json::from_slice::<JamTakeDone>(&b) {
                Ok(d) => {
                    tracing::info!(at = d.at, head = d.head, frames = d.frames, latency = d.latency, cycle = ?d.cycle, dropped = d.dropped, "take landed");
                    if let Some(e) = &d.error {
                        let what = if t.dry { "A take's dry copy" } else { "A take" };
                        self.status = Some(format!("{what} couldn't be saved: {e}"));
                        self.rec.lost = true;
                    } else if d.moved >= 48.0 && !self.rec.lost {
                        self.status = Some(format!(
                            "Your headphones changed while recording: from there on, this take is up to {:.0} ms out of time.",
                            d.moved / 48.0
                        ));
                    }
                    if t.dry {
                        continue;
                    }
                    #[allow(clippy::cast_precision_loss)] // samples
                    let passes = record::passes(d.at as f64, d.head as f64, d.frames as f64, d.latency, d.cycle);
                    self.send(JamCmd::TakeDone {
                        id: t.id.clone(),
                        passes,
                    });
                }
                Err(e) => {
                    self.status = Some(format!("A take couldn't be read back: {e}"));
                    self.rec.lost = true;
                }
            }
        }
    }

    /// Every 50 ms while a take is under way; false once it's over.
    fn rec_tick(&mut self, cx: &mut Context<Self>) -> bool {
        self.engine_check();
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
            // the engine ended the take by itself: at the punch-out (it lands, playing goes on), or at a device close
            // or an engine restart before it
            Phase::Recording { mut takes, until, cut } => {
                self.rec_landed(&mut takes);
                let ended = !takes.is_empty() && takes.iter().all(|t| t.done);
                let next = next(
                    ended,
                    self.transport.playing(),
                    self.player.goes_on(),
                    until,
                    self.now(),
                );
                match (next, self.song.clone(), self.dir.clone()) {
                    (Next::GoOn, Some(song), Some(dir)) => {
                        // a strip's pieces onto a new track all land on the one its first made
                        let after: Vec<(String, String)> = takes
                            .iter()
                            .filter(|t| !t.dry)
                            .map(|t| (t.key.clone(), t.id.clone()))
                            .collect();
                        #[allow(clippy::cast_possible_truncation)] // samples
                        let start = self.now().round() as i64;
                        let takes = self.rec_arm(&song.id, &dir, start, until.and(cut), &after);
                        self.player.record(true, until, until.and(cut).map(|c| c.start));
                        Phase::Recording { takes, until, cut }
                    }
                    (Next::Over, ..) => {
                        self.send(JamCmd::Unlock);
                        Phase::Idle
                    }
                    _ => Phase::Recording { takes, until, cut },
                }
            }
            Phase::Stopping { mut takes, since } => {
                self.rec_landed(&mut takes);
                if takes.iter().all(|t| t.done) || since.elapsed() > DONE_WAIT {
                    if !takes.iter().all(|t| t.done) {
                        self.status = Some("A take didn't finish: the audio engine stopped answering.".into());
                        self.rec.lost = true;
                    }
                    self.send(JamCmd::Unlock);
                    Phase::Idle
                } else {
                    Phase::Stopping { takes, since }
                }
            }
            p @ Phase::Locking(_) => p,
        };
        let going = !matches!(phase, Phase::Idle);
        // the mixer holds a Shared/exclusive switch (a device reopen) until the take ends
        self.player.mixer(pf_core::MixerCommand::Taking(matches!(
            phase,
            Phase::Recording { .. } | Phase::Stopping { .. }
        )));
        self.rec.phase = phase;
        if !going && let Some(id) = self.rec.then_open.take().filter(|_| !self.rec.lost) {
            self.open_asked(&id, cx);
        }
        cx.notify();
        going
    }

    pub(super) fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        self.follow = !self.follow;
        self.rec_save();
        cx.notify();
    }

    fn set_count_in(&mut self, bars: u32, cx: &mut Context<Self>) {
        if self.song_count_in().is_some() {
            self.status = Some("The song sets the count-in (Song settings).".into());
            cx.notify();
            return;
        }
        self.rec.count_in = bars;
        self.rec_save();
        cx.notify();
    }

    /// Count-in as Song settings shows it: none, one or two bars.
    pub(super) fn count_in_choice(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut row = div().flex().items_center().gap_1().child("Count-in");
        for (n, label, tip) in [
            (0, "Off", "No count-in"),
            (1, "1 bar", "One bar counted in"),
            (2, "2 bars", "Two bars counted in"),
        ] {
            row = row.child(
                crate::widgets::lamp::lamp(
                    ("jam-set-count", n as usize),
                    tip.to_owned(),
                    label,
                    self.rec.count_in == n,
                    REC,
                )
                .flex_none()
                .h(gpui::rems(22. / 16.))
                .px_2()
                .on_click(cx.listener(move |s, _, _, cx| s.set_count_in(n, cx))),
            );
        }
        row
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

    /// Opens the click menu on its recording Offset field.
    pub(super) fn open_offset(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.bars.is_none() {
            self.toggle_bars(w, cx); // the field is in the click menu
        }
        let me = cx.weak_entity();
        w.on_next_frame(move |w, _| {
            w.on_next_frame(move |w, cx| {
                let f = me.upgrade().and_then(|m| m.read(cx).rec.offset_field.get().cloned());
                if let Some(f) = f {
                    w.focus(&f.read(cx).focus_handle(cx), cx);
                }
            });
        });
    }

    /// The bar's record controls, in order: Record, Click, Count-in, Punch, then one arm per mixer strip.
    #[allow(clippy::too_many_lines)] // the bar's record controls, one after another
    pub(super) fn render_rec(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let tip = match self.rec.phase {
            Phase::Idle => keymap::tip(cx, "Record the armed inputs", Do::Record),
            Phase::Locking(_) => "Waiting for the room's record lock: click to give up".into(),
            Phase::Recording { .. } => {
                let keys: Vec<String> = [Do::Record, Do::Play]
                    .map(|d| keymap::hint(cx, d))
                    .into_iter()
                    .filter(|k| !k.is_empty())
                    .collect();
                match keys.join(" or ") {
                    k if k.is_empty() => "Stop recording".into(),
                    k => format!("Stop recording ({k})"),
                }
            }
            Phase::Stopping { .. } => "Saving the take".into(),
        };
        let on = self.rec.busy();
        let mut out = vec![
            tool_btn("jam-rec", "circle", &tip, on, REC)
                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                .on_click(cx.listener(|s, _, _, cx| s.record(cx)))
                .into_any_element(),
            tool_btn("jam-click", "metronome", "The metronome", self.rec.click, REC)
                .aria_toggled(if self.rec.click {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .on_click(cx.listener(|s, _, _, cx| s.toggle_metronome(cx)))
                .into_any_element(),
        ];
        let n = self.count_in();
        out.push(
            tool_btn(
                "jam-count-in",
                "timer",
                "Bars counted in before a take (none, 1, 2)",
                n > 0,
                REC,
            )
            .relative()
            .when(n > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .right(gpui::px(1.))
                        .bottom(gpui::px(0.))
                        .text_size(gpui::px(9.))
                        .child(n.to_string()),
                )
            })
            .on_click(cx.listener(|s, _, _, cx| s.set_count_in((s.count_in() + 1) % 3, cx)))
            .into_any_element(),
        );
        out.push(
            tool_btn(
                "jam-punch",
                "arrow-right-to-line",
                "Punch: record only inside the red punch brace under the cycle's, after a bar of pre-roll",
                self.rec.punch,
                REC,
            )
            .aria_toggled(if self.rec.punch {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .on_click(cx.listener(|s, _, _, cx| {
                s.rec.punch = !s.rec.punch;
                s.punch_default();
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
                super::chip(
                    ("jam-arm", i),
                    format!("Arm {name} to record onto a new track"),
                    on,
                    REC,
                    26.,
                )
                .child(text)
                .on_click(cx.listener(move |s, _, _, cx| s.press_arm(&k, cx)))
                .into_any_element(),
            );
        }
        out
    }

    /// The recording offset of the device the strips run on (today's ⚙ field), in the click menu.
    pub(super) fn render_offset(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let dev = self.player.device()?;
        let field = (self.rec.offset_field)
            .get_or_init(|| {
                let me = cx.weak_entity();
                cx.new(|cx| {
                    TextInput::new("Recording offset in milliseconds: more moves takes earlier", "0", cx).on_change(
                        move |text, _, cx| {
                            me.update(cx, |s, cx| {
                                s.rec_offset(text);
                                cx.notify();
                            })
                            .ok();
                        },
                    )
                })
            })
            .clone();
        if self.rec.offset_shown.borrow().as_deref() != Some(&dev) {
            let ms = self.rec.offsets.get(&dev).copied().unwrap_or(0.0);
            field.update(cx, |f, cx| f.set_text(&ms.to_string(), cx));
            self.rec.offset_shown.replace(Some(dev));
        }
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .text_size(gpui::px(11.))
                .child("Offset")
                .child(div().w(gpui::px(44.)).child(field))
                .child("ms")
                .into_any_element(),
        )
    }

    /// An armed track's input, on its name line: the strip's colour, name and input meter (green, amber, red, a peak
    /// line, a clip lamp).
    pub(super) fn track_input(&self, t: &Track) -> Option<gpui::Div> {
        let key = &self.rec.arms.iter().find(|a| a.1.as_ref() == Some(&t.id))?.0;
        let (_, v) = self.player.strip_vm(key)?;
        let name = self.player.strips().into_iter().find(|s| &s.0 == key)?.1;
        let hue = u32::from_str_radix(v.color.trim_start_matches('#'), 16).unwrap_or(0x0089_b4fa);
        let m = self.rec.levels.borrow().get(key).cloned().unwrap_or_default();
        let bar = crate::mixer::look::meter(
            gpui::SharedString::from(format!("jam-in-meter-{}", t.id)),
            format!("{name} input level"),
            m.now_db,
            m.held_db,
            m.clipping(Instant::now()),
            0.0,
            10.0,
            0.0,
        )
        .h(u(16.))
        .min_h(u(0.));
        Some(
            div()
                .flex()
                .flex_none()
                .max_w(u(100.))
                .items_center()
                .gap(u(3.))
                .text_size(u(11.))
                .child(div().flex_none().size(u(7.)).rounded_full().bg(rgb(hue)))
                .child(div().min_w(u(0.)).truncate().child(name))
                .child(bar),
        )
    }

    /// An armed Low latency input's rack, from the song (it works during a take): each plug-in opens, bypasses or
    /// goes; an empty slot takes one.
    fn rack_button(
        &self,
        key: &str,
        track: &str,
        i: usize,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let (_, v) = self.player.strip_vm(key).filter(|(_, s)| s.low_latency)?;
        let key = key.to_owned();
        let title = format!("{}'s rack", v.name);
        Some(
            btn(("jam-rack", i), "Rack", &format!("{title} on {track}"))
                .text_size(u(11.))
                .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
                    let items = s.rack_items(&key, cx);
                    s.open_menu(title.clone(), e.position(), items, w, cx);
                })),
        )
    }

    /// A track's R (#1102, today's menu): "Record <strip> here" for each of the mixer's strips, ticked on the one
    /// armed here, and Don't record here. Not on an instrument track.
    #[allow(clippy::too_many_lines)] // one R: its menu, its warnings
    pub(super) fn track_arm(&self, t: &Track, i: usize, h: Length, cx: &mut Context<Self>) -> Option<Arm> {
        if t.instrument || self.read_only() {
            return None;
        }
        let strips = self.player.strips();
        let here = self.armed_here(&t.id);
        let (id, track) = (t.id.clone(), t.name.clone());
        // armed: a strip that isn't Low latency gets the amber ! (not mid-take: its fix waits for it), a silent one
        // says No signal
        let late = (here.as_ref())
            .filter(|_| !self.rec.busy())
            .and_then(|k| self.player.strip_vm(k))
            .and_then(|(_, s)| late_why(&s).map(|why| (why, s)));
        let quiet = here.as_ref().and_then(|k| {
            let n = strips.iter().find(|s| &s.0 == k)?.1.clone();
            self.rec_quiet(k, cx).then_some(n)
        });
        let r = crate::widgets::lamp::lamp(
            ("jam-track-arm", i),
            format!("Record on {track}…"),
            "R",
            here.is_some(),
            REC,
        )
        .flex_none()
        .w(u(24.))
        .h(h) // as tall as the M and S beside it
        .on_click(cx.listener(move |s, e: &gpui::ClickEvent, w, cx| {
            if s.rec.busy() {
                s.status = Some("The arms wait for the take.".into());
                return cx.notify();
            }
            let me = cx.weak_entity();
            let id2 = id.clone();
            let arm = move |key: Option<String>| {
                let (me, id) = (me.clone(), id2.clone());
                move |_: &mut Window, cx: &mut gpui::App| {
                    me.update(cx, |s, cx| {
                        s.drop_dead_arms();
                        s.rec.arms.retain(|a| a.1.as_ref() != Some(&id));
                        if let Some(k) = &key {
                            // one strip records onto one place
                            s.rec.arms.retain(|a| &a.0 != k);
                            s.rec.arms.push((k.clone(), Some(id.clone())));
                        }
                        s.rec_save();
                        cx.notify();
                    })
                    .ok();
                }
            };
            let mut items: Vec<MenuItem> = s
                .player
                .strips()
                .into_iter()
                .map(|(k, n)| {
                    let on = s.rec.arms.iter().any(|a| a.0 == k && a.1.as_ref() == Some(&id));
                    MenuItem::new(format!("Record {n} here"), arm(Some(k))).checked(on)
                })
                .collect();
            if items.is_empty() {
                items.push(MenuItem::new("Add an input in the mixer to record", |_, _| {}));
            }
            // today's Record a dry copy (#1121): the strip's input before its rack too, to re-amp later
            // (the strip's own setting, as its DRY chip in the mixer)
            if let Some((strip, on)) = s.dry_of(&id) {
                let me = cx.weak_entity();
                items.push(
                    MenuItem::new("Record a dry copy too (re-amp later)", move |_, cx| {
                        me.update(cx, |s, _| s.player.mixer(MixerCommand::RecordDry { strip, on: !on }))
                            .ok();
                    })
                    .checked(on),
                );
            }
            items.push(MenuItem::new("Don't record here", arm(None)));
            s.open_menu(format!("Record on {track}"), e.position(), items, w, cx);
        }));
        let bang = late.map(|(why, s)| late_bang(&t.name, i, why, &s, cx));
        let rack = here.as_ref().and_then(|k| self.rack_button(k, &t.name, i, cx));
        // today's tiny DRY tag (#639): armed here, and its strip also records a dry copy
        let dry = (here.as_ref())
            .and_then(|k| self.player.strip_vm(k))
            .filter(|(_, v)| v.record_dry == Some(true))
            .map(|(_, v)| {
                let n = v.name;
                div()
                    .id(("jam-dry-tag", i))
                    .aria_label(format!("{n} also records a dry copy"))
                    .px(u(3.))
                    .rounded(u(3.))
                    .text_size(u(9.))
                    .text_color(rgb(pal().positive))
                    .border_1()
                    .border_color(rgb(pal().positive))
                    .child("DRY")
            });
        let quiet = quiet.map(|n| {
            div()
                .id(("jam-no-signal", i))
                .role(Role::Status)
                .aria_label(format!(
                    "Nothing from {n} for 3 s: check its input and fader in the Mixer"
                ))
                .flex_none()
                .text_size(u(11.))
                .text_color(rgb(pal().caution))
                .child("No signal")
                .into_any_element()
        });
        let extras = [
            bang.map(IntoElement::into_any_element),
            rack.map(IntoElement::into_any_element),
            dry.map(IntoElement::into_any_element),
        ];
        Some(Arm {
            r: r.into_any_element(),
            extras: extras.into_iter().flatten().collect(),
            quiet,
        })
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
            self.player.click(self.rec.click || counting, s.bpm, beats);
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
/// A Bluetooth-looking device name (today's native-pick `BLUETOOTH`).
fn bluetooth(name: &str) -> bool {
    let n = name.to_lowercase();
    ["bluetooth", "airpods", "hands-free", "handsfree", "(bt)"]
        .iter()
        .any(|w| n.contains(w))
        || n.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with("buds"))
}

/// The amber ! by an armed R whose strip isn't Low latency (today's #645): a click says why in the status line
/// and offers the fix, Low latency on, else the recording Offset.
fn late_bang(track: &str, i: usize, why: String, s: &StripVm, cx: &mut Context<JamView>) -> gpui::Stateful<gpui::Div> {
    let (strip, can) = (s.id, s.can_low_latency);
    btn(("jam-late", i), "Latency", &format!("Timing warning for {track}"))
        .flex_none()
        .py_0()
        .text_size(u(11.))
        .text_color(rgb(crate::mixer::look::ink(crate::palette::AMBER)))
        .tooltip(crate::views::people::tip(why.clone()))
        .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
            s.status = Some(why.clone());
            let me = cx.weak_entity();
            let fix = if can {
                MenuItem::new("Turn on Low latency", move |_, cx| {
                    me.update(cx, |s, _| s.player.mixer(MixerCommand::LowLatency { strip, on: true }))
                        .ok();
                })
            } else {
                MenuItem::new("Set recording offset", move |w, cx| {
                    me.update(cx, |s, cx| s.open_offset(w, cx)).ok();
                })
            };
            s.open_menu("Timing warning", e.position(), vec![fix], w, cx);
            cx.notify();
        }))
}

/// Why an armed strip's takes may be late, when it isn't Low latency (today's `lateWhy`).
fn late_why(s: &StripVm) -> Option<String> {
    let n = &s.name;
    (!s.low_latency).then(|| {
        if s.can_low_latency {
            format!("{n} isn't Low latency: you'll hear yourself late, and takes may land a few ms off. Turn on Low latency in the mixer for tight takes.")
        } else {
            format!("{n} isn't Low latency: if its takes sound early or late, set the recording Offset.")
        }
    })
}

/// Arms whose track isn't `there` record onto a new one; whether any did.
fn unroute(arms: &mut [(String, Option<Value>)], there: impl Fn(&Value) -> bool) -> bool {
    let gone = arms.iter_mut().filter(|a| a.1.as_ref().is_some_and(|t| !there(t)));
    gone.map(|a| a.1 = None).count() > 0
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

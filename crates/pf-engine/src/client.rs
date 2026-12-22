//! The app's side: starts `pf-engine`, keeps the state it was sent (the app is the source of truth, plus the
//! plug-in states the engine reports), and supervises it (ADR-024): on a crash or a hang it restarts it and
//! sends that state again, gives up after more than 3 in a minute (as `native-host.ts` does with pf-host), and
//! bypasses a plug-in that was running or loading at two crashes in a minute. A device that goes (unplugged,
//! its rate moved) stays closed until the app opens it again; a restart doesn't reopen it. Audio and meters come
//! through shared memory; the engine's events come on a pipe of their own, and its stdout and stderr (plug-ins
//! print) go to a capped log.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pf_audio::{Level, MAX_STRIPS};
use pf_plugins::PluginState;

use crate::Error;
use crate::host::set_state;
use crate::os::{self, Job, Mapping};
use crate::shm::{DEVICE_CLOSED, DEVICE_OPENING, DEVICE_RUNNING, FRIENDS, Ring, Shared};
use crate::voices::Voices;
use crate::wire::{self, EngineEvent, LIVE_PLUGINS, LivePlugins, MAX_MESSAGE, Request, StripSpec};

/// Crashes this close together count toward giving up and toward blaming a plug-in.
const WINDOW: Duration = Duration::from_secs(60);
/// More crashes than this in [`WINDOW`]: give up and say so.
const MAX_CRASHES: usize = 3;
/// A pause before each restart, so a device that fails at once doesn't spin.
const RESTART_DELAY: Duration = Duration::from_millis(200);
/// How long a quitting engine gets to close its device before it's killed.
const QUIT_GRACE: Duration = Duration::from_secs(1);
/// How often the supervisor looks at the process.
const POLL: Duration = Duration::from_millis(20);
/// A main thread that stops beating this long is hung (a plug-in deadlocked), and so is an audio thread stuck
/// this long inside a plug-in.
const HANG: Duration = Duration::from_secs(2);
/// The same while it loads a plug-in (an amp sim takes seconds), opens a device or starts up.
const SLOW_HANG: Duration = Duration::from_secs(20);
/// The engine's stdout and stderr kept in `engine.log`, per app run.
const LOG_MAX: u64 = 1 << 20;
/// The file naming the shared block in use, so the next start can remove one a crashed app left (Mac).
const SHM_NAME: &str = "engine-shm";
/// The most rebounces kept for an engine that isn't up (#1291): past it the oldest is dropped.
const MAX_RENDERS: usize = 32;

/// How to start the engine.
#[derive(Clone, Debug)]
pub struct Config {
    /// The `pf-engine` binary: beside the app's on Windows, in the bundle's `Contents/MacOS` on Mac.
    pub exe: PathBuf,
    /// Where the engine keeps `last-plugins.json`, and the client `engine.log`.
    pub state_dir: PathBuf,
    /// More arguments (tests pass `--test-inserts`).
    pub args: Vec<String>,
}

/// What the client tells the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// From the engine; also a request the client refused (`Failed` with `what: "request"`: too big to send, or
    /// past 16 strips).
    Engine(EngineEvent),
    /// The engine stopped by itself or hung; it's being restarted.
    Restarting,
    /// It's back, with the full state sent again.
    Restarted,
    /// A plug-in was running or loading at two crashes in a minute, so its slot was bypassed (and isn't loaded).
    /// The UI names it and offers to turn it back on with [`Request::Bypass`] `on: false`.
    Bypassed {
        /// The strip.
        strip: usize,
        /// The slot.
        slot: usize,
        /// The plug-in's name.
        name: String,
        /// Its uid, so a notice landing after the slot changed marks nothing.
        uid: String,
    },
    /// It crashed more than 3 times in a minute; it stays stopped until the app sends [`Request::Open`] again.
    GaveUp,
    /// The process couldn't be started; an [`Request::Open`] tries again.
    SpawnFailed(String),
}

/// What the engine has been told, sent again in full after a restart.
#[derive(Clone, Debug, Default)]
struct State {
    /// The last `Devices`: the app asks at launch, before the first engine's pipe is there.
    list: Option<Request>,
    /// The open asked last (`Open` or `OpenInput`); `None` once closed or gone.
    device: Option<Request>,
    strips: Vec<StripSpec>,
    monitor: Option<(bool, usize)>,
    protect: Option<bool>,
    direct: Option<bool>,
    track_send: Option<bool>,
    song_out: Option<f32>,
    /// The jam room's last `JamSong` and `JamLoop` (the transport itself isn't resent: a restart stops it).
    jam_song: Option<Request>,
    jam_loop: Option<Request>,
    jam_click: Option<Request>,
    /// Each aux slot's source and the output elsewhere, as last sent.
    aux: [Option<wire::AuxSource>; crate::AUX],
    output: Option<wire::OutputSpec>,
    jam_group: Option<Request>,
    /// Take files armed that may still be open (their `<file>.rec` there): a dead engine's get their `.done` here.
    jam_takes: Vec<PathBuf>,
    /// The backing track's last `Backing` and `BackingSet` (sent paused after a restart).
    backing: Option<Request>,
    backing_set: Option<Request>,
}

struct Inner {
    state: State,
    /// The running engine's pipe, `None` between engines.
    stdin: Option<BufWriter<ChildStdin>>,
    /// The running engine's process id.
    pid: Option<u32>,
    quitting: bool,
    /// Set by an `Open` while the supervisor gave up: start again.
    revive: bool,
    /// The events pipe fell out of step: the engine is restarted.
    broken: bool,
    /// Rebounces sent to no engine (before the first is up, between restarts): the next one gets them (#1267).
    renders: Vec<Request>,
    /// Rebounces given to the running engine, while their `.run` mark is there: one that dies with them says why on
    /// disk, or the app waits for nothing.
    rendering: Vec<wire::JamRender>,
    /// Engines that ended by themselves (a crash, a hang) so far.
    ended: u32,
}

/// The running engine, from the app's side.
pub struct Client {
    program: Arc<(PathBuf, Vec<String>)>,
    inner: Arc<Mutex<Inner>>,
    shared: Arc<Mapping>,
    notices: Sender<Notice>,
    supervisor: Option<JoinHandle<()>>,
    call: Option<CallReader>,
    instrument: Option<CallReader>,
    played: Option<CallReader>,
    friends: Friends,
    voices: Voices,
}

/// The engine's device, as [`JamHandle::device`] reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceState {
    /// None is open: never asked for, closed, gone, or it wouldn't open.
    Closed,
    /// Asked for (or its driver reset), not running yet.
    Opening,
    /// It runs.
    Running,
}

/// The jam room's side of the engine: a cheap clone for the app's transport and playhead.
#[derive(Clone)]
pub struct JamHandle {
    inner: Arc<Mutex<Inner>>,
    shared: Arc<Mapping>,
    notices: Sender<Notice>,
    /// How the engine is started, for [`crate::Rack`]'s own.
    program: Arc<(PathBuf, Vec<String>)>,
}

/// Reads one of the engine's rings: the call bus or the instrument track (friends get them), or what its output
/// pair played (the echo reference). Interleaved stereo at 48 kHz, for the call's 10 ms frames (pf-rtc). One
/// reader each.
pub struct CallReader {
    shared: Arc<Mapping>,
    ring: fn(&Shared) -> &Ring,
}

/// Friends' received tracks: a slot each in shared memory, which the engine plays on the monitor pair at the
/// slot's gain. Cloned freely; slots are claimed one per track.
#[derive(Clone)]
pub struct Friends {
    shared: Arc<Mapping>,
    used: Arc<Mutex<[bool; FRIENDS]>>,
}

/// Writes one received track into its slot: interleaved stereo at 48 kHz. Dropping it silences and frees the slot.
pub struct FriendWriter {
    friends: Friends,
    slot: usize,
}

fn lock(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

/// [`Client::send`]'s body, shared with [`JamHandle`].
fn send(inner: &Mutex<Inner>, shared: &Shared, notices: &Sender<Notice>, request: &Request) {
    let refuse = |reason: String| {
        let at = match request {
            Request::Place { strip, slot, .. } => Some((*strip, *slot)),
            _ => None,
        };
        let _ = notices.send(Notice::Engine(EngineEvent::Failed {
            what: "request".into(),
            uid: None,
            at,
            reason,
        }));
    };
    let body = match wire::encode(request) {
        Ok(body) => body,
        Err(e) => return refuse(e.to_string()),
    };
    let mut g = lock(inner);
    if let Err(reason) = g.state.admits(request) {
        drop(g);
        return refuse(reason);
    }
    g.state.apply(request);
    if matches!(request, Request::Open { .. } | Request::OpenInput { .. }) {
        g.revive = true;
        shared.device.store(DEVICE_OPENING, Release); // from now, whatever the engine does before it
    }
    if let (Request::JamRender(r), Some(_)) = (request, &g.stdin) {
        crate::render::mark_handed(&r.out); // before the engine can take it up
    }
    if let Request::JamArm { takes, .. } = request {
        for t in takes {
            crate::jam::mark_armed(&t.path); // before the engine can open it
        }
    }
    // a dead pipe: the restart sends the state
    let sent = g
        .stdin
        .as_mut()
        .is_some_and(|stdin| wire::write_body(stdin, &body).is_ok());
    // a take is never recorded late: one no engine got ends here, or the app waits for its `.done` (#1281)
    if let (Request::JamArm { takes, .. }, false) = (request, sent) {
        for t in takes {
            crate::jam::recover(&t.path);
        }
    }
    // a render's end is told only on disk, so a lost one is waited for forever: the next engine gets it (#1267:
    // on Windows the engine's pipe comes after a request sent right after `Client::start`)
    if let Request::JamRender(r) = request {
        if sent {
            g.rendering
                .retain(|x| crate::render::run_path(&x.out).exists() || crate::render::started_path(&x.out).exists());
            g.rendering.push(r.clone());
        } else {
            wait_for_engine(&mut g, request.clone());
        }
    }
}

/// Keeps a rebounce for the next engine; past [`MAX_RENDERS`] the oldest is dropped, and says so on disk.
fn wait_for_engine(g: &mut Inner, request: Request) {
    if g.renders.len() >= MAX_RENDERS {
        eprintln!("engine client: {MAX_RENDERS} rebounces already wait for an engine; the oldest is dropped");
        if let Request::JamRender(r) = g.renders.remove(0) {
            crate::render::refuse(&r.out, "Too many rebounces waited for the engine.");
        }
    }
    g.renders.push(request);
}

/// The backing track as the engine plays it ([`Client::backing`]): samples at 48 kHz.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Backing {
    /// The playhead.
    pub pos: u64,
    /// Its length; 0 until it's loaded.
    pub len: u64,
    /// Plays now (its end stops it unless it loops).
    pub playing: bool,
    /// Being decoded.
    pub loading: bool,
    /// Its file wouldn't decode.
    pub failed: bool,
    /// Its peak (linear) since the last look.
    pub peak: f32,
}

impl JamHandle {
    /// Sends a request the way [`Client::send`] does (kept for a restart: the last `JamSong` and `JamLoop`).
    pub fn send(&self, request: &Request) {
        send(&self.inner, &self.shared, &self.notices, request);
    }

    /// The jam song's playhead (samples at 48 kHz, after the last block the engine played) and whether it plays.
    pub fn position(&self) -> (f64, bool) {
        let pos = self.shared.jam_pos.load(Relaxed) as f64;
        (pos, self.shared.jam_playing.load(Relaxed) != 0)
    }

    /// An engine is up to take requests: none between a crash and the restart, nor once the client gave up.
    pub fn running(&self) -> bool {
        lock(&self.inner).stdin.is_some()
    }

    /// Whether the engine's device runs: only then is a take recorded. `None`: no engine is up ([`Self::running`]).
    pub fn device(&self) -> Option<DeviceState> {
        let g = lock(&self.inner);
        g.stdin.as_ref()?;
        Some(match self.shared.device.load(Acquire) {
            DEVICE_RUNNING => DeviceState::Running,
            DEVICE_OPENING => DeviceState::Opening,
            _ => DeviceState::Closed,
        })
    }

    /// How many engines ended by themselves (a crash, a hang) so far. One that did took the transport with it: the
    /// next starts stopped. Counted before its takes' `.done` are written.
    pub fn ended(&self) -> u32 {
        lock(&self.inner).ended
    }

    /// Strip `strip`'s inserts as they are now, to run a file through ([`crate::Rack::render`]); `None` with none on.
    /// shortcut: a knob turned in a plug-in's own window counts from the engine's next look, up to 2 s later.
    pub fn rack(&self, strip: usize) -> Option<crate::Rack> {
        let slots: Vec<_> = (lock(&self.inner).state.strips.get(strip)?.slots.iter().flatten())
            .filter(|s| !s.bypass)
            .cloned()
            .collect();
        (!slots.is_empty()).then(|| crate::Rack::new(Arc::clone(&self.program), slots))
    }

    /// A strip's levels, as [`Client::strip_level`], for the jam Console's meters: from peaks of their own, so the
    /// Console and the mixer don't take each other's.
    pub fn strip_level(&self, strip: usize) -> Option<Level> {
        self.shared.meters.jam_strip(strip)
    }

    /// The jam song's peak after its own level ([`Request::SongOut`]) since the last read, linear (for one meter).
    pub fn song_peak(&self) -> f32 {
        self.shared.meters.song_peak()
    }

    /// A strip's RMS after its fader, its peaks left to the meters (the jam room's No signal).
    pub fn strip_rms(&self, strip: usize) -> Option<f32> {
        self.shared.meters.strip_rms(strip)
    }
}

impl Client {
    /// Makes the shared memory and starts the engine. Notices arrive on the receiver.
    pub fn start(config: Config) -> Result<(Self, Receiver<Notice>), Error> {
        std::fs::create_dir_all(&config.state_dir)?;
        let named = config.state_dir.join(SHM_NAME);
        if let Ok(old) = std::fs::read_to_string(&named) {
            os::unlink_stale(old.trim());
        }
        let (name, shared) = os::create_fresh()?;
        let _ = std::fs::write(&named, &name); // best effort: only Mac's cleanup reads it
        let shared = Arc::new(shared);
        let log = Arc::new(Mutex::new(Log {
            file: File::create(config.state_dir.join("engine.log"))?,
            written: 0,
        }));
        let job = Job::new()?;
        let program = Arc::new((config.exe.clone(), config.args.clone()));
        let inner = Arc::new(Mutex::new(Inner {
            state: State::default(),
            stdin: None,
            pid: None,
            quitting: false,
            revive: false,
            broken: false,
            renders: Vec::new(),
            rendering: Vec::new(),
            ended: 0,
        }));
        let (tx, rx) = mpsc::channel();
        let supervisor = {
            let run = Supervisor {
                config,
                shm: name,
                inner: Arc::clone(&inner),
                shared: Arc::clone(&shared),
                notices: tx.clone(),
                job,
                log,
            };
            std::thread::Builder::new()
                .name("pf-engine-supervisor".into())
                .spawn(move || run.supervise())?
        };
        let reader = |ring: fn(&Shared) -> &Ring| CallReader {
            shared: Arc::clone(&shared),
            ring,
        };
        let client = Self {
            program,
            call: Some(reader(|s| &s.call)),
            instrument: Some(reader(|s| &s.instrument)),
            played: Some(reader(|s| &s.played)),
            friends: Friends {
                shared: Arc::clone(&shared),
                used: Arc::new(Mutex::new([false; FRIENDS])),
            },
            voices: Voices::new(Arc::clone(&shared)),
            inner,
            shared,
            notices: tx,
            supervisor: Some(supervisor),
        };
        Ok((client, rx))
    }

    /// Sends a request, after keeping what it changes for a restart. Sent to no engine (between restarts),
    /// it still lands with the restart's full state. One the engine couldn't take (too big to send, or one that
    /// would make the restart's state too big, or past 16 strips) is refused with a `Failed` notice and kept out
    /// of the state, so it can't turn into a crash loop.
    pub fn send(&self, request: &Request) {
        send(&self.inner, &self.shared, &self.notices, request);
    }

    /// The jam room's handle: its requests and the playhead, from any thread.
    pub fn jam(&self) -> JamHandle {
        JamHandle {
            inner: Arc::clone(&self.inner),
            shared: Arc::clone(&self.shared),
            notices: self.notices.clone(),
            program: Arc::clone(&self.program),
        }
    }

    /// The backing track as the engine plays it; its peak since the last call (for one meter).
    pub fn backing(&self) -> Backing {
        let s = &self.shared;
        let status = s.backing_status.load(Relaxed);
        Backing {
            pos: s.backing_pos.load(Relaxed),
            len: s.backing_len.load(Relaxed),
            playing: s.backing_playing.load(Relaxed) != 0,
            loading: status == crate::backing::LOADING,
            failed: status == crate::backing::FAILED,
            peak: f32::from_bits(s.backing_peak.swap(0, Relaxed)),
        }
    }

    /// The engine process's id while one runs (the bench measures it; tests kill it).
    pub fn engine_pid(&self) -> Option<u32> {
        lock(&self.inner).pid
    }

    /// The call bus's reader (the voice track); `None` once taken.
    pub fn call_reader(&mut self) -> Option<CallReader> {
        self.call.take()
    }

    /// The instrument track's reader (every Low latency strip, [`StripSpec::instrument`]); `None` once taken.
    pub fn instrument_reader(&mut self) -> Option<CallReader> {
        self.instrument.take()
    }

    /// What the output pair played but our own monitor, for voice mode's echo cancelling; `None` once taken.
    pub fn played_reader(&mut self) -> Option<CallReader> {
        let reader = self.played.take()?;
        reader.shared.played.pop_with(usize::MAX, |_, _| {}); // what played before anyone listened: no reference
        Some(reader)
    }

    /// Friends' received tracks' slots.
    pub fn friends(&self) -> Friends {
        self.friends.clone()
    }

    /// The app's sounds on the monitor pair (cues, riffs, the soundboard, file audio).
    pub fn voices(&self) -> Voices {
        self.voices.clone()
    }

    /// A strip's levels for the 30 Hz meters; reading starts its peaks over.
    pub fn strip_level(&self, strip: usize) -> Option<Level> {
        self.shared.meters.strip(strip)
    }

    /// The louder of the two tracks to friends' peak since the last read.
    pub fn call_peak(&self) -> f32 {
        self.shared.meters.call_peak()
    }

    /// [`Self::call_peak`] for the mixer's master meter: read apart, so the speaking rings and the meter don't take
    /// each other's peaks.
    pub fn call_meter_peak(&self) -> f32 {
        self.shared.meters.call_view()
    }

    /// The monitor's peak since the last read.
    pub fn monitor_peak(&self) -> f32 {
        self.shared.meters.monitor_peak()
    }

    /// Protect's largest gain reduction on the tracks to friends since the last read, dB (≤ 0): the master
    /// meter's amber bar.
    pub fn protect_reduction_db(&self) -> f32 {
        self.shared.meters.protect_reduction_db()
    }

    /// Callbacks the device stream has missed (or the OS reported glitches) since it opened; a reopen starts over.
    pub fn dropouts(&self) -> u64 {
        self.shared.meters.dropouts()
    }

    /// Frames of call audio dropped because nobody read the call bus in time.
    pub fn call_dropped_frames(&self) -> u64 {
        self.shared.call.dropped_frames()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        {
            let mut g = lock(&self.inner);
            g.quitting = true;
            g.stdin = None; // its stdin closing tells the engine to close its device and quit
        }
        if let Some(s) = self.supervisor.take() {
            let _ = s.join();
        }
    }
}

impl CallReader {
    fn ring(&self) -> &crate::shm::Ring {
        (self.ring)(&self.shared)
    }

    /// Reads up to `out.len()` samples; returns how many.
    pub fn read(&mut self, out: &mut [f32]) -> usize {
        self.ring().pop(out)
    }

    /// Samples waiting: never more than the ring holds, whatever the engine wrote.
    pub fn available(&self) -> usize {
        self.ring().available()
    }
}

impl Friends {
    /// Claims a free slot for a received track; `None` when all [`FRIENDS`] are taken. It plays silent until
    /// [`Friends::set_gain`] says otherwise.
    pub fn claim(&self) -> Option<FriendWriter> {
        let mut used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = used.iter().position(|u| !u)?;
        used[slot] = true;
        Some(FriendWriter {
            friends: self.clone(),
            slot,
        })
    }

    /// Sets a slot's gain (linear; 0 silences it).
    pub fn set_gain(&self, slot: usize, gain: f32) {
        if let Some(f) = self.shared.friends.get(slot) {
            f.gain.store(gain.max(0.0).to_bits(), Relaxed);
        }
    }

    /// A slot's peak before its gain since the last read, for the speaking ring; reading starts it over.
    pub fn take_peak(&self, slot: usize) -> f32 {
        self.shared
            .friends
            .get(slot)
            .map_or(0.0, |f| f32::from_bits(f.peak.swap(0, Relaxed)))
    }
}

impl FriendWriter {
    /// Its slot, for [`Friends::set_gain`] and [`Friends::take_peak`].
    pub fn slot(&self) -> usize {
        self.slot
    }

    /// Queues all of `samples` (whole frames), or none when there isn't room (the engine fell behind).
    pub fn write(&mut self, samples: &[f32]) -> bool {
        self.friends.shared.friends[self.slot].ring.push(samples)
    }

    /// Samples queued and not yet played.
    pub fn queued(&self) -> usize {
        self.friends.shared.friends[self.slot].ring.available()
    }
}

impl Drop for FriendWriter {
    fn drop(&mut self) {
        self.friends.set_gain(self.slot, 0.0);
        let mut used = self.friends.used.lock().unwrap_or_else(PoisonError::into_inner);
        used[self.slot] = false;
    }
}

/// Whether strips this big still go to a restarted engine in one message.
fn fits(strips: &[StripSpec]) -> Result<(), String> {
    let len = serde_json::to_vec(strips).map_err(|e| e.to_string())?.len();
    if len + 64 > MAX_MESSAGE {
        return Err(format!(
            "the strips' plug-in states come to {} MB, over the {} MB a restart can send",
            len >> 20,
            MAX_MESSAGE >> 20
        ));
    }
    Ok(())
}

impl State {
    /// [`Shared::device`] for an engine that starts now.
    fn device_at_start(&self) -> u32 {
        if self.device.is_some() {
            DEVICE_OPENING
        } else {
            DEVICE_CLOSED
        }
    }

    /// Refuses what the engine couldn't take again after a restart.
    fn admits(&self, request: &Request) -> Result<(), String> {
        match request {
            Request::Strips { strips } if strips.len() > MAX_STRIPS => Err(format!("more than {MAX_STRIPS} strips")),
            Request::Aux { slot, .. } if *slot >= crate::AUX => Err(format!("aux slots are 0 to {}", crate::AUX - 1)),
            Request::Place { insert: Some(_), .. } => {
                let mut next = self.clone();
                next.apply(request);
                fits(&next.strips)
            }
            _ => Ok(()),
        }
    }

    fn apply(&mut self, request: &Request) {
        match request {
            Request::Open { .. } | Request::OpenInput { .. } => self.device = Some(request.clone()),
            Request::Close => self.device = None,
            Request::Devices { .. } => self.list = Some(request.clone()),
            Request::Strips { strips } => self.strips.clone_from(strips),
            Request::Mix { strip, mix } => {
                if let Some(s) = self.strips.get_mut(*strip) {
                    s.mix = *mix;
                }
            }
            Request::Monitor { on, first_output } => self.monitor = Some((*on, *first_output)),
            Request::Protect { on } => self.protect = Some(*on),
            Request::Direct { on } => self.direct = Some(*on),
            Request::TrackSend { on } => self.track_send = Some(*on),
            Request::SongOut { gain } => self.song_out = Some(*gain),
            Request::Gate { strip, gate } => {
                if let Some(s) = self.strips.get_mut(*strip) {
                    s.gate = Some(*gate);
                }
            }
            Request::Place { strip, slot, insert } => {
                if let Some(s) = self.strips.get_mut(*strip).filter(|_| *slot < pf_audio::SLOTS) {
                    if s.slots.len() <= *slot {
                        s.slots.resize(*slot + 1, None);
                    }
                    s.slots[*slot].clone_from(insert);
                }
            }
            Request::Bypass { strip, slot, on } => {
                if let Some(s) = self.slot(*strip, *slot) {
                    s.bypass = *on;
                }
            }
            Request::Reorder { strip, order } => {
                let valid = order.len() == pf_audio::SLOTS && {
                    let mut seen = [false; pf_audio::SLOTS];
                    order
                        .iter()
                        .all(|&i| i < pf_audio::SLOTS && !std::mem::replace(&mut seen[i], true))
                };
                if let Some(s) = self.strips.get_mut(*strip).filter(|_| valid) {
                    s.slots.resize(pf_audio::SLOTS.max(s.slots.len()), None);
                    let mut old: Vec<_> = s.slots.drain(..pf_audio::SLOTS).collect();
                    let rest = std::mem::take(&mut s.slots);
                    s.slots = order.iter().map(|&i| old[i].take()).chain(rest).collect();
                }
            }
            Request::Move { from, to } => {
                let ok = |(s, k): (usize, usize)| s < self.strips.len() && k < pf_audio::SLOTS;
                if ok(*from) && ok(*to) {
                    for (s, _) in [from, to] {
                        let slots = &mut self.strips[*s].slots;
                        slots.resize(pf_audio::SLOTS.max(slots.len()), None);
                    }
                    let a = self.strips[from.0].slots[from.1].take();
                    let b = std::mem::replace(&mut self.strips[to.0].slots[to.1], a);
                    self.strips[from.0].slots[from.1] = b;
                }
            }
            Request::JamSong { .. } => self.jam_song = Some(request.clone()),
            Request::JamLoop { .. } => self.jam_loop = Some(request.clone()),
            Request::JamClick { .. } => self.jam_click = Some(request.clone()),
            Request::Aux { slot, source } => {
                if let Some(s) = self.aux.get_mut(*slot) {
                    s.clone_from(source);
                }
            }
            Request::Output { output } => self.output.clone_from(output),
            Request::JamGroupClick { .. } => self.jam_group = Some(request.clone()),
            Request::Backing { .. } => self.backing = Some(request.clone()),
            Request::BackingSet { looped, gain, .. } => {
                self.backing_set = Some(Request::BackingSet {
                    playing: false,
                    looped: *looped,
                    gain: *gain,
                });
            }
            // a restart ends a take: it isn't armed again, but its files are closed for it ([`crate::jam::recover`])
            Request::JamArm { takes, .. } => {
                self.jam_takes.retain(|p| crate::jam::rec_file(p).exists());
                self.jam_takes.extend(takes.iter().map(|t| t.path.clone()));
            }
            Request::JamRender(_)
            | Request::JamRecord { .. }
            | Request::OpenEditor { .. }
            | Request::Measure { .. }
            | Request::JamPlay { .. }
            | Request::JamPlayAt { .. }
            | Request::JamStop
            | Request::JamSeek { .. }
            | Request::BackingSeek { .. } => {}
        }
    }

    fn slot(&mut self, strip: usize, slot: usize) -> Option<&mut wire::SlotSpec> {
        self.strips.get_mut(strip)?.slots.get_mut(slot)?.as_mut()
    }

    /// Everything, in the order the engine builds it once: the strips, the monitor, the sides, then the device.
    fn requests(&self) -> Vec<Request> {
        let mut all: Vec<Request> = self.list.iter().cloned().collect();
        all.push(Request::Strips {
            strips: self.strips.clone(),
        });
        if let Some((on, first_output)) = self.monitor {
            all.push(Request::Monitor { on, first_output });
        }
        if let Some(on) = self.protect {
            all.push(Request::Protect { on });
        }
        if let Some(on) = self.direct {
            all.push(Request::Direct { on });
        }
        if let Some(on) = self.track_send {
            all.push(Request::TrackSend { on });
        }
        if let Some(gain) = self.song_out {
            all.push(Request::SongOut { gain });
        }
        for (slot, source) in self.aux.iter().enumerate().filter(|(_, s)| s.is_some()) {
            all.push(Request::Aux {
                slot,
                source: source.clone(),
            });
        }
        if self.output.is_some() {
            all.push(Request::Output {
                output: self.output.clone(),
            });
        }
        all.extend(self.device.clone());
        all.extend(self.jam_song.clone());
        all.extend(self.jam_loop.clone());
        all.extend(self.jam_click.clone());
        all.extend(self.jam_group.clone());
        all.extend(self.backing.clone());
        all.extend(self.backing_set.clone());
        all
    }

    /// Keeps a plug-in state the engine reported, unless the slot holds another plug-in by now, or it would make
    /// the restart's state too big to send.
    fn keep_state(&mut self, strip: usize, slot: usize, uid: &str, state: &PluginState) -> Result<(), String> {
        let Some(s) = self.slot(strip, slot).filter(|s| s.uid == uid) else {
            return Ok(());
        };
        let was = s.insert.clone();
        set_state(&mut s.insert, state);
        let fit = fits(&self.strips);
        if fit.is_err()
            && let Some(s) = self.slot(strip, slot)
        {
            s.insert = was;
        }
        fit
    }
}

/// `engine.log`: what the engine's plug-ins print, up to [`LOG_MAX`] a run of the app; the rest is read and
/// dropped, so a chatty plug-in never blocks the engine on a full pipe.
struct Log {
    file: File,
    written: u64,
}

fn drain_to_log(mut from: impl Read + Send + 'static, log: Arc<Mutex<Log>>) {
    let _ = std::thread::Builder::new().name("pf-engine-log".into()).spawn(move || {
        let mut buf = [0; 8_192];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                return;
            }
            let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
            let room = usize::try_from(LOG_MAX.saturating_sub(log.written)).unwrap_or(usize::MAX);
            let take = n.min(room);
            if take > 0 && log.file.write_all(&buf[..take]).is_ok() {
                log.written += take as u64;
            }
        }
    });
}

/// How an engine process ended.
enum End {
    /// The client quit.
    Quit,
    /// By itself: a crash.
    Exited,
    /// Killed for hanging, or for a broken events pipe.
    Hung,
}

/// The engine's main thread as the watchdog follows it.
struct Pulse {
    beat: u64,
    at: Instant,
    /// It has beaten since it started: its start-up is over.
    beating: bool,
}

impl Pulse {
    fn new(shared: &Shared) -> Self {
        Self {
            beat: shared.beat.load(Acquire),
            at: Instant::now(),
            beating: false,
        }
    }

    fn hung(&mut self, shared: &Shared, now: Instant) -> bool {
        // the marks before the beat: [`Shared::unmark`] beats first, so a mark seen gone comes with its beat
        let marked = shared.loading.load(Acquire) != 0 || shared.slow.load(Acquire) != 0;
        let beat = shared.beat.load(Acquire);
        if beat != self.beat {
            (self.beat, self.at, self.beating) = (beat, now, true);
        }
        now - self.at > if marked || !self.beating { SLOW_HANG } else { HANG }
    }
}

struct Supervisor {
    config: Config,
    shm: String,
    inner: Arc<Mutex<Inner>>,
    shared: Arc<Mapping>,
    notices: Sender<Notice>,
    job: Job,
    log: Arc<Mutex<Log>>,
}

impl Supervisor {
    fn spawn(&self) -> std::io::Result<Child> {
        let (events, writer, arg) = os::events_pipe()?;
        let mut command = Command::new(&self.config.exe);
        command
            .arg("--shm")
            .arg(&self.shm)
            .arg("--events")
            .arg(arg)
            .arg("--state")
            .arg(&self.config.state_dir)
            .args(&self.config.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashes up from a GUI app
        }
        let mut child = command.spawn()?;
        drop(writer); // the child's copy only: the reader ends when the engine does
        let _ = self.job.assign(&child);
        if let Ok(mut log) = self.log.lock() {
            let _ = writeln!(log.file, "--- pf-engine {} started", child.id());
        }
        if let Some(out) = child.stdout.take() {
            drain_to_log(out, Arc::clone(&self.log));
        }
        if let Some(err) = child.stderr.take() {
            drain_to_log(err, Arc::clone(&self.log));
        }
        let (inner, notices) = (Arc::clone(&self.inner), self.notices.clone());
        let _ = std::thread::Builder::new()
            .name("pf-engine-events".into())
            .spawn(move || read_events(events, &inner, &notices));
        Ok(child)
    }

    /// One engine process after another until the client quits or it gives up.
    fn supervise(&self) {
        let mut crashes: Vec<Instant> = Vec::new();
        let mut strikes: Vec<Strike> = Vec::new();
        let mut restarted = false;
        loop {
            {
                let mut g = lock(&self.inner);
                if g.quitting {
                    return;
                }
                g.revive = false; // before the spawn: an Open sent while it fails still revives it
            }
            let mut child = match self.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = self
                        .notices
                        .send(Notice::SpawnFailed(format!("{}: {e}", self.config.exe.display())));
                    // as after giving up: an Open (the mixer's Retry) tries again, and says Restarted once it runs
                    restarted = true;
                    if !self.wait_for_revive() {
                        return;
                    }
                    continue;
                }
            };
            {
                let mut g = lock(&self.inner);
                let mut stdin = child.stdin.take().map(BufWriter::new);
                // the last engine's device died with it; this one is told to open its own just below
                self.shared.device.store(g.state.device_at_start(), Release);
                if let Some(pipe) = &mut stdin {
                    for request in g.state.requests() {
                        let _ = wire::write(pipe, &request);
                    }
                    for request in std::mem::take(&mut g.renders) {
                        if let Request::JamRender(r) = &request {
                            crate::render::mark_handed(&r.out);
                            g.rendering.push(r.clone());
                        }
                        let _ = wire::write(pipe, &request);
                    }
                }
                g.stdin = stdin;
                g.pid = Some(child.id());
                g.broken = false;
            }
            if restarted {
                let _ = self.notices.send(Notice::Restarted);
            }

            let end = self.watch(&mut child);
            let pid = {
                let mut g = lock(&self.inner);
                g.stdin = None;
                g.pid.take()
            };
            if matches!(end, End::Quit) {
                return;
            }
            // before the takes' `.done`: whoever reads one can tell it was this that ended the take (#1281)
            lock(&self.inner).ended += 1;
            // its takes end here, with what reached the disk (#1245)
            let takes = std::mem::take(&mut lock(&self.inner).state.jam_takes);
            for p in &takes {
                crate::jam::recover(p);
            }
            // and its rebounces: one it started and didn't end says so (a plug-in that crashed it would crash the
            // next engine too); one it never took up goes to the next engine
            {
                let mut g = lock(&self.inner);
                for r in std::mem::take(&mut g.rendering) {
                    if crate::render::told(&r.out) {
                        crate::render::unmark(&r.out);
                    } else if crate::render::started_path(&r.out).exists() {
                        crate::render::refuse(&r.out, "The engine stopped during the rebounce.");
                    } else if crate::render::run_path(&r.out).exists() {
                        wait_for_engine(&mut g, Request::JamRender(r));
                    }
                }
            }

            // A crash or a hang: count it, blame the plug-in it was in, restart (or give up).
            let now = Instant::now();
            crashes.retain(|t| now - *t < WINDOW);
            crashes.push(now);
            if let Some(culprit) = self.culprit(pid) {
                self.blame(culprit, now, &mut strikes);
            }
            if crashes.len() > MAX_CRASHES {
                let _ = self.notices.send(Notice::GaveUp);
                crashes.clear();
                lock(&self.inner).revive = false; // only an Open from now on starts it again
                if !self.wait_for_revive() {
                    return;
                }
            } else {
                let _ = self.notices.send(Notice::Restarting);
                let until = Instant::now() + RESTART_DELAY;
                while Instant::now() < until {
                    if lock(&self.inner).quitting {
                        return;
                    }
                    std::thread::sleep(POLL);
                }
            }
            restarted = true;
        }
    }

    /// Waits for the process to end, killing it if it hangs.
    fn watch(&self, child: &mut Child) -> End {
        let shared = &self.shared;
        let mut quit_at = None;
        let mut pulse = Pulse::new(shared);
        let (mut blocks, mut blocks_at) = (shared.blocks.load(Acquire), Instant::now());
        loop {
            if let Ok(Some(_)) | Err(_) = child.try_wait() {
                return if quit_at.is_some() { End::Quit } else { End::Exited };
            }
            let broken = {
                let g = lock(&self.inner);
                if quit_at.is_none() && g.quitting {
                    quit_at = Some(Instant::now());
                }
                g.broken
            };
            if quit_at.is_some_and(|t| t.elapsed() > QUIT_GRACE) {
                kill(child); // a plug-in hung its device's close
                return End::Quit;
            }
            let now = Instant::now();
            let main_hung = pulse.hung(shared, now);
            let n = shared.blocks.load(Acquire);
            if n != blocks {
                (blocks, blocks_at) = (n, now);
            }
            let audio_hung = shared.running.load(Acquire) != 0 && now - blocks_at > HANG;
            if quit_at.is_none() && (broken || main_hung || audio_hung) {
                kill(child);
                return End::Hung;
            }
            std::thread::sleep(POLL);
        }
    }

    /// The plug-in instance the crash marker names, if the file the dead engine wrote knows it. A load names a
    /// crash before a block does: the main thread loads while the audio thread runs the others. Both markers are
    /// cleared, so one crash is one strike even if the next engine dies before it clears them.
    fn culprit(&self, pid: Option<u32>) -> Option<wire::LivePlugin> {
        let loading = self.shared.loading.swap(0, Acquire);
        let running = self.shared.running.swap(0, Acquire);
        let id = if loading != 0 { loading } else { running };
        let live: LivePlugins = std::fs::read(self.config.state_dir.join(LIVE_PLUGINS))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())?;
        (Some(live.pid) == pid).then(|| live.find(id).cloned()).flatten()
    }

    /// The plug-in gets a strike; its second in a minute at the same slot bypasses it there, if it's still the
    /// one in that slot.
    fn blame(&self, plugin: wire::LivePlugin, now: Instant, strikes: &mut Vec<Strike>) {
        strikes.retain(|s| now - s.at < WINDOW);
        let again = strikes.iter().any(|s| s.slot == plugin.at && s.uid == plugin.uid);
        if !again {
            strikes.push(Strike {
                at: now,
                slot: plugin.at,
                uid: plugin.uid,
            });
            return;
        }
        let Some((strip, slot)) = plugin.at else { return };
        strikes.retain(|s| s.slot != plugin.at);
        {
            let mut g = lock(&self.inner);
            let Some(spec) = g.state.slot(strip, slot).filter(|s| s.uid == plugin.uid) else {
                return;
            };
            spec.bypass = true;
        }
        let _ = self.notices.send(Notice::Bypassed {
            strip,
            slot,
            name: plugin.name,
            uid: plugin.uid,
        });
    }

    /// After giving up: waits until the app opens a device again (true) or quits (false).
    fn wait_for_revive(&self) -> bool {
        // no engine until the app opens one again: the rebounces waiting for one fail now, not whenever that is
        for request in std::mem::take(&mut lock(&self.inner).renders) {
            if let Request::JamRender(r) = request {
                crate::render::refuse(&r.out, "The engine stopped and won't restart until you open a device.");
            }
        }
        loop {
            {
                let g = lock(&self.inner);
                if g.quitting {
                    return false;
                }
                if g.revive {
                    return true;
                }
            }
            std::thread::sleep(POLL);
        }
    }
}

/// A crash blamed on a plug-in.
struct Strike {
    at: Instant,
    slot: Option<(usize, usize)>,
    uid: String,
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// The engine's events, until its pipe ends: kept where they change the state, then passed on to the app.
fn read_events(events: std::io::PipeReader, inner: &Mutex<Inner>, notices: &Sender<Notice>) {
    let mut events = BufReader::new(events);
    loop {
        let event = match wire::read::<EngineEvent>(&mut events) {
            Ok(Some(event)) => event,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => continue, // in step still: skip it
            Ok(None) => return,
            Err(_) => {
                // out of step: restart the engine, and keep reading so it never blocks meanwhile
                lock(inner).broken = true;
                let _ = std::io::copy(&mut events, &mut std::io::sink());
                return;
            }
        };
        let mut refused = None;
        {
            let mut g = lock(inner);
            match &event {
                EngineEvent::State {
                    strip,
                    slot,
                    uid,
                    component,
                    controller,
                } => {
                    let state = PluginState {
                        component: component.clone(),
                        controller: controller.clone(),
                    };
                    if let Err(reason) = g.state.keep_state(*strip, *slot, uid, &state) {
                        refused = Some(EngineEvent::Failed {
                            what: "state".into(),
                            uid: None,
                            at: Some((*strip, *slot)),
                            reason,
                        });
                    }
                }
                EngineEvent::Ended { .. } => g.state.device = None, // until the app picks it again
                _ => {}
            }
        }
        if notices.send(Notice::Engine(event)).is_err() {
            return;
        }
        if let Some(refused) = refused {
            let _ = notices.send(Notice::Engine(refused));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering::Relaxed;

    use super::State;
    use crate::wire::{InputSpec, InsertSpec, MixSpec, Request, SlotSpec, StripSpec};

    fn strip() -> StripSpec {
        StripSpec {
            id: 0,
            input: InputSpec::Mono(0),
            mix: MixSpec::default(),
            slots: Vec::new(),
            instrument: false,
            gate: None,
        }
    }

    fn vst3(uid: &str, bytes: usize) -> SlotSpec {
        SlotSpec {
            uid: uid.into(),
            name: uid.into(),
            insert: InsertSpec::Vst3 {
                bundle: "x.vst3".into(),
                class: "0".repeat(32),
                component: vec![7; bytes],
                controller: Vec::new(),
            },
            bypass: false,
        }
    }

    #[test]
    fn a_place_that_would_make_the_restart_too_big_is_refused_and_17_strips_too() {
        let mut state = State::default();
        state.apply(&Request::Strips {
            strips: vec![strip(), strip()],
        });
        let big = |slot| Request::Place {
            strip: 0,
            slot,
            insert: Some(vst3("big", 30 << 20)),
        };
        assert!(state.admits(&big(0)).is_ok(), "one fits");
        state.apply(&big(0));
        assert!(
            state.admits(&big(1)).is_err(),
            "two don't: the restart's Strips would be refused"
        );
        let many = Request::Strips {
            strips: vec![strip(); 17],
        };
        assert!(state.admits(&many).is_err());
    }

    #[test]
    fn a_reported_state_lands_only_on_the_plugin_it_came_from() {
        let mut state = State::default();
        let mut s = strip();
        s.slots = vec![Some(vst3("amp", 1))];
        state.apply(&Request::Strips { strips: vec![s] });
        let new = pf_plugins::PluginState {
            component: vec![1, 2, 3],
            controller: vec![4],
        };
        assert!(state.keep_state(0, 0, "other", &new).is_ok());
        assert_eq!(state.strips[0].slots[0], Some(vst3("amp", 1)), "another uid: ignored");
        assert!(state.keep_state(0, 0, "amp", &new).is_ok());
        let Some(Some(SlotSpec {
            insert: InsertSpec::Vst3 {
                component, controller, ..
            },
            ..
        })) = state.strips[0].slots.first()
        else {
            panic!("no slot");
        };
        assert_eq!(
            (component.as_slice(), controller.as_slice()),
            (&[1, 2, 3][..], &[4][..])
        );
    }

    #[test]
    fn a_restart_sends_the_last_jam_song_and_cycle_but_not_the_transport() {
        let mut state = State::default();
        let song = |gain| Request::JamSong {
            private: false,
            tracks: vec![crate::wire::JamTrack {
                gain,
                pan: 0.0,
                mono: false,
                mute: false,
                stem: None,
                pieces: Vec::new(),
            }],
        };
        for r in [
            song(1.0),
            Request::JamLoop { span: Some((0.0, 9.0)) },
            song(0.5),
            Request::JamPlay { from: 3.0, lead: 0.0 },
            Request::JamSeek { to: 4.0 },
        ] {
            state.apply(&r);
        }
        let all = state.requests();
        assert_eq!(
            &all[all.len() - 2..],
            &[song(0.5), Request::JamLoop { span: Some((0.0, 9.0)) }]
        );
        assert!(
            !all.iter()
                .any(|r| matches!(r, Request::JamPlay { .. } | Request::JamSeek { .. }))
        );
    }

    #[test]
    fn reorder_and_move_keep_the_restart_state_in_step_with_the_engine() {
        let mut state = State::default();
        let mut a = strip();
        a.slots = vec![Some(vst3("a0", 0)), Some(vst3("a1", 0))];
        state.apply(&Request::Strips {
            strips: vec![a, strip()],
        });
        let mut order: Vec<usize> = (0..pf_audio::SLOTS).collect();
        order.swap(0, 1);
        state.apply(&Request::Reorder { strip: 0, order });
        let uid = |st: &State, s: usize, k: usize| st.strips[s].slots.get(k).cloned().flatten().map(|x| x.uid);
        assert_eq!(uid(&state, 0, 0).as_deref(), Some("a1"));
        state.apply(&Request::Move {
            from: (0, 0),
            to: (1, 3),
        });
        assert_eq!(uid(&state, 0, 0), None);
        assert_eq!(uid(&state, 1, 3).as_deref(), Some("a1"));
        state.apply(&Request::Reorder {
            strip: 0,
            order: vec![0, 0],
        });
        assert_eq!(uid(&state, 0, 1).as_deref(), Some("a0"), "a bad order changes nothing");
    }

    #[test]
    fn a_garbage_marker_doesnt_panic_the_supervisor() {
        let dir = std::env::temp_dir().join(format!("pf-engine-marker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (name, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let (tx, _rx) = std::sync::mpsc::channel();
        let sup = super::Supervisor {
            config: super::Config {
                exe: "none".into(),
                state_dir: dir.clone(),
                args: Vec::new(),
            },
            shm: name,
            inner: Arc::new(std::sync::Mutex::new(super::Inner {
                state: State::default(),
                stdin: None,
                pid: None,
                quitting: false,
                revive: false,
                broken: false,
                renders: Vec::new(),
                rendering: Vec::new(),
                ended: 0,
            })),
            shared: Arc::clone(&shared),
            notices: tx,
            job: crate::os::Job::new().unwrap(),
            log: Arc::new(std::sync::Mutex::new(super::Log {
                file: std::fs::File::create(dir.join("engine.log")).unwrap(),
                written: 0,
            })),
        };
        std::fs::write(dir.join(super::LIVE_PLUGINS), b"{\"pid\":7,\"plugins\":[]}").unwrap();
        for marker in [1, 255, 256, u32::MAX] {
            shared.running.store(marker, Relaxed);
            assert!(sup.culprit(Some(7)).is_none());
            assert_eq!(shared.running.load(Relaxed), 0, "cleared once read");
        }
        std::fs::write(dir.join(super::LIVE_PLUGINS), b"not json").unwrap();
        shared.loading.store(3, Relaxed);
        assert!(sup.culprit(Some(7)).is_none());
    }

    /// A plug-in that took longer than `HANG` to load got its healthy engine killed when the watchdog looked between
    /// the load's end and the next beat: about one such load in 20.
    #[test]
    fn a_long_load_that_just_ended_is_no_hang() {
        let (_name, shared) = crate::os::create_fresh().unwrap();
        for mark in [&shared.loading, &shared.slow] {
            let mut pulse = super::Pulse::new(&shared);
            shared.beat.fetch_add(1, Relaxed);
            let start = std::time::Instant::now();
            assert!(!pulse.hung(&shared, start));
            mark.store(1, Relaxed);
            let end = start + super::HANG + std::time::Duration::from_millis(500);
            assert!(!pulse.hung(&shared, end), "it's loading");
            shared.unmark(mark);
            assert!(!pulse.hung(&shared, end), "it just ended");
            assert!(pulse.hung(&shared, end + super::HANG * 2), "no beat since: hung");
        }
    }

    #[test]
    fn a_load_names_the_crash_before_a_running_block() {
        let dir = std::env::temp_dir().join(format!("pf-engine-culprit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (name, shared) = crate::os::create_fresh().unwrap();
        let shared = Arc::new(shared);
        let (tx, _rx) = std::sync::mpsc::channel();
        let sup = super::Supervisor {
            config: super::Config {
                exe: "none".into(),
                state_dir: dir.clone(),
                args: Vec::new(),
            },
            shm: name,
            inner: Arc::new(std::sync::Mutex::new(super::Inner {
                state: State::default(),
                stdin: None,
                pid: None,
                quitting: false,
                revive: false,
                broken: false,
                renders: Vec::new(),
                rendering: Vec::new(),
                ended: 0,
            })),
            shared: Arc::clone(&shared),
            notices: tx,
            job: crate::os::Job::new().unwrap(),
            log: Arc::new(std::sync::Mutex::new(super::Log {
                file: std::fs::File::create(dir.join("engine.log")).unwrap(),
                written: 0,
            })),
        };
        let live = r#"{"pid":7,"plugins":[{"id":1,"uid":"amp","name":"Amp","at":[0,0]},
            {"id":2,"uid":"new","name":"New","at":[0,1]}]}"#;
        std::fs::write(dir.join(super::LIVE_PLUGINS), live).unwrap();
        shared.running.store(1, Relaxed);
        shared.loading.store(2, Relaxed);
        assert_eq!(sup.culprit(Some(7)).map(|p| p.uid).as_deref(), Some("new"));
        shared.running.store(1, Relaxed);
        assert_eq!(sup.culprit(Some(8)), None, "another engine's file names nothing");
    }

    /// #1281: armed between engines, a take's commands were dropped without a word, and Stop waited 15 s.
    #[test]
    fn a_take_armed_with_no_engine_is_told_at_once() {
        let dir = std::env::temp_dir().join(format!("pf-engine-unsent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let inner = std::sync::Mutex::new(super::Inner {
            state: State::default(),
            stdin: None,
            pid: None,
            quitting: false,
            revive: false,
            broken: false,
            renders: Vec::new(),
            rendering: Vec::new(),
            ended: 0,
        });
        let (tx, _rx) = std::sync::mpsc::channel();
        let take = crate::wire::JamArmTake {
            strip: 0,
            path: dir.join("t.flac"),
            dry: false,
        };
        let arm = Request::JamArm {
            takes: vec![take],
            adjust: 0.0,
        };
        super::send(&inner, &crate::os::create_fresh().unwrap().1, &tx, &arm);
        let done: crate::JamTakeDone =
            serde_json::from_slice(&std::fs::read(dir.join("t.flac.done")).unwrap()).unwrap();
        assert!(done.frames == 0 && done.error.is_some(), "{done:?}");
        assert!(!dir.join("t.flac.rec").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_device_list_asked_of_no_engine_is_asked_of_the_next() {
        let mut state = State::default();
        let ask = Request::Devices {
            backend: crate::wire::BackendKind::Null,
        };
        state.apply(&ask);
        assert_eq!(state.requests()[0], ask);
    }

    #[test]
    fn a_render_sent_to_no_engine_waits_for_the_next() {
        let inner = std::sync::Mutex::new(super::Inner {
            state: State::default(),
            stdin: None,
            pid: None,
            quitting: false,
            revive: false,
            broken: false,
            renders: Vec::new(),
            rendering: Vec::new(),
            ended: 0,
        });
        let (tx, _rx) = std::sync::mpsc::channel();
        let render = Request::JamRender(crate::wire::JamRender {
            strip: 0,
            source: "a.wav".into(),
            from: 0,
            length: 1,
            tail: 0,
            out: "b.wav".into(),
        });
        super::send(&inner, &crate::os::create_fresh().unwrap().1, &tx, &render);
        super::send(&inner, &crate::os::create_fresh().unwrap().1, &tx, &Request::JamStop); // a transport press isn't played late
        assert_eq!(inner.lock().unwrap().renders, vec![render]);
    }

    #[test]
    fn the_waiting_renders_are_capped_and_the_oldest_goes() {
        let inner = std::sync::Mutex::new(super::Inner {
            state: State::default(),
            stdin: None,
            pid: None,
            quitting: false,
            revive: false,
            broken: false,
            renders: Vec::new(),
            rendering: Vec::new(),
            ended: 0,
        });
        let (tx, _rx) = std::sync::mpsc::channel();
        let dir = std::env::temp_dir().join(format!("pf-render-cap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let render = |n: usize| {
            Request::JamRender(crate::wire::JamRender {
                strip: n,
                source: "a.wav".into(),
                from: 0,
                length: 1,
                tail: 0,
                out: dir.join(format!("{n}.wav")),
            })
        };
        for n in 0..super::MAX_RENDERS + 5 {
            super::send(&inner, &crate::os::create_fresh().unwrap().1, &tx, &render(n));
        }
        let mut g = inner.lock().unwrap();
        assert_eq!(g.renders.len(), super::MAX_RENDERS);
        assert_eq!(g.renders[0], render(5), "the first five were dropped");
        // a dead engine's never-started one, sent again, keeps the cap too
        super::wait_for_engine(&mut g, render(99));
        assert_eq!(
            (g.renders.len(), g.renders.last()),
            (super::MAX_RENDERS, Some(&render(99)))
        );
        assert!(
            dir.join("4.wav.err").exists() && dir.join("5.wav.err").exists(),
            "a dropped one says so"
        );
        drop(g);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! The app's side: starts `pf-engine`, keeps the state it was sent (the app is the source of truth), and
//! supervises it (ADR-024): on a crash it restarts it and sends that state again, gives up after more than 3
//! crashes in a minute (as `native-host.ts` does with pf-host), and bypasses a plug-in that was running at two
//! crashes in a minute. Audio and meters come through shared memory.

use std::io::{BufReader, BufWriter};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pf_audio::Level;

use crate::Error;
use crate::os::{self, Mapping};
use crate::shm::{FRIENDS, untag};
use crate::wire::{self, DeviceSpec, EngineEvent, LIVE_PLUGINS, LivePlugins, Request, StripSpec};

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

/// How to start the engine.
#[derive(Clone, Debug)]
pub struct Config {
    /// The `pf-engine` binary: beside the app's on Windows, in the bundle's `Contents/MacOS` on Mac.
    pub exe: PathBuf,
    /// Where the engine keeps `last-plugins.json`.
    pub state_dir: PathBuf,
    /// More arguments (tests pass `--test-inserts`).
    pub args: Vec<String>,
}

/// What the client tells the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// From the engine.
    Engine(EngineEvent),
    /// The engine stopped by itself; it's being restarted.
    Restarting,
    /// It's back, with the full state sent again.
    Restarted,
    /// A plug-in was running at two crashes in a minute, so its slot was bypassed (and isn't loaded). The UI
    /// names it and offers to turn it back on with [`Request::Bypass`] `on: false`.
    Bypassed {
        /// The strip.
        strip: usize,
        /// The slot.
        slot: usize,
        /// The plug-in's name.
        name: String,
    },
    /// It crashed more than 3 times in a minute; it stays stopped until the app sends [`Request::Open`] again.
    GaveUp,
    /// The process couldn't be started.
    SpawnFailed(String),
}

/// What the engine has been told, sent again in full after a restart.
#[derive(Clone, Debug, Default)]
struct State {
    device: Option<DeviceSpec>,
    strips: Vec<StripSpec>,
    monitor: Option<(bool, usize)>,
}

struct Inner {
    state: State,
    /// The running engine's pipe, `None` between engines.
    stdin: Option<BufWriter<ChildStdin>>,
    /// The running engine's process id.
    pid: Option<u32>,
    quitting: bool,
    /// Set by an `Open` after the supervisor gave up: start again.
    revive: bool,
}

/// The running engine, from the app's side.
pub struct Client {
    inner: Arc<Mutex<Inner>>,
    shared: Arc<Mapping>,
    supervisor: Option<JoinHandle<()>>,
    call: Option<CallReader>,
    played: Option<CallReader>,
    friends: Friends,
}

/// Reads the engine's call bus, or what its output pair played (the echo reference): interleaved stereo at
/// 48 kHz, for the call's 10 ms frames (pf-rtc). One reader each.
pub struct CallReader {
    shared: Arc<Mapping>,
    played: bool,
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

impl Client {
    /// Makes the shared memory and starts the engine. Notices arrive on the receiver.
    pub fn start(config: Config) -> Result<(Self, Receiver<Notice>), Error> {
        std::fs::create_dir_all(&config.state_dir)?;
        let name = os::unique_name();
        let shared = Arc::new(Mapping::create(&name)?);
        let inner = Arc::new(Mutex::new(Inner {
            state: State::default(),
            stdin: None,
            pid: None,
            quitting: false,
            revive: false,
        }));
        let (tx, rx) = mpsc::channel();
        let supervisor = {
            let (inner, shared) = (Arc::clone(&inner), Arc::clone(&shared));
            std::thread::Builder::new()
                .name("pf-engine-supervisor".into())
                .spawn(move || supervise(&config, &name, &inner, &shared, &tx))?
        };
        let client = Self {
            call: Some(CallReader {
                shared: Arc::clone(&shared),
                played: false,
            }),
            played: Some(CallReader {
                shared: Arc::clone(&shared),
                played: true,
            }),
            friends: Friends {
                shared: Arc::clone(&shared),
                used: Arc::new(Mutex::new([false; FRIENDS])),
            },
            inner,
            shared,
            supervisor: Some(supervisor),
        };
        Ok((client, rx))
    }

    /// Sends a request, after keeping what it changes for a restart. Sent to no engine (between restarts),
    /// it still lands with the restart's full state.
    pub fn send(&self, request: &Request) {
        let mut g = lock(&self.inner);
        g.state.apply(request);
        if matches!(request, Request::Open { .. }) {
            g.revive = true;
        }
        if let Some(stdin) = &mut g.stdin {
            let _ = wire::write(stdin, request); // a dead pipe: the restart sends the state
        }
    }

    /// The engine process's id while one runs (the bench measures it; tests kill it).
    pub fn engine_pid(&self) -> Option<u32> {
        lock(&self.inner).pid
    }

    /// The call bus's reader; `None` once taken.
    pub fn call_reader(&mut self) -> Option<CallReader> {
        self.call.take()
    }

    /// What the output pair played, for voice mode's echo cancelling; `None` once taken.
    pub fn played_reader(&mut self) -> Option<CallReader> {
        let reader = self.played.take()?;
        reader.shared.played.pop_with(usize::MAX, |_, _| {}); // what played before anyone listened: no reference
        Some(reader)
    }

    /// Friends' received tracks' slots.
    pub fn friends(&self) -> Friends {
        self.friends.clone()
    }

    /// A strip's levels for the 30 Hz meters; reading starts its peaks over.
    pub fn strip_level(&self, strip: usize) -> Option<Level> {
        self.shared.meters.strip(strip)
    }

    /// The call bus's peak since the last read.
    pub fn call_peak(&self) -> f32 {
        self.shared.meters.call_peak()
    }

    /// The monitor's peak since the last read.
    pub fn monitor_peak(&self) -> f32 {
        self.shared.meters.monitor_peak()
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
        if self.played {
            &self.shared.played
        } else {
            &self.shared.call
        }
    }

    /// Reads up to `out.len()` samples; returns how many.
    pub fn read(&mut self, out: &mut [f32]) -> usize {
        self.ring().pop(out)
    }

    /// Samples waiting.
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

impl State {
    fn apply(&mut self, request: &Request) {
        match request {
            Request::Open { device } => self.device = Some(device.clone()),
            Request::Strips { strips } => self.strips.clone_from(strips),
            Request::Mix { strip, mix } => {
                if let Some(s) = self.strips.get_mut(*strip) {
                    s.mix = *mix;
                }
            }
            Request::Monitor { on, first_output } => self.monitor = Some((*on, *first_output)),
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
            Request::Devices { .. } | Request::OpenEditor { .. } => {}
        }
    }

    fn slot(&mut self, strip: usize, slot: usize) -> Option<&mut wire::SlotSpec> {
        self.strips.get_mut(strip)?.slots.get_mut(slot)?.as_mut()
    }

    /// Everything, in the order the engine builds it once: the strips, the monitor, then the device.
    fn requests(&self) -> Vec<Request> {
        let mut all = vec![Request::Strips {
            strips: self.strips.clone(),
        }];
        if let Some((on, first_output)) = self.monitor {
            all.push(Request::Monitor { on, first_output });
        }
        if let Some(device) = &self.device {
            all.push(Request::Open { device: device.clone() });
        }
        all
    }
}

fn spawn(config: &Config, shm: &str) -> std::io::Result<Child> {
    let mut command = Command::new(&config.exe);
    command
        .arg("--shm")
        .arg(shm)
        .arg("--state")
        .arg(&config.state_dir)
        .args(&config.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashes up from a GUI app
    }
    command.spawn()
}

/// The supervisor thread: one engine process after another until the client quits or it gives up.
fn supervise(config: &Config, shm: &str, inner: &Mutex<Inner>, shared: &Mapping, notices: &Sender<Notice>) {
    let mut crashes: Vec<Instant> = Vec::new();
    let mut strikes: Vec<(Instant, (usize, usize), String)> = Vec::new();
    let mut restarted = false;
    loop {
        let mut child = match spawn(config, shm) {
            Ok(c) => c,
            Err(e) => {
                let _ = notices.send(Notice::SpawnFailed(e.to_string()));
                return;
            }
        };
        if let Some(stdout) = child.stdout.take() {
            let notices = notices.clone();
            let _ = std::thread::Builder::new()
                .name("pf-engine-events".into())
                .spawn(move || {
                    let mut stdout = BufReader::new(stdout);
                    while let Ok(Some(event)) = wire::read::<EngineEvent>(&mut stdout) {
                        if notices.send(Notice::Engine(event)).is_err() {
                            return;
                        }
                    }
                });
        }
        {
            let mut g = lock(inner);
            let mut stdin = child.stdin.take().map(BufWriter::new);
            if let Some(pipe) = &mut stdin {
                for request in g.state.requests() {
                    let _ = wire::write(pipe, &request);
                }
            }
            g.stdin = stdin;
            g.pid = Some(child.id());
            g.revive = false;
        }
        if restarted {
            let _ = notices.send(Notice::Restarted);
        }

        if watch(&mut child, inner) {
            return; // the client quit
        }
        {
            let mut g = lock(inner);
            g.stdin = None;
            g.pid = None;
        }

        // A crash: count it, blame what was running, restart (or give up).
        let now = Instant::now();
        crashes.retain(|t| now - *t < WINDOW);
        crashes.push(now);
        let marker = shared.running.load(Acquire);
        let marker = if marker == 0 {
            shared.loading.load(Acquire)
        } else {
            marker
        };
        if let Some(at) = untag(marker) {
            blame(config, at, now, &mut strikes, inner, notices);
        }
        if crashes.len() > MAX_CRASHES {
            let _ = notices.send(Notice::GaveUp);
            crashes.clear();
            if !wait_for_revive(inner) {
                return;
            }
        } else {
            let _ = notices.send(Notice::Restarting);
            std::thread::sleep(RESTART_DELAY);
        }
        restarted = true;
    }
}

/// Waits for the process to end; true when it ended because the client quit.
fn watch(child: &mut Child, inner: &Mutex<Inner>) -> bool {
    let mut quit_at = None;
    loop {
        if let Ok(Some(_)) | Err(_) = child.try_wait() {
            return quit_at.is_some();
        }
        if quit_at.is_none() && lock(inner).quitting {
            quit_at = Some(Instant::now());
        }
        if quit_at.is_some_and(|t| t.elapsed() > QUIT_GRACE) {
            let _ = child.kill(); // a plug-in hung its device's close
            let _ = child.wait();
            return true;
        }
        std::thread::sleep(POLL);
    }
}

/// After giving up: waits until the app opens a device again (true) or quits (false).
fn wait_for_revive(inner: &Mutex<Inner>) -> bool {
    loop {
        {
            let g = lock(inner);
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

/// The plug-in in the slot the crash marker names gets a strike; its second in a minute bypasses it.
fn blame(
    config: &Config,
    at: (usize, usize),
    now: Instant,
    strikes: &mut Vec<(Instant, (usize, usize), String)>,
    inner: &Mutex<Inner>,
    notices: &Sender<Notice>,
) {
    let live: LivePlugins = std::fs::read(config.state_dir.join(LIVE_PLUGINS))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let Some(plugin) = live.at(at.0, at.1) else { return };
    strikes.retain(|(t, _, _)| now - *t < WINDOW);
    let again = strikes.iter().any(|(_, a, uid)| *a == at && *uid == plugin.uid);
    if !again {
        strikes.push((now, at, plugin.uid.clone()));
        return;
    }
    strikes.retain(|(_, a, _)| *a != at);
    if let Some(slot) = lock(inner).state.slot(at.0, at.1) {
        slot.bypass = true;
    }
    let _ = notices.send(Notice::Bypassed {
        strip: at.0,
        slot: at.1,
        name: plugin.name.clone(),
    });
}

//! The engine process: maps the app's shared memory, opens the device, runs pf-audio's engine in its callback,
//! loads plug-ins on its main thread (which also runs their editors' windows), and answers the app's requests.
//!
//! The main thread is the plug-ins' UI thread: every load, state, editor and re-activation is made there,
//! between its message pumps. Light requests (mix, monitor, bypass) also run from a timer, which Windows still
//! fires inside the modal loops an editor's window drag or file dialog runs, so the controls never wait on one.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pf_audio::{
    AudioCallback, BufferSize, Command, Controller, Edit, Engine, Event, GateParams, Graph, InputRoute, Insert,
    MAX_STRIPS, SLOTS, SampleRate, SlotOrder, SlotRef, StreamConfig, Strip, StripIndex,
};
use pf_audio_io::policy::{self, Api, Opened, Pick, Stopped};
use pf_audio_io::{Backend, DeviceId, DeviceInfo, Stream};
use pf_plugins::{ClassId, Module, Plugin, PluginState};

use crate::Error;
use crate::callback::{Callback, IDLE, MAX_TRACK_DELAY, NONE_BACK, Probe, TrackSend};
use crate::convert::{self, Converted};
use crate::edge::{self, AUX, Plug, Plugs, Side};
use crate::insert::{Instance, Marked, Silent, TEST_BUNDLE, TestInstance, Vst3};
use crate::jam;
use crate::null::Null;
use crate::os::{self, Mapping};
use crate::shm::{DEVICE_CLOSED, DEVICE_OPENING, DEVICE_RUNNING};
use crate::wire::{
    self, AuxSource, BackendKind, DeviceEntry, DeviceSpec, EngineEvent, GateSpec, InputPick, InputSpec, InsertSpec,
    LIVE_PLUGINS, LivePlugin, LivePlugins, MixSpec, OutputSpec, Request, SlotSpec, StripSpec,
};

/// How often the main thread drops garbage, copies meters and pumps editor windows when no request comes.
pub(crate) const TICK: Duration = Duration::from_millis(5);
/// The timer that runs light requests and the heartbeat inside modal loops (Windows).
const TIMER_MS: u32 = 10;
/// How often plug-in states are read for the app.
/// shortcut: every plug-in's whole state every 2 s, compared byte for byte; fine for a rack's handful, upgrade
/// to the VST3 `setDirty` / `performEdit` hints if a big state (an embedded model) shows on the main thread.
const STATE_POLL: Duration = Duration::from_secs(2);
/// After the app's pipe ends, how long the main thread gets to close the device before the process exits anyway
/// (a hung plug-in mustn't keep an orphaned engine holding the interface).
const ORPHAN_GRACE: Duration = Duration::from_secs(3);
/// A side that started while the device took no plugs (it stalled): the side is stopped again.
const STALLED: &str = "The audio device isn't running now: pick it again.";
/// An aux device that stopped by itself is reopened once; stopped again within this, it waits for the user (today's).
const REOPEN_AGAIN: Duration = Duration::from_secs(10);

/// A built slot: its plug-in instance, with the token its processor holds.
struct Slot {
    instance: Box<dyn Instance>,
    token: Arc<()>,
    /// Its id in `last-plugins.json` and the crash marker.
    id: u32,
    uid: String,
    name: String,
    /// Waiting for its processor to come back, to be activated again (its latency or buses changed).
    reactivate: bool,
}

type Receiver = mpsc::Receiver<Result<Request, String>>;

type Rack = [Option<Slot>; SLOTS];

/// Set while a strip is off the call (Send off, or Mute), by the pipe's thread the moment it reads so.
type Cut = Arc<AtomicBool>;

/// The open device.
struct Running {
    controller: Controller,
    /// Dropped last: stopping the device drops the callback and so the engine.
    stream: Box<dyn Stream>,
    /// Its name and API, for what the strip says when it stops.
    name: String,
    api: Api,
    /// Hands the callback its aux readers and the output elsewhere.
    plugs: Plugs,
    /// Its block in 48 kHz frames: what a side ring's reader steers around.
    block: usize,
    /// The inputs it opened with.
    inputs: u16,
    /// Its name and path (ASIO, WASAPI shared…): what a measured round trip is kept under.
    key: String,
}

/// Measured round trips, as what each adds to its device's reported latency (samples), by [`Running::key`].
const ROUND_TRIPS: &str = "round-trips.json";

/// The engine process's state, owned by its main thread.
#[allow(clippy::struct_excessive_bools)] // independent settings it keeps for a reopen
struct Host {
    shared: Arc<Mapping>,
    state_dir: PathBuf,
    test_inserts: bool,
    events: File,
    strips: Vec<StripSpec>,
    monitor: (bool, usize),
    first_output: Arc<AtomicUsize>,
    /// Per strip, per slot, while a device runs: `Some` once built (a bypassed slot that was never on stays
    /// `None`, unloaded).
    live: Vec<Rack>,
    /// Plug-ins whose processor is still out (in the engine or its garbage ring): dropped once it's back.
    retired: Vec<Slot>,
    run: Option<Running>,
    /// Commands the engine's ring had no room for yet.
    pending: VecDeque<Command>,
    /// Requests waiting for the main loop (a load can't run inside a modal loop); in order.
    deferred: VecDeque<Result<Request, String>>,
    next_id: u32,
    /// Each strip's gate settings, shared with its gate on the audio thread (`None`: built without one).
    gates: Vec<Option<GateParams>>,
    /// Protect from clipping on the tracks to friends.
    protect: bool,
    /// The voice track goes out as it is (a lone plain mic).
    direct: bool,
    /// Each device API's last list: an ASIO driver can't be listed while one is open (listing loads them all).
    listed: Vec<(BackendKind, Vec<DeviceEntry>)>,
    /// The round trip's probe, shared with each callback (#934), and whether an answer is awaited.
    probe: Arc<Probe>,
    measuring: bool,
    /// The track bus's Send and its delay, shared with each callback.
    track_send: Arc<TrackSend>,
    /// The jam song's level (f32 bits), shared with each callback.
    song_out: Arc<AtomicU32>,
    /// The open asked last (`Open` or `OpenInput`), for a driver reset to reopen it.
    opening: Option<Request>,
    /// The app's requests: an open that blocks looks for a close or another open sent meanwhile.
    rx: Rc<Receiver>,
    /// The strips' [`Cut`]s, and those of each layout still to come, in order.
    cuts: Vec<Cut>,
    next_cuts: mpsc::Receiver<Vec<Cut>>,
    polled: Instant,
    /// The jam song and its transport.
    jam: jam::Control,
    /// The backing track (the Song strip).
    backing: crate::backing::Control,
    /// Rebounces under way.
    renders: Vec<crate::render::Running>,
    /// What plays into each aux slot, and what runs for it while a device does.
    aux: [Option<AuxSource>; AUX],
    sides: [Option<Side>; AUX],
    /// When each aux slot's device was last reopened after it stopped by itself.
    reopened: [Option<Instant>; AUX],
    /// Where the monitor pair plays when not on the device, and what runs for it.
    output: Option<OutputSpec>,
    out_side: Option<Side>,
}

/// Runs the engine process until the app closes its stdin. Arguments: `--shm <name>` (made by the client),
/// `--events <pipe>` (where events go), `--state <folder>` (for `last-plugins.json`), and `--test-inserts` to
/// allow the test-only inserts; or `--render <job.json>`: one rack over one file, then it ends (`Rack::render`);
/// `--null-silent <file>` silences the null device's tone while that file exists.
#[allow(clippy::too_many_lines, reason = "the process's setup in order, read top to bottom")]
pub fn serve(args: impl IntoIterator<Item = String>) -> Result<(), Error> {
    let mut render = None;
    let (mut shm, mut events, mut state_dir, mut test_inserts) = (None, None, None, false);
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--shm" => shm = args.next(),
            "--events" => events = args.next(),
            "--state" => state_dir = args.next().map(PathBuf::from),
            "--test-inserts" => test_inserts = true,
            "--render" => render = args.next().map(PathBuf::from),
            "--null-silent" => crate::null::silent_while(
                args.next()
                    .ok_or_else(|| Error::Args("--null-silent needs a file".into()))?
                    .into(),
            ),
            _ => return Err(Error::Args(format!("unknown argument {a}"))),
        }
    }
    if let Some(job) = render {
        return crate::rack::child(&job, test_inserts);
    }
    let shm = shm.ok_or_else(|| Error::Args("--shm is required".into()))?;
    let events = os::events_from_arg(&events.ok_or_else(|| Error::Args("--events is required".into()))?)?;
    let state_dir = state_dir.ok_or_else(|| Error::Args("--state is required".into()))?;
    let shared = Arc::new(Mapping::open(&shm)?);
    // The supervisor read the last engine's markers before starting this one.
    shared.running.store(0, Release);
    shared.loading.store(0, Release);
    shared.slow.store(0, Release);
    shared.jam_playing.store(0, Release);
    shared.backing_pos.store(0, Release);
    shared.backing_len.store(0, Release);
    shared.backing_playing.store(0, Release);
    shared.backing_status.store(0, Release);
    shared.backing_peak.store(0, Release);
    // Ours from now: what a dead engine left in the rings goes, and friends' backlog isn't played late.
    shared.call.reset_writer();
    shared.instrument.reset_writer();
    shared.played.reset_writer();
    for f in &shared.friends {
        f.ring.reset_reader();
    }
    for v in &shared.voices {
        v.ring.reset_reader();
    }

    let (tx, rx) = mpsc::channel();
    let (cuts, next_cuts) = mpsc::channel();
    std::thread::Builder::new()
        .name("pf-engine-pipe".into())
        .spawn(move || {
            let mut stdin = io::stdin().lock();
            let mut mutes = Mutes::new(cuts);
            loop {
                let next = match wire::read::<Request>(&mut stdin) {
                    Ok(Some(r)) => {
                        mutes.read(&r);
                        Ok(r)
                    }
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => Err(e.to_string()),
                    Ok(None) | Err(_) => break, // the app closed the pipe (or died): quit, as pf-host did
                };
                if tx.send(next).is_err() {
                    return;
                }
            }
            drop(tx);
            std::thread::sleep(ORPHAN_GRACE);
            std::process::exit(0); // the main thread is stuck: never stay behind holding the interface
        })?;

    let rx = Rc::new(rx);
    let host = Rc::new(RefCell::new(Host {
        shared: Arc::clone(&shared),
        state_dir,
        test_inserts,
        events,
        strips: Vec::new(),
        monitor: (false, 0),
        first_output: Arc::new(AtomicUsize::new(0)),
        live: Vec::new(),
        retired: Vec::new(),
        run: None,
        pending: VecDeque::new(),
        deferred: VecDeque::new(),
        next_id: 1,
        gates: Vec::new(),
        protect: true,
        direct: false,
        listed: Vec::new(),
        opening: None,
        probe: Arc::default(),
        track_send: Arc::default(),
        song_out: Arc::new(AtomicU32::new(1f32.to_bits())),
        measuring: false,
        rx: Rc::clone(&rx),
        cuts: Vec::new(),
        next_cuts,
        polled: Instant::now(),
        jam: jam::Control::start()?,
        backing: crate::backing::Control::start()?,
        renders: Vec::new(),
        aux: [const { None }; AUX],
        sides: [const { None }; AUX],
        reopened: [None; AUX],
        output: None,
        out_side: None,
    }));
    {
        let (host, shared) = (Rc::clone(&host), Arc::clone(&shared));
        os::start_timer(
            TIMER_MS,
            Box::new(move || {
                shared.beat.fetch_add(1, Relaxed); // the thread pumps: alive, even inside a modal loop
                if let Ok(mut h) = host.try_borrow_mut() {
                    h.light();
                }
            }),
        );
    }
    // AppKit's launch (Mac) takes ~300 ms, seconds under load: here, before the first beat, it has the start-up's
    // watchdog time, and no request waits through it with a device open (#1267: a hang kill lost a rebounce)
    os::pump_windows();
    host.borrow_mut().emit(&EngineEvent::Ready);
    loop {
        let got = rx.recv_timeout(TICK);
        let mut h = host.borrow_mut();
        match got {
            Ok(message) => h.deferred.push_back(message),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(message) = rx.try_recv() {
            h.deferred.push_back(message);
        }
        while let Some(message) = h.deferred.pop_front() {
            h.handle_message(message);
        }
        h.tick(true);
        drop(h);
        os::pump_windows(); // never inside a borrow: a modal loop in here runs the timer, which borrows
    }
    host.borrow_mut().close();
    Ok(())
}

impl Host {
    /// From the timer: the requests that load nothing, in order, and the meters. Anything after one that needs
    /// the main loop waits for it too, so order holds.
    fn light(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            let light = match &message {
                Ok(
                    Request::Mix { .. }
                    | Request::Monitor { .. }
                    | Request::Protect { .. }
                    | Request::TrackSend { .. }
                    | Request::SongOut { .. }
                    | Request::Direct { .. }
                    | Request::JamSong { .. }
                    | Request::JamPlay { .. }
                    | Request::JamPlayAt { .. }
                    | Request::JamGroupClick { .. }
                    | Request::JamStop
                    | Request::JamSeek { .. }
                    | Request::JamLoop { .. }
                    | Request::JamClick { .. }
                    | Request::JamRecord { .. }
                    | Request::Backing { .. }
                    | Request::BackingSet { .. }
                    | Request::BackingSeek { .. },
                )
                | Err(_) => true,
                Ok(Request::Gate { strip, .. }) => self.gates.get(*strip).is_some_and(Option::is_some),
                Ok(Request::Bypass { strip, slot, .. }) => self.built(*strip, *slot),
                Ok(_) => false,
            };
            if light && self.deferred.is_empty() {
                self.handle_message(message);
            } else {
                self.deferred.push_back(message);
            }
        }
        self.tick(false);
    }

    fn handle_message(&mut self, message: Result<Request, String>) {
        match message {
            Ok(request) => self.handle(request),
            Err(reason) => self.fail("request", None, reason),
        }
    }

    fn handle(&mut self, request: Request) {
        match request {
            Request::Devices { backend } => self.slow(|h| h.devices(backend)),
            Request::Open { device } => self.opens(|h| h.open(&device)),
            Request::OpenInput { input } => self.opens(|h| h.open_input(&input)),
            Request::Measure { output, input } => {
                if self.run.is_some() {
                    self.probe.ask(output, input);
                    self.measuring = true;
                } else {
                    self.fail("measure", None, "no device is open".into());
                }
            }
            Request::Close => {
                self.opening = None;
                self.shared.device.store(DEVICE_CLOSED, Release);
                self.slow(Self::close);
            }
            Request::Strips { strips } => {
                self.cuts = self.next_cuts.try_recv().unwrap_or_default();
                self.set_strips(strips);
            }
            Request::Mix { strip, mix } => {
                if let Some(s) = self.strips.get_mut(strip) {
                    s.mix = mix;
                    self.send(Command::Mix {
                        strip: StripIndex(strip),
                        mix: mix.to_mix(),
                    });
                }
            }
            Request::Gate { strip, gate } => self.gate(strip, gate),
            Request::Protect { on } => {
                self.protect = on;
                self.send(Command::Protect { on });
            }
            Request::TrackSend { on } => self.track_send.on.store(on, Relaxed),
            Request::SongOut { gain } => {
                let gain = if gain.is_finite() { gain.clamp(0.0, 2.0) } else { 1.0 };
                self.song_out.store(gain.to_bits(), Relaxed);
            }
            Request::Direct { on } => {
                self.direct = on;
                self.send(Command::Direct { on });
            }
            Request::Monitor { on, first_output } => {
                self.monitor = (on, first_output);
                self.send_monitor();
            }
            Request::Aux { slot, source } => {
                if slot >= AUX {
                    return self.fail("aux", None, format!("aux slots are 0 to {}", AUX - 1));
                }
                self.aux[slot] = source;
                self.reopened[slot] = None; // picked again: a later stop is reopened once more
                self.slow(|h| h.start_aux(slot, None));
            }
            Request::Output { output } => {
                self.output = output;
                self.slow(Self::start_output);
            }
            Request::Place { strip, slot, insert } => self.place(strip, slot, insert),
            Request::Bypass { strip, slot, on } => self.bypass(strip, slot, on),
            Request::OpenEditor { strip, slot } => self.open_editor(strip, slot),
            Request::Reorder { strip, order } => self.reorder(strip, &order),
            Request::Move { from, to } => self.move_slots(from, to),
            Request::JamSong { .. }
            | Request::JamPlay { .. }
            | Request::JamPlayAt { .. }
            | Request::JamGroupClick { .. }
            | Request::JamStop
            | Request::JamSeek { .. }
            | Request::JamLoop { .. }
            | Request::JamClick { .. }
            | Request::JamRecord { .. } => self.jam.request(request),
            Request::Backing { path } => self.backing.load(path, &self.shared),
            Request::BackingSet { playing, looped, gain } => self.backing.set(playing, looped, gain),
            Request::BackingSeek { to } => self.backing.seek(to, &self.shared),
            // its plug-ins load here: marked slow, so the watchdog gives a heavy one its time
            Request::JamRender(r) => self.slow(|h| h.render(r)),
            Request::JamArm { takes, adjust } => {
                let strips = &self.strips;
                let mono = |i: usize| strips.get(i).is_some_and(|s| matches!(s.input, InputSpec::Mono(_)));
                // a strip on a running aux source comes in through it (a silent slot: as the device, nothing to place)
                let (sides, block) = (&self.sides, self.run.as_ref().map_or(0, |r| r.block));
                let aux = |i: usize| match strips.get(i)?.input {
                    InputSpec::Aux(k) => sides.get(k)?.as_ref().map(|s| s.delay(block)),
                    _ => None,
                };
                self.jam.arm(takes, adjust, mono, aux);
            }
        }
    }

    /// A rebounce: a second instance of each plug-in on the strip, with the live one's state now, run apart.
    fn render(&mut self, r: wire::JamRender) {
        crate::render::mark_started(&r.out); // before any plug-in loads: one that crashes the engine ends this one
        let Some(strip) = self.strips.get(r.strip) else {
            return crate::render::refuse(&r.out, "That track has no rack.");
        };
        let token = Arc::new(());
        let (mut instances, mut chain) = (Vec::new(), Vec::new());
        for (k, spec) in strip.slots.iter().enumerate() {
            let Some(spec) = spec.as_ref().filter(|s| !s.bypass) else {
                continue;
            };
            let mut insert = spec.insert.clone();
            let live = self.live.get(r.strip).and_then(|l| l.get(k)?.as_ref());
            if let Some(state) = live.filter(|s| s.uid == spec.uid).and_then(|s| s.instance.state()) {
                set_state(&mut insert, &state);
            }
            let made = self.load(&insert).and_then(|mut i| {
                let p = i.activate(token.clone())?;
                Ok((i, p))
            });
            match made {
                Ok((i, p)) => {
                    instances.push(i);
                    chain.push(p);
                }
                Err(e) => {
                    drop(chain); // the processors before their instances
                    return crate::render::refuse(&r.out, &format!("{} won't load for a rebounce: {e}", spec.name));
                }
            }
        }
        self.renders.push(crate::render::start(r, instances, token, chain));
    }

    /// Runs `f` marked slow, so the watchdog gives a driver's open or close its time.
    fn slow(&mut self, f: impl FnOnce(&mut Self)) {
        self.shared.slow.store(1, Release);
        f(self);
        self.shared.unmark(&self.shared.slow);
    }

    /// Opens a device with `f`, telling the app meanwhile and how it went.
    fn opens(&mut self, f: impl FnOnce(&mut Self)) {
        self.shared.device.store(DEVICE_OPENING, Release);
        self.slow(f);
        let next = |m: &Result<Request, String>| matches!(m, Ok(Request::Open { .. } | Request::OpenInput { .. }));
        let now = if self.run.is_some() {
            DEVICE_RUNNING
        } else if self.deferred.iter().any(next) {
            DEVICE_OPENING // cancelled by the one sent after it
        } else {
            DEVICE_CLOSED
        };
        self.shared.device.store(now, Release);
    }

    fn devices(&mut self, kind: BackendKind) {
        match self.list(kind) {
            Ok(devices) => self.emit(&EngineEvent::Devices { backend: kind, devices }),
            Err(reason) => self.fail("devices", None, reason),
        }
    }

    /// A device API's devices, kept; while its device is open and it can't list (ASIO), the last list.
    fn list(&mut self, kind: BackendKind) -> Result<Vec<DeviceEntry>, String> {
        let listed = match backend(kind)?.devices() {
            Ok(listed) => listed,
            Err(pf_audio_io::Error::DeviceBusy) => {
                return self
                    .listed
                    .iter()
                    .find(|(k, _)| *k == kind)
                    .map(|(_, d)| d.clone())
                    .ok_or_else(|| pf_audio_io::Error::DeviceBusy.to_string());
            }
            Err(e) => return Err(e.to_string()),
        };
        let (default, input) = (default_output(kind), default_input(kind));
        let devices: Vec<DeviceEntry> = listed
            .into_iter()
            .map(|d| DeviceEntry {
                default_output: default.as_deref() == Some(d.id.0.as_str()),
                default_input: input.as_deref() == Some(d.id.0.as_str()),
                id: d.id.0,
                name: d.name,
                inputs: d.inputs,
                outputs: d.outputs,
                sample_rates: d.sample_rates.iter().map(|r| r.0).collect(),
                buffer_sizes: d.buffer_sizes.iter().map(|b| b.frames() as u32).collect(),
                input_names: d.input_names,
            })
            .collect();
        self.listed.retain(|(k, _)| *k != kind);
        self.listed.push((kind, devices.clone()));
        Ok(devices)
    }

    fn open(&mut self, device: &DeviceSpec) {
        self.close();
        self.opening = Some(Request::Open { device: device.clone() });
        if !self.listed.iter().any(|(k, _)| *k == device.backend) {
            let _ = self.list(device.backend); // now, while it can: an open ASIO driver can't be listed
        }
        let api = match device.backend {
            BackendKind::Asio => Api::Asio,
            BackendKind::CoreAudio => Api::CoreAudio,
            _ => Api::WindowsAudio,
        };
        let opening = buffer(device.buffer).and_then(|buffer| Ok((backend(device.backend)?, buffer)));
        let (b, buffer) = match opening {
            Ok(o) => o,
            Err(reason) => return self.fail("open", None, reason),
        };
        let config = StreamConfig {
            sample_rate: SampleRate(device.sample_rate),
            buffer,
            inputs: device.inputs,
            outputs: device.outputs,
        };
        let id = DeviceId(device.id.clone());
        self.run_on(device.id.clone(), api, None, |make| {
            at_48k(config, make, |config, make| {
                Ok(Opened {
                    stream: b.open(&id, config, make())?,
                    path: b.name(),
                    config,
                    refused: None,
                })
            })
            .map_err(|e| e.to_string())
        });
    }

    /// Opens a Low latency strip's input as today's app does (`pf_audio_io::policy`): which device, which API,
    /// exclusive or shared, and the words when it can't.
    fn open_input(&mut self, input: &InputPick) {
        self.close();
        self.opening = Some(Request::OpenInput { input: input.clone() });
        let listed = |kind| backend(kind).and_then(|b| b.devices().map_err(|e| e.to_string()));
        let endpoints_api = if input.backend == BackendKind::CoreAudio {
            Api::CoreAudio
        } else {
            Api::WindowsAudio
        };
        // no inputs asked (only app or cable strips): an output alone clocks them, so they play and record (#1323)
        let outs_only = input.inputs == 0;
        // nothing of ours is open now, so ASIO can list
        let asio = if cfg!(windows) && input.backend == BackendKind::Wasapi && !outs_only {
            listed(BackendKind::Asio).unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut endpoints: Vec<DeviceInfo> = match listed(input.backend) {
            Ok(all) => all
                .into_iter()
                .filter(|d| if outs_only { d.outputs >= 2 } else { d.inputs > 0 })
                .collect(),
            Err(reason) => return self.fail("open", None, reason),
        };
        if !outs_only {
            policy::default_first(&mut endpoints, default_input(input.backend).as_deref());
        }
        let others: Vec<&str> = input.others.iter().map(String::as_str).collect();
        let picked = if outs_only {
            let default = default_output(input.backend);
            (endpoints.iter().find(|d| Some(&d.id.0) == default.as_ref()))
                .or(endpoints.first())
                .map(Pick::WindowsAudio)
        } else {
            // the system's default, by its name now
            let default = (policy::is_default(&input.label))
                .then(|| default_input(input.backend))
                .flatten()
                .and_then(|id| endpoints.iter().find(|d| d.id.0 == id));
            let label = default.map_or(input.label.as_str(), |d| &d.name);
            // the default's is the one it is now, whatever the app listed
            let id = default.map_or(input.id.as_str(), |d| &d.id.0);
            policy::device_for(label, id, &asio, &endpoints, &others)
        };
        let (device, api, kind) = match picked {
            Some(Pick::Asio(d)) => (d.clone(), Api::Asio, BackendKind::Asio),
            Some(Pick::WindowsAudio(d)) => (d.clone(), endpoints_api, input.backend),
            None if !input.label.is_empty() && !endpoints.is_empty() => {
                return self.fail("open", None, format!("{} isn't plugged in", input.label));
            }
            None => {
                let reason = format!("{} {}", policy::NO_DEVICE, policy::no_device_how(endpoints_api));
                return self.fail("open", None, reason);
            }
        };
        // the app asks before it knows which device this is (a fresh strip: a Mac's built-in mic is 1 in, 0 out)
        let (inputs, outputs) = policy::channels(&device, input.inputs, input.outputs);
        let config = match buffer(input.buffer) {
            Ok(buffer) => StreamConfig {
                sample_rate: SampleRate(input.sample_rate),
                buffer,
                inputs,
                outputs,
            },
            Err(reason) => return self.fail("open", None, reason),
        };
        let name = device.name.clone();
        let driver = (kind == BackendKind::Asio).then_some((device.inputs, device.outputs));
        self.run_on(device.name.clone(), api, driver, |make| {
            #[cfg(windows)]
            if kind == BackendKind::Wasapi {
                let mics: Vec<&str> = input.browser_mics.iter().map(String::as_str).collect();
                let shared = policy::must_share(
                    &device.name,
                    input.output.as_deref(),
                    input.shared,
                    &mics,
                    &input.friends_output,
                );
                return at_48k(config, make, |config, make| {
                    pf_audio_io::windows::open_windows_audio(&device.id, config, shared, make)
                })
                .map_err(|e| policy::open_failed(&name, api, &e));
            }
            let b = backend(kind)?;
            at_48k(config, make, |config, make| {
                Ok(Opened {
                    stream: b.open(&device.id, config, make())?,
                    path: b.name(),
                    config,
                    refused: None,
                })
            })
            .map_err(|e| policy::open_failed(&name, api, &e))
        });
    }

    /// Runs the strips on what `open` opens; `open` calls `make` once per try, and the last try's engine is the
    /// one that runs. A close or another open sent while it blocked cancels it, in order.
    #[allow(clippy::too_many_lines, reason = "an open in order, read top to bottom")]
    fn run_on(
        &mut self,
        name: String,
        api: Api,
        driver: Option<(u16, u16)>,
        open: impl FnOnce(&mut dyn FnMut() -> Box<dyn AudioCallback>) -> Result<Opened, String>,
    ) {
        let mut controller = None;
        let mut jam_ends = None;
        let mut plugs = None;
        let opened = {
            let (shared, first_output, probe, jam) = (&self.shared, &self.first_output, &self.probe, &self.jam);
            let (track_send, song_out) = (&self.track_send, &self.song_out);
            let backing = &mut self.backing;
            let mut make = || -> Box<dyn AudioCallback> {
                let (engine, mut c) = Engine::new();
                let outs = [c.take_call_out(), c.take_instrument_out()];
                let racks = c.take_jam_out();
                controller = Some(c);
                let (ends, player) = jam.player();
                jam_ends = Some(ends);
                let callback = Callback::new(
                    engine,
                    outs,
                    Arc::clone(shared),
                    Arc::clone(first_output),
                    Arc::clone(probe),
                )
                .with_jam(player)
                .with_racks(racks)
                .with_backing(backing.player(shared))
                .with_track_send(Arc::clone(track_send))
                .with_song_out(Arc::clone(song_out));
                let (edge, p) = edge::edge(Box::new(callback));
                plugs = Some(p);
                Box::new(edge)
            };
            open(&mut make)
        };
        while let Ok(message) = self.rx.try_recv() {
            self.deferred.push_back(message);
        }
        let superseded = self
            .deferred
            .iter()
            .any(|m| matches!(m, Ok(Request::Open { .. } | Request::OpenInput { .. } | Request::Close)));
        if superseded {
            return; // dropping it closes it; the next one runs next
        }
        match (opened, controller.zip(plugs)) {
            (Ok(opened), Some((controller, plugs))) => {
                let reported_latency_frames = opened.stream.reported_latency_frames();
                let rate = opened.config.sample_rate.0.max(1);
                // the driver's input + output, at 48 kHz; the output its own where the driver says it, else half
                let to_48k = |f: u32| f64::from(f) * 48_000.0 / f64::from(rate);
                let reported = reported_latency_frames.map_or(0.0, to_48k);
                let output = opened
                    .stream
                    .reported_output_latency_frames()
                    .map_or(reported / 2.0, to_48k);
                let (conv_in, conv_out) = convert::delays(opened.config);
                let key = format!("{name} · {}", opened.path);
                let latency = jam::Latency {
                    take: reported + (conv_in + conv_out) as f64,
                    output: output as u64 + conv_out,
                    measured: (self.round_trips().get(&key).copied().unwrap_or(0.0))
                        .clamp(-jam::MEASURED_MAX, jam::MEASURED_MAX),
                };
                let path = if opened.config.sample_rate == SampleRate::ENGINE {
                    opened.path.to_owned()
                } else {
                    format!("{} · {} kHz (converted to 48)", opened.path, f64::from(rate) / 1000.0)
                };
                let block = edge::block(&opened);
                self.run = Some(Running {
                    controller,
                    stream: opened.stream,
                    name: name.clone(),
                    api,
                    plugs,
                    block,
                    inputs: opened.config.inputs,
                    key,
                });
                self.emit(&EngineEvent::Picked {
                    device: name,
                    path,
                    refused: opened.refused,
                    driver,
                });
                self.shared.meters.put_dropouts(0); // the new stream counts from 0
                self.emit(&EngineEvent::Opened {
                    reported_latency_frames,
                    sample_rate: rate,
                });
                self.build_all();
                for k in 0..AUX {
                    self.start_aux(k, None);
                }
                self.start_output(); // and the monitor, on whichever pair
                self.send(Command::Protect { on: self.protect });
                self.send(Command::Direct { on: self.direct });
                self.track_delay(latency.take + latency.measured);
                if let Some(ends) = jam_ends {
                    self.jam.opened(ends, latency);
                }
            }
            (Ok(_), None) => self.fail("open", None, "the backend opened without a callback".into()),
            (Err(reason), _) => self.fail("open", None, reason),
        }
    }

    /// Stops the device; its engine and inserts go with it, and the plug-ins behind them once they're gone.
    fn close(&mut self) {
        // where the song was, before another device's callback writes its own (#1363's review)
        let pos = self.run.take().map(|_| self.shared.jam_pos.load(Relaxed));
        // after the device: its callback held their readers and writer
        self.sides = [const { None }; AUX];
        self.out_side = None;
        self.jam.closed(pos);
        // nothing plays now: the app reads a stopped song until a device runs it again (#1245)
        self.shared.jam_playing.store(0, Relaxed);
        self.probe.ask.store(0, Relaxed);
        if std::mem::take(&mut self.measuring) {
            self.fail("measure", None, "the device closed".into());
        }
        self.pending.clear();
        let live = std::mem::take(&mut self.live);
        self.retired.extend(live.into_iter().flatten().flatten());
        self.retire();
        self.write_live(None);
    }

    /// Starts aux slot `k`'s source again on the running device (its old one stopped first: a device opens once),
    /// or empties the slot; `lost`: why it stopped by itself, said instead if it can't start again.
    fn start_aux(&mut self, k: usize, lost: Option<String>) {
        if self.run.is_none() || (self.aux[k].is_none() && self.sides[k].is_none()) {
            return;
        }
        self.sides[k] = None;
        let (steer, started) = match self.aux[k].as_ref().map(edge::start_in) {
            Some(Ok((side, steer))) => (Some(steer), Some(Ok(side))),
            Some(Err(reason)) => (None, Some(Err(reason))),
            None => (None, None),
        };
        let plugged = self.run.as_mut().is_some_and(|r| r.plugs.plug(Plug::In(k, steer)));
        match started {
            Some(Ok(side)) if plugged => {
                let name = side.name.clone();
                self.sides[k] = Some(side);
                self.emit(&EngineEvent::AuxRunning { slot: k, name });
            }
            Some(Ok(_)) => self.fail("aux", Some((k, 0)), lost.unwrap_or_else(|| STALLED.into())),
            Some(Err(reason)) => self.fail("aux", Some((k, 0)), lost.unwrap_or(reason)),
            None => {}
        }
    }

    /// Starts the output elsewhere again on the running device, or puts the monitor pair back on the device.
    fn start_output(&mut self) {
        let Some(block) = self.run.as_ref().map(|r| r.block) else {
            return;
        };
        let was = self.out_side.take().is_some();
        let (ring, started) = match self.output.as_ref().map(|o| edge::start_out(o, block)) {
            Some(Ok((side, ring))) => (Some(ring), Some(Ok(side))),
            Some(Err(reason)) => (None, Some(Err(reason))),
            None => (None, None),
        };
        let plugged = (!was && ring.is_none()) || self.run.as_mut().is_some_and(|r| r.plugs.plug(Plug::Out(ring)));
        match started {
            Some(Ok(side)) if plugged => {
                let name = side.name.clone();
                self.out_side = Some(side);
                self.emit(&EngineEvent::OutputRunning { name });
            }
            Some(Ok(_)) => self.fail("output", None, STALLED.into()),
            Some(Err(reason)) => self.fail("output", None, reason),
            None => {}
        }
        self.send_monitor();
    }

    /// The monitor to the engine, on the device's pair, or on the pair the output elsewhere takes.
    fn send_monitor(&mut self) {
        let (on, pair) = self.monitor;
        let first_output = if self.out_side.is_some() { 0 } else { pair };
        self.first_output.store(first_output, Release);
        self.send(Command::Monitor { on, first_output });
        self.jam.monitor_late(self.out_side.as_ref().map(Side::late));
    }

    /// Drops a side whose device stopped by itself, and says so.
    fn check_sides(&mut self) {
        for k in 0..AUX {
            if let Some(why) = self.sides[k].as_ref().and_then(Side::stopped) {
                self.sides[k] = None;
                if let Some(r) = &mut self.run {
                    r.plugs.plug(Plug::In(k, None));
                }
                // unplugged or moved off 48 kHz: reopened once (at its new rate), else the strips say why
                let now = Instant::now();
                if reopen(self.reopened[k], now) {
                    self.reopened[k] = Some(now);
                    self.slow(|h| h.start_aux(k, Some(why)));
                } else {
                    self.fail("aux", Some((k, 0)), why);
                }
            }
        }
        if let Some(why) = self.out_side.as_ref().and_then(Side::stopped) {
            self.out_side = None;
            if let Some(r) = &mut self.run {
                r.plugs.plug(Plug::Out(None));
            }
            self.send_monitor();
            self.fail("output", None, why);
        }
    }

    /// Builds every strip from its spec (a new device: nothing to carry).
    fn build_all(&mut self) {
        let specs = std::mem::take(&mut self.strips);
        let carry = specs.iter().map(|_| None).collect();
        self.build(specs, carry, &[]);
    }

    /// The app's strips. A strip whose rack is unchanged takes over a running one's plug-ins (pf-audio's
    /// `carrying`): they keep running, state, editor and all, and nothing reloads. The rest are built.
    fn set_strips(&mut self, new: Vec<StripSpec>) {
        if new.len() > MAX_STRIPS {
            return self.fail("strips", None, format!("more than {MAX_STRIPS} strips"));
        }
        self.jam.stems(new.iter().map(|s| s.input));
        if self.run.is_none() {
            self.strips = new;
            return;
        }
        let old_specs = std::mem::take(&mut self.strips);
        let mut old: Vec<Option<Rack>> = std::mem::take(&mut self.live).into_iter().map(Some).collect();
        let mut carry: Vec<Option<(usize, Rack)>> = new.iter().map(|_| None).collect();
        // the same place first, then anywhere: a strip added above the others still keeps theirs
        for anywhere in [false, true] {
            for (i, spec) in new.iter().enumerate() {
                if carry[i].is_some() {
                    continue;
                }
                let found = (0..old.len()).find(|&j| {
                    (anywhere || j == i) && old[j].is_some() && old_specs.get(j).is_some_and(|o| same_rack(o, spec))
                });
                if let Some(j) = found {
                    carry[i] = old[j].take().map(|rack| (j, rack));
                }
            }
        }
        // What isn't carried leaves the layout now (it runs until the swap, listed as on its way out).
        self.retired.extend(old.into_iter().flatten().flatten().flatten());
        let carried_specs: Vec<_> = carry
            .iter()
            .map(|c| c.as_ref().and_then(|(j, _)| old_specs.get(*j)).cloned())
            .collect();
        self.build(new, carry, &carried_specs);
    }

    /// Builds the graph: carried strips take their running racks (and the engine's own slot specs, with the
    /// states read since), the others load their plug-ins. Then swaps it in. The carried racks are listed in
    /// `last-plugins.json` before anything loads, so a crash meanwhile still names its plug-in.
    fn build(&mut self, specs: Vec<StripSpec>, carry: Vec<Option<(usize, Rack)>>, carried: &[Option<StripSpec>]) {
        self.live.clear();
        let old_gates = std::mem::take(&mut self.gates);
        self.strips.clear();
        let mut from = Vec::with_capacity(specs.len());
        let mut tell = Vec::new();
        for (i, (mut spec, carry)) in specs.into_iter().zip(carry).enumerate() {
            if let Some((j, rack)) = carry {
                if let Some(kept) = carried.get(i).and_then(Option::as_ref) {
                    // the running plug-ins' states are the engine's: the app hears of any it hadn't yet
                    for (k, (theirs, ours)) in spec.slots.iter().zip(&kept.slots).enumerate() {
                        if let (Some(theirs), Some(ours)) = (theirs, ours)
                            && let Some(state) = state_of(&ours.insert)
                            && state_of(&theirs.insert).as_ref() != Some(&state)
                        {
                            tell.push((i, k, ours.uid.clone(), state));
                        }
                    }
                    spec.slots.clone_from(&kept.slots);
                }
                self.live.push(rack);
                from.push(Some(j));
            } else {
                self.live.push([const { None }; SLOTS]);
                from.push(None);
            }
            self.strips.push(spec);
        }
        self.write_live(None);
        self.jam.remap(&from);
        let inputs = self.run.as_ref().map_or(0, |r| r.inputs);
        let mut strips = Vec::with_capacity(from.len());
        for (i, from) in from.into_iter().enumerate() {
            let spec = self.strips[i].clone();
            let route = match spec.input.to_route() {
                // a pair whose second input the device lacks (a one-input mic): the first on both sides
                InputRoute::Stereo(c) if c + 1 == inputs => InputRoute::Mono(c),
                route => route,
            };
            let mut strip = Strip::new(route, spec.mix.to_mix());
            if let Some(cut) = self.cuts.get(i) {
                strip = strip.with_cut(Arc::clone(cut));
            }
            if spec.instrument {
                strip = strip.on_instrument_track();
            }
            if matches!(spec.input, InputSpec::Jam(_)) {
                strip = strip.on_jam_track();
            }
            let mut kept = None;
            if let Some(gate) = spec.gate {
                // a carried strip keeps its gate's settings handle: the threshold stays live
                let params = from
                    .and_then(|j| old_gates.get(j).cloned().flatten())
                    .unwrap_or_default();
                params.threshold.set(gate.threshold_db.clamp(-100.0, 0.0));
                strip = strip
                    .with_gate(params.clone(), gate.on)
                    .with_denoise(gate.strong)
                    .with_auto_level(gate.auto_level);
                kept = Some(params);
            }
            self.gates.push(kept);
            if let Some(j) = from {
                strip = strip.carrying(StripIndex(j));
            } else {
                for (k, slot) in spec.slots.iter().take(SLOTS).enumerate() {
                    if let Some(slot) = slot.as_ref().filter(|s| !s.bypass)
                        && let Some((insert, built)) = self.make(i, k, slot)
                    {
                        strip = strip.with_insert(k, insert);
                        self.live[i][k] = Some(built);
                    }
                }
            }
            strips.push(strip);
        }
        // a Send, Mute or fader moved while plug-ins loaded: the new layout starts with it, never with an older mix
        self.newest_mixes();
        let strips = (strips.into_iter().zip(&self.strips))
            .map(|(strip, spec)| strip.with_mix(spec.mix.to_mix()))
            .collect();
        if let Some(graph) = Graph::try_new(strips) {
            self.send(Command::Graph(Box::new(graph))); // never past MAX_STRIPS: checked before anything loads
        }
        self.write_live(None);
        for (strip, slot, uid, state) in tell {
            self.emit_state(strip, slot, uid, state);
        }
    }

    /// The mixes that wait their turn, up to the next layout's, into the strips' specs, and out of the queue.
    // shortcut: the layout running now keeps its faders and Hear until the plug-ins have loaded (Mute and Send off
    // don't wait: [`Mutes`]); load them off the main thread if that matters
    fn newest_mixes(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            self.deferred.push_back(message);
        }
        let mut next_layout = false;
        let strips = &mut self.strips;
        self.deferred.retain(|message| {
            next_layout |= matches!(message, Ok(Request::Strips { .. }));
            let Ok(Request::Mix { strip, mix }) = message else {
                return true;
            };
            if next_layout {
                return true;
            }
            if let Some(s) = strips.get_mut(*strip) {
                s.mix = *mix;
            }
            false
        });
    }

    fn place(&mut self, strip: usize, slot: usize, insert: Option<SlotSpec>) {
        let Some(spec) = self.strips.get_mut(strip).filter(|_| slot < SLOTS) else {
            let uid = insert.map(|s| s.uid);
            return self.fail_insert(strip, slot, uid, "no such slot".into());
        };
        if spec.slots.len() <= slot {
            spec.slots.resize(slot + 1, None);
        }
        spec.slots[slot].clone_from(&insert);
        if self.run.is_none() {
            return;
        }
        self.unbuild(strip, slot);
        let made = insert.filter(|s| !s.bypass).and_then(|s| self.make(strip, slot, &s));
        let insert = made.map(|(insert, built)| {
            self.set_live(strip, slot, Some(built));
            insert
        });
        self.write_live(None);
        self.send(Command::Edit(Edit::Place {
            at: at(strip, slot),
            insert,
        }));
    }

    /// A strip's gate, live. One built without a gate gets one through a graph swap that carries every strip's
    /// plug-ins (nothing reloads).
    fn gate(&mut self, strip: usize, gate: GateSpec) {
        let Some(spec) = self.strips.get_mut(strip) else {
            return self.fail("gate", None, "no such strip".into());
        };
        spec.gate = Some(gate);
        match self.gates.get(strip).and_then(Option::as_ref) {
            Some(params) => {
                params.threshold.set(gate.threshold_db.clamp(-100.0, 0.0));
                self.send(Command::Gate {
                    strip: StripIndex(strip),
                    on: gate.on,
                });
                self.send(Command::Noise {
                    strip: StripIndex(strip),
                    on: gate.strong,
                });
                self.send(Command::AutoLevel {
                    strip: StripIndex(strip),
                    on: gate.auto_level,
                });
            }
            None if self.run.is_some() => self.set_strips(self.strips.clone()),
            None => {}
        }
    }

    fn built(&self, strip: usize, slot: usize) -> bool {
        self.live
            .get(strip)
            .is_some_and(|l| l.get(slot).is_some_and(Option::is_some))
    }

    fn bypass(&mut self, strip: usize, slot: usize, on: bool) {
        let Some(spec) = self.strips.get_mut(strip).and_then(|s| s.slots.get_mut(slot)?.as_mut()) else {
            return;
        };
        spec.bypass = on;
        let spec = spec.clone();
        if self.built(strip, slot) {
            self.send(Command::Edit(Edit::Bypass {
                at: at(strip, slot),
                on,
            }));
        } else if !on && self.run.is_some() {
            // never loaded (it was bypassed from the start, e.g. by the crash marker): load it now
            if let Some((insert, built)) = self.make(strip, slot, &spec) {
                self.set_live(strip, slot, Some(built));
                self.write_live(None);
                self.send(Command::Edit(Edit::Place {
                    at: at(strip, slot),
                    insert: Some(insert),
                }));
            }
        }
    }

    fn reorder(&mut self, strip: usize, order: &[usize]) {
        let parsed = <[usize; SLOTS]>::try_from(order)
            .ok()
            .and_then(|o| SlotOrder::try_new(o.map(|i| u8::try_from(i).unwrap_or(u8::MAX))))
            .filter(|_| strip < self.strips.len());
        let Some(slot_order) = parsed else {
            return self.fail("reorder", None, "an order names each of 0 to 14 once".into());
        };
        let spec = &mut self.strips[strip];
        spec.slots.resize(SLOTS.max(spec.slots.len()), None);
        let mut old: Vec<_> = spec.slots.drain(..SLOTS).collect();
        let rest = std::mem::take(&mut spec.slots);
        spec.slots = order.iter().map(|&i| old[i].take()).chain(rest).collect();
        if let Some(rack) = self.live.get_mut(strip) {
            let mut was = std::mem::replace(rack, [const { None }; SLOTS]);
            for (slot, &from) in rack.iter_mut().zip(order) {
                *slot = was[from].take();
            }
        }
        if self.run.is_some() {
            self.write_live(None);
            self.send(Command::Edit(Edit::Reorder {
                strip: StripIndex(strip),
                order: slot_order,
            }));
        }
    }

    fn move_slots(&mut self, from: (usize, usize), to: (usize, usize)) {
        let ok = |(s, k): (usize, usize)| s < self.strips.len() && k < SLOTS;
        if !ok(from) || !ok(to) {
            return self.fail("move", Some(from), "no such slot".into());
        }
        for (s, _) in [from, to] {
            let slots = &mut self.strips[s].slots;
            slots.resize(SLOTS.max(slots.len()), None);
        }
        let a = self.strips[from.0].slots[from.1].take();
        let b = std::mem::replace(&mut self.strips[to.0].slots[to.1], a);
        self.strips[from.0].slots[from.1] = b;
        if self.run.is_some() {
            let a = self.live[from.0][from.1].take();
            let b = std::mem::replace(&mut self.live[to.0][to.1], a);
            self.live[from.0][from.1] = b;
            self.write_live(None);
            self.send(Command::Edit(Edit::Move {
                from: at(from.0, from.1),
                to: at(to.0, to.1),
            }));
        }
    }

    fn open_editor(&mut self, strip: usize, slot: usize) {
        let name = self
            .strips
            .get(strip)
            .and_then(|s| s.slots.get(slot)?.as_ref())
            .map(|s| s.name.clone());
        let hosted = self.live.get_mut(strip).and_then(|l| l.get_mut(slot)?.as_mut());
        let opened = match (hosted, name) {
            (Some(s), Some(name)) => s.instance.open_editor(&name),
            _ => Err("no plug-in in that slot".into()),
        };
        if let Err(reason) = opened {
            self.fail("editor", Some((strip, slot)), reason);
        }
    }

    /// Loads a slot's plug-in and its first processor, marked for the crash marker; `None` (and a `Failed`
    /// event) if it can't. `last-plugins.json` names it before the load, so a crash in the load is its own.
    fn make(&mut self, strip: usize, slot: usize, spec: &SlotSpec) -> Option<(Box<dyn Insert>, Slot)> {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        self.write_live(Some(LivePlugin {
            id,
            uid: spec.uid.clone(),
            name: spec.name.clone(),
            at: Some((strip, slot)),
        }));
        self.shared.loading.store(id, Release);
        let token = Arc::new(());
        let made = self
            .load(&spec.insert)
            .and_then(|mut instance| Ok((instance.activate(Arc::clone(&token))?, instance)));
        self.shared.unmark(&self.shared.loading);
        match made {
            Ok((inner, instance)) => {
                let marked = Marked {
                    inner,
                    shared: Arc::clone(&self.shared),
                    id,
                };
                let built = Slot {
                    instance,
                    token,
                    id,
                    uid: spec.uid.clone(),
                    name: spec.name.clone(),
                    reactivate: false,
                };
                Some((Box::new(marked), built))
            }
            Err(reason) => {
                self.fail_insert(strip, slot, Some(spec.uid.clone()), reason);
                None
            }
        }
    }

    fn load(&self, insert: &InsertSpec) -> Result<Box<dyn Instance>, String> {
        load(insert, self.test_inserts)
    }

    fn set_live(&mut self, strip: usize, slot: usize, built: Option<Slot>) {
        if let Some(s) = self.live.get_mut(strip).and_then(|l| l.get_mut(slot)) {
            *s = built;
        }
    }

    fn unbuild(&mut self, strip: usize, slot: usize) {
        if let Some(built) = self
            .live
            .get_mut(strip)
            .and_then(|l| l.get_mut(slot))
            .and_then(Option::take)
        {
            self.retired.push(built);
        }
    }

    fn send(&mut self, command: Command) {
        self.pending.push_back(command);
        self.flush();
    }

    fn flush(&mut self) {
        let Some(run) = &mut self.run else {
            self.pending.clear(); // nothing runs: the next open builds from the specs
            return;
        };
        while let Some(command) = self.pending.pop_front() {
            if let Err(command) = run.controller.send(command) {
                self.pending.push_front(command);
                return;
            }
        }
    }

    /// The main thread's round. `full` in the main loop; from the timer (maybe inside a modal loop, an editor's
    /// window procedure below us) only what touches no plug-in instance.
    fn tick(&mut self, full: bool) {
        self.shared.beat.fetch_add(1, Relaxed);
        self.flush();
        self.jam.tick();
        self.backing.tick(&self.shared);
        self.renders.retain(|r| !r.done());
        let mut events = Vec::new();
        let mut stopped = None;
        if let Some(run) = &mut self.run {
            run.controller.collect_garbage();
            run.plugs.collect();
            while let Some(event) = run.controller.event() {
                match event {
                    Event::Latency { strip, frames } => {
                        self.jam.chain(strip.0, frames);
                        events.push(EngineEvent::Latency { strip: strip.0, frames });
                    }
                }
            }
            let meters = run.controller.meters();
            for i in 0..self.strips.len() {
                if let Some(level) = meters.strip(StripIndex(i)) {
                    self.shared.meters.put_strip(i, level);
                }
            }
            self.shared.meters.put_buses(meters.call_peak(), meters.monitor_peak());
            let reduction = run.controller.take_protect_reduction_db();
            // off, its idle kernel may still read a reduction: the lamp shows none
            self.shared
                .meters
                .put_protect(if self.protect { reduction } else { 0.0 });
            self.shared.meters.put_dropouts(run.stream.stats().dropouts);
            stopped = Stopped::of(&*run.stream).map(|s| (s, run.name.clone(), run.api));
        }
        for e in &events {
            self.emit(e);
        }
        if !full {
            return;
        }
        if let Some((stopped, name, api)) = stopped {
            // before its takes are closed: the app carries a take on only when the device comes back
            let back = self.opening.is_some() && stopped.reopens_by_itself();
            let device = if back { DEVICE_OPENING } else { DEVICE_CLOSED };
            self.shared.device.store(device, Release);
            self.slow(Self::close);
            match self.opening.clone() {
                Some(again) if stopped.reopens_by_itself() => self.handle(again), // its driver reset
                _ => {
                    // closed until the user picks it again
                    self.opening = None;
                    self.emit(&EngineEvent::Ended {
                        reason: stopped.says(&name, api),
                    });
                }
            }
        }
        let answer = if self.measuring {
            self.probe.answer.swap(IDLE, Acquire)
        } else {
            IDLE
        };
        if answer != IDLE {
            self.measuring = false;
            let frames = (answer != NONE_BACK).then(|| u32::try_from(answer).unwrap_or(u32::MAX));
            if let (Some(f), Some(key)) = (frames, self.run.as_ref().map(|r| r.key.clone())) {
                let missed = self.jam.measured(f64::from(f));
                self.track_delay(f64::from(f));
                let mut trips = self.round_trips();
                trips.insert(key, missed);
                // best effort: without it this device's takes are placed by Measure only until a relaunch
                if let Ok(json) = serde_json::to_vec(&trips) {
                    let path = self.state_dir.join(ROUND_TRIPS);
                    let tmp = path.with_extension("json.tmp");
                    if std::fs::write(&tmp, json).is_ok() {
                        let _ = std::fs::rename(&tmp, &path);
                    }
                }
            }
            self.emit(&EngineEvent::RoundTrip { frames });
        }
        self.check_sides();
        self.reactivate();
        if self.polled.elapsed() >= STATE_POLL {
            self.polled = Instant::now();
            self.poll_states();
        }
        self.retire();
    }

    /// A plug-in that asked to be set up again (its latency or buses changed): its slot goes silent, and once
    /// its processor is back it's activated again into a new insert, which brings its new latency to the
    /// strip's compensation and its bypass delay.
    fn reactivate(&mut self) {
        let mut edits = Vec::new();
        let mut failed = Vec::new();
        for (i, rack) in self.live.iter_mut().enumerate() {
            for (k, slot) in rack.iter_mut().enumerate() {
                let Some(s) = slot else { continue };
                if !s.reactivate && s.instance.needs_reactivation() {
                    s.reactivate = true;
                    edits.push(Edit::Place {
                        at: at(i, k),
                        insert: Some(Box::new(Silent)),
                    });
                } else if s.reactivate && Arc::strong_count(&s.token) == 1 {
                    s.reactivate = false;
                    match s.instance.activate(Arc::clone(&s.token)) {
                        Ok(inner) => {
                            let marked = Marked {
                                inner,
                                shared: Arc::clone(&self.shared),
                                id: s.id,
                            };
                            edits.push(Edit::Place {
                                at: at(i, k),
                                insert: Some(Box::new(marked)),
                            });
                            if self
                                .strips
                                .get(i)
                                .and_then(|st| st.slots.get(k)?.as_ref())
                                .is_some_and(|sp| sp.bypass)
                            {
                                edits.push(Edit::Bypass { at: at(i, k), on: true });
                            }
                        }
                        Err(reason) => {
                            failed.push((i, k, s.uid.clone(), reason));
                            edits.push(Edit::Place {
                                at: at(i, k),
                                insert: None,
                            });
                        }
                    }
                }
            }
        }
        for edit in edits {
            self.send(Command::Edit(edit));
        }
        for (i, k, uid, reason) in failed {
            self.unbuild(i, k);
            self.fail_insert(i, k, Some(uid), reason);
        }
    }

    /// Reads each plug-in's state on this, its UI thread, and tells the app of each that changed.
    fn poll_states(&mut self) {
        let mut changed = Vec::new();
        for (i, rack) in self.live.iter().enumerate() {
            for (k, slot) in rack.iter().enumerate() {
                let Some(s) = slot else { continue };
                let Some(state) = s.instance.state() else { continue };
                let spec = self.strips.get(i).and_then(|st| st.slots.get(k)?.as_ref());
                if spec.is_some_and(|sp| sp.uid == s.uid && state_of(&sp.insert).as_ref() != Some(&state)) {
                    changed.push((i, k, s.uid.clone(), state));
                }
            }
        }
        for (i, k, uid, state) in changed {
            if let Some(sp) = self.strips.get_mut(i).and_then(|st| st.slots.get_mut(k)?.as_mut()) {
                set_state(&mut sp.insert, &state);
            }
            self.emit_state(i, k, uid, state);
        }
    }

    fn emit_state(&mut self, strip: usize, slot: usize, uid: String, state: PluginState) {
        let event = EngineEvent::State {
            strip,
            slot,
            uid,
            component: state.component,
            controller: state.controller,
        };
        if let Err(e) = self.try_emit(&event) {
            // too big to send: the app keeps the last one it had (and saves that)
            self.fail("state", Some((strip, slot)), e.to_string());
        }
    }

    /// Releases the plug-ins whose processor has come back and been dropped (the processor must go first).
    fn retire(&mut self) {
        let before = self.retired.len();
        self.retired.retain(|s| Arc::strong_count(&s.token) > 1);
        if self.retired.len() != before {
            self.write_live(None);
        }
    }

    /// Rewrites `last-plugins.json` whole, through a rename: a crash mid-write leaves the last good one.
    fn write_live(&self, loading: Option<LivePlugin>) {
        let entry = |s: &Slot, at| LivePlugin {
            id: s.id,
            uid: s.uid.clone(),
            name: s.name.clone(),
            at,
        };
        let mut plugins: Vec<LivePlugin> = Vec::new();
        for (i, rack) in self.live.iter().enumerate() {
            for (k, slot) in rack.iter().enumerate() {
                plugins.extend(slot.iter().map(|s| entry(s, Some((i, k)))));
            }
        }
        plugins.extend(self.retired.iter().map(|s| entry(s, None)));
        plugins.extend(loading);
        let live = LivePlugins {
            pid: std::process::id(),
            plugins,
        };
        // best effort: without the file the supervisor just can't name a plug-in
        if let Ok(json) = serde_json::to_vec(&live) {
            let path = self.state_dir.join(LIVE_PLUGINS);
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    /// The track bus waits the device's round trip (`frames`: input plus output) before it goes to friends.
    // shortcut: a rack's own latency isn't added (the guitar is that much later still); add it if anyone hears it
    fn track_delay(&mut self, frames: f64) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to the line's frames
        let frames = frames.clamp(0.0, MAX_TRACK_DELAY as f64) as usize;
        self.track_send.delay.store(frames, Relaxed);
        self.emit(&EngineEvent::TrackDelay { frames: frames as u32 });
    }

    /// What Measure found each device's report misses ([`ROUND_TRIPS`]); none when it can't be read.
    fn round_trips(&self) -> std::collections::BTreeMap<String, f64> {
        std::fs::read(self.state_dir.join(ROUND_TRIPS))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn try_emit(&mut self, event: &EngineEvent) -> io::Result<()> {
        wire::write(&mut self.events, event)
    }

    fn emit(&mut self, event: &EngineEvent) {
        let _ = self.try_emit(event); // the app gone: stdin closes next and we quit
    }

    fn fail(&mut self, what: &str, at: Option<(usize, usize)>, reason: String) {
        let uid = match &self.opening {
            Some(Request::OpenInput { input }) if what == "open" => {
                Some(if input.id.is_empty() { &input.label } else { &input.id }.clone())
            }
            _ => None,
        };
        self.emit(&EngineEvent::Failed {
            what: what.into(),
            at,
            reason,
            uid,
        });
    }

    /// An insert that couldn't load, with the uid of the plug-in that was asked for.
    fn fail_insert(&mut self, strip: usize, slot: usize, uid: Option<String>, reason: String) {
        self.emit(&EngineEvent::Failed {
            what: "insert".into(),
            at: Some((strip, slot)),
            reason,
            uid,
        });
    }
}

/// Mute and Send off, taken straight from the pipe to the running strips: the main thread may be loading a plug-in for
/// seconds, and someone who has just muted isn't heard meanwhile. A strip that goes on in the next layout keeps its
/// [`Cut`], so a mute meant for that layout silences it in this one too; one that's gone from it is off at once.
struct Mutes {
    /// Each strip's id ([`StripSpec::id`]).
    strips: Vec<(u32, Cut)>,
    layouts: mpsc::Sender<Vec<Cut>>,
}

impl Mutes {
    fn new(layouts: mpsc::Sender<Vec<Cut>>) -> Self {
        Self {
            strips: Vec::new(),
            layouts,
        }
    }

    fn read(&mut self, request: &Request) {
        let off = |mix: &MixSpec| mix.mute || !mix.send;
        match request {
            Request::Mix { strip, mix } => {
                if let Some((_, cut)) = self.strips.get(*strip) {
                    cut.store(off(mix), Relaxed);
                }
            }
            Request::Strips { strips } => {
                let mut old = std::mem::take(&mut self.strips);
                for new in strips {
                    let was = old.iter().position(|(id, _)| *id == new.id);
                    let cut = was.map_or_default(|j| old.remove(j).1);
                    cut.store(off(&new.mix), Relaxed);
                    self.strips.push((new.id, cut));
                }
                for (_, cut) in old {
                    cut.store(true, Relaxed);
                }
                let _ = (self.layouts).send(self.strips.iter().map(|(_, c)| Arc::clone(c)).collect());
            }
            _ => {}
        }
    }
}

fn at(strip: usize, slot: usize) -> SlotRef {
    SlotRef {
        strip: StripIndex(strip),
        slot,
    }
}

/// The same plug-ins in the same slots, bypassed alike: a strip that can keep running as it is. Saved states
/// don't count (the running plug-in's own is newer).
fn same_rack(a: &StripSpec, b: &StripSpec) -> bool {
    (0..SLOTS).all(|k| {
        match (
            a.slots.get(k).and_then(Option::as_ref),
            b.slots.get(k).and_then(Option::as_ref),
        ) {
            (None, None) => true,
            (Some(x), Some(y)) => x.uid == y.uid && x.bypass == y.bypass && same_plugin(&x.insert, &y.insert),
            _ => false,
        }
    })
}

fn same_plugin(a: &InsertSpec, b: &InsertSpec) -> bool {
    match (a, b) {
        (
            InsertSpec::Vst3 { bundle, class, .. },
            InsertSpec::Vst3 {
                bundle: b2, class: c2, ..
            },
        ) => bundle == b2 && class == c2,
        (
            InsertSpec::Au {
                component_type,
                sub_type,
                manufacturer,
                ..
            },
            InsertSpec::Au {
                component_type: t2,
                sub_type: s2,
                manufacturer: m2,
                ..
            },
        ) => (component_type, sub_type, manufacturer) == (t2, s2, m2),
        _ => a == b,
    }
}

/// A slot's saved state, as the plug-in gives it.
fn state_of(insert: &InsertSpec) -> Option<PluginState> {
    match insert {
        InsertSpec::Vst3 {
            component, controller, ..
        } => Some(PluginState {
            component: component.clone(),
            controller: controller.clone(),
        }),
        InsertSpec::Au { state, .. } => Some(PluginState {
            component: state.clone(),
            controller: Vec::new(),
        }),
        InsertSpec::TestAbort => None,
    }
}

/// Keeps `state` in a slot's spec (the app's `Client` does the same with the `State` event).
pub(crate) fn set_state(insert: &mut InsertSpec, state: &PluginState) {
    match insert {
        InsertSpec::Vst3 {
            component, controller, ..
        } => {
            component.clone_from(&state.component);
            controller.clone_from(&state.controller);
        }
        InsertSpec::Au { state: s, .. } => s.clone_from(&state.component),
        InsertSpec::TestAbort => {}
    }
}

/// Makes an insert (on the main thread); `test_inserts`: the test-only ones too.
pub(crate) fn load(insert: &InsertSpec, test_inserts: bool) -> Result<Box<dyn Instance>, String> {
    let test = |class: &str, component: &[u8]| -> Result<Box<dyn Instance>, String> {
        if !test_inserts {
            return Err("test inserts are off".into());
        }
        Ok(Box::new(TestInstance::load(class, component)?))
    };
    match insert {
        InsertSpec::TestAbort => test("abort", &[]),
        InsertSpec::Vst3 {
            bundle,
            class,
            component,
            ..
        } if bundle.as_os_str() == TEST_BUNDLE => test(class, component),
        InsertSpec::Vst3 {
            bundle,
            class,
            component,
            controller,
        } => load_vst3(bundle, class, component, controller),
        InsertSpec::Au {
            component_type,
            sub_type,
            manufacturer,
            state,
        } => load_au(*component_type, *sub_type, *manufacturer, state),
    }
}

fn load_vst3(bundle: &Path, class: &str, component: &[u8], controller: &[u8]) -> Result<Box<dyn Instance>, String> {
    let class = ClassId::from_hex(class).ok_or("a class id is 32 hex digits")?;
    let module = Rc::new(Module::load(bundle).map_err(|e| e.to_string())?);
    let mut plugin = Plugin::new(module, class).map_err(|e| e.to_string())?;
    if !component.is_empty() {
        let state = PluginState {
            component: component.to_vec(),
            controller: controller.to_vec(),
        };
        plugin.set_state(&state).map_err(|e| e.to_string())?;
    }
    Ok(Box::new(Vst3(plugin, Arc::default())))
}

#[cfg(target_os = "macos")]
fn load_au(kind: u32, sub: u32, maker: u32, state: &[u8]) -> Result<Box<dyn Instance>, String> {
    use pf_plugins::mac::{AuId, AuPlugin};
    let mut plugin = AuPlugin::new(AuId { kind, sub, maker }).map_err(|e| e.to_string())?;
    if !state.is_empty() {
        let state = PluginState {
            component: state.to_vec(),
            controller: Vec::new(),
        };
        plugin.set_state(&state).map_err(|e| e.to_string())?;
    }
    Ok(Box::new(crate::insert::Au(plugin, Arc::default())))
}

#[cfg(not(target_os = "macos"))]
fn load_au(_: u32, _: u32, _: u32, _: &[u8]) -> Result<Box<dyn Instance>, String> {
    Err("Audio Units are Mac only".into())
}

fn buffer(frames: u32) -> Result<BufferSize, String> {
    match frames {
        64 => Ok(BufferSize::F64),
        128 => Ok(BufferSize::F128),
        256 => Ok(BufferSize::F256),
        _ => Err(format!("a buffer of {frames} frames")),
    }
}

/// The system's default output device's id on Core Audio and Windows audio; `None` elsewhere.
fn default_output(kind: BackendKind) -> Option<String> {
    #[cfg(target_os = "macos")]
    if kind == BackendKind::CoreAudio {
        return known("output", pf_audio_io::mac::default_output());
    }
    #[cfg(windows)]
    if kind == BackendKind::Wasapi {
        return known("output", pf_audio_io::windows::default_output());
    }
    let _ = kind;
    None
}

/// [`default_output`]'s input side.
fn default_input(kind: BackendKind) -> Option<String> {
    #[cfg(target_os = "macos")]
    if kind == BackendKind::CoreAudio {
        return known("input", pf_audio_io::mac::default_input());
    }
    #[cfg(windows)]
    if kind == BackendKind::Wasapi {
        return known("input", pf_audio_io::windows::default_input());
    }
    let _ = kind;
    None
}

#[cfg(any(windows, target_os = "macos"))]
fn known(what: &str, id: Result<Option<DeviceId>, pf_audio_io::Error>) -> Option<String> {
    id.inspect_err(|e| eprintln!("pf-engine: the default {what} isn't known: {e}"))
        .ok()
        .flatten()
        .map(|d| d.0)
}

/// Whether an aux device that stopped by itself is reopened: once, not again within [`REOPEN_AGAIN`] of the last.
fn reopen(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|t| now.saturating_duration_since(t) >= REOPEN_AGAIN)
}

pub(crate) fn backend(kind: BackendKind) -> Result<Box<dyn Backend>, String> {
    match kind {
        BackendKind::Null => Ok(Box::new(Null)),
        #[cfg(windows)]
        BackendKind::Wasapi => Ok(Box::new(pf_audio_io::windows::Wasapi {
            mode: pf_audio_io::windows::WasapiMode::Shared,
        })),
        #[cfg(windows)]
        BackendKind::WasapiExclusive => Ok(Box::new(pf_audio_io::windows::Wasapi {
            mode: pf_audio_io::windows::WasapiMode::Exclusive,
        })),
        #[cfg(windows)]
        BackendKind::Asio => Ok(Box::new(pf_audio_io::windows::Asio)),
        #[cfg(target_os = "macos")]
        BackendKind::CoreAudio => Ok(Box::new(pf_audio_io::mac::CoreAudio)),
        #[allow(unreachable_patterns)] // every kind has an arm on some OS
        _ => Err(format!("{kind:?} isn't on this computer")),
    }
}

/// Opens at 48 kHz; a device running at another rate now (a driver held there, a 96 kHz interface) opens at its
/// own, the engine converted at its edge (#1078).
pub(crate) fn at_48k(
    config: StreamConfig,
    make: &mut dyn FnMut() -> Box<dyn AudioCallback>,
    open: impl Fn(StreamConfig, &mut dyn FnMut() -> Box<dyn AudioCallback>) -> Result<Opened, pf_audio_io::Error>,
) -> Result<Opened, pf_audio_io::Error> {
    match open(config, make) {
        Err(pf_audio_io::Error::Rate(Some(hz))) if (8_000..=384_000).contains(&hz) && hz != SampleRate::ENGINE.0 => {
            let at = StreamConfig {
                sample_rate: SampleRate(hz),
                ..config
            };
            let mut converted = || -> Box<dyn AudioCallback> {
                match Converted::new(make(), at) {
                    Ok(c) => Box::new(c),
                    Err(inner) => inner, // the rates checked above always convert
                }
            };
            open(at, &mut converted)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::{REOPEN_AGAIN, reopen, same_rack, set_state, state_of};
    use std::time::{Duration, Instant};

    /// Today's aux device: reopened once after it stops by itself; stopped again within 10 s, it waits for the user.
    #[test]
    fn a_stopped_aux_device_is_reopened_once_not_again_within_ten_seconds() {
        let t = Instant::now();
        assert!(reopen(None, t));
        assert!(!reopen(Some(t), t + Duration::from_secs(9)));
        assert!(reopen(Some(t), t + REOPEN_AGAIN));
    }
    use crate::wire::{InputSpec, InsertSpec, MixSpec, SlotSpec, StripSpec};

    #[allow(clippy::unnecessary_wraps)] // a slot as a spec holds it
    fn slot(uid: &str, component: Vec<u8>) -> Option<SlotSpec> {
        Some(SlotSpec {
            uid: uid.into(),
            name: uid.into(),
            insert: InsertSpec::Vst3 {
                bundle: format!("{uid}.vst3").into(),
                class: "0".repeat(32),
                component,
                controller: Vec::new(),
            },
            bypass: false,
        })
    }

    fn strip(slots: Vec<Option<SlotSpec>>) -> StripSpec {
        StripSpec {
            id: 0,
            input: InputSpec::Mono(0),
            mix: MixSpec::default(),
            slots,
            instrument: false,
            gate: None,
        }
    }

    #[test]
    fn a_rack_with_the_same_plugins_is_carried_whatever_its_saved_state_input_or_trailing_empties() {
        let a = strip(vec![slot("amp", vec![1]), None, slot("verb", vec![])]);
        let mut b = strip(vec![slot("amp", vec![9, 9]), None, slot("verb", vec![2]), None, None]);
        b.input = InputSpec::Stereo(2);
        assert!(same_rack(&a, &b));
        let moved = strip(vec![None, slot("amp", vec![1]), slot("verb", vec![])]);
        assert!(!same_rack(&a, &moved));
        let mut bypassed = a.clone();
        if let Some(Some(s)) = bypassed.slots.get_mut(0) {
            s.bypass = true;
        }
        assert!(!same_rack(&a, &bypassed), "a bypass change loads or unloads");
    }

    #[test]
    fn a_state_lands_in_its_slots_spec() {
        let mut insert = slot("amp", vec![1]).map(|s| s.insert).unwrap();
        let state = pf_plugins::PluginState {
            component: vec![4, 5],
            controller: vec![6],
        };
        set_state(&mut insert, &state);
        assert_eq!(state_of(&insert), Some(state));
    }
}

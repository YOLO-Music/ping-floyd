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
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicUsize,
    Ordering::{Relaxed, Release},
};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pf_audio::{Command, Controller, GateParams, SLOTS};
use pf_audio_io::Stream;
use pf_audio_io::policy::Api;

use crate::Error;
use crate::callback::{Probe, TrackSend};
use crate::edge::{AUX, Plugs, Side};
use crate::insert::Instance;
use crate::jam;
use crate::os::{self, Mapping};
use crate::wire::{self, AuxSource, BackendKind, DeviceEntry, EngineEvent, OutputSpec, Request, StripSpec};

mod devices;
mod mutes;
mod plugins;
mod requests;
mod strips;
mod upkeep;
#[cfg(test)]
use devices::reopen;
pub(crate) use devices::{at_48k, backend};
use plugins::state_of;
pub(crate) use plugins::{load, set_state};
use strips::at;
#[cfg(test)]
use strips::same_rack;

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
    /// An instrument's: where it reads its notes.
    seat: Option<jam::Seat>,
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

/// Mute and Send off, taken straight from the pipe to the running strips: the main thread may be loading a plug-in for
/// seconds, and someone who has just muted isn't heard meanwhile. A strip that goes on in the next layout keeps its
/// [`Cut`], so a mute meant for that layout silences it in this one too; one that's gone from it is off at once.
struct Mutes {
    /// Each strip's id ([`StripSpec::id`]).
    strips: Vec<(u32, Cut)>,
    layouts: mpsc::Sender<Vec<Cut>>,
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
                instrument: false,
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

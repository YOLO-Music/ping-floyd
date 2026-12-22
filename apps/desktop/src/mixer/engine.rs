//! The mixer's engine side: `pf-core`'s [`EngineChange`]s onto `pf-engine`'s wire as it is on `rewrite`, the scanned
//! plug-ins, and the levels for the 30 Hz meters. One engine per app: calls take its call bus from here (`Engine::start`).
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pf_core::{
    AudioDevice, EngineChange, EngineInput, EngineMix, EngineOpen, EngineSlot, EngineStrip, MixerCommand, Plugin,
};
use pf_engine::{
    AuxSource, BackendKind, Client, Config, EngineEvent, GateSpec, InputPick, InputSpec, InsertSpec, MixSpec, Notice,
    OutputSpec, Request, SlotSpec, StripSpec,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::call::Taps;

/// How long one bundle may take to scan before it's skipped (a hung plug-in).
const SCAN_TIMEOUT: Duration = Duration::from_secs(20);
/// The argument that makes the app scan one bundle and exit (`pf_plugins::scan_child`).
pub const SCAN_ARG: &str = "--scan-plugin";

/// A scanned VST3 plug-in: what makes it, by the uid slots save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Its `.vst3` bundle.
    pub bundle: PathBuf,
    /// 32 hex digits.
    pub class: String,
    /// What the picker shows.
    pub plugin: Plugin,
}

/// Next's uid for a plug-in it scanned. A uid only today's app wrote (JUCE's) isn't found, so its slot says so.
#[must_use]
pub fn uid_of(class: &str) -> String {
    format!("VST3-{class}")
}

fn mix(m: EngineMix) -> MixSpec {
    MixSpec {
        trim_db: m.trim_db,
        fader_db: m.fader_db,
        pan: m.pan,
        send: m.send,
        listen: m.listen,
        solo: m.solo,
        mute: m.mute,
    }
}

/// A VST3 state as a slot keeps it: the component's bytes and the controller's, each base64, joined by a `.` (never
/// in base64). One without the `.` is today's JUCE wrapper, which the rack migration reads, not this.
#[must_use]
pub fn state_text(component: &[u8], controller: &[u8]) -> String {
    format!("{}.{}", STANDARD.encode(component), STANDARD.encode(controller))
}

fn state_bytes(text: Option<&str>) -> (Vec<u8>, Vec<u8>) {
    text.and_then(|t| t.split_once('.'))
        .and_then(|(a, b)| Some((STANDARD.decode(a).ok()?, STANDARD.decode(b).ok()?)))
        .unwrap_or_default()
}

fn slot(s: &EngineSlot, found: &BTreeMap<String, Found>) -> Option<SlotSpec> {
    let f = found.get(&s.uid)?;
    let (component, controller) = state_bytes(s.state.as_deref());
    Some(SlotSpec {
        uid: s.uid.clone(),
        name: s.name.clone(),
        insert: InsertSpec::Vst3 {
            bundle: f.bundle.clone(),
            class: f.class.clone(),
            component,
            controller,
            instrument: f.plugin.instrument,
        },
        bypass: s.bypass,
    })
}

fn strip(s: &EngineStrip, found: &BTreeMap<String, Found>) -> StripSpec {
    StripSpec {
        id: s.id,
        input: match s.input {
            EngineInput::Mono(c) => InputSpec::Mono(usize::from(c)),
            EngineInput::Stereo(c) => InputSpec::Stereo(usize::from(c)),
            EngineInput::Aux(k) => InputSpec::Aux(usize::from(k)),
            EngineInput::Jam(k) => InputSpec::Jam(usize::from(k)),
            EngineInput::JamInto(k, g) => InputSpec::JamInto(usize::from(k), usize::from(g)),
            EngineInput::Bus(k) => InputSpec::Bus(usize::from(k)),
        },
        mix: mix(s.mix),
        instrument: s.instrument,
        gate: s.gate.map(|(on, threshold_db)| GateSpec {
            on,
            threshold_db,
            strong: s.strong,
            auto_level: s.auto_level,
        }),
        slots: s
            .slots
            .iter()
            .map(|x| x.as_ref().and_then(|x| slot(x, found)))
            .collect(),
    }
}

/// The device the strips run on, on `backend`'s endpoints (`Null` for a test copy).
fn pick(o: &EngineOpen, backend: BackendKind) -> InputPick {
    InputPick {
        label: o.label.clone(),
        id: o.id.clone(),
        others: o.others.clone(),
        backend,
        output: None,
        shared: o.shared,
        // shortcut: no browser strips or friends' output picker in Next yet; both land with device settings
        browser_mics: Vec::new(),
        friends_output: String::new(),
        sample_rate: 48_000,
        buffer: o.buffer,
        inputs: o.inputs,
        outputs: o.outputs,
    }
}

/// The request for `change`, or `None` where the wire has no word for it. Devices open on `backend`.
#[must_use]
pub fn to_request(change: &EngineChange, found: &BTreeMap<String, Found>, backend: BackendKind) -> Option<Request> {
    Some(match change {
        EngineChange::Strips(s) => Request::Strips {
            strips: s.iter().map(|s| strip(s, found)).collect(),
        },
        EngineChange::Mix { strip, mix: m } => Request::Mix {
            strip: *strip,
            mix: mix(*m),
        },
        EngineChange::Monitor { on, first_output } => Request::Monitor {
            on: *on,
            first_output: usize::from(*first_output),
        },
        EngineChange::Place { strip, slot: k, insert } => Request::Place {
            strip: *strip,
            slot: *k,
            insert: insert.as_ref().and_then(|s| slot(s, found)),
        },
        EngineChange::Bypass { strip, slot, on } => Request::Bypass {
            strip: *strip,
            slot: *slot,
            on: *on,
        },
        EngineChange::OpenEditor { strip, slot } => Request::OpenEditor {
            strip: *strip,
            slot: *slot,
        },
        EngineChange::Reorder { strip, order } => Request::Reorder {
            strip: *strip,
            order: order.clone(),
        },
        EngineChange::Move { from, to } => Request::Move { from: *from, to: *to },
        EngineChange::Protect { on } => Request::Protect { on: *on },
        EngineChange::Gate {
            strip,
            on,
            threshold_db,
            strong,
            auto_level,
        } => Request::Gate {
            strip: *strip,
            gate: GateSpec {
                on: *on,
                threshold_db: *threshold_db,
                strong: *strong,
                auto_level: *auto_level,
            },
        },
        EngineChange::Open(o) => Request::OpenInput {
            input: pick(o, backend),
        },
        EngineChange::Close => Request::Close,
        EngineChange::Direct(on) => Request::Direct { on: *on },
        EngineChange::TrackSend { on } => Request::TrackSend { on: *on },
        EngineChange::SongOut { gain } => Request::SongOut { gain: *gain },
        EngineChange::Aux { slot, source } => Request::Aux {
            slot: *slot,
            source: source.clone().map(|s| match s {
                pf_core::AuxSource::App(name) => AuxSource::App { name },
                pf_core::AuxSource::Device { id, first, mono } => AuxSource::Device {
                    backend,
                    id,
                    first_input: usize::from(first),
                    mono,
                },
            }),
        },
        EngineChange::Output(id) => Request::Output {
            output: id.clone().map(|(id, first)| OutputSpec {
                backend,
                id,
                first_output: usize::from(first),
            }),
        },
        EngineChange::Measure { output, input } => Request::Measure {
            output: *output,
            input: *input,
        },
    })
}

/// What the mixer keeps of an engine notice; the rest is logged.
fn to_command(n: Notice) -> Option<MixerCommand> {
    match n {
        Notice::Engine(EngineEvent::State {
            id,
            slot,
            uid,
            component,
            controller,
            ..
        }) => Some(MixerCommand::SlotState {
            id,
            slot,
            uid,
            state: state_text(&component, &controller),
        }),
        Notice::Engine(EngineEvent::Failed {
            what,
            at: Some((strip, slot)),
            reason,
            uid,
        }) if what == "insert" => Some(MixerCommand::InsertFailed {
            strip,
            slot,
            uid,
            reason,
        }),
        Notice::Engine(EngineEvent::Failed {
            what,
            at: Some((slot, _)),
            reason,
            ..
        }) if what == "aux" => Some(MixerCommand::AppProblem {
            slot,
            problem: Some(reason),
        }),
        Notice::Engine(EngineEvent::AuxRunning { slot, .. }) => Some(MixerCommand::AppProblem { slot, problem: None }),
        Notice::Engine(EngineEvent::Failed { what, reason, .. }) if what == "output" => {
            Some(MixerCommand::OutputProblem(Some(reason)))
        }
        Notice::Engine(EngineEvent::OutputRunning { .. }) => Some(MixerCommand::OutputProblem(None)),
        Notice::Engine(EngineEvent::Picked {
            device,
            path,
            refused,
            driver,
        }) => Some(MixerCommand::Picked {
            device,
            path,
            refused,
            driver,
        }),
        Notice::Engine(EngineEvent::Failed { what, reason, uid, .. }) if what == "open" => {
            Some(MixerCommand::OpenFailed { label: uid, reason })
        }
        Notice::Engine(EngineEvent::Ended { reason }) => Some(MixerCommand::DeviceProblem(reason)),
        Notice::GaveUp => Some(MixerCommand::EngineDown(Some(
            "The audio engine kept crashing, so it stopped".into(),
        ))),
        Notice::SpawnFailed(e) => Some(MixerCommand::EngineDown(Some(format!(
            "The audio engine can't start ({e})"
        )))),
        Notice::Restarted => Some(MixerCommand::EngineDown(None)),
        Notice::Engine(EngineEvent::Latency { strip, frames }) => Some(MixerCommand::StripLatency {
            strip,
            frames: u32::try_from(frames).unwrap_or(u32::MAX),
        }),
        Notice::Engine(EngineEvent::Devices { devices, .. }) => Some(MixerCommand::Devices(
            devices
                .into_iter()
                .map(|d| AudioDevice {
                    loopback: pf_engine::loopback_pair(&d.input_names).and_then(|c| u16::try_from(c).ok()),
                    id: d.id,
                    name: d.name,
                    inputs: d.inputs,
                    outputs: d.outputs,
                    default_output: d.default_output,
                    default_input: d.default_input,
                })
                .collect(),
        )),
        Notice::Engine(EngineEvent::Failed { what, .. }) if what == "devices" => Some(MixerCommand::DevicesFailed),
        Notice::Engine(EngineEvent::Opened {
            reported_latency_frames,
            sample_rate,
        }) => Some(MixerCommand::Reported(reported_latency_frames.filter(|f| *f > 0).map(
            |f| u32::try_from(u64::from(f) * 48_000 / u64::from(sample_rate.max(1))).unwrap_or(u32::MAX),
        ))),
        Notice::Engine(EngineEvent::TrackDelay { frames }) => Some(MixerCommand::TrackDelay(frames)),
        Notice::Engine(EngineEvent::RoundTrip { frames }) => Some(MixerCommand::Measured(Ok(frames))),
        Notice::Engine(EngineEvent::Failed { what, reason, .. }) if what == "measure" => {
            Some(MixerCommand::Measured(Err(reason)))
        }
        Notice::Bypassed { strip, slot, name, uid } => Some(MixerCommand::Crashed { strip, slot, name, uid }),
        other => {
            tracing::info!("engine: {other:?}");
            None
        }
    }
}

/// More dropouts than this within a minute move the buffer up a size (today's Mac `safeHint`).
const DROPOUTS_A_MINUTE: u64 = 5;

/// Counts the device's dropouts; true once more than [`DROPOUTS_A_MINUTE`] came within a minute (then it starts
/// over). `seen` is (when, the engine's count then); a reopened stream counts from 0 again.
fn too_many_dropouts(
    seen: &mut std::collections::VecDeque<(std::time::Instant, u64)>,
    now: std::time::Instant,
    count: u64,
) -> bool {
    if seen.back().is_some_and(|&(_, n)| count < n) {
        seen.clear();
    }
    seen.push_back((now, count));
    while seen
        .front()
        .is_some_and(|&(at, _)| now.duration_since(at) > Duration::from_secs(60))
    {
        seen.pop_front();
    }
    let rose = seen.front().map_or(0, |&(_, first)| count - first);
    if rose > DROPOUTS_A_MINUTE {
        seen.clear();
        return true;
    }
    false
}

/// Mac: tries the smaller buffer and falls back once dropouts show (today's `latencyHint: 0` with its `safeHint`):
/// the mixer moves the buffer up a size and says so. Polls once a second for the app's life.
pub fn watch_dropouts(engine: Arc<Engine>, mixer: UnboundedSender<MixerCommand>) {
    std::thread::spawn(move || {
        let mut seen = std::collections::VecDeque::new();
        while !mixer.is_closed() {
            std::thread::sleep(Duration::from_secs(1));
            if too_many_dropouts(&mut seen, std::time::Instant::now(), engine.dropouts()) {
                let _ = mixer.send(MixerCommand::Dropouts);
            }
        }
    });
}

/// Levels for one meter frame, linear (1.0 is full scale).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Levels {
    /// Each strip's post-fader peak, by place.
    pub strips: Vec<f32>,
    /// Each strip's raw input peak (the gate's threshold sits over it).
    pub inputs: Vec<f32>,
    /// The gain each strip's Auto level applies now, dB.
    pub auto_db: Vec<f32>,
    /// What friends get, before Protect.
    pub call: f32,
    /// Protect's largest gain reduction since the last frame, dB (≤ 0).
    pub protect_db: f32,
}

/// The app's one engine, fed the mixer's changes; calls run on it too. `--mute-audio`: devices open on the null
/// backend (no hardware, nothing out loud).
#[derive(Default)]
pub struct Engine {
    client: Option<Arc<Client>>,
    found: Mutex<BTreeMap<String, Found>>,
    /// Held while a scan runs: a Rescan during the first scan waits for it rather than scanning beside it.
    scanning: Mutex<()>,
    mute_audio: bool,
    /// Re-lists the devices when the system's default output changes (kept for the app's life).
    #[cfg(any(target_os = "macos", windows))]
    _default_output: Option<pf_engine::DefaultOutputWatch>,
}

/// Friends follow the system's default output: on a change, the engine lists its devices again (a test copy touches
/// no system device).
#[cfg(any(target_os = "macos", windows))]
fn watch_default_output(client: Option<&Arc<Client>>) -> Option<pf_engine::DefaultOutputWatch> {
    // The OS's notification thread only pokes a channel; this thread asks the engine (a burst of changes is one listing), and
    // holds the client weakly so the engine still shuts down with the app.
    let client = Arc::downgrade(client?);
    let (poke, pokes) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        while pokes.recv().is_ok() {
            while pokes.try_recv().is_ok() {}
            let Some(c) = client.upgrade() else { break };
            c.send(&Request::Devices {
                backend: if cfg!(windows) {
                    BackendKind::Wasapi
                } else {
                    BackendKind::CoreAudio
                },
            });
        }
    });
    pf_engine::watch_default_output(move || {
        let _ = poke.send(());
    })
    .inspect_err(|e| tracing::warn!("not following the default output: {e}"))
    .ok()
}

/// Test copies: `PF_TEST_INSERTS=1` lists the engine's stand-ins instead of this computer's plug-ins.
fn stand_ins() -> bool {
    std::env::var_os("PF_TEST_INSERTS").is_some()
}

/// The stand-ins as a scan would find them: an instrument, one silent until its window opens, and an effect.
fn stand_in_plugins() -> BTreeMap<String, Found> {
    [
        ("synth", "Glass Synth", true, '5'),
        ("kit", "Empty Drums", true, '7'),
        ("echo", "Echo", false, 'E'),
    ]
    .map(|(class, name, instrument, digit)| {
        let plugin = Plugin {
            uid: uid_of(&digit.to_string().repeat(32)),
            name: name.into(),
            vendor: "Stand-in".into(),
            aliases: Vec::new(),
            instrument,
        };
        let found = Found {
            bundle: "pf-engine:test".into(),
            class: class.into(),
            plugin,
        };
        (found.plugin.uid.clone(), found)
    })
    .into()
}

impl Engine {
    /// Whether [`Self::scan`] has anything to look for: a test copy leaves this computer's plug-ins alone.
    pub fn can_scan(&self) -> bool {
        !self.mute_audio || stand_ins()
    }

    /// Starts `pf-engine` (beside the app's binary), with what calls read of it. A failure is logged: the mixer still
    /// works, silent, and there are no calls. Device news, plug-in states and load failures go to the mixer on `mixer`.
    pub fn start(state_dir: &Path, mute_audio: bool, mixer: UnboundedSender<MixerCommand>) -> (Self, Option<Taps>) {
        let mut args = Vec::new();
        // test copies: PF_NULL_SILENT=<file> silences the null device's tone while that file exists (No signal)
        if let Some(f) = std::env::var("PF_NULL_SILENT").ok().filter(|_| mute_audio) {
            args.extend(["--null-silent".into(), f]);
        }
        if mute_audio && stand_ins() {
            args.push("--test-inserts".into());
        }
        let config = Config {
            exe: crate::call::engine_exe(),
            state_dir: state_dir.to_path_buf(),
            args,
        };
        let (client, taps) = match Client::start(config) {
            Ok((mut client, notices)) => {
                std::thread::spawn(move || {
                    for n in notices {
                        if let Some(c) = to_command(n) {
                            let _ = mixer.send(c);
                        }
                    }
                });
                let taps = Taps::take(&mut client, !mute_audio);
                (Some(Arc::new(client)), Some(taps))
            }
            Err(e) => {
                tracing::error!("the audio engine didn't start: {e}");
                // shortcut: Retry can't bring back an engine whose client never started; the app's next launch does
                let _ = mixer.send(MixerCommand::EngineDown(Some(format!(
                    "The audio engine can't start ({e}): quit and open Ping Floyd again"
                ))));
                (None, None)
            }
        };
        let engine = Self {
            client: client.clone(),
            found: Mutex::default(),
            scanning: Mutex::default(),
            mute_audio,
            #[cfg(any(target_os = "macos", windows))]
            _default_output: watch_default_output(client.as_ref().filter(|_| !mute_audio)),
        };
        engine.list_devices(); // before anything can open one: an unplugged mic is known to be
        (engine, taps)
    }

    /// The running engine, for calls.
    #[must_use]
    pub fn client(&self) -> Option<Arc<Client>> {
        self.client.clone()
    }

    /// Where devices are listed and opened: the null backend for a test copy.
    fn backend(&self) -> BackendKind {
        if self.mute_audio {
            BackendKind::Null
        } else if cfg!(target_os = "macos") {
            BackendKind::CoreAudio
        } else {
            BackendKind::Wasapi // ASIO drivers are tried first
        }
    }

    /// Asks the engine for its devices; they reach the mixer as `MixerCommand::Devices`. False with no engine.
    pub fn list_devices(&self) -> bool {
        let Some(c) = self.client() else { return false };
        c.send(&Request::Devices {
            backend: self.backend(),
        });
        true
    }

    /// Sends one change, if an engine runs and the wire has a word for it.
    pub fn apply(&self, change: &EngineChange) {
        let backend = self.backend();
        let request = self.found.lock().ok().and_then(|f| to_request(change, &f, backend));
        if let (Some(request), Some(c)) = (request, self.client()) {
            c.send(&request);
        }
    }

    /// Device callbacks missed since the stream opened (0 with no engine); a reopen starts it over.
    pub fn dropouts(&self) -> u64 {
        self.client().map_or(0, |c| c.dropouts())
    }

    /// The meters' levels for `strips` strips; silence with no engine.
    pub fn levels(&self, strips: usize) -> Levels {
        let Some(c) = self.client() else {
            return Levels {
                strips: vec![0.0; strips],
                inputs: vec![0.0; strips],
                auto_db: vec![0.0; strips],
                call: 0.0,
                protect_db: 0.0,
            };
        };
        let each: Vec<_> = (0..strips).map(|i| c.strip_level(i)).collect();
        Levels {
            strips: each.iter().map(|l| l.map_or(0.0, |l| l.peak)).collect(),
            inputs: each.iter().map(|l| l.map_or(0.0, |l| l.input_peak)).collect(),
            auto_db: each.iter().map(|l| l.map_or(0.0, |l| l.auto_db)).collect(),
            call: c.call_meter_peak(),
            protect_db: c.protect_reduction_db(),
        }
    }

    /// Scans the installed VST3 plug-ins, each bundle in a child (this app with [`SCAN_ARG`]), and keeps them for
    /// the slots; once per run of the app unless `again` (Rescan): later calls give the same list. Slow: run it off
    /// the UI thread.
    pub fn scan(&self, again: bool) -> Vec<Plugin> {
        let _one = self.scanning.lock();
        if self.mute_audio {
            let list = if stand_ins() {
                stand_in_plugins()
            } else {
                BTreeMap::new()
            };
            let plugins = list.values().map(|f| f.plugin.clone()).collect();
            if let Ok(mut f) = self.found.lock() {
                *f = list;
            }
            return plugins;
        }
        if let Ok(f) = self.found.lock()
            && !f.is_empty()
            && !again
        {
            return f.values().map(|f| f.plugin.clone()).collect();
        }
        let Ok(exe) = std::env::current_exe() else {
            return Vec::new();
        };
        let mut found = BTreeMap::new();
        let today = (crate::settings_base())
            .map_or_else(Vec::new, |b| super::racks::today_plugins(&super::racks::today_dir(&b)));
        let mut failed = Vec::new();
        for bundle in pf_plugins::find_bundles(&pf_plugins::vst3_dirs()) {
            let mut scanner = std::process::Command::new(&exe);
            scanner.arg(SCAN_ARG);
            match pf_plugins::scan_bundle(scanner, &bundle, SCAN_TIMEOUT) {
                Ok(list) => {
                    for p in list {
                        let class = p.class.to_string();
                        let instrument = p.is_instrument();
                        let uid = uid_of(&class);
                        let mut aliases = super::racks::aliases(&today, &p.name, &p.vendor);
                        aliases.push(uid_of(
                            &pf_plugins::ClassId(super::racks::other_platform(p.class.0)).to_string(),
                        ));
                        found.insert(
                            uid.clone(),
                            Found {
                                bundle: p.bundle,
                                class,
                                plugin: Plugin {
                                    aliases,
                                    uid,
                                    name: p.name,
                                    vendor: p.vendor,
                                    instrument,
                                },
                            },
                        );
                    }
                }
                Err(e) => {
                    tracing::info!("skipped a plug-in: {e}");
                    failed.push(bundle);
                }
            }
        }
        let Ok(mut f) = self.found.lock() else {
            return Vec::new();
        };
        // a bundle that failed this time (busy, timed out) keeps what it gave before: a running slot keeps its plug-in
        for (uid, old) in std::mem::take(&mut *f) {
            if failed.contains(&old.bundle) {
                found.entry(uid).or_insert(old);
            }
        }
        *f = found;
        f.values().map(|f| f.plugin.clone()).collect()
    }
}

#[cfg(test)]
mod reopen_tests;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn found() -> BTreeMap<String, Found> {
        let class = "0123456789ABCDEF0123456789ABCDEF".to_string();
        let f = Found {
            bundle: "/x/Fuzz.vst3".into(),
            class: class.clone(),
            plugin: Plugin {
                aliases: vec![],
                uid: uid_of(&class),
                name: "Fuzz".into(),
                vendor: "Acme".into(),
                instrument: false,
            },
        };
        BTreeMap::from([(f.plugin.uid.clone(), f)])
    }

    fn engine_slot(uid: &str) -> EngineSlot {
        EngineSlot {
            uid: uid.into(),
            name: "x".into(),
            state: None,
            bypass: true,
        }
    }

    #[test]
    fn an_aux_slot_reads_the_pair_picked_on_its_device() {
        let f = found();
        let cable = EngineChange::Aux {
            slot: 1,
            source: Some(pf_core::AuxSource::Device {
                id: "bh".into(),
                first: 4,
                mono: true,
            }),
        };
        assert!(matches!(
            to_request(&cable, &f, BackendKind::Null),
            Some(Request::Aux {
                slot: 1,
                source: Some(AuxSource::Device { first_input: 4, mono: true, ref id, .. }),
            }) if id == "bh"
        ));
    }

    #[test]
    fn the_mixers_changes_map_onto_todays_wire() {
        let f = found();
        let uid = f.keys().next().unwrap().clone();
        let mix = EngineMix {
            trim_db: 1.0,
            fader_db: -100.0,
            pan: 0.5,
            send: true,
            listen: false,
            solo: true,
            mute: false,
        };
        let s = EngineStrip {
            id: 7,
            input: EngineInput::Mono(1),
            mix,
            instrument: true,
            gate: None,
            strong: false,
            auto_level: false,
            slots: vec![
                Some(engine_slot(&uid)),
                None,
                Some(engine_slot("VST3-Old Juce-1a2b-3c4d")),
            ],
        };
        let Some(Request::Strips { strips }) = to_request(&EngineChange::Strips(vec![s]), &f, BackendKind::Null) else {
            panic!()
        };
        assert_eq!(strips[0].input, InputSpec::Mono(1));
        assert_eq!((strips[0].mix.fader_db, strips[0].mix.solo), (-100.0, true));
        let Some(SlotSpec {
            insert: InsertSpec::Vst3 { bundle, class, .. },
            bypass: true,
            ..
        }) = &strips[0].slots[0]
        else {
            panic!("{:?}", strips[0].slots[0])
        };
        assert_eq!((bundle.to_str().unwrap(), class.len()), ("/x/Fuzz.vst3", 32));
        assert!(
            strips[0].slots[2].is_none(),
            "a plug-in that isn't installed isn't loaded"
        );
        assert_eq!(
            to_request(&EngineChange::Protect { on: false }, &f, BackendKind::Null),
            Some(Request::Protect { on: false })
        );
        let gate = EngineChange::Gate {
            strip: 0,
            on: true,
            threshold_db: -50.0,
            strong: true,
            auto_level: true,
        };
        assert!(matches!(
            to_request(&gate, &f, BackendKind::Null),
            Some(Request::Gate {
                strip: 0,
                gate: GateSpec {
                    on: true,
                    strong: true,
                    auto_level: true,
                    ..
                }
            })
        ));
        let state = state_text(&[1, 2], &[]);
        assert_eq!(
            state_bytes(Some(&state)),
            (vec![1, 2], vec![]),
            "a slot's state goes back as it came"
        );
        assert_eq!(
            state_bytes(Some("JUCE-wrapper-blob")),
            (vec![], vec![]),
            "today's format isn't sent"
        );
        assert_eq!(
            to_request(
                &EngineChange::Monitor {
                    on: true,
                    first_output: 0
                },
                &f,
                BackendKind::Null
            ),
            Some(Request::Monitor {
                on: true,
                first_output: 0
            })
        );
    }

    #[test]
    fn the_device_opens_through_the_engines_pick_on_the_backend_asked() {
        let open = EngineChange::Open(EngineOpen {
            label: "Line (Focusrite USB Audio)".into(),
            id: "in-2".into(),
            others: vec!["Yeti".into()],
            shared: false,
            inputs: 8,
            outputs: 2,
            buffer: 128,
        });
        let Some(Request::OpenInput { input }) = to_request(&open, &found(), BackendKind::Null) else {
            panic!()
        };
        assert_eq!(
            (
                input.label.as_str(),
                input.backend,
                input.shared,
                input.sample_rate,
                input.inputs
            ),
            ("Line (Focusrite USB Audio)", BackendKind::Null, false, 48_000, 8)
        );
        assert_eq!(input.others, ["Yeti"]);
        assert_eq!(input.id, "in-2");
        assert_eq!(
            to_request(&EngineChange::Close, &found(), BackendKind::Null),
            Some(Request::Close)
        );
        let ended = Notice::Engine(EngineEvent::Ended {
            reason: "It was unplugged".into(),
        });
        assert_eq!(
            to_command(ended),
            Some(MixerCommand::DeviceProblem("It was unplugged".into()))
        );
        let listed = Notice::Engine(EngineEvent::Devices {
            backend: BackendKind::Null,
            devices: vec![pf_engine::DeviceEntry {
                id: "null".into(),
                name: "Null".into(),
                inputs: 2,
                outputs: 2,
                sample_rates: vec![48_000],
                buffer_sizes: vec![128],
                input_names: vec!["Mic".into(), "Loopback L".into(), "Loopback R".into()],
                default_output: true,
                default_input: false,
            }],
        });
        assert_eq!(
            to_command(listed),
            Some(MixerCommand::Devices(vec![AudioDevice {
                id: "null".into(),
                name: "Null".into(),
                inputs: 2,
                outputs: 2,
                loopback: Some(1),
                default_output: true,
                default_input: false,
            }]))
        );
        let trip = Notice::Engine(EngineEvent::RoundTrip { frames: Some(300) });
        assert_eq!(to_command(trip), Some(MixerCommand::Measured(Ok(Some(300)))));
    }

    #[test]
    fn six_dropouts_within_a_minute_are_too_many_but_spread_out_or_after_a_reopen_they_are_not() {
        let t = std::time::Instant::now();
        let at = |s| t + Duration::from_secs(s);
        let mut seen = std::collections::VecDeque::new();
        assert!(!too_many_dropouts(&mut seen, at(0), 10));
        assert!(!too_many_dropouts(&mut seen, at(30), 15), "5 is fine");
        assert!(
            !too_many_dropouts(&mut seen, at(90), 20),
            "spread out: 5 in the last minute"
        );
        assert!(
            !too_many_dropouts(&mut seen, at(91), 2),
            "a reopened stream counts from 0"
        );
        assert!(too_many_dropouts(&mut seen, at(100), 8));
        assert!(seen.is_empty(), "then it starts over");
    }

    #[test]
    fn no_engine_means_silent_meters_and_dropped_changes() {
        let e = Engine::default();
        e.apply(&EngineChange::Monitor {
            on: true,
            first_output: 0,
        });
        let l = e.levels(2);
        assert_eq!((l.strips, l.call), (vec![0.0, 0.0], 0.0));
    }
}

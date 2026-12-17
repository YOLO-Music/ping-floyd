//! The engine process: maps the app's shared memory, opens the device, runs pf-audio's engine in its callback,
//! loads plug-ins on its main thread (which also runs their editors' windows), and answers the app's requests.

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed, Ordering::Release};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use pf_audio::{
    BufferSize, Command, Controller, Edit, Engine, Event, Graph, Insert, SLOTS, SampleRate, SlotRef, StreamConfig,
    Strip, StripIndex,
};
use pf_audio_io::{Backend, DeviceId, Stream};
use pf_plugins::{ClassId, Module, Plugin, PluginState, Restart};

use crate::Error;
use crate::callback::Callback;
use crate::insert::{BLOCK, Marked, PluginInsert, TestAbort};
use crate::null::Null;
use crate::os::{self, Mapping};
use crate::shm::tag;
use crate::wire::{
    self, BackendKind, DeviceEntry, DeviceSpec, EngineEvent, InsertSpec, LIVE_PLUGINS, LivePlugins, Request, SlotSpec,
};

/// How often the main thread drops garbage, copies meters and pumps editor windows when no request comes.
pub(crate) const TICK: Duration = Duration::from_millis(5);

/// A built slot: its plug-in instance, if hosted.
type Built = Option<Hosted>;

/// A hosted plug-in on the main thread, with what its processor shares: the token that says it's still out, and
/// the latency it reports.
struct Hosted {
    instance: Instance,
    token: Arc<()>,
    latency: Arc<AtomicUsize>,
}

/// A plug-in instance: VST3, or an Audio Unit on the Mac. One type for the editor and restart handling.
enum Instance {
    Vst3(Plugin),
    #[cfg(target_os = "macos")]
    Au(pf_plugins::mac::AuPlugin),
}

impl Instance {
    fn open_editor(&mut self, title: &str) -> Result<(), pf_plugins::Error> {
        match self {
            Self::Vst3(p) => p.open_editor(title),
            #[cfg(target_os = "macos")]
            Self::Au(p) => p.open_editor(title),
        }
    }

    fn take_restart_flags(&mut self) -> Restart {
        match self {
            Self::Vst3(p) => p.take_restart_flags(),
            #[cfg(target_os = "macos")]
            Self::Au(p) => p.take_restart_flags(),
        }
    }

    fn latency_frames(&self) -> usize {
        match self {
            Self::Vst3(p) => p.latency_frames() as usize,
            #[cfg(target_os = "macos")]
            Self::Au(p) => p.latency_frames() as usize,
        }
    }
}

/// The open device.
struct Running {
    controller: Controller,
    /// Dropped last: stopping the device drops the callback and so the engine.
    _stream: Box<dyn Stream>,
}

/// The engine process's state, owned by its main thread.
struct Host {
    shared: Arc<Mapping>,
    state_dir: PathBuf,
    test_inserts: bool,
    out: io::Stdout,
    strips: Vec<wire::StripSpec>,
    monitor: (bool, usize),
    first_output: Arc<AtomicUsize>,
    /// Per strip, per slot: `Some` once built (a bypassed slot that was never on stays `None`, unloaded).
    live: Vec<[Option<Built>; SLOTS]>,
    /// Plug-ins whose processor is still out (in the engine or its garbage ring): dropped once it's back.
    retired: Vec<Hosted>,
    run: Option<Running>,
    /// Commands the engine's ring had no room for yet.
    pending: VecDeque<Command>,
}

/// Runs the engine process until the app closes its stdin. Arguments: `--shm <name>` (made by the client),
/// `--state <folder>` (for `last-plugins.json`), and `--test-inserts` to allow the test-only inserts.
pub fn serve(args: impl IntoIterator<Item = String>) -> Result<(), Error> {
    let (mut shm, mut state_dir, mut test_inserts) = (None, None, false);
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--shm" => shm = args.next(),
            "--state" => state_dir = args.next().map(PathBuf::from),
            "--test-inserts" => test_inserts = true,
            _ => return Err(Error::Args(format!("unknown argument {a}"))),
        }
    }
    let shm = shm.ok_or_else(|| Error::Args("--shm is required".into()))?;
    let state_dir = state_dir.ok_or_else(|| Error::Args("--state is required".into()))?;
    let shared = Arc::new(Mapping::open(&shm)?);
    shared.running.store(0, Release); // the supervisor read the last engine's marker before starting this one
    shared.loading.store(0, Release);

    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("pf-engine-pipe".into())
        .spawn(move || {
            let mut stdin = io::stdin().lock();
            loop {
                let next = match wire::read::<Request>(&mut stdin) {
                    Ok(Some(r)) => Ok(r),
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => Err(e.to_string()),
                    Ok(None) | Err(_) => return, // the app closed the pipe: quit, as pf-host did
                };
                if tx.send(next).is_err() {
                    return;
                }
            }
        })?;

    let mut host = Host {
        shared,
        state_dir,
        test_inserts,
        out: io::stdout(),
        strips: Vec::new(),
        monitor: (false, 0),
        first_output: Arc::new(AtomicUsize::new(0)),
        live: Vec::new(),
        retired: Vec::new(),
        run: None,
        pending: VecDeque::new(),
    };
    host.emit(&EngineEvent::Ready);
    loop {
        match rx.recv_timeout(TICK) {
            Ok(Ok(request)) => host.handle(request),
            Ok(Err(reason)) => host.fail("request", None, reason),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        host.tick();
    }
    host.close();
    Ok(())
}

impl Host {
    fn handle(&mut self, request: Request) {
        match request {
            Request::Devices { backend } => self.devices(backend),
            Request::Open { device } => self.open(&device),
            Request::Strips { strips } => {
                self.strips = strips;
                if self.run.is_some() {
                    self.build_graph();
                }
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
            Request::Monitor { on, first_output } => {
                self.monitor = (on, first_output);
                self.first_output.store(first_output, Release);
                self.send(Command::Monitor { on, first_output });
            }
            Request::Place { strip, slot, insert } => self.place(strip, slot, insert),
            Request::Bypass { strip, slot, on } => self.bypass(strip, slot, on),
            Request::OpenEditor { strip, slot } => self.open_editor(strip, slot),
        }
    }

    fn devices(&mut self, kind: BackendKind) {
        let listed = backend(kind).and_then(|b| b.devices().map_err(|e| e.to_string()));
        match listed {
            Ok(devices) => {
                let devices = devices
                    .into_iter()
                    .map(|d| DeviceEntry {
                        id: d.id.0,
                        name: d.name,
                        inputs: d.inputs,
                        outputs: d.outputs,
                        sample_rates: d.sample_rates.iter().map(|r| r.0).collect(),
                        buffer_sizes: d.buffer_sizes.iter().map(|b| b.frames() as u32).collect(),
                    })
                    .collect();
                self.emit(&EngineEvent::Devices { backend: kind, devices });
            }
            Err(reason) => self.fail("devices", None, reason),
        }
    }

    fn open(&mut self, device: &DeviceSpec) {
        self.close();
        let (engine, mut controller) = Engine::new();
        let call = controller.take_call_out();
        let callback = Callback::new(engine, call, Arc::clone(&self.shared), Arc::clone(&self.first_output));
        let opened = buffer(device.buffer).and_then(|buffer| {
            let config = StreamConfig {
                sample_rate: SampleRate(device.sample_rate),
                buffer,
                inputs: device.inputs,
                outputs: device.outputs,
            };
            backend(device.backend)?
                .open(&DeviceId(device.id.clone()), config, Box::new(callback))
                .map_err(|e| e.to_string())
        });
        match opened {
            Ok(stream) => {
                let reported_latency_frames = stream.reported_latency_frames();
                self.run = Some(Running {
                    controller,
                    _stream: stream,
                });
                self.emit(&EngineEvent::Opened {
                    reported_latency_frames,
                });
                self.build_graph();
                let (on, first_output) = self.monitor;
                self.send(Command::Monitor { on, first_output });
            }
            Err(reason) => self.fail("open", None, reason),
        }
    }

    /// Stops the device; its engine and inserts go with it, and the plug-ins behind them once they're gone.
    fn close(&mut self) {
        self.run = None;
        self.pending.clear();
        let live = std::mem::take(&mut self.live);
        self.retired.extend(live.into_iter().flatten().flatten().flatten());
        self.retire();
    }

    /// Builds every strip from its spec and swaps the graph in; the running inserts go to garbage.
    fn build_graph(&mut self) {
        self.write_live();
        let old = std::mem::take(&mut self.live);
        self.retired.extend(old.into_iter().flatten().flatten().flatten());
        let specs = self.strips.clone();
        let mut strips = Vec::with_capacity(specs.len());
        for (i, spec) in specs.iter().enumerate() {
            let mut strip = Strip::new(spec.input.to_route(), spec.mix.to_mix());
            let mut live = [const { None }; SLOTS];
            for (k, slot) in spec.slots.iter().take(SLOTS).enumerate() {
                if let Some(slot) = slot.as_ref().filter(|s| !s.bypass)
                    && let Some((insert, built)) = self.make(i, k, slot)
                {
                    strip = strip.with_insert(k, insert);
                    live[k] = Some(built);
                }
            }
            strips.push(strip);
            self.live.push(live);
        }
        match Graph::try_new(strips) {
            Some(graph) => self.send(Command::Graph(Box::new(graph))),
            None => self.fail("strips", None, format!("more than {} strips", pf_audio::MAX_STRIPS)),
        }
    }

    fn place(&mut self, strip: usize, slot: usize, insert: Option<SlotSpec>) {
        let Some(spec) = self.strips.get_mut(strip).filter(|_| slot < SLOTS) else {
            return self.fail("insert", Some((strip, slot)), "no such slot".into());
        };
        if spec.slots.len() <= slot {
            spec.slots.resize(slot + 1, None);
        }
        spec.slots[slot].clone_from(&insert);
        self.write_live();
        if self.run.is_none() {
            return;
        }
        self.unbuild(strip, slot);
        let made = insert.filter(|s| !s.bypass).and_then(|s| self.make(strip, slot, &s));
        let insert = made.map(|(insert, built)| {
            self.set_live(strip, slot, Some(built));
            insert
        });
        self.send(Command::Edit(Edit::Place {
            at: SlotRef {
                strip: StripIndex(strip),
                slot,
            },
            insert,
        }));
    }

    fn bypass(&mut self, strip: usize, slot: usize, on: bool) {
        let Some(spec) = self.strips.get_mut(strip).and_then(|s| s.slots.get_mut(slot)?.as_mut()) else {
            return;
        };
        spec.bypass = on;
        let spec = spec.clone();
        self.write_live();
        let at = SlotRef {
            strip: StripIndex(strip),
            slot,
        };
        let built = self.live.get(strip).is_some_and(|l| l[slot].is_some());
        if built {
            self.send(Command::Edit(Edit::Bypass { at, on }));
        } else if !on && self.run.is_some() {
            // never loaded (it was bypassed from the start, e.g. by the crash marker): load it now
            if let Some((insert, built)) = self.make(strip, slot, &spec) {
                self.set_live(strip, slot, Some(built));
                self.send(Command::Edit(Edit::Place {
                    at,
                    insert: Some(insert),
                }));
            }
        }
    }

    fn open_editor(&mut self, strip: usize, slot: usize) {
        let name = self
            .strips
            .get(strip)
            .and_then(|s| s.slots.get(slot)?.as_ref())
            .map(|s| s.name.clone());
        let plugin = self
            .live
            .get_mut(strip)
            .and_then(|l| l.get_mut(slot)?.as_mut()?.as_mut());
        let opened = match (plugin, name) {
            (Some(hosted), Some(name)) => hosted.instance.open_editor(&name).map_err(|e| e.to_string()),
            _ => Err("no plug-in in that slot".into()),
        };
        if let Err(reason) = opened {
            self.fail("editor", Some((strip, slot)), reason);
        }
    }

    /// Makes a slot's insert, marked for the crash marker; `None` (and a `Failed` event) if it can't.
    fn make(&mut self, strip: usize, slot: usize, spec: &SlotSpec) -> Option<(Box<dyn Insert>, Built)> {
        let tag = tag(strip, slot);
        self.shared.loading.store(tag, Release);
        let made = match &spec.insert {
            InsertSpec::TestAbort if self.test_inserts => Ok((Box::new(TestAbort) as Box<dyn Insert>, None)),
            InsertSpec::TestAbort => Err("test inserts are off".to_owned()),
            InsertSpec::Vst3 {
                bundle,
                class,
                component,
                controller,
            } => load_vst3(bundle, class, component, controller).map(|(insert, built)| (insert, Some(built))),
            InsertSpec::Au {
                component_type,
                sub_type,
                manufacturer,
                state,
            } => load_au(*component_type, *sub_type, *manufacturer, state).map(|(insert, built)| (insert, Some(built))),
        };
        self.shared.loading.store(0, Release);
        match made {
            Ok((inner, built)) => {
                let marked = Marked {
                    inner,
                    shared: Arc::clone(&self.shared),
                    tag,
                };
                Some((Box::new(marked), built))
            }
            Err(reason) => {
                self.fail("insert", Some((strip, slot)), reason);
                None
            }
        }
    }

    fn set_live(&mut self, strip: usize, slot: usize, built: Option<Built>) {
        if let Some(s) = self.live.get_mut(strip).and_then(|l| l.get_mut(slot)) {
            *s = built;
        }
    }

    fn unbuild(&mut self, strip: usize, slot: usize) {
        if let Some(Some(Some(plugin))) = self.live.get_mut(strip).and_then(|l| l.get_mut(slot)).map(Option::take) {
            self.retired.push(plugin);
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

    fn tick(&mut self) {
        self.flush();
        if let Some(run) = &mut self.run {
            run.controller.collect_garbage();
            let mut events = Vec::new();
            while let Some(event) = run.controller.event() {
                match event {
                    Event::Latency { strip, frames } => events.push(EngineEvent::Latency { strip: strip.0, frames }),
                }
            }
            let meters = run.controller.meters();
            for i in 0..self.strips.len() {
                if let Some(level) = meters.strip(StripIndex(i)) {
                    self.shared.meters.put_strip(i, level);
                }
            }
            self.shared.meters.put_buses(meters.call_peak(), meters.monitor_peak());
            for e in &events {
                self.emit(e);
            }
        }
        self.restarts();
        self.retire();
        os::pump_windows();
    }

    /// Acts on what plug-ins asked since the last tick: a new latency goes to their insert, which the engine
    /// reads each block for the compensation (ADR-030).
    /// shortcut: the latency is re-read without the deactivate/activate the VST3 SDK asks for after
    /// `kLatencyChanged`, so a plug-in that reports its new figure only after reactivation keeps the old one until
    /// the slot is rebuilt; and a bus or setup change (`kIoChanged`, `kReloadComponent`) is taken and dropped. Both
    /// need the processor back before `activate`, as a device change does. Upgrade when a plug-in needs it.
    fn restarts(&mut self) {
        for hosted in self.live.iter_mut().flatten().flatten().flatten() {
            if hosted.instance.take_restart_flags().latency_changed() {
                hosted.latency.store(hosted.instance.latency_frames(), Relaxed);
            }
        }
    }

    /// Releases the plug-ins whose processor has come back and been dropped (the processor must go first).
    fn retire(&mut self) {
        self.retired.retain(|h| Arc::strong_count(&h.token) > 1);
    }

    fn write_live(&self) {
        let live = LivePlugins::of(&self.strips);
        // best effort: without the file the supervisor just can't name a plug-in
        if let Ok(json) = serde_json::to_vec(&live) {
            let _ = std::fs::write(self.state_dir.join(LIVE_PLUGINS), json);
        }
    }

    fn emit(&mut self, event: &EngineEvent) {
        let _ = wire::write(&mut self.out.lock(), event); // the app gone: stdin closes next and we quit
    }

    fn fail(&mut self, what: &str, at: Option<(usize, usize)>, reason: String) {
        self.emit(&EngineEvent::Failed {
            what: what.into(),
            at,
            reason,
        });
    }
}

fn load_vst3(
    bundle: &std::path::Path,
    class: &str,
    component: &[u8],
    controller: &[u8],
) -> Result<(Box<dyn Insert>, Hosted), String> {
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
    let processor = plugin
        .activate(f64::from(SampleRate::ENGINE.0), BLOCK)
        .map_err(|e| e.to_string())?;
    Ok(hosted(Instance::Vst3(plugin), processor))
}

/// The insert for `processor` and the instance that stays on the main thread.
fn hosted<P: crate::insert::Run + 'static>(instance: Instance, processor: P) -> (Box<dyn Insert>, Hosted) {
    let (token, latency) = (Arc::new(()), Arc::new(AtomicUsize::new(instance.latency_frames())));
    let insert = PluginInsert::new(processor, Arc::clone(&latency), Arc::clone(&token));
    (
        Box::new(insert),
        Hosted {
            instance,
            token,
            latency,
        },
    )
}

#[cfg(target_os = "macos")]
fn load_au(kind: u32, sub: u32, maker: u32, state: &[u8]) -> Result<(Box<dyn Insert>, Hosted), String> {
    use pf_plugins::mac::{AuId, AuPlugin};
    let mut plugin = AuPlugin::new(AuId { kind, sub, maker }).map_err(|e| e.to_string())?;
    if !state.is_empty() {
        let state = PluginState {
            component: state.to_vec(),
            controller: Vec::new(),
        };
        plugin.set_state(&state).map_err(|e| e.to_string())?;
    }
    let processor = plugin
        .activate(f64::from(SampleRate::ENGINE.0), BLOCK)
        .map_err(|e| e.to_string())?;
    Ok(hosted(Instance::Au(plugin), processor))
}

#[cfg(not(target_os = "macos"))]
fn load_au(_: u32, _: u32, _: u32, _: &[u8]) -> Result<(Box<dyn Insert>, Hosted), String> {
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

fn backend(kind: BackendKind) -> Result<Box<dyn Backend>, String> {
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
        #[cfg(all(windows, feature = "asio"))]
        BackendKind::Asio => Ok(Box::new(pf_audio_io::windows::Asio)),
        #[cfg(target_os = "macos")]
        BackendKind::CoreAudio => Ok(Box::new(pf_audio_io::mac::CoreAudio)),
        #[allow(unreachable_patterns)] // every kind has an arm on some OS
        _ => Err(format!("{kind:?} isn't on this computer")),
    }
}

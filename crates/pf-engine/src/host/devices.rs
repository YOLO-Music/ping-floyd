//! Finding, opening and closing the audio devices.

use super::{Host, REOPEN_AGAIN, Running, STALLED};
use crate::callback::Callback;
use crate::convert::{self, Converted};
use crate::edge::{self, AUX, Plug, Side};
use crate::jam;
use crate::null::Null;
use crate::wire::{BackendKind, DeviceEntry, DeviceSpec, EngineEvent, InputPick, Request};
use pf_audio::{AudioCallback, BufferSize, Command, Engine, SampleRate, StreamConfig};
use pf_audio_io::policy::{self, Api, Opened, Pick};
use pf_audio_io::{Backend, DeviceId, DeviceInfo};
use std::sync::Arc;
use std::sync::atomic::Ordering::{Relaxed, Release};
use std::time::Instant;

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
pub(super) fn reopen(last: Option<Instant>, now: Instant) -> bool {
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

impl Host {
    pub(super) fn devices(&mut self, kind: BackendKind) {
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

    pub(super) fn open(&mut self, device: &DeviceSpec) {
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
    pub(super) fn open_input(&mut self, input: &InputPick) {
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
            // by what was saved, not the default's name put in its place above
            let asio = policy::drivers_for(&input.label, &input.id, &asio);
            policy::device_for(label, id, asio, &endpoints, &others)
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
    pub(super) fn close(&mut self) {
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
    pub(super) fn start_aux(&mut self, k: usize, lost: Option<String>) {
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
    pub(super) fn start_output(&mut self) {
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
    pub(super) fn send_monitor(&mut self) {
        let (on, pair) = self.monitor;
        let first_output = if self.out_side.is_some() { 0 } else { pair };
        self.first_output.store(first_output, Release);
        self.send(Command::Monitor { on, first_output });
        self.jam.monitor_late(self.out_side.as_ref().map(Side::late));
    }

    /// Drops a side whose device stopped by itself, and says so.
    pub(super) fn check_sides(&mut self) {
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
}

//! WASAPI, event-driven: exclusive mode, or `IAudioClient3`'s low-latency shared mode.
//!
//! A device is one endpoint, so it has inputs or outputs, never both (as pf-host shows them).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

use ::windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use ::windows::Win32::Foundation::{CloseHandle, ERROR_NOT_FOUND, HANDLE, S_OK, WAIT_OBJECT_0};
use ::windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_BUFFER_SIZE_ERROR,
    AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_DEVICE_IN_USE, AUDCLNT_E_DEVICE_INVALIDATED,
    AUDCLNT_E_ENGINE_PERIODICITY_LOCKED, AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED, AUDCLNT_E_INVALID_DEVICE_PERIOD,
    AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, DEVICE_STATE_ACTIVE,
    EDataFlow, IAudioCaptureClient, IAudioClient, IAudioClient3, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    IMMEndpoint, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
    eCapture, eConsole, eRender,
};
use ::windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use ::windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use ::windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use ::windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use ::windows::core::{HRESULT, HSTRING, Interface};
use pf_audio::{AudioCallback, SampleRate, StreamConfig};

use super::block::{Block, Counters};
use super::format::{SampleFormat, exclusive_modes, hns, own, shared_sizes};
use super::thread::{Com, ProAudio, com_on_caller};
use crate::{Backend, DeviceId, DeviceInfo, Error, Stream, StreamStats};

/// Rates tried in exclusive mode, the engine's first (ADR-013).
const RATES: [u32; 4] = [48_000, 44_100, 96_000, 88_200];

/// Exclusive formats in the order tried: what interfaces run natively first.
const EXCLUSIVE: [(SampleFormat, u16); 5] = [
    (SampleFormat::I32, 32),
    (SampleFormat::I32, 24),
    (SampleFormat::I24, 24),
    (SampleFormat::I16, 16),
    (SampleFormat::F32, 32),
];

/// How a WASAPI stream shares its device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WasapiMode {
    /// The device is ours alone, at any period past its minimum; other apps lose it meanwhile.
    Exclusive,
    /// Windows' mixer at its own rate, at the periods `IAudioClient3` allows.
    Shared,
}

/// Windows audio (WASAPI) in one mode.
#[derive(Clone, Copy, Debug)]
pub struct Wasapi {
    /// Exclusive or shared.
    pub mode: WasapiMode,
}

impl Backend for Wasapi {
    fn name(&self) -> &'static str {
        match self.mode {
            WasapiMode::Shared => "WASAPI",
            WasapiMode::Exclusive => "WASAPI exclusive",
        }
    }

    fn devices(&self) -> Result<Vec<DeviceInfo>, Error> {
        com_on_caller();
        // SAFETY: COM is initialised on this thread.
        let all: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
        let mut out = Vec::new();
        for flow in [eCapture, eRender] {
            // SAFETY: plain COM calls on a live enumerator.
            let list = unsafe { all.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }?;
            // SAFETY: as above.
            let count = unsafe { list.GetCount() }?;
            for i in 0..count {
                // A device unplugged while we list it just drops out of the list.
                // SAFETY: i is below the collection's count.
                if let Ok(info) = unsafe { list.Item(i) }
                    .map_err(Error::from)
                    .and_then(|d| describe(&d, flow, self.mode))
                {
                    out.push(info);
                }
            }
        }
        Ok(out)
    }

    fn open(
        &self,
        device: &DeviceId,
        config: StreamConfig,
        callback: Box<dyn AudioCallback>,
    ) -> Result<Box<dyn Stream>, Error> {
        let (ready, started) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let counters = Arc::new(Counters::default());
        let (id, mode, s, c) = (device.0.clone(), self.mode, stop.clone(), counters.clone());
        // Every COM object lives on the audio thread itself, so nothing crosses apartments.
        let thread = std::thread::Builder::new()
            .name("pf-audio-wasapi".into())
            .spawn(move || run(&id, mode, config, callback, &s, &c, &ready))
            .map_err(|e| Error::Driver(e.to_string()))?;
        let latency = match started.recv() {
            Ok(Ok(latency)) => latency,
            Ok(Err(e)) => {
                let _ = thread.join();
                return Err(e);
            }
            Err(_) => {
                let _ = thread.join();
                return Err(Error::Driver("the audio thread ended".into()));
            }
        };
        Ok(Box::new(WasapiStream {
            stop,
            counters,
            latency,
            thread: Some(thread),
        }))
    }
}

/// A running WASAPI stream; dropping it stops the device and joins its thread.
struct WasapiStream {
    stop: Arc<AtomicBool>,
    counters: Arc<Counters>,
    latency: Option<u32>,
    thread: Option<JoinHandle<()>>,
}

impl Stream for WasapiStream {
    fn stats(&self) -> StreamStats {
        self.counters.stats()
    }

    fn ended(&self) -> Option<Error> {
        self.counters.ended()
    }

    fn reported_latency_frames(&self) -> Option<u32> {
        self.latency
    }
}

impl Drop for WasapiStream {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Windows' words for an error, or its code: it has none for its own audio errors.
fn words(e: &::windows::core::Error) -> String {
    match e.message() {
        m if m.trim().is_empty() => format!("Windows audio error {:#010X}", e.code().0),
        m => m,
    }
}

impl From<::windows::core::Error> for Error {
    fn from(e: ::windows::core::Error) -> Self {
        let code = e.code();
        if code == AUDCLNT_E_DEVICE_INVALIDATED || code == HRESULT::from_win32(ERROR_NOT_FOUND.0) {
            Self::DeviceGone
        } else if code == AUDCLNT_E_DEVICE_IN_USE || code == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED {
            Self::DeviceBusy
        } else if [
            AUDCLNT_E_UNSUPPORTED_FORMAT,
            AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED,
            AUDCLNT_E_BUFFER_SIZE_ERROR,
            AUDCLNT_E_INVALID_DEVICE_PERIOD,
            AUDCLNT_E_ENGINE_PERIODICITY_LOCKED,
        ]
        .contains(&code)
        {
            Self::Unsupported(words(&e))
        } else {
            Self::Driver(words(&e))
        }
    }
}

/// Windows' default output endpoint (the console role's), by its id; `None` with no output at all.
///
/// # Errors
/// COM failing to list endpoints.
pub fn default_output() -> Result<Option<DeviceId>, Error> {
    default_endpoint(eRender)
}

/// Windows' default input endpoint (the console role's), by its id; `None` with no input at all.
///
/// # Errors
/// COM failing to list endpoints.
pub fn default_input() -> Result<Option<DeviceId>, Error> {
    default_endpoint(eCapture)
}

fn default_endpoint(flow: EDataFlow) -> Result<Option<DeviceId>, Error> {
    com_on_caller();
    // SAFETY: COM is initialised on this thread; the id string is freed once copied.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let Ok(device) = all.GetDefaultAudioEndpoint(flow, eConsole) else {
            return Ok(None);
        };
        let p = device.GetId()?;
        let id = p.to_string();
        CoTaskMemFree(Some(p.0.cast()));
        Ok(Some(DeviceId(id.map_err(|e| Error::Driver(e.to_string()))?)))
    }
}

fn describe(device: &IMMDevice, flow: EDataFlow, mode: WasapiMode) -> Result<DeviceInfo, Error> {
    // SAFETY: plain COM calls on a live device; the id string is freed once copied.
    let (id, name, client) = unsafe {
        let p = device.GetId()?;
        let id = p.to_string();
        CoTaskMemFree(Some(p.0.cast()));
        let name = device
            .OpenPropertyStore(STGM_READ)?
            .GetValue(&PKEY_Device_FriendlyName)?
            .to_string();
        (
            id.map_err(|e| Error::Driver(e.to_string()))?,
            name,
            device.Activate::<IAudioClient>(CLSCTX_ALL, None)?,
        )
    };
    let mix = MixFormat::get(&client)?;
    let wave = mix.wave();
    let (sample_rates, buffer_sizes) = match mode {
        WasapiMode::Shared => (vec![SampleRate(wave.nSamplesPerSec)], shared_periods(&client, &mix)?),
        WasapiMode::Exclusive => {
            let rates: Vec<u32> = RATES
                .into_iter()
                .filter(|&r| exclusive_formats(&client, &mix, r).next().is_some())
                .collect();
            let mut min = 0;
            // SAFETY: a valid out pointer.
            unsafe { client.GetDevicePeriod(None, Some(&raw mut min)) }?;
            let (rates, sizes) = exclusive_modes(min, &rates);
            (rates.into_iter().map(SampleRate).collect(), sizes)
        }
    };
    let (inputs, outputs) = if flow == eCapture {
        (wave.nChannels, 0)
    } else {
        (0, wave.nChannels)
    };
    Ok(DeviceInfo {
        id: DeviceId(id),
        name,
        inputs,
        outputs,
        sample_rates,
        buffer_sizes,
        // an endpoint's channels have no names: the endpoint is the name
        input_names: Vec::new(),
    })
}

/// The periods `IAudioClient3` runs this device's mix format at, its own default period among them;
/// none before Windows 10.
fn shared_periods(client: &IAudioClient, mix: &MixFormat) -> Result<Vec<pf_audio::BufferSize>, Error> {
    let Ok(c3) = client.cast::<IAudioClient3>() else {
        return Ok(Vec::new());
    };
    if mix.sample_format().is_none() {
        return Ok(Vec::new());
    }
    let (mut default, mut fundamental, mut min, mut max) = (0, 0, 0, 0);
    // SAFETY: the mix format pointer is live and the out pointers valid.
    unsafe {
        c3.GetSharedModeEnginePeriod(
            mix.0,
            &raw mut default,
            &raw mut fundamental,
            &raw mut min,
            &raw mut max,
        )
    }?;
    Ok(shared_sizes(default, fundamental, min, max))
}

/// The period Windows' mixer runs `device` at now: the only one it takes while another app has it locked.
pub(super) fn current_period(device: &DeviceId) -> Option<pf_audio::BufferSize> {
    com_on_caller();
    let (mut format, mut frames) = (std::ptr::null_mut(), 0);
    // SAFETY: plain COM calls on a live device with valid out pointers.
    unsafe {
        let client: IAudioClient3 = find(&device.0).ok()?.Activate(CLSCTX_ALL, None).ok()?;
        client
            .GetCurrentSharedModeEnginePeriod(&raw mut format, &raw mut frames)
            .ok()?;
    }
    drop(MixFormat(format)); // ours to free
    own(frames)
}

/// The device's mix format, freed on drop.
struct MixFormat(*mut WAVEFORMATEX);

impl MixFormat {
    fn get(client: &IAudioClient) -> Result<Self, Error> {
        // SAFETY: a plain COM call; we own the returned allocation.
        Ok(Self(unsafe { client.GetMixFormat() }?))
    }

    fn wave(&self) -> WAVEFORMATEX {
        // SAFETY: GetMixFormat returned a valid WAVEFORMATEX.
        unsafe { self.0.read_unaligned() }
    }

    fn sample_format(&self) -> Option<SampleFormat> {
        // SAFETY: as above; the extensible tail is read only when the tag says it's there.
        unsafe { sample_format(self.0) }
    }

    /// The speaker mask exclusive formats copy, 0 when the mix format has none.
    fn mask(&self) -> u32 {
        if u32::from(self.wave().wFormatTag) == WAVE_FORMAT_EXTENSIBLE {
            // SAFETY: the tag says the extensible struct is there.
            unsafe { self.0.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() }.dwChannelMask
        } else {
            0
        }
    }
}

impl Drop for MixFormat {
    fn drop(&mut self) {
        // SAFETY: GetMixFormat's allocation, freed once.
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}

/// What `fmt` stores per sample, if we can convert it.
///
/// # Safety
/// `fmt` points at a valid `WAVEFORMATEX`, followed by the extensible part when its tag says so.
unsafe fn sample_format(fmt: *const WAVEFORMATEX) -> Option<SampleFormat> {
    // SAFETY: the caller's promise.
    let wave = unsafe { fmt.read_unaligned() };
    let float = match u32::from(wave.wFormatTag) {
        WAVE_FORMAT_IEEE_FLOAT => true,
        WAVE_FORMAT_PCM => false,
        WAVE_FORMAT_EXTENSIBLE => {
            // SAFETY: the tag says the extensible struct is there.
            let sub = unsafe { fmt.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() }.SubFormat;
            if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                true
            } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
                false
            } else {
                return None;
            }
        }
        _ => return None,
    };
    match (float, wave.wBitsPerSample) {
        (true, 32) => Some(SampleFormat::F32),
        (false, 16) => Some(SampleFormat::I16),
        (false, 24) => Some(SampleFormat::I24),
        (false, 32) => Some(SampleFormat::I32),
        _ => None,
    }
}

fn wave(channels: u16, mask: u32, rate: u32, format: SampleFormat, valid_bits: u16) -> WAVEFORMATEXTENSIBLE {
    let bits = (format.bytes() * 8) as u16;
    let block = channels * bits / 8;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * u32::from(block),
            nBlockAlign: block,
            wBitsPerSample: bits,
            cbSize: 22, // the extensible part's size
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: valid_bits,
        },
        dwChannelMask: mask,
        SubFormat: if format == SampleFormat::F32 {
            KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            KSDATAFORMAT_SUBTYPE_PCM
        },
    }
}

/// The exclusive formats the device says it takes at `rate`, best first, without opening it.
fn exclusive_formats(
    client: &IAudioClient,
    mix: &MixFormat,
    rate: u32,
) -> impl Iterator<Item = (WAVEFORMATEXTENSIBLE, SampleFormat)> {
    let (channels, mask) = (mix.wave().nChannels, mix.mask());
    EXCLUSIVE
        .into_iter()
        .map(move |(f, valid)| (wave(channels, mask, rate, f, valid), f))
        .filter(|(w, _)| {
            // SAFETY: a valid format pointer for the call's duration.
            let ok = unsafe { client.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &raw const w.Format, None) };
            ok == S_OK
        })
}

/// Initialises `client` exclusive at the best format the device takes at `rate`. Some drivers pass
/// `IsFormatSupported` and then refuse that format; a client that failed `Initialize` can't be
/// initialised again, so each retry activates a fresh one.
fn init_exclusive(
    device: &IMMDevice,
    client: &mut IAudioClient,
    mix: &MixFormat,
    frames: usize,
    rate: u32,
) -> Result<SampleFormat, Error> {
    let period = hns(frames, rate);
    for (wave, format) in exclusive_formats(client, mix, rate).collect::<Vec<_>>() {
        // SAFETY: the format lives on this stack for the call.
        let done = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                period,
                period,
                &raw const wave.Format,
                None,
            )
        };
        match done {
            Ok(()) => return Ok(format),
            Err(e) if e.code() == AUDCLNT_E_UNSUPPORTED_FORMAT => {
                // SAFETY: a plain COM call on a live device.
                *client = unsafe { device.Activate(CLSCTX_ALL, None) }?;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(Error::Rate(None))
}

/// A Win32 event, closed on drop.
struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

enum Io {
    Render(IAudioRenderClient),
    Capture(IAudioCaptureClient),
}

/// One initialised endpoint, ready to start.
struct Session {
    client: IAudioClient,
    io: Io,
    event: Event,
    format: SampleFormat,
    /// The device's channels, interleaved in its buffer.
    channels: usize,
    /// Frames in the endpoint buffer.
    buffer: u32,
    /// The rate the stream runs at.
    rate: u32,
    exclusive: bool,
}

/// The audio thread: opens the endpoint, says how that went, then runs it until `stop`.
fn run(
    id: &str,
    mode: WasapiMode,
    config: StreamConfig,
    callback: Box<dyn AudioCallback>,
    stop: &AtomicBool,
    counters: &Arc<Counters>,
    ready: &mpsc::SyncSender<Result<Option<u32>, Error>>,
) {
    let _com = Com::multithreaded();
    let (session, latency) = match Session::open(id, mode, config) {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let io = (usize::from(config.inputs), usize::from(config.outputs));
    // Shared mode has slack in its buffer: only Windows running dry counts there.
    let late_at = (mode == WasapiMode::Exclusive).then_some(config.sample_rate.0);
    let mut block = Block::new(callback, config.buffer.frames(), late_at, io, counters.clone());
    let _pro_audio = ProAudio::join();
    // SAFETY: an initialised client.
    if let Err(e) = unsafe { session.client.Start() } {
        let _ = ready.send(Err(e.into()));
        return;
    }
    let _ = ready.send(Ok(latency));
    let ended = session.pump(&mut block, stop, counters);
    // SAFETY: as above.
    let _ = unsafe { session.client.Stop() };
    let why = ended.as_ref().err().cloned();
    // Windows invalidates a shared stream when another app changes the device's format.
    // An exclusive stream runs apart from the mix rate, so only a shared one can tell.
    if mode == WasapiMode::Shared
        && ended.is_err_and(|e| e.code() == AUDCLNT_E_DEVICE_INVALIDATED)
        && rate_moved(id, session.rate)
    {
        counters.rate_changes.fetch_add(1, Relaxed);
    }
    // Last, so a supervisor that sees it also sees the rate change.
    if let Some(e) = why {
        let _ = counters.ended.set(e.into());
    }
}

/// Whether the device is still here at a mix rate other than `rate`.
fn rate_moved(id: &str, rate: u32) -> bool {
    let now = || -> Result<u32, Error> {
        // SAFETY: a plain COM call on a live device.
        let client: IAudioClient = unsafe { find(id)?.Activate(CLSCTX_ALL, None) }?;
        Ok(MixFormat::get(&client)?.wave().nSamplesPerSec)
    };
    now().is_ok_and(|r| r != rate)
}

fn find(id: &str) -> Result<IMMDevice, Error> {
    // SAFETY: COM is initialised on this thread.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        Ok(all.GetDevice(&HSTRING::from(id))?)
    }
}

impl Session {
    /// Opens endpoint `id` for `config`; also returns the latency Windows reports plus a period.
    fn open(id: &str, mode: WasapiMode, config: StreamConfig) -> Result<(Self, Option<u32>), Error> {
        let device = find(id)?;
        // SAFETY: plain COM calls on a live device.
        let (flow, mut client) = unsafe {
            (
                device.cast::<IMMEndpoint>()?.GetDataFlow()?,
                device.Activate::<IAudioClient>(CLSCTX_ALL, None)?,
            )
        };
        let mix = MixFormat::get(&client)?;
        let channels = mix.wave().nChannels;
        let (inputs, outputs) = if flow == eCapture { (channels, 0) } else { (0, channels) };
        if config.inputs > inputs || config.outputs > outputs || config.inputs + config.outputs == 0 {
            return Err(Error::Unsupported(format!(
                "{} in / {} out on an endpoint with {inputs} / {outputs}",
                config.inputs, config.outputs
            )));
        }
        let (frames, rate) = (config.buffer.frames(), config.sample_rate.0);
        let format = match mode {
            WasapiMode::Shared => {
                let mixed = mix.wave().nSamplesPerSec;
                if mixed != rate {
                    return Err(Error::Rate(Some(mixed)));
                }
                // Windows refuses a period it can't run, a listed one too while another app has its own locked
                let format = mix
                    .sample_format()
                    .ok_or_else(|| Error::Unsupported("its mix format".into()))?;
                // SAFETY: the mix format pointer is live for the call.
                unsafe {
                    client.cast::<IAudioClient3>()?.InitializeSharedAudioStream(
                        AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                        frames as u32,
                        mix.0,
                        None,
                    )
                }?;
                format
            }
            WasapiMode::Exclusive => init_exclusive(&device, &mut client, &mix, frames, rate)?,
        };
        // SAFETY: plain calls on the initialised client.
        let buffer = unsafe { client.GetBufferSize() }?;
        if buffer < frames as u32 || (mode == WasapiMode::Exclusive && buffer != frames as u32) {
            return Err(Error::Unsupported(format!("{frames} frames: the device gave {buffer}")));
        }
        // SAFETY: an unnamed auto-reset event, owned by `Event`.
        let event = Event(unsafe { CreateEventW(None, false, false, None) }?);
        // SAFETY: plain calls on the initialised client.
        let io = unsafe {
            client.SetEventHandle(event.0)?;
            if flow == eCapture {
                Io::Capture(client.GetService()?)
            } else {
                let render: IAudioRenderClient = client.GetService()?;
                render.GetBuffer(buffer)?; // start from silence
                render.ReleaseBuffer(buffer, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
                Io::Render(render)
            }
        };
        // SAFETY: as above.
        let latency = unsafe { client.GetStreamLatency() }
            .ok()
            .map(|hns| (hns.max(0) as u64 * u64::from(rate) / 10_000_000) as u32 + frames as u32);
        let exclusive = mode == WasapiMode::Exclusive;
        let session = Self {
            client,
            io,
            event,
            format,
            channels: usize::from(channels),
            buffer,
            rate,
            exclusive,
        };
        Ok((session, latency))
    }

    /// Waits for each period and moves it through `block` until `stop` or a device error.
    fn pump(&self, block: &mut Block, stop: &AtomicBool, counters: &Counters) -> ::windows::core::Result<()> {
        let mut fill = 0;
        let mut first = true;
        while !stop.load(Relaxed) {
            // SAFETY: our live event; the timeout lets `stop` through when the device goes quiet.
            if unsafe { WaitForSingleObject(self.event.0, 200) } != WAIT_OBJECT_0 {
                // A device that went away may just stop signalling: this call tells.
                // SAFETY: a plain call on the running client.
                unsafe { self.client.GetCurrentPadding() }?;
                continue;
            }
            match &self.io {
                Io::Render(r) => self.render(r, block, counters)?,
                Io::Capture(c) => self.capture(c, block, &mut fill, &mut first, counters)?,
            }
        }
        Ok(())
    }

    fn render(
        &self,
        render: &IAudioRenderClient,
        block: &mut Block,
        counters: &Counters,
    ) -> ::windows::core::Result<()> {
        let frames = block.frames() as u32;
        let mut free = if self.exclusive {
            frames // each event wants the whole buffer, which is one period
        } else {
            // SAFETY: a plain call on the running client.
            let padding = unsafe { self.client.GetCurrentPadding() }?;
            // With room for two periods, an empty buffer means Windows ran dry.
            if padding == 0 && self.buffer >= 2 * frames {
                counters.dropouts.fetch_add(1, Relaxed);
            }
            self.buffer - padding
        };
        while free >= frames {
            block.run();
            let len = frames as usize * self.channels * self.format.bytes();
            // SAFETY: GetBuffer lends `frames` frames of the stream's format until ReleaseBuffer.
            let out = unsafe { std::slice::from_raw_parts_mut(render.GetBuffer(frames)?, len) };
            out.fill(0);
            for c in 0..block.outputs() {
                self.format.encode(block.output(c), out, self.channels, c);
            }
            // SAFETY: releases what GetBuffer lent.
            unsafe { render.ReleaseBuffer(frames, 0) }?;
            free -= frames;
        }
        Ok(())
    }

    fn capture(
        &self,
        capture: &IAudioCaptureClient,
        block: &mut Block,
        fill: &mut usize,
        first: &mut bool,
        counters: &Counters,
    ) -> ::windows::core::Result<()> {
        let frames = block.frames();
        let stride = self.channels * self.format.bytes();
        // SAFETY: plain calls on the running client.
        while unsafe { capture.GetNextPacketSize() }? > 0 {
            let (mut data, mut n, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
            // SAFETY: valid out pointers.
            unsafe { capture.GetBuffer(&raw mut data, &raw mut n, &raw mut flags, None, None) }?;
            // Windows flags the first packet of every stream; a later one is a glitch.
            let was_first = std::mem::replace(first, false);
            if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 && !was_first {
                counters.dropouts.fetch_add(1, Relaxed);
            }
            let n = n as usize;
            let src: &[u8] = if data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                &[]
            } else {
                // SAFETY: GetBuffer lends `n` frames of the stream's format until ReleaseBuffer.
                unsafe { std::slice::from_raw_parts(data, n * stride) }
            };
            let mut at = 0;
            while at < n {
                let take = (frames - *fill).min(n - at);
                for c in 0..block.inputs() {
                    let dst = &mut block.input_mut(c)[*fill..*fill + take];
                    match src.get(at * stride..(at + take) * stride) {
                        Some(src) => self.format.decode(src, self.channels, c, dst),
                        None => dst.fill(0.0), // a silent packet
                    }
                }
                (*fill, at) = (*fill + take, at + take);
                if *fill == frames {
                    block.run();
                    *fill = 0;
                }
            }
            // SAFETY: releases what GetBuffer lent.
            unsafe { capture.ReleaseBuffer(n as u32) }?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_formats_map_to_sample_formats() {
        let ext = |f, valid| wave(2, 3, 48_000, f, valid);
        for (f, valid) in EXCLUSIVE {
            let w = ext(f, valid);
            // SAFETY: a full extensible struct on the stack.
            assert_eq!(unsafe { sample_format(&raw const w.Format) }, Some(f));
        }
        let mut plain = ext(SampleFormat::I16, 16).Format;
        plain.wFormatTag = WAVE_FORMAT_PCM as u16;
        // SAFETY: a plain WAVEFORMATEX on the stack, read without its tail.
        assert_eq!(unsafe { sample_format(&raw const plain) }, Some(SampleFormat::I16));
        plain.wFormatTag = WAVE_FORMAT_IEEE_FLOAT as u16; // 16-bit float doesn't exist
        // SAFETY: as above.
        assert_eq!(unsafe { sample_format(&raw const plain) }, None);
        let w = ext(SampleFormat::I24, 24);
        assert_eq!((w.Format.nBlockAlign, w.Format.nAvgBytesPerSec), (6, 288_000));
    }
}

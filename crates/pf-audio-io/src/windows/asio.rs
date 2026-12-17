//! ASIO through `asio-sys` (Apache-2.0), which builds Steinberg's SDK from `CPAL_ASIO_DIR`.
//!
//! ASIO loads one driver per process, so a stream holds it and other drivers can't be listed
//! meanwhile.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::{AcqRel, Relaxed, Release};
use std::sync::{Arc, LazyLock};

use asio_sys::{
    AsioDriverEvent, AsioError, AsioMessageSelectors, AsioSampleType, AsioStreams, BufferCallbackId, BufferPreference,
    CallbackInfo, Driver, DriverEventCallbackId, LoadDriverError,
};
use pf_audio::{AudioCallback, SampleRate, StreamConfig};

use super::block::{Block, Counters};
use super::format::{SampleFormat, asio_sizes};
use super::thread::com_on_caller;
use crate::{Backend, DeviceId, DeviceInfo, Error, Stream, StreamStats};

/// Rates offered when the driver takes them, the engine's first (ADR-013).
const RATES: [u32; 4] = [48_000, 44_100, 96_000, 88_200];

/// The process's one ASIO host.
static ASIO: LazyLock<asio_sys::Asio> = LazyLock::new(asio_sys::Asio::new);

/// Set while an ASIO stream is open: a second `open` gets the loaded driver back, and preparing
/// it would recreate the buffers under the first stream's callback.
static OPEN: AtomicBool = AtomicBool::new(false);

/// The process's one ASIO stream slot; dropping it frees the slot.
struct OneStream;

impl OneStream {
    fn take() -> Result<Self, Error> {
        if OPEN.swap(true, AcqRel) {
            Err(Error::DeviceBusy)
        } else {
            Ok(Self)
        }
    }
}

impl Drop for OneStream {
    fn drop(&mut self) {
        OPEN.store(false, Release);
    }
}

/// Steinberg ASIO drivers.
#[derive(Clone, Copy, Debug, Default)]
pub struct Asio;

impl Backend for Asio {
    fn name(&self) -> &'static str {
        "ASIO"
    }

    fn devices(&self) -> Result<Vec<DeviceInfo>, Error> {
        com_on_caller();
        // shortcut: a driver that fails to load (broken, or another is loaded by a running stream)
        // is left out; list again once the stream closes.
        Ok(ASIO
            .driver_names()
            .into_iter()
            .filter_map(|name| {
                let driver = ASIO.load_driver(&name).ok()?;
                describe(&driver).ok()
            })
            .collect())
    }

    fn open(
        &self,
        device: &DeviceId,
        config: StreamConfig,
        callback: Box<dyn AudioCallback>,
    ) -> Result<Box<dyn Stream>, Error> {
        // Every early return below drops it, freeing the slot again.
        let slot = OneStream::take()?;
        com_on_caller();
        let driver = ASIO.load_driver(&device.0).map_err(|e| match e {
            LoadDriverError::DriverAlreadyExists => Error::DeviceBusy,
            LoadDriverError::LoadDriverFailed => Error::DeviceGone,
            LoadDriverError::InitializationFailed(e) => driver_error(&e),
        })?;
        let info = describe(&driver)?;
        if config.inputs > info.inputs || config.outputs > info.outputs || config.inputs + config.outputs == 0 {
            return Err(Error::Unsupported(format!(
                "{} in / {} out on a driver with {} / {}",
                config.inputs, config.outputs, info.inputs, info.outputs
            )));
        }
        if !info.buffer_sizes.contains(&config.buffer) {
            return Err(Error::Unsupported(format!(
                "{} frames; the driver offers {:?} (its own control panel sets it)",
                config.buffer.frames(),
                info.buffer_sizes
            )));
        }
        let rate = f64::from(config.sample_rate.0);
        if (driver.sample_rate().map_err(|e| driver_error(&e))? - rate).abs() >= 1.0 {
            driver.set_sample_rate(rate).map_err(|e| driver_error(&e))?;
        }
        let ins = usize::from(config.inputs);
        let outs = usize::from(config.outputs);
        let in_format = if ins > 0 {
            format(driver.input_data_type())?
        } else {
            SampleFormat::F32
        };
        let out_format = if outs > 0 {
            format(driver.output_data_type())?
        } else {
            SampleFormat::F32
        };
        let frames = config.buffer.frames();
        let mut streams = AsioStreams {
            input: None,
            output: None,
        };
        if ins > 0 {
            streams = driver
                .prepare_input_stream(None, ins, Some(i32::from(frames as u16)))
                .map_err(|e| driver_error(&e))?;
        }
        if outs > 0 {
            streams = driver
                .prepare_output_stream(streams.input, outs, Some(i32::from(frames as u16)))
                .map_err(|e| driver_error(&e))?;
        }
        let halves = |s: &Option<asio_sys::AsioStream>| {
            Halves(s.iter().flat_map(|s| &s.buffer_infos).map(|b| b.buffers).collect())
        };
        let (inputs, outputs) = (halves(&streams.input), halves(&streams.output));
        let counters = Arc::new(Counters::default());
        let mut block = Block::new(
            callback,
            frames,
            Some(config.sample_rate.0),
            (ins, outs),
            counters.clone(),
        );
        let faults = counters.clone();
        // No MMCSS here: the driver owns its callback thread and sets its priority (ADR-032).
        let callback = driver.add_callback(move |info: &CallbackInfo| {
            let period = catch_unwind(AssertUnwindSafe(|| {
                let half = (info.buffer_index & 1) as usize;
                for c in 0..inputs.len() {
                    // SAFETY: the driver's half buffer for this period, `frames` samples long.
                    let src = unsafe { inputs.bytes(c, half, frames * in_format.bytes()) };
                    in_format.decode(src, 1, 0, block.input_mut(c));
                }
                block.run();
                for c in 0..outputs.len() {
                    // SAFETY: as above, and only the driver reads it after we return.
                    let dst = unsafe { outputs.bytes(c, half, frames * out_format.bytes()) };
                    out_format.encode(block.output(c), dst, 1, 0);
                }
            }));
            if let Err(payload) = period {
                std::mem::forget(payload); // freeing on the audio thread is forbidden
                faults.faults.fetch_add(1, Relaxed);
            }
        });
        let events = driver.add_event_callback(listener(counters.clone()));
        let latency = driver
            .latencies()
            .ok()
            .map(|l| (l.input.max(0) + l.output.max(0)) as u32);
        let stream = AsioStream {
            driver,
            callback,
            events,
            counters,
            latency,
            _slot: slot,
        };
        stream.driver.start().map_err(|e| driver_error(&e))?;
        Ok(Box::new(stream))
    }
}

/// Counts what the driver reports: overloads and lost sync as dropouts, a new rate as a rate change;
/// a reset request ends the stream.
fn listener(counters: Arc<Counters>) -> impl Fn(AsioDriverEvent) -> bool + Send + Sync + 'static {
    move |event| match event {
        AsioDriverEvent::SampleRateChanged(_) => {
            counters.rate_changes.fetch_add(1, Relaxed);
            false
        }
        // An unplug, or a change in the driver's own control panel: most drivers stop calling
        // back until the host recreates the buffers, so the stream has ended.
        AsioDriverEvent::Message {
            selector: AsioMessageSelectors::kAsioResetRequest,
            ..
        } => {
            counters.reset.store(true, Relaxed);
            true
        }
        AsioDriverEvent::Message {
            selector: AsioMessageSelectors::kAsioOverload | AsioMessageSelectors::kAsioResyncRequest,
            ..
        } => {
            counters.dropouts.fetch_add(1, Relaxed);
            true
        }
        // asio-sys answers for the others; overloads are ours to say we take
        AsioDriverEvent::Message {
            selector: AsioMessageSelectors::kAsioSelectorSupported,
            value,
        } => value == AsioMessageSelectors::kAsioOverload as i32,
        AsioDriverEvent::Message { .. } => false,
    }
}

/// A running ASIO stream; dropping it stops the driver and unloads it.
struct AsioStream {
    driver: Driver,
    callback: BufferCallbackId,
    events: DriverEventCallbackId,
    counters: Arc<Counters>,
    latency: Option<u32>,
    /// Last: the slot frees only after `drop` has disposed the buffers.
    _slot: OneStream,
}

impl Stream for AsioStream {
    fn stats(&self) -> StreamStats {
        self.counters.stats()
    }

    fn reported_latency_frames(&self) -> Option<u32> {
        self.latency
    }

    fn ended(&self) -> Option<Error> {
        self.counters.ended()
    }
}

impl Drop for AsioStream {
    fn drop(&mut self) {
        // ASIOStop returns once the driver stops calling back.
        let _ = self.driver.stop();
        self.driver.remove_callback(self.callback);
        self.driver.remove_event_callback(self.events);
        let _ = self.driver.dispose_buffers();
    }
}

/// Each channel's two half buffers, as `createBuffers` gave them.
struct Halves(Vec<[*mut c_void; 2]>);

// SAFETY: the driver's buffers live from createBuffers to disposeBuffers, and only the
// driver's callback thread touches them through this.
unsafe impl Send for Halves {}

impl Halves {
    fn len(&self) -> usize {
        self.0.len()
    }

    /// # Safety
    /// The driver is prepared, `half` is the one it handed this period, and `len` is its size in bytes.
    #[allow(clippy::mut_from_ref)] // the driver's memory, not ours
    unsafe fn bytes(&self, c: usize, half: usize, len: usize) -> &mut [u8] {
        match self.0.get(c).map(|h| h[half]) {
            // SAFETY: the caller's promise.
            Some(p) if !p.is_null() => unsafe { std::slice::from_raw_parts_mut(p.cast(), len) },
            _ => &mut [],
        }
    }
}

fn describe(driver: &Driver) -> Result<DeviceInfo, Error> {
    let channels = driver.channels().map_err(|e| driver_error(&e))?;
    let range = driver.buffersize_range().map_err(|e| driver_error(&e))?;
    // asio-sys reads ASIO's granularity -1 (powers of two) as `Only`, 0 (one size) as `Preferred`
    let (preferred, granularity) = match range.preferred {
        BufferPreference::Only(p) => (p.cast_signed(), -1),
        BufferPreference::Preferred(p) => (p.cast_signed(), 0),
        BufferPreference::Stepped { preferred, step } => (preferred.cast_signed(), step.cast_signed()),
    };
    let rates = RATES
        .into_iter()
        .filter(|&r| driver.can_sample_rate(f64::from(r)).unwrap_or(false));
    Ok(DeviceInfo {
        id: DeviceId(driver.name().to_owned()),
        name: driver.name().to_owned(),
        inputs: u16::try_from(channels.ins.max(0)).unwrap_or(u16::MAX),
        outputs: u16::try_from(channels.outs.max(0)).unwrap_or(u16::MAX),
        sample_rates: rates.map(SampleRate).collect(),
        buffer_sizes: asio_sizes(range.min, range.max, preferred, granularity),
    })
}

fn format(t: Result<AsioSampleType, AsioError>) -> Result<SampleFormat, Error> {
    match t.map_err(|e| driver_error(&e))? {
        AsioSampleType::ASIOSTInt16LSB => Ok(SampleFormat::I16),
        AsioSampleType::ASIOSTInt24LSB => Ok(SampleFormat::I24),
        AsioSampleType::ASIOSTInt32LSB => Ok(SampleFormat::I32),
        AsioSampleType::ASIOSTFloat32LSB => Ok(SampleFormat::F32),
        other => Err(Error::Unsupported(format!("the driver's sample type {other:?}"))),
    }
}

fn driver_error(e: &AsioError) -> Error {
    match e {
        AsioError::NoDrivers | AsioError::HardwareMalfunction | AsioError::HardwareStuck => Error::DeviceGone,
        AsioError::NoRate | AsioError::InvalidBufferSize => Error::Unsupported(e.to_string()),
        _ => Error::Driver(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use pf_audio::{BufferSize, Planar};

    use super::*;

    struct Silent;
    impl AudioCallback for Silent {
        fn process(&mut self, _: &Planar<'_>, output: &mut Planar<'_>) {
            output.silence();
        }
    }

    #[test]
    fn a_second_stream_is_busy_until_the_first_closes() {
        let first = OneStream::take().unwrap();
        let config = StreamConfig {
            sample_rate: SampleRate::ENGINE,
            buffer: BufferSize::F128,
            inputs: 0,
            outputs: 2,
        };
        let second = Asio.open(&DeviceId("any driver".into()), config, Box::new(Silent));
        assert!(matches!(second, Err(Error::DeviceBusy)));
        drop(first);
        drop(OneStream::take().unwrap());
    }
}

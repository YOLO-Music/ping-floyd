//! ASIO through our own bindings (`ffi`, #933): no SDK, no build step.
//!
//! ASIO runs one driver stream per process here, so a stream holds the slot and drivers can't be
//! listed meanwhile.

mod ffi;
#[cfg(test)]
mod tests;
mod trampoline;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::{AcqRel, Release};

use pf_audio::{AudioCallback, SampleRate, StreamConfig};

use self::ffi::{BufferInfo, Driver, FLOAT32_LSB, INT16_LSB, INT24_LSB, INT32_LSB};
use self::trampoline::{CALLBACKS, Halves, Period, Work};
use super::block::{Block, Counters};
use super::format::{SampleFormat, asio_sizes};
use super::thread::com_on_caller;
use crate::{Backend, DeviceId, DeviceInfo, Error, Stream, StreamStats};

/// Rates offered when the driver takes them, the engine's first (ADR-013).
const RATES: [u32; 4] = [48_000, 44_100, 96_000, 88_200];

/// Set while a driver is loaded by us: a second instance of a streaming driver may disturb it.
static OPEN: AtomicBool = AtomicBool::new(false);

/// The process's one ASIO slot; dropping it frees the slot.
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
        // shortcut: busy while a stream runs, as listing loads every driver; list before opening,
        // or keep a stream's own DeviceInfo if the picker needs it while streaming.
        let _slot = OneStream::take()?;
        com_on_caller();
        // A driver that fails to load or start up (broken, or its device unplugged) is left out.
        Ok(ffi::installed()
            .into_iter()
            .filter_map(|(name, clsid)| {
                let driver = Driver::load(&clsid).ok()?;
                driver.init().ok()?;
                describe(&driver, name).ok()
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
        start(load(&device.0)?, &device.0, config, callback, slot)
    }
}

/// Loads and starts up the driver called `name`; the caller holds the slot.
fn load(name: &str) -> Result<Driver, Error> {
    com_on_caller();
    let (_, clsid) = ffi::installed()
        .into_iter()
        .find(|(n, _)| n == name)
        .ok_or(Error::DeviceGone)?;
    let driver = Driver::load(&clsid)?;
    driver.init()?;
    Ok(driver)
}

/// One driver as [`Asio::devices`] lists it, and the rate it runs at now, loading no other.
#[cfg(test)]
pub(super) fn listed(name: &str) -> Result<(DeviceInfo, f64), Error> {
    let _slot = OneStream::take()?;
    let driver = load(name)?;
    Ok((describe(&driver, name.into())?, driver.sample_rate()?))
}

/// Makes an initialized driver's buffers for `config` and starts it calling `callback`.
fn start(
    driver: Driver,
    name: &str,
    config: StreamConfig,
    callback: Box<dyn AudioCallback>,
    slot: OneStream,
) -> Result<Box<dyn Stream>, Error> {
    let info = describe(&driver, name.into())?;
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
    let now = driver.sample_rate()?;
    if (now - rate).abs() >= 1.0 {
        // a clock locked elsewhere (S/PDIF, another app) refuses: the user sets it in the driver's panel
        driver
            .set_sample_rate(rate)
            .map_err(|_| Error::Rate(Some(now.round() as u32)))?;
    }
    let (ins, outs) = (i32::from(config.inputs), i32::from(config.outputs));
    // a direction with no channels never converts, so any format does
    let in_format = if ins > 0 {
        format(driver.sample_type(true, 0)?)?
    } else {
        SampleFormat::F32
    };
    let out_format = if outs > 0 {
        format(driver.sample_type(false, 0)?)?
    } else {
        SampleFormat::F32
    };
    let mut infos: Vec<BufferInfo> = (0..ins)
        .map(|c| (1, c))
        .chain((0..outs).map(|c| (0, c)))
        .map(|(is_input, channel)| BufferInfo {
            is_input,
            channel,
            buffers: [std::ptr::null_mut(); 2],
        })
        .collect();
    let frames = config.buffer.frames();
    driver.create_buffers(&mut infos, frames, &CALLBACKS)?;
    let counters = Arc::new(Counters::default());
    // From here its drop stops the driver and disposes the buffers, on every return.
    let latencies = driver.latencies().ok().map(|(i, o)| (i.max(0), o.max(0)));
    let stream = AsioStream {
        latency: latencies.map(|(i, o)| (i + o).cast_unsigned()),
        output_latency: latencies.map(|(_, o)| o.cast_unsigned()),
        driver,
        counters: counters.clone(),
        _slot: slot,
    };
    let (inputs, outputs): (Halves, Halves) = (
        infos[..ins as usize].iter().map(|b| b.buffers).collect(),
        infos[ins as usize..].iter().map(|b| b.buffers).collect(),
    );
    let block = Block::new(
        callback,
        frames,
        Some(config.sample_rate.0),
        (inputs.len(), outputs.len()),
        counters.clone(),
    );
    // No MMCSS here: the driver owns its callback thread and sets its priority (ADR-032).
    let output_ready = stream.driver.output_ready().then(|| stream.driver.raw());
    trampoline::install(Box::new(Period::new(
        counters,
        Work {
            block,
            inputs,
            outputs,
            formats: (in_format, out_format),
            output_ready,
        },
    )));
    stream.driver.start()?;
    Ok(Box::new(stream))
}

/// A running ASIO stream; dropping it stops the driver, disposes its buffers and releases it.
struct AsioStream {
    driver: Driver,
    counters: Arc<Counters>,
    latency: Option<u32>,
    output_latency: Option<u32>,
    /// Last: the slot frees only after the driver is released.
    _slot: OneStream,
}

impl Stream for AsioStream {
    fn stats(&self) -> StreamStats {
        self.counters.stats()
    }

    fn reported_latency_frames(&self) -> Option<u32> {
        self.latency
    }

    fn reported_output_latency_frames(&self) -> Option<u32> {
        self.output_latency
    }

    fn ended(&self) -> Option<Error> {
        self.counters.ended()
    }
}

impl Drop for AsioStream {
    fn drop(&mut self) {
        // Returns once the driver stops calling back; then nothing reaches the period.
        let _ = self.driver.stop();
        drop(trampoline::uninstall());
        let _ = self.driver.dispose_buffers();
    }
}

fn describe(driver: &Driver, name: String) -> Result<DeviceInfo, Error> {
    let (inputs, outputs) = driver.channels()?;
    let [min, max, preferred, granularity] = driver.buffer_size()?;
    let rates = RATES.into_iter().filter(|&r| driver.can_sample_rate(f64::from(r)));
    Ok(DeviceInfo {
        id: DeviceId(name.clone()),
        name,
        inputs: u16::try_from(inputs.max(0)).unwrap_or(u16::MAX),
        outputs: u16::try_from(outputs.max(0)).unwrap_or(u16::MAX),
        sample_rates: rates.map(SampleRate).collect(),
        buffer_sizes: asio_sizes(min, max, preferred, granularity),
        // a driver that names no input gives an empty name: the list stays one per input
        input_names: (0..inputs.max(0))
            .map(|c| driver.channel(true, c).map_or_else(|_| String::new(), |(_, n)| n))
            .collect(),
    })
}

/// The little-endian formats we convert; big-endian, 64-bit and DSD ones are refused.
fn format(sample_type: i32) -> Result<SampleFormat, Error> {
    match sample_type {
        INT16_LSB => Ok(SampleFormat::I16),
        INT24_LSB => Ok(SampleFormat::I24),
        INT32_LSB => Ok(SampleFormat::I32),
        FLOAT32_LSB => Ok(SampleFormat::F32),
        other => Err(Error::Unsupported(format!("the driver's sample type {other}"))),
    }
}

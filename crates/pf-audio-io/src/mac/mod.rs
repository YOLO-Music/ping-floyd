//! The Mac backend: Core Audio's AUHAL on a device chosen by id (ADR-013).
//!
//! It never changes a system default or a device's nominal rate; its only write to the device is
//! the IO buffer size, which lasts while this process runs.

mod default_output;
mod stream;
mod workgroup;

use std::ffi::c_void;
use std::ptr::{NonNull, null};

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress,
    kAudioDevicePermissionsError, kAudioDevicePropertyBufferFrameSizeRange,
    kAudioDevicePropertyDeviceIsRunningSomewhere, kAudioDevicePropertyDeviceUID, kAudioDevicePropertyNominalSampleRate,
    kAudioDevicePropertyStreamConfiguration, kAudioHardwareBadDeviceError, kAudioHardwareBadObjectError,
    kAudioHardwarePropertyDevices, kAudioObjectPropertyElementMain, kAudioObjectPropertyElementName,
    kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
    kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
};
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioValueRange};
use objc2_core_foundation::{CFRetained, CFString};
use pf_audio::{AudioCallback, BufferSize, SampleRate, StreamConfig};

pub use default_output::{DefaultOutputWatch, default_input, default_output, watch_default_output};
pub use workgroup::Workgroup;

use crate::{Backend, DeviceId, DeviceInfo, Error, Stream};

/// Core Audio through the AUHAL output unit.
#[derive(Clone, Copy, Debug, Default)]
pub struct CoreAudio;

impl Backend for CoreAudio {
    fn name(&self) -> &'static str {
        "Core Audio"
    }

    fn devices(&self) -> Result<Vec<DeviceInfo>, Error> {
        // A device unplugged while we list it just drops out of the list.
        Ok(device_ids()?.into_iter().filter_map(|id| info(id).ok()).collect())
    }

    fn open(
        &self,
        device: &DeviceId,
        config: StreamConfig,
        callback: Box<dyn AudioCallback>,
    ) -> Result<Box<dyn Stream>, Error> {
        let id = find(device)?;
        let info = info(id)?;
        if config.inputs > info.inputs || config.outputs > info.outputs || config.inputs + config.outputs == 0 {
            return Err(Error::Unsupported(format!(
                "{} in / {} out on a device with {} / {}",
                config.inputs, config.outputs, info.inputs, info.outputs
            )));
        }
        // Ping Floyd never changes a device's rate: the user does, in Audio MIDI Setup.
        if !info.sample_rates.contains(&config.sample_rate) {
            return Err(Error::Rate(info.sample_rates.first().map(|r| r.0)));
        }
        if !info.buffer_sizes.contains(&config.buffer) {
            return Err(Error::Unsupported(format!("{} frames", config.buffer.frames())));
        }
        Ok(Box::new(stream::MacStream::open(id, config, callback)?))
    }
}

/// Whether any process (this one included) is running `device`'s IO now: another app on it shifts a loop's timing,
/// and tests stay off a device someone is using.
pub fn running_somewhere(device: &DeviceId) -> Result<bool, Error> {
    let running = get(
        find(device)?,
        kAudioDevicePropertyDeviceIsRunningSomewhere,
        kAudioObjectPropertyScopeGlobal,
        0_u32,
    )?;
    Ok(running != 0)
}

/// Finds the device whose UID is `device`.
fn find(device: &DeviceId) -> Result<AudioObjectID, Error> {
    device_ids()?
        .into_iter()
        .find(|&id| string(id, kAudioDevicePropertyDeviceUID).is_ok_and(|uid| uid == device.0))
        .ok_or(Error::DeviceGone)
}

fn info(id: AudioObjectID) -> Result<DeviceInfo, Error> {
    let rate = get(
        id,
        kAudioDevicePropertyNominalSampleRate,
        kAudioObjectPropertyScopeGlobal,
        0.0_f64,
    )?;
    let range = get(
        id,
        kAudioDevicePropertyBufferFrameSizeRange,
        kAudioObjectPropertyScopeGlobal,
        AudioValueRange {
            mMinimum: 0.0,
            mMaximum: 0.0,
        },
    )?;
    let inputs = channels(id, kAudioObjectPropertyScopeInput)?;
    Ok(DeviceInfo {
        // The UID, unlike the object id, survives restarts and replugging.
        id: DeviceId(string(id, kAudioDevicePropertyDeviceUID)?),
        name: string(id, kAudioObjectPropertyName)?,
        inputs,
        outputs: channels(id, kAudioObjectPropertyScopeOutput)?,
        // Only the current rate: setting another is system-wide, so other rates go through the resampler.
        sample_rates: vec![SampleRate(rate.round() as u32)],
        buffer_sizes: [BufferSize::F64, BufferSize::F128, BufferSize::F256]
            .into_iter()
            .filter(|b| (range.mMinimum..=range.mMaximum).contains(&(b.frames() as f64)))
            .collect(),
        input_names: (1..=u32::from(inputs)).map(|c| input_name(id, c)).collect(),
    })
}

fn device_ids() -> Result<Vec<AudioObjectID>, Error> {
    get_vec(
        kAudioObjectSystemObject as AudioObjectID,
        kAudioHardwarePropertyDevices,
        kAudioObjectPropertyScopeGlobal,
    )
}

/// Channels across all of a device's streams in `scope`.
fn channels(id: AudioObjectID, scope: u32) -> Result<u16, Error> {
    // An AudioBufferList of variable length; u64s keep it aligned.
    let raw: Vec<u64> = get_vec(id, kAudioDevicePropertyStreamConfiguration, scope)?;
    if raw.is_empty() {
        return Ok(0);
    }
    let list = raw.as_ptr().cast::<AudioBufferList>();
    // SAFETY: the HAL filled `raw` with an AudioBufferList whose mNumberBuffers buffers fit in it.
    let buffers = unsafe {
        let count = (*list).mNumberBuffers as usize;
        let first = (&raw const (*list).mBuffers).cast::<AudioBuffer>();
        if size_of::<u64>() + count * size_of::<AudioBuffer>() > raw.len() * size_of::<u64>() {
            return Err(Error::Driver("malformed stream configuration".into()));
        }
        std::slice::from_raw_parts(first, count)
    };
    Ok(buffers
        .iter()
        .map(|b| b.mNumberChannels)
        .sum::<u32>()
        .try_into()
        .unwrap_or(u16::MAX))
}

fn address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// Input channel `channel`'s name (from 1), as the driver names it ("Loopback 1"), else `In N`.
fn input_name(id: AudioObjectID, channel: u32) -> String {
    let named = get_at(
        id,
        kAudioObjectPropertyElementName,
        kAudioObjectPropertyScopeInput,
        channel,
        null(),
    )
    .ok()
    .and_then(|raw: *const CFString| NonNull::new(raw.cast_mut()))
    // SAFETY: the HAL returns the name at +1, so we own one reference.
    .map(|raw| unsafe { CFRetained::from_raw(raw) }.to_string());
    named
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| format!("In {channel}"))
}

/// Reads a fixed-size property.
fn get<T: Copy>(id: AudioObjectID, selector: u32, scope: u32, value: T) -> Result<T, Error> {
    get_at(id, selector, scope, kAudioObjectPropertyElementMain, value)
}

/// Reads a fixed-size property of one element (a channel, from 1).
fn get_at<T: Copy>(id: AudioObjectID, selector: u32, scope: u32, element: u32, mut value: T) -> Result<T, Error> {
    let address = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: element,
    };
    let mut size = size_of::<T>() as u32;
    // SAFETY: `value` is a T and `size` says so; the HAL writes at most `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            id,
            NonNull::from(&address),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    check(status, "reading a device property")?;
    Ok(value)
}

/// Reads an array property.
fn get_vec<T: Copy + Default>(id: AudioObjectID, selector: u32, scope: u32) -> Result<Vec<T>, Error> {
    let address = address(selector, scope);
    let mut size = 0_u32;
    // SAFETY: `address` and `size` are valid for the call.
    let status =
        unsafe { AudioObjectGetPropertyDataSize(id, NonNull::from(&address), 0, null(), NonNull::from(&mut size)) };
    check(status, "sizing a device property")?;
    let mut values = vec![T::default(); (size as usize).div_ceil(size_of::<T>())];
    if values.is_empty() {
        return Ok(values);
    }
    // SAFETY: `values` holds at least `size` bytes, and the HAL writes at most that.
    let status = unsafe {
        AudioObjectGetPropertyData(
            id,
            NonNull::from(&address),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new_unchecked(values.as_mut_ptr().cast::<c_void>()),
        )
    };
    check(status, "reading a device property")?;
    values.truncate((size as usize).div_ceil(size_of::<T>()));
    Ok(values)
}

/// Reads a `CFString` property the HAL hands over retained.
fn string(id: AudioObjectID, selector: u32) -> Result<String, Error> {
    let raw = get::<*const CFString>(id, selector, kAudioObjectPropertyScopeGlobal, null())?;
    let raw = NonNull::new(raw.cast_mut()).ok_or_else(|| Error::Driver("empty string property".into()))?;
    // SAFETY: the HAL returns these strings at +1, so we own one reference.
    Ok(unsafe { CFRetained::from_raw(raw) }.to_string())
}

/// Turns an `OSStatus` into our error, naming what failed.
#[allow(non_upper_case_globals)] // Apple's constant names
fn check(status: i32, what: &str) -> Result<(), Error> {
    match status {
        0 => Ok(()),
        kAudioHardwareBadObjectError | kAudioHardwareBadDeviceError => Err(Error::DeviceGone),
        kAudioDevicePermissionsError => Err(Error::DeviceBusy),
        _ => Err(Error::Driver(format!("{what}: OSStatus {status}"))),
    }
}

#[cfg(test)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

#[cfg(test)]
mod tests;

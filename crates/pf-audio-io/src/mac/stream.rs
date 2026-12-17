//! One AUHAL running a device, and the callback the HAL's IO thread calls.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{NonNull, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use objc2_audio_toolbox::{
    AURenderCallbackStruct, AudioComponentDescription, AudioComponentFindNext, AudioComponentInstanceDispose,
    AudioComponentInstanceNew, AudioOutputUnitStart, AudioOutputUnitStop, AudioUnit, AudioUnitGetProperty,
    AudioUnitInitialize, AudioUnitRender, AudioUnitRenderActionFlags, AudioUnitSetProperty, AudioUnitUninitialize,
    kAudioOutputUnitProperty_CurrentDevice, kAudioOutputUnitProperty_EnableIO, kAudioOutputUnitProperty_IsRunning,
    kAudioOutputUnitProperty_SetInputCallback, kAudioUnitManufacturer_Apple, kAudioUnitProperty_SetRenderCallback,
    kAudioUnitProperty_StreamFormat, kAudioUnitScope_Global, kAudioUnitScope_Input, kAudioUnitScope_Output,
    kAudioUnitSubType_HALOutput, kAudioUnitType_Output,
};
use objc2_core_audio::{
    AudioObjectAddPropertyListener, AudioObjectID, AudioObjectPropertyAddress, AudioObjectRemovePropertyListener,
    kAudioDeviceProcessorOverload, kAudioDevicePropertyBufferFrameSize, kAudioDevicePropertyDeviceIsAlive,
    kAudioDevicePropertyLatency, kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertySafetyOffset,
    kAudioDevicePropertyStreams, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
    kAudioObjectPropertyScopeOutput, kAudioStreamPropertyLatency,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, kAudioFormatFlagIsFloat,
    kAudioFormatFlagIsPacked, kAudioFormatLinearPCM,
};
use pf_audio::{AudioCallback, Planar, StreamConfig};

use super::{address, check, get, get_vec};
use crate::{Error, Stream, StreamStats};

/// The most frames one callback can carry; the HAL asks for one device buffer (at most 256 here).
const MAX_FRAMES: usize = 4096;

/// What the stream counts, shared with the IO thread and the property listener.
#[derive(Debug, Default)]
pub(super) struct Counters {
    dropouts: AtomicU64,
    faults: AtomicU64,
    rate_changes: AtomicU64,
}

/// The device properties the stream listens to: overloads count as dropouts, rate changes as such.
const LISTENED: [u32; 2] = [kAudioDeviceProcessorOverload, kAudioDevicePropertyNominalSampleRate];

impl Counters {
    pub(super) fn stats(&self) -> StreamStats {
        StreamStats {
            dropouts: self.dropouts.load(Relaxed),
            faults: self.faults.load(Relaxed),
            rate_changes: self.rate_changes.load(Relaxed),
        }
    }
}

/// Everything the IO thread touches, allocated before the unit starts.
pub(super) struct Rt {
    unit: AudioUnit,
    callback: Box<dyn AudioCallback>,
    inputs: usize,
    outputs: usize,
    /// What AUHAL renders the input into, interleaved.
    pub(super) interleaved: Vec<f32>,
    input: Vec<f32>,
    output: Vec<f32>,
    /// The callback panicked; it isn't called again (ADR-024: the supervisor restarts the engine).
    faulted: bool,
    counters: Arc<Counters>,
}

impl Rt {
    pub(super) fn new(
        unit: AudioUnit,
        callback: Box<dyn AudioCallback>,
        inputs: usize,
        outputs: usize,
        counters: Arc<Counters>,
    ) -> Self {
        Self {
            unit,
            callback,
            inputs,
            outputs,
            interleaved: vec![0.0; MAX_FRAMES * inputs],
            input: vec![0.0; MAX_FRAMES * inputs],
            output: vec![0.0; MAX_FRAMES * outputs],
            faulted: false,
            counters,
        }
    }

    /// One IO cycle after the input is in `interleaved`: deinterleave, call back, interleave into `out`.
    pub(super) fn run(&mut self, frames: usize, out: &mut [f32]) {
        if frames == 0 || frames > MAX_FRAMES {
            out.fill(0.0);
            self.counters.dropouts.fetch_add(1, Relaxed);
            return;
        }
        let input = &mut self.input[..frames * self.inputs];
        for (c, plane) in input.chunks_exact_mut(frames).enumerate() {
            for (s, frame) in plane.iter_mut().zip(self.interleaved.chunks_exact(self.inputs)) {
                *s = frame[c];
            }
        }
        let output = &mut self.output[..frames * self.outputs];
        if !self.faulted
            && let (Some(input), Some(mut output)) = (Planar::try_new(input, frames), Planar::try_new(output, frames))
        {
            let callback = &mut self.callback;
            if let Err(payload) =
                crate::denormals::flushed(|| catch_unwind(AssertUnwindSafe(|| callback.process(&input, &mut output))))
            {
                std::mem::forget(payload); // freeing on the audio thread is forbidden; one fault leaks one box
                self.faulted = true;
                self.counters.faults.fetch_add(1, Relaxed);
            }
        }
        let output = &mut self.output[..frames * self.outputs];
        if self.faulted {
            output.fill(0.0);
        }
        for (c, plane) in output.chunks_exact(frames).enumerate() {
            for (frame, s) in out.chunks_exact_mut(self.outputs).zip(plane) {
                frame[c] = *s;
            }
        }
    }
}

/// The HAL's IO thread calls this once per device buffer: as the render callback when the stream
/// has outputs, or as the input callback (with no `io`) when it only records.
unsafe extern "C-unwind" fn io_proc(
    refcon: NonNull<c_void>,
    flags: NonNull<AudioUnitRenderActionFlags>,
    timestamp: NonNull<AudioTimeStamp>,
    _bus: u32,
    frames: u32,
    io: *mut AudioBufferList,
) -> i32 {
    // SAFETY: refcon is the Rt the stream leaked for this unit; only this thread touches it until
    // the stream's Drop has stopped the unit.
    let rt = unsafe { refcon.cast::<Rt>().as_mut() };
    // SAFETY: when not null, `io` is the HAL's list, valid for this call.
    let buffer = unsafe { io.as_ref() }.map(|list| list.mBuffers[0]);
    let out: &mut [f32] = match buffer {
        Some(b) if !b.mData.is_null() => {
            // SAFETY: our client format makes it one interleaved f32 buffer of mDataByteSize bytes.
            unsafe { std::slice::from_raw_parts_mut(b.mData.cast(), b.mDataByteSize as usize / size_of::<f32>()) }
        }
        _ => &mut [],
    };
    let n = frames as usize;
    if rt.inputs > 0 && n <= MAX_FRAMES {
        let mut list = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: rt.inputs as u32,
                mDataByteSize: (n * rt.inputs * size_of::<f32>()) as u32,
                mData: rt.interleaved.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: the unit is ours and running; `list` points into `interleaved`, which holds n frames.
        let status =
            unsafe { AudioUnitRender(rt.unit, flags.as_ptr(), timestamp, 1, frames, NonNull::from(&mut list)) };
        if status != 0 {
            rt.interleaved.fill(0.0);
            rt.counters.dropouts.fetch_add(1, Relaxed);
        }
    }
    #[cfg(test)]
    assert_no_alloc::assert_no_alloc(|| rt.run(n, out));
    #[cfg(not(test))]
    rt.run(n, out);
    0
}

/// The HAL calls this on its notification thread when an IO cycle overran or another app changed
/// the device's rate. Atomics only, so it never blocks the HAL.
#[allow(non_upper_case_globals)] // Apple's constant names
pub(super) unsafe extern "C-unwind" fn on_property(
    _device: AudioObjectID,
    count: u32,
    addresses: NonNull<AudioObjectPropertyAddress>,
    refcon: *mut c_void,
) -> i32 {
    // SAFETY: refcon is the stream's Counters, which the listener's leaked reference keeps alive,
    // and the HAL passes `count` addresses.
    let (counters, addresses) = unsafe {
        (
            refcon.cast::<Counters>().as_ref(),
            std::slice::from_raw_parts(addresses.as_ptr(), count as usize),
        )
    };
    let Some(counters) = counters else { return 0 };
    for changed in addresses {
        match changed.mSelector {
            kAudioDeviceProcessorOverload => counters.dropouts.fetch_add(1, Relaxed),
            kAudioDevicePropertyNominalSampleRate => counters.rate_changes.fetch_add(1, Relaxed),
            _ => 0,
        };
    }
    0
}

/// Latency the device reports on one side in frames: device + safety offset + first stream +
/// buffer, as pf-host's `pfMacLatency` reads it. `None` if the HAL won't say.
fn reported_latency(device: AudioObjectID, scope: u32, frames: u32) -> Option<u32> {
    let global = kAudioObjectPropertyScopeGlobal;
    let stream = match get_vec::<AudioObjectID>(device, kAudioDevicePropertyStreams, scope)
        .ok()?
        .first()
    {
        Some(&stream) => get(stream, kAudioStreamPropertyLatency, global, 0_u32).ok()?,
        None => 0,
    };
    let device_terms = [kAudioDevicePropertyLatency, kAudioDevicePropertySafetyOffset]
        .map(|selector| get(device, selector, scope, 0_u32).ok());
    // Some drivers report u32::MAX for "unknown"; an overflow means no usable hint.
    device_terms
        .into_iter()
        .try_fold(stream.checked_add(frames)?, |sum, term| sum.checked_add(term?))
}

/// A running AUHAL. Dropping it stops the unit before freeing what the IO thread uses.
pub(super) struct MacStream {
    unit: AudioUnit,
    device: AudioObjectID,
    rt: NonNull<Rt>,
    counters: Arc<Counters>,
    listening: bool,
    latency: Option<u32>,
    output_latency: Option<u32>,
}

// SAFETY: the unit's API may be called from any thread but the IO thread, and `rt` is only touched
// by the IO thread until Drop has stopped the unit.
unsafe impl Send for MacStream {}

impl MacStream {
    pub(super) fn open(
        device: AudioObjectID,
        config: StreamConfig,
        callback: Box<dyn AudioCallback>,
    ) -> Result<Self, Error> {
        let description = AudioComponentDescription {
            componentType: kAudioUnitType_Output,
            componentSubType: kAudioUnitSubType_HALOutput,
            componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0,
            componentFlagsMask: 0,
        };
        // SAFETY: a valid description; null searches from the first component.
        let component = unsafe { AudioComponentFindNext(null_mut(), NonNull::from(&description)) };
        if component.is_null() {
            return Err(Error::Driver("no AUHAL component".into()));
        }
        let mut unit: AudioUnit = null_mut();
        // SAFETY: `component` is the AUHAL; `unit` receives the new instance.
        let status = unsafe { AudioComponentInstanceNew(component, NonNull::from(&mut unit)) };
        check(status, "creating the AUHAL")?;
        let counters = Arc::new(Counters::default());
        let (inputs, outputs) = (usize::from(config.inputs), usize::from(config.outputs));
        let rt = Box::new(Rt::new(unit, callback, inputs, outputs, Arc::clone(&counters)));
        // From here an early return drops `stream`, which undoes whatever was set up.
        let mut stream = Self {
            unit,
            device,
            rt: NonNull::from(Box::leak(rt)),
            counters,
            listening: false,
            latency: None,
            output_latency: None,
        };
        stream.start(config)?;
        Ok(stream)
    }

    fn start(&mut self, config: StreamConfig) -> Result<(), Error> {
        self.configure(config)?;
        // Re-read what AUHAL really bound before any sound can flow.
        let (mut bound, mut size) = (0_u32, size_of::<u32>() as u32);
        // SAFETY: `bound` is a u32 and `size` says so.
        let status = unsafe {
            AudioUnitGetProperty(
                self.unit,
                kAudioOutputUnitProperty_CurrentDevice,
                kAudioUnitScope_Global,
                0,
                NonNull::from(&mut bound).cast(),
                NonNull::from(&mut size),
            )
        };
        check(status, "reading the AUHAL's device")?;
        if bound != self.device {
            return Err(Error::Driver(format!(
                "AUHAL bound device {bound}, not {}",
                self.device
            )));
        }
        let frames = config.buffer.frames() as u32;
        let got = get(
            self.device,
            kAudioDevicePropertyBufferFrameSize,
            kAudioObjectPropertyScopeGlobal,
            0_u32,
        )?;
        if got != frames {
            return Err(Error::Unsupported(format!("{frames} frames; the device runs {got}")));
        }

        let one_way = |on: bool, scope| {
            if on {
                reported_latency(self.device, scope, frames)
            } else {
                Some(0)
            }
        };
        self.output_latency = one_way(config.outputs > 0, kAudioObjectPropertyScopeOutput);
        self.latency = one_way(config.inputs > 0, kAudioObjectPropertyScopeInput)
            .zip(self.output_latency)
            .and_then(|(i, o)| i.checked_add(o));

        // shortcut: removing a listener doesn't wait for a call already running, so the listener's
        // reference is leaked (32 bytes per opened stream); upgrade if streams ever open per second.
        std::mem::forget(Arc::clone(&self.counters));
        self.listening = true;
        for selector in LISTENED {
            let property = address(selector, kAudioObjectPropertyScopeGlobal);
            // SAFETY: the leaked reference keeps `counters` alive for any listener call, even after Drop.
            let status = unsafe {
                AudioObjectAddPropertyListener(
                    self.device,
                    NonNull::from(&property),
                    Some(on_property),
                    Arc::as_ptr(&self.counters).cast_mut().cast(),
                )
            };
            check(status, "listening to the device")?;
        }
        // SAFETY: the unit is initialised and its callback's Rt is allocated.
        check(unsafe { AudioOutputUnitStart(self.unit) }, "starting the device")
    }

    /// Points the AUHAL at the device, in our format, with our callback.
    fn configure(&self, config: StreamConfig) -> Result<(), Error> {
        let (inputs, outputs) = (u32::from(config.inputs), u32::from(config.outputs));
        let frames = config.buffer.frames() as u32;
        let format = |channels: u32| AudioStreamBasicDescription {
            mSampleRate: f64::from(config.sample_rate.0),
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 4 * channels,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4 * channels,
            mChannelsPerFrame: channels,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let callback = AURenderCallbackStruct {
            inputProc: Some(io_proc),
            inputProcRefCon: self.rt.as_ptr().cast(),
        };
        // EnableIO must come before the device is set.
        self.set(
            kAudioOutputUnitProperty_EnableIO,
            kAudioUnitScope_Input,
            1,
            &u32::from(inputs > 0),
        )?;
        self.set(
            kAudioOutputUnitProperty_EnableIO,
            kAudioUnitScope_Output,
            0,
            &u32::from(outputs > 0),
        )?;
        self.set(
            kAudioOutputUnitProperty_CurrentDevice,
            kAudioUnitScope_Global,
            0,
            &self.device,
        )?;
        self.set(kAudioDevicePropertyBufferFrameSize, kAudioUnitScope_Global, 0, &frames)?;
        if inputs > 0 {
            self.set(
                kAudioUnitProperty_StreamFormat,
                kAudioUnitScope_Output,
                1,
                &format(inputs),
            )?;
        }
        if outputs > 0 {
            self.set(
                kAudioUnitProperty_StreamFormat,
                kAudioUnitScope_Input,
                0,
                &format(outputs),
            )?;
            self.set(
                kAudioUnitProperty_SetRenderCallback,
                kAudioUnitScope_Input,
                0,
                &callback,
            )?;
        } else {
            self.set(
                kAudioOutputUnitProperty_SetInputCallback,
                kAudioUnitScope_Global,
                0,
                &callback,
            )?;
        }
        // SAFETY: the unit is configured and ours.
        check(unsafe { AudioUnitInitialize(self.unit) }, "initialising the AUHAL")
    }

    /// Sets an AUHAL property.
    fn set<T>(&self, property: u32, scope: u32, element: u32, value: &T) -> Result<(), Error> {
        // SAFETY: `value` is a T of the size passed, which is the type `property` takes.
        let status = unsafe {
            AudioUnitSetProperty(
                self.unit,
                property,
                scope,
                element,
                (&raw const *value).cast(),
                size_of::<T>() as u32,
            )
        };
        check(status, "configuring the AUHAL")
    }

    #[cfg(test)]
    pub(super) fn unit(&self) -> AudioUnit {
        self.unit
    }
}

impl Stream for MacStream {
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
        ended(self.device, self.unit)
    }
}

/// [`Stream::ended`], read from the HAL when asked: the device unplugged or dead is `DeviceGone`, the AUHAL
/// stopped without our asking (the HAL stops IO when the device goes away or its driver fails) is `Driver`.
/// Polled rather than listened to: the supervisor asks beside `stats`, and two property reads are cheap.
pub(super) fn ended(device: AudioObjectID, unit: AudioUnit) -> Option<Error> {
    match get(
        device,
        kAudioDevicePropertyDeviceIsAlive,
        kAudioObjectPropertyScopeGlobal,
        0_u32,
    ) {
        Ok(0) => return Some(Error::DeviceGone),
        Ok(_) => {}
        Err(e) => return Some(e),
    }
    let (mut running, mut size) = (0_u32, size_of::<u32>() as u32);
    // SAFETY: `running` is a u32 and `size` says so; the unit lives as long as the stream asking.
    let status = unsafe {
        AudioUnitGetProperty(
            unit,
            kAudioOutputUnitProperty_IsRunning,
            kAudioUnitScope_Global,
            0,
            NonNull::from(&mut running).cast(),
            NonNull::from(&mut size),
        )
    };
    match check(status, "reading whether the AUHAL runs") {
        Ok(()) if running == 0 => Some(Error::Driver("the device stopped".into())),
        Ok(()) => None,
        Err(e) => Some(e),
    }
}

impl Drop for MacStream {
    fn drop(&mut self) {
        // SAFETY: called off the IO thread, AudioOutputUnitStop returns once the IO proc can't run
        // again, so after it `rt` is ours alone. Each call is valid on a unit in any state.
        unsafe {
            AudioOutputUnitStop(self.unit);
            // Removing a listener that was never added just returns an error.
            if self.listening {
                for selector in LISTENED {
                    AudioObjectRemovePropertyListener(
                        self.device,
                        NonNull::from(&address(selector, kAudioObjectPropertyScopeGlobal)),
                        Some(on_property),
                        Arc::as_ptr(&self.counters).cast_mut().cast(),
                    );
                }
            }
            AudioUnitUninitialize(self.unit);
            AudioComponentInstanceDispose(self.unit);
            drop(Box::from_raw(self.rt.as_ptr()));
        }
    }
}

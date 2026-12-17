//! Finding Audio Units and one instance of one: made, set up and restored on the UI thread (ADR-030).

use std::ffi::c_void;
use std::fmt;
use std::path::PathBuf;
use std::ptr::{self, NonNull};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering, fence};

use objc2::rc::autoreleasepool;
use objc2_audio_toolbox::{
    AUParameterListenerNotify, AUParameterSet, AURenderCallbackStruct, AudioComponent, AudioComponentCopyName,
    AudioComponentDescription, AudioComponentFindNext, AudioComponentFlags, AudioComponentGetDescription,
    AudioComponentInstanceDispose, AudioComponentInstanceNew, AudioUnit, AudioUnitAddPropertyListener,
    AudioUnitGetParameter, AudioUnitInitialize, AudioUnitParameter, AudioUnitParameterInfo, AudioUnitParameterOptions,
    AudioUnitParameterUnit, AudioUnitUninitialize, kAUParameterListener_AnyParameter, kAudioUnitProperty_ClassInfo,
    kAudioUnitProperty_Latency, kAudioUnitProperty_MaximumFramesPerSlice, kAudioUnitProperty_ParameterInfo,
    kAudioUnitProperty_SetRenderCallback, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Global,
    kAudioUnitScope_Input, kAudioUnitScope_Output, kAudioUnitType_Effect, kAudioUnitType_MusicEffect,
};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatFlagIsNonInterleaved, kAudioFormatFlagsNativeFloatPacked,
    kAudioFormatLinearPCM,
};
use objc2_core_foundation::{
    CFData, CFPropertyList, CFPropertyListCreateData, CFPropertyListCreateWithData, CFPropertyListFormat, CFRetained,
    CFString,
};

use super::editor::Editor;
use super::processor::{AuProcessor, Input, feed};
use super::{property, set_property};
use crate::error::Error;
use crate::error::check;
use crate::plugin::{ParamId, PluginState, Restart};
use vst3::Steinberg::Vst::RestartFlags_;

/// An Audio Unit's identity: its type, subtype and maker codes, as `auval` shows them (`aumf T3K0 TFTF`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AuId {
    /// Its type (`aufx`: effect, `aumf`: music effect).
    pub kind: u32,
    /// Its subtype, the maker's code for the plug-in.
    pub sub: u32,
    /// Its maker's code.
    pub maker: u32,
}

impl fmt::Display for AuId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = |c: u32| c.to_be_bytes().map(char::from).iter().collect::<String>();
        write!(f, "{} {} {}", code(self.kind), code(self.sub), code(self.maker))
    }
}

impl AuId {
    fn description(self) -> AudioComponentDescription {
        AudioComponentDescription {
            componentType: self.kind,
            componentSubType: self.sub,
            componentManufacturer: self.maker,
            componentFlags: 0,
            componentFlagsMask: 0,
        }
    }
}

/// One installed effect: what the scan reports and the picker lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuInfo {
    /// What to load it by.
    pub id: AuId,
    /// Its name, as the plug-in gives it.
    pub name: String,
    /// Its maker, or empty.
    pub vendor: String,
    /// Built on the `AUv3` API (it runs out of process).
    pub v3: bool,
}

/// Every installed effect and music effect. The system's component registry answers this without loading any
/// plug-in's code (7.7 ms for 76 AUs in spike M0f), so unlike the VST3 scan it runs in process.
pub fn scan() -> Vec<AuInfo> {
    let mut found = Vec::new();
    for kind in [kAudioUnitType_Effect, kAudioUnitType_MusicEffect] {
        // Zero subtype and maker match any.
        let mut want = AuId { kind, sub: 0, maker: 0 }.description();
        let mut c: AudioComponent = ptr::null_mut();
        loop {
            // SAFETY: `c` is null or the last component found; `want` outlives the call.
            c = unsafe { AudioComponentFindNext(c, NonNull::from(&mut want)) };
            if c.is_null() {
                break;
            }
            let mut d = want;
            // SAFETY: a component the registry just returned; `d` is a local it fills in.
            if unsafe { AudioComponentGetDescription(c, NonNull::from(&mut d)) } != 0 {
                continue;
            }
            let full = name(c);
            let (vendor, name) = full.split_once(": ").unwrap_or(("", &full));
            found.push(AuInfo {
                id: AuId {
                    kind: d.componentType,
                    sub: d.componentSubType,
                    maker: d.componentManufacturer,
                },
                name: name.to_owned(),
                vendor: vendor.to_owned(),
                v3: AudioComponentFlags(d.componentFlags).contains(AudioComponentFlags::IsV3AudioUnit),
            });
        }
    }
    found
}

/// A component's "Maker: Name", or empty.
fn name(c: AudioComponent) -> String {
    let mut s: *const CFString = ptr::null();
    // SAFETY: a live component; `s` is a local it fills in.
    if unsafe { AudioComponentCopyName(c, NonNull::from(&mut s)) } != 0 {
        return String::new();
    }
    // SAFETY: a "Copy" call: the name comes back +1 retained, so adopting it releases it.
    NonNull::new(s.cast_mut()).map_or_else(String::new, |s| unsafe { CFRetained::from_raw(s) }.to_string())
}

/// The block size an instance is set up for until `activate` names the engine's.
const DEFAULT_FRAMES: usize = 1024;

/// One Audio Unit instance. Lives on the UI thread; its `AuProcessor` (from `activate`) goes to the audio thread.
pub struct AuPlugin {
    editor: Option<Editor>,
    au: AudioUnit,
    sample_rate_hz: f64,
    /// Cloned into each `AuProcessor`: more than one count means one is still out.
    out: Arc<()>,
    /// What the property listeners saw change since the engine last asked: VST3's `RestartFlags` bits.
    restart: Arc<AtomicI32>,
}

/// The properties whose change needs the engine to set the plug-in up again, and the VST3 restart flag each
/// raises.
const RESTART_ON: [(u32, i32); 2] = [
    (kAudioUnitProperty_Latency, RestartFlags_::kLatencyChanged as i32),
    (kAudioUnitProperty_StreamFormat, RestartFlags_::kIoChanged as i32),
];

/// The property listener: may run on any thread, the audio one included, so it only sets a bit.
pub(super) unsafe extern "C-unwind" fn changed(refcon: NonNull<c_void>, _: AudioUnit, id: u32, _: u32, _: u32) {
    // SAFETY: the refcon is the plug-in's `restart`, kept alive while the listener is registered (or leaked).
    let restart = unsafe { refcon.cast::<AtomicI32>().as_ref() };
    for (prop, flag) in RESTART_ON {
        if id == prop {
            restart.fetch_or(flag, Ordering::Relaxed);
        }
    }
}

impl AuPlugin {
    /// Creates and initialises an instance of `id` (48 kHz stereo until `activate`). An `AUv3` is created out of
    /// process by the system's bridge.
    pub fn new(id: AuId) -> Result<Self, Error> {
        let mut want = id.description();
        // SAFETY: `want` outlives the call.
        let c = unsafe { AudioComponentFindNext(ptr::null_mut(), NonNull::from(&mut want)) };
        if c.is_null() {
            return Err(Error::LoadFailed {
                path: PathBuf::from(id.to_string()),
                reason: "it isn't installed".into(),
            });
        }
        let mut au: AudioUnit = ptr::null_mut();
        // shortcut: synchronous, as AUv2 hosts do; an AUv3 may block the UI thread while it starts. Switch to
        // AudioComponentInstantiate if one is slow.
        check(
            // SAFETY: a component from the registry; `au` is a local it fills in.
            unsafe { AudioComponentInstanceNew(c, NonNull::from(&mut au)) },
            "AudioComponentInstanceNew",
        )?;
        let mut p = Self {
            editor: None,
            au,
            sample_rate_hz: 48_000.0,
            out: Arc::new(()),
            restart: Arc::new(AtomicI32::new(0)),
        };
        for (prop, _) in RESTART_ON {
            // SAFETY: a live instance; the refcon is `restart`, alive until after the instance is disposed.
            let r = unsafe {
                AudioUnitAddPropertyListener(au, prop, Some(changed), Arc::as_ptr(&p.restart).cast_mut().cast())
            };
            check(r, "AudioUnitAddPropertyListener")?;
        }
        p.configure(48_000.0, DEFAULT_FRAMES, None)?;
        Ok(p)
    }

    /// Sets the formats (stereo float, or mono where it refuses stereo), the block size and the input callback,
    /// then initialises. Returns the channels on its input (0: none) and output.
    fn configure(
        &mut self,
        sample_rate_hz: f64,
        max_frames: usize,
        input: Option<NonNull<Input>>,
    ) -> Result<(usize, usize), Error> {
        // SAFETY: a live instance on the UI thread with no processor out (checked by the callers), so nothing
        // renders while it's reset; uninitialising one that isn't initialised is harmless.
        unsafe { AudioUnitUninitialize(self.au) };
        // SAFETY: a live instance; the property's C type is a u32 frame count.
        let r = unsafe {
            set_property(
                self.au,
                kAudioUnitProperty_MaximumFramesPerSlice,
                kAudioUnitScope_Global,
                &(max_frames as u32),
            )
        };
        check(r, "MaximumFramesPerSlice")?;
        // Plug-ins on Apple's SDK take any channel count when it's set and refuse it only in Initialize (a 1-in,
        // 2-out amp), so on a refusal try mono in, then mono both ways.
        let mut result = Err(Error::Missing("float audio output"));
        for (try_ins, try_outs) in [(&[2, 1][..], &[2, 1][..]), (&[1], &[2]), (&[1], &[1])] {
            let ins = self.format(kAudioUnitScope_Input, sample_rate_hz, try_ins);
            let outs = self.format(kAudioUnitScope_Output, sample_rate_hz, try_outs);
            if outs == 0 {
                continue;
            }
            if let Some(input) = input {
                // With no input, clear the callback: an earlier one may point at a dropped processor's buffers.
                let cb = AURenderCallbackStruct {
                    inputProc: (ins > 0).then_some(feed as _),
                    inputProcRefCon: input.as_ptr().cast(),
                };
                // SAFETY: a live instance; `input` is the processor's, alive while it renders (the only time the
                // AU calls back).
                let r = unsafe {
                    set_property(
                        self.au,
                        kAudioUnitProperty_SetRenderCallback,
                        kAudioUnitScope_Input,
                        &cb,
                    )
                };
                if ins > 0 {
                    check(r, "SetRenderCallback")?;
                }
            }
            // SAFETY: a live, configured instance.
            result = check(unsafe { AudioUnitInitialize(self.au) }, "AudioUnitInitialize").map(|()| (ins, outs));
            if result.is_ok() {
                self.sample_rate_hz = sample_rate_hz;
                break;
            }
            // SAFETY: as above; Initialize refused, so it isn't initialised.
            unsafe { AudioUnitUninitialize(self.au) };
        }
        result
    }

    /// Sets `scope`'s element 0 to non-interleaved float at this rate, with the first of `channels` it takes;
    /// that count, or 0.
    fn format(&self, scope: u32, sample_rate_hz: f64, channels: &[u32]) -> usize {
        channels
            .iter()
            .copied()
            .find(|&channels| {
                let f = AudioStreamBasicDescription {
                    mSampleRate: sample_rate_hz,
                    mFormatID: kAudioFormatLinearPCM,
                    mFormatFlags: kAudioFormatFlagsNativeFloatPacked | kAudioFormatFlagIsNonInterleaved,
                    mBytesPerPacket: 4,
                    mFramesPerPacket: 1,
                    mBytesPerFrame: 4,
                    mChannelsPerFrame: channels,
                    mBitsPerChannel: 32,
                    mReserved: 0,
                };
                // SAFETY: a live, uninitialised instance; the property's C type is an AudioStreamBasicDescription.
                unsafe { set_property(self.au, kAudioUnitProperty_StreamFormat, scope, &f) == 0 }
            })
            .unwrap_or(0) as usize
    }

    /// Saves the plug-in's state: its `ClassInfo` as a binary plist, in `component` (`controller` stays empty).
    pub fn state(&self) -> Result<PluginState, Error> {
        // SAFETY: a live instance; the property's C type is a CFPropertyListRef.
        let list: *const CFPropertyList = unsafe {
            property(self.au, kAudioUnitProperty_ClassInfo, kAudioUnitScope_Global, 0)
        }
        .map_err(|code| Error::PluginRefused {
            call: "get ClassInfo",
            code,
        })?;
        let list = NonNull::new(list.cast_mut()).ok_or(Error::Missing("saved state"))?;
        // SAFETY: the AU hands the property list over +1 retained; adopting it releases it.
        let list = unsafe { CFRetained::from_raw(list) };
        // SAFETY: a live property list; no error out-parameter.
        let data = unsafe {
            CFPropertyListCreateData(
                None,
                Some(&list),
                CFPropertyListFormat::BinaryFormat_v1_0,
                0,
                ptr::null_mut(),
            )
        }
        .ok_or(Error::Missing("saved state it can write"))?;
        Ok(PluginState {
            component: data.to_vec(),
            controller: Vec::new(),
        })
    }

    /// Restores a saved state, and tells the editor every parameter may have changed.
    pub fn set_state(&mut self, state: &PluginState) -> Result<(), Error> {
        let data = CFData::from_bytes(&state.component);
        // SAFETY: CoreFoundation parses the (untrusted) bytes itself; no format or error out-parameters.
        let list = unsafe { CFPropertyListCreateWithData(None, Some(&data), 0, ptr::null_mut(), ptr::null_mut()) }
            .ok_or(Error::Missing("saved state it can read"))?;
        // A ClassInfo is a dictionary; an AU may cast whatever it gets to one, so a string or array never reaches it.
        if list.downcast_ref::<objc2_core_foundation::CFDictionary>().is_none() {
            return Err(Error::Missing("saved state as a dictionary"));
        }
        let raw: *const CFPropertyList = &raw const *list;
        check(
            // SAFETY: a live instance; the property's C type is a CFPropertyListRef, alive through the call.
            unsafe { set_property(self.au, kAudioUnitProperty_ClassInfo, kAudioUnitScope_Global, &raw) },
            "set ClassInfo",
        )?;
        let any = self.parameter(ParamId(kAUParameterListener_AnyParameter));
        // SAFETY: a parameter of a live instance; no listener or sender.
        unsafe { AUParameterListenerNotify(ptr::null_mut(), ptr::null_mut(), NonNull::from(&any)) };
        Ok(())
    }

    fn parameter(&self, id: ParamId) -> AudioUnitParameter {
        AudioUnitParameter {
            mAudioUnit: self.au,
            mParameterID: id.0,
            mScope: kAudioUnitScope_Global,
            mElement: 0,
        }
    }

    /// Every parameter's id.
    #[cfg(test)]
    pub(super) fn params(&self) -> Vec<ParamId> {
        use objc2_audio_toolbox::{AudioUnitGetProperty, AudioUnitGetPropertyInfo, kAudioUnitProperty_ParameterList};
        let mut size = 0u32;
        // SAFETY: a live instance; `size` is a local it fills in.
        unsafe {
            AudioUnitGetPropertyInfo(
                self.au,
                kAudioUnitProperty_ParameterList,
                kAudioUnitScope_Global,
                0,
                &raw mut size,
                ptr::null_mut(),
            )
        };
        let mut ids = vec![0u32; size as usize / 4];
        if ids.is_empty() {
            return Vec::new();
        }
        // SAFETY: a live instance; `ids` holds `size` bytes.
        unsafe {
            AudioUnitGetProperty(
                self.au,
                kAudioUnitProperty_ParameterList,
                kAudioUnitScope_Global,
                0,
                NonNull::new_unchecked(ids.as_mut_ptr().cast()),
                NonNull::from(&mut size),
            )
        };
        ids.into_iter().map(ParamId).collect()
    }

    /// A parameter's range, if it has one; whether it's writable.
    pub(super) fn range(&self, id: ParamId) -> Option<(f32, f32, bool)> {
        // SAFETY: a live instance; the property's C type is an AudioUnitParameterInfo, element = the parameter.
        let i: AudioUnitParameterInfo =
            unsafe { property(self.au, kAudioUnitProperty_ParameterInfo, kAudioUnitScope_Global, id.0) }.ok()?;
        if i.flags.contains(AudioUnitParameterOptions::Flag_CFNameRelease) {
            // Each name is valid only with its own marker (AudioUnitProperties.h); Apple's CAAUParameter does this.
            let name = i.flags.contains(AudioUnitParameterOptions::Flag_HasCFNameString);
            let unit = i.unit == AudioUnitParameterUnit::CustomUnit;
            for s in [name.then_some(i.cfNameString), unit.then_some(i.unitName)]
                .into_iter()
                .flatten()
            {
                if let Some(s) = NonNull::new(s.cast_mut()) {
                    // SAFETY: with CFNameRelease set, a valid name is handed over +1 retained: ours to release.
                    drop(unsafe { CFRetained::from_raw(s) });
                }
            }
        }
        let writable = i.flags.contains(AudioUnitParameterOptions::Flag_IsWritable);
        (i.maxValue > i.minValue).then_some((i.minValue, i.maxValue, writable))
    }

    /// Sets a parameter (normalised 0–1 over its range), telling its editor too.
    pub fn set_param(&mut self, id: ParamId, value: f64) {
        let n = value.clamp(0.0, 1.0) as f32;
        let v = self.range(id).map_or(n, |(lo, hi, _)| lo + n * (hi - lo));
        // SAFETY: a parameter of a live instance; no listener or sender. Any thread may set one.
        unsafe {
            AUParameterSet(
                ptr::null_mut(),
                ptr::null_mut(),
                NonNull::from(&self.parameter(id)),
                v,
                0,
            )
        };
    }

    /// A parameter's value (normalised 0–1 over its range).
    pub fn param(&self, id: ParamId) -> f64 {
        let mut v = 0.0f32;
        // SAFETY: a live instance; `v` is a local it fills in.
        unsafe { AudioUnitGetParameter(self.au, id.0, kAudioUnitScope_Global, 0, NonNull::from(&mut v)) };
        let n = self.range(id).map_or(v, |(lo, hi, _)| (v - lo) / (hi - lo));
        f64::from(n).clamp(0.0, 1.0)
    }

    /// The plug-in's processing delay, at the rate it was last set up for.
    pub fn latency_frames(&self) -> u32 {
        // SAFETY: a live instance; the property's C type is an f64 in seconds.
        let s: f64 = unsafe { property(self.au, kAudioUnitProperty_Latency, kAudioUnitScope_Global, 0) }.unwrap_or(0.0);
        (s * self.sample_rate_hz).round() as u32
    }

    /// Sets it up at this rate and block size (stereo, or what it keeps) and hands out the processor for the
    /// audio thread. Again later (a new rate) once the last one is dropped.
    pub fn activate(&mut self, sample_rate_hz: f64, max_frames: usize) -> Result<AuProcessor, Error> {
        if Arc::strong_count(&self.out) > 1 {
            return Err(Error::ProcessorInUse);
        }
        // Pairs with the Release in the last AuProcessor's Arc drop: its renders happen before what follows.
        fence(Ordering::Acquire);
        let mut p = AuProcessor::new(self.au, max_frames, self.out.clone());
        let (ins, outs) = self.configure(sample_rate_hz, max_frames, Some(p.input()))?;
        p.set_channels(ins, outs);
        // The engine sets everything up from here, including what `configure` itself changed.
        self.restart.store(0, Ordering::Relaxed);
        Ok(p)
    }

    /// What changed since the last call (or `activate`), as VST3's `RestartFlags` bits: `kLatencyChanged`
    /// (re-read `latency_frames`), `kIoChanged` (its channels changed: `activate` again). 0 when nothing did.
    pub fn take_restart_flags(&mut self) -> Restart {
        Restart(self.restart.swap(0, Ordering::Relaxed))
    }

    /// Opens the plug-in's editor in its own window, or brings it to the front. Its × hides it. Main thread only.
    pub fn open_editor(&mut self, title: &str) -> Result<(), Error> {
        match &self.editor {
            Some(e) => e.show(),
            None => self.editor = Some(Editor::open(self.au, title)?),
        }
        Ok(())
    }

    /// Closes the editor's window, if open.
    pub fn close_editor(&mut self) {
        // Drain what AppKit autoreleased, so the view is gone before the AU it points at (spike M0f).
        autoreleasepool(|_| self.editor = None);
    }
}

impl Drop for AuPlugin {
    fn drop(&mut self) {
        self.close_editor();
        if Arc::strong_count(&self.out) > 1 {
            // A processor is still out (the engine must drop it first): leak the instance rather than dispose of
            // it under the audio thread, and the flag its listeners write.
            std::mem::forget(self.restart.clone());
            return;
        }
        // As in `activate`.
        fence(Ordering::Acquire);
        // SAFETY: a live instance on the UI thread; no processor is out and the editor is gone.
        unsafe {
            AudioUnitUninitialize(self.au);
            AudioComponentInstanceDispose(self.au);
        }
    }
}

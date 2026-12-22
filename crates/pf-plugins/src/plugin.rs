//! A plug-in instance: its component and controller, made, initialised and restored on the UI thread
//! (ADR-030, the VST3 SDK's threading rules). Its `Processor` is what the audio thread drives.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{Ordering, fence};

use vst3::Steinberg::Vst::{
    BusDirections_, IAudioProcessor, IAudioProcessorTrait, IComponent, IComponentTrait, IConnectionPoint,
    IConnectionPointTrait, IEditController, IEditControllerTrait, IHostApplication, MediaTypes_, ProcessModes_,
    ProcessSetup, RestartFlags_, SpeakerArr, SpeakerArrangement, SymbolicSampleSizes_,
};
use vst3::Steinberg::{FUnknown, IBStream, IPluginBaseTrait, TUID, kNotImplemented, kResultOk, tresult};
use vst3::{ComPtr, ComWrapper};

use crate::editor::Editor;
use crate::error::{Error, check};
use crate::host::{Edit, Handler, HostApp, MemStream, raw};
use crate::module::{ClassId, Module};
use crate::processor::Processor;

/// A plug-in parameter's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParamId(pub u32);

/// A plug-in's saved state: its component's and its controller's bytes, restored together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginState {
    /// The component's (processing) state.
    pub component: Vec<u8>,
    /// The controller's own state (UI-only settings); often empty.
    pub controller: Vec<u8>,
}

/// What a plug-in asked its host to redo since the last look (VST3 `restartComponent` flags).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Restart(pub i32);

impl Restart {
    /// Nothing asked.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
    /// Its latency changed: read `latency_frames` again (ADR-030's compensation).
    pub fn latency_changed(self) -> bool {
        self.0 & RestartFlags_::kLatencyChanged as i32 != 0
    }
    /// Its buses or whole setup changed: drop its processor and `activate` again.
    pub fn needs_reactivation(self) -> bool {
        self.0 & (RestartFlags_::kIoChanged | RestartFlags_::kReloadComponent | RestartFlags_::kLatencyChanged) as i32
            != 0
    }
}

/// Edits queued between two blocks before the newest are dropped.
const EDITS: usize = 1024;

/// One plug-in instance. Lives on the UI thread; its `Processor` (from `activate`) goes to the audio thread.
///
/// Fields drop in this order after `Drop::drop`: the editor, then the extra interface references, the component
/// last (spike M0f: DPF warns when a component goes while its processor or connection point is still referenced),
/// then the host objects and the module.
pub struct Plugin {
    editor: Option<Editor>,
    points: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    processor: ComPtr<IAudioProcessor>,
    controller: ComPtr<IEditController>,
    component: ComPtr<IComponent>,
    handler: ComWrapper<Handler>,
    host: ComWrapper<HostApp>,
    module: Rc<Module>,
    separate: bool,
    active: bool,
    /// Realtime or offline (`ProcessModes_`).
    mode: i32,
    /// An instrument: its next processors get notes.
    notes: bool,
    /// Cloned into each `Processor`: more than one count means one is still out.
    out: Arc<()>,
}

/// `kNotImplemented` counts as success where plug-ins answer it for "nothing to do" (spike M0f: `BYOD`,
/// `CHOWTapeModel` and Surge answer it from `setComponentState`; they keep the two halves in step themselves).
pub(crate) fn ok_or_not_implemented(code: i32, call: &'static str) -> Result<(), Error> {
    if code == kNotImplemented {
        Ok(())
    } else {
        check(code, call)
    }
}

/// Runs a `getState`-style call into a fresh stream. `kNotImplemented`, the SDK's default for a plug-in without
/// state, saves no bytes.
fn save(call: &'static str, get: impl FnOnce(*mut IBStream) -> tresult) -> Result<Vec<u8>, Error> {
    let s = ComWrapper::new(MemStream::default());
    ok_or_not_implemented(get(raw::<IBStream, _>(&s)), call)?;
    Ok(s.bytes())
}

/// Runs a `setState`-style call on a stream of `bytes`; `kNotImplemented` (nothing to restore) is fine.
fn restore(call: &'static str, bytes: &[u8], set: impl FnOnce(*mut IBStream) -> tresult) -> Result<(), Error> {
    let s = ComWrapper::new(MemStream::from_bytes(bytes));
    ok_or_not_implemented(set(raw::<IBStream, _>(&s)), call)
}

impl Plugin {
    /// Creates and initialises an instance of `class` from `module`, with its controller connected and in step.
    pub fn new(module: Rc<Module>, class: ClassId) -> Result<Self, Error> {
        let host = ComWrapper::new(HostApp);
        let ctx = raw::<IHostApplication, _>(&host).cast::<FUnknown>();
        let component: ComPtr<IComponent> = module.create(class)?;
        // SAFETY: a live component on the thread that made it, with a host context that outlives it (held below).
        check(unsafe { component.initialize(ctx) }, "component.initialize")?;
        let (processor, controller, separate) = match Self::controller(&module, &component, ctx) {
            Ok(parts) => parts,
            Err(e) => {
                // SAFETY: initialised above; nothing else holds it.
                unsafe { component.terminate() };
                return Err(e);
            }
        };
        let points = match (
            component.cast::<IConnectionPoint>(),
            controller.cast::<IConnectionPoint>(),
        ) {
            (Some(a), Some(b)) if separate => {
                // SAFETY: both live; each holds the other's pointer until `disconnect` in Drop.
                unsafe {
                    a.connect(b.as_ptr());
                    b.connect(a.as_ptr());
                }
                Some((a, b))
            }
            _ => None,
        };
        let handler = ComWrapper::new(Handler::new());
        // SAFETY: the controller keeps its own reference to the handler until it's set back to null in Drop.
        unsafe { controller.setComponentHandler(raw(&handler)) };
        let p = Self {
            editor: None,
            points,
            processor,
            controller,
            component,
            handler,
            host,
            module,
            separate,
            active: false,
            mode: ProcessModes_::kRealtime as i32,
            notes: false,
            out: Arc::new(()),
        };
        let state = p.component_state()?;
        p.sync_controller(&state)?;
        Ok(p)
    }

    /// The processor and controller of an initialised component; the controller initialised too if separate.
    fn controller(
        module: &Module,
        component: &ComPtr<IComponent>,
        ctx: *mut FUnknown,
    ) -> Result<(ComPtr<IAudioProcessor>, ComPtr<IEditController>, bool), Error> {
        let processor = component
            .cast::<IAudioProcessor>()
            .ok_or(Error::Missing("audio processor"))?;
        if let Some(c) = component.cast::<IEditController>() {
            return Ok((processor, c, false));
        }
        let mut cid: TUID = [0; 16];
        // SAFETY: a live component; `cid` is a local 16-byte id it fills in.
        let r = unsafe { component.getControllerClassId(&raw mut cid) };
        check(r, "getControllerClassId")?;
        let c: ComPtr<IEditController> = module.create(ClassId(cid.map(|b| b as u8)))?;
        // SAFETY: a live controller on the UI thread; the context outlives it.
        check(unsafe { c.initialize(ctx) }, "controller.initialize")?;
        Ok((processor, c, true))
    }

    fn component_state(&self) -> Result<Vec<u8>, Error> {
        // SAFETY: a live component and a stream that outlives the call.
        save("component.getState", |s| unsafe { self.component.getState(s) })
    }

    /// Tells a separate controller the component's state, so the editor shows what the processor runs.
    fn sync_controller(&self, component_state: &[u8]) -> Result<(), Error> {
        if !self.separate {
            return Ok(());
        }
        // SAFETY: a live controller and a stream that outlives the call.
        restore("setComponentState", component_state, |s| unsafe {
            self.controller.setComponentState(s)
        })
    }

    /// Saves the plug-in's state.
    pub fn state(&self) -> Result<PluginState, Error> {
        Ok(PluginState {
            component: self.component_state()?,
            // SAFETY: a live controller and a stream that outlives the call.
            controller: save("controller.getState", |s| unsafe { self.controller.getState(s) })?,
        })
    }

    /// Restores a saved state: the component, then the controller from the component's state and its own.
    pub fn set_state(&mut self, state: &PluginState) -> Result<(), Error> {
        // SAFETY: a live component and a stream that outlives the call.
        restore("component.setState", &state.component, |s| unsafe {
            self.component.setState(s)
        })?;
        self.sync_controller(&state.component)?;
        if state.controller.is_empty() {
            return Ok(());
        }
        // SAFETY: as above.
        restore("controller.setState", &state.controller, |s| unsafe {
            self.controller.setState(s)
        })
    }

    /// Sets a parameter (normalised 0–1) on the controller and, at its next block, the processor.
    pub fn set_param(&mut self, id: ParamId, value: f64) {
        let value = value.clamp(0.0, 1.0);
        // SAFETY: a live controller on the UI thread.
        unsafe { self.controller.setParamNormalized(id.0, value) };
        self.handler.push(Edit { id: id.0, value });
    }

    /// A parameter's value (normalised 0–1). Show this, not what was set: a stepped one snaps once the processor
    /// has it (spike M0f: `BYOD`'s Oversampling 0.83 became 0.75).
    pub fn param(&self, id: ParamId) -> f64 {
        // SAFETY: a live controller on the UI thread.
        unsafe { self.controller.getParamNormalized(id.0) }
    }

    /// What the plug-in asked to redo since the last call (from `restartComponent`); the app acts on it.
    pub fn take_restart_flags(&mut self) -> Restart {
        Restart(self.handler.take_restart())
    }

    /// From the next [`Self::activate`] it renders offline: a plug-in may take its time (loading what it needs before
    /// it answers a block, a higher quality).
    pub fn offline(&mut self) {
        self.mode = ProcessModes_::kOffline as i32;
    }

    /// From the next [`Self::activate`] it's an instrument: its processor gets notes. An error if it takes none.
    pub fn play_notes(&mut self) -> Result<(), Error> {
        // SAFETY: a live component on the UI thread.
        let inputs = unsafe {
            self.component
                .getBusCount(MediaTypes_::kEvent as i32, BusDirections_::kInput as i32)
        };
        if inputs < 1 {
            return Err(Error::Missing("note input"));
        }
        self.notes = true;
        Ok(())
    }

    /// The plug-in's processing delay.
    pub fn latency_frames(&self) -> u32 {
        // SAFETY: a live processor.
        unsafe { self.processor.getLatencySamples() }
    }

    /// Prepares main stereo buses (or what the plug-in keeps) at this rate and block size, starts processing and
    /// hands out the processor for the audio thread. Again later (a new rate) once the last one is dropped.
    pub fn activate(&mut self, sample_rate_hz: f64, max_frames: usize) -> Result<Processor, Error> {
        if Arc::strong_count(&self.out) > 1 {
            return Err(Error::ProcessorInUse);
        }
        // Pairs with the Release in the last Processor's Arc drop: its process() calls happen before what follows.
        fence(Ordering::Acquire);
        self.stop();
        let (ins, outs) = self.buses()?;
        let mut setup = ProcessSetup {
            processMode: self.mode,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            maxSamplesPerBlock: i32::try_from(max_frames).unwrap_or(i32::MAX),
            sampleRate: sample_rate_hz,
        };
        // SAFETY: live pointers, a local that outlives the call; before any process() call, as the SDK orders it.
        unsafe {
            check(
                self.processor
                    .canProcessSampleSize(SymbolicSampleSizes_::kSample32 as i32),
                "canProcessSampleSize",
            )?;
            check(self.processor.setupProcessing(&raw mut setup), "setupProcessing")?;
            check(self.component.setActive(1), "setActive")?;
            // Some plug-ins answer kNotImplemented here and process anyway.
            let _ = self.processor.setProcessing(1);
        }
        self.active = true;
        let (edits, from_ui) = rtrb::RingBuffer::new(EDITS);
        // Edits made while no processor was out (a rack restore, a knob turned during a device change) go first.
        for id in self.handler.set_ring(edits) {
            let value = self.param(ParamId(id));
            self.handler.push(Edit { id, value });
        }
        let processor = Processor::new(
            self.processor.clone(),
            ins,
            outs,
            sample_rate_hz,
            max_frames,
            self.mode,
            from_ui,
            self.out.clone(),
        );
        Ok(if self.notes { processor.with_notes() } else { processor })
    }

    /// Main buses only, stereo if it takes it; returns the channels on the main input (0: none) and output.
    fn buses(&mut self) -> Result<(usize, usize), Error> {
        use BusDirections_::{kInput, kOutput};
        let audio = MediaTypes_::kAudio as i32;
        let (dir_in, dir_out) = (kInput as i32, kOutput as i32);
        // SAFETY: a live component and processor on the UI thread, locals that outlive the calls.
        unsafe {
            let n_in = self.component.getBusCount(audio, dir_in);
            let n_out = self.component.getBusCount(audio, dir_out);
            if n_out < 1 {
                return Err(Error::Missing("audio output bus"));
            }
            for (dir, n) in [(dir_in, n_in), (dir_out, n_out)] {
                for i in 0..n {
                    self.component.activateBus(audio, dir, i, u8::from(i == 0));
                }
            }
            if self.notes {
                self.component.activateBus(MediaTypes_::kEvent as i32, dir_in, 0, 1);
            }
            let (mut i_arr, mut o_arr) = ([SpeakerArr::kStereo], [SpeakerArr::kStereo]);
            // A plug-in may refuse stereo (a mono amp): then it keeps its own, read back below.
            let _ = self
                .processor
                .setBusArrangements(i_arr.as_mut_ptr(), n_in.min(1), o_arr.as_mut_ptr(), 1);
            let mut a: SpeakerArrangement = 0;
            let ins = if n_in > 0 && self.processor.getBusArrangement(dir_in, 0, &raw mut a) == kResultOk {
                a.count_ones() as usize
            } else {
                0
            };
            a = 0;
            check(
                self.processor.getBusArrangement(dir_out, 0, &raw mut a),
                "getBusArrangement",
            )?;
            Ok((ins, (a.count_ones() as usize).max(1)))
        }
    }

    /// Stops processing; the processor must be gone.
    fn stop(&mut self) {
        if self.active {
            // SAFETY: live pointers on the UI thread; no processor is out, so nothing calls process() meanwhile.
            unsafe {
                self.processor.setProcessing(0);
                self.component.setActive(0);
            }
            self.active = false;
        }
    }

    /// Opens the plug-in's editor in its own window, or brings it to the front. Its × hides it.
    pub fn open_editor(&mut self, title: &str) -> Result<(), Error> {
        match &self.editor {
            Some(e) => e.show(),
            None => self.editor = Some(Editor::open(&self.controller, title)?),
        }
        Ok(())
    }

    /// Closes the editor's window, if open.
    pub fn close_editor(&mut self) {
        self.editor = None;
    }

    /// Every parameter: (id, step count (0: continuous), flags, default).
    #[cfg(all(test, any(windows, target_os = "macos")))] // its callers: real_tests and mac::tests
    pub(crate) fn params(&self) -> Vec<(ParamId, i32, i32, f64)> {
        use vst3::Steinberg::Vst::ParameterInfo;
        // SAFETY: a live controller; ParameterInfo is plain data the call fills in.
        unsafe {
            (0..self.controller.getParameterCount())
                .filter_map(|i| {
                    let mut p: ParameterInfo = std::mem::zeroed();
                    (self.controller.getParameterInfo(i, &raw mut p) == kResultOk).then_some((
                        ParamId(p.id),
                        p.stepCount,
                        p.flags,
                        p.defaultNormalizedValue,
                    ))
                })
                .collect()
        }
    }

    #[cfg(all(test, windows))]
    pub(crate) fn editor_size(&self) -> Option<(i32, i32)> {
        self.editor.as_ref().map(Editor::client_size)
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        self.editor = None;
        if Arc::strong_count(&self.out) > 1 {
            // A processor is still out (the engine must drop it first): leak this instance, and keep its module
            // loaded, rather than terminate it under the audio thread.
            std::mem::forget((
                self.processor.clone(),
                self.controller.clone(),
                self.component.clone(),
                self.handler.clone(),
                self.host.clone(),
                Rc::clone(&self.module),
            ));
            return;
        }
        fence(Ordering::Acquire); // as in `activate`
        self.stop();
        // SAFETY: the SDK's teardown order on live pointers, on the UI thread: disconnect, terminate.
        unsafe {
            if let Some((a, b)) = &self.points {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            self.controller.setComponentHandler(std::ptr::null_mut());
            if self.separate {
                self.controller.terminate();
            }
            self.component.terminate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vst3::Steinberg::kResultFalse;

    #[test]
    fn not_implemented_counts_as_success_for_set_component_state() {
        assert!(ok_or_not_implemented(kNotImplemented, "setComponentState").is_ok());
        assert!(ok_or_not_implemented(kResultOk, "setComponentState").is_ok());
        assert!(ok_or_not_implemented(kResultFalse, "setComponentState").is_err());
    }

    #[test]
    fn a_plug_in_without_state_saves_and_restores_nothing() {
        // The SDK's own Component::getState and setState answer kNotImplemented unless a plug-in overrides them.
        assert_eq!(
            save("component.getState", |_| kNotImplemented).unwrap(),
            Vec::<u8>::new()
        );
        assert!(restore("component.setState", &[], |_| kNotImplemented).is_ok());
        assert!(save("component.getState", |_| kResultFalse).is_err());
        let saved = save("component.getState", |s| {
            let mut b = *b"abc";
            // SAFETY: our own stream, passed in by `save`, and a local buffer.
            unsafe {
                let s = vst3::ComRef::from_raw(s).unwrap();
                vst3::Steinberg::IBStreamTrait::write(&s, b.as_mut_ptr().cast(), 3, std::ptr::null_mut())
            }
        });
        assert_eq!(saved.unwrap(), b"abc");
    }
}

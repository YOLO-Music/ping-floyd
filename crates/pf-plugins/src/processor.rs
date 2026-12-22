//! A plug-in's audio side, driven from the audio thread: every buffer is made before the stream starts, so
//! `process` neither allocates nor frees (ADR-032).

use std::ptr;
use std::sync::Arc;

use vst3::ComPtr;
use vst3::ComWrapper;
use vst3::Steinberg::Vst::{
    AudioBusBuffers, AudioBusBuffers__type0, IAudioProcessor, IAudioProcessorTrait, IEventList, IParameterChanges,
    ProcessContext, ProcessData, SymbolicSampleSizes_,
};
use vst3::Steinberg::kResultOk;

use crate::alloc_check;
use crate::error::{Error, check};
use crate::events::Events;
use crate::host::{Changes, Edit, raw};

/// Parameters changed in one block, each direction.
const QUEUES: usize = 64;

/// A plug-in's processor, for the audio thread. Drop it on a normal thread (ADR-032), before its `Plugin`.
pub struct Processor {
    plugin: ComPtr<IAudioProcessor>,
    inputs: Vec<Vec<f32>>,
    outputs: Vec<Vec<f32>>,
    in_ptrs: Vec<*mut f32>,
    out_ptrs: Vec<*mut f32>,
    in_changes: ComWrapper<Changes>,
    // Never null: DPF asserts on every block without it (spike M0f).
    out_changes: ComWrapper<Changes>,
    /// An instrument's notes; an effect gets none.
    events: Option<ComWrapper<Events>>,
    edits: rtrb::Consumer<Edit>,
    context: ProcessContext,
    max_frames: usize,
    /// Realtime or offline (`ProcessModes_`), as `setupProcessing` was told.
    mode: i32,
    plugin_allocations: u64,
    silenced_blocks: u64,
    _out: Arc<()>,
}

// SAFETY: the VST3 SDK lets `process` run on a thread other than the one that made the plug-in, one thread at a
// time. The raw pointers point into this struct's own buffers, and the parameter changes and events objects are
// touched only through `&mut self` (and by the plug-in within `process`), so moving the whole to the audio thread is
// sound.
unsafe impl Send for Processor {}

impl Processor {
    #[allow(clippy::too_many_arguments, reason = "one caller: what `activate` set up")]
    pub(crate) fn new(
        processor: ComPtr<IAudioProcessor>,
        ins: usize,
        outs: usize,
        sample_rate_hz: f64,
        max_frames: usize,
        mode: i32,
        edits: rtrb::Consumer<Edit>,
        out: Arc<()>,
    ) -> Self {
        let inputs = vec![vec![0f32; max_frames]; ins];
        let outputs = vec![vec![0f32; max_frames]; outs];
        let (in_ptrs, out_ptrs) = (vec![ptr::null_mut(); ins], vec![ptr::null_mut(); outs]); // set each block
        // SAFETY: ProcessContext is plain data; all-zero is a valid "nothing valid" context.
        let mut context: ProcessContext = unsafe { std::mem::zeroed() };
        context.sampleRate = sample_rate_hz;
        Self {
            plugin: processor,
            inputs,
            outputs,
            in_ptrs,
            out_ptrs,
            in_changes: ComWrapper::new(Changes::new(QUEUES)),
            out_changes: ComWrapper::new(Changes::new(QUEUES)),
            events: None,
            edits,
            context,
            max_frames,
            mode,
            plugin_allocations: 0,
            silenced_blocks: 0,
            _out: out,
        }
    }

    /// An instrument's: it gets the notes of [`Self::note`].
    pub(crate) fn with_notes(mut self) -> Self {
        self.events = Some(ComWrapper::new(Events::new()));
        self
    }

    /// A note-on (`velocity` 1 to 127) or, at 0, a note-off, `offset` frames into the next block; in order. Too many in
    /// a block: note-ons are left out, never a note-off.
    pub fn note(&mut self, offset: usize, key: u8, velocity: u8) {
        if let Some(events) = &self.events {
            events.note(offset, key, velocity);
        }
    }

    /// Lets go of every key that's down, at the next block's start.
    pub fn all_notes_off(&mut self) {
        if let Some(events) = &self.events {
            events.all_off();
        }
    }

    /// Runs one block: `input`'s channels into the plug-in's main input (the last one repeated, or silence when
    /// none), its main output into `output`'s channels (its last channel repeated). Every channel of `output`
    /// is the block's length; `input` channels shorter than that are padded with silence.
    pub fn process(&mut self, input: &[&[f32]], output: &mut [&mut [f32]]) -> Result<(), Error> {
        let frames = output.first().map_or(0, |c| c.len());
        if frames > self.max_frames {
            for c in output.iter_mut() {
                c.fill(0.0);
            }
            return Err(Error::BlockTooLong {
                frames,
                max: self.max_frames,
            });
        }
        for (i, buf) in self.inputs.iter_mut().enumerate() {
            let src = input
                .get(i)
                .or(input.last())
                .map_or(&[][..], |c| &c[..c.len().min(frames)]);
            buf[..src.len()].copy_from_slice(src);
            buf[src.len()..frames].fill(0.0);
        }
        self.take_edits();
        // Taken again each block: our writes above made new borrows of the buffers. No allocation.
        for (p, b) in self.in_ptrs.iter_mut().zip(&mut self.inputs) {
            *p = b.as_mut_ptr();
        }
        for (p, b) in self.out_ptrs.iter_mut().zip(&mut self.outputs) {
            *p = b.as_mut_ptr();
        }
        let mut in_bus = bus(&mut self.in_ptrs);
        let mut out_bus = bus(&mut self.out_ptrs);
        let mut data = ProcessData {
            processMode: self.mode,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            numSamples: frames as i32,
            numInputs: i32::from(!self.inputs.is_empty()),
            numOutputs: 1,
            inputs: if self.inputs.is_empty() {
                ptr::null_mut()
            } else {
                &raw mut in_bus
            },
            outputs: &raw mut out_bus,
            inputParameterChanges: raw::<IParameterChanges, _>(&self.in_changes),
            outputParameterChanges: raw::<IParameterChanges, _>(&self.out_changes),
            inputEvents: self.events.as_ref().map_or(ptr::null_mut(), raw::<IEventList, _>),
            outputEvents: ptr::null_mut(),
            processContext: &raw mut self.context,
        };
        let plugin = &self.plugin;
        // SAFETY: `data` points at buffers of `max_frames` >= frames, bus structs, the context, the changes and the events,
        // all alive through the call; process() runs on one thread only, after activate().
        let (code, allocations) = alloc_check::count(|| unsafe { plugin.process(&raw mut data) });
        self.plugin_allocations += allocations;
        self.in_changes.clear();
        // shortcut: output parameter changes (meters) aren't forwarded to the controller yet.
        self.out_changes.clear();
        if let Some(events) = &self.events {
            events.clear();
        }
        self.context.projectTimeSamples += frames as i64;
        self.context.continousTimeSamples += frames as i64;
        // Silence when it failed or put out a NaN or Inf, so the next insert never gets one (it would latch).
        let good = code == kResultOk && self.outputs.iter().all(|c| c[..frames].iter().all(|s| s.is_finite()));
        if !good {
            self.silenced_blocks += 1;
        }
        for (j, out) in output.iter_mut().enumerate() {
            if !good {
                out.fill(0.0);
                continue;
            }
            let src = self
                .outputs
                .get(j)
                .or(self.outputs.last())
                .map_or(&[][..], |c| &c[..frames]);
            let n = src.len().min(out.len());
            out[..n].copy_from_slice(&src[..n]);
        }
        check(code, "process")
    }

    /// Edits from the UI (the plug-in's editor, `Plugin::set_param`) into this block's input changes. One that
    /// doesn't fit waits in the ring for the next block.
    fn take_edits(&mut self) {
        while let Ok(&edit) = self.edits.peek() {
            if !self.in_changes.add(edit) {
                break;
            }
            let _ = self.edits.pop();
        }
    }

    /// Heap allocations the plug-in made inside `process` so far (Windows debug builds; else 0). Our own code
    /// is checked by `assert_no_alloc`-style tests; this sees the plug-in's C/C++ allocations (ADR-032).
    pub fn plugin_allocations(&self) -> u64 {
        self.plugin_allocations
    }

    /// Blocks put out as silence because `process` failed or gave a non-finite sample.
    pub fn silenced_blocks(&self) -> u64 {
        self.silenced_blocks
    }
}

fn bus(ptrs: &mut [*mut f32]) -> AudioBusBuffers {
    AudioBusBuffers {
        numChannels: ptrs.len() as i32,
        silenceFlags: 0,
        __field0: AudioBusBuffers__type0 {
            channelBuffers32: ptrs.as_mut_ptr(),
        },
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::host::guard;
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    use vst3::Class;
    use vst3::Steinberg::Vst::{IParamValueQueueTrait, IParameterChangesTrait, ProcessSetup, SpeakerArrangement};
    use vst3::Steinberg::{TBool, int32, kInternalError, kResultFalse, kResultOk, tresult, uint32};

    // Counts Rust allocations on threads that asked to be watched, as assert_no_alloc would (its BSD-1-Clause
    // licence isn't on deny.toml's list, and this is ten lines).
    struct Counting;
    thread_local! {
        static WATCH: Cell<bool> = const { Cell::new(false) };
        static ALLOCS: Cell<u64> = const { Cell::new(0) };
    }
    // SAFETY: forwards to the system allocator unchanged; the thread-locals are const-initialised Cells
    // (no allocation, no destructor).
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            if WATCH.with(Cell::get) {
                ALLOCS.with(|a| a.set(a.get() + 1));
            }
            // SAFETY: the caller's layout, passed on.
            unsafe { System.alloc(l) }
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            if WATCH.with(Cell::get) {
                ALLOCS.with(|a| a.set(a.get() + 1));
            }
            // SAFETY: as above.
            unsafe { System.dealloc(p, l) }
        }
    }
    #[global_allocator]
    static COUNTING: Counting = Counting;

    /// Rust allocations and frees on this thread while `f` runs.
    pub(crate) fn rust_allocations(f: impl FnOnce()) -> u64 {
        ALLOCS.with(|a| a.set(0));
        WATCH.with(|w| w.set(true));
        f();
        WATCH.with(|w| w.set(false));
        ALLOCS.with(Cell::get)
    }

    /// A stereo gain plug-in's processor: halves its input and records what the host passed.
    #[derive(Default)]
    struct FakeProcessor {
        out_changes_null: Cell<bool>,
        changes: Cell<Option<(u32, f64)>>,
        poison: Cell<bool>,
        refuse: Cell<bool>,
    }

    impl Class for FakeProcessor {
        type Interfaces = (IAudioProcessor,);
    }

    impl IAudioProcessorTrait for FakeProcessor {
        unsafe fn setBusArrangements(
            &self,
            _: *mut SpeakerArrangement,
            _: int32,
            _: *mut SpeakerArrangement,
            _: int32,
        ) -> tresult {
            kResultOk
        }
        unsafe fn getBusArrangement(&self, _: int32, _: int32, _: *mut SpeakerArrangement) -> tresult {
            kResultOk
        }
        unsafe fn canProcessSampleSize(&self, _: int32) -> tresult {
            kResultOk
        }
        unsafe fn getLatencySamples(&self) -> uint32 {
            0
        }
        unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
            kResultOk
        }
        unsafe fn setProcessing(&self, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn process(&self, data: *mut ProcessData) -> tresult {
            guard(kInternalError, || {
                // SAFETY: the host's ProcessData, valid through the call, with buffers of numSamples frames.
                unsafe {
                    let d = &*data;
                    self.out_changes_null.set(d.outputParameterChanges.is_null());
                    if let Some(c) = vst3::ComRef::from_raw(d.inputParameterChanges)
                        && c.getParameterCount() > 0
                        && let Some(q) = vst3::ComRef::from_raw(c.getParameterData(0))
                    {
                        let (mut offset, mut value) = (0, 0.0);
                        q.getPoint(q.getPointCount() - 1, &raw mut offset, &raw mut value);
                        self.changes.set(Some((q.getParameterId(), value)));
                    }
                    let (i, o) = (&*d.inputs, &*d.outputs);
                    for ch in 0..2 {
                        let src = *i.__field0.channelBuffers32.add(ch);
                        let dst = *o.__field0.channelBuffers32.add(ch);
                        for k in 0..d.numSamples as usize {
                            *dst.add(k) = *src.add(k) * 0.5;
                        }
                    }
                    if self.poison.get() {
                        **o.__field0.channelBuffers32 = f32::NAN;
                    }
                }
                if self.refuse.get() { kResultFalse } else { kResultOk }
            })
        }
        unsafe fn getTailSamples(&self) -> uint32 {
            0
        }
    }

    #[test]
    fn process_forwards_edits_passes_output_changes_and_never_allocates() {
        let fake = ComWrapper::new(FakeProcessor::default());
        let ptr: ComPtr<IAudioProcessor> = fake.to_com_ptr().unwrap();
        let handler = ComWrapper::new(crate::host::Handler::new());
        let (to_ring, from_ring) = rtrb::RingBuffer::new(8);
        assert_eq!(handler.set_ring(to_ring), Vec::<u32>::new());
        let mut p = Processor::new(ptr, 2, 2, 48_000.0, 128, 0, from_ring, Arc::new(()));

        // An edit made in the plug-in's own editor (Surge sends 10 on open) reaches the next block.
        // SAFETY: our own handler.
        unsafe {
            use vst3::Steinberg::Vst::IComponentHandlerTrait;
            handler.performEdit(42, 0.25);
        }
        let input = [0.5f32; 128];
        let (mut l, mut r) = ([0f32; 128], [0f32; 128]);
        let allocations = rust_allocations(|| {
            p.process(&[&input], &mut [&mut l, &mut r]).unwrap();
        });
        assert_eq!(allocations, 0, "process allocated or freed");
        assert!(
            !fake.out_changes_null.get(),
            "outputParameterChanges must never be null (DPF asserts)"
        );
        assert_eq!(fake.changes.get(), Some((42, 0.25)));
        assert!(l.iter().chain(&r).all(|&s| (s - 0.25).abs() < 1e-9));

        // The next block has no edit, and a short block works.
        fake.changes.set(None);
        p.process(&[&input[..64]], &mut [&mut l[..64], &mut r[..64]]).unwrap();
        assert_eq!(fake.changes.get(), None);
        assert!(matches!(
            p.process(&[], &mut [&mut [0f32; 129][..]]),
            Err(Error::BlockTooLong { frames: 129, max: 128 })
        ));
    }

    #[test]
    fn a_failed_or_non_finite_block_goes_out_as_silence() {
        let fake = ComWrapper::new(FakeProcessor::default());
        let (_, from_ring) = rtrb::RingBuffer::new(8);
        let mut p = Processor::new(
            fake.to_com_ptr().unwrap(),
            2,
            2,
            48_000.0,
            128,
            0,
            from_ring,
            Arc::new(()),
        );
        let input = [0.5f32; 128];
        let (mut l, mut r) = ([0f32; 128], [0f32; 128]);
        p.process(&[&input], &mut [&mut l, &mut r]).unwrap();
        assert!(l.iter().all(|&s| s > 0.0));

        fake.poison.set(true); // one NaN in the block
        p.process(&[&input], &mut [&mut l, &mut r]).unwrap();
        assert!(l.iter().chain(&r).all(|&s| s == 0.0), "a NaN went out");
        fake.poison.set(false);

        fake.refuse.set(true); // an error after writing: not the plug-in's buffer, not the last block
        assert!(p.process(&[&input], &mut [&mut l, &mut r]).is_err());
        assert!(l.iter().chain(&r).all(|&s| s == 0.0), "a failed block went out");
        fake.refuse.set(false);

        assert!(p.process(&[], &mut [&mut [1f32; 129][..]]).is_err());
        p.process(&[&input], &mut [&mut l, &mut r]).unwrap();
        assert!(l.iter().all(|&s| s > 0.0), "back to normal");
        assert_eq!(p.silenced_blocks(), 2);
    }
}

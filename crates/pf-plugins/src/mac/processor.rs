//! An Audio Unit's audio side, driven from the audio thread: every buffer is made in `activate`, so `process`
//! neither allocates, frees nor locks (ADR-032).

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::Arc;

use objc2_audio_toolbox::{AudioUnit, AudioUnitRender, AudioUnitRenderActionFlags};
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioTimeStamp, AudioTimeStampFlags};

use super::OSStatus;
use crate::error::{Error, check};

/// `AudioToolbox`'s `kAudio_ParamError`.
const PARAM_ERROR: OSStatus = -50;

/// The input the AU pulls through the render callback, one buffer per channel.
pub(super) struct Input {
    channels: usize,
    bufs: [Vec<f32>; 2],
}

/// An `AudioBufferList` with room for two buffers: the C struct ends in a one-element flexible array.
#[repr(C)]
struct StereoBufferList {
    count: u32,
    buffers: [AudioBuffer; 2],
}

/// An Audio Unit's processor, for the audio thread. Drop it on a normal thread (ADR-032), before its `AuPlugin`.
pub struct AuProcessor {
    au: AudioUnit,
    /// The render callback's refcon: from `Box::into_raw`, freed in `Drop`.
    input: NonNull<Input>,
    outputs: [Vec<f32>; 2],
    out_channels: usize,
    list: StereoBufferList,
    stamp: AudioTimeStamp,
    max_frames: usize,
    silenced_blocks: u64,
    _out: Arc<()>,
}

// SAFETY: an AU renders on whichever thread calls `AudioUnitRender`, one at a time (the AUHAL renders on the device's
// thread, not the one that made the unit). `input` and the buffers are this struct's own and touched only by
// `process` and the callback it triggers on the same thread.
unsafe impl Send for AuProcessor {}

impl AuProcessor {
    pub(super) fn new(au: AudioUnit, max_frames: usize, out: Arc<()>) -> Self {
        let empty = AudioBuffer {
            mNumberChannels: 1,
            mDataByteSize: 0,
            mData: ptr::null_mut(),
        };
        // SAFETY: AudioTimeStamp is plain data; all-zero is a valid "nothing valid" stamp.
        let mut stamp: AudioTimeStamp = unsafe { std::mem::zeroed() };
        stamp.mFlags = AudioTimeStampFlags::SampleTimeValid;
        let input = Box::new(Input {
            channels: 0,
            bufs: [vec![0.0; max_frames], vec![0.0; max_frames]],
        });
        Self {
            au,
            input: NonNull::from(Box::leak(input)),
            outputs: [vec![0.0; max_frames], vec![0.0; max_frames]],
            out_channels: 0,
            list: StereoBufferList {
                count: 0,
                buffers: [empty; 2],
            },
            stamp,
            max_frames,
            silenced_blocks: 0,
            _out: out,
        }
    }

    pub(super) fn input(&self) -> NonNull<Input> {
        self.input
    }

    pub(super) fn set_channels(&mut self, ins: usize, outs: usize) {
        // SAFETY: ours, and not yet on the audio thread.
        unsafe { self.input.as_mut() }.channels = ins.min(2);
        self.out_channels = outs.min(2);
    }

    /// Runs one block: `input`'s channels into the AU's input (the last one repeated, or silence when none), its
    /// output into `output`'s channels (its last channel repeated). Every channel of `output` is the block's
    /// length; `input` channels shorter than that are padded with silence. On an error, or a sample that
    /// isn't finite, `output` is silence.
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
        // SAFETY: ours; the AU reads it only inside `AudioUnitRender` below, after this borrow ends.
        let feed = unsafe { self.input.as_mut() };
        for (i, buf) in feed.bufs[..feed.channels].iter_mut().enumerate() {
            let src = input
                .get(i)
                .or(input.last())
                .map_or(&[][..], |c| &c[..c.len().min(frames)]);
            buf[..src.len()].copy_from_slice(src);
            buf[src.len()..frames].fill(0.0);
        }
        self.list.count = self.out_channels as u32;
        for (b, out) in self.list.buffers.iter_mut().zip(&mut self.outputs) {
            *b = AudioBuffer {
                mNumberChannels: 1,
                mDataByteSize: (frames * 4) as u32,
                mData: out.as_mut_ptr().cast(),
            };
        }
        let mut flags = AudioUnitRenderActionFlags(0);
        // SAFETY: a live, initialised instance (its `AuPlugin` outlives this processor or leaks it); the list's
        // buffers hold `max_frames` >= frames; the stamp and list outlive the call.
        let status = unsafe {
            AudioUnitRender(
                self.au,
                &raw mut flags,
                NonNull::from(&mut self.stamp),
                0,
                frames as u32,
                NonNull::from(&mut self.list).cast::<AudioBufferList>(),
            )
        };
        self.stamp.mSampleTime += frames as f64;
        if status != 0 || self.out_channels == 0 {
            self.silenced_blocks += 1;
            for c in output.iter_mut() {
                c.fill(0.0);
            }
            return check(status, "AudioUnitRender");
        }
        for (j, out) in output.iter_mut().enumerate() {
            let b = &self.list.buffers[j.min(self.out_channels - 1)];
            let n = frames.min(out.len()).min(b.mDataByteSize as usize / 4);
            // SAFETY: the AU filled `mDataByteSize` bytes at `mData`: ours, or its own buffer when it renders in
            // place, valid until its next render.
            let src = unsafe { std::slice::from_raw_parts(b.mData.cast::<f32>(), n) };
            out[..n].copy_from_slice(src);
            out[n..].fill(0.0);
        }
        // Silence when it put out a NaN or Inf, so the next insert never gets one (it would latch).
        if !output.iter().all(|c| c.iter().all(|s| s.is_finite())) {
            self.silenced_blocks += 1;
            for c in output.iter_mut() {
                c.fill(0.0);
            }
        }
        Ok(())
    }

    /// Blocks put out as silence because `process` failed or gave a non-finite sample.
    pub fn silenced_blocks(&self) -> u64 {
        self.silenced_blocks
    }
}

impl Drop for AuProcessor {
    fn drop(&mut self) {
        // SAFETY: from `Box::leak` in `new`; the AU calls back only inside `process`, which can't run now.
        drop(unsafe { Box::from_raw(self.input.as_ptr()) });
    }
}

/// The render callback: hands the AU this block's input, one buffer per channel it asks for.
pub(super) unsafe extern "C-unwind" fn feed(
    refcon: NonNull<c_void>,
    _flags: NonNull<AudioUnitRenderActionFlags>,
    _stamp: NonNull<AudioTimeStamp>,
    _bus: u32,
    frames: u32,
    io: *mut AudioBufferList,
) -> OSStatus {
    // SAFETY: the refcon is the rendering processor's `Input`, alive and not borrowed during `AudioUnitRender`. Kept
    // mutable: the AU may write into a buffer we lend it.
    let input = unsafe { refcon.cast::<Input>().as_mut() };
    let frames = frames as usize;
    if io.is_null() || input.channels == 0 || frames > input.bufs[0].len() {
        return PARAM_ERROR;
    }
    // SAFETY: the AU's list of `mNumberBuffers` buffers, valid through this call.
    let bufs = unsafe { std::slice::from_raw_parts_mut((*io).mBuffers.as_mut_ptr(), (*io).mNumberBuffers as usize) };
    for (i, b) in bufs.iter_mut().enumerate() {
        let src = &mut input.bufs[i.min(input.channels - 1)][..frames];
        let n = if b.mData.is_null() {
            // The AU asked us to supply the memory: lend ours, valid until `process` writes it again.
            b.mData = src.as_mut_ptr().cast();
            frames
        } else {
            let n = frames.min(b.mDataByteSize as usize / 4);
            // SAFETY: the AU's buffer of `mDataByteSize` bytes, not overlapping ours.
            unsafe { ptr::copy_nonoverlapping(src.as_ptr(), b.mData.cast::<f32>(), n) };
            n
        };
        b.mDataByteSize = (n * 4) as u32;
    }
    0
}

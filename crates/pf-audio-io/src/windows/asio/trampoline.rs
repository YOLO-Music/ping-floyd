//! The driver's callbacks. ASIO's carry no user pointer, so they reach the one open stream through
//! a static set before `start` and cleared after `stop`: an atomic load, no lock, no allocation,
//! no syscall on the driver's thread (ADR-032).

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release, SeqCst};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize};

use super::ffi::{
    self, Callbacks, ENGINE_VERSION, OVERLOAD, RESET_REQUEST, RESYNC_REQUEST, Raw, SELECTOR_SUPPORTED,
    SUPPORTS_TIME_INFO,
};
use crate::windows::block::{Block, Counters};
use crate::windows::format::SampleFormat;

/// What the driver gets from `create_buffers`.
pub(super) static CALLBACKS: Callbacks = Callbacks {
    buffer_switch,
    sample_rate_did_change,
    message,
    buffer_switch_time_info,
};

/// The open stream's period, or null.
static CURRENT: AtomicPtr<Period> = AtomicPtr::new(std::ptr::null_mut());
/// Callbacks inside [`with`]; [`uninstall`] waits for none before freeing.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

/// Each channel's two half buffers, as `createBuffers` gave them.
pub(super) type Halves = Vec<[*mut c_void; 2]>;

/// What one period touches, all allocated before the stream starts.
pub(super) struct Work {
    pub(super) block: Block,
    pub(super) inputs: Halves,
    pub(super) outputs: Halves,
    pub(super) formats: (SampleFormat, SampleFormat),
    /// The driver, to say the outputs are filled, when it takes that hint.
    pub(super) output_ready: Option<*mut Raw>,
}

/// The stream as its callbacks see it.
pub(super) struct Period {
    /// Any callback, any thread.
    pub(super) counters: Arc<Counters>,
    /// Only `buffer_switch`, while it holds `busy`.
    work: UnsafeCell<Work>,
    busy: AtomicBool,
}

impl Period {
    pub(super) fn new(counters: Arc<Counters>, work: Work) -> Self {
        Self {
            counters,
            work: UnsafeCell::new(work),
            busy: AtomicBool::new(false),
        }
    }
}

// SAFETY: `work` is only reached by the one callback holding `busy`; the driver's buffer pointers
// live from createBuffers to disposeBuffers, past the period's life (see `AsioStream`'s drop).
unsafe impl Sync for Period {}
// SAFETY: as above.
unsafe impl Send for Period {}

/// Makes `period` the one the callbacks reach. Its owner clears it with [`uninstall`].
pub(super) fn install(period: Box<Period>) {
    let old = CURRENT.swap(Box::into_raw(period), SeqCst);
    debug_assert!(old.is_null(), "one ASIO stream at a time");
}

/// Clears the period once no callback is inside it, and hands it back to be dropped off the
/// driver's thread.
pub(super) fn uninstall() -> Option<Box<Period>> {
    let p = CURRENT.swap(std::ptr::null_mut(), SeqCst);
    while ACTIVE.load(SeqCst) != 0 {
        std::thread::yield_now();
    }
    // SAFETY: from `install`'s `Box::into_raw`, and no callback holds it any more.
    (!p.is_null()).then(|| unsafe { Box::from_raw(p) })
}

fn with<R>(f: impl FnOnce(&Period) -> R) -> Option<R> {
    ACTIVE.fetch_add(1, SeqCst);
    let p = CURRENT.load(SeqCst);
    // SAFETY: `uninstall` doesn't free it while ACTIVE counts us.
    let r = (!p.is_null()).then(|| f(unsafe { &*p }));
    ACTIVE.fetch_sub(1, SeqCst);
    r
}

fn period(index: i32) {
    with(|p| {
        if p.busy.swap(true, Acquire) {
            // a driver calling back over itself: skip, never alias the buffers
            p.counters.dropouts.fetch_add(1, Relaxed);
            return;
        }
        // SAFETY: `busy` makes this the only reference.
        let work = unsafe { &mut *p.work.get() };
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| work.run(index))) {
            std::mem::forget(payload); // freeing on the audio thread is forbidden
            p.counters.faults.fetch_add(1, Relaxed);
        }
        p.busy.store(false, Release);
    });
}

impl Work {
    fn run(&mut self, index: i32) {
        let half = (index & 1) as usize;
        let frames = self.block.frames();
        let (fin, fout) = self.formats;
        for (c, h) in self.inputs.iter().enumerate() {
            // SAFETY: the driver's half buffer for this period, `frames` samples long.
            let src = unsafe { bytes(h[half], frames * fin.bytes()) };
            fin.decode(src, 1, 0, self.block.input_mut(c));
        }
        self.block.run();
        for (c, h) in self.outputs.iter().enumerate() {
            // SAFETY: as above; only the driver reads it after we return.
            let dst = unsafe { bytes(h[half], frames * fout.bytes()) };
            fout.encode(self.block.output(c), dst, 1, 0);
        }
        if let Some(raw) = self.output_ready {
            // SAFETY: the driver outlives the installed period.
            unsafe { ffi::output_ready(raw) };
        }
    }
}

/// # Safety
/// `p` is null or `len` bytes the caller may write.
unsafe fn bytes<'a>(p: *mut c_void, len: usize) -> &'a mut [u8] {
    if p.is_null() {
        &mut []
    } else {
        // SAFETY: the caller's promise.
        unsafe { std::slice::from_raw_parts_mut(p.cast(), len) }
    }
}

extern "C" fn buffer_switch(index: i32, _direct: i32) {
    period(index);
}

extern "C" fn buffer_switch_time_info(_time: *mut c_void, index: i32, _direct: i32) -> *mut c_void {
    period(index);
    std::ptr::null_mut()
}

/// Another app or the driver's panel moved the rate: the engine reopens (ADR-013).
extern "C" fn sample_rate_did_change(_rate: f64) {
    with(|p| p.counters.rate_changes.fetch_add(1, Relaxed));
}

/// The driver asking or telling the host something; nonzero is yes or handled.
extern "C" fn message(selector: i32, value: i32, _message: *mut c_void, _opt: *mut f64) -> i32 {
    match selector {
        SELECTOR_SUPPORTED => i32::from(matches!(
            value,
            ENGINE_VERSION | RESET_REQUEST | RESYNC_REQUEST | SUPPORTS_TIME_INFO | OVERLOAD
        )),
        ENGINE_VERSION => 2,
        // An unplug, or a change in the driver's own panel: it wants its buffers made again,
        // so the stream has ended and the supervisor reopens it.
        RESET_REQUEST => {
            with(|p| p.counters.reset.store(true, Relaxed));
            1
        }
        RESYNC_REQUEST | OVERLOAD => {
            with(|p| p.counters.dropouts.fetch_add(1, Relaxed));
            1
        }
        SUPPORTS_TIME_INFO => 1,
        _ => 0,
    }
}

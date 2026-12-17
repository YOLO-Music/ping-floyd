//! Our own ASIO driver bindings (#933): the driver's COM object, its callbacks and the registry.
//!
//! Clean-room. Nothing here is copied from, or written while reading, Steinberg's ASIO SDK (its
//! licence is proprietary or GPLv3), nor any host that bundles it (JUCE, `PortAudio`, `asio-sys`,
//! pf-host). The method order and constant values are the interface's ABI, interoperability facts
//! every driver fixes, written from the author's (Claude's) general knowledge of that published
//! interface and checked against no SDK file; no public prose source lists the vtable order, so it
//! is what a real driver (#959) confirms. The behaviour comes from public descriptions:
//! - Microsoft Learn: `CoCreateInstance`, `CLSIDFromString`, COM `IUnknown` vtables and the x64
//!   calling convention (one convention, so a C++ `thiscall` method is an ordinary call there).
//! - Steinberg's public developer forum, "Help needed with my C++ ASIO output code: many drivers
//!   are crashing internally" (forums.steinberg.net/t/201680): the driver is made with its CLSID
//!   as the interface id too, the call order init, queries, createBuffers, start, and stop before
//!   disposeBuffers before Release.
//! - un4seen's BASSASIO manual and Wikipedia's ASIO article: the sample formats a driver uses.
//!
//! 64-bit Windows only: a 32-bit build would need `extern "thiscall"` for the driver's methods.

use std::ffi::c_void;
use std::ptr::NonNull;

use ::windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CLSIDFromString};
use ::windows::core::{GUID, HRESULT, HSTRING};

use crate::Error;

#[cfg(target_arch = "x86")]
compile_error!("ASIO's driver methods are thiscall on 32-bit Windows; only 64-bit is bound");

/// `ASIOError` values a driver returns.
const ASE_OK: i32 = 0;
/// What `future` returns for yes.
const ASE_SUCCESS: i32 = 0x3f48_47a0;
const ASE_NOT_PRESENT: i32 = -1000;
const ASE_HW_MALFUNCTION: i32 = -999;
const ASE_INVALID_PARAMETER: i32 = -998;
const ASE_INVALID_MODE: i32 = -997;
const ASE_NO_CLOCK: i32 = -995;

/// The little-endian sample types we convert (`ASIOSampleType`).
pub(super) const INT16_LSB: i32 = 16;
pub(super) const INT24_LSB: i32 = 17;
pub(super) const INT32_LSB: i32 = 18;
pub(super) const FLOAT32_LSB: i32 = 19;

/// `asioMessage` selectors (`kAsio…`).
pub(super) const SELECTOR_SUPPORTED: i32 = 1;
pub(super) const ENGINE_VERSION: i32 = 2;
pub(super) const RESET_REQUEST: i32 = 3;
pub(super) const RESYNC_REQUEST: i32 = 5;
pub(super) const SUPPORTS_TIME_INFO: i32 = 7;
pub(super) const OVERLOAD: i32 = 15;

/// The driver object: a pointer to its method table.
#[repr(C)]
pub(super) struct Raw {
    pub(super) vtbl: *const Vtbl,
}

type Status = unsafe extern "system" fn(*mut Raw) -> i32;
type Pair = unsafe extern "system" fn(*mut Raw, *mut i32, *mut i32) -> i32;

/// The driver's methods, in vtable order: `IUnknown`'s three, then ASIO's. Slots we never call
/// are pointer-sized placeholders.
#[repr(C)]
pub(super) struct Vtbl {
    pub(super) _query_interface: usize,
    pub(super) _add_ref: usize,
    pub(super) release: unsafe extern "system" fn(*mut Raw) -> u32,
    /// Takes the host's window handle; nonzero on success.
    pub(super) init: unsafe extern "system" fn(*mut Raw, *mut c_void) -> i32,
    pub(super) _driver_name: usize,
    pub(super) _driver_version: usize,
    /// Writes a NUL-terminated reason, at most 124 bytes.
    pub(super) error_message: unsafe extern "system" fn(*mut Raw, *mut u8),
    pub(super) start: Status,
    pub(super) stop: Status,
    /// Inputs, outputs.
    pub(super) channels: Pair,
    /// Input, output latency in frames; valid after `create_buffers`.
    pub(super) latencies: Pair,
    /// Min, max, preferred frames and granularity.
    pub(super) buffer_size: unsafe extern "system" fn(*mut Raw, *mut i32, *mut i32, *mut i32, *mut i32) -> i32,
    pub(super) can_sample_rate: unsafe extern "system" fn(*mut Raw, f64) -> i32,
    pub(super) sample_rate: unsafe extern "system" fn(*mut Raw, *mut f64) -> i32,
    pub(super) set_sample_rate: unsafe extern "system" fn(*mut Raw, f64) -> i32,
    pub(super) _clock_sources: usize,
    pub(super) _set_clock_source: usize,
    pub(super) _sample_position: usize,
    pub(super) channel_info: unsafe extern "system" fn(*mut Raw, *mut ChannelInfo) -> i32,
    pub(super) create_buffers: unsafe extern "system" fn(*mut Raw, *mut BufferInfo, i32, i32, *const Callbacks) -> i32,
    pub(super) dispose_buffers: Status,
    pub(super) _control_panel: usize,
    pub(super) _future: usize,
    /// `ASE_OK` when the driver takes the hint that the outputs are filled; else not present.
    pub(super) output_ready: Status,
}

/// One channel as the driver describes it.
#[repr(C)]
pub(super) struct ChannelInfo {
    pub(super) channel: i32,
    pub(super) is_input: i32,
    pub(super) is_active: i32,
    pub(super) group: i32,
    pub(super) sample_type: i32,
    pub(super) name: [u8; 32],
}

/// A channel to stream: the host fills the first two fields, the driver its two half buffers.
#[repr(C)]
pub(super) struct BufferInfo {
    pub(super) is_input: i32,
    pub(super) channel: i32,
    pub(super) buffers: [*mut c_void; 2],
}

/// The host's callbacks, plain C functions the driver calls on its own thread.
#[repr(C)]
pub(super) struct Callbacks {
    /// Half buffer `index` is the driver's to hand over; the second argument is "direct process".
    pub(super) buffer_switch: extern "C" fn(i32, i32),
    pub(super) sample_rate_did_change: extern "C" fn(f64),
    /// Selector, value, message, optional; what the host answers.
    pub(super) message: extern "C" fn(i32, i32, *mut c_void, *mut f64) -> i32,
    /// As `buffer_switch`, with the driver's time info first; returns it or null.
    pub(super) buffer_switch_time_info: extern "C" fn(*mut c_void, i32, i32) -> *mut c_void,
}

#[link(name = "ole32")]
unsafe extern "system" {
    // The windows crate's wrapper takes a fixed interface id; an ASIO driver's id is its CLSID.
    fn CoCreateInstance(
        clsid: *const GUID,
        outer: *mut c_void,
        context: u32,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT;
}

/// The 64-bit drivers installed, by their registry key name, with their CLSIDs.
pub(super) fn installed() -> Vec<(String, GUID)> {
    let Ok(root) = windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\ASIO") else {
        return Vec::new();
    };
    let Ok(names) = root.keys() else {
        return Vec::new();
    };
    names
        .filter_map(|name| {
            let clsid = root.open(&name).ok()?.get_string("CLSID").ok()?;
            // SAFETY: a valid wide string for the call's duration.
            let clsid = unsafe { CLSIDFromString(&HSTRING::from(clsid.trim())) }.ok()?;
            Some((name, clsid))
        })
        .collect()
}

/// A loaded driver; dropping it releases the COM object.
pub(super) struct Driver(NonNull<Raw>);

// SAFETY: ASIO drivers are called from whichever thread opened them and the driver's own; the
// host serializes its calls through `Stream`'s owner, as every ASIO host does.
unsafe impl Send for Driver {}

fn check(code: i32) -> Result<(), Error> {
    match code {
        ASE_OK | ASE_SUCCESS => Ok(()),
        ASE_NOT_PRESENT | ASE_HW_MALFUNCTION => Err(Error::DeviceGone),
        ASE_INVALID_PARAMETER | ASE_INVALID_MODE | ASE_NO_CLOCK => {
            Err(Error::Unsupported(format!("the driver refused it ({code})")))
        }
        _ => Err(Error::Driver(format!("ASIO error {code}"))),
    }
}

impl Driver {
    /// Makes the driver's COM object; COM must be on this thread.
    pub(super) fn load(clsid: &GUID) -> Result<Self, Error> {
        let mut out = std::ptr::null_mut();
        // SAFETY: valid GUIDs and out pointer; the CLSID doubles as the interface id.
        let hr = unsafe { CoCreateInstance(clsid, std::ptr::null_mut(), CLSCTX_INPROC_SERVER.0, clsid, &raw mut out) };
        hr.ok().map_err(|e| Error::Driver(e.message()))?;
        // SAFETY: COM handed us one reference to an object with the driver's vtable.
        NonNull::new(out.cast())
            .map(|p| unsafe { Self::from_raw(p) })
            .ok_or(Error::DeviceGone)
    }

    /// # Safety
    /// `raw` is an ASIO driver object we hold one reference to, released on drop.
    pub(super) unsafe fn from_raw(raw: NonNull<Raw>) -> Self {
        Self(raw)
    }

    pub(super) fn raw(&self) -> *mut Raw {
        self.0.as_ptr()
    }

    fn v(&self) -> &Vtbl {
        // SAFETY: a live driver object's vtable lives as long as the object.
        unsafe { &*(*self.0.as_ptr()).vtbl }
    }

    /// Starts the driver up with no window: it then has no parent for its own dialogs.
    pub(super) fn init(&self) -> Result<(), Error> {
        // SAFETY: the object is live; a null window handle.
        if unsafe { (self.v().init)(self.raw(), std::ptr::null_mut()) } != 0 {
            return Ok(());
        }
        let mut msg = [0u8; 128];
        // SAFETY: the driver writes at most 124 bytes, NUL-terminated.
        unsafe { (self.v().error_message)(self.raw(), msg.as_mut_ptr()) };
        let end = msg.iter().position(|&b| b == 0).unwrap_or(msg.len());
        Err(Error::Driver(String::from_utf8_lossy(&msg[..end]).into_owned()))
    }

    fn pair(&self, f: Pair) -> Result<(i32, i32), Error> {
        let (mut a, mut b) = (0, 0);
        // SAFETY: the object is live; two valid out pointers.
        check(unsafe { f(self.raw(), &raw mut a, &raw mut b) })?;
        Ok((a, b))
    }

    /// Inputs and outputs.
    pub(super) fn channels(&self) -> Result<(i32, i32), Error> {
        self.pair(self.v().channels)
    }

    /// Input and output latency in frames, once buffers exist.
    pub(super) fn latencies(&self) -> Result<(i32, i32), Error> {
        self.pair(self.v().latencies)
    }

    /// Min, max, preferred frames and granularity.
    pub(super) fn buffer_size(&self) -> Result<[i32; 4], Error> {
        let mut sizes = [0; 4];
        let [min, max, preferred, granularity] = sizes.each_mut().map(std::ptr::from_mut);
        // SAFETY: the object is live; four valid out pointers.
        check(unsafe { (self.v().buffer_size)(self.raw(), min, max, preferred, granularity) })?;
        Ok(sizes)
    }

    pub(super) fn can_sample_rate(&self, rate: f64) -> bool {
        // SAFETY: the object is live.
        check(unsafe { (self.v().can_sample_rate)(self.raw(), rate) }).is_ok()
    }

    pub(super) fn sample_rate(&self) -> Result<f64, Error> {
        let mut rate = 0.0;
        // SAFETY: the object is live; a valid out pointer.
        check(unsafe { (self.v().sample_rate)(self.raw(), &raw mut rate) })?;
        Ok(rate)
    }

    pub(super) fn set_sample_rate(&self, rate: f64) -> Result<(), Error> {
        // SAFETY: the object is live.
        check(unsafe { (self.v().set_sample_rate)(self.raw(), rate) })
    }

    /// The sample type of one input or output channel.
    pub(super) fn sample_type(&self, is_input: bool, channel: i32) -> Result<i32, Error> {
        self.channel(is_input, channel).map(|(t, _)| t)
    }

    /// One input or output channel's sample type and name (nul-terminated in 32 bytes).
    pub(super) fn channel(&self, is_input: bool, channel: i32) -> Result<(i32, String), Error> {
        let mut info = ChannelInfo {
            channel,
            is_input: i32::from(is_input),
            is_active: 0,
            group: 0,
            sample_type: 0,
            name: [0; 32],
        };
        // SAFETY: the object is live; a valid in/out struct.
        check(unsafe { (self.v().channel_info)(self.raw(), &raw mut info) })?;
        let end = info.name.iter().position(|&b| b == 0).unwrap_or(info.name.len());
        Ok((
            info.sample_type,
            String::from_utf8_lossy(&info.name[..end]).trim().to_owned(),
        ))
    }

    /// Asks for `infos`' channels at `frames` a half buffer; the driver fills in their buffers,
    /// valid until [`Driver::dispose_buffers`].
    pub(super) fn create_buffers(
        &self,
        infos: &mut [BufferInfo],
        frames: usize,
        callbacks: &'static Callbacks,
    ) -> Result<(), Error> {
        let n = i32::try_from(infos.len()).map_err(|_| Error::Unsupported("that many channels".into()))?;
        let frames = i32::try_from(frames).map_err(|_| Error::Unsupported("that many frames".into()))?;
        // SAFETY: the object is live; `infos` holds `n` entries and `callbacks` outlives it.
        check(unsafe { (self.v().create_buffers)(self.raw(), infos.as_mut_ptr(), n, frames, callbacks) })
    }

    pub(super) fn start(&self) -> Result<(), Error> {
        // SAFETY: the object is live.
        check(unsafe { (self.v().start)(self.raw()) })
    }

    /// Returns once the driver has stopped calling back.
    pub(super) fn stop(&self) -> Result<(), Error> {
        // SAFETY: the object is live.
        check(unsafe { (self.v().stop)(self.raw()) })
    }

    pub(super) fn dispose_buffers(&self) -> Result<(), Error> {
        // SAFETY: the object is live.
        check(unsafe { (self.v().dispose_buffers)(self.raw()) })
    }

    /// Tells the driver the outputs are filled; false when it doesn't take the hint.
    pub(super) fn output_ready(&self) -> bool {
        // SAFETY: the object is live.
        unsafe { output_ready(self.raw()) }
    }
}

/// [`Driver::output_ready`] on the driver's thread, which holds only the pointer.
///
/// # Safety
/// `raw` is a live driver object.
pub(super) unsafe fn output_ready(raw: *mut Raw) -> bool {
    // SAFETY: the caller's promise.
    unsafe { ((*(*raw).vtbl).output_ready)(raw) == ASE_OK }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: releases the one reference we hold.
        unsafe { (self.v().release)(self.raw()) };
    }
}

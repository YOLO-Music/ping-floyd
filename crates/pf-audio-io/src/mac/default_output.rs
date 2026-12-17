//! The system's default output device, and a listener for when the user changes it (Sound settings, a headset
//! connecting). Read-only: Ping Floyd never changes a system default.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;

use objc2_core_audio::{
    AudioObjectAddPropertyListener, AudioObjectID, AudioObjectPropertyAddress, AudioObjectRemovePropertyListener,
    kAudioDevicePropertyDeviceUID, kAudioHardwarePropertyDefaultOutputDevice, kAudioObjectPropertyScopeGlobal,
    kAudioObjectSystemObject,
};

use super::{address, check, get, string};
use crate::{DeviceId, Error};

const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

/// The default output device's id, or `None` when the system has none.
///
/// # Errors
/// Core Audio failed.
pub fn default_output() -> Result<Option<DeviceId>, Error> {
    let id = get(
        SYSTEM,
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
        0_u32,
    )?;
    if id == 0 {
        return Ok(None); // kAudioObjectUnknown
    }
    Ok(Some(DeviceId(string(id, kAudioDevicePropertyDeviceUID)?)))
}

type Callback = Box<dyn Fn() + Send + Sync>;

/// A registered listener on the default output device. Dropping it unregisters.
pub struct DefaultOutputWatch {
    callback: *mut Callback,
}

// SAFETY: the pointer is a leaked Box<Callback> (Send + Sync) that only `Drop` frees.
unsafe impl Send for DefaultOutputWatch {}
// SAFETY: as above; it is only read by `Drop`.
unsafe impl Sync for DefaultOutputWatch {}

/// Core Audio calls this on its own notification thread, never an audio thread.
unsafe extern "C-unwind" fn on_change(
    _object: AudioObjectID,
    _count: u32,
    _addresses: NonNull<AudioObjectPropertyAddress>,
    data: *mut c_void,
) -> i32 {
    // SAFETY: `data` is the leaked Box<Callback> of a live watch (Drop unregisters before freeing).
    let callback = unsafe { &*data.cast::<Callback>() };
    // A panic must not unwind into Core Audio.
    let _ = catch_unwind(AssertUnwindSafe(callback));
    0
}

/// Calls `on_change` whenever the system's default output device changes. It runs on a Core Audio thread: keep it
/// short (send a message), no locks the audio thread takes.
///
/// # Errors
/// Core Audio refused the listener.
pub fn watch_default_output(on_change_fn: impl Fn() + Send + Sync + 'static) -> Result<DefaultOutputWatch, Error> {
    let callback = Box::into_raw(Box::new(Box::new(on_change_fn) as Callback));
    let address = address(
        kAudioHardwarePropertyDefaultOutputDevice,
        kAudioObjectPropertyScopeGlobal,
    );
    // SAFETY: the address is valid for the call; `callback` lives until `Drop` removes the listener.
    let status =
        unsafe { AudioObjectAddPropertyListener(SYSTEM, NonNull::from(&address), Some(on_change), callback.cast()) };
    if let Err(e) = check(status, "listening for the default output") {
        // SAFETY: registration failed, so nothing else holds the pointer.
        drop(unsafe { Box::from_raw(callback) });
        return Err(e);
    }
    Ok(DefaultOutputWatch { callback })
}

impl Drop for DefaultOutputWatch {
    fn drop(&mut self) {
        let address = address(
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal,
        );
        // SAFETY: same address, proc and data as the add.
        unsafe {
            AudioObjectRemovePropertyListener(SYSTEM, NonNull::from(&address), Some(on_change), self.callback.cast());
        }
        // shortcut: the callback box is leaked, since Core Audio doesn't promise a running callback has finished
        // when the remove returns; one small box per watch (one per app run), free it with a barrier if watches multiply.
    }
}

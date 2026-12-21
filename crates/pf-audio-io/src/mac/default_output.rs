//! The system's default output device, and a listener for when the user changes it (Sound settings, a headset
//! connecting). Read-only: Ping Floyd never changes a system default.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;

use objc2_core_audio::{
    AudioObjectAddPropertyListener, AudioObjectID, AudioObjectPropertyAddress, AudioObjectRemovePropertyListener,
    kAudioDevicePropertyDeviceUID, kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice,
    kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject,
};

use super::{address, check, get, string};
use crate::{DeviceId, Error};

const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

/// The default output device's id, or `None` when the system has none.
///
/// # Errors
/// Core Audio failed.
pub fn default_output() -> Result<Option<DeviceId>, Error> {
    default_device(kAudioHardwarePropertyDefaultOutputDevice)
}

/// The default input device's id, or `None` when the system has none.
///
/// # Errors
/// Core Audio failed.
pub fn default_input() -> Result<Option<DeviceId>, Error> {
    default_device(kAudioHardwarePropertyDefaultInputDevice)
}

fn default_device(property: u32) -> Result<Option<DeviceId>, Error> {
    let id = get(SYSTEM, property, kAudioObjectPropertyScopeGlobal, 0_u32)?;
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

/// What a watch listens to: the default output and input, and devices plugged in or out.
const WATCHED: [u32; 3] = [
    kAudioHardwarePropertyDefaultOutputDevice,
    kAudioHardwarePropertyDefaultInputDevice,
    kAudioHardwarePropertyDevices,
];

/// Calls `on_change` whenever the system's default output or input device changes, or a device comes or goes. It runs on a Core
/// Audio thread: keep it short (send a message), no locks the audio thread takes.
///
/// # Errors
/// Core Audio refused the listener.
pub fn watch_default_output(on_change_fn: impl Fn() + Send + Sync + 'static) -> Result<DefaultOutputWatch, Error> {
    let callback = Box::into_raw(Box::new(Box::new(on_change_fn) as Callback));
    let watch = DefaultOutputWatch { callback };
    for property in WATCHED {
        let address = address(property, kAudioObjectPropertyScopeGlobal);
        // SAFETY: the address is valid for the call; `callback` outlives the listener (`Drop` removes it, and leaks it).
        let status = unsafe {
            AudioObjectAddPropertyListener(SYSTEM, NonNull::from(&address), Some(on_change), callback.cast())
        };
        check(status, "listening for the devices")?; // `watch` drops: whatever was added goes
    }
    Ok(watch)
}

impl Drop for DefaultOutputWatch {
    fn drop(&mut self) {
        for property in WATCHED {
            let address = address(property, kAudioObjectPropertyScopeGlobal);
            // SAFETY: same address, proc and data as the add (one never added is refused, harmlessly).
            unsafe {
                AudioObjectRemovePropertyListener(
                    SYSTEM,
                    NonNull::from(&address),
                    Some(on_change),
                    self.callback.cast(),
                );
            }
        }
        // shortcut: the callback box is leaked, since Core Audio doesn't promise a running callback has finished
        // when the remove returns; one small box per watch (one per app run), free it with a barrier if watches multiply.
    }
}

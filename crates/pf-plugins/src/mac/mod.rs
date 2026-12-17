//! Audio Unit hosting on Mac, through the `AUv2` C API (spike M0f): [`scan`], [`AuPlugin`] on the UI thread (ADR-030)
//! and its [`AuProcessor`] on the audio thread (ADR-032). An `AUv3` loads through the same API: the system bridges
//! it, out of process. It keeps the crate's rules for every backend: finite output (a failed or non-finite block
//! goes out as silence, counted), restarts kept until taken ([`AuPlugin::take_restart_flags`]), and the processor
//! gone, seen through an `Acquire` fence, before the instance is touched.

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2_audio_toolbox::{AudioUnit, AudioUnitGetProperty, AudioUnitSetProperty};

mod au;
mod editor;
mod processor;
#[cfg(test)]
mod tests;

pub use au::{AuId, AuInfo, AuPlugin, scan};
pub use processor::AuProcessor;

/// `AudioToolbox`'s status code (`noErr` is 0). The objc2 crates keep their own alias private.
type OSStatus = i32;

/// Sets property `id` on element 0 of `scope`.
///
/// # Safety
/// `au` is a live instance and `T` is the property's C type.
unsafe fn set_property<T>(au: AudioUnit, id: u32, scope: u32, value: &T) -> OSStatus {
    // SAFETY: the caller's contract; `value` outlives the call and the size is its own.
    unsafe {
        AudioUnitSetProperty(
            au,
            id,
            scope,
            0,
            std::ptr::from_ref(value).cast(),
            size_of::<T>() as u32,
        )
    }
}

/// Reads property `id` of `element` in `scope`.
///
/// # Safety
/// `au` is a live instance and `T` is the property's C type.
unsafe fn property<T>(au: AudioUnit, id: u32, scope: u32, element: u32) -> Result<T, OSStatus> {
    let mut value = std::mem::MaybeUninit::<T>::zeroed();
    let mut size = size_of::<T>() as u32;
    // SAFETY: the caller's contract; the AU writes at most `size` bytes into `value`.
    let status = unsafe {
        AudioUnitGetProperty(
            au,
            id,
            scope,
            element,
            NonNull::from(&mut value).cast::<c_void>(),
            NonNull::from(&mut size),
        )
    };
    if status == 0 {
        // SAFETY: on success the AU filled in the property's value.
        Ok(unsafe { value.assume_init() })
    } else {
        Err(status)
    }
}

//! The device's audio workgroup (ADR-032). The HAL's IO thread, where the callback runs, is
//! already in it; the engine's real-time worker threads join it so the OS schedules them together.

use std::ffi::{c_int, c_void};
use std::ptr::{NonNull, null_mut};

use objc2_core_audio::{kAudioDevicePropertyIOThreadOSWorkgroup, kAudioObjectPropertyScopeGlobal};

use crate::{DeviceId, Error};

// objc2-core-audio has the selector but not the os_workgroup API; these are `<os/workgroup_object.h>`.
/// `os_workgroup_join_token_s` from `<os/workgroup_base.h>`.
#[repr(C)]
struct JoinToken {
    sig: u32,
    opaque: [u8; 36],
}

unsafe extern "C" {
    fn os_workgroup_join(workgroup: *mut c_void, token: *mut JoinToken) -> c_int;
    fn os_workgroup_leave(workgroup: *mut c_void, token: *mut JoinToken);
    fn os_release(object: *mut c_void);
}

/// A device's IO workgroup, for real-time worker threads to join.
#[derive(Debug)]
pub struct Workgroup(NonNull<c_void>);

// SAFETY: os_workgroup objects are thread-safe OS objects; joining from any thread is what they're for.
unsafe impl Send for Workgroup {}
// SAFETY: as above; `join` only reads the handle.
unsafe impl Sync for Workgroup {}

impl Workgroup {
    /// The workgroup of `device`'s IO thread.
    ///
    /// # Errors
    /// The device is gone or has no workgroup.
    pub fn of_device(device: &DeviceId) -> Result<Self, Error> {
        let id = super::find(device)?;
        let raw = super::get(
            id,
            kAudioDevicePropertyIOThreadOSWorkgroup,
            kAudioObjectPropertyScopeGlobal,
            null_mut(),
        )?;
        NonNull::new(raw)
            .map(Self)
            .ok_or_else(|| Error::Driver("the device has no audio workgroup".into()))
    }

    /// Runs `f` on this thread as a member of the workgroup, then leaves it.
    ///
    /// # Errors
    /// The OS refused the join, e.g. this thread is already in a workgroup.
    pub fn join<R>(&self, f: impl FnOnce() -> R) -> Result<R, Error> {
        /// Leaves on the way out, even if `f` panics.
        struct Leave<'a>(*mut c_void, &'a mut JoinToken);
        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                // SAFETY: the token is the one this thread joined with, still in place on its stack.
                unsafe { os_workgroup_leave(self.0, self.1) };
            }
        }
        let mut token = JoinToken {
            sig: 0,
            opaque: [0; 36],
        };
        // SAFETY: self.0 is a live workgroup we hold a reference to; the token outlives the membership.
        let rc = unsafe { os_workgroup_join(self.0.as_ptr(), &raw mut token) };
        if rc != 0 {
            return Err(Error::Driver(format!("joining the audio workgroup failed: errno {rc}")));
        }
        let _leave = Leave(self.0.as_ptr(), &mut token);
        Ok(f())
    }
}

impl Drop for Workgroup {
    fn drop(&mut self) {
        // SAFETY: the HAL handed us this workgroup at +1; this is our one release.
        unsafe { os_release(self.0.as_ptr()) };
    }
}

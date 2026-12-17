//! The Windows backend (#985): Windows.Graphics.Capture, WASAPI process loopback, Media Foundation, winmm MIDI.

mod camera;
mod convert;
mod graphics;
mod loopback;
mod midi;
mod nv12;
#[cfg(test)]
mod tests;
mod tree;

use std::sync::OnceLock;

use ::windows::Win32::System::Com::{COINIT_MULTITHREADED, CoIncrementMTAUsage, CoInitializeEx, CoUninitialize};

pub(crate) use camera::{cameras, start_camera};
pub(crate) use graphics::{list_sources, start_video};
pub(crate) use loopback::start_app_audio;
pub(crate) use midi::{midi_inputs, open_midi};

use crate::CaptureError;

/// COM on this thread until it exits; a thread that already has COM keeps its apartment.
struct Com(bool);

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx on this same thread.
            unsafe { CoUninitialize() }
        }
    }
}

thread_local! {
    // SAFETY: no reserved pointer; balanced by Drop only when it succeeded.
    static COM: Com = Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
}

/// COM on one of our own threads (`WinRT`, Media Foundation and WASAPI need it).
fn com() {
    COM.with(|_| ());
}

/// COM for a caller's thread without touching its apartment (a UI thread may need STA for OLE): the process's MTA,
/// kept for good, which a thread that never initialized COM joins implicitly.
fn mta() {
    static MTA: OnceLock<()> = OnceLock::new();
    MTA.get_or_init(|| {
        // SAFETY: no arguments; the cookie is never given back, so the MTA lives as long as the process.
        let _ = unsafe { CoIncrementMTAUsage() };
    });
}

impl From<::windows::core::Error> for CaptureError {
    fn from(e: ::windows::core::Error) -> Self {
        use ::windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_FILE_NOT_FOUND};
        match e.code() {
            E_ACCESSDENIED => Self::PermissionDenied,
            c if c == ERROR_FILE_NOT_FOUND.to_hresult() => Self::NotFound,
            _ => Self::Os(e.to_string()),
        }
    }
}

/// A kernel handle closed on drop.
struct Owned(::windows::Win32::Foundation::HANDLE);

// SAFETY: a kernel handle is process-wide: any thread may use or close it.
unsafe impl Send for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it once.
        let _ = unsafe { ::windows::Win32::Foundation::CloseHandle(self.0) };
    }
}

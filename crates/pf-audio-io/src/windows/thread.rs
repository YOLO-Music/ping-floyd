//! What a thread needs from Windows before it talks to drivers: COM, and MMCSS for audio threads.

use ::windows::Win32::Foundation::HANDLE;
use ::windows::Win32::System::Com::{
    COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
};
use ::windows::Win32::System::Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW};
use ::windows::core::w;

/// COM on this thread until the guard drops; a thread that already has COM keeps its apartment.
pub(crate) struct Com(bool);

impl Com {
    fn init(model: COINIT) -> Self {
        // SAFETY: no reserved pointer; balanced by Drop only when it succeeded.
        Self(unsafe { CoInitializeEx(None, model) }.is_ok())
    }

    /// For an audio thread we own: every COM object it uses is made on it.
    pub(crate) fn multithreaded() -> Self {
        Self::init(COINIT_MULTITHREADED)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx on this same thread.
            unsafe { CoUninitialize() }
        }
    }
}

thread_local! {
    // An apartment, as ASIO drivers expect (they're apartment-threaded COM objects).
    static CALLER: Com = Com::init(COINIT_APARTMENTTHREADED);
}

/// Makes sure the calling thread (the engine's, not ours) has COM until it exits.
pub(crate) fn com_on_caller() {
    CALLER.with(|_| ());
}

/// This thread in MMCSS's "Pro Audio" task (ADR-032) until the guard drops.
pub(crate) struct ProAudio(HANDLE);

impl ProAudio {
    /// `None` if MMCSS refused; the thread then runs at normal priority.
    pub(crate) fn join() -> Option<Self> {
        let mut task = 0;
        // SAFETY: a static wide string and a valid out pointer.
        unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &raw mut task) }
            .ok()
            .map(Self)
    }
}

impl Drop for ProAudio {
    fn drop(&mut self) {
        // SAFETY: the handle came from AvSetMmThreadCharacteristicsW on this thread.
        let _ = unsafe { AvRevertMmThreadCharacteristics(self.0) };
    }
}

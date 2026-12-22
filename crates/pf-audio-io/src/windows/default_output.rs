//! Following Windows' default output, and devices plugged in or out: an `IMMNotificationClient` on the endpoint enumerator.

use std::panic::{AssertUnwindSafe, catch_unwind};

use ::windows::Win32::Media::Audio::{IMMDeviceEnumerator, IMMNotificationClient, MMDeviceEnumerator};
use ::windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};

use super::thread::com_on_caller;
use crate::Error;

type Callback = Box<dyn Fn() + Send + Sync>;

mod client {
    #![allow(clippy::pedantic, reason = "the implement macro's output")]

    use ::windows::Win32::Foundation::PROPERTYKEY;
    use ::windows::Win32::Media::Audio::{
        DEVICE_STATE, EDataFlow, ERole, IMMNotificationClient, IMMNotificationClient_Impl, eCapture, eConsole, eRender,
    };
    use ::windows::core::{PCWSTR, implement};

    use super::{AssertUnwindSafe, Callback, catch_unwind};

    /// Windows calls this on its own notification thread, never an audio thread; it must not block.
    #[implement(IMMNotificationClient)]
    pub(super) struct Notify(pub(super) Callback);

    impl IMMNotificationClient_Impl for Notify_Impl {
        fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> ::windows::core::Result<()> {
            let _ = catch_unwind(AssertUnwindSafe(&self.0)); // plugged in, unplugged, turned off
            Ok(())
        }

        fn OnDeviceAdded(&self, _: &PCWSTR) -> ::windows::core::Result<()> {
            let _ = catch_unwind(AssertUnwindSafe(&self.0));
            Ok(())
        }

        fn OnDeviceRemoved(&self, _: &PCWSTR) -> ::windows::core::Result<()> {
            Ok(())
        }

        fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> ::windows::core::Result<()> {
            // Windows tells each role apart; the console role's are the ones `default_output` and `default_input` read.
            if (flow == eRender || flow == eCapture) && role == eConsole {
                // A panic must not unwind into Windows.
                let _ = catch_unwind(AssertUnwindSafe(&self.0));
            }
            Ok(())
        }

        fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> ::windows::core::Result<()> {
            Ok(())
        }
    }
}

/// The listener [`watch_default_output`] registered, removed when dropped.
pub struct DefaultOutputWatch {
    all: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

// SAFETY: MMDeviceEnumerator is free-threaded (ThreadingModel "Both") and our client only holds a Send + Sync
// closure, so both pointers may be used and released from any thread.
unsafe impl Send for DefaultOutputWatch {}
// SAFETY: as above; nothing reads them but `Drop`.
unsafe impl Sync for DefaultOutputWatch {}

/// Calls `on_change` whenever Windows' default output or input (the console role's) changes, or a device comes or goes.
/// It runs on a Windows thread: keep it short (send a message), no locks the audio thread takes.
///
/// # Errors
/// COM refused the enumerator or the listener.
pub fn watch_default_output(on_change: impl Fn() + Send + Sync + 'static) -> Result<DefaultOutputWatch, Error> {
    com_on_caller();
    let client: IMMNotificationClient = client::Notify(Box::new(on_change)).into();
    // SAFETY: COM is initialised on this thread; the enumerator keeps a reference to `client` until unregistered.
    let all: IMMDeviceEnumerator = unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        all.RegisterEndpointNotificationCallback(&client)?;
        all
    };
    Ok(DefaultOutputWatch { all, client })
}

impl Drop for DefaultOutputWatch {
    fn drop(&mut self) {
        com_on_caller();
        // SAFETY: the client registered on this enumerator; a call running now finishes first (Windows waits).
        let _ = unsafe { self.all.UnregisterEndpointNotificationCallback(&self.client) };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    use ::windows::Win32::Media::Audio::{
        DEVICE_STATE_UNPLUGGED, IMMNotificationClient, eCapture, eCommunications, eConsole, eRender,
    };
    use ::windows::core::PCWSTR;

    use super::client::Notify;

    #[test]
    fn the_console_defaults_changes_and_a_device_plugged_in_or_out_call_back() {
        let calls = Arc::new(AtomicU32::new(0));
        let seen = Arc::clone(&calls);
        let client: IMMNotificationClient = Notify(Box::new(move || {
            seen.fetch_add(1, Relaxed);
        }))
        .into();
        // SAFETY: a live client; a null id is what Windows sends when no default is left.
        unsafe {
            client
                .OnDefaultDeviceChanged(eRender, eConsole, PCWSTR::null())
                .unwrap();
            client
                .OnDefaultDeviceChanged(eRender, eCommunications, PCWSTR::null())
                .unwrap();
            client
                .OnDefaultDeviceChanged(eCapture, eConsole, PCWSTR::null())
                .unwrap();
        }
        assert_eq!(calls.load(Relaxed), 2);
        // SAFETY: as above.
        unsafe {
            client
                .OnDeviceStateChanged(PCWSTR::null(), DEVICE_STATE_UNPLUGGED)
                .unwrap();
            client.OnDeviceAdded(PCWSTR::null()).unwrap();
        }
        assert_eq!(calls.load(Relaxed), 4);
    }

    #[test]
    fn a_panicking_callback_stays_inside() {
        let client: IMMNotificationClient = Notify(Box::new(|| panic!("boom"))).into();
        // SAFETY: as above.
        unsafe { client.OnDefaultDeviceChanged(eRender, eConsole, PCWSTR::null()) }.unwrap();
    }

    #[test]
    fn registers_and_unregisters() {
        drop(super::watch_default_output(|| {}).unwrap());
    }

    #[test]
    fn the_defaults_are_listed() {
        use crate::Backend;
        let all = super::super::Wasapi {
            mode: super::super::WasapiMode::Shared,
        }
        .devices()
        .unwrap();
        // a machine may have neither
        if let Some(id) = super::super::default_output().unwrap() {
            assert!(
                all.iter().any(|d| d.id == id && d.outputs > 0),
                "{id:?} not in {all:#?}"
            );
        }
        if let Some(id) = super::super::default_input().unwrap() {
            assert!(all.iter().any(|d| d.id == id && d.inputs > 0), "{id:?} not in {all:#?}");
        }
    }
}

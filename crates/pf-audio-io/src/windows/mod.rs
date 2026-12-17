//! The Windows backends: ASIO (the low-latency path for interfaces) and WASAPI (ADR-013).

mod asio;
mod block;
mod default_output;
mod format;
mod thread;
mod wasapi;

use pf_audio::{AudioCallback, StreamConfig};

pub use asio::Asio;
pub use default_output::{DefaultOutputWatch, watch_default_output};
pub use wasapi::{Wasapi, WasapiMode, default_output};

use crate::policy::{Attempt, Opened, open_first};
use crate::{Backend, DeviceId, Error};

/// Opens a Windows audio input as today's app does: exclusive first, kept only if it runs clean,
/// else shared at the device's own period; straight to shared when `shared`
/// ([`crate::policy::must_share`]). `make` gives each try its callback; blocks ~2.2 s on exclusive.
///
/// # Errors
/// The last try's error; [`crate::policy::open_failed`] words it.
pub fn open_windows_audio(
    device: &DeviceId,
    config: StreamConfig,
    shared: bool,
    make: &mut dyn FnMut() -> Box<dyn AudioCallback>,
) -> Result<Opened, Error> {
    let exclusive = Wasapi {
        mode: WasapiMode::Exclusive,
    };
    let windows = Wasapi {
        mode: WasapiMode::Shared,
    };
    // Shared mode runs only the periods Windows' mixer allows (often just its own 480).
    let sizes = windows
        .devices()
        .ok()
        .and_then(|all| all.into_iter().find(|d| d.id == *device))
        .map_or_else(Vec::new, |d| d.buffer_sizes);
    let buffer = if sizes.contains(&config.buffer) {
        config.buffer
    } else {
        sizes.first().copied().unwrap_or(config.buffer)
    };
    let mut tries = Vec::with_capacity(2);
    if !shared {
        tries.push(Attempt {
            backend: &exclusive,
            config,
            must_run_clean: true,
        });
    }
    tries.push(Attempt {
        backend: &windows,
        config: StreamConfig { buffer, ..config },
        must_run_clean: false,
    });
    open_first(device, &tries, make, &std::thread::sleep)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

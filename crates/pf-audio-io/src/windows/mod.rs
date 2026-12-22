//! The Windows backends: ASIO (the low-latency path for interfaces) and WASAPI (ADR-013).

mod asio;
mod block;
mod default_output;
mod format;
mod thread;
mod wasapi;

use std::time::Duration;

use pf_audio::{AudioCallback, BufferSize, StreamConfig};

pub use asio::Asio;
pub use default_output::{DefaultOutputWatch, watch_default_output};
pub use wasapi::{Wasapi, WasapiMode, default_input, default_output};

use crate::policy::{Attempt, Opened, open_first, try_each};
use crate::{Backend, DeviceId, Error};

/// Opens a Windows audio input as today's app does: exclusive first, kept only if it runs clean,
/// else shared at the device's own period, or at the one it runs at now if another app locked that;
/// straight to shared when `shared` ([`crate::policy::must_share`]). `make` gives each try its callback; blocks ~2.2 s on exclusive.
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
    open_or_at_current(device, &tries, make, &std::thread::sleep, &|| {
        wasapi::current_period(device)
    })
}

/// [`open_first`]; if the last try's period was refused, that try again at `current`, the period another app
/// locked the device at (`AUDCLNT_E_ENGINE_PERIODICITY_LOCKED`). `refused` stays why exclusive was passed over (the
/// mixer says so), `None` when it wasn't tried.
fn open_or_at_current(
    device: &DeviceId,
    tries: &[Attempt<'_>],
    make: &mut dyn FnMut() -> Box<dyn AudioCallback>,
    wait: &dyn Fn(Duration),
    current: &dyn Fn() -> Option<BufferSize>,
) -> Result<Opened, Error> {
    let (e, first) = match try_each(device, tries, make, wait) {
        Err((e @ Error::Unsupported(_), first)) => (e, first),
        other => return other.map_err(|(e, _)| e),
    };
    let (Some(last), Some(buffer)) = (tries.last(), current()) else {
        return Err(e);
    };
    if buffer == last.config.buffer {
        return Err(e);
    }
    let again = Attempt {
        config: StreamConfig { buffer, ..last.config },
        ..*last
    };
    let opened = open_first(device, &[again], make, wait)?;
    Ok(Opened {
        refused: first.filter(|_| tries.len() > 1),
        ..opened
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

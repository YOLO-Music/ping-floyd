//! VST3 and AU hosting: scan, load, process, state, editors.
//!
//! Plug-ins are made, initialised and restored on the UI thread ([`Plugin`]); their [`Processor`] runs on the
//! audio thread; the scan loads each bundle in a child process ([`scan_bundle`]). ADR-030.
//!
//! # Rules every backend keeps (VST3 here, AU on Mac in the `mac` module)
//! - **`process` gives finite output.** A block where the plug-in failed or put out any NaN or Inf goes out as
//!   silence (counted), so the next insert never gets one: a NaN latches in its filter or reverb state for good.
//! - **A plug-in can ask for a restart** (VST3 `restartComponent`; AU latency and stream-format property changes).
//!   The backend keeps what it asked for until the app takes it ([`Plugin::take_restart_flags`]); a latency change moves
//!   ADR-030's compensation, a bus or setup change means a new processor.
//! - **The processor is gone before the instance is touched.** One `Arc` clone rides in each processor; the
//!   instance checks `Arc::strong_count == 1`, then an `Acquire` fence (pairing with the drop's `Release`) before
//!   it deactivates or terminates, so the plug-in's last `process` writes are seen (needed on ARM).
//! - **Edits made while no processor is out are kept** and sent to the next one, so nothing set during a device
//!   change or a rack restore is lost.
#![allow(unsafe_code)] // FFI crate (ADR-051)
#![allow(clippy::cast_possible_wrap)] // the SDK counts in i32; every value cast is bounded far below i32::MAX
#![allow(clippy::unnecessary_cast)] // VST3 enum constants are i32 on Windows and u32 elsewhere: the casts are needed off Windows
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod alloc_check;
mod editor;
mod error;
mod events;
mod host;
#[cfg(target_os = "macos")]
pub mod mac;
mod module;
mod plugin;
mod processor;
#[cfg(all(test, any(windows, target_os = "macos")))]
mod real_tests;
mod scan;

pub use error::Error;
pub use module::{ClassId, Module, PluginInfo};
pub use plugin::{ParamId, Plugin, PluginState, Restart};
pub use processor::Processor;
pub use scan::{find_bundles, scan_bundle, scan_child, vst3_dirs};

//! VST3 and AU hosting: scan, load, process, state, editors.
//!
//! Plug-ins are made, initialised and restored on the UI thread ([`Plugin`]); their [`Processor`] runs on the
//! audio thread; the scan loads each bundle in a child process ([`scan_bundle`]). ADR-030. Audio Units on Mac:
//! the `mac` module.
#![allow(unsafe_code)] // FFI crate (ADR-051)
#![allow(clippy::cast_possible_wrap)] // the SDK counts in i32; every value cast is bounded far below i32::MAX
#![allow(clippy::unnecessary_cast)] // VST3 enum constants are i32 on Windows and u32 elsewhere: the casts are needed off Windows
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod alloc_check;
mod editor;
mod error;
mod host;
#[cfg(target_os = "macos")]
pub mod mac;
mod module;
mod plugin;
mod processor;
#[cfg(all(test, windows))]
mod real_tests;
mod scan;

pub use error::Error;
pub use module::{ClassId, Module, PluginInfo};
pub use plugin::{ParamId, Plugin, PluginState};
pub use processor::Processor;
pub use scan::{find_bundles, scan_bundle, scan_child, vst3_dirs};

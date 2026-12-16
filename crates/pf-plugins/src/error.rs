//! What can go wrong hosting a plug-in.

use std::path::PathBuf;

/// A plug-in hosting failure.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// This OS can't host this kind of plug-in yet.
    #[error("not supported here: {0}")]
    Unsupported(&'static str),
    /// The plug-in's file couldn't be loaded or has no factory.
    #[error("couldn't load {}: {reason}", path.display())]
    LoadFailed {
        /// The bundle or file.
        path: PathBuf,
        /// What failed.
        reason: String,
    },
    /// A plug-in call answered an error code.
    #[error("{call} returned {code:#x}")]
    PluginRefused {
        /// The VST3 call.
        call: &'static str,
        /// Its `tresult`.
        code: i32,
    },
    /// The plug-in lacks something every effect needs.
    #[error("the plug-in has no {0}")]
    Missing(&'static str),
    /// The out-of-process scan of a bundle crashed, hung or failed.
    #[error("scanning {} failed: {reason}", bundle.display())]
    ScanFailed {
        /// The bundle.
        bundle: PathBuf,
        /// Why: its exit, a timeout, or its error.
        reason: String,
    },
    /// `process` was given more frames than the plug-in was activated for.
    #[error("a block of {frames} frames is longer than the {max} it was activated for")]
    BlockTooLong {
        /// Frames given.
        frames: usize,
        /// The most it takes.
        max: usize,
    },
    /// The plug-in's processor is still out, so it can't be activated again.
    #[error("the plug-in's processor is still in use")]
    ProcessorInUse,
}

/// `Ok` for `kResultOk`, else which call refused.
pub(crate) fn check(code: i32, call: &'static str) -> Result<(), Error> {
    if code == vst3::Steinberg::kResultOk {
        Ok(())
    } else {
        Err(Error::PluginRefused { call, code })
    }
}

//! The plug-ins the engine holds, as written to disk for blaming a crash.

use serde::{Deserialize, Serialize};

/// `last-plugins.json` in the engine's state folder: every plug-in instance the engine holds (running, being
/// loaded, or on its way out), rewritten (whole, by a rename) before each change, so the supervisor can name the
/// one the crash marker points at when the engine dies.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LivePlugins {
    /// The engine process that wrote it: a file left by another engine names nothing.
    pub(crate) pid: u32,
    pub(crate) plugins: Vec<LivePlugin>,
}

/// One plug-in instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LivePlugin {
    /// What the crash marker holds while it runs or loads: never 0, never reused within one engine.
    pub(crate) id: u32,
    pub(crate) uid: String,
    pub(crate) name: String,
    /// Its (strip, slot) in the layout the app last sent; `None` once it's on its way out.
    pub(crate) at: Option<(usize, usize)>,
}

/// The file's name.
pub(crate) const LIVE_PLUGINS: &str = "last-plugins.json";

impl LivePlugins {
    pub(crate) fn find(&self, id: u32) -> Option<&LivePlugin> {
        (id != 0).then(|| self.plugins.iter().find(|p| p.id == id)).flatten()
    }
}

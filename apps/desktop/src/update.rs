//! The updater contract the views use (#960).
// shortcut: a local copy of #956's contract; replaced by its own when #956 merges.
#![allow(missing_docs)]
pub mod velopack;

pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Downloading { percent: u8 },
    Ready { version: String },
    Failed { reason: String },
}
pub trait Updater: Send + 'static {
    fn check(&self); // also starts the download when one is found
    fn restart_to_update(&self);
    fn subscribe(&self, on_change: Box<dyn Fn(UpdateState) + Send>);
}

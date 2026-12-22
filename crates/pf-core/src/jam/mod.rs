//! The jam room's core (jam-next.md, PR A, #958): today's rules ported (`rules`, `pass`, `edit`), the room's songs
//! and edits as the Store holds them (`state`), takes that never get lost (`take`, `db`), the file cache (`files`) and its transfers (`net`),
//! what changed since you were here (`news`), Export and drag out (`export`), the engine's jam commands as plain
//! data (`engine`) and the view model (`vm`). The song format is today's JSON, both ways.

pub mod alerts;
pub mod clock;
pub mod db;
mod disk;
pub mod edit;
pub mod engine;
pub mod export;
pub mod files;
#[cfg(not(target_arch = "wasm32"))]
pub mod idle;
pub mod instrument;
pub(crate) mod js;
pub mod midi_file;
#[cfg(not(target_arch = "wasm32"))]
pub mod net;
pub mod news;
pub mod pass;
pub mod record;
pub mod roll;
pub mod rules;
pub mod state;
pub mod storage;
pub mod synth;
pub mod take;
pub mod together;
pub mod tree;
pub mod vm;

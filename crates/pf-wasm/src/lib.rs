//! wasm-bindgen exports for the web (ADR-012): the core on the browser's socket, timers and localStorage, with commands
//! in and view models out as JSON. `apps/web` is the page.

mod address;
#[cfg(target_arch = "wasm32")]
mod browser;
mod command;
mod view;

pub use address::room_url;
#[cfg(target_arch = "wasm32")]
pub use browser::App;
pub use command::command_of;
pub use view::{chat_json, event_json, people_json, room_json};

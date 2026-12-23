//! Accessible GPUI widgets (#892). Each takes plain values and callbacks, and exposes a role, a
//! name, a value and its actions to UI Automation (Windows) and `VoiceOver` (Mac).
//! `uia-check.ps1` dumps and operates the demo window's UIA tree.
#[allow(clippy::pedantic, missing_docs)] // copied from GPUI's example, kept close to the original
pub mod text_field;

pub mod fader;
pub mod found;

pub mod a11y;
pub mod banner;
pub mod button;
pub mod chip;
pub mod emoji_grid;
mod hang;
pub mod icons;
pub mod keybind;
pub mod knob;
pub mod lamp;
pub mod lettering;
mod list;
mod menu;
pub mod meter;
pub mod modal;
pub mod motion;
pub mod notice;
pub mod picker;
pub mod popover;
pub mod rename;
mod scroll;
pub mod segmented;
mod slider;
pub mod strip;
pub mod switch;
pub mod title_bar;
pub mod tokens;
pub mod tooltip;

pub use emoji_grid::{EmojiGrid, emoji_grid};
pub use hang::{ByButton, by_button_at};
pub use icons::icon;
pub use list::{list, list_picking, list_picking_with, virtual_list};
pub use menu::{Menu, MenuItem, Tooltip, row_face};
pub use motion::{Enter, Motion};
pub use scroll::{SCROLLS, Scrollbar, gutter, scroll, scroll_beside, scroll_list, scroll_tracked};
pub use slider::{Slider, resets, slider, slider_capped, slider_tinted};
pub use text_field::{TextInput, bind_keys as bind_text_field_keys};
pub mod editor;
pub use editor::{Editor, bind_keys as bind_editor_keys};

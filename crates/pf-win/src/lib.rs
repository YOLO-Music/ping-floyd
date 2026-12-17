//! The Windows calls behind pf-desktop's spell check (#1152) and its screen-reader announcer (#999): `ISpellChecker`
//! in the user's language, a UIA notification on the window. Nothing here off Windows.
#![allow(unsafe_code)] // FFI crate (ADR-051)

#[cfg(windows)]
mod notify;
#[cfg(windows)]
mod spell;
#[cfg(windows)]
pub use notify::Announcer;
#[cfg(windows)]
pub use spell::Speller;

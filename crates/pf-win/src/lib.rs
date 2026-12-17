//! The Windows calls behind pf-desktop's spell check (#1152): `ISpellChecker` in the user's language.
//! Nothing here off Windows.
#![allow(unsafe_code)] // FFI crate (ADR-051)

#[cfg(windows)]
mod spell;
#[cfg(windows)]
pub use spell::Speller;

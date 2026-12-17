//! Our own pure helpers, ported from the TypeScript in `renderer/` and locked to it by fixtures
//! (`fixtures/*.json`, written by `gen-fixtures.mjs` from today's TS): no I/O, no clock, no state.

// Ports of JS keep its short names, its float arithmetic (`midpoint` would round differently), its number casts and
// its long literal tables, so the fixtures can match the TS bit for bit.
#![allow(
    clippy::many_single_char_names,
    clippy::format_collect,
    clippy::decimal_bitwise_operands,
    clippy::manual_midpoint,
    clippy::map_unwrap_or,
    clippy::doc_markdown,
    clippy::too_many_lines,
    clippy::cast_possible_wrap,
    clippy::format_push_string,
    clippy::struct_excessive_bools,
    clippy::match_same_arms,
    clippy::type_complexity,
    clippy::nonminimal_bool,
    clippy::needless_pass_by_value
)]

pub mod beth;
pub mod clock;
pub mod emoji;
pub mod highlight;
mod js;
pub(crate) mod jsre;
pub mod keys;
pub mod presets;

#[cfg(test)]
mod fixtures;

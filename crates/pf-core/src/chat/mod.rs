//! Chat helpers every UI shares: pure, headless, tested here. The markdown ([`format`]) and the pictures and cards
//! in a message ([`media`]) are ported from today's `chat-format.ts`, `pics.ts` and `chat-media.ts`.

// product names and TS file names in the docs, as helpers/ does
#![allow(clippy::doc_markdown)]

pub mod format;
pub mod look;
pub mod media;
pub mod slash;
pub mod tools;

pub use format::{Block, Names, Span, format};
pub use media::{Pic, Shown, pics_of};

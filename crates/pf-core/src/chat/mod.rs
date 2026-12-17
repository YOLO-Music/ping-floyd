//! Chat messages as the UI draws them: the markdown ([`format`]) and the pictures and cards in them ([`media`]).
//! Pure: no I/O; ported from today's `chat-format.ts`, `pics.ts` and `chat-media.ts`.

// product names and TS file names in the docs, as helpers/ does
#![allow(clippy::doc_markdown)]

pub mod format;
pub mod media;

pub use format::{Block, Names, Span, format};
pub use media::{Pic, Shown, pics_of};

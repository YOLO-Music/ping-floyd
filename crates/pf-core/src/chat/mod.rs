//! Chat helpers every UI shares: pure, headless, tested here. The markdown ([`format`]) and the pictures and cards
//! in a message ([`media`]) are ported from today's `chat-format.ts`, `pics.ts` and `chat-media.ts`; the message box
//! ([`compose`], [`drafts`], [`suggest`]) from `composer.ts` and `chat-send.ts`.

// product names and TS file names in the docs
#![allow(clippy::doc_markdown)]

pub mod beth;
pub mod compose;
pub mod drafts;
pub mod emoji;
pub mod files;
pub mod format;
pub mod highlight;
pub mod look;
pub mod media;
pub mod paste;
pub mod slash;
pub mod sticker;
pub mod suggest;
pub mod tools;

pub use format::{Block, Names, Span, format};
pub use media::{Pic, Shown, pics_of};
pub use sticker::{Sticker, sticker_of};

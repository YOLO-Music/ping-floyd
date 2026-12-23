//! A message's words as selecting and copying take them: the same pieces, in the same order, as the body draws.

use pf_core::chat::media;
use pf_core::chat::{Block, Span};
use pf_core::{ChatVm, MessageVm};

use super::{BodyCtx, Env, Flat, Look, Rich, VOICE_ICON, flatten};
use crate::views::chat::select::{Part, seg};

/// Per message: which text element and which spoiler this is (their ids and the revealed set count on them).
#[derive(Default)]
pub(super) struct Counter {
    pub(super) texts: u64,
    pub(super) spoilers: usize,
    /// The next selectable segment, from [`seg::BODY`].
    pub(super) segs: u32,
}

impl Counter {
    pub(super) fn next_seg(&mut self) -> u32 {
        self.segs += 1;
        seg::BODY + self.segs - 1
    }

    pub(super) fn next_text(&mut self) -> u64 {
        self.texts += 1;
        self.texts
    }
}

/// Whether the message's words are drawn: a file's card says its 📎 line, a poll's its question, a riff's its own, and
/// links that are all pictures (`back`: that failed) are just the pictures.
pub(super) fn says_text(m: &MessageVm, back: bool) -> bool {
    let has_card = m.file.is_some() || m.poll.is_some() || (m.riff.is_some() && !m.edited);
    !has_card && (!media::only_links(&m.text) || back)
}

impl Rich {
    /// A block's spans as one string: what's drawn, and what's copied.
    pub(super) fn flat(&self, spans: &[Span], key: &str, spoilers: &mut usize, chat: &ChatVm) -> Flat {
        let mut f = Flat::default();
        let shown = |i: usize| self.revealed.contains(&(key.to_string(), i));
        let env = Env {
            shown: &shown,
            chat,
            emoji: &|k: &str| {
                chat.emoji
                    .iter()
                    .any(|e| e.name == k && e.pic.starts_with("data:image/"))
            },
        };
        flatten(spans, Look::default(), &mut f, spoilers, &env);
        f
    }

    /// The body's text as it's copied, its segments numbered as [`Self::body`] draws them.
    pub(in crate::views) fn parts(&self, m: &MessageVm, ctx: &BodyCtx<'_>) -> Vec<Part> {
        let mut out = Vec::new();
        // shortcut: a link-only message whose pictures failed shows its link, but doesn't copy it
        if says_text(m, false) && (!media::only_links(&m.text) || media::pics_of(&m.text, None).is_empty()) {
            let blocks = pf_core::chat::format(&m.text, ctx.names);
            let mut n = Counter::default();
            for b in &blocks {
                self.block_parts(b, &m.key, &mut n, ctx.chat, &mut out);
            }
        }
        out
    }

    fn block_parts(&self, b: &Block, key: &str, n: &mut Counter, chat: &ChatVm, out: &mut Vec<Part>) {
        let mut text = |spans: &[Span], n: &mut Counter| {
            let f = self.flat(spans, key, &mut n.spoilers, chat);
            let mut p = Part::new(n.next_seg(), f.text);
            // a room emoji copies as its name (the voice channel's icon as nothing)
            p.extra = f.emoji.into_iter().filter(|(_, k)| k != VOICE_ICON).collect();
            out.push(p);
        };
        match b {
            Block::Para(spans) | Block::Heading(_, spans) => text(spans, n),
            Block::List { items, .. } => items.iter().for_each(|i| text(i, n)),
            Block::Quote(inner) => inner.iter().for_each(|b| self.block_parts(b, key, n, chat, out)),
            Block::Code { lang, code } => {
                out.push(Part::new(n.next_seg(), lang.to_lowercase()));
                out.push(Part::new(n.next_seg(), code.clone()));
            }
        }
    }
}

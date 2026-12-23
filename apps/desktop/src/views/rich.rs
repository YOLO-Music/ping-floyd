//! A message's body as the room draws it: the markdown (`pf_core::chat::format`) as styled text runs (never markup),
//! code blocks coloured by `highlight` with Copy, spoilers hidden until clicked, the pictures and GIFs its links show
//! (`pf_core::chat::media`), and a link's preview card. Links open in the browser, and only http(s) ones.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClipboardItem, Context, ElementId, Entity, FocusHandle, FontStyle, FontWeight, HighlightStyle,
    InteractiveElement, InteractiveText, IntoElement, ObjectFit, ParentElement, Role, SharedString,
    StatefulInteractiveElement, StrikethroughStyle, Styled, StyledText, UnderlineStyle, WeakEntity, Window, div, px,
    rgb, rgba,
};
use pf_core::chat::highlight;
use pf_core::chat::media::{self, Pic, Shown};
use pf_core::chat::{Block, Names, Span};
use pf_core::{ChatVm, Command, MessageVm, PreviewVm};
use pf_proto::MsgId;
use tokio::sync::mpsc;

use super::Shell;
use super::chat::select::{At, recolor};
use super::viewer::Viewer;
use crate::images::{Images, Load, size_of};
use crate::palette::pal;
use crate::widgets::tokens::{self as t, u};
use gpui::{Animation, AnimationExt as _, prelude::FluentBuilder as _};

mod copy;
mod parts;
use copy::{Counter, says_text};
use parts::{Chips, Inline, caption, off, shimmer, token_style};

/// A picture alone fits in this box; 2+ make a grid of squares.
const ONE: (f32, f32) = (320., 260.);
/// A grid's picture (`.pics.grid`: two 160 px columns, 120 px high).
const TILE: (f32, f32) = (160., 120.);

#[cfg(target_os = "macos")]
pub(super) const MONO: &str = "Menlo";
#[cfg(not(target_os = "macos"))]
pub(super) const MONO: &str = "Consolas";

/// What a message body needs besides the message: the chat (link previews, room emoji, quoted messages) and who an
/// `@` can name.
pub(crate) struct BodyCtx<'a> {
    /// Where its text can be selected: what draws it.
    pub at: Option<At>,
    pub chat: &'a ChatVm,
    pub names: Names<'a>,
}

/// Where a clickable run goes: a web page (in the browser), a message or a channel of this room.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Web(String),
    Message(String, u64),
    Channel(String),
    Voice(String),
    /// A jam song at a bar (`jam:<id>@<bar>`).
    Song(String, u32),
}

/// The state message bodies share: loaded pictures, shown spoilers, asked links, a Copy that just copied, the viewer.
pub(crate) struct Rich {
    pub(crate) images: Images,
    revealed: HashSet<(String, usize)>,
    asked: HashSet<String>,
    copied: Option<String>,
    pub(crate) viewer: Option<Viewer>,
    pub(crate) focus: FocusHandle,
    pub(super) commands: mpsc::UnboundedSender<Command>,
    /// The shell, for `pf:` links (open a channel, jump to a message).
    shell: WeakEntity<Shell>,
}

impl Rich {
    pub(crate) fn new(
        commands: mpsc::UnboundedSender<Command>,
        shell: WeakEntity<Shell>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            images: Images::default(),
            revealed: HashSet::new(),
            asked: HashSet::new(),
            copied: None,
            viewer: None,
            focus: cx.focus_handle(),
            commands,
            shell,
        }
    }

    /// Asks the room server once per link (a GIF page's GIF, a preview card); the Store keeps the answer.
    fn ask(&mut self, link: &str) {
        if self.asked.insert(link.to_string()) {
            let _ = self.commands.send(Command::Preview { url: link.to_string() }); // closed only at quit
        }
    }

    pub(super) fn want(&mut self, src: &str, cx: &mut Context<Self>) {
        self.images.want(src, cx, |r: &mut Self| &mut r.images);
    }

    /// A room emoji's picture at `size` CSS px (it follows the zoom), loading it first; `None` while it loads or when the room has no such one.
    pub(crate) fn emoji(
        &mut self,
        key: &str,
        emoji: &[pf_proto::Emoji],
        size: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(
            super::anim::picture(self.emoji_image(key, emoji, cx)?, ObjectFit::Contain, u(0.))
                .w(u(size))
                .h(u(size))
                .into_any_element(),
        )
    }

    fn emoji_image(
        &mut self,
        key: &str,
        emoji: &[pf_proto::Emoji],
        cx: &mut Context<Self>,
    ) -> Option<std::sync::Arc<gpui::RenderImage>> {
        let name = key.strip_prefix(':')?.strip_suffix(':')?;
        let e = emoji.iter().find(|e| e.name == name)?;
        // a picture from other people: only an image data: URL, never a link we'd fetch
        if !e.pic.starts_with("data:image/") {
            return None;
        }
        self.want(&e.pic, cx);
        match self.images.get(&e.pic) {
            Some(Load::Ready(image)) => Some(image.clone()),
            _ => None,
        }
    }

    /// A picture from a link (a GIF result's preview) in a `w` x `h` px box, loading it first; `None` while it loads.
    pub(crate) fn thumb(&mut self, src: &str, w: f32, h: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.want(src, cx);
        let Some(Load::Ready(image)) = self.images.get(src) else {
            return None;
        };
        Some(
            super::anim::picture(image.clone(), ObjectFit::Cover, t::R_MD)
                .w(u(w))
                .h(u(h))
                .into_any_element(),
        )
    }
}

/// A room emoji's picture beside the shell's other views (a reaction chip), or `None`.
pub(crate) fn emoji_picture(
    rich: &Entity<Rich>,
    key: &str,
    emoji: &[pf_proto::Emoji],
    size: f32,
    cx: &mut App,
) -> Option<AnyElement> {
    rich.update(cx, |r, cx| r.emoji(key, emoji, size, cx))
}

/// Opens `url` in the browser, only an http(s) one (never a `file:` or app link from a message).
pub(crate) fn open_link(url: &str, cx: &App) {
    let low = url.to_ascii_lowercase();
    if low.starts_with("https://") || low.starts_with("http://") {
        crate::platform::open_url(url, cx);
    }
}

/// A message's body: its text, pictures and preview card.
pub(crate) fn message_body(m: &MessageVm, ctx: &BodyCtx<'_>, rich: &Entity<Rich>, cx: &mut App) -> AnyElement {
    let weak = rich.downgrade();
    rich.update(cx, |r, cx| r.body(m, ctx, &weak, cx))
}

/// A text's markdown alone, without pictures or cards (a search result's).
pub(crate) fn words(text: &str, key: &str, ctx: &BodyCtx<'_>, rich: &Entity<Rich>, cx: &mut App) -> AnyElement {
    let weak = rich.downgrade();
    rich.update(cx, |r, cx| {
        let blocks = pf_core::chat::format(text, ctx.names);
        let mut n = Counter::default();
        let col = div().flex().flex_col().min_w(px(0.));
        col.children(blocks.iter().map(|b| r.block(b, key, &mut n, ctx, &weak, cx)))
            .into_any_element()
    })
}

impl Rich {
    #[cfg(test)]
    pub(super) fn any_revealed(&self) -> bool {
        !self.revealed.is_empty()
    }

    fn body(
        &mut self,
        m: &MessageVm,
        ctx: &BodyCtx<'_>,
        this: &WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(sticker) = self.sticker(m, ctx.chat, cx) {
            return sticker;
        }
        let pics: Vec<(Pic, Shown)> = media::pics_of(&m.text, m.image.as_ref())
            .into_iter()
            .map(|p| {
                let s = match media::shown(&p, ctx.chat.previews.get(&p.link), |s| self.images.failed(s)) {
                    // a clip with no GIF twin: GPUI plays no video, so don't download it to fail
                    Shown::Picture { src, video: true, .. } if !crate::images::has_gif_twin(&src) => Shown::Off,
                    s => s,
                };
                (p, s)
            })
            .collect();
        for (_, s) in &pics {
            match s {
                Shown::Ask(link) => self.ask(link),
                Shown::Picture { src, .. } => self.want(src, cx),
                _ => {}
            }
        }
        let only = media::only_links(&m.text);
        let back = pics.iter().any(|(_, s)| s.text_back());
        let mut col = div().flex().flex_col().min_w(px(0.));
        if says_text(m, back) {
            let blocks = pf_core::chat::format(&m.text, ctx.names);
            let mut n = Counter::default();
            col = col.children(blocks.iter().map(|b| self.block(b, &m.key, &mut n, ctx, this, cx)));
        }
        if pics.iter().any(|(_, s)| !matches!(s, Shown::Gone)) {
            col = col.child(self.pictures(&pics, only, &m.key, this));
        }
        if let Some(card) = self.card(&m.text, &ctx.chat.previews, &m.key, cx) {
            col = col.child(card);
        }
        col.into_any_element()
    }

    fn block(
        &mut self,
        b: &Block,
        key: &str,
        n: &mut Counter,
        ctx: &BodyCtx<'_>,
        this: &WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match b {
            Block::Para(spans) => self.text(spans, key, n, ctx, this, cx),
            Block::Heading(level, spans) => {
                // 1.5, 1.25 and 1.1 em
                let size = match level {
                    1 => 22.5,
                    2 => 18.75,
                    _ => 16.5,
                };
                div()
                    .mt(u(6.))
                    .mb(u(2.))
                    .text_size(u(size))
                    .line_height(u(size * 1.3))
                    .font_weight(FontWeight::BOLD)
                    .child(self.text(spans, key, n, ctx, this, cx))
                    .into_any_element()
            }
            Block::Quote(inner) => {
                let rows: Vec<AnyElement> = inner.iter().map(|b| self.block(b, key, n, ctx, this, cx)).collect();
                div()
                    .my(u(2.))
                    .flex()
                    .flex_col()
                    .border_l_4()
                    .border_color(rgb(pal().secondary))
                    .rounded(t::R_2XS)
                    .pl(u(8.))
                    .children(rows)
                    .into_any_element()
            }
            Block::List { start, items } => {
                let mut rows = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    // a 6 px disc, or the number
                    let mark = start.map_or_else(
                        || div().mt(u(8.)).size(u(6.)).rounded_full().bg(rgb(pal().text)),
                        |s| div().child(format!("{}.", u64::from(s) + i as u64)),
                    );
                    rows.push(
                        div()
                            .flex()
                            .child(div().w(t::S_5).flex_none().flex().items_start().pl(u(5.)).child(mark))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(self.text(item, key, n, ctx, this, cx)),
                            ),
                    );
                }
                div().my(u(2.)).flex().flex_col().children(rows).into_any_element()
            }
            Block::Code { lang, code } => self.code_block(lang, code, key, n, ctx.at.as_ref(), this),
        }
    }

    /// Inline spans as text: styled runs, monospace code, clickable links, spoilers and room emoji, one flow.
    fn text(
        &mut self,
        spans: &[Span],
        key: &str,
        n: &mut Counter,
        ctx: &BodyCtx<'_>,
        this: &WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chat = ctx.chat;
        let f = self.flat(spans, key, &mut n.spoilers, chat);
        let shown = |i: usize| self.revealed.contains(&(key.to_string(), i));
        let select = ctx.at.as_ref().map(|a| (a, n.next_seg()));
        let hidden: Vec<(Range<usize>, usize)> = f.spoilers.iter().filter(|(_, i)| !shown(*i)).cloned().collect();
        // the room emoji's pictures, painted in the holes left for them; one still loading is a gap
        let pics = (f.emoji.iter())
            .filter_map(|(at, k)| {
                let pic = if k == VOICE_ICON {
                    Inline::Voice
                } else {
                    Inline::Room(self.emoji_image(k, &chat.emoji, cx)?)
                };
                Some((*at, pic))
            })
            .collect();
        Self::piece(f, hidden, key, n, select, pics, this)
    }

    /// One text element of flattened spans: its links and hidden spoilers are clickable.
    fn piece(
        f: Flat,
        hidden: Vec<(Range<usize>, usize)>,
        key: &str,
        n: &mut Counter,
        // the selection's handle and this text's segment
        select: Option<(&At, u32)>,
        pics: Vec<(usize, Inline)>,
        this: &WeakEntity<Self>,
    ) -> AnyElement {
        let text_id = n.next_text();
        // the backgrounds are drawn here, rounded and padded as today's chips, not by the text
        let (mut runs, mut chips) = (f.runs, Vec::new());
        for (r, style) in &mut runs {
            if let Some(color) = style.background_color.take() {
                let pad = if f.mono.contains(r) {
                    PAD.len()
                } else if f.mentions.contains(r) {
                    MENTION_PAD.len()
                } else {
                    0
                };
                chips.push((r.start - pad..r.end + pad, color));
            }
        }
        if let Some(sel) = select.and_then(|(at, seg)| at.selected(seg, &f.text)) {
            runs = match crate::palette::selection().1 {
                Some(color) => recolor(runs, &sel, color),
                // a selected piece of a hidden spoiler still shows its letters, as the browser paints them on the bar
                None => hidden.iter().fold(runs, |runs, (h, _)| {
                    recolor(runs, &(h.start.max(sel.start)..h.end.min(sel.end)), gpui::black())
                }),
            };
        }
        // the padding keeps its width in every chat font (a monospaced one's spaces are as wide as its letters); each a
        // run of its own, as GPUI changes the font of whole runs only
        let mut fonts: Vec<_> = f.mono.into_iter().map(|r| (r, MONO)).collect();
        for (i, c) in f.text.match_indices(['\u{202f}', '\u{2007}']) {
            if !runs.iter().any(|(r, _)| r.contains(&i)) {
                runs.push((i..i + c.len(), HighlightStyle::default()));
                fonts.push((i..i + c.len(), ".SystemUIFont"));
            }
        }
        runs.sort_by_key(|(r, _)| r.start);
        fonts.sort_by_key(|(r, _)| r.start);
        let styled = StyledText::new(f.text.clone())
            .with_highlights(runs)
            .with_font_family_overrides(fonts.into_iter().map(|(r, name)| (r, SharedString::new_static(name))));
        let links = visible_links(f.links, &hidden);
        let mut ranges: Vec<Range<usize>> = links.iter().map(|(r, _)| r.clone()).collect();
        ranges.extend(hidden.iter().map(|(r, _)| r.clone()));
        let (this, key) = (this.clone(), key.to_string());
        let sel = select.map(|(at, ..)| at.clone());
        let layout = styled.layout().clone();
        let text = InteractiveText::new(ElementId::NamedInteger(format!("md-{key}").into(), text_id), styled)
            .on_click(ranges, move |i, window, cx| {
                // a drag that started on it selects, it doesn't open
                if sel.as_ref().is_some_and(At::dragged) {
                    return;
                }
                if let Some((_, to)) = links.get(i) {
                    let shell = this.upgrade().map(|r| r.read(cx).shell.clone());
                    follow(to, shell, window, cx);
                } else if let Some((_, s)) = hidden.get(i - links.len()) {
                    this.update(cx, |r, cx| {
                        r.revealed.insert((key.clone(), *s));
                        cx.notify();
                    })
                    .ok();
                }
            })
            .into_any_element();
        let text = match select {
            Some((at, seg)) => at.mark(seg, 0, layout.clone(), text),
            None => text,
        };
        if chips.is_empty() && pics.is_empty() {
            return text;
        }
        // GPUI makes any Element an IntoElement only through this
        gpui::Element::into_any(Chips {
            text,
            layout,
            spans: chips,
            pics,
            drawn: Vec::new(),
        })
    }

    fn code_block(
        &self,
        lang: &str,
        code: &str,
        key: &str,
        n: &mut Counter,
        at: Option<&At>,
        this: &WeakEntity<Self>,
    ) -> AnyElement {
        let id = format!("{key}#{}", n.next_text());
        let (lang_seg, code_seg) = (n.next_seg(), n.next_seg());
        let mut text = String::new();
        let mut runs = vec![];
        for (class, t) in highlight::tokens(code, Some(lang)) {
            let r = text.len()..text.len() + t.len();
            text.push_str(&t);
            if let Some(style) = class.and_then(token_style) {
                runs.push((r, style));
            }
        }
        if let Some(sel) = at.and_then(|at| at.selected(code_seg, &text))
            && let Some(color) = crate::palette::selection().1
        {
            runs = recolor(runs, &sel, color);
        }
        let all = 0..text.len();
        let copied = self.copied.as_deref() == Some(id.as_str());
        let (this, code, copy_id) = (this.clone(), code.to_string(), id.clone());
        let p = pal();
        let copy = crate::widgets::button::face_btn(
            ElementId::Name(format!("copy-{id}").into()),
            if copied { "Copied" } else { "Copy code" },
            false,
        )
        .size(u(28.))
        .focus_visible(crate::widgets::a11y::inside)
        .child(crate::widgets::icon(
            if copied { "check" } else { "copy" },
            16.,
            rgb(p.muted),
        ))
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
            let id = copy_id.clone();
            this.update(cx, |r, cx| {
                r.copied = Some(id.clone());
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    this.update(cx, |r, cx| {
                        if r.copied.as_deref() == Some(id.as_str()) {
                            r.copied = None;
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            })
            .ok();
        });
        // a box that scrolls sideways, never wraps
        let mut pre = div()
            .id(ElementId::Name(format!("pre-{id}").into()))
            .px(u(10.))
            .py(t::S_2)
            .overflow_x_scroll()
            .whitespace_nowrap()
            .text_size(t::FS_MD)
            // the pre's own line (15 px × 1.4) is taller than its code's, so it sets the pitch
            .line_height(u(21.));
        let styled = StyledText::new(text)
            .with_highlights(runs)
            .with_font_family_overrides([(all, SharedString::new_static(MONO))]);
        let layout = styled.layout().clone();
        pre = pre.child(match at {
            Some(at) => at.mark(code_seg, 0, layout, styled.into_any_element()),
            None => styled.into_any_element(),
        });
        // the wheel still scrolls the chat
        pre.style().restrict_scroll_to_axis = Some(true);
        div()
            .my(t::S_1)
            .flex()
            .flex_col()
            .rounded(t::R_MD)
            .overflow_hidden()
            .bg(rgb(p.deep))
            .border_1()
            .border_color(rgb(p.well))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .py(u(2.))
                    .pl(u(10.))
                    .pr(u(2.))
                    .border_b_1()
                    .border_color(rgb(p.well))
                    .text_size(t::FS_XS)
                    .text_color(rgb(p.muted))
                    .child(super::chat::select::words(at, lang_seg, lang.to_lowercase()))
                    .child(copy),
            )
            .child(pre)
            .into_any_element()
    }

    fn pictures(&self, pics: &[(Pic, Shown)], only: bool, key: &str, this: &WeakEntity<Self>) -> AnyElement {
        let grid = pics.iter().filter(|(_, s)| !matches!(s, Shown::Gone)).count() > 1;
        let figs = pics
            .iter()
            .enumerate()
            .filter(|(_, (_, s))| !matches!(s, Shown::Gone))
            .map(|(i, (p, s))| {
                let mut fig = div()
                    .flex()
                    .flex_col()
                    .gap(u(2.))
                    .child(self.picture(p, s, grid, (key, i), this));
                if only && !p.gif && !matches!(s, Shown::Off) {
                    fig = fig.child(caption(&p.host));
                }
                if !p.q.is_empty() {
                    fig = fig.child(caption(&p.q));
                }
                fig
            });
        let row = div().mt(t::S_1).flex().flex_wrap().gap(t::S_1).children(figs);
        row.when(grid, |d| d.max_w(u(TILE.0 * 2. + 4.))).into_any_element()
    }

    #[allow(clippy::many_single_char_names)] // pics.ts names: p, s, w, h
    fn picture(&self, p: &Pic, s: &Shown, grid: bool, (key, i): (&str, usize), this: &WeakEntity<Self>) -> AnyElement {
        let id = ElementId::NamedInteger(format!("pic-{key}").into(), i as u64);
        let hint = |w: u32, h: u32| {
            if w > 0 && h > 0 {
                (w as f32, h as f32)
            } else {
                (200., 150.)
            }
        };
        let (src, video, w, h) = match s {
            Shown::Picture { src, video, w, h } => (src, *video, *w, *h),
            Shown::Off => return off(&p.host, grid, id),
            _ => return shimmer(fit_box(hint(p.w, p.h), grid)),
        };
        let Some(Load::Ready(image)) = self.images.get(src) else {
            return shimmer(fit_box(hint(w, h), grid));
        };
        let natural = size_of(image);
        let (bw, bh) = fit_box((natural.width, natural.height), grid);
        let fit = if grid { ObjectFit::Cover } else { ObjectFit::Contain };
        let picture = super::anim::picture(image.clone(), fit, t::R_MD)
            .w(u(bw))
            .h(u(bh))
            .rounded(t::R_MD)
            .bg(rgb(pal().panel));
        let label = if !p.name.is_empty() {
            p.name.clone()
        } else if p.q.is_empty() {
            if p.gif { "GIF".to_string() } else { "Image".to_string() }
        } else {
            format!("GIF: {}", p.q)
        };
        let mut el = div().id(id).role(Role::Image).aria_label(label).child(picture);
        if !video {
            let (this, src, link) = (this.clone(), src.clone(), p.link.clone());
            el = el.cursor_pointer().on_click(move |_, window, cx| {
                this.update(cx, |r, cx| {
                    r.viewer = Some(Viewer::new(src.clone(), link.clone(), window.focused(cx)));
                    window.focus(&r.focus, cx);
                    cx.notify();
                })
                .ok();
                cx.stop_propagation(); // the message's row would take the keys back from the viewer
            });
        }
        el.into_any_element()
    }

    /// The first preview site's link as a card: site colour bar, site, author, title, thumbnail.
    fn card(
        &mut self,
        text: &str,
        previews: &BTreeMap<String, PreviewVm>,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let link = media::preview_link(text)?;
        let Some(got) = previews.get(&link) else {
            self.ask(&link);
            return None;
        };
        let PreviewVm::Card(p) = got else { return None };
        let ((site, color), title) = (media::preview_look(&p.provider)?, p.title.clone()?);
        let thumb = p
            .thumb
            .as_deref()
            .filter(|t| t.starts_with("https://") && !self.images.failed(t));
        if let Some(t) = thumb {
            self.want(t, cx);
        }
        let p_ = pal();
        let site_line = div().text_size(t::FS_XS).text_color(rgb(p_.muted)).child(site);
        let group = SharedString::from(format!("card-{key}"));
        let mut card = div()
            .id(ElementId::Name(format!("card-{key}").into()))
            .group(group.clone())
            .role(Role::Link)
            .aria_label(title.clone())
            .cursor_pointer()
            .mt(t::S_1)
            .flex()
            .flex_col()
            .gap(u(2.))
            .max_w(u(432.))
            .relative()
            .pl(u(16.))
            .pr(t::S_3)
            .pt(t::S_2)
            .pb(u(10.))
            .rounded(t::R_XS)
            .bg(rgb(p_.panel))
            // today's 1 px `--line` box with the site's colour down its left (one colour per box here)
            .border_1()
            .border_color(rgba(p_.line))
            .child(
                div()
                    .absolute()
                    .left(u(-1.))
                    .top(u(-1.))
                    .bottom(u(-1.))
                    .w(u(4.))
                    .rounded_l(t::R_XS)
                    .bg(rgb(color)),
            )
            .child(site_line);
        if let Some(a) = &p.author {
            card = card.child(
                div()
                    .text_size(t::FS_SM)
                    .font_weight(FontWeight::SEMIBOLD)
                    // `.messages a` wins over `.embed`'s own colour today
                    .text_color(rgb(p_.link))
                    .child(a.clone()),
            );
        }
        card = card.child(
            div()
                .text_color(rgb(p_.link))
                .font_weight(FontWeight::SEMIBOLD)
                .group_hover(group, gpui::Styled::underline)
                .child(title),
        );
        if let Some(Load::Ready(image)) = thumb.and_then(|t| self.images.get(t)) {
            let s = size_of(image);
            // `.embed img`: 320 px wide, as tall as that makes it
            let (w, h) = (320., 320. * s.height / s.width.max(1.));
            card = card.child(
                super::anim::picture(image.clone(), ObjectFit::Cover, t::R_XS)
                    .mt(u(6.))
                    .w(u(w))
                    .h(u(h)),
            );
        }
        // `width: fit-content`
        let card = card.on_click(move |_, _, cx| open_link(&link, cx));
        Some(div().flex().child(card).into_any_element())
    }
}

/// Digits of one width (`font-variant-numeric: tabular-nums`).
pub(crate) fn tabular() -> gpui::FontFeatures {
    gpui::FontFeatures::new(gpui::FontFeatureTag::new(*b"tnum").map(|t| (t, 1)))
}

/// A size `natural` scaled to fit the picture's box (never up), or a grid's cell (CSS px).
fn fit_box((w, h): (f32, f32), grid: bool) -> (f32, f32) {
    if grid {
        return TILE;
    }
    let s = (ONE.0 / w).min(ONE.1 / h).min(1.);
    (w * s, h * s)
}

/// How a run looks: the marks around it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // one flag per mark
struct Look {
    bold: bool,
    italic: bool,
    under: bool,
    strike: bool,
    code: bool,
    link: bool,
    /// A mention, and whether it's us.
    mention: Option<bool>,
    /// Inside a spoiler that isn't shown.
    hidden: bool,
    /// Inside one that is: it keeps a faint ground (`.spoiler`).
    spoiler: bool,
}

/// Inline spans flattened to one string with its runs.
/// `Flat::emoji`'s key for a voice channel's speaker icon (not a `:name:`).
const VOICE_ICON: &str = "icon:volume-2";
/// What pads inline code (4 px a side) and a mention (2) under its chip: narrow no-break spaces, 1.9 px each.
const PAD: &str = "\u{202f}\u{202f}";
const MENTION_PAD: &str = "\u{202f}";
/// A room emoji's place in the text: about 1.375 em of spaces no line breaks in. Copying drops them.
const HOLE: &str = "\u{2007}\u{2007}\u{202f}";

#[derive(Default)]
struct Flat {
    text: String,
    runs: Vec<(Range<usize>, HighlightStyle)>,
    mono: Vec<Range<usize>>,
    mentions: Vec<Range<usize>>,
    links: Vec<(Range<usize>, Target)>,
    spoilers: Vec<(Range<usize>, usize)>,
    /// Room emoji drawn as pictures: where in `text` and which (`:name:`).
    emoji: Vec<(usize, String)>,
}

impl Flat {
    fn push(&mut self, s: &str, look: Look) -> Range<usize> {
        if s.is_empty() {
            return self.text.len()..self.text.len();
        }
        let pad = match look {
            Look { code: true, .. } => PAD,
            Look { mention: Some(_), .. } => MENTION_PAD,
            _ => "",
        };
        self.text.push_str(pad);
        let r = self.text.len()..self.text.len() + s.len();
        self.text.push_str(s);
        if look != Look::default() {
            self.runs.push((r.clone(), style_of(look)));
        }
        if look.code {
            self.mono.push(r.clone());
        } else if look.mention.is_some() {
            self.mentions.push(r.clone());
        }
        self.text.push_str(pad);
        r
    }
}

/// Links outside hidden spoilers: a click that reveals one must not also open what it hides (GPUI calls every range
/// the click is in).
fn visible_links(links: Vec<(Range<usize>, Target)>, hidden: &[(Range<usize>, usize)]) -> Vec<(Range<usize>, Target)> {
    links
        .into_iter()
        .filter(|(r, _)| !hidden.iter().any(|(h, _)| h.start < r.end && r.start < h.end))
        .collect()
}

/// Opens a link: a web page in the browser; a `pf:` one in this room (its channel, the message flashed, or its voice
/// channel joined).
fn follow(to: &Target, shell: Option<WeakEntity<Shell>>, window: &mut Window, cx: &mut App) {
    match to {
        Target::Web(url) => open_link(url, cx),
        Target::Message(c, id) => {
            if let Some(s) = shell {
                let (c, id) = (c.clone(), MsgId(u32::try_from(*id).unwrap_or(u32::MAX)));
                s.update(cx, |s, cx| s.open_message_link(&c, &id, cx)).ok();
            }
        }
        Target::Channel(c) => {
            if let Some(s) = shell {
                let c = c.clone();
                s.update(cx, |s, cx| {
                    s.open_channel_link(&c, cx);
                })
                .ok();
            }
        }
        Target::Voice(c) => {
            if let Some(s) = shell {
                s.update(cx, |s, cx| s.voice_link_clicked(c, window, cx)).ok();
            }
        }
        Target::Song(id, bar) => {
            if let Some(s) = shell {
                let id = id.clone();
                let bar = *bar;
                s.update(cx, |s, cx| s.open_song_link(&id, bar, window, cx)).ok();
            }
        }
    }
}

fn style_of(l: Look) -> HighlightStyle {
    let line = || {
        Some(UnderlineStyle {
            thickness: px(1.),
            color: None,
            wavy: false,
        })
    };
    let mut s = HighlightStyle {
        font_weight: l.bold.then_some(FontWeight::BOLD),
        font_style: l.italic.then_some(FontStyle::Italic),
        underline: if l.under || l.link { line() } else { None },
        strikethrough: l.strike.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: None,
        }),
        ..HighlightStyle::default()
    };
    if l.spoiler {
        s.background_color = Some(rgba(pal().line).into());
    }
    if l.code {
        s.background_color = Some(rgb(pal().deep).into());
    }
    if l.link {
        s.color = Some(rgb(pal().link).into());
    }
    if l.mention.is_some() {
        let p = pal();
        s.color = Some(rgb(if p.light() { p.accent_text } else { p.mention_text }).into());
        s.font_weight = Some(FontWeight::SEMIBOLD);
        s.background_color = Some(rgba(0x5865_f24d).into());
    }
    if l.hidden {
        let bar = rgb(pal().secondary);
        // the letters in the bar's own colour (a clear colour would leave them as they were)
        s.color = Some(bar.into());
        s.background_color = Some(bar.into());
        s.underline = None;
    }
    s
}

/// What flattening reads besides the spans: shown spoilers, the chat (a message link's quote), the room's emoji.
struct Env<'a> {
    shown: &'a dyn Fn(usize) -> bool,
    chat: &'a ChatVm,
    emoji: &'a dyn Fn(&str) -> bool,
}

/// chat-format.ts `msgLink`'s words: `# general › Ann: the text`, or "a message" when it isn't loaded.
fn message_quote(chat: &ChatVm, c: &str, id: u64) -> String {
    let m = chat.channels.iter().find(|x| x.name == c).and_then(|x| {
        x.messages
            .iter()
            .find(|m| m.id.as_ref().is_some_and(|i| u64::from(i.0) == id))
    });
    let quote = m.map_or_else(
        || "a message".to_string(),
        |m| {
            let t: String = pf_core::chat::tools::quote_text(&m.text).chars().take(60).collect();
            format!("{}: {t}", m.name)
        },
    );
    format!("# {c} › {quote}")
}

fn flatten(spans: &[Span], look: Look, f: &mut Flat, spoilers: &mut usize, env: &Env<'_>) {
    for s in spans {
        match s {
            Span::Text(t) => {
                f.push(t, look);
            }
            Span::Bold(v) => flatten(v, Look { bold: true, ..look }, f, spoilers, env),
            Span::Italic(v) => flatten(v, Look { italic: true, ..look }, f, spoilers, env),
            Span::Underline(v) => flatten(v, Look { under: true, ..look }, f, spoilers, env),
            Span::Strike(v) => flatten(v, Look { strike: true, ..look }, f, spoilers, env),
            Span::Spoiler(v) => {
                let i = *spoilers;
                *spoilers += 1;
                let start = f.text.len();
                flatten(
                    v,
                    Look {
                        hidden: look.hidden || !(env.shown)(i),
                        spoiler: true,
                        ..look
                    },
                    f,
                    spoilers,
                    env,
                );
                f.spoilers.push((start..f.text.len(), i));
            }
            Span::Code(c) | Span::CodeBlock { code: c, .. } => {
                f.push(c, Look { code: true, ..look });
            }
            Span::Link { url, text } => {
                let r = f.push(text, Look { link: true, ..look });
                f.links.push((r, Target::Web(url.clone())));
            }
            Span::Mention { name, me } => {
                f.push(
                    &format!("@{name}"),
                    Look {
                        mention: Some(*me),
                        ..look
                    },
                );
            }
            Span::Message { channel, id } => {
                let r = f.push(&message_quote(env.chat, channel, *id), Look { link: true, ..look });
                f.links.push((r, Target::Message(channel.clone(), *id)));
            }
            Span::Channel { name, voice: false } => {
                let r = f.push(&format!("# {name}"), Look { link: true, ..look });
                f.links.push((r, Target::Channel(name.clone())));
            }
            Span::Channel { name, voice: true } => {
                f.emoji.push((f.text.len(), VOICE_ICON.into())); // drawn as a Lucide icon
                f.text.push_str(HOLE);
                let r = f.push(&pf_core::people::voice_title(name), Look { link: true, ..look });
                f.links.push((r, Target::Voice(name.clone())));
            }
            Span::Emoji(name) if !look.hidden && (env.emoji)(name) => {
                f.emoji.push((f.text.len(), format!(":{name}:")));
                f.text.push_str(HOLE);
            }
            // an unknown :name: and a jam song's link (the jam room's, #1000): the text as written
            Span::Jam { song, bar } => {
                let r = f.push(&format!("♫ Open at bar {bar}"), Look { link: true, ..look });
                f.links.push((r, Target::Song(song.clone(), *bar)));
            }
            // an unknown :name: as written
            other => {
                f.push(&other.plain(), look);
            }
        }
    }
}

/// The viewer over the window, when a picture is open.
pub(crate) fn viewer_overlay(rich: &Entity<Rich>, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let weak = rich.downgrade();
    rich.update(cx, |r, cx| super::viewer::overlay(r, &weak, window, cx))
}

impl Shell {
    /// A `pf:<channel>/<id>` link: its channel opens and the message is selected (or a notice says it isn't loaded).
    pub(super) fn open_message_link(&mut self, c: &str, id: &MsgId, cx: &mut Context<Self>) {
        if self.open_channel_link(c, cx) {
            self.jump_to(id, cx);
        }
    }

    /// A `jam:<song>@<bar>` link (Share this spot): the jam room opens that song at the bar.
    pub(super) fn open_song_link(&mut self, id: &str, bar: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.phone.went();
        let id = id.to_owned();
        self.jam.update(cx, |j, cx| j.open_at(&id, bar, cx));
        if !self.front_jam_window(cx) {
            self.pane = super::Pane::Jam;
            window.focus(&gpui::Focusable::focus_handle(&self.jam, cx), cx);
        }
        cx.notify();
    }

    /// A `pf:<name>` link opens that channel; false (with a notice) when the room has none.
    pub(super) fn open_channel_link(&mut self, c: &str, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.chat.channels.iter().position(|x| x.name == c) else {
            self.notice = Some(format!("There's no #{c} in this room."));
            cx.notify();
            return false;
        };
        // the same channel under a conversation or the jam room still has to be shown
        if i != self.channel || !self.channel_shown() {
            self.show_channel(i, cx);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    fn flat_of(text: &str, shown: &dyn Fn(usize) -> bool) -> Flat {
        let blocks = pf_core::chat::format(
            text,
            Names {
                me: "me",
                members: &["Ann"],
            },
        );
        let Block::Para(spans) = &blocks[0] else {
            panic!("{blocks:?}")
        };
        let chat = ChatVm {
            emoji: vec![pf_proto::Emoji {
                name: "blob".into(),
                pic: "data:image/png;base64,AA".into(),
            }],
            ..ChatVm::default()
        };
        let env = Env {
            shown,
            chat: &chat,
            emoji: &|k: &str| k == "blob",
        };
        let mut f = Flat::default();
        flatten(spans, Look::default(), &mut f, &mut 0, &env);
        f
    }

    #[test]
    fn pf_links_quote_and_room_emoji_leave_a_hole() {
        let f = flat_of("see pf:general/7 and pf:random :blob: :nope: ok", &|_| false);
        assert_eq!(
            f.text,
            format!("see # general › a message and # random {HOLE} :nope: ok"),
            "a hole for the picture, in the flow"
        );
        assert_eq!(f.links[0].1, Target::Message("general".into(), 7));
        assert_eq!(f.links[1].1, Target::Channel("random".into()));
        let at = f.text.find(HOLE).unwrap();
        assert_eq!(f.emoji, vec![(at, ":blob:".to_string())]);
        let v = flat_of("join pf:voice:band_room", &|_| false);
        assert_eq!(v.text, format!("join {HOLE}Band room"));
        assert_eq!(v.emoji, vec![(5, VOICE_ICON.to_string())], "the speaker is an icon");
        assert_eq!(
            v.links,
            vec![(5 + HOLE.len()..v.text.len(), Target::Voice("band_room".into()))],
            "a voice link joins"
        );
    }

    #[test]
    fn a_hidden_spoiler_hides_its_links_and_emoji() {
        let f = flat_of("||https://x.io :blob:|| https://y.io", &|_| false);
        assert!(f.emoji.is_empty(), "no picture through the bar");
        let hidden: Vec<_> = f.spoilers.clone();
        let links = visible_links(f.links, &hidden);
        assert_eq!(
            links.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>(),
            [Target::Web("https://y.io".into())]
        );
    }

    #[test]
    fn runs_cover_the_marks_and_links_are_clickable() {
        let f = flat_of("a **b** `c` [site](https://x.io) @Ann", &|_| false);
        assert_eq!(
            f.text,
            "a b \u{202f}\u{202f}c\u{202f}\u{202f} site \u{202f}@Ann\u{202f}"
        );
        assert_eq!(f.links, vec![(18..22, Target::Web("https://x.io".into()))]);
        assert_eq!(f.mono, vec![10..11]);
        let bold = f.runs.iter().find(|(r, _)| *r == (2..3)).unwrap();
        assert_eq!(bold.1.font_weight, Some(FontWeight::BOLD));
        assert!(
            f.runs
                .iter()
                .any(|(r, s)| *r == (26..30) && s.background_color.is_some()),
            "a mention chip"
        );
        // runs never overlap and are in order (GPUI's highlights need that)
        assert!(f.runs.windows(2).all(|w| w[0].0.end <= w[1].0.start));
    }

    #[test]
    fn a_spoiler_is_a_bar_until_shown() {
        let hidden = flat_of("x ||secret|| y", &|_| false);
        assert_eq!(hidden.spoilers, vec![(2..8, 0)]);
        let s = &hidden.runs.iter().find(|(r, _)| *r == (2..8)).unwrap().1;
        assert_eq!(s.color, s.background_color);
        let shown = flat_of("x ||secret|| y", &|_| true);
        let s = &shown.runs.iter().find(|(r, _)| *r == (2..8)).unwrap().1;
        assert!(
            s.color.is_none() && s.background_color.is_some(),
            "shown: plain text on a faint ground"
        );
    }

    #[test]
    fn pictures_fit_their_box_never_upscaled() {
        assert_eq!(fit_box((640., 300.), false), (320., 150.));
        assert_eq!(fit_box((100., 50.), false), (100., 50.));
        assert_eq!(fit_box((10., 1000.), true), TILE);
    }
}

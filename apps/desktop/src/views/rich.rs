//! A message's body as the room draws it: the markdown (`pf_core::chat::format`) as styled text runs (never markup),
//! code blocks coloured by `highlight` with Copy, spoilers hidden until clicked, the pictures and GIFs its links show
//! (`pf_core::chat::media`), and a link's preview card. Links open in the browser, and only http(s) ones.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClipboardItem, Context, ElementId, Entity, FocusHandle, FontStyle, FontWeight, HighlightStyle,
    InteractiveElement, InteractiveText, IntoElement, ObjectFit, ParentElement, Role, SharedString,
    StatefulInteractiveElement, StrikethroughStyle, Styled, StyledImage, StyledText, UnderlineStyle, WeakEntity,
    Window, div, img, px, rgb, rgba,
};
use pf_core::chat::highlight;
use pf_core::chat::media::{self, Pic, Shown};
use pf_core::chat::{Block, Names, Span};
use pf_core::{ChatVm, Command, MessageVm, PreviewVm};
use pf_proto::MsgId;
use tokio::sync::mpsc;

use super::Shell;
use super::viewer::Viewer;
use crate::images::{Images, Load, size_of};
use crate::palette::pal;

/// A picture alone fits in this box; 2+ make a grid of squares.
const ONE: (f32, f32) = (400., 300.);
const TILE: f32 = 180.;

#[cfg(target_os = "macos")]
const MONO: &str = "Menlo";
#[cfg(not(target_os = "macos"))]
const MONO: &str = "Consolas";

/// What a message body needs besides the message: the chat (link previews, room emoji, quoted messages) and who an
/// `@` can name.
pub(crate) struct BodyCtx<'a> {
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

    /// A room emoji's picture at `size` px, loading it first; `None` while it loads or when the room has no such one.
    pub(crate) fn emoji(
        &mut self,
        key: &str,
        emoji: &[pf_proto::Emoji],
        size: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let name = key.strip_prefix(':')?.strip_suffix(':')?;
        let e = emoji.iter().find(|e| e.name == name)?;
        // a picture from other people: only an image data: URL, never a link we'd fetch
        if !e.pic.starts_with("data:image/") {
            return None;
        }
        self.want(&e.pic, cx);
        let Some(Load::Ready(image)) = self.images.get(&e.pic) else {
            return None;
        };
        Some(
            img(gpui::ImageSource::Render(image.clone()))
                .w(px(size))
                .h(px(size))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
        )
    }

    /// A picture from a link (a GIF result's preview) in a `w` x `h` px box, loading it first; `None` while it loads.
    pub(crate) fn thumb(&mut self, src: &str, w: f32, h: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.want(src, cx);
        let Some(Load::Ready(image)) = self.images.get(src) else {
            return None;
        };
        Some(
            img(gpui::ImageSource::Render(image.clone()))
                .w(px(w))
                .h(px(h))
                .object_fit(ObjectFit::Cover)
                .rounded_md()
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

impl Rich {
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
        // a file's card says its 📎 line and a poll's card its question (their own rows draw them)
        let has_card = m.file.is_some() || m.poll.is_some() || (m.riff.is_some() && !m.edited);
        let mut col = div().flex().flex_col().gap_1().min_w(px(0.));
        if !has_card && (!only || back) {
            let blocks = pf_core::chat::format(&m.text, ctx.names);
            let mut n = Counter::default();
            col = col.children(blocks.iter().map(|b| self.block(b, &m.key, &mut n, ctx.chat, this, cx)));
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
        chat: &ChatVm,
        this: &WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match b {
            Block::Para(spans) => self.text(spans, key, n, chat, this, cx),
            Block::Heading(level, spans) => {
                let size = match level {
                    1 => 20.,
                    2 => 17.,
                    _ => 15.,
                };
                div()
                    .text_size(px(size))
                    .font_weight(FontWeight::BOLD)
                    .child(self.text(spans, key, n, chat, this, cx))
                    .into_any_element()
            }
            Block::Quote(inner) => {
                let rows: Vec<AnyElement> = inner.iter().map(|b| self.block(b, key, n, chat, this, cx)).collect();
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_l_4()
                    .border_color(rgb(pal().row))
                    .pl_2()
                    .children(rows)
                    .into_any_element()
            }
            Block::List { start, items } => {
                let mut rows = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    let mark = start.map_or_else(|| "•".to_string(), |s| format!("{}.", u64::from(s) + i as u64));
                    rows.push(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().min_w(gpui::rems(1.)).text_color(rgb(pal().muted)).child(mark))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(self.text(item, key, n, chat, this, cx)),
                            ),
                    );
                }
                div().flex().flex_col().children(rows).into_any_element()
            }
            Block::Code { lang, code } => self.code_block(lang, code, key, n, this),
        }
    }

    /// Inline spans as text: styled runs, monospace code, clickable links and spoilers; a room emoji's picture
    /// splits the text around it.
    fn text(
        &mut self,
        spans: &[Span],
        key: &str,
        n: &mut Counter,
        chat: &ChatVm,
        this: &WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        flatten(spans, Look::default(), &mut f, &mut n.spoilers, &env);
        let hidden: Vec<(Range<usize>, usize)> = f.spoilers.iter().filter(|(_, i)| !shown(*i)).cloned().collect();
        if f.emoji.is_empty() {
            return Self::piece(f, hidden, key, n, this);
        }
        // the text between pictures, each piece its own text element
        let mut cuts: Vec<(usize, Option<String>)> = f.emoji.iter().map(|(at, k)| (*at, Some(k.clone()))).collect();
        cuts.push((f.text.len(), None));
        let (mut from, mut row) = (0, Vec::new());
        for (at, emoji) in cuts {
            if at > from {
                let part = f.slice(from..at);
                let hid = shift(&hidden, from..at);
                row.push(Self::piece(part, hid, key, n, this));
            }
            if let Some(k) = emoji {
                row.push(if k == VOICE_ICON {
                    crate::widgets::icon("volume-2", 14., gpui::rgb(super::pal().muted))
                        .mr_1()
                        .into_any_element()
                } else {
                    self.emoji(&k, &chat.emoji, 22., cx)
                        .unwrap_or_else(|| div().child(k).into_any_element())
                });
            }
            from = at;
        }
        div().flex().flex_wrap().items_center().children(row).into_any_element()
    }

    /// One text element of flattened spans: its links and hidden spoilers are clickable.
    fn piece(
        f: Flat,
        hidden: Vec<(Range<usize>, usize)>,
        key: &str,
        n: &mut Counter,
        this: &WeakEntity<Self>,
    ) -> AnyElement {
        let text_id = n.next_text();
        let styled = StyledText::new(f.text.clone())
            .with_highlights(f.runs)
            .with_font_family_overrides(f.mono.into_iter().map(|r| (r, SharedString::new_static(MONO))));
        let links = visible_links(f.links, &hidden);
        let mut ranges: Vec<Range<usize>> = links.iter().map(|(r, _)| r.clone()).collect();
        ranges.extend(hidden.iter().map(|(r, _)| r.clone()));
        let (this, key) = (this.clone(), key.to_string());
        InteractiveText::new(ElementId::NamedInteger(format!("md-{key}").into(), text_id), styled)
            .on_click(ranges, move |i, window, cx| {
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
            .into_any_element()
    }

    fn code_block(&self, lang: &str, code: &str, key: &str, n: &mut Counter, this: &WeakEntity<Self>) -> AnyElement {
        let id = format!("{key}#{}", n.next_text());
        let mut text = String::new();
        let mut runs = vec![];
        for (class, t) in highlight::tokens(code, Some(lang)) {
            let r = text.len()..text.len() + t.len();
            text.push_str(&t);
            if let Some(style) = class.and_then(token_style) {
                runs.push((r, style));
            }
        }
        let all = 0..text.len();
        let copied = self.copied.as_deref() == Some(id.as_str());
        let (this, code, copy_id) = (this.clone(), code.to_string(), id.clone());
        let copy = div()
            .id(ElementId::Name(format!("copy-{id}").into()))
            .role(Role::Button)
            .aria_label(if copied { "Copied" } else { "Copy code" })
            .focusable()
            .tab_stop(true)
            .px_1()
            .text_color(rgb(pal().muted))
            .cursor_pointer()
            .child(if copied { "Copied" } else { "Copy" })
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
        div()
            .flex()
            .flex_col()
            .rounded_md()
            .bg(rgb(pal().deep))
            .border_1()
            .border_color(rgb(pal().row))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px_2()
                    .pt_1()
                    .text_size(gpui::rems(12. / 16.))
                    .child(div().text_color(rgb(pal().muted)).child(lang.to_lowercase()))
                    .child(copy),
            )
            .child(
                div().px_2().pb_2().child(
                    StyledText::new(text)
                        .with_highlights(runs)
                        .with_font_family_overrides([(all, SharedString::new_static(MONO))]),
                ),
            )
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
                    .gap_0p5()
                    .child(self.picture(p, s, grid, (key, i), this));
                if only && !p.gif && !matches!(s, Shown::Off) {
                    fig = fig.child(caption(&p.host));
                }
                if !p.q.is_empty() {
                    fig = fig.child(caption(&p.q));
                }
                fig
            });
        div().flex().flex_wrap().gap_1().children(figs).into_any_element()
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
        let picture = img(gpui::ImageSource::Render(image.clone()))
            .w(px(bw))
            .h(px(bh))
            .object_fit(if grid { ObjectFit::Cover } else { ObjectFit::Contain })
            .rounded_md();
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
        let mut card = div()
            .id(ElementId::Name(format!("card-{key}").into()))
            .role(Role::Link)
            .aria_label(title.clone())
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap_1()
            .max_w(gpui::rems(432. / 16.))
            .p_2()
            .rounded_md()
            .bg(rgb(pal().deep))
            .border_l_4()
            .border_color(rgb(color))
            .child(
                div()
                    .text_size(gpui::rems(12. / 16.))
                    .text_color(rgb(pal().muted))
                    .child(site),
            );
        if let Some(a) = &p.author {
            card = card.child(div().text_size(gpui::rems(12. / 16.)).child(a.clone()));
        }
        card = card.child(
            div()
                .text_color(rgb(pal().accent))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        );
        if let Some(Load::Ready(image)) = thumb.and_then(|t| self.images.get(t)) {
            let s = size_of(image);
            let (w, h) = fit_box((s.width, s.height), false);
            card = card.child(
                img(gpui::ImageSource::Render(image.clone()))
                    .w(px(w))
                    .h(px(h))
                    .rounded_md(),
            );
        }
        Some(card.on_click(move |_, _, cx| open_link(&link, cx)).into_any_element())
    }
}

/// Per message: which text element and which spoiler this is (their ids and the revealed set count on them).
#[derive(Default)]
struct Counter {
    texts: u64,
    spoilers: usize,
}

impl Counter {
    fn next_text(&mut self) -> u64 {
        self.texts += 1;
        self.texts
    }
}

/// A size `natural` scaled to fit the picture's box (never up), or a grid's square.
fn fit_box((w, h): (f32, f32), grid: bool) -> (f32, f32) {
    if grid {
        return (TILE, TILE);
    }
    let s = (ONE.0 / w).min(ONE.1 / h).min(1.);
    (w * s, h * s)
}

fn shimmer((w, h): (f32, f32)) -> AnyElement {
    div()
        .w(px(w))
        .h(px(h))
        .rounded_md()
        .bg(rgba(0xffff_ff10))
        .into_any_element()
}

/// A picture that didn't load: the image-off mark and its site.
fn off(host: &str, grid: bool, id: ElementId) -> AnyElement {
    let (w, h) = if grid { (TILE, TILE) } else { (200., 80.) };
    let site = if host.is_empty() {
        "Couldn't load".to_string()
    } else {
        host.to_string()
    };
    div()
        .id(id)
        .w(px(w))
        .h(px(h))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(pal().row))
        .text_color(rgb(pal().muted))
        .role(Role::Image)
        .aria_label("The picture didn't load")
        .child(crate::widgets::icon("ban", 20., rgb(pal().muted)))
        .child(div().text_size(gpui::rems(12. / 16.)).child(site))
        .into_any_element()
}

fn caption(s: &str) -> AnyElement {
    div()
        .text_size(gpui::rems(12. / 16.))
        .text_color(rgb(pal().muted))
        .child(s.to_string())
        .into_any_element()
}

/// highlight.rs's classes, today's dark colours (style.css `.tok-*`).
fn token_style(class: &str) -> Option<HighlightStyle> {
    let (c, italic) = match class {
        "keyword" => (0x00ff_7b72, false),
        "string" => (0x00a5_d6ff, false),
        "number" | "meta" => (0x0079_c0ff, false),
        "comment" => (0x008b_949e, true),
        "fn" => (0x00d2_a8ff, false),
        "type" => (0x00ff_a657, false),
        "attr" | "add" => (0x007e_e787, false),
        "del" => (0x00ff_a198, false),
        _ => return None,
    };
    Some(HighlightStyle {
        color: Some(rgb(c).into()),
        font_style: italic.then_some(FontStyle::Italic),
        ..HighlightStyle::default()
    })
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
}

/// Inline spans flattened to one string with its runs.
/// `Flat::emoji`'s key for a voice channel's speaker icon (not a `:name:`).
const VOICE_ICON: &str = "icon:volume-2";

#[derive(Default)]
struct Flat {
    text: String,
    runs: Vec<(Range<usize>, HighlightStyle)>,
    mono: Vec<Range<usize>>,
    links: Vec<(Range<usize>, Target)>,
    spoilers: Vec<(Range<usize>, usize)>,
    /// Room emoji drawn as pictures: where in `text` and which (`:name:`).
    emoji: Vec<(usize, String)>,
}

impl Flat {
    fn push(&mut self, s: &str, look: Look) -> Range<usize> {
        let r = self.text.len()..self.text.len() + s.len();
        if s.is_empty() {
            return r;
        }
        self.text.push_str(s);
        if look != Look::default() {
            self.runs.push((r.clone(), style_of(look)));
        }
        if look.code {
            self.mono.push(r.clone());
        }
        r
    }

    /// The part of the text in `r`, its runs and links cut to it and moved to start at 0.
    fn slice(&self, r: Range<usize>) -> Flat {
        let cut = |x: &Range<usize>| {
            let (a, b) = (x.start.max(r.start), x.end.min(r.end));
            (a < b).then(|| a - r.start..b - r.start)
        };
        Flat {
            text: self.text[r.clone()].to_string(),
            runs: self.runs.iter().filter_map(|(x, s)| Some((cut(x)?, *s))).collect(),
            mono: self.mono.iter().filter_map(cut).collect(),
            links: self
                .links
                .iter()
                .filter_map(|(x, t)| Some((cut(x)?, t.clone())))
                .collect(),
            spoilers: Vec::new(),
            emoji: Vec::new(),
        }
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

/// Spoilers inside `r`, moved to start at 0.
fn shift(hidden: &[(Range<usize>, usize)], r: Range<usize>) -> Vec<(Range<usize>, usize)> {
    hidden
        .iter()
        .filter_map(|(x, i)| {
            let (a, b) = (x.start.max(r.start), x.end.min(r.end));
            (a < b).then(|| (a - r.start..b - r.start, *i))
        })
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
    if l.code {
        s.background_color = Some(rgb(pal().deep).into());
    }
    if l.link {
        s.color = Some(rgb(pal().accent).into());
    }
    if let Some(me) = l.mention {
        s.color = Some(rgb(if me { pal().focus } else { pal().accent }).into());
        s.background_color = Some(rgba(if me { 0xf9e2_af30 } else { 0x89b4_fa30 }).into());
    }
    if l.hidden {
        // the same colour on both: a solid bar until it's clicked
        s.color = Some(rgb(pal().row).into());
        s.background_color = Some(rgb(pal().row).into());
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
                let r = f.push(&pf_core::people::voice_title(name), Look { link: true, ..look });
                f.links.push((r, Target::Voice(name.clone())));
            }
            Span::Emoji(name) if !look.hidden && (env.emoji)(name) => {
                f.emoji.push((f.text.len(), format!(":{name}:")));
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
    rich.update(cx, |r, _| super::viewer::overlay(r, &weak, window))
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
    fn pf_links_quote_and_room_emoji_split_the_text() {
        let f = flat_of("see pf:general/7 and pf:random :blob: :nope: ok", &|_| false);
        assert_eq!(f.text, "see # general › a message and # random  :nope: ok");
        assert_eq!(f.links[0].1, Target::Message("general".into(), 7));
        assert_eq!(f.links[1].1, Target::Channel("random".into()));
        let at = f.text.find(" :nope:").unwrap();
        assert_eq!(f.emoji, vec![(at, ":blob:".to_string())]);
        let tail = f.slice(at..f.text.len());
        assert_eq!(tail.text, " :nope: ok");
        assert!(tail.links.is_empty() && tail.runs.is_empty());
        let head = f.slice(0..at);
        assert_eq!(head.links.len(), 2, "both links before the picture");
        assert_eq!(shift(&[(2..8, 0)], 4..10), vec![(0..4, 0)]);
        let v = flat_of("join pf:voice:band_room", &|_| false);
        assert_eq!(v.text, "join Band room");
        assert_eq!(v.emoji, vec![(5, VOICE_ICON.to_string())], "the speaker is an icon");
        assert_eq!(
            v.links,
            vec![(5..v.text.len(), Target::Voice("band_room".into()))],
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
        assert_eq!(f.text, "a b c site @Ann");
        assert_eq!(f.links, vec![(6..10, Target::Web("https://x.io".into()))]);
        assert_eq!(f.mono, vec![4..5]);
        let bold = f.runs.iter().find(|(r, _)| *r == (2..3)).unwrap();
        assert_eq!(bold.1.font_weight, Some(FontWeight::BOLD));
        assert!(
            f.runs
                .iter()
                .any(|(r, s)| *r == (11..15) && s.background_color.is_some()),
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
        assert!(shown.runs.iter().all(|(r, _)| *r != (2..8)), "shown: plain text");
    }

    #[test]
    fn pictures_fit_their_box_never_upscaled() {
        assert_eq!(fit_box((800., 300.), false), (400., 150.));
        assert_eq!(fit_box((100., 50.), false), (100., 50.));
        assert_eq!(fit_box((10., 1000.), true), (TILE, TILE));
    }
}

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
use pf_core::chat::media::{self, Pic, Shown};
use pf_core::chat::{Block, Names, Span};
use pf_core::helpers::highlight;
use pf_core::{Command, MessageVm, PreviewVm};
use tokio::sync::mpsc;

use super::viewer::Viewer;
use crate::images::{Images, Load, size_of};

const ACCENT: u32 = 0x0089_b4fa;
const MUTED: u32 = 0x00a6_adc8;
const CODE_BG: u32 = 0x0018_1825;
const LINE: u32 = 0x0045_475a;
const SPOILER: u32 = 0x0045_475a;
/// A picture alone fits in this box; 2+ make a grid of squares.
const ONE: (f32, f32) = (400., 300.);
const TILE: f32 = 180.;

#[cfg(target_os = "macos")]
const MONO: &str = "Menlo";
#[cfg(not(target_os = "macos"))]
const MONO: &str = "Consolas";

/// What a message body needs besides the message: the room's link previews and who an `@` can name.
pub(crate) struct BodyCtx<'a> {
    pub previews: &'a BTreeMap<String, PreviewVm>,
    pub names: Names<'a>,
}

/// The state message bodies share: loaded pictures, shown spoilers, asked links, a Copy that just copied, the viewer.
pub(crate) struct Rich {
    pub(crate) images: Images,
    revealed: HashSet<(String, usize)>,
    asked: HashSet<String>,
    copied: Option<String>,
    pub(crate) viewer: Option<Viewer>,
    pub(crate) focus: FocusHandle,
    commands: mpsc::UnboundedSender<Command>,
}

impl Rich {
    pub(crate) fn new(commands: mpsc::UnboundedSender<Command>, cx: &mut Context<Self>) -> Self {
        Self {
            images: Images::default(),
            revealed: HashSet::new(),
            asked: HashSet::new(),
            copied: None,
            viewer: None,
            focus: cx.focus_handle(),
            commands,
        }
    }

    /// Asks the room server once per link (a GIF page's GIF, a preview card); the Store keeps the answer.
    fn ask(&mut self, link: &str) {
        if self.asked.insert(link.to_string()) {
            let _ = self.commands.send(Command::Preview { url: link.to_string() }); // closed only at quit
        }
    }

    fn want(&mut self, src: &str, cx: &mut Context<Self>) {
        self.images.want(src, cx, |r: &mut Self| &mut r.images);
    }
}

/// Opens `url` in the browser, only an http(s) one (never a `file:` or app link from a message).
pub(crate) fn open_link(url: &str, cx: &App) {
    let low = url.to_ascii_lowercase();
    if low.starts_with("https://") || low.starts_with("http://") {
        cx.open_url(url);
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
        let pics: Vec<(Pic, Shown)> = media::pics_of(&m.text, m.image.as_ref())
            .into_iter()
            .map(|p| {
                let s = media::shown(&p, ctx.previews.get(&p.link), |s| self.images.failed(s));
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
        let has_card = m.file.is_some() || m.poll.is_some();
        let mut col = div().flex().flex_col().gap_1().min_w(px(0.));
        if !has_card && (!only || back) {
            let blocks = pf_core::chat::format(&m.text, ctx.names);
            let mut n = Counter::default();
            col = col.children(blocks.iter().map(|b| self.block(b, &m.key, &mut n, this)));
        }
        if pics.iter().any(|(_, s)| !matches!(s, Shown::Gone)) {
            col = col.child(self.pictures(&pics, only, &m.key, this));
        }
        if let Some(card) = self.card(&m.text, ctx.previews, &m.key, cx) {
            col = col.child(card);
        }
        col.into_any_element()
    }

    fn block(&self, b: &Block, key: &str, n: &mut Counter, this: &WeakEntity<Self>) -> AnyElement {
        match b {
            Block::Para(spans) => self.text(spans, key, n, this),
            Block::Heading(level, spans) => {
                let size = match level {
                    1 => 20.,
                    2 => 17.,
                    _ => 15.,
                };
                div()
                    .text_size(px(size))
                    .font_weight(FontWeight::BOLD)
                    .child(self.text(spans, key, n, this))
                    .into_any_element()
            }
            Block::Quote(inner) => div()
                .flex()
                .flex_col()
                .gap_1()
                .border_l_4()
                .border_color(rgb(LINE))
                .pl_2()
                .children(inner.iter().map(|b| self.block(b, key, n, this)))
                .into_any_element(),
            Block::List { start, items } => div()
                .flex()
                .flex_col()
                .children(items.iter().enumerate().map(|(i, item)| {
                    let mark = start.map_or_else(|| "•".to_string(), |s| format!("{}.", u64::from(s) + i as u64));
                    div()
                        .flex()
                        .gap_2()
                        .child(div().min_w(px(16.)).text_color(rgb(MUTED)).child(mark))
                        .child(div().flex_1().min_w(px(0.)).child(self.text(item, key, n, this)))
                }))
                .into_any_element(),
            Block::Code { lang, code } => self.code_block(lang, code, key, n, this),
        }
    }

    /// Inline spans as one text element: styled runs, monospace code, clickable links and spoilers.
    fn text(&self, spans: &[Span], key: &str, n: &mut Counter, this: &WeakEntity<Self>) -> AnyElement {
        let mut f = Flat::default();
        let shown = |i: usize| self.revealed.contains(&(key.to_string(), i));
        flatten(spans, Look::default(), &mut f, &mut n.spoilers, &shown);
        let text_id = n.next_text();
        let styled = StyledText::new(f.text.clone())
            .with_highlights(f.runs)
            .with_font_family_overrides(f.mono.into_iter().map(|r| (r, SharedString::new_static(MONO))));
        let hidden: Vec<(Range<usize>, usize)> = f.spoilers.into_iter().filter(|(_, i)| !shown(*i)).collect();
        let links = f.links;
        let mut ranges: Vec<Range<usize>> = links.iter().map(|(r, _)| r.clone()).collect();
        ranges.extend(hidden.iter().map(|(r, _)| r.clone()));
        let (this, key) = (this.clone(), key.to_string());
        InteractiveText::new(ElementId::NamedInteger(format!("md-{key}").into(), text_id), styled)
            .on_click(ranges, move |i, _, cx| {
                if let Some((_, url)) = links.get(i) {
                    open_link(url, cx);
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
            .text_color(rgb(MUTED))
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
            .bg(rgb(CODE_BG))
            .border_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px_2()
                    .pt_1()
                    .text_size(px(12.))
                    .child(div().text_color(rgb(MUTED)).child(lang.to_lowercase()))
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
        let label = if p.q.is_empty() {
            if p.gif { "GIF".to_string() } else { "Image".to_string() }
        } else {
            format!("GIF: {}", p.q)
        };
        let mut el = div().id(id).role(Role::Image).aria_label(label).child(picture);
        if !video {
            let (this, src, link) = (this.clone(), src.clone(), p.link.clone());
            el = el.cursor_pointer().on_click(move |_, window, cx| {
                this.update(cx, |r, cx| {
                    r.viewer = Some(Viewer::new(src.clone(), link.clone()));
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
            .max_w(px(432.))
            .p_2()
            .rounded_md()
            .bg(rgb(CODE_BG))
            .border_l_4()
            .border_color(rgb(color))
            .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(site));
        if let Some(a) = &p.author {
            card = card.child(div().text_size(px(12.)).child(a.clone()));
        }
        card = card.child(
            div()
                .text_color(rgb(ACCENT))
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
        .border_color(rgb(LINE))
        .text_color(rgb(MUTED))
        .role(Role::Image)
        .aria_label("The picture didn't load")
        .child("⊘")
        .child(div().text_size(px(12.)).child(site))
        .into_any_element()
}

fn caption(s: &str) -> AnyElement {
    div()
        .text_size(px(12.))
        .text_color(rgb(MUTED))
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
#[derive(Default)]
struct Flat {
    text: String,
    runs: Vec<(Range<usize>, HighlightStyle)>,
    mono: Vec<Range<usize>>,
    links: Vec<(Range<usize>, String)>,
    spoilers: Vec<(Range<usize>, usize)>,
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
        s.background_color = Some(rgb(CODE_BG).into());
    }
    if l.link {
        s.color = Some(rgb(ACCENT).into());
    }
    if let Some(me) = l.mention {
        s.color = Some(rgb(if me { 0x00f9_e2af } else { ACCENT }).into());
        s.background_color = Some(rgba(if me { 0xf9e2_af30 } else { 0x89b4_fa30 }).into());
    }
    if l.hidden {
        // the same colour on both: a solid bar until it's clicked
        s.color = Some(rgb(SPOILER).into());
        s.background_color = Some(rgb(SPOILER).into());
    }
    s
}

fn flatten(spans: &[Span], look: Look, f: &mut Flat, spoilers: &mut usize, shown: &dyn Fn(usize) -> bool) {
    for s in spans {
        match s {
            Span::Text(t) => {
                f.push(t, look);
            }
            Span::Bold(v) => flatten(v, Look { bold: true, ..look }, f, spoilers, shown),
            Span::Italic(v) => flatten(v, Look { italic: true, ..look }, f, spoilers, shown),
            Span::Underline(v) => flatten(v, Look { under: true, ..look }, f, spoilers, shown),
            Span::Strike(v) => flatten(v, Look { strike: true, ..look }, f, spoilers, shown),
            Span::Spoiler(v) => {
                let i = *spoilers;
                *spoilers += 1;
                let start = f.text.len();
                flatten(
                    v,
                    Look {
                        hidden: look.hidden || !shown(i),
                        ..look
                    },
                    f,
                    spoilers,
                    shown,
                );
                f.spoilers.push((start..f.text.len(), i));
            }
            Span::Code(c) | Span::CodeBlock { code: c, .. } => {
                f.push(c, Look { code: true, ..look });
            }
            Span::Link { url, text } => {
                let r = f.push(text, Look { link: true, ..look });
                f.links.push((r, url.clone()));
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
            // room emoji, channel, message and jam links: their own rows draw chips; here the text as written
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
        let mut f = Flat::default();
        flatten(spans, Look::default(), &mut f, &mut 0, shown);
        f
    }

    #[test]
    fn runs_cover_the_marks_and_links_are_clickable() {
        let f = flat_of("a **b** `c` [site](https://x.io) @Ann", &|_| false);
        assert_eq!(f.text, "a b c site @Ann");
        assert_eq!(f.links, vec![(6..10, "https://x.io".to_string())]);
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

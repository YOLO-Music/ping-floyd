//! A message's markdown as plain data (`chat-format.ts` `formatText`, `composer.ts` `FORMAT`/`mdLines`): lines first
//! (headings, quotes, lists), then the marks inside them. Messages stay plain text: the UI draws these spans as text
//! runs, never as markup, and opens only http(s) links, in the browser.

use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::helpers::jsre;

/// A run of a message's text and how it looks (serialized for the web page: `{t, c}`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "t", content = "c", rename_all = "camelCase")]
pub enum Span {
    Text(String),
    Bold(Vec<Span>),
    Italic(Vec<Span>),
    Underline(Vec<Span>),
    Strike(Vec<Span>),
    /// Hidden until clicked.
    Spoiler(Vec<Span>),
    /// `code`: nothing inside is formatted.
    Code(String),
    /// A fenced block inside a mark or a list item (a top-level one is a [`Block::Code`]).
    CodeBlock {
        lang: String,
        code: String,
    },
    /// `text` is what shows: a masked link whose text looks like an address shows its real `url` instead.
    Link {
        url: String,
        text: String,
    },
    /// `@name` as written (`name` without the `@`); `me`: us or @everyone.
    Mention {
        name: String,
        me: bool,
    },
    /// `:name:`: the room's emoji by that name, or the text as it is when the room has none.
    Emoji(String),
    /// `pf:<name>` or `pf:voice:<name>`: a channel's link.
    Channel {
        name: String,
        voice: bool,
    },
    /// `pf:<channel>/<id>`: a message's link.
    Message {
        channel: String,
        id: u64,
    },
    /// `jam:<song>@<bar>`: a jam song at a bar.
    Jam {
        song: String,
        bar: u32,
    },
}

/// A message's lines, grouped.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "t", content = "c", rename_all = "camelCase")]
pub enum Block {
    /// Plain lines (`\n` inside a `Text` is a line break).
    Para(Vec<Span>),
    /// `#`, `##`, `###`: level 1 to 3.
    Heading(u8, Vec<Span>),
    Quote(Vec<Block>),
    /// `start`: an ordered list's first number, `None` for bullets.
    List {
        start: Option<u32>,
        items: Vec<Vec<Span>>,
    },
    /// A fenced block: colour it with `helpers::highlight::tokens(code, lang)`, label it with `lang`, offer Copy.
    Code {
        lang: String,
        code: String,
    },
}

impl Span {
    /// The text as it reads (a spoiler's too), for copying and for tests.
    pub fn plain(&self) -> String {
        match self {
            Self::Text(s) | Self::Code(s) | Self::CodeBlock { code: s, .. } | Self::Link { text: s, .. } => s.clone(),
            Self::Bold(v) | Self::Italic(v) | Self::Underline(v) | Self::Strike(v) | Self::Spoiler(v) => plain(v),
            Self::Mention { name, .. } => format!("@{name}"),
            Self::Emoji(n) => format!(":{n}:"),
            Self::Channel { name, voice: true } => format!("pf:voice:{name}"),
            Self::Channel { name, .. } => format!("pf:{name}"),
            Self::Message { channel, id } => format!("pf:{channel}/{id}"),
            Self::Jam { song, bar } => format!("jam:{song}@{bar}"),
        }
    }
}

/// The spans' text, joined.
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(Span::plain).collect()
}

/// Discord-style inline marks (composer.ts FORMAT): the leftmost match wins, at the same spot the earlier alternative.
pub(crate) const FORMAT: &str = concat!(
    r"\x60\x60\x60(?:([\w+#-]+)\n)?\n?([\s\S]+?)\n?\x60\x60\x60",
    r"|\x60([^\x60\n]+)\x60",
    r"|\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)",
    r#"|(https?:\/\/\S*[^\s)\]}>.,!?;:'"])"#,
    r"|\|\|([\s\S]+?)\|\|",
    r"|\*\*([\s\S]+?)\*\*",
    r"|__([\s\S]+?)__",
    r"|~~([\s\S]+?)~~",
    r"|\*(?![\s*])([^*\n]+?)(?<!\s)\*",
    r"|(?<!\w)_([^_\n]+?)_(?!\w)",
    r"|jam:([\w-]{1,40})@(\d{1,4})\b",
    r"|:([a-z0-9_]{2,32}):",
    r"|(?<!\w)pf:(voice:)?([\w-]{1,40})(?:\/(\d{1,9}))?\b",
);
/// A line's block mark (mdLines' LINE): a heading, `>>> `, `> `, a bullet or a number.
pub(crate) const LINE: &str = r"^(?:(#{1,3}) |(>>> )|(> )|[-*] |(\d{1,9})\. )";
/// Masked link text that looks like an address (`[paypal.com](elsewhere)` shows where it really goes).
const ADDRESS: &str = r"\w\.[a-z]{2,}";

static RE: LazyLock<Option<(Regex, Regex, Regex)>> = LazyLock::new(|| {
    Some((
        jsre::compile(FORMAT, "").ok()?,
        jsre::compile(LINE, "").ok()?,
        jsre::compile(ADDRESS, "i").ok()?,
    ))
});

/// Who an `@` can name: us, and everyone in the room.
#[derive(Debug, Clone, Copy, Default)]
pub struct Names<'a> {
    pub me: &'a str,
    pub members: &'a [&'a str],
}

/// `text` as blocks of spans (chat-format.ts `formatText`).
pub fn format(text: &str, names: Names<'_>) -> Vec<Block> {
    let names = mention_names(names);
    blocks(text, &names, 0)
}

/// Quotes nest this deep at most; past it a quote's body is plain text (a message of 2000 `> ` would otherwise
/// nest 2000 elements, and drawing recurses).
const QUOTE_DEPTH: usize = 3;

struct Who<'a> {
    me: &'a str,
    /// Longest first, so `@Ann Lee` wins over `@Ann`.
    all: Vec<&'a str>,
}

fn mention_names(n: Names<'_>) -> Who<'_> {
    let mut all: Vec<&str> = vec!["everyone", n.me];
    for m in n.members {
        if !all.contains(m) {
            all.push(m);
        }
    }
    all.retain(|s| !s.is_empty()); // an empty name would make every `@` a mention
    all.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
    Who { me: n.me, all }
}

/// One line's block kind: `h1`..`h3`, quote, ul, ol, code (inside a fence) or text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Code,
    H(u8),
    Quote,
    Ul,
    Ol,
}

struct Line<'a> {
    kind: Kind,
    marked: bool,
    body: &'a str,
    n: Option<u32>,
}

/// composer.ts `mdLines`: each line's mark and body. Lines of a fenced block are code; after `>>> ` every line is quoted.
fn lines(text: &str) -> Vec<Line<'_>> {
    let Some((_, line_re, _)) = RE.as_ref() else {
        return text
            .split('\n')
            .map(|body| Line {
                kind: Kind::Text,
                marked: false,
                body,
                n: None,
            })
            .collect();
    };
    let (mut fence, mut rest) = (false, false);
    text.split('\n')
        .map(|line| {
            if rest {
                return Line {
                    kind: Kind::Quote,
                    marked: false,
                    body: line,
                    n: None,
                };
            }
            let odd = line.matches("```").count() % 2 == 1;
            let code = fence || odd;
            if odd {
                fence = !fence;
            }
            let caps = if code {
                None
            } else {
                line_re.captures(line).ok().flatten()
            };
            let Some(c) = caps else {
                let kind = if code { Kind::Code } else { Kind::Text };
                return Line {
                    kind,
                    marked: false,
                    body: line,
                    n: None,
                };
            };
            let mark = c.get(0).map_or(0, |m| m.end());
            rest = c.get(2).is_some();
            let n = c.get(4).and_then(|m| m.as_str().parse().ok());
            let kind = match (c.get(1), c.get(2).or(c.get(3)), n) {
                (Some(h), _, _) => Kind::H(h.as_str().len() as u8),
                (_, Some(_), _) => Kind::Quote,
                (_, _, Some(_)) => Kind::Ol,
                _ => Kind::Ul,
            };
            Line {
                kind,
                marked: true,
                body: &line[mark..],
                n,
            }
        })
        .collect()
}

fn blocks(text: &str, who: &Who<'_>, depth: usize) -> Vec<Block> {
    let ls = lines(text);
    if !ls.iter().any(|l| l.marked) {
        return paras(inline(text, who));
    }
    let group = |k: Kind| if k == Kind::Code { Kind::Text } else { k };
    let mut out = vec![];
    let mut i = 0;
    while i < ls.len() {
        let (kind, n) = (ls[i].kind, ls[i].n);
        let mut j = i + 1;
        while j < ls.len() && !matches!(kind, Kind::H(_)) && group(ls[j].kind) == group(kind) {
            j += 1;
        }
        let bodies: Vec<&str> = ls[i..j].iter().map(|l| l.body).collect();
        match group(kind) {
            Kind::Text | Kind::Code => out.extend(paras(inline(&bodies.join("\n"), who))),
            Kind::Quote if depth >= QUOTE_DEPTH => out.extend(paras(inline(&bodies.join("\n"), who))),
            Kind::Quote => out.push(Block::Quote(blocks(&bodies.join("\n"), who, depth + 1))),
            Kind::Ul | Kind::Ol => out.push(Block::List {
                start: if kind == Kind::Ol { n } else { None },
                items: bodies.iter().map(|b| inline(b, who)).collect(),
            }),
            Kind::H(level) => out.push(Block::Heading(level, inline(bodies[0], who))),
        }
        i = j;
    }
    out
}

/// A text group's spans, a top-level code block lifted out as its own block (the line breaks around it with it).
fn paras(spans: Vec<Span>) -> Vec<Block> {
    let mut out = vec![];
    let mut run: Vec<Span> = vec![];
    let mut after_block = false;
    for s in spans {
        match s {
            Span::CodeBlock { lang, code } => {
                if let Some(Span::Text(t)) = run.last_mut()
                    && t.ends_with('\n')
                {
                    t.pop();
                }
                flush(&mut out, &mut run);
                out.push(Block::Code { lang, code });
                after_block = true;
            }
            Span::Text(t) if after_block && run.is_empty() => {
                let t = t.strip_prefix('\n').unwrap_or(&t).to_string();
                if !t.is_empty() {
                    run.push(Span::Text(t));
                }
                after_block = false;
            }
            s => {
                run.push(s);
                after_block = false;
            }
        }
    }
    flush(&mut out, &mut run);
    out
}

fn flush(out: &mut Vec<Block>, run: &mut Vec<Span>) {
    if !plain(run).is_empty() {
        out.push(Block::Para(std::mem::take(run)));
    }
    run.clear();
}

/// chat-format.ts `formatInline`: the marks in `text`; between them, mentions.
fn inline(text: &str, who: &Who<'_>) -> Vec<Span> {
    let mut out = vec![];
    let Some((re, _, address)) = RE.as_ref() else {
        out.push(Span::Text(text.to_string()));
        return out;
    };
    let mut last = 0;
    for caps in re.captures_iter(text) {
        let Ok(m) = caps else { break }; // a runaway pattern: the rest stays plain
        let Some(whole) = m.get(0) else { continue };
        mentions(&text[last..whole.start()], who, &mut out);
        last = whole.end();
        let g = |i: usize| m.get(i).map(|x| x.as_str());
        let nest = |s: &str| inline(s, who);
        out.push(if let (Some(song), Some(at)) = (g(13), g(14)) {
            Span::Jam {
                song: song.into(),
                bar: at.parse().unwrap_or(0),
            }
        } else if let Some(name) = g(15) {
            Span::Emoji(name.into())
        } else if let Some(c) = g(17) {
            match g(18).and_then(|id| id.parse().ok()) {
                Some(id) if g(16).is_none() => Span::Message { channel: c.into(), id },
                _ => Span::Channel {
                    name: c.into(),
                    voice: g(16).is_some(),
                },
            }
        } else if let Some(code) = g(2) {
            Span::CodeBlock {
                lang: g(1).unwrap_or("").into(),
                code: code.into(),
            }
        } else if let Some(code) = g(3) {
            Span::Code(code.into())
        } else if let Some(link) = g(6) {
            Span::Link {
                url: link.into(),
                text: link.into(),
            }
        } else if let (Some(t), Some(url)) = (g(4), g(5)) {
            let looks = address.is_match(t).unwrap_or(true); // when unsure, show where it really goes
            Span::Link {
                url: url.into(),
                text: if looks { url } else { t }.into(),
            }
        } else if let Some(s) = g(7) {
            Span::Spoiler(nest(s))
        } else if let Some(s) = g(8) {
            Span::Bold(nest(s))
        } else if let Some(s) = g(9) {
            Span::Underline(nest(s))
        } else if let Some(s) = g(10) {
            Span::Strike(nest(s))
        } else if let Some(s) = g(11).or(g(12)) {
            Span::Italic(nest(s))
        } else {
            Span::Text(whole.as_str().into())
        });
    }
    mentions(&text[last..], who, &mut out);
    out
}

const fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// rules.ts `mentionOf`: `@name` of someone here (names may have spaces), in any case, not inside a word.
fn mentions(s: &str, who: &Who<'_>, out: &mut Vec<Span>) {
    let mut last = 0;
    let mut i = 0;
    while let Some(at) = s[i..].find('@').map(|k| i + k) {
        i = at + 1;
        if s[..at].chars().next_back().is_some_and(word) {
            continue;
        }
        let rest = &s[at + 1..];
        let hit = who.all.iter().find_map(|n| {
            let len: usize = rest.chars().take(n.chars().count()).map(char::len_utf8).sum();
            let got = &rest[..len];
            (got.to_lowercase() == n.to_lowercase() && !rest[len..].chars().next().is_some_and(word)).then_some(got)
        });
        let Some(name) = hit else { continue };
        if at > last {
            out.push(Span::Text(s[last..at].into()));
        }
        let me = name.eq_ignore_ascii_case("everyone") || name.to_lowercase() == who.me.to_lowercase();
        out.push(Span::Mention { name: name.into(), me });
        last = at + 1 + name.len();
        i = last;
    }
    if last < s.len() {
        out.push(Span::Text(s[last..].into()));
    }
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;

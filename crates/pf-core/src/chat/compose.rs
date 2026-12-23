//! The message box's markdown (`renderer/composer.ts`): its live look, the Aa bar's edits, Enter in a list, and
//! links. Messages stay plain markdown text; these only read and rewrite it. Offsets are UTF-8 byte offsets.

use std::ops::Range;
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::jsre;

/// A formatting kind: inline (wrapped in marks) or a line's (a mark at its start).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Spoiler,
    Link,
    Block,
    Quote,
    Ul,
    Ol,
    H1,
    H2,
    H3,
}

/// Inline marks for the Aa bar, longest first (an empty pair the caret sits in is found longest first).
const WRAPS: [(Mark, &str); 6] = [
    (Mark::Bold, "**"),
    (Mark::Underline, "__"),
    (Mark::Strike, "~~"),
    (Mark::Spoiler, "||"),
    (Mark::Code, "`"),
    (Mark::Italic, "*"),
];

impl Mark {
    /// This kind's bit in a [`Marks`] set.
    pub const fn bit(self) -> u16 {
        1 << self as u16
    }

    fn wrap(self) -> Option<&'static str> {
        WRAPS.iter().find(|(m, _)| *m == self).map(|(_, w)| *w)
    }

    fn line_mark(self) -> &'static str {
        match self {
            Mark::Quote => "> ",
            Mark::H1 => "# ",
            Mark::H2 => "## ",
            Mark::H3 => "### ",
            _ => "- ",
        }
    }
}

/// A set of [`Mark`]s as bits.
pub type Marks = u16;

/// The box: its text and selection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Edit {
    pub value: String,
    pub start: usize,
    pub end: usize,
}

impl Edit {
    pub fn new(value: &str, start: usize, end: usize) -> Self {
        Self {
            value: value.into(),
            start,
            end,
        }
    }
}

/// One formatted span: its whole match and the text inside its marks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub mark: Mark,
    pub start: usize,
    pub end: usize,
    pub inner: Range<usize>,
}

// the message box reads the same marks a message is drawn with (format.rs)
static FORMAT: LazyLock<Regex> =
    LazyLock::new(|| jsre::compile(super::format::FORMAT, "").unwrap_or_else(|e| unreachable!("{e}")));
static LINE: LazyLock<Regex> =
    LazyLock::new(|| jsre::compile(super::format::LINE, "").unwrap_or_else(|e| unreachable!("{e}")));

/// FORMAT's group → the kind of span it is (its text is that group; the rest of the match is marks).
const KINDS: [Option<Mark>; 13] = [
    None,
    None,
    Some(Mark::Block),
    Some(Mark::Code),
    Some(Mark::Link),
    None,
    Some(Mark::Link),
    Some(Mark::Spoiler),
    Some(Mark::Bold),
    Some(Mark::Underline),
    Some(Mark::Strike),
    Some(Mark::Italic),
    Some(Mark::Italic),
];
/// From the spoiler on, marks are formatted inside.
const NESTS: usize = 7;

/// The formatted spans in `text`, nested ones too, offset by `at`.
pub fn spans(text: &str, at: usize) -> Vec<Span> {
    let mut out = Vec::new();
    for caps in FORMAT.captures_iter(text) {
        let Ok(c) = caps else { break };
        let Some((k, mark)) = KINDS
            .iter()
            .enumerate()
            .find_map(|(i, m)| m.filter(|_| c.get(i).is_some()).map(|m| (i, m)))
        else {
            continue;
        };
        let (Some(all), Some(g)) = (c.get(0), c.get(k)) else {
            continue;
        };
        out.push(Span {
            mark,
            start: at + all.start(),
            end: at + all.end(),
            inner: at + g.start()..at + g.end(),
        });
        if k >= NESTS {
            out.extend(spans(g.as_str(), at + g.start()));
        }
    }
    out
}

/// One line of the box: its mark (a heading, quote or list) and where it and its body are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// `None`: plain text.
    pub mark: Option<Mark>,
    /// Inside a code block: nothing in it is a mark.
    pub fence: bool,
    pub start: usize,
    /// The mark's length (0 for none, and for lines quoted by an earlier `>>> `).
    pub mark_len: usize,
    pub end: usize,
    /// A numbered item's number.
    pub n: Option<u32>,
}

impl Line {
    pub fn body<'a>(&self, text: &'a str) -> &'a str {
        &text[self.start + self.mark_len..self.end]
    }
}

/// Each line's kind. Lines of a code block are code; after `>>> ` every line is quoted.
pub fn lines(text: &str) -> Vec<Line> {
    let (mut fence, mut rest, mut at) = (false, false, 0);
    text.split('\n')
        .map(|line| {
            let (start, end) = (at, at + line.len());
            at = end + 1;
            let plain = |mark, fence| Line {
                mark,
                fence,
                start,
                mark_len: 0,
                end,
                n: None,
            };
            if rest {
                return plain(Some(Mark::Quote), false);
            }
            let odd = line.matches("```").count() % 2 == 1;
            let code = fence || odd;
            if odd {
                fence = !fence;
            }
            if code {
                return plain(None, true);
            }
            let Some(m) = LINE.captures(line).ok().flatten() else {
                return plain(None, false);
            };
            let len = m.get(0).map_or(0, |g| g.end());
            rest = m.get(2).is_some();
            let n = m.get(4).and_then(|g| g.as_str().parse().ok());
            let mark = match m.get(1).map(|g| g.as_str().len()) {
                Some(1) => Mark::H1,
                Some(2) => Mark::H2,
                Some(_) => Mark::H3,
                None if rest || m.get(3).is_some() => Mark::Quote,
                None if m.get(4).is_some() => Mark::Ol,
                None => Mark::Ul,
            };
            Line {
                mark: Some(mark),
                fence: false,
                start,
                mark_len: len,
                end,
                n,
            }
        })
        .collect()
}

/// A run of the box's live look: `len` bytes drawn with `marks`; `syntax` dims the marks' own characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub len: usize,
    pub marks: Marks,
    pub syntax: bool,
}

/// The live look: runs that cover `text` exactly, in order. Linear in the text: each byte's marks, then runs of equal
/// ones (it runs on every keystroke).
pub fn look(text: &str) -> Vec<Run> {
    let mut at: Vec<(Marks, bool)> = vec![(0, false); text.len()];
    // a mark's bit over its text, or 0 for its syntax
    let mut put = |from: usize, to: usize, bit: Marks| {
        for x in &mut at[from..to] {
            if bit == 0 {
                x.1 = true;
            } else {
                x.0 |= bit;
            }
        }
    };
    for s in spans(text, 0) {
        put(s.start, s.inner.start, 0);
        put(s.inner.start, s.inner.end, s.mark.bit());
        put(s.inner.end, s.end, 0);
    }
    for l in lines(text) {
        put(l.start, l.start + l.mark_len, 0);
        if let Some(m) = l.mark {
            put(l.start, l.end, m.bit());
        }
    }
    let mut runs: Vec<Run> = Vec::new();
    for (marks, syntax) in at {
        match runs.last_mut() {
            Some(r) if r.marks == marks && r.syntax == syntax => r.len += 1,
            _ => runs.push(Run { len: 1, marks, syntax }),
        }
    }
    runs
}

/// The line `pos` is on (0 first).
pub fn line_at(value: &str, pos: usize) -> usize {
    value.get(..pos).map_or(0, |s| s.matches('\n').count())
}

/// An empty pair of marks the caret sits in (`**|**`: just pressed).
fn pair_at(value: &str, pos: usize) -> Option<Mark> {
    WRAPS.iter().find_map(|&(m, w)| {
        let before = pos.checked_sub(w.len()).and_then(|a| value.get(a..pos));
        (before == Some(w) && value.get(pos..).is_some_and(|s| s.starts_with(w))).then_some(m)
    })
}

/// What's on where the caret or selection is: the inline kinds around it and its line's kind (the bar's pressed
/// buttons). A line in a code block counts as code.
pub fn active(e: &Edit) -> Marks {
    let mut on = spans(&e.value, 0)
        .iter()
        .filter(|s| s.inner.start <= e.start && e.end <= s.inner.end)
        .fold(0, |m, s| m | s.mark.bit());
    if e.start == e.end
        && let Some(p) = pair_at(&e.value, e.start)
    {
        on |= p.bit();
    }
    if let Some(l) = lines(&e.value).get(line_at(&e.value, e.start)) {
        on |= l.mark.map_or(0, Mark::bit) | if l.fence { Mark::Code.bit() } else { 0 };
    }
    on
}

/// What an Aa button or shortcut does to the box: wraps, lines or a code block (a link needs its address: [`link`]).
pub fn apply(e: &Edit, mark: Mark) -> Edit {
    match mark {
        Mark::Block => block(e),
        Mark::Quote | Mark::Ul | Mark::Ol | Mark::H1 | Mark::H2 | Mark::H3 => line(e, mark),
        Mark::Link => e.clone(),
        _ => toggle(e, mark),
    }
}

/// Bold, italic, underline, strike, code or spoiler: on around the selection (its spaces stay outside) or the caret;
/// off when the selection or caret is in one already. A code selection over lines is a block.
#[allow(clippy::many_single_char_names)] // composer.ts's names: value, start, end, s, t
fn toggle(e: &Edit, mark: Mark) -> Edit {
    let Some(w) = mark.wrap() else { return e.clone() };
    let (v, start, end) = (&e.value, e.start, e.end);
    if mark == Mark::Code && v[start..end].contains('\n') {
        return block(e);
    }
    if let Some(on) = spans(v, 0)
        .into_iter()
        .find(|s| s.mark == mark && s.inner.start <= start && end <= s.inner.end)
    {
        let cut = on.inner.start - on.start;
        let value = format!("{}{}{}", &v[..on.start], &v[on.inner.clone()], &v[on.end..]);
        return Edit::new(&value, start - cut, end - cut);
    }
    if start == end && pair_at(v, start) == Some(mark) {
        let value = format!("{}{}", &v[..start - w.len()], &v[start + w.len()..]);
        return Edit::new(&value, start - w.len(), start - w.len());
    }
    let sel = &v[start..end];
    let s = start + sel.len() - sel.trim_start().len();
    let t = (end - (sel.len() - sel.trim_end().len())).max(s);
    let value = format!("{}{w}{}{w}{}", &v[..s], &v[s..t], &v[t..]);
    Edit::new(&value, s + w.len(), t + w.len())
}

/// A code block around the selection, on lines of its own; off when the selection is in one.
fn block(e: &Edit) -> Edit {
    let (v, start, end) = (&e.value, e.start, e.end);
    if let Some(on) = spans(v, 0)
        .into_iter()
        .find(|s| s.mark == Mark::Block && s.start <= start && end <= s.end)
    {
        let cut = on.inner.start - on.start;
        let len = on.inner.len();
        let value = format!("{}{}{}", &v[..on.start], &v[on.inner.clone()], &v[on.end..]);
        let s = on.start.max(start.saturating_sub(cut));
        return Edit::new(&value, s, (on.start + len).min(end.saturating_sub(cut)).max(s));
    }
    let open = if start > 0 && !v[..start].ends_with('\n') {
        "\n```\n"
    } else {
        "```\n"
    };
    let close = if end < v.len() && !v[end..].starts_with('\n') {
        "\n```\n"
    } else {
        "\n```"
    };
    let value = format!("{}{open}{}{close}{}", &v[..start], &v[start..end], &v[end..]);
    Edit::new(&value, start + open.len(), end + open.len())
}

/// The ``` block around the selection.
fn block_of(e: &Edit) -> Option<Span> {
    spans(&e.value, 0)
        .into_iter()
        .find(|s| s.mark == Mark::Block && s.start <= e.start && e.end <= s.end)
}

/// The language line after a block's opening ```, its newline included ("" without one).
fn lang_line(after: &str) -> &str {
    let word = after.find(|c: char| !(c.is_ascii_alphanumeric() || "_+#-".contains(c)));
    match word {
        Some(i) if after[i..].starts_with('\n') => &after[..=i],
        _ => "",
    }
}

/// The language of the ``` block the caret is in ("" none); `None` when it's in none (composer.ts `mdLang`).
#[must_use]
pub fn block_lang(e: &Edit) -> Option<&str> {
    let from = block_of(e)?.start + 3;
    Some(lang_line(&e.value[from..]).trim_end())
}

/// The caret's block with `lang` as its language.
#[must_use]
pub fn set_lang(e: &Edit, lang: &str) -> Option<Edit> {
    let from = block_of(e)?.start + 3;
    let old = lang_line(&e.value[from..]).len();
    let value = format!("{}{lang}\n{}", &e.value[..from], &e.value[from + old..]);
    let shift = |p: usize| (p + lang.len() + 1).saturating_sub(old);
    Some(Edit::new(&value, shift(e.start), shift(e.end)))
}

/// A quote, list or heading on the selected lines (a list numbered from 1), replacing another mark; off when all
/// have it.
#[allow(clippy::many_single_char_names)] // composer.ts's names: value, a, b
fn line(e: &Edit, mark: Mark) -> Edit {
    let (v, start, end) = (&e.value, e.start, e.end);
    let a = v[..start].rfind('\n').map_or(0, |i| i + 1);
    // a selection to a line's start leaves that line out
    let last = if end > start && v[..end].ends_with('\n') {
        end - 1
    } else {
        end
    };
    let b = v[last..].find('\n').map_or(v.len(), |i| last + i);
    let part = &v[a..b];
    let ls = lines(part);
    let off = ls.iter().all(|l| l.mark == Some(mark) && !l.fence);
    let text = ls
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let head = match (off, mark) {
                (true, _) => String::new(),
                (false, Mark::Ol) => format!("{}. ", i + 1),
                (false, m) => m.line_mark().into(),
            };
            head + l.body(part)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let value = format!("{}{text}{}", &v[..a], &v[b..]);
    if ls.len() > 1 {
        return Edit::new(&value, a, a + text.len());
    }
    let shift = |p: usize| (p + text.len()).saturating_sub(b - a).max(a);
    Edit::new(&value, shift(start), shift(end))
}

/// A link from the link dialog: `[text](url)`, or the bare url when there's no other text; `None`: not a web address.
pub fn md_link(text: &str, url: &str) -> Option<String> {
    let mut u = url.trim().to_owned();
    let has_scheme = u.split_once(':').is_some_and(|(s, _)| {
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-_".contains(c))
    });
    if !u.is_empty() && !has_scheme {
        u.insert_str(0, "https://"); // example.com
    }
    let lower = u.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    if rest.is_empty() || rest.contains(|c: char| c.is_whitespace() || c == ')') {
        return None;
    }
    let t = text.replace([']', '\n'], " ");
    let t = t.trim();
    Some(if t.is_empty() || t == u {
        u
    } else {
        format!("[{t}]({u})")
    })
}

/// Enter in a list item: the next item (a numbered one counts on); on an empty one the list ends (its mark goes).
/// `None`: not in a list, so Enter does what it always does.
pub fn enter(e: &Edit) -> Option<Edit> {
    if e.start != e.end {
        return None;
    }
    let v = &e.value;
    let l = lines(v).into_iter().nth(line_at(v, e.start))?;
    if !matches!(l.mark, Some(Mark::Ul | Mark::Ol)) {
        return None;
    }
    if l.body(v).trim().is_empty() {
        let value = format!("{}{}", &v[..l.start], &v[l.start + l.mark_len..]);
        return Some(Edit::new(&value, l.start, l.start));
    }
    let mark = match l.n {
        Some(n) if l.mark == Some(Mark::Ol) => format!("{}. ", n + 1),
        _ => v[l.start..l.start + l.mark_len].to_string(),
    };
    let at = e.start + 1 + mark.len();
    Some(Edit::new(
        &format!("{}\n{mark}{}", &v[..e.start], &v[e.start..]),
        at,
        at,
    ))
}

/// Enter sends unless the caret is inside an unclosed code block (there it is a new line), like Discord.
pub fn enter_sends(value: &str, caret: usize) -> bool {
    value.get(..caret).is_none_or(|s| s.matches("```").count() % 2 == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` marks the caret, `[` `]` a selection.
    fn ed(s: &str) -> Edit {
        if let Some(c) = s.find('|') {
            return Edit::new(&s.replacen('|', "", 1), c, c);
        }
        let (a, b) = (s.find('[').unwrap_or(0), s.find(']').unwrap_or(0));
        Edit::new(&s.replacen('[', "", 1).replacen(']', "", 1), a, b - 1)
    }

    fn show(e: &Edit) -> String {
        let mut v = e.value.clone();
        if e.start == e.end {
            v.insert(e.start, '|');
        } else {
            v.insert(e.end, ']');
            v.insert(e.start, '[');
        }
        v
    }

    #[test]
    fn spans_find_marks_nested_and_code_first() {
        let s = spans("**a _b_** `*c*` https://x.y/a_b_c.", 0);
        let kinds: Vec<Mark> = s.iter().map(|s| s.mark).collect();
        assert_eq!(kinds, [Mark::Bold, Mark::Italic, Mark::Code, Mark::Link]);
        assert_eq!(s[0].inner, 2..7);
        assert_eq!((s[3].start, s[3].end), (16, 33), "the trailing dot isn't the link's");
        assert_eq!(spans("2 * 3 * 4 and snake_case_name", 0), []);
    }

    #[test]
    fn lines_know_headings_lists_quotes_and_fences() {
        let t = "# h\n- a\n2. b\n```\n- no\n```\n>>> q\nstill";
        let ls = lines(t);
        let m: Vec<Option<Mark>> = ls.iter().map(|l| l.mark).collect();
        assert_eq!(
            m,
            [
                Some(Mark::H1),
                Some(Mark::Ul),
                Some(Mark::Ol),
                None,
                None,
                None,
                Some(Mark::Quote),
                Some(Mark::Quote)
            ]
        );
        assert_eq!(ls[2].n, Some(2));
        assert!(ls[4].fence);
        assert_eq!(ls[1].body(t), "a");
    }

    #[test]
    fn the_look_covers_the_text_and_dims_the_marks() {
        let t = "hi **bold**";
        let runs = look(t);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), t.len());
        assert_eq!(
            runs,
            [
                Run {
                    len: 3,
                    marks: 0,
                    syntax: false
                },
                Run {
                    len: 2,
                    marks: 0,
                    syntax: true
                },
                Run {
                    len: 4,
                    marks: Mark::Bold.bit(),
                    syntax: false
                },
                Run {
                    len: 2,
                    marks: 0,
                    syntax: true
                },
            ]
        );
        let h = look("## Big");
        assert_eq!(
            h[0],
            Run {
                len: 3,
                marks: Mark::H2.bit(),
                syntax: true
            }
        );
        assert_eq!(look(""), []);
    }

    #[test]
    fn bold_wraps_the_selection_without_its_spaces_and_unwraps() {
        let on = apply(&ed("say[ hi ]now"), Mark::Bold);
        assert_eq!(show(&on), "say **[hi]** now");
        assert_eq!(active(&on) & Mark::Bold.bit(), Mark::Bold.bit());
        assert_eq!(show(&apply(&on, Mark::Bold)), "say [hi] now");
        let caret = apply(&ed("a|"), Mark::Italic);
        assert_eq!(show(&caret), "a*|*");
        assert_eq!(
            show(&apply(&caret, Mark::Italic)),
            "a|",
            "pressed twice: the empty pair goes"
        );
        assert_eq!(
            show(&apply(&ed("[x\ny]"), Mark::Code)),
            "```\n[x\ny]\n```",
            "code over lines is a block"
        );
    }

    #[test]
    fn a_block_goes_on_lines_of_its_own_and_comes_off() {
        let on = apply(&ed("a [b] c"), Mark::Block);
        assert_eq!(show(&on), "a \n```\n[b]\n```\n c");
        assert_eq!(show(&apply(&on, Mark::Block)), "a \n[b]\n c");
    }

    #[test]
    fn line_marks_replace_each_other_and_number_lists() {
        assert_eq!(show(&apply(&ed("he|llo"), Mark::Quote)), "> he|llo");
        assert_eq!(show(&apply(&ed("> he|llo"), Mark::Quote)), "he|llo");
        assert_eq!(show(&apply(&ed("# he|llo"), Mark::Ul)), "- he|llo");
        assert_eq!(show(&apply(&ed("[a\nb]"), Mark::Ol)), "[1. a\n2. b]");
        assert_eq!(
            show(&apply(&ed("[a\n]b"), Mark::H3)),
            "### [a\n]b",
            "a selection to a line's start leaves it out"
        );
    }

    #[test]
    fn enter_continues_a_list_and_ends_it_on_an_empty_item() {
        assert_eq!(enter(&ed("- a|")).map(|e| show(&e)).as_deref(), Some("- a\n- |"));
        assert_eq!(enter(&ed("9. a|")).map(|e| show(&e)).as_deref(), Some("9. a\n10. |"));
        assert_eq!(enter(&ed("- a\n- |")).map(|e| show(&e)).as_deref(), Some("- a\n|"));
        assert_eq!(enter(&ed("plain|")), None);
        assert!(enter_sends("hi", 2));
        assert!(!enter_sends("```\ncode", 8));
        assert!(enter_sends("```a```", 7));
    }

    #[test]
    fn a_link_is_a_web_address_with_its_text() {
        assert_eq!(
            md_link("see]this", " example.com/a ").as_deref(),
            Some("[see this](https://example.com/a)")
        );
        assert_eq!(md_link("", "HTTP://x.io").as_deref(), Some("HTTP://x.io"));
        assert_eq!(md_link("https://x.io", "https://x.io").as_deref(), Some("https://x.io"));
        for bad in [
            "",
            "javascript:alert(1)",
            "https://",
            "two words",
            "https://a)b",
            "pf:x/y",
        ] {
            assert_eq!(md_link("t", bad), None, "{bad}");
        }
    }

    #[test]
    fn a_blocks_language_is_read_and_replaced_with_the_caret_kept() {
        let e = Edit::new("```\nlet x\n```", 4, 4);
        assert_eq!(block_lang(&e), Some(""));
        let js = set_lang(&e, "js").expect("in a block");
        assert_eq!((js.value.as_str(), js.start), ("```js\nlet x\n```", 6));
        assert_eq!(block_lang(&js), Some("js"));
        let plain = set_lang(&js, "").expect("in a block");
        assert_eq!((plain.value.as_str(), plain.start), ("```\nlet x\n```", 4));
        assert_eq!(block_lang(&Edit::new("no block", 1, 1)), None);
    }
}

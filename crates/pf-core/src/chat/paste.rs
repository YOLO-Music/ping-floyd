//! A pasted web page, Word or Docs selection as markdown (`mdFromHtml` and `mdTidy` in `renderer/composer.ts`): bold,
//! italic, underline, strike, links, lists, code and line breaks; everything else is its text. The HTML is only read,
//! never kept or drawn: scripts, styles and every tag and attribute not listed here are dropped, and a message stays plain
//! markdown (`composer.rs` pastes this text). Links are `http(s)` only.

/// The markdown for `html`, tidied, or empty when it holds no text.
#[must_use]
pub fn md_from_html(html: &str) -> String {
    // a paste is read up to this much: a hostile page can't make it slow or deep
    let html = html.get(..html.len().min(MAX)).unwrap_or_else(|| {
        let mut n = MAX;
        while !html.is_char_boundary(n) {
            n -= 1;
        }
        &html[..n]
    });
    let lower = html.to_ascii_lowercase();
    let mut p = Parser {
        s: html,
        low: &lower,
        at: 0,
        depth: 0,
    };
    let root = p.nodes(None);
    tidy(&render(&root))
}

/// The most HTML read, and the deepest nesting kept (deeper tags are dropped, their text stays).
const MAX: usize = 1 << 20;
const DEPTH: usize = 48;

#[derive(Debug)]
enum Node {
    Text(String),
    El {
        tag: String,
        style: String,
        href: String,
        kids: Vec<Node>,
    },
}

struct Parser<'a> {
    s: &'a str,
    /// `s` in ASCII lower case, the same length: closing tags are found in it.
    low: &'a str,
    at: usize,
    depth: usize,
}

const VOID: [&str; 12] = [
    "br", "hr", "img", "meta", "link", "input", "area", "base", "col", "embed", "source", "wbr",
];
/// Their contents are never text.
const SKIP: [&str; 7] = ["script", "style", "head", "title", "template", "noscript", "svg"];

impl Parser<'_> {
    /// Children up to the close of `until` (or the end).
    fn nodes(&mut self, until: Option<&str>) -> Vec<Node> {
        let mut out = Vec::new();
        while self.at < self.s.len() {
            let rest = &self.s[self.at..];
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                out.push(Node::Text(decode(&rest[..end])));
                self.at += end;
                continue;
            }
            if rest.starts_with("<!--") {
                self.at += rest.find("-->").map_or(rest.len(), |i| i + 3);
                continue;
            }
            let Some(close) = rest.find('>') else {
                // a stray "<": text
                out.push(Node::Text(decode(rest)));
                self.at = self.s.len();
                break;
            };
            let inner = &rest[1..close];
            self.at += close + 1;
            if let Some(name) = inner.strip_prefix('/') {
                let name = name.trim().to_ascii_lowercase();
                if until == Some(name.as_str()) {
                    return out;
                }
                continue; // a close that matches nothing open
            }
            if inner.starts_with('!') || inner.starts_with('?') {
                continue;
            }
            let (tag, attrs) = inner.split_once(|c: char| c.is_whitespace()).unwrap_or((inner, ""));
            let tag = tag.trim_end_matches('/').to_ascii_lowercase();
            if tag.is_empty() || !tag.chars().all(|c| c.is_ascii_alphanumeric()) {
                continue;
            }
            if SKIP.contains(&tag.as_str()) {
                let close = format!("</{tag}");
                self.at += self.low[self.at..].find(&close).unwrap_or(self.s.len() - self.at);
                if let Some(i) = self.s[self.at..].find('>') {
                    self.at += i + 1;
                }
                continue;
            }
            let st = attr(attrs, "style");
            let hidden = style_has(&st, "display", |v| v.starts_with("none"))
                || style_has(&st, "visibility", |v| v.starts_with("hidden"))
                || attrs
                    .to_ascii_lowercase()
                    .split_whitespace()
                    .any(|a| a == "hidden" || a.starts_with("hidden="));
            let kids = if VOID.contains(&tag.as_str()) || inner.ends_with('/') || self.depth >= DEPTH {
                Vec::new()
            } else {
                self.depth += 1;
                let k = self.nodes(Some(&tag));
                self.depth -= 1;
                k
            };
            if hidden {
                continue; // hidden text is never pasted
            }
            out.push(Node::El {
                style: attr(attrs, "style"),
                href: attr(attrs, "href"),
                tag,
                kids,
            });
        }
        out
    }
}

/// The value of attribute `name` in a tag's attribute text ("" if none).
fn attr(attrs: &str, name: &str) -> String {
    let low = attrs.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = low[from..].find(name) {
        let i = from + i;
        from = i + name.len();
        let before_ok = i == 0 || low.as_bytes()[i - 1].is_ascii_whitespace();
        let rest = attrs[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=').filter(|_| before_ok) else {
            continue;
        };
        let rest = rest.trim_start();
        let v = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
            _ => rest.split(char::is_whitespace).next().unwrap_or(""),
        };
        return decode(v);
    }
    String::new()
}

fn decode(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let ent = rest.find(';').filter(|e| *e <= 10).map(|e| &rest[1..e]);
        let ch = ent.and_then(|e| match e {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => {
                let n = e.strip_prefix('#')?;
                let n = match n.strip_prefix(['x', 'X']) {
                    Some(h) => u32::from_str_radix(h, 16).ok()?,
                    None => n.parse().ok()?,
                };
                char::from_u32(n).filter(|c| !c.is_control())
            }
        });
        if let (Some(c), Some(e)) = (ch, ent) {
            out.push(c);
            rest = &rest[e.len() + 2..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Zero-width and direction-changing characters: they spoof link text and names.
fn is_format(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

fn text_of(kids: &[Node]) -> String {
    kids.iter()
        .map(|k| match k {
            Node::Text(t) => t.clone(),
            Node::El { kids, .. } => text_of(kids),
        })
        .collect()
}

fn collapse(t: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in t.chars().filter(|c| !is_format(*c)) {
        if c.is_whitespace() {
            space = true;
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

fn render(nodes: &[Node]) -> String {
    nodes.iter().map(one).collect()
}

fn link(text: &str, url: &str) -> Option<String> {
    let mut u = url.trim().to_owned();
    let has_scheme = u.split_once(':').is_some_and(|(s, _)| {
        s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-_".contains(c))
    });
    if !u.is_empty() && !has_scheme {
        u = format!("https://{u}");
    }
    let lower = u.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://"))
        || u.chars().any(|c| c.is_whitespace() || c == ')')
        || u.len() < 9
    {
        return None;
    }
    let t: String = text
        .chars()
        .map(|c| if c == ']' || c == '\n' { ' ' } else { c })
        .collect();
    let t = t.trim();
    Some(if t.is_empty() || t == u {
        u
    } else {
        format!("[{t}]({u})")
    })
}

fn style_has(style: &str, prop: &str, test: impl Fn(&str) -> bool) -> bool {
    style
        .to_ascii_lowercase()
        .split(';')
        .filter_map(|d| d.split_once(':'))
        .any(|(k, v)| k.trim().starts_with(prop) && test(v.trim()))
}

#[allow(clippy::too_many_lines)] // one switch over the tags
fn one(n: &Node) -> String {
    let Node::El { tag, style, href, kids } = n else {
        let Node::Text(t) = n else { return String::new() };
        return collapse(t);
    };
    let tag = tag.as_str();
    if tag == "br" {
        return "\n".into();
    }
    if tag == "pre" {
        return format!("\n```\n{}\n```\n", text_of(kids).trim_end_matches('\n'));
    }
    if matches!(tag, "code" | "tt" | "kbd" | "samp") {
        let t = text_of(kids);
        return if t.contains('\n') {
            format!("\n```\n{t}\n```\n")
        } else {
            format!("`{}`", t.replace('`', ""))
        };
    }
    let mut out = render(kids);
    if tag == "a" {
        return link(&out, href).unwrap_or(out);
    }
    if tag == "li" {
        return format!("\n- {}\n", out.trim());
    }
    if matches!(
        tag,
        "p" | "div"
            | "ul"
            | "ol"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "blockquote"
            | "tr"
            | "table"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "figure"
    ) {
        return format!("\n{out}\n");
    }
    let wrap = |out: &mut String, m: &str| {
        let t = out.trim().to_owned();
        if !t.is_empty() {
            *out = out.replacen(&t, &format!("{m}{t}{m}"), 1); // spaces stay outside the marks
        }
    };
    let weight = style_has(style, "font-weight", |_| true);
    let bold_style = style_has(style, "font-weight", |v| {
        v == "bold" || v.parse::<u32>().is_ok_and(|w| w >= 600)
    });
    let plain_weight = style_has(style, "font-weight", |v| {
        v == "normal" || v.parse::<u32>().is_ok_and(|w| w <= 400)
    });
    if (matches!(tag, "b" | "strong") && !(weight && plain_weight)) || bold_style {
        wrap(&mut out, "**");
    }
    if matches!(tag, "i" | "em" | "cite") || style_has(style, "font-style", |v| v == "italic") {
        let m = if out.trim().starts_with('*') { "_" } else { "*" };
        wrap(&mut out, m);
    }
    if tag == "u" || style_has(style, "text-decoration", |v| v.contains("underline")) {
        wrap(&mut out, "__");
    }
    if matches!(tag, "s" | "strike" | "del") || style_has(style, "text-decoration", |v| v.contains("line-through")) {
        wrap(&mut out, "~~");
    }
    out
}

/// A line per paragraph and item, as a chat message (`mdTidy`).
#[must_use]
pub fn tidy(md: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut in_code = false;
    for l in md.split('\n') {
        let l = if in_code {
            l.to_owned()
        } else {
            l.split(' ')
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
                .trim()
                .to_owned()
        };
        if l.starts_with("```") {
            in_code = !in_code;
        }
        if in_code || !l.is_empty() || l.starts_with("```") {
            lines.push(l);
        }
    }
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::md_from_html;

    #[test]
    fn marks_links_lists_and_breaks_become_markdown() {
        let h = "<p>Hello <b>big</b> <i>wide</i> <a href=\"https://x.io/a\">world</a><br>next</p><ul><li>one</li><li>two</li></ul>";
        assert_eq!(
            md_from_html(h),
            "Hello **big** *wide* [world](https://x.io/a)\nnext\n- one\n- two"
        );
    }

    #[test]
    fn scripts_styles_and_unknown_markup_are_dropped_never_kept() {
        let h = "<style>p{color:red}</style><script>alert(1)</script><p onclick=\"x()\">hi <img src=x onerror=y> <iframe></iframe>there</p><!-- c -->";
        assert_eq!(md_from_html(h), "hi there");
    }

    #[test]
    fn only_web_links_keep_their_address() {
        assert_eq!(md_from_html("<a href=\"javascript:alert(1)\">click</a>"), "click");
        assert_eq!(md_from_html("<a href=\"data:text/html,x\">d</a>"), "d");
        assert_eq!(
            md_from_html("<a href=\"example.com\">site</a>"),
            "[site](https://example.com)"
        );
        assert_eq!(
            md_from_html("<a href=\"https://a.io\">https://a.io</a>"),
            "https://a.io"
        );
    }

    #[test]
    fn entities_are_text_and_code_is_fenced() {
        assert_eq!(
            md_from_html("a &lt;b&gt; &amp; &#65;&#x42; &bogus;"),
            "a <b> & AB &bogus;"
        );
        assert_eq!(md_from_html("<pre>x\ny</pre>"), "```\nx\ny\n```");
        assert_eq!(md_from_html("<code>a`b</code>"), "`ab`");
    }

    #[test]
    fn hostile_input_is_bounded_and_hidden_or_spoofing_text_is_dropped() {
        let deep = "<div><b>".repeat(100_000) + "x";
        assert!(md_from_html(&deep).contains('x'));
        assert_eq!(
            md_from_html("a<span style=\"display:none\">secret</span><p hidden>h</p>b"),
            "ab"
        );
        assert_eq!(md_from_html("a&#x202E;b\u{200b}c"), "abc");
        assert_eq!(md_from_html("<li href=\"x\">i</li>"), "- i");
    }

    #[test]
    fn docs_style_weights_and_a_broken_tail_do_not_panic() {
        assert_eq!(
            md_from_html("<b style=\"font-weight:normal\"><span style=\"font-weight:700\">x</span> y</b>"),
            "**x** y"
        );
        assert_eq!(
            md_from_html("<span style=\"text-decoration:underline line-through\">z</span>"),
            "~~__z__~~"
        );
        assert_eq!(md_from_html("<p>a < b <b"), "a < b <b");
        assert_eq!(md_from_html(""), "");
    }
}

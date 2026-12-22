//! JS regex sources (as in the TS) compiled with `fancy-regex`: `\w \d \b` stay ASCII, `\s` is JS's, `.` stops at all four
//! JS line terminators, and `[\s\S]` is any character. Lookarounds work as in JS; flags `i` and `m` are honoured.
//! shortcut: `(?i)` folds Unicode (ſ matches s, K matches k) where JS without the `u` flag doesn't; only chat text with those letters.

// A port of today's TypeScript, kept close to it so the fixtures match bit for bit.
#![allow(clippy::format_push_string)]

use fancy_regex::Regex;

const WS: &str = r"\t\n\x0B\x0C\r \xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
const W: &str = "0-9A-Za-z_";
const WORD_EDGE: &str = "(?:(?<![0-9A-Za-z_])(?=[0-9A-Za-z_])|(?<=[0-9A-Za-z_])(?![0-9A-Za-z_]))";

/// The Rust regex source for a JS one.
fn translate(src: &str) -> String {
    let mut out = String::new();
    let mut chars = src.chars();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let Some(n) = chars.next() else { break };
                match (n, in_class) {
                    ('w', true) => out.push_str(W),
                    ('w', false) => out.push_str(&format!("[{W}]")),
                    ('d', true) => out.push_str("0-9"),
                    ('d', false) => out.push_str("[0-9]"),
                    ('s', true) => out.push_str(WS),
                    ('s', false) => out.push_str(&format!("[{WS}]")),
                    ('S', false) => out.push_str(&format!("[^{WS}]")),
                    ('b', false) => out.push_str(WORD_EDGE),
                    ('/', _) => out.push('/'),
                    _ => {
                        out.push('\\');
                        out.push(n);
                    }
                }
            }
            '[' if !in_class => {
                // `[\s\S]` (any character, newlines too)
                if src[src.len() - chars.as_str().len() - 1..].starts_with(r"[\s\S]") {
                    for _ in 0..5 {
                        chars.next();
                    }
                    out.push_str(r"(?s:.)");
                } else {
                    in_class = true;
                    out.push('[');
                }
            }
            ']' if in_class => {
                in_class = false;
                out.push(']');
            }
            '.' if !in_class => out.push_str(r"[^\n\r\x{2028}\x{2029}]"),
            _ => out.push(c),
        }
    }
    out
}

/// Compile a JS regex source with its flags (`i`, `m`; `g` is the caller's loop).
pub(crate) fn compile(src: &str, flags: &str) -> Result<Regex, Box<fancy_regex::Error>> {
    let pre: String = ['i', 'm'].iter().filter(|f| flags.contains(**f)).collect();
    let head = if pre.is_empty() {
        String::new()
    } else {
        format!("(?{pre})")
    };
    Regex::new(&format!("{head}{}", translate(src))).map_err(Box::new)
}

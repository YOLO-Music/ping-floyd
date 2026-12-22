//! Syntax colours for ```lang code blocks (`renderer/highlight.ts`). Not a parser: per language one regex of alternatives
//! (comments, its own extras, strings, keywords, numbers, function and type names), leftmost match wins, ties go to the
//! earlier rule. Unknown languages stay plain. The UI turns the tokens into styled spans (text only, never markup).

// A port of today's TypeScript, kept close to it so the fixtures match bit for bit.
#![allow(clippy::many_single_char_names, clippy::too_many_lines)]

use crate::jsre;
use fancy_regex::Regex;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

/// A run of code and its class (`tok-<class>` in the UI), or `None` for plain text.
pub type Token = (Option<&'static str>, String);

enum Str {
    Default,
    Off,
    Src(String),
}

struct Lang {
    c: Option<String>,
    s: Str,
    x: Vec<(&'static str, String)>,
    k: Option<String>,
    f: &'static str,
    n: bool,
    code: bool,
}

const SLASH: &str = r"//[^\n]*|/\*[\s\S]*?\*/";
const BLOCK: &str = r"/\*[\s\S]*?\*/";
const HASH: &str = r"#[^\n]*";
const DQ: &str = r#""(?:\\.|[^"\\\n])*""#;
const SQ: &str = r"'(?:\\.|[^'\\\n])*'";
const BT: &str = r"\x60(?:\\[\s\S]|[^\x60\\])*\x60"; // a JS template string
const NUM: &str = r"\b0[xX][\dA-Fa-f_]+\b|\b\d[\d_]*(?:\.\d+)?(?:[eE][+-]?\d+)?\b";
const CODE: [(&str, &str); 2] = [("fn", r"\b[A-Za-z_]\w*(?=\s*\()"), ("type", r"\b[A-Z][A-Za-z0-9_]*\b")];
const JS: &str = "async await break case catch class const continue debugger default delete do else export extends false finally for from function if import in instanceof let new null of return static super switch this throw true try typeof undefined var void while yield";
const C: &str = "auto break case char const continue default do double else enum extern float for goto if int long register return short signed sizeof static struct switch typedef union unsigned void volatile while bool true false NULL include define";

fn lang(
    c: Option<String>,
    s: Str,
    x: Vec<(&'static str, String)>,
    k: Option<&str>,
    f: &'static str,
    n: bool,
    code: bool,
) -> Lang {
    Lang {
        c,
        s,
        x,
        k: k.map(Into::into),
        f,
        n,
        code,
    }
}
/// The C family: shared rules, its own keywords.
fn c_like(k: &str) -> Lang {
    lang(Some(SLASH.into()), Str::Default, vec![], Some(k), "", true, true)
}
fn plain(c: Option<&str>, x: Vec<(&'static str, String)>, k: Option<&str>, f: &'static str) -> Lang {
    lang(c.map(Into::into), Str::Default, x, k, f, true, false)
}

fn alias(low: &str) -> &str {
    match low {
        "javascript" | "jsx" | "mjs" | "cjs" => "js",
        "typescript" | "tsx" => "ts",
        "python" => "py",
        "xml" | "svg" | "htm" => "html",
        "bash" | "shell" | "zsh" | "console" => "sh",
        "powershell" | "ps1" | "pwsh" => "ps",
        "h" => "c",
        "c++" | "cc" | "hpp" => "cpp",
        "csharp" | "c#" => "cs",
        "golang" => "go",
        "rs" => "rust",
        "kt" => "kotlin",
        "yml" => "yaml",
        "patch" => "diff",
        other => other,
    }
}

fn def(name: &str) -> Option<Lang> {
    let x = |a: &'static str, b: &str| (a, b.to_string());
    Some(match name {
        "js" => lang(
            Some(SLASH.into()),
            Str::Src(format!("{BT}|{DQ}|{SQ}")),
            vec![],
            Some(JS),
            "",
            true,
            true,
        ),
        "ts" => lang(
            Some(SLASH.into()),
            Str::Src(format!("{BT}|{DQ}|{SQ}")),
            vec![],
            Some(&format!(
                "{JS} interface type enum implements private public protected readonly as namespace declare abstract keyof any number string boolean never unknown"
            )),
            "",
            true,
            true,
        ),
        "py" => lang(
            Some(HASH.into()),
            Str::Src(format!(r#""""[\s\S]*?"""|'''[\s\S]*?'''|[rbf]?{DQ}|[rbf]?{SQ}"#)),
            vec![x("attr", r"@[\w.]+")],
            Some(
                "and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return self True try while with yield print",
            ),
            "",
            true,
            true,
        ),
        "json" => lang(
            None,
            Str::Src(DQ.into()),
            vec![x("attr", &format!(r"{DQ}(?=\s*:)"))],
            Some("true false null"),
            "",
            true,
            false,
        ),
        "html" => lang(
            Some(r"<!--[\s\S]*?-->".into()),
            Str::Src(format!("{DQ}|{SQ}")),
            vec![x("keyword", r"<\/?[\w:-]+|\/?>"), x("attr", r"(?<![\w:-])[\w:-]+(?==)")],
            None,
            "",
            false,
            false,
        ),
        "css" => lang(
            Some(BLOCK.into()),
            Str::Default,
            vec![
                x("keyword", r"@[\w-]+|!important"),
                x("attr", r"(?<![\w-])[\w-]+(?=\s*:[^:])"),
                x(
                    "number",
                    r"#[\dA-Fa-f]{3,8}\b|(?<![\w.])-?(?:\d+(?:\.\d+)?|\.\d+)(?:px|em|rem|%|vh|vw|s|ms|deg|fr)?\b",
                ),
            ],
            None,
            "",
            true,
            false,
        ),
        "sh" => plain(
            Some(r"(?<![\w$])#[^\n]*"),
            vec![x("attr", r"\$\{[^}\n]*\}|\$\w+|\$[@#?*!$-]")],
            Some(
                "if then else elif fi for while until do done case esac function in return export local echo exit source cd set unset read shift sudo",
            ),
            "",
        ),
        "ps" => plain(
            Some(r"<#[\s\S]*?#>|#[^\n]*"),
            vec![x("attr", r"\$[\w:]+"), x("fn", r"\b[a-z]+-[a-z]\w*")],
            Some(
                "function param if else elseif foreach for while do switch return try catch finally throw begin process end in",
            ),
            "i",
        ),
        "c" => c_like(C),
        "cpp" => c_like(&format!(
            "{C} class namespace template typename public private protected virtual override new delete this using try catch throw nullptr std"
        )),
        "cs" => c_like(
            "abstract as base bool break byte case catch char class const continue decimal default delegate do double else enum event false finally float for foreach if in int interface internal is lock long namespace new null object out override params private protected public readonly ref return sealed short static string struct switch this throw true try typeof uint ulong using var virtual void while async await get set",
        ),
        "java" => c_like(
            "abstract boolean break byte case catch char class continue default do double else enum extends final finally float for if implements import instanceof int interface long new null package private protected public return short static super switch this throw throws true false try var void while",
        ),
        "go" => c_like(
            "break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var nil true false string int int64 float64 bool error byte rune make len append",
        ),
        "rust" => c_like(
            "as async await break const continue crate else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while i32 i64 u8 u32 u64 usize f64 bool str Some None Ok Err",
        ),
        "kotlin" => c_like(
            "as break class continue do else false for fun if in interface is null object package return super this throw true try typealias val var when while import private public override data",
        ),
        "swift" => c_like(
            "as break case class continue default defer do else enum extension false for func guard if import in init let nil private protocol public return self static struct switch throw throws true try var while",
        ),
        "sql" => lang(
            Some(format!(r"--[^\n]*|{BLOCK}")),
            Str::Src(SQ.into()),
            vec![],
            Some(
                "select from where and or not insert into values update set delete create table index drop alter join left right inner outer on as group by order having limit offset null is in like distinct union all primary key foreign references default exists case when then else end count sum avg min max asc desc integer text varchar",
            ),
            "i",
            true,
            false,
        ),
        "lua" => lang(
            Some(r"--\[\[[\s\S]*?\]\]|--[^\n]*".into()),
            Str::Src(format!(r"\[\[[\s\S]*?\]\]|{DQ}|{SQ}")),
            vec![],
            Some(
                "and break do else elseif end false for function goto if in local nil not or repeat return then true until while",
            ),
            "",
            true,
            true,
        ),
        // the TS's `(?<=^[ \t]*(?:- )?)` is a variable-length lookbehind: here the indent and dash are matched as the
        // group `pre` and handed back as plain text (see `tokens`)
        "yaml" => plain(
            Some(r"(?<!\S)#[^\n]*"),
            vec![x("attr", r"(?<pre>^[ \t]*(?:- )?)[\w.-]+(?=:(?:\s|$))")],
            Some("true false null yes no"),
            "m",
        ),
        "diff" => lang(
            None,
            Str::Off,
            vec![x("add", r"^\+[^\n]*"), x("del", r"^-[^\n]*"), x("meta", r"^@@[^\n]*")],
            None,
            "m",
            false,
            false,
        ),
        _ => return None,
    })
}

struct Grammar {
    classes: Vec<&'static str>,
    re: Regex,
}

fn build(def: Lang) -> Option<Grammar> {
    let default_str = format!("{DQ}|{SQ}");
    let kw = def.k.map(|k| format!(r"\b(?:{})\b", k.replace(' ', "|")));
    let mut rules: Vec<(&'static str, String)> = vec![];
    rules.extend(def.c.map(|c| ("comment", c)));
    rules.extend(def.x);
    match def.s {
        Str::Default => rules.push(("string", default_str)),
        Str::Src(s) => rules.push(("string", s)),
        Str::Off => {}
    }
    rules.extend(kw.map(|k| ("keyword", k)));
    if def.n {
        rules.push(("number", NUM.into()));
    }
    if def.code {
        rules.extend(CODE.iter().map(|(c, s)| (*c, s.to_string())));
    }
    let src = rules
        .iter()
        .enumerate()
        .map(|(i, (_, s))| format!("(?<r{i}>{s})"))
        .collect::<Vec<_>>()
        .join("|");
    // `\b` etc. are translated by jsre, which leaves the named groups alone
    let re = jsre::compile(&src, def.f).ok()?;
    Some(Grammar {
        classes: rules.iter().map(|(c, _)| *c).collect(),
        re,
    })
}

static GRAMMARS: LazyLock<Mutex<HashMap<String, Option<std::sync::Arc<Grammar>>>>> = LazyLock::new(Default::default);

fn grammar(lang: Option<&str>) -> Option<std::sync::Arc<Grammar>> {
    let low = lang.unwrap_or("").to_lowercase();
    let name = alias(&low).to_string();
    let mut cache = GRAMMARS.lock().ok()?;
    cache
        .entry(name.clone())
        .or_insert_with(|| def(&name).and_then(build).map(std::sync::Arc::new))
        .clone()
}

/// `code` as (class, text) runs; an unknown (or missing) language is one plain run.
pub fn tokens(code: &str, lang: Option<&str>) -> Vec<Token> {
    let Some(g) = grammar(lang) else {
        return vec![(None, code.to_string())];
    };
    let mut out: Vec<Token> = vec![];
    let mut last = 0;
    for caps in g.re.captures_iter(code) {
        let Ok(caps) = caps else { break }; // a runaway pattern: the rest stays plain
        let Some(whole) = caps.get(0).filter(|m| !m.as_str().is_empty()) else {
            continue;
        };
        let Some(i) = (0..g.classes.len()).find(|i| caps.name(&format!("r{i}")).is_some()) else {
            continue;
        };
        let class = g.classes[i];
        let start = whole.start() + caps.name("pre").map_or(0, |p| p.as_str().len()); // yaml: the indent and dash before the key
        if start > last {
            out.push((None, code[last..start].to_string()));
        }
        out.push((Some(class), code[start..whole.end()].to_string()));
        last = whole.end();
    }
    if last < code.len() {
        out.push((None, code[last..].to_string()));
    }
    out
}

#[cfg(test)]
// Tests may unwrap: a bad fixture should fail loudly.
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use crate::chat::highlight;
    use crate::testing::ts::same;
    use crate::testing::ts::{load, opt_str};
    use serde_json::{Value, json};

    #[test]
    fn highlight_matches_the_ts() {
        let f = load(include_str!("../../fixtures/highlight.json"));
        for (i, o) in f.as_array().unwrap().iter().map(|c| (&c["in"], &c["out"])) {
            let got: Vec<Value> = highlight::tokens(i[0].as_str().unwrap(), opt_str(&i[1]))
                .into_iter()
                .map(|(c, t)| json!([c, t]))
                .collect();
            same!(Value::Array(got), *o, "{i}");
        }
    }
}

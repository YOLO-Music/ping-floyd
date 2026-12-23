#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::{Block, Names, Span, format};

fn t(s: &str) -> Span {
    Span::Text(s.into())
}

fn one(text: &str) -> Vec<Span> {
    match format(text, Names::default()).as_slice() {
        [Block::Para(s)] => s.clone(),
        other => panic!("not one paragraph: {other:?}"),
    }
}

#[test]
fn marks_and_their_nesting() {
    // the lazy ** closes at the first pair, as today
    assert_eq!(
        one("a **b *c*** d"),
        vec![t("a "), Span::Bold(vec![t("b *c")]), t("* d")]
    );
    assert_eq!(one("**b *c***"), vec![Span::Bold(vec![t("b *c")]), t("*")]);
    assert_eq!(one("**b**"), vec![Span::Bold(vec![t("b")])]);
    assert_eq!(
        one("__u__ ~~s~~"),
        vec![Span::Underline(vec![t("u")]), t(" "), Span::Strike(vec![t("s")])]
    );
    assert_eq!(
        one("*i* _j_"),
        vec![Span::Italic(vec![t("i")]), t(" "), Span::Italic(vec![t("j")])]
    );
    assert_eq!(one("||**x**||"), vec![Span::Spoiler(vec![Span::Bold(vec![t("x")])])]);
    // code first: nothing inside is formatted
    assert_eq!(one("`**x**`"), vec![Span::Code("**x**".into())]);
}

#[test]
fn not_marks_that_only_look_like_them() {
    assert_eq!(one("2 * 3 * 4"), vec![t("2 * 3 * 4")]);
    assert_eq!(one("snake_case_names"), vec![t("snake_case_names")]);
    assert_eq!(
        one("a :b: c"),
        vec![t("a :b: c")],
        "an emoji name is 2 to 32 characters"
    );
}

#[test]
fn links_keep_their_marks_and_lose_trailing_punctuation() {
    assert_eq!(
        one("see https://x.com/a_b_c*d*, ok"),
        vec![
            t("see "),
            Span::Link {
                url: "https://x.com/a_b_c*d*".into(),
                text: "https://x.com/a_b_c*d*".into()
            },
            t(", ok")
        ]
    );
    assert_eq!(
        one("(http://x.io/a)"),
        vec![
            t("("),
            Span::Link {
                url: "http://x.io/a".into(),
                text: "http://x.io/a".into()
            },
            t(")")
        ]
    );
    assert_eq!(one("ftp://x.io"), vec![t("ftp://x.io")]);
}

#[test]
fn a_masked_link_that_looks_like_an_address_shows_the_real_one() {
    assert_eq!(
        one("[my song](https://a.com/s)"),
        vec![Span::Link {
            url: "https://a.com/s".into(),
            text: "my song".into()
        }]
    );
    assert_eq!(
        one("[paypal.com](https://evil.example/x)"),
        vec![Span::Link {
            url: "https://evil.example/x".into(),
            text: "https://evil.example/x".into()
        }]
    );
    assert_eq!(
        one("[x](javascript:alert(1))"),
        vec![t("[x](javascript:alert(1))")],
        "only http(s) targets"
    );
}

#[test]
fn mentions_of_people_here_longest_first_any_case() {
    let names = Names {
        me: "Bob",
        members: &["Ann", "Ann Lee", "Bob"],
    };
    let got = match format("hi @ann lee and @BOB, mail@ann.com @annie @everyone", names).as_slice() {
        [Block::Para(s)] => s.clone(),
        o => panic!("{o:?}"),
    };
    assert_eq!(
        got,
        vec![
            t("hi "),
            Span::Mention {
                name: "ann lee".into(),
                me: false
            },
            t(" and "),
            Span::Mention {
                name: "BOB".into(),
                me: true
            },
            t(", mail@ann.com @annie "),
            Span::Mention {
                name: "everyone".into(),
                me: true
            },
        ]
    );
    assert_eq!(
        one("@ nobody"),
        vec![t("@ nobody")],
        "no names, no mentions (an empty one matches nothing)"
    );
}

#[test]
fn room_links_emoji_and_jam_spots() {
    assert_eq!(
        one(":red_blob: pf:general pf:voice:Lounge pf:general/42 jam:riff-3@12"),
        vec![
            Span::Emoji("red_blob".into()),
            t(" "),
            Span::Channel {
                name: "general".into(),
                voice: false
            },
            t(" "),
            Span::Channel {
                name: "Lounge".into(),
                voice: true
            },
            t(" "),
            Span::Message {
                channel: "general".into(),
                id: 42
            },
            t(" "),
            Span::Jam {
                song: "riff-3".into(),
                bar: 12
            },
        ]
    );
}

#[test]
fn headings_quotes_and_lists() {
    let b = format(
        "# Big\n## mid\ntext *i*\n> q1\n> q2\n- a\n- **b**\n3. x\n4. y",
        Names::default(),
    );
    assert_eq!(
        b,
        vec![
            Block::Heading(1, vec![t("Big")]),
            Block::Heading(2, vec![t("mid")]),
            Block::Para(vec![t("text "), Span::Italic(vec![t("i")])]),
            Block::Quote(vec![Block::Para(vec![t("q1\nq2")])]),
            Block::List {
                start: None,
                items: vec![vec![t("a")], vec![Span::Bold(vec![t("b")])]]
            },
            Block::List {
                start: Some(3),
                items: vec![vec![t("x")], vec![t("y")]]
            },
        ]
    );
    // >>> quotes every line after it; a quote's own lines may be lists
    assert_eq!(
        format(">>> one\n- two", Names::default()),
        vec![Block::Quote(vec![
            Block::Para(vec![t("one")]),
            Block::List {
                start: None,
                items: vec![vec![t("two")]]
            }
        ])]
    );
    assert_eq!(format("#nope", Names::default()), vec![Block::Para(vec![t("#nope")])]);
}

#[test]
fn a_fenced_block_is_its_own_block_with_its_language() {
    assert_eq!(
        format(
            "look:\n```rust\nfn main() {}\n# not a heading\n```\nafter",
            Names::default()
        ),
        vec![
            Block::Para(vec![t("look:")]),
            Block::Code {
                lang: "rust".into(),
                code: "fn main() {}\n# not a heading".into()
            },
            Block::Para(vec![t("\nafter")]),
        ]
    );
    assert_eq!(
        format("```\nplain\n```", Names::default()),
        vec![Block::Code {
            lang: String::new(),
            code: "plain".into()
        }]
    );
}

#[test]
fn plain_text_reads_back() {
    let s = one("**a** `b` ||c|| @x :yo:");
    assert_eq!(super::plain(&s), "a b c @x :yo:");
}

#[test]
fn quotes_nest_three_deep_then_read_as_text() {
    let deep = format!("{}x", "> ".repeat(1999));
    let mut b = format(&deep, Names::default());
    let mut depth = 0;
    while let [Block::Quote(inner)] = b.as_slice() {
        depth += 1;
        b = inner.clone();
    }
    assert_eq!(depth, 3);
    assert!(matches!(b.as_slice(), [Block::Para(_)]));
}

#[test]
fn blocks_serialize_for_the_web_page() {
    let b = format("**hi** [x](https://a.example)", Names::default());
    assert_eq!(
        serde_json::to_value(&b).unwrap(),
        serde_json::json!([{"t":"para","c":[
            {"t":"bold","c":[{"t":"text","c":"hi"}]},
            {"t":"text","c":" "},
            {"t":"link","c":{"url":"https://a.example","text":"x"}}]}])
    );
}

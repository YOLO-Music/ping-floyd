//! The soundboard's MyInstants search (`searchSounds` and `parseSounds` in `shared/rules.ts`): each friend's app plays the
//! MP3 straight from myinstants.com; we host none.
use std::time::Duration;

use serde_json::{Value, json};

use crate::rules::{chat::sound_of, plain_str};

const MYINSTANTS: &str = "https://www.myinstants.com";
const SOUND_RESULTS: usize = 36;

fn entity(m: &str) -> String {
    let body = &m[1..m.len() - 1];
    let cp = if let Some(h) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        u32::from_str_radix(h, 16).ok()
    } else if let Some(d) = body.strip_prefix('#') {
        d.parse::<u32>().ok()
    } else {
        return match body {
            "amp" => "&",
            "quot" => "\"",
            "apos" => "'",
            "lt" => "<",
            "gt" => ">",
            _ => m,
        }
        .to_string();
    };
    cp.and_then(char::from_u32).map_or_else(|| m.to_string(), String::from)
}

fn decode(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match tail.find(';').filter(|j| *j <= 12 && *j > 1) {
            Some(j) if tail[1..j].bytes().all(|c| c.is_ascii_alphanumeric() || c == b'#') => {
                out.push_str(&entity(&tail[..=j]));
                rest = &tail[j + 1..];
            }
            _ => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A MyInstants search page as `[{name, url}]`. Only sound paths make a URL, and we build it, so the page can't point elsewhere.
pub fn parse_sounds(html: &str, base: &str) -> Vec<Value> {
    let mut results: Vec<Value> = vec![];
    for chunk in html.split("class=\"instant\"").skip(1) {
        let path = chunk.find("play('").map_or("", |i| {
            let r = &chunk[i + 6..];
            r.find('\'').map_or("", |j| &r[..j])
        });
        let title = chunk.find("class=\"instant-link").map_or("", |i| {
            let r = &chunk[i + 19..];
            let r = r.find('"').map_or("", |q| &r[q + 1..]);
            let r = r.find('>').map_or("", |g| &r[g + 1..]);
            r.find('<').map_or("", |l| &r[..l])
        });
        let name: String = decode(title)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(40)
            .collect();
        let name = plain_str(&name, 40);
        let url = format!("{base}{path}");
        if let Some(s) = sound_of(&json!({"name": name, "url": url}))
            && !results.iter().any(|r| r.get("url") == s.get("url"))
        {
            results.push(s);
        }
        if results.len() >= SOUND_RESULTS {
            break;
        }
    }
    results
}

fn encode(q: &str) -> String {
    use std::fmt::Write;
    q.bytes().fold(String::new(), |mut s, b| {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            s.push(char::from(b));
        } else {
            let _ = write!(s, "%{b:02X}");
        }
        s
    })
}

/// Search (`q` empty is the US top list). `MYINSTANTS` points tests at a fake.
pub async fn search(q: &str) -> Result<Vec<Value>, String> {
    let base = std::env::var("MYINSTANTS").unwrap_or_else(|_| MYINSTANTS.to_string());
    let url = if q.is_empty() {
        format!("{base}/en/index/us/")
    } else {
        format!("{base}/en/search/?name={}", encode(q))
    };
    let b = base.clone();
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).http_status_as_error(false).build().into();
        // MyInstants answers browsers only
        let res = agent
            .get(&url)
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36")
            .call()
            .map_err(|_| "MyInstants is not answering. Try again.".to_string())?;
        let status = res.status().as_u16();
        if status == 404 {
            return Ok(vec![]); // MyInstants' answer to a search with no results
        }
        if !(200..300).contains(&status) {
            return Err(format!("Sound search failed ({status})."));
        }
        let html = res.into_body().read_to_string().unwrap_or_default();
        Ok(parse_sounds(&html, &b))
    })
    .await
    .unwrap_or_else(|_| Err("MyInstants is not answering. Try again.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_instants() {
        let html = r#"<div class="instant" onclick="play('/media/sounds/bruh.mp3', 1)"><a class="instant-link x" href="/a">Bruh &amp; co &#39;</a></div>
        <div class="instant" onclick="play('/evil/x.js')"><a class="instant-link" href="/">Bad</a></div>"#;
        let r = parse_sounds(html, MYINSTANTS);
        assert_eq!(
            r,
            vec![json!({"name": "Bruh & co '", "url": "https://www.myinstants.com/media/sounds/bruh.mp3"})]
        );
    }
}

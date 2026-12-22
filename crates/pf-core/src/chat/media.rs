//! Which links in a message show as pictures (`pics.ts` `imageOf`/`imagesIn`), what each shows as it loads or fails
//! (`chat.ts` `appendMessage`), and which link gets a preview card (`chat-media.ts` `linkPreview`).
//!
//! Messages stay plain text. An https link to an image shows as the image, loaded by each friend's app straight from
//! that site. A link it can't show directly is looked up by the room server (`Command::Preview`) only for a GIF site
//! or a .gif .gifv .mp4 .webm path; every other link stays a link and is never fetched (a login or reset link would be
//! used up). Not http, not SVG, at most 4 a message.

use std::sync::LazyLock;

use fancy_regex::Regex;
use url::Url;

use crate::helpers::jsre;
use crate::{ImageVm, PreviewVm};

/// At most this many pictures a message.
pub const MAX_PICS: usize = 4;

/// GIF and clip sites (and their subdomains): the only hosts whose links are looked up for a GIF.
pub const GIF_SITES: [&str; 11] = [
    "tenor.com",
    "giphy.com",
    "imgur.com",
    "i.redd.it",
    "preview.redd.it",
    "v.redd.it",
    "gfycat.com",
    "klipy.com",
    "redgifs.com",
    "media.discordapp.net",
    "cdn.discordapp.com",
];

/// A picture in a message: a link's, or a sent picture's preview (`link` empty, `src` its data URL).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)] // pics.ts's flags
pub struct Pic {
    pub link: String,
    /// What to load; `None` while the room server is asked (`ask`).
    pub src: Option<String>,
    pub gif: bool,
    /// A GIF site's clip (mp4/webm), played muted and looped like a GIF.
    pub video: bool,
    pub ask: bool,
    /// A sent picture's file name.
    pub name: String,
    /// The GIF search it came from (`?gq=`), its caption.
    pub q: String,
    /// The site, without `www.`.
    pub host: String,
    /// The size hint (`?ww=&hh=`), 0 when unknown.
    pub w: u32,
    pub h: u32,
}

static RES: LazyLock<Option<[Regex; 6]>> = LazyLock::new(|| {
    let c = |s: &str, f: &str| jsre::compile(s, f).ok();
    Some([
        c(r"https:\/\/\S+", "")?,
        c(r#"[)\]}>.,!?;:'"]+$"#, "")?,
        c(
            r"^((www|m|music)\.)?youtube\.com$|^youtu\.be$|^open\.spotify\.com$|^((www|m)\.)?soundcloud\.com$|^[a-z0-9-]+\.bandcamp\.com$",
            "",
        )?,
        c(r"^\/(?:gifs|stickers)\/(?:[\w-]*-)?([a-zA-Z0-9]{8,})\/?$", "")?,
        c(
            r"^(i\.imgur\.com|(media\d*|i)\.giphy\.com|media\d*\.tenor\.com|\w+\.gfycat\.com)$",
            "",
        )?,
        c(r"^encrypted-tbn\d\.gstatic\.com$|^lh\d\.googleusercontent\.com$", "")?,
    ])
});

fn re(i: usize) -> Option<&'static Regex> {
    RES.as_ref().and_then(|r| r.get(i))
}

fn is(i: usize, s: &str) -> bool {
    re(i).is_some_and(|r| r.is_match(s).unwrap_or(false))
}

/// The `https://…` links in `text`, minus trailing punctuation (the "." of "(see <https://x/a.png>)."), in order.
pub fn links(text: &str) -> Vec<String> {
    let (Some(all), Some(tail)) = (re(0), re(1)) else {
        return vec![];
    };
    all.find_iter(text)
        .filter_map(Result::ok)
        .map(|m| tail.replace(m.as_str(), "").into_owned())
        .collect()
}

/// A link preview card's sites: YouTube, Spotify, SoundCloud, Bandcamp.
pub fn preview_host(host: &str) -> bool {
    is(2, host)
}

/// One of the GIF sites, or a subdomain of one.
pub fn gif_site(host: &str) -> bool {
    GIF_SITES
        .iter()
        .any(|s| host == *s || host.strip_suffix(s).is_some_and(|p| p.ends_with('.')))
}

fn ends_with_any(path: &str, exts: &[&str]) -> bool {
    let p = path.to_ascii_lowercase();
    exts.iter().any(|e| p.ends_with(e))
}

fn gif_lookup(u: &Url) -> bool {
    ends_with_any(u.path(), &[".gif", ".gifv", ".mp4", ".webm"]) || gif_site(u.host_str().unwrap_or(""))
}

/// Image hosts whose links have no extension: Google image results, Google Photos/Drive, X, Unsplash.
fn image_host(u: &Url) -> bool {
    let (host, path) = (u.host_str().unwrap_or(""), u.path());
    (is(5, host) && (host.starts_with("lh") || path == "/images"))
        || (host == "pbs.twimg.com" && path.starts_with("/media/"))
        || (host == "images.unsplash.com" && path.len() > 1)
}

/// pics.ts `imageOf`: the picture an https link shows, or `None` for a link that stays a link.
pub fn image_of(link: &str) -> Option<Pic> {
    let u = Url::parse(link).ok()?;
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    let host = u.host_str().unwrap_or("").to_string();
    let path = u.path().to_string();
    let mut p = Pic {
        link: link.to_string(),
        ..Pic::default()
    };
    let giphy = if host == "giphy.com" || host == "www.giphy.com" {
        re(3)
            .and_then(|r| r.captures(&path).ok().flatten())
            .and_then(|c| c.get(1).map(|m| m.as_str().to_string()))
    } else {
        None
    };
    let clip = |e: &str| ends_with_any(e, &[".mp4", ".webm"]);
    if host == "static.klipy.com" && path.starts_with("/ii/") {
        (p.src, p.gif) = (Some(u.to_string()), true);
    } else if let Some(id) = giphy {
        (p.src, p.gif) = (Some(format!("https://media.giphy.com/media/{id}/giphy.gif")), true);
    } else if host == "i.imgur.com" && is_imgur_gifv(&path) {
        // a .gifv is a page; its .mp4 is the clip
        let stem = path.strip_suffix(".gifv").unwrap_or(&path);
        (p.src, p.gif, p.video) = (Some(format!("https://i.imgur.com{stem}.mp4")), true, true);
    } else if (is(4, &host) && clip(&path))
        || (host == "preview.redd.it"
            && u.query_pairs()
                .find(|(k, _)| k == "format")
                .is_some_and(|(_, v)| v == "mp4"))
    {
        (p.src, p.gif, p.video) = (Some(u.to_string()), true, true);
    } else if host != "tenor.com"
        && host != "www.tenor.com"
        && (ends_with_any(&path, &[".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif"]) || image_host(&u))
    {
        let tenor_or_giphy = ["giphy.com", "tenor.com"]
            .iter()
            .any(|s| host == *s || host.ends_with(&format!(".{s}")));
        (p.src, p.gif) = (Some(u.to_string()), ends_with_any(&path, &[".gif"]) || tenor_or_giphy);
    } else if link.encode_utf16().count() <= 500 && !preview_host(&host) && gif_lookup(&u) {
        (p.ask, p.gif) = (true, true); // a shimmer until it's found
    } else {
        return None;
    }
    let param = |k: &str| u.query_pairs().find(|(n, _)| n == k).map(|(_, v)| v.into_owned());
    let size = |k: &str| param(k).and_then(|v| js_number(&v)).filter(|n| *n > 0.0 && *n < 5000.0);
    // a fractional hint (JS keeps 12.5) rounds here: the UI only reserves room with it
    (p.w, p.h) = (
        size("ww").map_or(0, |n| n.round() as u32),
        size("hh").map_or(0, |n| n.round() as u32),
    );
    if p.gif {
        p.q = param("gq").map_or_else(String::new, |q| q.trim().chars().take(100).collect());
    }
    p.host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    Some(p)
}

/// `^\/\w+\.gifv$`
fn is_imgur_gifv(path: &str) -> bool {
    path.strip_prefix('/')
        .and_then(|p| p.strip_suffix(".gifv"))
        .is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

/// JS `Number(s)` for a query value: blank is 0, else a decimal (hex and Infinity don't matter for a size).
fn js_number(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        Some(0.0)
    } else {
        s.parse().ok().filter(|n: &f64| n.is_finite())
    }
}

/// pics.ts `imagesIn`: up to 4 pictures for a message's links, each link once.
pub fn images_in(text: &str) -> Vec<Pic> {
    let mut seen: Vec<String> = vec![];
    for l in links(text) {
        if !seen.contains(&l) {
            seen.push(l);
        }
    }
    seen.iter()
        .filter(|l| l.encode_utf16().count() <= 1000)
        .filter_map(|l| image_of(l))
        .take(MAX_PICS)
        .collect()
}

/// A message's pictures: its sent picture first (a JPEG or GIF data URL), then its image links; at most 4.
pub fn pics_of(text: &str, image: Option<&ImageVm>) -> Vec<Pic> {
    let sent =
        image.filter(|i| i.src.starts_with("data:image/jpeg;base64,") || i.src.starts_with("data:image/gif;base64,"));
    sent.map(|i| Pic {
        src: Some(i.src.clone()),
        gif: i.src.starts_with("data:image/gif"),
        w: i.w.unwrap_or(0),
        h: i.h.unwrap_or(0),
        // its `📎 name (size)` line
        name: (text.strip_prefix("📎 "))
            .and_then(|t| t.lines().next()?.rsplit_once(" ("))
            .map_or_else(String::new, |(name, _)| name.to_owned()),
        ..Pic::default()
    })
    .into_iter()
    .chain(images_in(text))
    .take(MAX_PICS)
    .collect()
}

/// A message that is only image links shows only the pictures (its text comes back if one fails).
pub fn only_links(text: &str) -> bool {
    let n = images_in(text).len();
    let Some(all) = re(0) else { return false };
    n > 0 && n == all.find_iter(text).count() && all.replace_all(text, "").trim().is_empty()
}

/// chat-media.ts `linkPreview`: the first YouTube, Spotify, SoundCloud or Bandcamp link, for its card.
pub fn preview_link(text: &str) -> Option<String> {
    links(text).into_iter().find(|l| {
        l.encode_utf16().count() <= 500
            && Url::parse(l)
                .ok()
                .and_then(|u| u.host_str().map(preview_host))
                .unwrap_or(false)
    })
}

/// A preview card's site name and its colour bar (chat-media.ts `PREVIEW_LOOK`).
pub fn preview_look(provider: &str) -> Option<(&'static str, u32)> {
    Some(match provider {
        "youtube" => ("YouTube", 0x00ff_0000),
        "spotify" => ("Spotify", 0x001d_b954),
        "soundcloud" => ("SoundCloud", 0x00ff_5500),
        "bandcamp" => ("Bandcamp", 0x001d_a0c3),
        _ => return None,
    })
}

/// What a picture shows now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// Load and draw `src` (`w`, `h`: a size hint to reserve, 0 when unknown).
    Picture { src: String, video: bool, w: u32, h: u32 },
    /// Ask the room server about the link (send `Command::Preview { url: link }`), and shimmer meanwhile.
    Ask(String),
    /// Asked: a shimmer in its place.
    Shimmer,
    /// It didn't load: an image-off placeholder with its site, and the message's text back.
    Off,
    /// A looked-up link with no GIF: no picture, and the message's text back.
    Gone,
}

impl Shown {
    /// The message's text must show again (it was hidden for an only-pictures message).
    pub fn text_back(&self) -> bool {
        matches!(self, Self::Off | Self::Gone)
    }
}

/// chat.ts `appendMessage`'s picture flow: `preview` is the room server's answer for the link, `failed` says whether
/// a source didn't load. A .gif link that fails, or a link to look up, asks once whether its page has a GIF.
pub fn shown(pic: &Pic, preview: Option<&PreviewVm>, failed: impl Fn(&str) -> bool) -> Shown {
    let picture = |src: &str, video, w, h| Shown::Picture {
        src: src.to_string(),
        video,
        w,
        h,
    };
    match &pic.src {
        Some(s) if !failed(s) => return picture(s, pic.video, pic.w, pic.h),
        Some(_) if !pic.gif || pic.link.is_empty() => return Shown::Off,
        _ => {}
    }
    match preview {
        None => Shown::Ask(pic.link.clone()),
        Some(PreviewVm::Loading) => Shown::Shimmer,
        Some(PreviewVm::Card(p))
            if p.provider == "gif" && p.thumb.as_deref().is_some_and(|t| t.starts_with("https://")) =>
        {
            let thumb = p.thumb.as_deref().unwrap_or_default();
            let sized = p.w.unwrap_or(0) > 0 && p.h.unwrap_or(0) > 0;
            let (w, h) = if sized {
                (p.w.unwrap_or(0), p.h.unwrap_or(0))
            } else {
                (0, 0)
            };
            if failed(thumb) {
                Shown::Off
            } else {
                picture(thumb, p.video == Some(true), w, h)
            }
        }
        Some(_) if pic.src.is_some() => Shown::Off,
        Some(_) => Shown::Gone,
    }
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;

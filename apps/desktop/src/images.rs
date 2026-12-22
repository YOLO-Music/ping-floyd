//! Pictures in chat, loaded off the UI thread: a `data:` URL decoded here, an https one fetched (no referrer, https
//! only, redirects too, 16 MB at most) and decoded by GPUI's decoder, then kept in a small cache by its source.
//! Nothing is stored on disk; each friend's app loads a link's picture from its site, as today.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Context as _, bail};
use base64::Engine as _;
use gpui::{AppContext as _, Context, ImageDecodeLimits, RenderImage, Size};

/// A picture's bytes past this are refused (today's previews are ≤ 100 KB; GIFs a few MB).
const MAX_BYTES: u64 = 16 << 20;
/// The most a picture may take once decoded (4 bytes a pixel).
const MAX_DECODED: u64 = 64 << 20;
/// Sources kept.
const KEEP: usize = 200;

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .https_only(true)
        .build()
        .into()
});

/// A source's state.
pub(crate) enum Load {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

/// The cache, by source (`data:` or `https:` URL).
#[derive(Default)]
pub(crate) struct Images {
    map: HashMap<String, Load>,
    order: VecDeque<String>,
}

impl Images {
    pub(crate) fn get(&self, src: &str) -> Option<&Load> {
        self.map.get(src)
    }

    pub(crate) fn failed(&self, src: &str) -> bool {
        matches!(self.map.get(src), Some(Load::Failed))
    }

    /// Starts loading `src` once; `cache` finds this cache in the entity that owns it, which is notified when done.
    pub(crate) fn want<T: 'static>(&mut self, src: &str, cx: &mut Context<T>, cache: fn(&mut T) -> &mut Self) {
        if self.map.contains_key(src) {
            return;
        }
        // shortcut: an evicted picture leaves its atlas tiles until the window closes; drop them if memory shows it
        while self.order.len() >= KEEP {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.map.insert(src.to_string(), Load::Loading);
        self.order.push_back(src.to_string());
        let decoder = cx.image_decoder().clone();
        let src = src.to_string();
        cx.spawn(async move |this, cx| {
            let s = src.clone();
            let got = cx
                .background_spawn(async move {
                    let bytes = fetch(&s)?;
                    let limits = ImageDecodeLimits {
                        max_image_bytes: MAX_DECODED,
                        max_frame_bytes: MAX_DECODED,
                    };
                    decoder.decode(&bytes, None, limits)?.context("not a picture")
                })
                .await;
            let load = match got {
                Ok(img) => Load::Ready(Arc::new(img)),
                Err(e) => {
                    tracing::debug!("picture {}: {e:#}", short(&src));
                    Load::Failed
                }
            };
            this.update(cx, |t, cx| {
                let c = cache(t);
                // evicted meanwhile: dropped
                if let Some(slot) = c.map.get_mut(&src) {
                    *slot = load;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

/// Whether a picture someone else sent is small enough to hand to GPUI's `img()`, which decodes up to 512 MB. Reads
/// only its header.
// shortcut: one frame's size; a small animation with very many frames still decodes them all
pub(crate) fn fits(bytes: &[u8]) -> bool {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .is_some_and(|(w, h)| u64::from(w) * u64::from(h) * 4 <= MAX_DECODED)
}

/// The natural size of a loaded picture, in pixels.
pub(crate) fn size_of(img: &RenderImage) -> Size<f32> {
    let s = img.size(0);
    Size {
        width: s.width.0.max(1) as f32,
        height: s.height.0.max(1) as f32,
    }
}

/// A source for the log: a data URL's head, never its bytes.
fn short(src: &str) -> &str {
    src.get(..60).unwrap_or(src)
}

/// A GIF site's clip that loads as its `.gif` twin (Imgur, Giphy); other clips can't be shown yet.
pub(crate) fn has_gif_twin(src: &str) -> bool {
    loadable(src) != src
}

/// What to fetch for `src`. shortcut: GPUI plays no video, so a GIF site's clip loads as its `.gif` twin where the
/// site has one (Imgur, Giphy); others show the placeholder. Play the clip when GPUI gets video.
fn loadable(src: &str) -> String {
    let twin = src.starts_with("https://i.imgur.com/") || src.contains(".giphy.com/");
    match src.strip_suffix(".mp4") {
        Some(stem) if twin => format!("{stem}.gif"),
        _ => src.to_string(),
    }
}

fn fetch(src: &str) -> anyhow::Result<Vec<u8>> {
    if let Some(rest) = src.strip_prefix("data:") {
        let (_, b64) = rest.split_once(";base64,").context("a data URL that isn't base64")?;
        return Ok(base64::engine::general_purpose::STANDARD.decode(b64)?);
    }
    if !src.starts_with("https://") {
        bail!("only https pictures");
    }
    let mut r = AGENT.get(&loadable(src)).call()?;
    Ok(r.body_mut().with_config().limit(MAX_BYTES).read_to_vec()?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn data_urls_decode_here_and_only_https_goes_out() {
        assert_eq!(fetch("data:image/gif;base64,R0lG").unwrap(), b"GIF");
        assert!(fetch("data:image/gif,GIF").is_err());
        assert!(fetch("http://x.io/a.png").is_err());
        assert!(fetch("file:///etc/passwd").is_err());
    }

    #[test]
    fn a_gif_sites_clip_loads_as_its_gif() {
        assert_eq!(loadable("https://i.imgur.com/abc.mp4"), "https://i.imgur.com/abc.gif");
        assert_eq!(
            loadable("https://media2.giphy.com/media/x/giphy.mp4"),
            "https://media2.giphy.com/media/x/giphy.gif"
        );
        assert_eq!(loadable("https://x.io/a.mp4"), "https://x.io/a.mp4");
        assert_eq!(loadable("https://x.io/a.png"), "https://x.io/a.png");
        assert!(has_gif_twin("https://i.imgur.com/abc.mp4") && !has_gif_twin("https://media.tenor.com/a.mp4"));
    }
}

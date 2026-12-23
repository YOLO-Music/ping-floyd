//! A posted file's card: its name, preview and player.
use super::*;
use crate::widgets::motion;
use crate::widgets::tokens::{self as t, u};
use gpui::rgba;

/// `m:ss` (or `h:mm:ss`).
pub(super) fn length(secs: f64) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The player's place: `0:12 / 0:42`, and whether it's paused (frames at 48 kHz).
pub(super) fn player_text(at: usize, frames: usize, paused: bool) -> String {
    let at = format!(
        "{} / {}",
        length(at as f64 / 48_000.0),
        length(frames as f64 / 48_000.0)
    );
    if paused { format!("{at} · paused") } else { at }
}

/// A picture by its name: these get a preview.
/// A pasted bitmap as a PNG.
pub(super) fn as_png(bmp: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory_with_format(bmp, image::ImageFormat::Bmp).ok()?;
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}

pub(super) fn is_picture(name: &str) -> bool {
    kind_of(name).starts_with("image/")
}

/// A MIME type by extension, for the sender's `{type}` line (a browser's `File.type`); empty when unknown.
pub(super) fn kind_of(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg" | "oga" | "opus") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        Some("aif" | "aiff") => "audio/aiff",
        Some("mp4" | "m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("txt") => "text/plain",
        _ => "",
    }
}

/// A picture's preview for the chat message (files.ts `previewOf`): a GIF small enough goes as itself, so it
/// animates; else a JPEG of up to 800 px under the room's 100 KB, transparency over the chat's colour. With its size
/// as drawn (≤ 800 px). `None`: not a picture this can read (HEIC), or it never fits.
#[must_use]
pub(in crate::views) fn preview_of(bytes: &[u8]) -> Option<(String, u32, u32)> {
    use base64::Engine as _;
    use image::ImageDecoder as _;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    if reader.format() == Some(image::ImageFormat::Gif) && bytes.len() < GIF_AS_IS {
        let (w, h) = reader.into_dimensions().ok()?;
        let (w, h) = fit(w, h, 800);
        return Some((format!("data:image/gif;base64,{}", b64(bytes)), w, h));
    }
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    for (max, q) in PREVIEW_STEPS {
        let (w, h) = fit(img.width(), img.height(), max);
        let small = img
            .resize_exact(w, h, image::imageops::FilterType::Triangle)
            .into_rgba8();
        // JPEG has no transparency: over the chat's dark grey, as today
        let bg = [0x2b_u32, 0x2d, 0x31];
        let rgb = image::RgbImage::from_fn(w, h, |x, y| {
            let p = small.get_pixel(x, y).0;
            let a = u32::from(p[3]);
            image::Rgb(std::array::from_fn(|i| {
                ((u32::from(p[i]) * a + bg[i] * (255 - a)) / 255) as u8
            }))
        });
        let mut out = Cursor::new(Vec::new());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q)
            .encode_image(&rgb)
            .ok()?;
        let url = format!("data:image/jpeg;base64,{}", b64(&out.into_inner()));
        if url.len() <= PREVIEW_MAX {
            return Some((url, w, h));
        }
    }
    None
}

/// A file on its way to the room: its card, with how far it is in the status line.
pub(super) fn uploading(id: &str, name: &str, size: &str, pct: Option<u8>) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    let status = pct.map_or_else(|| "Uploading".to_string(), |n| format!("Uploading {n}%"));
    let meta = div()
        .min_w(gpui::px(0.))
        .flex_1()
        .text_size(t::FS_SM)
        .text_color(rgb(p.muted))
        .child(
            div()
                .truncate()
                .text_size(t::FS_BASE)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child(name.to_owned()),
        )
        .child(format!("{size} · {status}"));
    div()
        .id(SharedString::from(format!("upload-{id}")))
        .role(Role::Status)
        .aria_label(SharedString::from(format!("{status}: {name}")))
        .flex()
        .items_center()
        .gap(t::S_3)
        .max_w(u(432.))
        .mb(t::S_2)
        .py(u(10.))
        .px(t::S_3)
        .rounded(t::R_MD)
        .shadow(t::elev_1())
        .bg(rgb(p.panel))
        .child(crate::widgets::icon("file-card", 30., rgb(p.muted)))
        .child(meta)
}

/// A file's card under its message (files.ts `fileCard`): its icon, name and size, a status line, and Download on
/// others' (friends fetch it from you). A picture with a preview: the preview is the attachment and this its caption,
/// without the icon. Names come from other people: text only.
#[allow(clippy::too_many_lines)] // one card
pub(in crate::views) fn file_card(
    m: &MessageVm,
    f: &FileVm,
    cards: &Cards,
    this: &WeakEntity<Shell>,
    // the pointer is on the message: a picture's Download shows
    hovered: bool,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> AnyElement {
    let p = pal();
    let pic = m.image.is_some();
    let audio = rules::is_audio(&f.name);
    let video = rules::is_video(&f.name);
    let plays = clip::plays_here(&f.name);
    let shown = cards.clip.as_ref().filter(|c| c.id == f.id);
    let playing = cards.playing.as_ref().filter(|(id, ..)| *id == f.id);
    // an audio file's own player shows its time; a video's is on its status line
    let status = playing
        .filter(|_| !audio)
        .map(|(_, at, frames, paused)| player_text(*at, *frames, *paused))
        .or_else(|| shown.filter(|c| c.paused).map(|_| "Paused".to_string()))
        .or_else(|| cards.notes.get(&f.id).cloned())
        .or_else(|| cards.status.get(&f.id).map(status_text))
        .unwrap_or_else(|| {
            if f.drive.is_some() {
                "Kept in the room's Drive".into()
            } else if m.mine && f.stored.is_none() && cards.mine.contains(&f.id) {
                "Stays available while you're in the room".into()
            } else {
                String::new()
            }
        });
    // on a room server: stored, or (too big, the room was full) straight from its sender, and the card says which
    let chip = if f.stored.is_some() {
        Some((
            "In the room",
            "Stored in the room for 30 days (pinned: until unpinned): anyone here can download it.",
        ))
    } else if cards.room_files && f.drive.is_none() {
        Some((
            "Direct",
            "Not stored in the room: it downloads straight from its sender while they're in the room.",
        ))
    } else {
        None
    };
    let tip = if f.stored.is_some() {
        format!(
            "Stored in the room: it downloads from there, whether {} here or not.",
            if m.mine {
                "you are".to_string()
            } else {
                format!("{} is", m.name)
            }
        )
    } else if f.drive.is_some() {
        "Kept in the room's Google Drive: it downloads from there once its sender has left.".to_string()
    } else if m.mine {
        "Friends download it from you while you stay in the room.".to_string()
    } else {
        format!("Downloads straight from {} while they're in the room.", m.name)
    };
    // size, where it comes from, how a download goes: one line
    let line = div()
        .flex()
        .flex_wrap()
        .items_center()
        .child(f.size.clone())
        .when_some(chip, |d, (text, why)| {
            d.child(
                div()
                    .id(SharedString::from(format!("file-chip-{}", f.id)))
                    .ml(u(6.))
                    .px(u(6.))
                    .rounded_full()
                    .bg(rgba(p.wash_2))
                    .text_size(t::FS_XS)
                    .line_height(u(16.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .tooltip(crate::views::call_view::tip(why))
                    .child(text),
            )
        })
        .when(!status.is_empty(), |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("file-status-{}", f.id)))
                    .role(Role::Status)
                    .aria_label(status.clone())
                    .child(format!("\u{a0}· {status}")),
            )
        });
    // where it downloads from is about the file: on its name and size, never over the card's own buttons
    let meta = div()
        .id(SharedString::from(format!("file-about-{}", f.id)))
        .tooltip(crate::views::call_view::tip(tip))
        .flex()
        .flex_col()
        .min_w(gpui::px(0.))
        .flex_1()
        .text_size(if pic { t::FS_XS } else { t::FS_SM })
        .text_color(rgb(p.muted))
        .child(
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(if pic { t::FS_SM } else { t::FS_BASE })
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(p.text))
                .child(f.name.clone()),
        )
        .child(line);
    let mut card = div()
        .id(SharedString::from(format!("file-{}-{}", m.key, f.id)))
        .flex()
        .items_center()
        .map(|d| {
            if pic {
                d.gap(t::S_1).max_w(u(320.))
            } else {
                d.gap(t::S_3)
                    .max_w(u(432.))
                    .mt(t::S_1)
                    .py(u(10.))
                    .pl(t::S_3)
                    .pr(t::S_2)
                    .rounded(t::R_MD)
                    .shadow(t::elev_1())
                    .bg(rgb(p.panel))
                    .child(crate::widgets::icon(
                        // `.file-card > .icon { stroke-width: 1.5 }`
                        if audio {
                            "file-audio-card"
                        } else if video {
                            "video-card"
                        } else {
                            "file-card"
                        },
                        30.,
                        rgb(p.muted),
                    ))
            }
        })
        .child(meta);
    if plays && !audio {
        let on = playing.is_some_and(|(.., paused)| !paused) || shown.is_some_and(|c| !c.paused);
        card = card.child(play_button(m, f, on, this));
    }
    if !m.mine || f.stored.is_some() {
        let (t, from, file) = (this.clone(), m.from.clone(), f.clone());
        let busy = matches!(cards.status.get(&f.id), Some(Status::Connecting | Status::Progress(_)));
        let get = icon_btn_sized(
            SharedString::from(format!("file-get-{}", f.id)),
            "download",
            format!("Download {}", f.name),
            None,
            18.,
        )
        .when(busy, |b| b.opacity(0.5))
        .on_click(move |_, _, cx| {
            if !busy {
                t.update(cx, |s, cx| s.download(from.clone(), &file, cx)).ok();
            }
        });
        card = if pic {
            // a sent picture's Download fades in with the pointer
            let id = SharedString::from(format!("file-get-fade-{}", f.id));
            let show = if hovered || busy { 1. } else { 0. };
            card.child(motion::tween(id, show, motion::T_1, move |a| {
                div().opacity(a).child(get).into_any_element()
            }))
        } else {
            card.child(get)
        };
    }
    // Keep in the room's Drive (a room with a linked Google Drive): our own file, not yet stored or kept
    if m.mine && f.stored.is_none() && f.drive.is_none() && cards.drive_linked && cards.keepable.contains(&f.id) {
        let (t, file) = (this.clone(), f.clone());
        card = card.child(
            icon_btn_sized(
                SharedString::from(format!("file-keep-{}", f.id)),
                "upload",
                format!("Keep {} in the room's Drive", f.name),
                None,
                18.,
            )
            .on_click(move |_, _, cx| {
                t.update(cx, |s, cx| s.keep(&file, cx)).ok();
            }),
        );
    }
    // `.file-card > .riff` and `> video`: the player is the card's second row, 8px under (12px between columns)
    if audio || shown.is_some() {
        card = card.gap_y(t::S_2);
    }
    if audio {
        card = card.flex_wrap().child(audio_player(m, f, cards, this));
    }
    if let Some(c) = shown {
        let video = clip::clip_view(c, &f.name, this, window, cx);
        card = card.flex_wrap().child(div().w_full().child(video));
    }
    card.into_any_element()
}

/// Where the player of `id`, `secs` long, stands (seconds, and 0 to 1 along it): where it plays, else where a click
/// on its waveform cued it.
pub(super) fn place(cards: &Cards, id: &str, secs: f64) -> (f64, f32) {
    if let Some((_, at, ..)) = cards.playing.as_ref().filter(|(p, ..)| p == id) {
        let at = *at as f64 / 48_000.;
        return (at, if secs > 0. { (at / secs) as f32 } else { 0. });
    }
    let cued = cards.cued.as_ref().filter(|(c, _)| c == id).map_or(0., |(_, f)| *f);
    (f64::from(cued) * secs, cued)
}

/// Play, the waveform and the time, under an audio file's name (files.ts `audioFile`).
fn audio_player(m: &MessageVm, f: &FileVm, cards: &Cards, this: &WeakEntity<Shell>) -> gpui::Div {
    let playing = cards.playing.as_ref().filter(|(id, ..)| *id == f.id);
    let (peaks, secs) = cards
        .waves
        .get(&f.id)
        .map_or((&[][..], 0.), |(p, s)| (p.as_slice(), *s));
    let (at, frac) = place(cards, &f.id, secs);
    let on = playing.is_some_and(|(.., paused)| !paused);
    let (t, id) = (this.clone(), f.id.clone());
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(t::S_2)
        .child(play_button(m, f, on, this))
        .child(
            super::super::player::wave(&f.id, "Position", peaks, frac, move |to, cx| {
                t.update(cx, |s, cx| s.player_seek_to(&id, to, cx)).ok();
            })
            .flex_1(),
        )
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(t::FS_SM)
                .text_color(rgb(pal().muted))
                .font_features(crate::views::rich::tabular())
                .child(super::super::player::times(at, secs)),
        )
}

/// The player's Play (Pause while it plays); ← and → seek 5 s.
pub(super) fn play_button(
    m: &MessageVm,
    f: &FileVm,
    on: bool,
    this: &WeakEntity<Shell>,
) -> crate::widgets::motion::Eased {
    let (t, from, file) = (this.clone(), m.from.clone(), f.clone());
    let (icon, label) = if on { ("pause", "Pause") } else { ("play", "Play") };
    let (keys, id) = (this.clone(), f.id.clone());
    let (name, label) = (format!("file-play-{}", f.id), format!("{label} {}", f.name));
    // an audio player's is the riff's round one; a video's is a quiet icon beside Download
    if rules::is_audio(&f.name) {
        super::super::player::round_play(name, label.into(), icon)
    } else {
        icon_btn_sized(SharedString::from(name), icon, label, None, 18.)
    }
    .aria_keyshortcuts("ArrowLeft ArrowRight")
    .on_click(move |_, _, cx| {
        t.update(cx, |s, cx| s.play(from.clone(), &file, cx)).ok();
    })
    .on_key_down(move |e: &gpui::KeyDownEvent, _, cx| {
        let secs = match e.keystroke.key.as_str() {
            "left" => -5.,
            "right" => 5.,
            _ => return,
        };
        keys.update(cx, |s, cx| s.player_seek(&id, secs, cx)).ok();
        cx.stop_propagation();
    })
}

/// A download's status line (files.ts' words).
pub(super) fn status_text(s: &Status) -> String {
    match s {
        Status::Connecting => "Connecting…".into(),
        Status::Progress(pct) => format!("Downloading {pct}%"),
        Status::Saved => "Downloaded".into(),
        Status::Fetched => String::new(), // the player's: it says the rest
        Status::Failed(why) => format!("{}. Try again", why.text()),
    }
}

//! Files in chat (#998, chat.md "Files in chat", today's files.ts): the paperclip, a drop on the chat and a paste
//! into the message box send a file; the chat shows it as a card (icon, name, size, a status line, Download on
//! others'), or a picture's caption under its preview. Friends download it straight from the sender (`crate::files`),
//! into a file the user picks. An audio file's card has a player, which decodes it.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, ClipboardEntry, ClipboardItem, Context, ExternalPaths, InteractiveElement,
    IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, WeakEntity, div,
    prelude::FluentBuilder as _, rgb,
};
use pf_core::chat::files::{self as rules, GIF_AS_IS, PREVIEW_MAX, PREVIEW_STEPS, fit};
use pf_core::{Command, FileVm, MessageVm};
use pf_rtc::transfer::FILE_MAX;
use pf_rtc::{Data, Dest, FileInput, Shared};

use super::{Shell, pal};
use crate::files::{FilesView, Status, safe_name};
use crate::widgets::a11y::focus_ring;

/// A friend's audio file is fetched into memory for the player up to this (today's `PLAY_MAX`).
const PLAY_MAX: u64 = 200_000_000;
/// A picture over this isn't decoded for its preview (a big photo is hundreds of MB decoded); it goes as a file.
const PREVIEW_READ_MAX: u64 = 50 << 20;

/// What the cards draw, shared with the chat's rows.
#[derive(Clone, Default)]
pub(super) struct Cards {
    /// Each download's progress, by file id.
    status: BTreeMap<String, Status>,
    /// Ours, shared this run (an older copy's are gone: ids are per run).
    mine: HashSet<String>,
    /// A card's own word (they left, the player's).
    notes: HashMap<String, String>,
}

/// The files' state on the shell.
#[derive(Default)]
pub(super) struct FilesUi {
    view: Option<FilesView>,
    pub(super) cards: Rc<Cards>,
    /// Ours by id, for our own player.
    data: HashMap<String, Data>,
    /// Fetched for the player, not saved: decoded once they arrive.
    to_play: HashSet<String>,
}

impl Shell {
    /// Wires the files in (`None`: no transfers, as in tests).
    pub(super) fn start_files(&mut self, view: Option<FilesView>, cx: &mut Context<Self>) {
        let Some(view) = view else { return };
        let mut status = view.status.clone();
        cx.spawn(async move |this, cx| {
            while status.changed().await.is_ok() {
                let s = status.borrow_and_update().clone();
                if this.update(cx, |sh, cx| sh.files_changed(s, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.files_ui.view = Some(view);
    }

    fn files_changed(&mut self, status: BTreeMap<String, Status>, cx: &mut Context<Self>) {
        for (id, s) in &status {
            if let Status::Fetched(bytes) = s
                && self.files_ui.to_play.remove(id)
            {
                self.decode_for_player(id.clone(), bytes.to_vec(), cx);
            }
        }
        Rc::make_mut(&mut self.files_ui.cards).status = status;
        cx.notify();
    }

    fn note(&mut self, id: &str, text: impl Into<String>, cx: &mut Context<Self>) {
        Rc::make_mut(&mut self.files_ui.cards)
            .notes
            .insert(id.to_owned(), text.into());
        cx.notify();
    }

    /// The paperclip: pick files to send.
    pub(super) fn pick_files(cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Send".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                this.update(cx, |s, cx| s.share_paths(&paths, cx)).ok();
            }
        })
        .detach();
    }

    /// Files dropped on the chat or pasted: each sent (not while a dialog is open: a picture dropped on the profile
    /// is never posted).
    pub(super) fn share_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        for p in paths {
            let Ok(meta) = std::fs::metadata(p) else { continue };
            if !meta.is_file() {
                continue;
            }
            let name = p
                .file_name()
                .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
            self.share(&name, meta.len(), Data::Path(p.clone()), cx);
        }
    }

    /// A paste with no text into the message box: a screenshot or copied picture, or copied files.
    pub(super) fn paste_files(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) {
        for e in item.entries() {
            match e {
                ClipboardEntry::Image(img) => {
                    let ext = img
                        .format
                        .mime_type()
                        .rsplit('/')
                        .next()
                        .unwrap_or("png")
                        .replace("svg+xml", "svg");
                    let bytes: Arc<[u8]> = img.bytes.clone().into();
                    self.share(&format!("image.{ext}"), bytes.len() as u64, Data::Bytes(bytes), cx);
                }
                ClipboardEntry::ExternalPaths(p) => self.share_paths(p.paths(), cx),
                ClipboardEntry::String(_) => {}
            }
        }
    }

    /// Shares a file in the open channel: its preview first, off the UI thread, then the message.
    fn share(&mut self, name: &str, size: u64, data: Data, cx: &mut Context<Self>) {
        let name = pf_proto::un_bidi(name);
        let dm = self.people_ui.dm.clone();
        if dm.is_none() && size > FILE_MAX {
            self.notice = Some(format!("{name} is over 1 GB, too big to send here."));
            return cx.notify();
        }
        let channel = self.chat.channels.get(self.channel).map(|c| c.name.clone());
        let picture = is_picture(&name) && size <= PREVIEW_READ_MAX;
        let read = data.clone();
        let preview = cx.background_spawn(async move {
            if !picture {
                return None;
            }
            let bytes = match read {
                Data::Path(p) => std::fs::read(p).ok()?,
                Data::Bytes(b) => b.to_vec(),
            };
            preview_of(&bytes)
        });
        cx.spawn(async move |this, cx| {
            let preview = preview.await;
            this.update(cx, |s, cx| {
                if let Some(to) = dm {
                    // a DM is never stored and has no file to download: only a GIF small enough to go whole
                    if let Some((src, w, h)) = preview.filter(|(src, ..)| src.starts_with("data:image/gif")) {
                        s.send_command(Command::SendDm {
                            to,
                            text: format!("📎 {name} ({})", rules::file_size(size)),
                            image: Some(src),
                            w: Some(w),
                            h: Some(h),
                        });
                    } else {
                        s.notice = Some(
                            "Only a GIF under 75 KB goes in a direct message: other files go in a text channel.".into(),
                        );
                        cx.notify();
                    }
                    return;
                }
                let Some(channel) = channel else { return };
                let id = rules::new_id();
                let shared = Shared {
                    name: name.clone(),
                    size,
                    kind: kind_of(&name).into(),
                    data: data.clone(),
                };
                if let Some(v) = &s.files_ui.view {
                    let _ = v.inputs.send(FileInput::Share {
                        id: id.clone(),
                        file: shared,
                    });
                }
                s.files_ui.data.insert(id.clone(), data);
                Rc::make_mut(&mut s.files_ui.cards).mine.insert(id.clone());
                let text = rules::message(&name, size, &id);
                s.send_command(match preview {
                    Some((image, w, h)) => Command::SendImage {
                        channel,
                        text,
                        image,
                        w: Some(w),
                        h: Some(h),
                    },
                    None => Command::SendChat {
                        channel,
                        text,
                        reply: None,
                    },
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Download: into a file the user picks (Downloads by default), straight from its sender while they're here.
    fn download(&mut self, from: Option<pf_proto::MemberId>, f: &FileVm, cx: &mut Context<Self>) {
        let Some(from) = from.filter(|id| self.people.members.iter().any(|p| p.id == *id && !p.ghost)) else {
            return self.note(&f.id, "They left: ask them to send it again", cx);
        };
        Rc::make_mut(&mut self.files_ui.cards).notes.remove(&f.id);
        let at = cx.prompt_for_new_path(&crate::jam_export::downloads(), Some(&safe_name(&f.name)));
        let (id, name) = (f.id.clone(), f.name.clone());
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = at.await {
                this.update(cx, |s, _| {
                    if let Some(v) = &s.files_ui.view {
                        let to = Dest::Disk(path);
                        let _ = v.inputs.send(FileInput::Download { id, from, name, to });
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// The player's Play: ours from its data, a friend's fetched into memory first; then decoded.
    fn play(&mut self, from: Option<pf_proto::MemberId>, f: &FileVm, cx: &mut Context<Self>) {
        if let Some(data) = self.files_ui.data.get(&f.id).cloned() {
            let read = cx.background_spawn(async move {
                match data {
                    Data::Path(p) => std::fs::read(p).ok(),
                    Data::Bytes(b) => Some(b.to_vec()),
                }
            });
            let id = f.id.clone();
            cx.spawn(async move |this, cx| {
                let bytes = read.await;
                this.update(cx, |s, cx| match bytes {
                    Some(b) => s.decode_for_player(id, b, cx),
                    None => s.note(&id, "No longer shared", cx),
                })
                .ok();
            })
            .detach();
            return self.note(&f.id, "Loading…", cx);
        }
        let Some(from) = from.filter(|id| self.people.members.iter().any(|p| p.id == *id && !p.ghost)) else {
            return self.note(&f.id, "They left: ask them to send it again", cx);
        };
        Rc::make_mut(&mut self.files_ui.cards).notes.remove(&f.id);
        self.files_ui.to_play.insert(f.id.clone());
        if let Some(v) = &self.files_ui.view {
            let (id, name) = (f.id.clone(), f.name.clone());
            let _ = v.inputs.send(FileInput::Download {
                id,
                from,
                name,
                to: Dest::Memory(PLAY_MAX),
            });
        }
    }

    fn decode_for_player(&mut self, id: String, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let ext = self
            .chat
            .channels
            .iter()
            .flat_map(|c| &c.messages)
            .find_map(|m| m.file.as_ref().filter(|f| f.id == id))
            .and_then(|f| f.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()));
        let decoded = cx.background_spawn(async move {
            pf_files::decode_48k(bytes, ext.as_deref()).map(|ch| ch.first().map_or(0, Vec::len))
        });
        cx.spawn(async move |this, cx| {
            let n = decoded.await;
            this.update(cx, |s, cx| {
                // shortcut: waits on #979 stoppable cues: decoded but not played; `call::Cues` can't stop a clip (Pause,
                // Leave, Deafen) and plays one sound at a time, so the samples go to it once it can
                let text = match n {
                    Ok(n) => format!("{} · playing it here comes later", length(n as f64 / 48_000.0)),
                    Err(e) => format!("This file doesn't play here: {e}"),
                };
                s.note(&id, text, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The outline while files are dragged over the chat, and where they go.
    pub(super) fn drop_target(el: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        let link = pal().link;
        el.drag_over::<ExternalPaths>(move |s, _, _, _| s.border_2().border_color(rgb(link)))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| s.share_paths(paths.paths(), cx)))
    }
}

/// `m:ss` (or `h:mm:ss`).
fn length(secs: f64) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A picture by its name: these get a preview.
fn is_picture(name: &str) -> bool {
    !kind_of(name).is_empty() && kind_of(name).starts_with("image/")
}

/// A MIME type by extension, for the sender's `{type}` line (a browser's `File.type`); empty when unknown.
fn kind_of(name: &str) -> &'static str {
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
pub(super) fn preview_of(bytes: &[u8]) -> Option<(String, u32, u32)> {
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

/// A file's card under its message (files.ts `fileCard`): its icon, name and size, a status line, and Download on
/// others' (friends fetch it from you). A picture with a preview: the preview is the attachment and this its caption,
/// without the icon. Names come from other people: text only.
pub(super) fn file_card(m: &MessageVm, f: &FileVm, cards: &Cards, this: &WeakEntity<Shell>) -> AnyElement {
    let p = pal();
    let pic = m.image.is_some();
    let audio = rules::is_audio(&f.name);
    let status = cards
        .notes
        .get(&f.id)
        .cloned()
        .or_else(|| cards.status.get(&f.id).map(status_text))
        .unwrap_or_else(|| {
            if m.mine && cards.mine.contains(&f.id) {
                "Stays available while you're in the room".into()
            } else {
                String::new()
            }
        });
    let tip = if m.mine {
        "Friends download it from you while you stay in the room.".to_string()
    } else {
        format!("Downloads straight from {} while they're in the room.", m.name)
    };
    let meta = div()
        .flex()
        .flex_col()
        .min_w(gpui::px(0.))
        .flex_1()
        .child(
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(f.name.clone()),
        )
        .child(
            div()
                .text_size(gpui::rems(12. / 16.))
                .text_color(rgb(p.muted))
                .child(f.size.clone()),
        )
        .when(!status.is_empty(), |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("file-status-{}", f.id)))
                    .role(Role::Status)
                    .text_size(gpui::rems(12. / 16.))
                    .text_color(rgb(p.muted))
                    .child(status),
            )
        });
    let mut card = div()
        .id(SharedString::from(format!("file-{}-{}", m.key, f.id)))
        .flex()
        .items_center()
        .gap_2()
        .max_w(gpui::rems(440. / 16.))
        .tooltip(super::call_view::tip(tip))
        .when(!pic, |d| {
            d.p_2()
                .rounded(gpui::rems(8. / 16.))
                .border_1()
                .border_color(rgb(p.row))
                .bg(rgb(p.panel))
                .child(crate::widgets::icon(
                    if audio { "file-audio" } else { "file" },
                    28.,
                    rgb(p.muted),
                ))
        })
        .child(meta);
    if audio {
        let (t, from, file) = (this.clone(), m.from.clone(), f.clone());
        card = card.child(
            card_btn(&format!("file-play-{}", f.id), "play", &format!("Play {}", f.name)).on_click(move |_, _, cx| {
                t.update(cx, |s, cx| s.play(from.clone(), &file, cx)).ok();
            }),
        );
    }
    if !m.mine {
        let (t, from, file) = (this.clone(), m.from.clone(), f.clone());
        let busy = matches!(cards.status.get(&f.id), Some(Status::Connecting | Status::Progress(_)));
        card = card.child(
            card_btn(
                &format!("file-get-{}", f.id),
                "download",
                &format!("Download {}", f.name),
            )
            .when(busy, |b| b.opacity(0.5))
            .on_click(move |_, _, cx| {
                if !busy {
                    t.update(cx, |s, cx| s.download(from.clone(), &file, cx)).ok();
                }
            }),
        );
    }
    card.into_any_element()
}

/// A download's status line (files.ts' words).
fn status_text(s: &Status) -> String {
    match s {
        Status::Connecting => "Connecting…".into(),
        Status::Progress(pct) => format!("Downloading {pct}%"),
        Status::Saved => "Downloaded".into(),
        Status::Fetched(_) => "Loading…".into(),
        Status::Failed(why) => format!("{}. Try again", why.text()),
    }
}

/// A ghost icon button on a card.
fn card_btn(id: &str, icon: &'static str, label: &str) -> gpui::Stateful<gpui::Div> {
    let p = pal();
    focus_ring(div().id(SharedString::from(id.to_owned())))
        .role(Role::Button)
        .aria_label(SharedString::from(label.to_owned()))
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .flex_none()
        .p_1()
        .rounded(gpui::rems(6. / 16.))
        .hover(move |s| s.bg(rgb(p.row)))
        .child(crate::widgets::icon(icon, 20., rgb(p.muted)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_picture_previews_as_a_jpeg_of_at_most_800_px_under_100_kb() {
        let (src, w, h) = preview_of(&png(2000, 1000)).unwrap();
        assert_eq!((w, h), (800, 400));
        assert!(src.starts_with("data:image/jpeg;base64,") && src.len() <= PREVIEW_MAX);
        // small stays its size
        let (_, w, h) = preview_of(&png(120, 90)).unwrap();
        assert_eq!((w, h), (120, 90));
        assert!(preview_of(b"not a picture").is_none());
    }

    #[test]
    fn a_small_gif_goes_as_itself_so_it_animates() {
        let img = image::RgbaImage::from_pixel(1600, 40, image::Rgba([200, 10, 10, 255]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Gif).unwrap();
        let gif = out.into_inner();
        assert!(gif.len() < GIF_AS_IS);
        let (src, w, h) = preview_of(&gif).unwrap();
        assert!(src.starts_with("data:image/gif;base64,R0lG"));
        assert_eq!((w, h), (800, 20));
    }

    #[test]
    fn kinds_and_lengths() {
        assert!(is_picture("Shot.PNG") && !is_picture("a.wav") && !is_picture("noext"));
        assert_eq!(kind_of("a.flac"), "audio/flac");
        assert_eq!((length(42.4), length(3725.0)), ("0:42".into(), "1:02:05".into()));
    }
}

//! Stickers (#623): a message that is one (drawn large, no text), the GIF picker's room stickers, and Room settings'
//! list of them, with the picture shrunk here before it goes to the room.
use std::io::Cursor;

use base64::Engine as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _, ObjectFit,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, WeakEntity,
    div, img, prelude::FluentBuilder as _, rgb,
};
use image::AnimationDecoder as _;
use pf_core::chat::{Sticker, sticker_of};
use pf_core::{ChatVm, Command, MessageVm, StickerVm};
use pf_proto::StickerReq;

use super::rich::Rich;
use super::settings::{card, click};
use super::{Shell, pal, quiet};
use crate::images::Load;
use crate::widgets::TextInput;
use crate::widgets::a11y::focus_ring;
use crate::widgets::motion::{Eased, Motion as _};
use crate::widgets::segmented::segment;
use crate::widgets::tokens::{self as t, u};

/// A sticker in the chat, and a tile of one in the picker.
const SHOWN: f32 = 160.;
const TILE: f32 = 96.;
/// A picker's square: today's four across its 560 px dialog, 6 px apart.
pub(super) const PICK: f32 = 125.;

/// The picker's grid (`.gif-results`).
pub(super) fn pick_grid() -> gpui::Div {
    div().grid().grid_cols(4).gap(u(6.))
}
/// What a room takes (`shared/stickers.ts`).
const SIDE: u32 = 320;
const BYTES: usize = 256 * 1024;

impl Rich {
    /// A picture whole in a `size` px square, loading it first; `None` while it loads.
    fn whole(&mut self, src: &str, size: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.want(src, cx);
        let Some(Load::Ready(image)) = self.images.get(src) else {
            return None;
        };
        Some(
            img(gpui::ImageSource::Render(image.clone()))
                .w(u(size))
                .h(u(size))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
        )
    }

    /// A room sticker's picture, asked for the first time it is drawn.
    fn room_sticker(&mut self, s: &StickerVm, size: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(pic) = &s.pic {
            return self.whole(pic, size, cx);
        }
        let name = s.name.clone();
        let _ = self.commands.send(Command::Sticker(StickerReq::Get { name })); // the Store asks once
        None
    }

    /// The body of a message that is a sticker: just the picture. `None`: an ordinary message (also a sticker the room
    /// no longer has, or a link that didn't load: their text shows).
    pub(super) fn sticker(&mut self, m: &MessageVm, chat: &ChatVm, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (label, picture) = match sticker_of(m)? {
            Sticker::Room(name) => {
                let s = chat.stickers.as_ref()?.iter().find(|s| s.name == name)?;
                (format!("Sticker: {name}"), self.room_sticker(s, SHOWN, cx))
            }
            Sticker::Link(url) => {
                if self.images.failed(url) {
                    return None;
                }
                ("Sticker".into(), self.whole(url, SHOWN, cx))
            }
        };
        Some(
            div()
                .id(SharedString::from(format!("sticker-{}", m.key)))
                .role(Role::Image)
                .aria_label(SharedString::from(label))
                .size(u(SHOWN))
                .children(picture)
                .into_any_element(),
        )
    }
}

/// The picker's two lists.
pub(super) fn picker_tabs(stickers: bool, cx: &mut Context<Shell>) -> gpui::Div {
    let mut tabs = crate::widgets::segmented::seg_track();
    for (id, label, want) in [("tab-gifs", "GIFs", false), ("tab-stickers", "Stickers", true)] {
        let go = cx.listener(move |s: &mut Shell, _: &gpui::ClickEvent, w, cx| s.gif_dialog(want, w, cx));
        tabs = tabs.child(segment(id, label, want == stickers, go));
    }
    tabs
}

/// A pressable square holding a sticker: a press sends `text` to `channel` and closes the picker.
/// Where a picked GIF or sticker goes.
#[derive(Clone)]
pub(super) enum SendInto {
    Channel(String),
    Dm(String),
}

impl Shell {
    pub(super) fn post(&mut self, to: &SendInto, text: &str, cx: &mut Context<Self>) {
        match to {
            SendInto::Channel(channel) => self.send_command(Command::SendChat {
                channel: channel.clone(),
                text: text.to_owned(),
                reply: None,
            }),
            SendInto::Dm(k) => {
                self.send_dm(k, text, cx);
            }
        }
    }
}

pub(super) fn send_tile(
    id: impl Into<gpui::ElementId>,
    label: String,
    picture: Option<AnyElement>,
    to: SendInto,
    text: String,
    cx: &mut Context<Shell>,
) -> Eased {
    let send = cx.listener(move |s: &mut Shell, _: &gpui::ClickEvent, w, cx| {
        s.post(&to, &text, cx);
        s.close_modal(w, cx);
    });
    focus_ring(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(SharedString::from(label))
            .focusable()
            .tab_stop(true),
    )
    .size(u(PICK))
    .rounded(t::R_MD)
    .overflow_hidden()
    .bg(rgb(pal().raised))
    .children(picture)
    .on_click(send)
    .lift(-1.)
}

fn sticker_picture(rich: &Entity<Rich>, s: &StickerVm, size: f32, cx: &mut App) -> Option<AnyElement> {
    rich.update(cx, |r, cx| r.room_sticker(s, size, cx))
}

pub(super) fn link_picture(rich: &Entity<Rich>, src: &str, cx: &mut App) -> Option<AnyElement> {
    rich.update(cx, |r, cx| r.whole(src, PICK, cx))
}

/// Room settings' "Add a sticker" form.
#[derive(Clone)]
pub(super) struct Form {
    name: Entity<TextInput>,
    /// The chosen picture (a data URL) and its file's name.
    pic: Option<(String, String)>,
}

impl Form {
    pub(super) fn new(cx: &mut Context<Shell>) -> Self {
        Self {
            name: cx.new(|cx| TextInput::new("Sticker name", "name (letters, numbers, _)", cx)),
            pic: None,
        }
    }
}

impl Shell {
    /// The picker's room stickers that `filter` finds; `None` with none to show. A press sends it to `channel`.
    pub(super) fn room_sticker_tiles(&self, to: &SendInto, filter: &str, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let rich = self.compose.rich.clone();
        let found: Vec<StickerVm> = self
            .chat
            .stickers
            .iter()
            .flatten()
            .filter(|s| s.name.contains(filter))
            .cloned()
            .collect();
        if found.is_empty() {
            return None;
        }
        let mut grid = pick_grid();
        for (i, s) in found.iter().enumerate() {
            let picture = sticker_picture(&rich, s, PICK, cx);
            let text = format!("[sticker: {}]", s.name);
            let label = format!("Send sticker: {}", s.name);
            grid = grid.child(send_tile(("room-sticker", i), label, picture, to.clone(), text, cx));
        }
        Some(grid)
    }

    /// Room settings, under the room emoji: the room's stickers and the form that adds one. Nothing in a room that has
    /// no stickers to offer.
    pub(super) fn sticker_settings(&self, this: &WeakEntity<Self>, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let list = self.chat.stickers.as_ref()?;
        let rich = self.compose.rich.clone();
        let mut have = card(&format!("This room's stickers ({} of 30)", list.len()));
        if list.is_empty() {
            have = have.child(div().text_color(rgb(pal().muted)).child("No stickers yet."));
        }
        let mut grid = div().flex().flex_wrap().gap_3();
        for (i, sticker) in list.iter().enumerate() {
            let name = sticker.name.clone();
            let picture = sticker_picture(&rich, sticker, TILE, cx);
            grid = grid.child(
                div()
                    .w(u(TILE + 24.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .items_center()
                    .child(div().size(u(TILE)).children(picture))
                    .child(div().max_w_full().truncate().child(name.clone()))
                    .child(
                        quiet(("del-sticker", i), "Delete")
                            .aria_label(format!("Delete sticker {name}"))
                            .on_click(click(this, move |s, cx| {
                                let n = name.clone();
                                s.ask(
                                    format!("Delete the sticker {n}? Messages that used it show text again."),
                                    "Delete",
                                    move |s, _| s.send_command(Command::Sticker(StickerReq::Remove { name: n })),
                                    cx,
                                );
                            })),
                    ),
            );
        }
        have = have.when(!list.is_empty(), |d| d.child(grid));
        let form = self.settings_ui.as_ref().map(|u| &u.sticker);
        let chosen = form.and_then(|f| f.pic.as_ref().map(|(_, file)| file.clone()));
        let add = card("Add a sticker")
            .child(div().text_color(rgb(pal().muted)).child(
                "A PNG, WebP or GIF (or JPEG), made at most 320 px and 256 KB. The name uses 2 to 32 letters, numbers or _.",
            ))
            .children(form.map(|f| f.name.clone()))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(quiet("sticker-pick", "Choose sticker…").on_click(click(this, |_, cx| pick(cx))))
                    .child(chosen.unwrap_or_else(|| "No picture chosen".into())),
            )
            .child(quiet("sticker-add", "Add sticker").self_start().on_click(click(this, |s, cx| {
                let Some(u) = &mut s.settings_ui else { return };
                let name = u.sticker.name.read(cx).text().trim().to_lowercase();
                // the room's own refusals, said before the chosen picture is let go
                if s.chat.stickers.iter().flatten().any(|t| t.name == name) {
                    s.notice = Some(format!("The sticker {name} already exists."));
                    return;
                }
                if !(2..=32).contains(&name.len()) || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                    s.notice = Some("Give it a name of 2 to 32 letters, numbers or _.".into());
                    return;
                }
                let Some((pic, _)) = u.sticker.pic.take() else {
                    s.notice = Some("Choose a picture for it first.".into());
                    return;
                };
                u.sticker.name.update(cx, |t, cx| t.set_text("", cx));
                s.notice = None;
                s.send_command(Command::Sticker(StickerReq::Add { name, pic }));
            })));
        Some(div().flex().flex_col().gap_3().child(have).child(add))
    }
}

fn pick(cx: &mut Context<Shell>) {
    let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = paths.await else { return };
        let Some(path) = paths.into_iter().next() else { return };
        let file = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let pic = cx
            .background_spawn(async move { std::fs::read(&path).ok().and_then(|b| sticker_from(&b)) })
            .await;
        this.update(cx, |s, cx| {
            match (pic, &mut s.settings_ui) {
                (Some(p), Some(u)) => {
                    u.sticker.pic = Some((p, file));
                    s.notice = None;
                }
                (None, _) => s.notice = Some("That picture couldn't be used. Try a smaller PNG, WebP or GIF.".into()),
                _ => {}
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

fn url(kind: &str, bytes: &[u8]) -> String {
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:image/{kind};base64,{data}")
}

/// A picture as a room takes a sticker: as it is when it already fits (a GIF or WebP keeps moving), else made smaller.
/// A GIF stays animated; anything else becomes a PNG of its first picture.
fn sticker_from(bytes: &[u8]) -> Option<String> {
    // nothing bigger is a sticker worth shrinking
    if bytes.len() > 16 << 20 {
        return None;
    }
    let format = image::guess_format(bytes).ok()?;
    let (w, h) = image::ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .ok()?;
    let fits = w <= SIDE && h <= SIDE && bytes.len() <= BYTES;
    let kind = match format {
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::WebP => Some("webp"),
        _ => None,
    };
    if let (true, Some(kind)) = (fits, kind) {
        return Some(url(kind, bytes));
    }
    let sides = [SIDE, 240, 160, 112];
    if format == image::ImageFormat::Gif {
        let frames = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))
            .ok()?
            .into_frames()
            .collect_frames()
            .ok()?;
        return sides.iter().find_map(|&side| {
            let mut out = Vec::new();
            {
                let mut enc = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 10);
                enc.set_repeat(image::codecs::gif::Repeat::Infinite).ok()?;
                for f in &frames {
                    let all = image::DynamicImage::ImageRgba8(f.buffer().clone());
                    let small = all.resize(side.min(w), side.min(h), image::imageops::FilterType::Triangle);
                    enc.encode_frame(image::Frame::from_parts(small.into_rgba8(), 0, 0, f.delay()))
                        .ok()?;
                }
            }
            (out.len() <= BYTES).then(|| url("gif", &out))
        });
    }
    let all = image::load_from_memory_with_format(bytes, format).ok()?;
    sides.iter().find_map(|&side| {
        let small = all.resize(side.min(w), side.min(h), image::imageops::FilterType::Triangle);
        let mut out = Cursor::new(Vec::new());
        small.write_to(&mut out, image::ImageFormat::Png).ok()?;
        (out.get_ref().len() <= BYTES).then(|| url("png", out.get_ref()))
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn back(url: &str) -> image::DynamicImage {
        let (_, data) = url.split_once(";base64,").unwrap();
        image::load_from_memory(&base64::engine::general_purpose::STANDARD.decode(data).unwrap()).unwrap()
    }

    #[test]
    fn a_picture_is_made_to_fit_a_sticker() {
        let mut png = Cursor::new(Vec::new());
        image::RgbaImage::new(800, 400)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let small = sticker_from(png.get_ref()).unwrap();
        assert_eq!((back(&small).width(), back(&small).height()), (320, 160));

        let mut gif = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut gif);
            for _ in 0..2 {
                enc.encode_frame(image::Frame::new(image::RgbaImage::new(400, 400)))
                    .unwrap();
            }
        }
        let small = sticker_from(&gif).unwrap();
        assert!(small.starts_with("data:image/gif;base64,"));
        assert_eq!(back(&small).width(), 320);
        let (_, data) = small.split_once(";base64,").unwrap();
        let data = base64::engine::general_purpose::STANDARD.decode(data).unwrap();
        let frames = image::codecs::gif::GifDecoder::new(Cursor::new(data.as_slice()))
            .unwrap()
            .into_frames()
            .count();
        assert_eq!(frames, 2, "it still moves");
        assert!(sticker_from(b"nope").is_none());
    }
}

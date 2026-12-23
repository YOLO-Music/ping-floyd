//! People's pictures: a data URL decoded once and cut square, the round avatar with its letter, and the status dot.
use super::*;

thread_local! {
    static PICS: RefCell<HashMap<String, Arc<Image>>> = RefCell::new(HashMap::new());
}

/// The square from the middle of a picture that isn't one, as PNG.
fn cropped(bytes: &[u8]) -> Option<Vec<u8>> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let (w, h) = reader.into_dimensions().ok()?;
    if w == h {
        return None; // every picture the apps make
    }
    let side = w.min(h);
    let all = image::load_from_memory(bytes).ok()?;
    let square = all.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let mut out = std::io::Cursor::new(Vec::new());
    square.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// A `data:image/…;base64,` picture as an image, decoded once per picture.
pub(crate) fn pic_image(url: &str) -> Option<Arc<Image>> {
    if let Some(i) = PICS.with(|p| p.borrow().get(url).cloned()) {
        return Some(i);
    }
    let (head, b64) = url.split_once(";base64,")?;
    let format = match head {
        "data:image/jpeg" => ImageFormat::JPEG,
        "data:image/png" => ImageFormat::PNG,
        "data:image/gif" => ImageFormat::GIF,
        "data:image/webp" => ImageFormat::WEBP,
        _ => return None,
    };
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    if !crate::images::fits(&bytes) {
        return None;
    }
    // today's `.avatar img { object-fit: cover }`: a picture that isn't square is cut to its middle
    let image = Arc::new(match cropped(&bytes) {
        Some(png) => Image::from_bytes(ImageFormat::PNG, png),
        None => Image::from_bytes(format, bytes),
    });
    PICS.with(|p| {
        let mut p = p.borrow_mut();
        if p.len() > 256 {
            p.clear(); // shortcut: a full clear past 256 pictures; an LRU if rooms ever get that big
        }
        p.insert(url.to_string(), image.clone());
    });
    Some(image)
}

pub(crate) fn dot_color(s: Shown) -> u32 {
    let p = pal();
    match s {
        Shown::Online => p.green,
        Shown::Idle => p.st_idle,
        Shown::Dnd => p.red,
        Shown::Offline => p.st_offline,
    }
}

/// An initial's size on a picture `size` CSS px across (today's `.avatar` rules).
fn initial_size(size: f32) -> gpui::Rems {
    match size {
        s if s <= 20. => t::FS_2XS,
        s if s <= 23. => t::FS_XS,
        s if s <= 28. => t::FS_SM,
        s if s <= 34. => t::FS_UI,
        s if s <= 44. => t::FS_BASE,
        // the profile's own picture button
        s if (s - 56.).abs() < 0.5 => t::FS_2XL,
        s if s <= 60. => t::FS_XL,
        _ => t::FS_2XL,
    }
}

/// The status badge on a picture's corner (today's `.avatar[data-presence]`), ringed in the surface's colour.
pub(crate) fn status_dot(shown: Shown, size: f32, ring: u32) -> gpui::Div {
    dot_of(shown, dot_color(shown), size, ring)
}

fn dot_of(shown: Shown, fill: u32, size: f32, ring: u32) -> gpui::Div {
    let d = (size * 0.34).clamp(8., 16.);
    let dot = div().relative().size(t::u(d)).rounded_full();
    let dot = match shown {
        Shown::Online => dot.bg(rgb(fill)),
        Shown::Idle => dot.child(crate::widgets::icon("badge-idle", d, rgb(fill))),
        Shown::Dnd => dot.bg(rgb(fill)).child(
            div()
                .absolute()
                .left(t::u(0.22 * d))
                .top(t::u(0.39 * d))
                .w(t::u(0.56 * d))
                .h(t::u(0.22 * d))
                .bg(rgb(pal().on_accent)),
        ),
        Shown::Offline => dot.bg(rgb(ring)).border_2().border_color(rgb(fill)),
    };
    // 2 px of the ring around it, 2 px past the picture's corner
    div()
        .absolute()
        .right(t::u(-4.))
        .bottom(t::u(-4.))
        .p(t::u(2.))
        .rounded_full()
        .bg(rgb(ring))
        .child(dot)
}

/// A round picture (or the name's coloured letter) with an optional status dot, `size` CSS px at 100% zoom. Chat
/// bylines use it too. Off the member list's surface, ring the dot with [`avatar_on`].
pub(crate) fn avatar(name: &str, pic: Option<&str>, shown: Option<Shown>, size: f32) -> gpui::Div {
    avatar_on(pal().panel, name, pic, shown, size)
}

/// [`avatar`] on a surface of another colour (`--dot-ring`).
pub(crate) fn avatar_on(ring: u32, name: &str, pic: Option<&str>, shown: Option<Shown>, size: f32) -> gpui::Div {
    face(name, pic, size, false).children(shown.map(|s| status_dot(s, size, ring)))
}

/// Someone who is away from the room: greyed (`.members li.offline .avatar`).
pub(crate) fn offline_avatar(name: &str, pic: Option<&str>, size: f32) -> gpui::Div {
    let panel = pal().panel;
    let fill = faded(panel, dot_color(Shown::Offline));
    face(name, pic, size, true).child(dot_of(Shown::Offline, fill, size, panel))
}

/// CSS `opacity: .5; filter: grayscale(1)` on a colour over `under`. Mixed by hand: GPUI's opacity fades each layer by
/// itself, so a letter at half opacity over its own half-faded circle stays too light.
fn faded(under: u32, c: u32) -> u32 {
    crate::palette::mix(under, grey(c), 0.5)
}

/// `c` without its hue (CSS `grayscale(1)`).
#[allow(clippy::many_single_char_names)]
fn grey(c: u32) -> u32 {
    let [r, g, b] = [16, 8, 0].map(|s| f64::from((c >> s) & 0xff));
    let v = (0.2126 * r + 0.7152 * g + 0.0722 * b).round() as u32;
    v * 0x01_01_01
}

fn face(name: &str, pic: Option<&str>, size: f32, off: bool) -> gpui::Div {
    // baby talk: everyone a baby while it's on, popping as it changes
    let (baby, scale) = crate::views::effects::avatar_pic(name);
    let face: AnyElement = if let Some(i) = baby {
        // today's --baby-bg circle behind it
        div()
            .size_full()
            .rounded_full()
            .bg(rgb(pal().baby_bg))
            .child(img(i).size_full().rounded_full().grayscale(off))
            .when(off, |d| d.opacity(0.5))
            .into_any_element()
    } else if let Some(i) = pic.and_then(pic_image) {
        let pic = img(i).size_full().rounded_full().grayscale(off);
        pic.when(off, |d| d.opacity(0.5)).into_any_element()
    } else {
        let (mut color, mut ink) = (color_of(name), ink_on(color_of(name)));
        if off {
            (color, ink) = (faded(pal().panel, color), faded(pal().panel, ink));
        }
        div()
            .size_full()
            .rounded_full()
            .bg(rgb(color))
            // your own row's picture is a button: today's `button:hover { filter: brightness(1.1) }`
            .group_hover("me-pic", |s| s.bg(rgb(crate::palette::brightness(color, 1.1))))
            .text_color(rgb(ink))
            .text_size(initial_size(size))
            .font_weight(gpui::FontWeight::BOLD)
            .line_height(gpui::relative(1.))
            .flex()
            .items_center()
            .justify_center()
            .child(letter_of(name))
            .into_any_element()
    };
    let face = if (scale - 1.0).abs() > f32::EPSILON {
        // grown or shrunk about its middle, the row keeps its place
        let inset = t::u(size * (1.0 - scale) / 2.0);
        div()
            .absolute()
            .left(inset)
            .top(inset)
            .size(t::u(size * scale))
            .child(face)
            .into_any_element()
    } else {
        face
    };
    div().relative().flex_none().size(t::u(size)).child(face)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod pic_tests {
    use base64::Engine as _;

    /// #1448: a tiny file can claim a huge picture; GPUI would decode up to 512 MB of it.
    #[test]
    fn a_picture_too_big_to_decode_is_not_shown() {
        let data = |w: u32, h: u32| {
            let mut png = std::io::Cursor::new(Vec::new());
            image::GrayImage::new(w, h)
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(png.into_inner())
            )
        };
        assert!(super::pic_image(&data(64, 64)).is_some());
        let square = super::pic_image(&data(64, 32)).unwrap();
        let cut = image::load_from_memory(square.bytes()).unwrap();
        assert_eq!((cut.width(), cut.height()), (32, 32));
        assert!(super::pic_image(&data(5_000, 4_000)).is_none());
    }
}

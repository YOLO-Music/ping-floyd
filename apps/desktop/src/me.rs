//! You, on this device: your status, chat font, profile picture and profile, kept in `me.json` in the settings folder
//! (today's localStorage `presence…`, `status…`, `activity`, `chatFont`, `pic`, `profile`).
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::{fs, io};

use base64::Engine as _;
use pf_core::people::MyStatus;
use pf_proto::Profile;
use serde::{Deserialize, Serialize};

/// The saved fields.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Me {
    /// Your presence and custom status.
    pub status: MyStatus,
    /// A key of pf-core's `CHAT_FONTS`, or none for the default.
    pub chat_font: Option<String>,
    /// A 128 px JPEG data URL.
    pub pic: Option<String>,
    /// Your name colour and font, and about me.
    pub profile: Option<Profile>,
}

/// `me.json` and what it holds.
#[derive(Debug, Clone)]
pub struct MeFile {
    path: PathBuf,
    /// What it holds now.
    pub me: Me,
}

impl MeFile {
    /// Reads `dir/me.json`; a missing or damaged file is the defaults (a damaged one is left for the next save to replace).
    #[must_use]
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("me.json");
        let me = fs::read_to_string(&path)
            .ok()
            .and_then(|t| {
                serde_json::from_str(&t)
                    .map_err(|e| tracing::warn!("{} is damaged: {e}", path.display()))
                    .ok()
            })
            .unwrap_or_default();
        Self { path, me }
    }

    /// Writes it through a temp file and a rename.
    pub fn save(&self) -> io::Result<()> {
        let tmp = self.path.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec(&self.me)?)?;
        fs::rename(&tmp, &self.path)
    }
}

/// A picture file's bytes as a profile picture: a 128 px square from its middle, a JPEG data URL (~10 KB; profiles.ts
/// `avatarFrom`). An error says why it couldn't be read.
pub fn avatar_from(bytes: &[u8]) -> Result<String, image::ImageError> {
    let small = square_from(bytes)?
        .resize_exact(128, 128, image::imageops::FilterType::Triangle)
        .into_rgb8();
    let mut out = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85).encode_image(&small)?;
    Ok(format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(out.into_inner())
    ))
}

/// The square from a picture's middle, the right way up.
fn square_from(bytes: &[u8]) -> Result<image::DynamicImage, image::ImageError> {
    use image::ImageDecoder as _;
    let mut decoder = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    // a phone's photo is stored sideways with an EXIF orientation: turn it upright first
    let orientation = decoder.orientation()?;
    let mut img = image::DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    let s = img.width().min(img.height());
    Ok(img.crop_imm((img.width() - s) / 2, (img.height() - s) / 2, s, s))
}

/// A room's picture (#622): a square from the middle, 256 px, as a PNG or GIF data URL (the types a room takes) of at
/// most 64 KB. A photo too big as a PNG is a GIF (256 colours), then smaller.
#[must_use]
pub fn room_pic_from(bytes: &[u8]) -> Option<String> {
    const PIC_MAX: usize = 65536;
    let square = square_from(bytes).ok()?;
    if square.width() == 0 {
        return None;
    }
    for side in [256u32, 192, 128, 96] {
        let small = square
            .resize_exact(side, side, image::imageops::FilterType::Triangle)
            .into_rgba8();
        for gif in [false, true] {
            let mut out = Cursor::new(Vec::new());
            if gif {
                image::codecs::gif::GifEncoder::new_with_speed(&mut out, 10)
                    .encode(&small, side, side, image::ExtendedColorType::Rgba8)
                    .ok()?;
            } else {
                small.write_to(&mut out, image::ImageFormat::Png).ok()?;
            }
            let kind = if gif { "gif" } else { "png" };
            let data = base64::engine::general_purpose::STANDARD.encode(out.into_inner());
            let url = format!("data:image/{kind};base64,{data}");
            if url.len() <= PIC_MAX {
                return Some(url);
            }
        }
    }
    None
}

/// A room emoji from a picture: the whole picture, centred on a transparent square of 64, 48 or 32 px (the biggest whose
/// PNG data URL fits the room's 8,192 characters). A GIF is its first frame, as today's app.
#[must_use]
pub fn emoji_from(bytes: &[u8]) -> Option<String> {
    const PIC_MAX: usize = 8192;
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    if img.width() == 0 || img.height() == 0 {
        return None;
    }
    for side in [64u32, 48, 32] {
        let k = f64::from(side) / f64::from(img.width().max(img.height()));
        // the sides are positive and under 64 here
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (w, h) = (
            ((f64::from(img.width()) * k).round() as u32).max(1),
            ((f64::from(img.height()) * k).round() as u32).max(1),
        );
        let small = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
        let mut square = image::RgbaImage::new(side, side);
        image::imageops::overlay(
            &mut square,
            &small,
            i64::from((side - w) / 2),
            i64::from((side - h) / 2),
        );
        let mut out = Cursor::new(Vec::new());
        square.write_to(&mut out, image::ImageFormat::Png).ok()?;
        let url = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(out.into_inner())
        );
        if url.len() <= PIC_MAX {
            return Some(url);
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_becomes_a_128_px_jpeg_from_its_middle() {
        // 300×200: a red band left, green in the middle, blue right; the square is the middle 200 px
        let img = image::RgbImage::from_fn(300, 200, |x, _| match x {
            0..50 => image::Rgb([255, 0, 0]),
            250.. => image::Rgb([0, 0, 255]),
            _ => image::Rgb([0, 255, 0]),
        });
        let mut png = Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let url = avatar_from(png.get_ref()).unwrap();
        let b64 = url.strip_prefix("data:image/jpeg;base64,").unwrap();
        assert!(url.len() < 40_000, "the rooms take up to 40,000 characters");
        let back = image::load_from_memory(&base64::engine::general_purpose::STANDARD.decode(b64).unwrap())
            .unwrap()
            .into_rgb8();
        assert_eq!(back.dimensions(), (128, 128));
        let edge = back.get_pixel(2, 64);
        assert!(
            edge[1] > 200 && edge[0] < 60,
            "only the middle: no red at the edge ({edge:?})"
        );
        assert!(avatar_from(b"not a picture").is_err());
    }

    #[test]
    fn a_phone_photo_is_turned_upright_by_its_exif_orientation() {
        use image::ImageEncoder as _;
        // 200×100: red on top, blue below, stored with "rotate 90° clockwise" (EXIF orientation 6)
        let img = image::RgbImage::from_fn(200, 100, |_, y| {
            if y < 50 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            }
        });
        // a little-endian TIFF header and one IFD entry: 0x0112 Orientation, SHORT, 1, value 6
        let exif = [
            b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        let mut png = Vec::new();
        let mut enc = image::codecs::png::PngEncoder::new(&mut png);
        enc.set_exif_metadata(exif.to_vec()).unwrap();
        enc.write_image(img.as_raw(), 200, 100, image::ExtendedColorType::Rgb8)
            .unwrap();
        let url = avatar_from(&png).unwrap();
        let b64 = url.strip_prefix("data:image/jpeg;base64,").unwrap();
        let back = image::load_from_memory(&base64::engine::general_purpose::STANDARD.decode(b64).unwrap())
            .unwrap()
            .into_rgb8();
        // upright, the top is on the right: blue left, red right
        let (left, right) = (back.get_pixel(10, 20), back.get_pixel(118, 110));
        assert!(left[2] > 200 && left[0] < 60, "left is blue ({left:?})");
        assert!(right[0] > 200 && right[2] < 60, "right is red ({right:?})");
    }

    #[test]
    fn me_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("pf-me-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut f = MeFile::load(&dir);
        assert_eq!(f.me, Me::default());
        f.me.status.set_custom("practising", "🎸", Some(9));
        f.me.chat_font = Some("mono".into());
        f.save().unwrap();
        assert_eq!(MeFile::load(&dir).me, f.me);
        fs::write(dir.join("me.json"), "{torn").unwrap();
        assert_eq!(MeFile::load(&dir).me, Me::default());
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod emoji_tests {
    use super::*;

    #[test]
    fn a_picture_becomes_a_small_png_the_room_takes() {
        let img = image::RgbaImage::from_fn(300, 100, |x, _| image::Rgba([x as u8, 0, 200, 255]));
        let mut png = Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let url = emoji_from(png.get_ref()).unwrap();
        assert!(
            url.starts_with("data:image/png;base64,iVBORw0KGgo"),
            "the room checks this start"
        );
        assert!(url.len() <= 8192);
        assert!(emoji_from(b"nope").is_none());
    }

    #[test]
    fn a_room_picture_is_a_square_png_or_gif_of_at_most_64_kb() {
        let png_of = |img: image::RgbaImage| {
            let mut png = Cursor::new(Vec::new());
            img.write_to(&mut png, image::ImageFormat::Png).unwrap();
            png.into_inner()
        };
        let decoded = |url: &str| {
            let b64 = url.split_once(";base64,").unwrap().1;
            let bytes = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
            image::load_from_memory(&bytes).unwrap()
        };
        // a plain picture keeps 256 px as a PNG
        let flat = room_pic_from(&png_of(image::RgbaImage::from_pixel(
            600,
            300,
            image::Rgba([9, 9, 9, 255]),
        )))
        .unwrap();
        assert!(flat.starts_with("data:image/png;base64,iVBORw0KGgo"));
        assert_eq!((decoded(&flat).width(), decoded(&flat).height()), (256, 256));
        // noise, the worst case, still fits
        let mut n = 1u32;
        let noise = image::RgbaImage::from_fn(512, 512, |_, _| {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgba([(n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, 255])
        });
        let url = room_pic_from(&png_of(noise)).unwrap();
        assert!(url.len() <= 65536 && (url.starts_with("data:image/png;") || url.starts_with("data:image/gif;")));
        assert_eq!(decoded(&url).width(), decoded(&url).height());
        assert!(room_pic_from(b"nope").is_none());
    }
}

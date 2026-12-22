//! Which messages are a sticker (#623): drawn large, with no text. Both are plain message text, so an older app still
//! shows them: a room sticker as `[sticker: name]`, a KLIPY one as its picture link (marked `st=1`).
use crate::MessageVm;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sticker<'a> {
    /// A room sticker's name (`ChatVm.stickers`); a name the room no longer has shows as the text.
    Room(&'a str),
    /// A KLIPY sticker's link.
    Link(&'a str),
}

/// The sticker a whole message is, if it is one.
#[must_use]
pub fn sticker_of(m: &MessageVm) -> Option<Sticker<'_>> {
    if m.file.is_some() || m.image.is_some() || m.riff.is_some() || m.poll.is_some() {
        return None;
    }
    sticker_in(&m.text)
}

fn sticker_in(text: &str) -> Option<Sticker<'_>> {
    if let Some(name) = text.strip_prefix("[sticker: ").and_then(|t| t.strip_suffix(']')) {
        let ok = (2..=32).contains(&name.len())
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_');
        return ok.then_some(Sticker::Room(name));
    }
    let (_, query) = text.strip_prefix("https://static.klipy.com/ii/")?.split_once('?')?;
    (!text.contains(char::is_whitespace) && query.split('&').any(|p| p == "st=1")).then_some(Sticker::Link(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sticker_is_the_whole_message() {
        assert_eq!(sticker_in("[sticker: cat_1]"), Some(Sticker::Room("cat_1")));
        let link = "https://static.klipy.com/ii/a.webp?ww=220&st=1";
        assert_eq!(sticker_in(link), Some(Sticker::Link(link)));
        for no in [
            "[sticker: cat] hi",
            "hi [sticker: cat]",
            "[sticker: Cat]",
            "https://static.klipy.com/ii/a.gif?ww=220",
            "https://static.klipy.com/ii/a.gif?st=1 nice",
            "https://example.com/a.gif?st=1",
        ] {
            assert_eq!(sticker_in(no), None, "{no}");
        }
    }
}

//! Screens and windows that can be shared.

use crate::{CaptureError, platform};

/// What a share source is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceKind {
    /// A whole display.
    Screen,
    /// One top-level window.
    Window,
}

/// A source's id: opaque, platform-made, valid until the screen or window goes away.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SourceId(pub(crate) String);

impl SourceId {
    /// The id as text, for logs and the picker's keys.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// An id read back from the picker (or saved); `start_video` says `NotFound` if it's gone.
    pub fn from_saved(id: String) -> Self {
        Self(id)
    }
}

/// A small BGRA preview of a source, rows tightly packed (`width * 4` bytes each).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnail {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// BGRA8 pixels, `width * height * 4` bytes.
    pub bgra: Vec<u8>,
}

/// A screen or window the user can share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// Pass back to `start_video` / `start_app_audio` (with the rest of the `Source`).
    pub id: SourceId,
    /// Screen or window.
    pub kind: SourceKind,
    /// The window's title, or the display's name.
    pub title: String,
    /// The owning app's name; empty for a screen.
    pub app: String,
    /// A preview, when the OS gives one cheaply.
    pub thumbnail: Option<Thumbnail>,
}

/// The screens and windows that can be shared, screens first. Ping Floyd's own windows are left out.
pub fn list_sources() -> Result<Vec<Source>, CaptureError> {
    platform::list_sources()
}

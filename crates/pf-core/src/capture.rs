//! Screen share, camera and MIDI in, from the platform (ADR-021): pf-capture on desktop, the browser on the web.
//! Frames and sound never pass through the core: a started share or camera is a handle the platform routes to its
//! call, and dropping the handle stops it.

use tokio::sync::mpsc;

use crate::MaybeSend;

/// What can go wrong listing or starting a capture.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CaptureError {
    /// This OS (or OS version, or a machine without a GPU video processor) can't do it.
    #[error("not supported here: {0}")]
    Unsupported(String),
    /// Refused by the user or the OS. On a Mac: allow Screen Recording (or Camera), then reopen the app.
    #[error("permission denied")]
    PermissionDenied,
    /// The window closed or the device was unplugged.
    #[error("not found")]
    NotFound,
    /// Another camera is open: one at a time.
    #[error("a camera is already open")]
    CameraBusy,
    /// The OS capture API failed.
    #[error("capture failed: {0}")]
    Os(String),
}

/// A screen or a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceKind {
    Screen,
    Window,
}

/// A share source's id: opaque, made by the platform.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourceId(pub String);

/// A small preview, BGRA, rows tightly packed (`width * 4` bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// A screen or window in the share picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareSource {
    pub id: SourceId,
    pub kind: SourceKind,
    /// The window's title, or the screen's name.
    pub title: String,
    /// The window's app; empty for a screen.
    pub app: String,
    pub thumbnail: Option<Thumbnail>,
}

/// The share picker's Resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShareSize {
    P720,
    #[default]
    P1080,
    P1440,
    /// The source's own size.
    Source,
}

/// The share picker's Frame rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShareFps {
    F15,
    F30,
    #[default]
    F60,
}

/// The camera dialog's Quality. Cameras run at up to 30 fps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CameraSize {
    P480,
    #[default]
    P720,
    P1080,
}

/// A camera's id: opaque, made by the platform; kept in the `camera` setting.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CameraId(pub String);

/// A camera in the camera dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Camera {
    pub id: CameraId,
    pub name: String,
}

/// A MIDI input's id: opaque, made by the platform; kept in the `midi` setting.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MidiPortId(pub String);

/// A MIDI input (the MIDI pedal's device).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MidiPort {
    pub id: MidiPortId,
    pub name: String,
}

/// One short MIDI message (a note, a CC...): `len` of `bytes`, status first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MidiMessage {
    pub bytes: [u8; 3],
    pub len: u8,
}

impl MidiMessage {
    /// The message's bytes.
    pub fn message(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len).min(3)]
    }
}

/// Screen share, camera and MIDI in (ADR-021). Every call may block on the OS, so each is a future the platform runs
/// off the UI thread. A started capture runs until its handle drops.
pub trait Capture: Clone + MaybeSend + 'static {
    /// A running share (its picture and, if asked, its sound).
    type Share: MaybeSend + 'static;
    /// A running camera.
    type Camera: MaybeSend + 'static;
    /// An open MIDI input.
    type Midi: MaybeSend + 'static;

    /// The screens (first) and windows to share, with previews where the platform has them. Our own windows aren't
    /// listed.
    fn sources(&self) -> impl Future<Output = Result<Vec<ShareSource>, CaptureError>> + MaybeSend + use<Self>;
    /// Shares `source` at most at `size` and `fps`; `sound` adds its sound (Include computer sound): a window's app
    /// only, or for a screen everything but ours, never our own output.
    fn share(
        &self,
        source: ShareSource,
        size: ShareSize,
        fps: ShareFps,
        sound: bool,
    ) -> impl Future<Output = Result<Self::Share, CaptureError>> + MaybeSend + use<Self>;
    /// The cameras.
    fn cameras(&self) -> impl Future<Output = Result<Vec<Camera>, CaptureError>> + MaybeSend + use<Self>;
    /// Opens a camera; `CameraBusy` while another is open (switching closes the old one first).
    fn camera(
        &self,
        id: CameraId,
        size: CameraSize,
    ) -> impl Future<Output = Result<Self::Camera, CaptureError>> + MaybeSend + use<Self>;
    /// The MIDI inputs.
    fn midi_inputs(&self) -> impl Future<Output = Result<Vec<MidiPort>, CaptureError>> + MaybeSend + use<Self>;
    /// Opens a MIDI input: its messages arrive on the receiver until the handle drops.
    fn open_midi(
        &self,
        id: MidiPortId,
    ) -> impl Future<Output = Result<(Self::Midi, mpsc::UnboundedReceiver<MidiMessage>), CaptureError>> + MaybeSend + use<Self>;
}

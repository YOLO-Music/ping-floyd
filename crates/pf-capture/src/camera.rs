//! Cameras: one open at a time.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::{CaptureError, Fps, Res, VideoStream, platform};

/// A camera's id: opaque, platform-made.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CameraId(pub(crate) String);

impl CameraId {
    /// The id as text, for logs and saved prefs.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// An id read back from saved prefs; `start_camera` says `NotFound` if it's gone.
    pub fn from_saved(id: String) -> Self {
        Self(id)
    }
}

/// A camera the user can turn on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Camera {
    /// Pass to `start_camera`.
    pub id: CameraId,
    /// Its name, as the OS gives it.
    pub name: String,
}

/// The cameras plugged in.
pub fn cameras() -> Result<Vec<Camera>, CaptureError> {
    platform::cameras()
}

/// Whether a camera is open: opening two at once made a Logitech BRIO time out (voice-call.md).
static OPEN: AtomicBool = AtomicBool::new(false);

/// Opens camera `id` at most at `res` and `fps`. Fails with `CameraBusy` while another is open:
/// drop its stream first (switching cameras stops the old one first, as today).
pub fn start_camera(id: &CameraId, res: Res, fps: Fps) -> Result<VideoStream, CaptureError> {
    if OPEN.swap(true, Ordering::AcqRel) {
        return Err(CaptureError::CameraBusy);
    }
    match platform::start_camera(id, res, fps) {
        Ok(VideoStream { frames, running }) => Ok(VideoStream {
            frames,
            running: running.then(|| OPEN.store(false, Ordering::Release)),
        }),
        Err(e) => {
            OPEN.store(false, Ordering::Release);
            Err(e)
        }
    }
}

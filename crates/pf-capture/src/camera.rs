//! Cameras, each open once at a time.

use std::sync::{Mutex, PoisonError};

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

/// The cameras open now: opening one twice at once made a Logitech BRIO time out (voice-call.md).
static OPEN: Mutex<Vec<CameraId>> = Mutex::new(Vec::new());

fn closed(id: &CameraId) {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner).retain(|o| o != id);
}

/// Opens camera `id` at most at `res` and `fps`. Fails with `CameraBusy` while it is open: drop its stream first.
/// Stop another camera first too, as today; only one that won't stop (#1595) is no reason to wait.
pub fn start_camera(id: &CameraId, res: Res, fps: Fps) -> Result<VideoStream, CaptureError> {
    {
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        if open.contains(id) {
            return Err(CaptureError::CameraBusy);
        }
        open.push(id.clone());
    }
    match platform::start_camera(id, res, fps) {
        Ok(VideoStream { frames, running }) => Ok(VideoStream {
            frames,
            running: running.then({
                let id = id.clone();
                move || closed(&id)
            }),
        }),
        Err(e) => {
            closed(id);
            Err(e)
        }
    }
}

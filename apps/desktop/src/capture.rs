//! pf-core's `Capture` on pf-capture (ADR-021): each call runs on tokio's blocking pool, off the UI thread.

use pf_capture as pc;
use pf_core::{
    Camera, CameraId, CameraSize, Capture, CaptureError, MidiMessage, MidiPort, MidiPortId, ShareFps, ShareSize,
    ShareSource, SourceId, SourceKind, Thumbnail,
};
use tokio::sync::mpsc;

/// The desktop's capture.
#[derive(Clone, Copy, Default)]
pub struct DesktopCapture;

/// A running share: its picture and, when asked, its sound.
// shortcut: the streams are only held (frames dropped) until pf-rtc's video tracks take them (#985's follow-up).
pub struct Share {
    pub video: pc::VideoStream,
    pub sound: Option<pc::AudioStream>,
}

/// Runs `f` on tokio's blocking pool; a panic there is an `Os` error.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, pc::CaptureError> + Send + 'static,
) -> Result<T, CaptureError> {
    match tokio::task::spawn_blocking(f).await {
        Ok(r) => r.map_err(error),
        Err(e) => Err(CaptureError::Os(e.to_string())),
    }
}

fn error(e: pc::CaptureError) -> CaptureError {
    match e {
        pc::CaptureError::Unsupported(why) => CaptureError::Unsupported(why.into()),
        pc::CaptureError::PermissionDenied => CaptureError::PermissionDenied,
        pc::CaptureError::NotFound => CaptureError::NotFound,
        pc::CaptureError::CameraBusy => CaptureError::CameraBusy,
        pc::CaptureError::Os(why) => CaptureError::Os(why),
    }
}

fn share_res(size: ShareSize) -> pc::Res {
    match size {
        ShareSize::P720 => pc::Res::P720,
        ShareSize::P1080 => pc::Res::P1080,
        ShareSize::P1440 => pc::Res::P1440,
        ShareSize::Source => pc::Res::Source,
    }
}

fn camera_res(size: CameraSize) -> pc::Res {
    match size {
        CameraSize::P480 => pc::Res::P480,
        CameraSize::P720 => pc::Res::P720,
        CameraSize::P1080 => pc::Res::P1080,
    }
}

fn fps(fps: ShareFps) -> pc::Fps {
    match fps {
        ShareFps::F15 => pc::Fps::F15,
        ShareFps::F30 => pc::Fps::F30,
        ShareFps::F60 => pc::Fps::F60,
    }
}

fn to_core(s: pc::Source) -> ShareSource {
    ShareSource {
        id: SourceId(s.id.as_str().to_owned()),
        kind: match s.kind {
            pc::SourceKind::Screen => SourceKind::Screen,
            pc::SourceKind::Window => SourceKind::Window,
        },
        title: s.title,
        app: s.app,
        thumbnail: s.thumbnail.map(|t| Thumbnail {
            width: t.width,
            height: t.height,
            bgra: t.bgra,
        }),
    }
}

fn from_core(s: ShareSource) -> pc::Source {
    pc::Source {
        id: pc::SourceId::from_saved(s.id.0),
        kind: match s.kind {
            SourceKind::Screen => pc::SourceKind::Screen,
            SourceKind::Window => pc::SourceKind::Window,
        },
        title: s.title,
        app: s.app,
        thumbnail: None,
    }
}

impl Capture for DesktopCapture {
    type Share = Share;
    type Camera = pc::VideoStream;
    type Midi = pc::Running;

    fn sources(&self) -> impl Future<Output = Result<Vec<ShareSource>, CaptureError>> + Send + use<> {
        blocking(|| Ok(pc::list_sources()?.into_iter().map(to_core).collect()))
    }

    fn share(
        &self,
        source: ShareSource,
        size: ShareSize,
        rate: ShareFps,
        sound: bool,
    ) -> impl Future<Output = Result<Share, CaptureError>> + Send + use<> {
        blocking(move || {
            let source = from_core(source);
            let video = pc::start_video(&source, share_res(size), fps(rate))?;
            // the share goes live without sound rather than not at all (today's: a failed sound is just left out)
            let sound = sound.then(|| pc::start_app_audio(&source).ok()).flatten();
            Ok(Share { video, sound })
        })
    }

    fn cameras(&self) -> impl Future<Output = Result<Vec<Camera>, CaptureError>> + Send + use<> {
        blocking(|| {
            Ok(pc::cameras()?
                .into_iter()
                .map(|c| Camera {
                    id: CameraId(c.id.as_str().to_owned()),
                    name: c.name,
                })
                .collect())
        })
    }

    fn camera(
        &self,
        id: CameraId,
        size: CameraSize,
    ) -> impl Future<Output = Result<pc::VideoStream, CaptureError>> + Send + use<> {
        // cameras run at up to 30 fps (today's cap)
        blocking(move || pc::start_camera(&pc::CameraId::from_saved(id.0), camera_res(size), pc::Fps::F30))
    }

    fn midi_inputs(&self) -> impl Future<Output = Result<Vec<MidiPort>, CaptureError>> + Send + use<> {
        blocking(|| {
            Ok(pc::midi_inputs()?
                .into_iter()
                .map(|p| MidiPort {
                    id: MidiPortId(p.id.as_str().to_owned()),
                    name: p.name,
                })
                .collect())
        })
    }

    fn open_midi(
        &self,
        id: MidiPortId,
    ) -> impl Future<Output = Result<(pc::Running, mpsc::UnboundedReceiver<MidiMessage>), CaptureError>> + Send + use<>
    {
        blocking(move || {
            let pc::MidiInput { events, running } = pc::open_midi(&pc::MidiPortId::from_saved(id.0))?;
            let (tx, rx) = mpsc::unbounded_channel();
            // ends when the port closes (events disconnect) or the core drops the receiver
            std::thread::Builder::new()
                .name("pf-capture midi".into())
                .spawn(move || {
                    while let Ok(e) = events.recv() {
                        if tx
                            .send(MidiMessage {
                                bytes: e.bytes,
                                len: e.len,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .map_err(|e| pc::CaptureError::Os(e.to_string()))?;
            Ok((running, rx))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pickers_options_map_to_capture_caps() {
        assert_eq!(share_res(ShareSize::default()), pc::Res::P1080);
        assert_eq!(share_res(ShareSize::Source), pc::Res::Source);
        assert_eq!(camera_res(CameraSize::default()), pc::Res::P720);
        assert_eq!(fps(ShareFps::default()), pc::Fps::F60);
    }

    #[tokio::test]
    async fn lists_and_rejects_through_the_blocking_pool() {
        let capture = DesktopCapture;
        assert!(capture.midi_inputs().await.is_ok());
        let gone = capture
            .camera(CameraId("no such camera".into()), CameraSize::P480)
            .await;
        assert_eq!(gone.err(), Some(CaptureError::NotFound));
    }
}

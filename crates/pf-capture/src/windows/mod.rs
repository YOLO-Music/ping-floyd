//! The windows backend (#985). Stubs until its half lands; the signatures are the contract with lib.rs.

use crate::{
    AudioStream, Camera, CameraId, CaptureError, Fps, MidiInput, MidiPort, MidiPortId, Res, Source, VideoStream,
};

const WHY: &str = "the windows backend isn't built yet";

pub(crate) fn list_sources() -> Result<Vec<Source>, CaptureError> {
    Err(CaptureError::Unsupported(WHY))
}

pub(crate) fn start_video(_: &Source, _: Res, _: Fps) -> Result<VideoStream, CaptureError> {
    Err(CaptureError::Unsupported(WHY))
}

pub(crate) fn start_app_audio(_: &Source) -> Result<AudioStream, CaptureError> {
    Err(CaptureError::Unsupported(WHY))
}

pub(crate) fn cameras() -> Result<Vec<Camera>, CaptureError> {
    Err(CaptureError::Unsupported(WHY))
}

pub(crate) fn start_camera(_: &CameraId, _: Res, _: Fps) -> Result<VideoStream, CaptureError> {
    Err(CaptureError::Unsupported(WHY))
}

pub(crate) fn midi_inputs() -> Result<Vec<MidiPort>, CaptureError> {
    Err(CaptureError::Unsupported(WHY))
}

pub(crate) fn open_midi(_: &MidiPortId) -> Result<MidiInput, CaptureError> {
    Err(CaptureError::Unsupported(WHY))
}

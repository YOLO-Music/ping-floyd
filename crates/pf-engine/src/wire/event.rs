//! What the engine tells the app.

use super::{BackendKind, DeviceEntry, base64_bytes, engine_rate};
use serde::{Deserialize, Serialize};

/// What the engine tells the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum EngineEvent {
    /// The shared memory is mapped and requests are read.
    Ready,
    /// A backend's devices.
    Devices {
        /// The backend.
        backend: BackendKind,
        /// Its devices.
        devices: Vec<DeviceEntry>,
    },
    /// The device runs.
    Opened {
        /// What its driver reports as input plus output latency, if anything.
        reported_latency_frames: Option<u32>,
        /// The rate those frames are at, in hertz.
        #[serde(default = "engine_rate")]
        sample_rate: u32,
    },
    /// Which device an open picked and how it runs, for "Running on …"; `Opened` follows.
    Picked {
        /// The device's name.
        device: String,
        /// Its device API's name.
        path: String,
        /// Why a better way was passed over (exclusive mode clicked), in plain words.
        refused: Option<String>,
        /// An ASIO driver's input and output channels: no device list has it, so this is all the app hears of it.
        #[serde(default)]
        driver: Option<(u16, u16)>,
    },
    /// A round trip measured: input plus output latency, in frames; `None` when no click came back in a second.
    RoundTrip {
        /// The frames from the impulse going out to it coming back.
        frames: Option<u32>,
    },
    /// How late the track bus goes to friends (`Request::TrackSend`): the device's round trip, in frames at 48 kHz.
    TrackDelay {
        /// The frames.
        frames: u32,
    },
    /// A strip's insert chain now delays it by `frames`.
    Latency {
        /// The strip.
        strip: usize,
        /// Its chain's latency.
        frames: usize,
    },
    /// The device stopped by itself (unplugged, or another app moved its rate) and was closed; it stays closed
    /// until the user picks it again (a restart doesn't reopen it). A driver reset never comes here: the engine
    /// reopens that at once.
    Ended {
        /// What the strip says, in plain words ([`pf_audio_io::policy::Stopped::says`]).
        reason: String,
    },
    /// A plug-in's state changed (a knob in its editor): the app keeps it, so a restart and the saved rack bring
    /// it back. Polled every few seconds; only sent when it differs.
    State {
        /// The strip's own id ([`crate::StripSpec::id`]): the strips may have moved while this was on its way.
        id: u32,
        /// The strip.
        strip: usize,
        /// The slot.
        slot: usize,
        /// The plug-in's uid, so a state never lands on a plug-in placed since.
        uid: String,
        /// Its component's bytes.
        #[serde(with = "base64_bytes")]
        component: Vec<u8>,
        /// Its controller's bytes.
        #[serde(with = "base64_bytes")]
        controller: Vec<u8>,
    },
    /// Something asked couldn't be done; `reason` is the underlying error.
    Failed {
        /// What was asked: "open", "devices", "insert", "editor", "strips", "request", "measure", "state", "aux",
        /// "output" or "song" (a file of the jam song that can't be read, once for each song it's new to).
        what: String,
        /// The strip and slot it was about, if any; for "aux", the aux slot and 0.
        at: Option<(usize, usize)>,
        /// Why.
        reason: String,
        /// For "insert": the uid of the plug-in that failed, so it marks the slot only if that plug-in still sits
        /// there (a failure can land after a move or a replace). For "open": the device asked for
        /// (`InputPick::id`, or its label where that's empty), as another open can replace it meanwhile. For "song":
        /// the file's path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uid: Option<String>,
    },
    /// An aux slot's source runs (again, after a device open).
    AuxRunning {
        /// The slot.
        slot: usize,
        /// The app's or the device's name.
        name: String,
    },
    /// The output on another device runs (again, after a device open).
    OutputRunning {
        /// The device's name.
        name: String,
    },
}

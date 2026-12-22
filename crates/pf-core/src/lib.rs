//! Session, state, view models and the platform traits (ADR-021, 025, 026).
//!
//! The UI sends [`Command`]s to the `Store` task, which owns all state and publishes [`RoomVm`], [`ChatVm`] and
//! [`PeopleVm`] over `watch` channels, plus one-off [`Event`]s over an `mpsc`. Headless: nothing here draws or plays.

// Field names are the product's own words (parity.md); a doc line per field would only repeat them.
#![allow(missing_docs)]

mod account;
mod alerts;
mod call;
pub mod chat;
mod command;
mod error;
pub mod inbox;
pub mod invite;
pub mod inviting;
pub mod jam;
mod js;
pub(crate) mod jsre;
pub mod keys;
mod loss;
mod mixer;
#[cfg(not(target_arch = "wasm32"))]
mod native;
pub mod notice;
pub mod notify;
/// People and status rules the UIs share (#998).
pub mod people;
mod platform;
pub mod presets;
mod room_space;
mod rooms;
pub mod saved;
pub mod schedule;
mod share;
mod store;
pub mod testing;
mod vm;

pub use account::{
    AccessVm, AccountCommand, AccountCore, AccountEvent, AccountIdentity, AccountVm, DeviceVm, DmSync, ROOMS_GONE_MAX,
    ROOMS_MAX, SignedInVm, WaitingInvite, account_who, http_url, is_ours, rooms_cut, spawn_account,
};
pub use alerts::{Alert, AlertIn, Badge, Level, alert_of, badge_of, mentions, mute_on};
pub use call::{AudioQuality, CallEvent, CallVm, Ears, Gains, VoiceBuffer};
pub use chat::files::FileEvent;
pub use command::{Command, JoinRequest, RoomUrl};
pub use error::Error;
pub use loss::{UpLoss, loss_hint};
pub use mixer::{
    AddGuess, AudioDevice, AudioDeviceVm, AuxSource, BUFFERS, COLORS, DeviceChoiceVm, DeviceGroup, DeviceRow,
    EngineChange, EngineInput, EngineMix, EngineOpen, EngineSlot, EngineStrip, FLOOR_DB, GATE_DB, GateVm,
    InputChoiceVm, JamRack, JamRoute, JamStripVm, MAX_STRIPS, MasterVm, Mixer, MixerCommand, MixerCore, MixerVm,
    NoiseMode, PlaysFor, Plugin, RacksVm, SLOTS, SONG_MAX_DB, SavedVm, SceneCommand, SlotAt, SlotVm, StripId, StripVm,
    Track, device_groups, spawn_mixer,
};
#[cfg(not(target_arch = "wasm32"))]
pub use native::{TokioClock, UreqHttp, WsSocket};
pub use platform::{
    Clock, Conn, Http, HttpAnswer, Identity, KeepPeople, MaybeSend, NoIdentity, NoReads, ReadStore, Socket, Storage,
};
pub use room_space::{RoomSpace, Usage};
pub use rooms::{Apart, Rooms, spawn_rooms};
pub use share::{
    Allow, CameraDevice, CameraDialogVm, CameraId, CameraRes, Capture, CaptureError, LiveCameraVm, LiveShareVm,
    PickerVm, ShareCommand, ShareCore, ShareFps, ShareOptions, ShareRes, ShareVm, SourceId, SourceKind, SourceVm,
    Started, Thumb, spawn_share,
};
pub use store::{Core, spawn, spawn_with, spawn_with_reads};
pub use vm::{
    ChannelVm, ChatVm, Delivery, DmVm, Event, FileVm, GifsVm, ImageVm, MessageVm, OfflineVm, PeopleVm, PersonVm, Phase,
    PollOptionVm, PollVm, PreviewVm, Problem, ReactionVm, RiffVm, RoomVm, SearchVm, SoundsVm, StickerVm,
};

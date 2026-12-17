//! Session, state, view models and the platform traits (ADR-021, 025, 026).
//!
//! The UI sends [`Command`]s to the `Store` task, which owns all state and publishes [`RoomVm`], [`ChatVm`] and
//! [`PeopleVm`] over `watch` channels, plus one-off [`Event`]s over an `mpsc`. Headless: nothing here draws or plays.

// Field names are the product's own words (parity.md); a doc line per field would only repeat them.
#![allow(missing_docs)]

mod account;
mod alerts;
pub mod chat;
mod command;
mod error;
pub mod helpers;
pub mod jam;
mod mixer;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod notify;
mod platform;
mod share;
mod store;
pub mod testing;
mod vm;

pub use account::{
    AccessVm, AccountCommand, AccountCore, AccountEvent, AccountIdentity, AccountVm, DeviceVm, SignedInVm,
    spawn_account,
};
pub use alerts::{Alert, AlertIn, Badge, Level, alert_of, badge_of, mentions, mute_on};
pub use command::{Command, JoinRequest, RoomUrl};
pub use error::Error;
pub use mixer::{
    COLORS, EngineChange, EngineInput, EngineMix, EngineSlot, EngineStrip, FLOOR_DB, GATE_DB, GateVm, MasterVm, Mixer,
    MixerCommand, MixerCore, MixerVm, Plugin, SLOTS, SlotAt, SlotVm, StripId, StripVm, Track, spawn_mixer,
};
#[cfg(not(target_arch = "wasm32"))]
pub use native::{TokioClock, UreqHttp, WsSocket};
pub use notify::{
    Alerts, ChannelNotifyVm, DND_FOR, InboxRow, MSG_FILE_MAX, MSG_SEC_MAX, MUTES, Notifier, NotifyCommand, NotifyVm,
    RoomNotifyVm, SoundKind, Switch, Target, Toast, View, inbox_of, inbox_query, jam_alert_of, msg_sound_error,
    read_all, sound_kind, title_of,
};
pub use platform::{
    Clock, Conn, Http, HttpAnswer, Identity, MaybeSend, NoIdentity, NoReads, ReadStore, Socket, Storage,
};
pub use share::{
    CameraDevice, CameraDialogVm, CameraId, CameraRes, Capture, CaptureError, LiveCameraVm, LiveShareVm, PickerVm,
    ShareCommand, ShareCore, ShareFps, ShareOptions, ShareRes, ShareVm, SourceId, SourceKind, SourceVm, Started, Thumb,
    spawn_share,
};
pub use store::{Core, spawn, spawn_with, spawn_with_reads};
pub use vm::{
    ChannelVm, ChatVm, Delivery, DmVm, Event, FileVm, GifsVm, ImageVm, MessageVm, OfflineVm, PeopleVm, PersonVm, Phase,
    PollOptionVm, PollVm, PreviewVm, Problem, ReactionVm, RoomVm, SearchVm,
};

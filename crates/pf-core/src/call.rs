//! What the calls need from the session (ADR-021): who to call, the room's signals, Mute and Deafen, each
//! friend's gains, and the call settings. The core sends [`CallEvent`]s on `Core::calls`; the platform runs the
//! calls (pf-rtc on desktop) and sends their signalling back with `Command::Signal`. Nothing here touches audio.

use std::collections::BTreeMap;

use pf_proto::{IceServer, MemberId, Signal};

/// What the calls should do now.
#[derive(Debug, Clone, PartialEq)]
pub enum CallEvent {
    /// Who else is in our voice channel while the roster has us there too (empty when we're not, or once we
    /// leave): calls follow it. `ice_servers` are the room's (`welcome.iceServers`), with new logins after every
    /// reconnect: for new calls and ICE restarts, never a reason to end a call. Only a new `me` is.
    Peers {
        me: MemberId,
        members: Vec<MemberId>,
        ice_servers: Vec<IceServer>,
    },
    /// A friend's `signal`, as the room relayed it.
    Signal { from: MemberId, data: Signal },
    /// The room was away, or a friend was, and everyone is back: what was sent meanwhile is lost, so an offer still
    /// without its answer goes out again.
    Back,
    /// Muted or deafened: our tracks send nothing at all.
    Muted(bool),
    /// Each friend's playback gains, with Deafen, their Mute for me and Mute friends' instruments applied.
    Gains(BTreeMap<MemberId, Gains>),
    /// Another room's call from here on (ids start over, the old calls are closed): answer `Command::HandedOver`, so a
    /// signal sent for the old room never reaches the new one.
    HandOver,
    /// The Audio quality choice.
    Quality(AudioQuality),
    /// Max everything: our speech at the music rate too.
    MaxAll(bool),
    /// The voice buffer.
    Buffer(VoiceBuffer),
}

/// One friend's playback gains, linear (0 silences).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gains {
    pub voice: f32,
    pub instrument: f32,
    /// Their screen share's sound.
    pub share: f32,
}

impl Gains {
    /// Before any gains came: everything at 100%.
    pub const UNITY: Self = Self {
        voice: 1.0,
        instrument: 1.0,
        share: 1.0,
    };
}

/// Your own mix of one friend (My ears): only for you, kept by their name.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Ears {
    /// Their voice, 0 to 1 (no boost above 100%, as today).
    pub volume: f32,
    /// Mute for me.
    pub muted: bool,
    /// Their instrument track, 0 to 1, apart from their voice.
    pub instrument_volume: f32,
    pub instrument_muted: bool,
    /// Their shared computer sound, 0 to 1, its own (today's `shareVolume`/`shareMuted`).
    #[serde(default = "one")]
    pub share_volume: f32,
    #[serde(default)]
    pub share_muted: bool,
}

fn one() -> f32 {
    1.0
}

impl Default for Ears {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
            instrument_volume: 1.0,
            instrument_muted: false,
            share_volume: 1.0,
            share_muted: false,
        }
    }
}

impl Ears {
    /// What the engine plays them at.
    pub(crate) fn gains(self, deafened: bool, instruments_off: bool) -> Gains {
        let voice = if deafened || self.muted {
            0.0
        } else {
            self.volume.clamp(0.0, 1.0)
        };
        let instrument = if deafened || self.muted || self.instrument_muted || instruments_off {
            0.0
        } else {
            self.instrument_volume.clamp(0.0, 1.0)
        };
        let share = if deafened || self.share_muted {
            0.0
        } else {
            self.share_volume.clamp(0.0, 1.0)
        };
        Gains {
            voice,
            instrument,
            share,
        }
    }
}

/// Today's Audio quality choices (per device): Max (speech 128 kbps, music and instruments 510), High (96/320),
/// Data saver (64/128).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AudioQuality {
    #[default]
    Max,
    High,
    DataSaver,
}

/// Today's voice buffer: Lowest latency (WebRTC's own floor) or Smoothest (at least 60 ms, for a spiky line).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VoiceBuffer {
    #[default]
    Lowest,
    Smoothest,
}

/// The call's own settings and state, as the UI draws them (the voice bar, User settings' Voice and audio).
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
#[allow(clippy::struct_excessive_bools)] // one per switch, as the UI draws them
pub struct CallVm {
    /// The voice channel we joined, if any.
    pub voice: Option<String>,
    pub muted: bool,
    pub deafened: bool,
    /// Mute friends' instruments.
    pub instruments_off: bool,
    pub quality: AudioQuality,
    /// Max everything (off by default): speech at the music rate too.
    pub max_all: bool,
    pub buffer: VoiceBuffer,
    /// Friends whose call is up, as the platform's calls last said (`Command::CallState`); a friend in our channel
    /// who isn't here is still connecting.
    pub up: Vec<MemberId>,
    /// Friends heard speaking now.
    pub speaking: Vec<MemberId>,
    /// Friends whose camera is on (we receive it).
    pub cameras: Vec<MemberId>,
    /// Friends sending an instrument track (their own volume in My ears).
    pub instruments: Vec<MemberId>,
    /// Friends whose screen share we receive (they send it only while we watch).
    pub shares: Vec<MemberId>,
}

impl CallVm {
    /// The Mute button, wherever it is: it never changes Deafen, as today (`toggleMute`). The mic is live only when
    /// neither is on.
    #[must_use]
    pub fn toggle_mute(&self) -> crate::Command {
        let (muted, deafened) = (!self.muted, self.deafened);
        crate::Command::SetMic { muted, deafened }
    }
}

impl CallVm {
    /// Only the settings (per device), for a room that starts over: leaving or switching rooms keeps them.
    #[must_use]
    pub(crate) fn settings(&self) -> Self {
        Self {
            instruments_off: self.instruments_off,
            quality: self.quality,
            max_all: self.max_all,
            buffer: self.buffer,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Ears;

    #[test]
    fn deafen_and_mutes_win_over_every_volume() {
        let ears = Ears {
            volume: 0.5,
            instrument_volume: 2.0,
            ..Ears::default()
        };
        let g = ears.gains(false, false);
        assert!((g.voice - 0.5).abs() < f32::EPSILON && (g.instrument - 1.0).abs() < f32::EPSILON);
        assert_eq!(ears.gains(true, false).voice, 0.0);
        assert_eq!(ears.gains(false, true).instrument, 0.0);
        assert!((ears.gains(false, true).voice - 0.5).abs() < f32::EPSILON);
        let muted = Ears { muted: true, ..ears };
        assert_eq!(muted.gains(false, false).instrument, 0.0);
        // a share's sound: its own volume and mute; Deafen wins, their voice's mute doesn't reach it
        assert_eq!(muted.gains(false, false).share, 1.0);
        let share = Ears {
            share_volume: 0.25,
            ..Ears::default()
        };
        assert_eq!(share.gains(false, true).share, 0.25);
        assert_eq!(share.gains(true, false).share, 0.0);
        assert_eq!(
            Ears {
                share_muted: true,
                ..share
            }
            .gains(false, false)
            .share,
            0.0
        );
    }

    #[test]
    fn ears_saved_before_shares_load() {
        let old: Ears =
            serde_json::from_str(r#"{"volume":0.5,"muted":false,"instrument_volume":1,"instrument_muted":false}"#)
                .unwrap();
        assert_eq!((old.share_volume, old.share_muted), (1.0, false));
    }
}

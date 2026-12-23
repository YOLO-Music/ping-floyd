//! Voice: the channel we're in, the jam room's voice, and what the calls are told.

use std::collections::BTreeMap;

use pf_proto::{ClientMsg, IceServer, MemberId, Signal, Voice};

use crate::call::{CallEvent, Gains};

use crate::command::Command;

use super::{JAM_VOICE, Store};
use crate::platform::{Clock, Identity, ReadStore, Socket};
use crate::vm::Event;

/// What the calls were last told (`sync_calls`).
#[derive(Default)]
pub(super) struct Told {
    peers: Option<(MemberId, Vec<MemberId>, Vec<IceServer>)>,
    gains: BTreeMap<MemberId, Gains>,
    muted: bool,
}

impl<S: Socket, C: Clock, I: Identity, R: ReadStore> Store<S, C, I, R> {
    pub(super) fn call_command(&mut self, c: Command) {
        match c {
            Command::Signal { to, data } => {
                // nothing else repeats a press that is lost to a connection that is away, ours or theirs
                if matches!(data, Signal::Watch { .. }) && (self.signals_lost || !self.is_joined()) {
                    self.watch_again.insert(to.clone(), data.clone());
                }
                self.send(&ClientMsg::Signal { to, data });
            }
            Command::Ring { to } => self.send(&ClientMsg::Ring { to }),
            Command::SetEars { name, ears } => {
                self.ears_set(&name, ears);
                self.paint_people();
            }
            Command::SetInstrumentsOff(off) => self.room.call.instruments_off = off,
            Command::CallState {
                up,
                speaking,
                cameras,
                instruments,
                shares,
            } => {
                let c = &mut self.room.call;
                (c.up, c.speaking, c.cameras, c.instruments, c.shares) = (up, speaking, cameras, instruments, shares);
            }
            Command::SetAudioQuality(q) if q != self.room.call.quality => {
                self.room.call.quality = q;
                self.call(CallEvent::Quality(q));
            }
            Command::SetMaxEverything(on) if on != self.room.call.max_all => {
                self.room.call.max_all = on;
                self.call(CallEvent::MaxAll(on));
            }
            Command::SetVoiceBuffer(b) if b != self.room.call.buffer => {
                self.room.call.buffer = b;
                self.call(CallEvent::Buffer(b));
            }
            _ => {}
        }
    }

    pub(super) fn call(&self, e: CallEvent) {
        let _ = self.out.calls.send(e);
    }

    /// A take mutes you in voice (today's `recMute`): friends shouldn't hear it, but a song's jam voice hears it live.
    /// The end unmutes only if the take muted you; already muted stays muted.
    pub(super) fn rec_mute(&mut self) {
        let take = self.jam.my_take();
        if take == self.rec_mute.0 {
            return;
        }
        let (muted, deafened) = self.mic.unwrap_or_default();
        let jam_voice = (take.as_ref()).is_some_and(|song| self.voice.as_deref() == Some(&format!("jam:{song}")));
        match &take {
            Some(_) if !muted && !jam_voice => {
                self.mic = Some((true, deafened));
                self.send(&ClientMsg::Mic { muted: true, deafened });
                self.rec_mute.1 = true;
            }
            None if std::mem::take(&mut self.rec_mute.1) => {
                self.mic = Some((false, deafened));
                self.send(&ClientMsg::Mic { muted: false, deafened });
            }
            _ => {}
        }
        // heard live in its song's jam voice: not handled, so moving to another channel mid-take still mutes
        self.rec_mute.0 = take.filter(|_| !jam_voice);
        self.jam.set_rec_muted(self.rec_mute.1);
    }

    /// Tells the calls what changed: who to call (our voice channel, as the roster has it; ghosts stay until they're
    /// back or gone), Mute and Deafen, and each friend's gains.
    pub(super) fn sync_calls(&mut self) {
        let (muted, deafened) = self.mic.unwrap_or_default();
        self.room.call.voice.clone_from(&self.voice);
        (self.room.call.muted, self.room.call.deafened) = (muted, deafened);
        // by device, never the merged list of people: a call is with the one device that is in voice
        let is_me = |id: &MemberId| Some(id) == self.room.me.as_ref();
        let mine = self.present().find(|(m, ..)| is_me(&m.id)).map(|(_, _, v)| v);
        let members: Vec<MemberId> = match (mine, &self.voice) {
            (Some(v @ Voice::In(_)), Some(_)) => {
                let mut ids: Vec<MemberId> = (self.present())
                    .filter(|(m, _, voice)| !is_me(&m.id) && *voice == v)
                    .map(|(m, ..)| m.id.clone())
                    .collect();
                ids.sort();
                ids.dedup();
                ids
            }
            _ => Vec::new(),
        };
        let me = self
            .room
            .me
            .clone()
            .or_else(|| self.told.peers.as_ref().map(|(me, ..)| me.clone()));
        if let Some(me) = me {
            let now = Some((me.clone(), members.clone(), self.ice_servers.clone()));
            // nothing to say to calls that never started
            if now != self.told.peers && (self.told.peers.is_some() || !members.is_empty()) {
                self.told.peers = now;
                self.call(CallEvent::Peers {
                    me,
                    members,
                    ice_servers: self.ice_servers.clone(),
                });
            }
        }
        let silent = muted || deafened;
        if silent != self.told.muted {
            self.told.muted = silent;
            self.call(CallEvent::Muted(silent));
        }
        let gains: BTreeMap<MemberId, Gains> = (self.present())
            .filter(|(m, ..)| Some(&m.id) != self.room.me.as_ref())
            .map(|(m, ..)| {
                let ears = self.ears_for(&m.name);
                (m.id.clone(), ears.gains(deafened, self.room.call.instruments_off))
            })
            .collect();
        if gains != self.told.gains {
            self.told.gains.clone_from(&gains);
            self.call(CallEvent::Gains(gains));
        }
        if self.signals_lost && self.is_joined() && self.ghosts.is_empty() {
            self.signals_lost = false;
            for (to, data) in std::mem::take(&mut self.watch_again) {
                self.send(&ClientMsg::Signal { to, data });
            }
            self.call(CallEvent::Back);
        }
    }

    /// Into a voice channel, or out of voice.
    pub(super) fn set_voice(&mut self, channel: Option<String>) {
        let jam = |v: &Option<String>| v.as_deref().is_some_and(|v| v.starts_with("jam:"));
        // asked twice (a double click): the wait for the room's answer goes on
        if self.voice == channel {
            return;
        }
        self.jam_voice_timer = None;
        let joining = self.voice.is_none();
        if jam(&channel) {
            if !jam(&self.voice) {
                self.voice_back.clone_from(&self.voice);
            }
            // an older room server ignores a jam voice: its roster never has us there
            self.jam_voice_timer = Some(Box::pin(self.clock.sleep(JAM_VOICE)));
        } else {
            self.voice_back = None;
        }
        self.voice.clone_from(&channel);
        self.send_voice(None);
        // muted before this room let us in: it was never told
        if let Some((muted, deafened)) = self.mic.filter(|m| joining && (m.0 || m.1)) {
            self.send(&ClientMsg::Mic { muted, deafened });
        }
        let fx = self.jam.voice_asked(channel, self.clock.now_ms());
        self.jam_effects(fx);
    }

    /// A channel deleted while we asked into it: the room ignores the join, so go back (voice.ts).
    pub(super) fn asked_voice_kept(&mut self) {
        let Some(asked) = self.voice.as_deref().filter(|v| !v.starts_with("jam:")) else {
            return;
        };
        let there = (self.raw.iter())
            .any(|m| Some(&m.id) == self.room.me.as_ref() && matches!(&m.voice, Voice::In(c) if c == asked));
        if !there && !self.room.voice_channels.iter().any(|c| c == asked) {
            self.set_voice(None);
            self.event(Event::Notice("That voice channel was deleted.".into()));
        }
    }

    pub(super) fn leave_jam_voice(&mut self) {
        // a second Leave would drop you out of the channel you went back to
        if !self.voice.as_deref().is_some_and(|v| v.starts_with("jam:")) {
            return;
        }
        let back = self.voice_back.take();
        self.set_voice(back.filter(|b| self.room.voice_channels.contains(b)));
    }

    /// `JAM_VOICE` after joining a song's jam voice: a room that hasn't put us there never will.
    pub(super) fn jam_voice_due(&mut self) {
        let there = (self.raw.iter())
            .find(|m| Some(&m.id) == self.room.me.as_ref())
            .is_some_and(|m| matches!(&m.voice, Voice::In(c) if Some(c) == self.voice.as_ref()));
        if !there && self.is_joined() {
            self.leave_jam_voice();
            self.event(Event::Notice("This room's server doesn't have jam voice yet.".into()));
        }
    }

    /// The room's songs: ours deleted while we're in its jam voice puts us out of voice (the room has us out too, #1194).
    pub(super) fn jam_voice_kept(&mut self, jams: &[pf_proto::JamListItem]) {
        let song = self.voice.as_deref().and_then(|v| v.strip_prefix("jam:"));
        if song.is_some_and(|s| !jams.iter().any(|j| j.id.0 == s)) {
            self.set_voice(None);
            self.event(Event::Notice("The song was deleted, so you left its jam voice.".into()));
        }
    }

    pub(super) fn send_voice(&mut self, click: Option<pf_proto::ClickState>) {
        let msg = ClientMsg::Voice {
            joined: self.voice.is_some(),
            channel: self.voice.clone(),
            click,
        };
        self.send(&msg);
    }
}

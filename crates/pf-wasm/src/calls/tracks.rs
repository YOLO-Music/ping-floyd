//! What goes over a connection and what's played: voice, a share and a camera.

use pf_core::{Gains, VoiceBuffer};
use pf_proto::{MemberId, Signal, StreamKind, StreamLabel};

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    HtmlAudioElement, MediaStream, MediaStreamTrack, RtcPeerConnection, RtcRtpReceiver, RtcRtpSender,
    RtcRtpTransceiver, RtcTrackEvent,
};

use super::{Calls, Kind, Out, Peer, Playing, SMOOTHEST_MS, set_sink, warn};

impl Calls {
    /// The track the calls send as our voice: the mic, or the mixer graph's output; none while Send is off without it.
    pub(super) fn sent_track(&self) -> Option<MediaStreamTrack> {
        let m = self.media.borrow();
        if let Some(t) = &m.sent {
            return Some(t.clone());
        }
        if m.hold {
            return None;
        }
        m.mic.as_ref()?.get_audio_tracks().get(0).dyn_into().ok()
    }

    /// Our share started or ended: every call sends it (the watching ones carry it) or stops sending it.
    pub(super) async fn send_share(&mut self) {
        let share = self.media.borrow().share.as_ref().map(|(s, _)| s.clone());
        let ids: Vec<MemberId> = self.peers.keys().cloned().collect();
        for id in ids {
            self.attach_share(&id, share.as_ref());
            self.offer(&id, false).await;
        }
    }

    /// Today's app and a desktop can stop a whole slot, ours in it with theirs: what of ours sat in a slot they had
    /// accepted and have now stopped is sent again, in a new one (pf-rtc's `Task::revive`, #1589).
    pub(super) fn revive(&mut self, id: &MemberId, (camera, share): (bool, bool)) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        let camera = camera && peer.cam_out.as_ref().is_some_and(|s| slot(&peer.pc, s).is_none());
        let share = share && peer.share_out.iter().any(|s| slot(&peer.pc, s).is_none());
        if camera {
            peer.cam_out = None;
            let cam = self.media.borrow().cam.clone();
            self.attach_camera(id, cam.as_ref());
        }
        if share {
            let stream = self.media.borrow().share.as_ref().map(|(s, _)| s.clone());
            self.attach_share(id, None);
            self.attach_share(id, stream.as_ref());
        }
    }

    /// Tells the page who watches our share (those who said so while we send one).
    pub(super) fn publish_watchers(&self) {
        let mut on: Vec<u32> = (self.peers.iter())
            .filter(|(_, p)| p.watched == Some(true) && !p.share_out.is_empty())
            .map(|(id, _)| id.0)
            .collect();
        on.sort_unstable();
        self.media.borrow_mut().watchers = on;
    }

    pub(super) fn attach_share(&mut self, id: &MemberId, share: Option<&MediaStream>) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        match (share, peer.share_out.is_empty()) {
            (Some(stream), true) => {
                peer.watched = None; // a new share: the last one's watchers say again
                peer.share_out = (stream.get_tracks().iter())
                    .map(|t| peer.pc.add_track_0(&t.unchecked_into(), stream))
                    .collect();
            }
            (None, false) => {
                for sender in peer.share_out.drain(..) {
                    peer.pc.remove_track(&sender);
                }
            }
            _ => {}
        }
        self.publish_watchers();
    }

    /// Our camera came on or went off: every call sends it (labelled first) or stops sending it.
    pub(super) async fn send_camera(&mut self) {
        let cam = self.media.borrow().cam.clone();
        let ids: Vec<MemberId> = self.peers.keys().cloned().collect();
        for id in ids {
            self.attach_camera(&id, cam.as_ref());
            self.offer(&id, false).await;
        }
    }

    /// A new camera replaces the track on every sender, in place.
    pub(super) fn swap_camera(&self) {
        let Some(track) = self
            .media
            .borrow()
            .cam
            .as_ref()
            .and_then(|s| s.get_video_tracks().get(0).dyn_into::<MediaStreamTrack>().ok())
        else {
            return;
        };
        for peer in self.peers.values() {
            if let Some(sender) = &peer.cam_out {
                let swap = JsFuture::from(sender.replace_track(Some(&track)));
                spawn_local(async move {
                    let _ = swap.await;
                });
            }
        }
    }

    pub(super) fn attach_camera(&mut self, id: &MemberId, cam: Option<&MediaStream>) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        match (cam, peer.cam_out.take()) {
            (Some(stream), None) => {
                let Ok(track) = stream.get_video_tracks().get(0).dyn_into::<MediaStreamTrack>() else {
                    return;
                };
                peer.cam_out = Some(peer.pc.add_track_0(&track, stream));
                self.label_camera(id, stream);
            }
            (None, Some(sender)) => peer.pc.remove_track(&sender),
            (_, kept) => peer.cam_out = kept,
        }
    }

    pub(super) fn label_camera(&self, to: &MemberId, stream: &MediaStream) {
        let label = StreamLabel {
            stream: stream.id(),
            kind: StreamKind::Camera,
        };
        self.send(to, Signal::Label { label });
    }

    pub(super) fn track(&mut self, id: MemberId, generation: u64, event: &RtcTrackEvent) {
        let Some(stream) = event.streams().get(0).dyn_into::<MediaStream>().ok() else {
            return;
        };
        if event.track().kind() == "video" {
            // a labelled camera; any other video is a screen share, which the sharer sends once we say we watch
            let camera = self.cam_labels.get(&id) == Some(&stream.id());
            let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
                return;
            };
            if camera {
                peer.cam_in = Some((stream, event.transceiver()));
            } else {
                peer.share_in = Some((stream, event.transceiver()));
                let watch = self.watching.contains(&id);
                self.send(&id, Signal::Watch { watch });
            }
            return;
        }
        let kind = match self.labels.get(&id) {
            Some(l) if *l == stream.id() => Kind::Instrument,
            _ if stream.get_video_tracks().length() > 0 => Kind::Share,
            _ => Kind::Voice,
        };
        let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
            return;
        };
        // an older app's second audio track has no label: it plays beside the voice, in the instrument's place
        let second = kind == Kind::Voice && peer.kinds.contains(&kind);
        let kind = if second { Kind::Instrument } else { kind };
        // one voice and one instrument per friend
        if peer.kinds.contains(&kind) {
            return;
        }
        peer.kinds.push(kind);
        self.hold(&event.receiver());
        self.play(id, kind, stream);
    }

    /// Plays a friend's track: through Web Audio on the speaker path, else an `<audio>`, at their gain.
    pub(super) fn play(&mut self, from: MemberId, kind: Kind, stream: MediaStream) {
        let graph = {
            let media = self.media.borrow();
            media.actx.as_ref().filter(|_| media.speaker).and_then(|actx| {
                let src = actx.create_media_stream_source(&stream).ok()?;
                let gain = actx.create_gain().ok()?;
                src.connect_with_audio_node(&gain).ok()?;
                gain.connect_with_audio_node(&actx.destination()).ok()?;
                Some(Out::Graph(src, gain))
            })
        };
        let out = graph.or_else(|| {
            let audio = HtmlAudioElement::new().ok()?;
            audio.set_autoplay(true);
            audio.set_src_object(Some(&stream));
            let sink = self.media.borrow().sink.clone();
            if !sink.is_empty() {
                set_sink(&audio, &sink);
            }
            web_sys::window()?.document()?.body()?.append_child(&audio).ok()?;
            Some(Out::Element(audio))
        });
        let Some(out) = out else {
            return warn("can't play a friend", &JsValue::NULL);
        };
        let playing = Playing {
            from,
            kind,
            stream,
            out,
        };
        self.apply(&playing);
        self.playing.push(playing);
    }

    pub(super) fn apply(&self, p: &Playing) {
        let g = self.gains.get(&p.from).copied().unwrap_or(Gains::UNITY);
        let v = match p.kind {
            Kind::Voice => g.voice,
            Kind::Instrument => g.instrument,
            Kind::Share => g.share,
        };
        match &p.out {
            // shortcut: iOS ignores <audio>.volume, so the iPhone's earpiece path is mute-only; route it through a
            // GainNode too if iPhone users ask
            Out::Element(a) => {
                a.set_volume(f64::from(v));
                a.set_muted(v == 0.0);
            }
            Out::Graph(_, gain) => gain.gain().set_value(v),
        }
    }

    pub(super) fn hold(&self, receiver: &RtcRtpReceiver) {
        let ms = match self.buffer {
            VoiceBuffer::Lowest => JsValue::NULL,
            VoiceBuffer::Smoothest => SMOOTHEST_MS.into(),
        };
        // an unstable web-sys API: set as a property (a browser without it ignores it)
        let _ = js_sys::Reflect::set(receiver, &"jitterBufferTarget".into(), &ms);
    }
}

/// The live transceiver that has `sender`: its mid.
fn slot(pc: &RtcPeerConnection, sender: &RtcRtpSender) -> Option<Option<String>> {
    (pc.get_transceivers().iter())
        .map(|t| t.unchecked_into::<RtcRtpTransceiver>())
        // read as a property: web-sys's enum has no `stopped`
        .filter(|t| js_sys::Reflect::get(t, &"currentDirection".into()).is_ok_and(|d| d != "stopped"))
        .find(|t| t.sender() == *sender)
        .map(|t| t.mid())
}

impl Peer {
    /// Whether our camera, and our share, sit in a slot the friend's last description has.
    pub(super) fn accepted(&self) -> (bool, bool) {
        let theirs = self
            .pc
            .current_remote_description()
            .map(|d| d.sdp())
            .unwrap_or_default();
        let has = |sender: &RtcRtpSender| {
            let mid = slot(&self.pc, sender).flatten();
            mid.is_some_and(|m| theirs.lines().any(|l| l.strip_prefix("a=mid:") == Some(&m)))
        };
        (self.cam_out.as_ref().is_some_and(has), self.share_out.iter().any(has))
    }
}

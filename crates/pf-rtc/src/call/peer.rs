//! One friend's `PeerConnection`: our tracks on it, its callbacks into the calls task, and the SDP steps
//! (today's rtc.ts `createPeer`, `setLocal`, `handleSignal`).

use libwebrtc::MediaType;
use libwebrtc::media_stream_track::MediaStreamTrack;
use libwebrtc::peer_connection::TrackEvent;
use libwebrtc::prelude::{
    AnswerOptions, IceCandidate, OfferOptions, PeerConnection, PeerConnectionFactory, PeerConnectionState,
    RtcAudioTrack, RtcConfiguration, RtpSender, RtpTransceiver, RtpTransceiverDirection, RtpTransceiverInit, SdpType,
    SessionDescription, SignalingState,
};
use libwebrtc::rtp_parameters::RtpCodecCapability;
use pf_proto::{MemberId, Signal};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

use super::TrackKind;
use crate::Error;
use crate::sdp::{ice_ufrag, munge_opus, sending, turned};

/// About 10 s.
const RESEND_POLLS: u32 = 5;

/// What libwebrtc's callbacks tell the calls task, tagged with the peer's generation so a rebuilt peer
/// ignores its predecessor's late callbacks.
pub(crate) enum Event {
    Candidate(MemberId, u64, IceCandidate),
    State(MemberId, u64, PeerConnectionState),
    Track(MemberId, u64, TrackEvent),
    Watchdog(MemberId, u64),
    /// A description of ours or theirs was refused.
    Refused(MemberId, u64),
}

/// What we send besides the voice.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Own {
    Screen,
    Sound,
    Camera,
    Instrument,
}

/// A track we send: its libwebrtc track and the stream id friends see (and a `label` names).
#[derive(Clone)]
pub(crate) struct Sent {
    pub(crate) track: RtcAudioTrack,
    pub(crate) stream: String,
}

#[allow(clippy::struct_excessive_bools)] // the call's own flags, each read on its own
pub(crate) struct Peer {
    pub(crate) pc: PeerConnection,
    pub(crate) generation: u64,
    /// The higher id yields on an offer collision (perfect negotiation); the lower id started the call.
    pub(crate) polite: bool,
    pub(crate) ignore_offer: bool,
    /// It has connected at least once (the watchdog's test).
    pub(crate) connected: bool,
    /// It is connected now (the tile's): off while ICE is disconnected or failed.
    pub(crate) live: bool,
    /// Our offer and its candidates, as sent, for [`Peer::unanswered`].
    offered: Vec<Signal>,
    /// An ICE restart wanted while an offer waited for its answer: made after it.
    pub(crate) restart: bool,
    /// Our last offer was an ICE restart.
    restarting: bool,
    /// Stats polls our offer has waited for its answer, or the call has been down.
    waited: u32,
    /// Stats polls until our offer follows a `rollback` (`Task::resend`); 0: none sent.
    pub(crate) follow_up: u8,
    /// An offer is wanted though nothing of ours is new (`Task::follow_up`).
    pub(crate) anew: bool,
    pub(crate) voice: Option<RtpSender>,
    pub(crate) instrument: Option<RtpSender>,
    /// The tasks pumping its received tracks into the engine's rings.
    pub(crate) receiving: Vec<JoinHandle<()>>,
    /// The kinds of track received so far: one of each is taken.
    pub(crate) kinds: Vec<TrackKind>,
    /// What its next stats poll compares with.
    pub(crate) window: super::stats::Window,
    /// Our video senders on it, and its video coming in.
    pub(crate) video: super::video::PeerVideo,
    /// VP8 and what repairs its losses (`only_vp8`).
    vp8: Vec<RtpCodecCapability>,
}

impl Peer {
    pub(crate) fn try_new(
        factory: &PeerConnectionFactory,
        config: RtcConfiguration,
        id: &MemberId,
        polite: bool,
        generation: u64,
        events: &UnboundedSender<Event>,
    ) -> Result<Self, Error> {
        let pc = factory
            .create_peer_connection(config)
            .map_err(|e| Error::WebRtc(e.to_string()))?;
        let (i, tx) = (id.clone(), events.clone());
        pc.on_ice_candidate(Some(Box::new(move |c| {
            drop(tx.send(Event::Candidate(i.clone(), generation, c)));
        })));
        let (i, tx) = (id.clone(), events.clone());
        pc.on_connection_state_change(Some(Box::new(move |s| {
            drop(tx.send(Event::State(i.clone(), generation, s)));
        })));
        let (i, tx) = (id.clone(), events.clone());
        pc.on_track(Some(Box::new(move |t| {
            drop(tx.send(Event::Track(i.clone(), generation, t)));
        })));
        let mut vp8 = factory.get_rtp_receiver_capabilities(MediaType::Video).codecs;
        let others = ["video/VP9", "video/AV1", "video/H264", "video/H265"];
        vp8.retain(|c| !others.iter().any(|o| c.mime_type.eq_ignore_ascii_case(o)));
        Ok(Self {
            pc,
            generation,
            polite,
            ignore_offer: false,
            connected: false,
            live: false,
            offered: Vec::new(),
            restart: false,
            restarting: false,
            waited: 0,
            follow_up: 0,
            anew: false,
            voice: None,
            instrument: None,
            receiving: Vec::new(),
            kinds: Vec::new(),
            window: super::stats::Window::default(),
            video: super::video::PeerVideo::default(),
            vp8,
        })
    }

    /// Our voice: `add_track`, so the answering side's goes in the slot the starter's offer made for it.
    pub(crate) fn add(&self, sent: &Sent) -> Result<RtpSender, Error> {
        self.pc
            .add_track(MediaStreamTrack::Audio(sent.track.clone()), &[sent.stream.as_str()])
            .map_err(|e| Error::WebRtc(e.to_string()))
    }

    /// Any other track of ours, in a slot of its own. `add_track` would take the one a friend's track made: it has a
    /// mid already, so `offer` saw nothing new, and stopping a share or camera would end the friend's track with it.
    pub(crate) fn add_own(&self, track: MediaStreamTrack, stream: &str) -> Result<RtpTransceiver, Error> {
        let init = RtpTransceiverInit {
            direction: RtpTransceiverDirection::SendRecv,
            stream_ids: vec![stream.to_owned()],
            send_encodings: Vec::new(),
        };
        self.pc
            .add_transceiver(track, init)
            .map_err(|e| Error::WebRtc(e.to_string()))
    }

    /// Makes and sets our offer (munged) when a track of ours isn't negotiated yet (no mid). `None` when there's
    /// nothing new, or the connection isn't stable: it's asked again after each description.
    /// We decide this ourselves: libwebrtc's negotiation-needed event can be stale (its freshness check isn't
    /// exposed), and a stale offer from the answering side raced the starter's (a silent track, 1 run in 3).
    pub(crate) async fn offer(&mut self, ice_restart: bool) -> Result<Option<String>, Error> {
        // a new track (no mid yet) or a stopped share or camera needs an offer: libwebrtc drops a stopped
        // transceiver once that's negotiated. So does a track removed from a slot whose description still sends it.
        // Never `current_direction`: unset, it aborts the process.
        let said = self.pc.current_local_description().map(|d| d.to_string());
        let said = said.as_deref().map_or_default(sending);
        let due = self.pc.transceivers().iter().any(|t| match t.direction() {
            RtpTransceiverDirection::Stopped => true,
            RtpTransceiverDirection::RecvOnly | RtpTransceiverDirection::Inactive => {
                t.mid().is_none_or(|m| said.contains(&m.as_str()))
            }
            _ => t.mid().is_none(),
        });
        if self.pc.signaling_state() != SignalingState::Stable {
            self.restart |= ice_restart;
            return Ok(None);
        }
        if !std::mem::take(&mut self.anew) && !ice_restart && !due {
            return Ok(None);
        }
        (self.restarting, self.waited) = (ice_restart, 0);
        self.offered.clear(); // the candidates it gathers from here on are its own
        // offer_to_receive_audio: None keeps our sendrecv transceivers receiving (the default would stop them)
        let options = OfferOptions {
            ice_restart,
            offer_to_receive_audio: None,
            offer_to_receive_video: None,
        };
        self.only_vp8();
        let offer = self
            .pc
            .create_offer(options)
            .await
            .map_err(|e| Error::WebRtc(e.to_string()))?;
        self.set_local(offer, SdpType::Offer).await.map(Some)
    }

    /// The slots the friend sends in, by the last description taken.
    pub(crate) fn theirs(&self) -> Vec<String> {
        let d = self.pc.current_remote_description().map(|d| d.to_string());
        let mids = d.as_deref().map_or_default(sending);
        mids.into_iter().map(str::to_owned).collect()
    }

    /// The live transceiver that sends the track with this id.
    pub(crate) fn slot(&self, track: &str) -> Option<RtpTransceiver> {
        let live = |t: &RtpTransceiver| t.direction() != RtpTransceiverDirection::Stopped;
        let ours = |t: &RtpTransceiver| t.sender().track().is_some_and(|s| s.id() == track);
        self.pc.transceivers().into_iter().find(|t| live(t) && ours(t))
    }

    /// Which of our tracks, besides the voice, sit in a slot the friend's last description has: with their track ids.
    pub(crate) fn accepted(&self) -> Vec<(Own, String)> {
        let theirs = self.pc.current_remote_description().map(|d| d.to_string());
        let theirs = theirs.unwrap_or_default();
        [
            (Own::Screen, &self.video.screen),
            (Own::Sound, &self.video.sound),
            (Own::Camera, &self.video.camera),
            (Own::Instrument, &self.instrument),
        ]
        .into_iter()
        .filter_map(|(own, sender)| Some((own, sender.as_ref()?.track()?.id())))
        .filter(|(_, track)| {
            let mid = self.slot(track).and_then(|t| t.mid());
            mid.is_some_and(|m| theirs.lines().any(|l| l.strip_prefix("a=mid:") == Some(&m)))
        })
        .collect()
    }

    /// Keeps what went out with our offer.
    pub(crate) fn sent(&mut self, signal: &Signal) {
        if self.pc.signaling_state() == SignalingState::HaveLocalOffer {
            self.offered.push(signal.clone());
        }
    }

    /// Our offer still without its answer, to send again: it, the answer or some candidates may have been lost.
    pub(crate) fn unanswered(&self) -> &[Signal] {
        if self.pc.signaling_state() == SignalingState::HaveLocalOffer {
            &self.offered
        } else {
            &[]
        }
    }

    /// Every [`RESEND_POLLS`] stats polls without an answer: our offer may have gone into a friend's dead connection,
    /// which nobody hears of when they resume in time. The same while the call is down: their ICE restart's offer may
    /// have gone into ours. Before the first connect the watchdog rebuilds the call instead.
    pub(crate) fn overdue(&mut self) -> bool {
        let unanswered = self.pc.signaling_state() == SignalingState::HaveLocalOffer;
        let waits = self.connected && (unanswered || !self.live);
        self.waited = if waits { self.waited + 1 } else { 0 };
        waits && self.waited.is_multiple_of(RESEND_POLLS)
    }

    /// Takes a friend's description (munged); answers an offer. `None` when there's nothing to send back.
    pub(crate) async fn take(&mut self, kind: SdpType, sdp: &str) -> Result<Option<String>, Error> {
        let collision = kind == SdpType::Offer && self.pc.signaling_state() != SignalingState::Stable;
        self.ignore_offer = !self.polite && collision;
        if self.ignore_offer {
            return Ok(None);
        }
        // an offer sent twice can be answered twice: the second answer isn't the one to a restart made since
        if kind == SdpType::Answer
            && self.restarting
            && (self.pc.current_remote_description()).is_some_and(|d| ice_ufrag(&d.to_string()) == ice_ufrag(sdp))
        {
            return Ok(None);
        }
        if collision {
            // the polite side drops its own offer for theirs (a browser's implicit rollback)
            let rollback =
                SessionDescription::parse("", SdpType::Rollback).map_err(|e| Error::BadSdp(e.to_string()))?;
            self.pc
                .set_local_description(rollback)
                .await
                .map_err(|e| Error::WebRtc(e.to_string()))?;
        }
        let remote = SessionDescription::parse(&munge_opus(sdp), kind).map_err(|e| Error::BadSdp(e.to_string()))?;
        self.pc
            .set_remote_description(remote)
            .await
            .map_err(|e| Error::WebRtc(e.to_string()))?;
        if kind != SdpType::Offer {
            return Ok(None);
        }
        self.only_vp8();
        let answer = self
            .pc
            .create_answer(AnswerOptions::default())
            .await
            .map_err(|e| Error::WebRtc(e.to_string()))?;
        let answer = self.set_local(answer, SdpType::Answer).await?;
        if self.polite {
            self.offered.clear(); // nothing of ours is out; `lost` tells a turned offer left half done by it
            if let Err(e) = self.settle(&answer, &munge_opus(sdp)).await {
                if self.pc.signaling_state() != SignalingState::Stable {
                    return Err(e);
                }
                tracing::warn!("a crossed offer may cost the voice: {e}"); // refused, the call as it was
            }
        }
        Ok(Some(answer))
    }

    /// Goes over the exchange just answered once more, the other way round, at this end alone: nothing is sent.
    /// libwebrtc's rollback closes every track that an answer of ours was the first to negotiate: the note it takes of a
    /// sender's first encodings outlives the answer, and `Rollback` (`sdp_offer_answer.cc`, M144 and today's main) takes
    /// any note for a new track's. Both voices were gone for good once two offers crossed (#1622). An answer taken clears
    /// the notes. Only the polite side ever rolls back.
    async fn settle(&self, answer: &str, offer: &str) -> Result<(), Error> {
        let (ours, theirs) = turned(answer, offer);
        let parse = |sdp: &str, kind| SessionDescription::parse(sdp, kind).map_err(|e| Error::BadSdp(e.to_string()));
        let (ours, theirs) = (parse(&ours, SdpType::Offer)?, parse(&theirs, SdpType::Answer)?);
        self.pc
            .set_local_description(ours)
            .await
            .map_err(|e| Error::WebRtc(e.to_string()))?;
        self.pc
            .set_remote_description(theirs)
            .await
            .map_err(|e| Error::WebRtc(e.to_string()))
    }

    /// Every video slot, ours and the friend's, lists VP8 alone in each description of ours. A list that changes between
    /// our answer and our next offer (VP9's profiles and H.265's parameters do) has libwebrtc make the slot's decoder
    /// anew, and a packet still waiting for the old one takes the new one's output away for good: the friend's picture
    /// stays dark. And a codec we can only send, listed in an answer, is one our next offer is refused for.
    /// VP8 as in today's app: H.264 stalled `VideoToolbox` for seconds.
    fn only_vp8(&self) {
        for t in self.pc.transceivers() {
            if matches!(t.receiver().track(), Some(MediaStreamTrack::Video(_)))
                && let Err(e) = t.set_codec_preferences(self.vp8.clone())
            {
                tracing::debug!("codec preferences: {e}");
            }
        }
    }

    /// libwebrtc refuses every description after one it failed to apply, a rollback too: the call can only be rebuilt.
    /// It says so when asked for an offer (one refused for its state or its text leaves the call as it was).
    /// So can one left with half of `settle` done.
    pub(crate) async fn lost(&self) -> bool {
        let half_turned = self.pc.signaling_state() == SignalingState::HaveLocalOffer && self.offered.is_empty();
        half_turned || self.pc.create_offer(OfferOptions::default()).await.is_err()
    }

    /// Our own description goes munged too: a Chromium listener decodes stereo only when it says stereo=1.
    async fn set_local(&self, plain: SessionDescription, kind: SdpType) -> Result<String, Error> {
        let sdp = munge_opus(&plain.to_string());
        let munged = SessionDescription::parse(&sdp, kind).map_err(|e| Error::BadSdp(e.to_string()))?;
        if let Err(e) = self.pc.set_local_description(munged).await {
            // as today: a refused edit still gets a call, in mono
            tracing::warn!("stereo SDP refused: {e}");
            let sdp = plain.to_string();
            self.pc
                .set_local_description(plain)
                .await
                .map_err(|e| Error::WebRtc(e.to_string()))?;
            return Ok(sdp);
        }
        Ok(sdp)
    }

    /// Closes the connection; gives back its received tracks' tasks, aborted.
    pub(crate) fn close(&mut self) -> Vec<JoinHandle<()>> {
        for task in &self.receiving {
            task.abort();
        }
        let mut tasks = self.video.close();
        self.pc.close();
        tasks.append(&mut self.receiving);
        tasks
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt as _;

    use super::*;

    fn ufrag(sdp: &str) -> &str {
        sdp.lines().find(|l| l.starts_with("a=ice-ufrag:")).unwrap()
    }

    /// An ICE restart whose offer was lost is sent again, not stuck behind its missing answer; and one wanted while an
    /// offer waits is remembered.
    #[tokio::test]
    async fn a_lost_ice_restart_goes_again() {
        let factory = PeerConnectionFactory::default();
        let (events, _keep) = tokio::sync::mpsc::unbounded_channel();
        let config = || crate::call::rtc_config(&[]);
        let peer = |id: u32| {
            let peer = Peer::try_new(&factory, config(), &MemberId(id), id == 1, 1, &events).unwrap();
            let track = factory.create_audio_track("voice", crate::call::source());
            let stream = "s".into();
            peer.add(&Sent { track, stream }).unwrap();
            peer
        };
        let (mut a, mut b) = (peer(2), peer(1));
        let first = a.offer(false).await.unwrap().unwrap();
        let answer = b.take(SdpType::Offer, &first).await.unwrap().unwrap();
        a.take(SdpType::Answer, &answer).await.unwrap();
        assert_eq!(a.unanswered(), []);

        a.pc.set_configuration(config()).unwrap();
        let restart = a.offer(true).await.unwrap().unwrap();
        assert_ne!(ufrag(&restart), ufrag(&first));
        a.sent(&crate::call::described("offer", restart.clone())); // and lost
        assert_eq!(a.offer(true).await.unwrap(), None);
        assert!(std::mem::take(&mut a.restart), "wanted again: made after this one");
        let Some(Signal::Description { description }) = a.unanswered().first().cloned() else {
            panic!("nothing to send again");
        };
        assert_eq!(description.sdp, restart);
        let answer = b.take(SdpType::Offer, &description.sdp).await.unwrap().unwrap();
        a.take(SdpType::Answer, &answer).await.unwrap();
        assert_eq!(a.pc.signaling_state(), SignalingState::Stable);
        assert_eq!(a.unanswered(), []);
        a.close();
        b.close();
    }

    /// An offer that was only slow is taken twice and answered twice: neither end breaks, and the spare answer isn't
    /// taken for the one to a restart made since.
    #[tokio::test]
    async fn an_offer_and_its_answer_arriving_twice_do_no_harm() {
        let factory = PeerConnectionFactory::default();
        let (events, _keep) = tokio::sync::mpsc::unbounded_channel();
        let peer = |id: u32| {
            let config = crate::call::rtc_config(&[]);
            let peer = Peer::try_new(&factory, config, &MemberId(id), id == 1, 1, &events).unwrap();
            let track = factory.create_audio_track("voice", crate::call::source());
            let stream = "s".into();
            peer.add(&Sent { track, stream }).unwrap();
            peer
        };
        let (mut a, mut b) = (peer(2), peer(1));
        let offer = a.offer(false).await.unwrap().unwrap();
        assert!(
            (0..20).all(|_| !a.overdue()),
            "the watchdog's, before the first connect"
        );
        (a.connected, a.live) = (true, true);
        assert_eq!((1..=10).filter(|_| a.overdue()).count(), 2);
        let answer = b.take(SdpType::Offer, &offer).await.unwrap().unwrap();
        let spare = b.take(SdpType::Offer, &offer).await.unwrap().unwrap();
        assert_eq!(ice_ufrag(&answer), ice_ufrag(&spare));
        a.take(SdpType::Answer, &answer).await.unwrap();
        assert!(a.take(SdpType::Answer, &spare).await.is_err(), "refused");
        assert_eq!(a.pc.signaling_state(), SignalingState::Stable, "and nothing changed");

        let restart = a.offer(true).await.unwrap().unwrap();
        a.take(SdpType::Answer, &spare).await.unwrap();
        assert_eq!(a.pc.signaling_state(), SignalingState::HaveLocalOffer, "still waiting");
        let answer = b.take(SdpType::Offer, &restart).await.unwrap().unwrap();
        a.take(SdpType::Answer, &answer).await.unwrap();
        assert_eq!(a.pc.signaling_state(), SignalingState::Stable);
        assert_eq!((1..=10).filter(|_| a.overdue()).count(), 0, "a healthy call");
        a.live = false;
        assert_eq!(
            (1..=10).filter(|_| a.overdue()).count(),
            2,
            "down, with nothing of ours waiting"
        );
        a.close();
        b.close();
    }
}

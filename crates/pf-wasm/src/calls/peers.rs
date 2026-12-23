//! One connection per member: opening, the offer and answer, ICE and closing.

use pf_core::{Clock, Command, UpLoss};
use pf_proto::{MemberId, SessionDescription, Signal, StreamKind};
use pf_rtc::{ice_ufrag, munge_opus, turned};

use super::{Calls, FOLLOW_UP, Handler, In, Peer, RESEND_POLLS, WATCHDOG, warn};
use crate::browser::WebClock;
use std::cell::Cell;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    MediaStreamTrack, RtcConfiguration, RtcIceCandidateInit, RtcOfferOptions, RtcPeerConnection,
    RtcPeerConnectionIceEvent, RtcPeerConnectionState, RtcRtpTransceiver, RtcRtpTransceiverDirection, RtcSdpType,
    RtcSessionDescriptionInit, RtcSignalingState,
};

async fn answer(pc: &RtcPeerConnection) -> Result<String, JsValue> {
    let answer = JsFuture::from(pc.create_answer()).await?;
    set_local(pc, RtcSdpType::Answer, &answer).await
}

/// pf-rtc's `Peer::settle`, for the browser's own rollback: without it, two offers that cross end our voice at the friend
/// (#1622). The browser takes only an offer it just made, so nothing may be waiting to be offered.
/// shortcut: one who joins with a camera on, or has just stopped a slot, isn't covered until the next offer is answered.
async fn settle(pc: &RtcPeerConnection, answer: &str, offer: &str) -> Result<(), JsValue> {
    let ours = JsFuture::from(pc.create_offer()).await?;
    set_local(pc, RtcSdpType::Offer, &ours).await?;
    let theirs = RtcSessionDescriptionInit::new(RtcSdpType::Answer);
    theirs.set_sdp(&turned(answer, offer).1);
    JsFuture::from(pc.set_remote_description(&theirs)).await?;
    Ok(())
}

/// A slot was stopped, and no offer has said so yet.
fn stopping(pc: &RtcPeerConnection) -> bool {
    let all = pc.get_transceivers();
    all.iter()
        .any(|t| t.unchecked_into::<RtcRtpTransceiver>().direction() == RtcRtpTransceiverDirection::Stopped)
}

fn negotiated(pc: &RtcPeerConnection) -> bool {
    let all = pc.get_transceivers();
    all.iter()
        .all(|t| t.unchecked_into::<RtcRtpTransceiver>().mid().is_some())
}

/// Our own description goes munged too: a Chromium listener decodes stereo only when it says stereo=1.
async fn set_local(pc: &RtcPeerConnection, kind: RtcSdpType, made: &JsValue) -> Result<String, JsValue> {
    let plain = js_sys::Reflect::get(made, &"sdp".into())?
        .as_string()
        .unwrap_or_default();
    let sdp = munge_opus(&plain);
    let munged = RtcSessionDescriptionInit::new(kind);
    munged.set_sdp(&sdp);
    if let Err(e) = JsFuture::from(pc.set_local_description(&munged)).await {
        // as today: a refused edit still gets a call, in mono
        warn("stereo SDP refused", &e);
        let plain_init = RtcSessionDescriptionInit::new(kind);
        plain_init.set_sdp(&plain);
        JsFuture::from(pc.set_local_description(&plain_init)).await?;
        return Ok(plain);
    }
    Ok(sdp)
}

fn described(kind: &str, sdp: String) -> Signal {
    Signal::Description {
        description: SessionDescription {
            kind: kind.to_owned(),
            sdp,
        },
    }
}

impl Calls {
    fn config(&self) -> RtcConfiguration {
        let config: RtcConfiguration = js_sys::Object::new().unchecked_into();
        if let Ok(Ok(ice)) = serde_json::to_string(&self.ice).map(|j| js_sys::JSON::parse(&j)) {
            config.set_ice_servers(&ice);
        }
        config
    }

    /// Signals may have been lost, an offer of theirs among them: on a call that has connected they're told to take it
    /// back (`rollback`), and ours follows (pf-rtc's `Task::resend`, #1589).
    pub(super) fn resend(&mut self, id: &MemberId) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        if !peer.connected {
            return self.send_again(id);
        }
        peer.follow_up = FOLLOW_UP;
        self.send(id, described("rollback", String::new()));
    }

    /// Ours after a `rollback`: the one still without its answer, else a new one.
    async fn follow_up(&mut self, id: &MemberId) {
        let waiting = (self.peers.get(id)).map(|p| p.pc.signaling_state() == RtcSignalingState::HaveLocalOffer);
        match waiting {
            Some(true) => self.send_again(id),
            Some(false) => self.offer(id, false).await,
            None => {}
        }
    }

    /// Our offer still without its answer, again, with the candidates found since.
    fn send_again(&self, id: &MemberId) {
        let Some(peer) = self.peers.get(id) else { return };
        if peer.pc.signaling_state() != RtcSignalingState::HaveLocalOffer {
            return;
        }
        let Some(offer) = peer.pc.local_description() else {
            return;
        };
        // the label that names its camera went just before it, so may be lost too
        if peer.cam_out.is_some()
            && let Some(cam) = &self.media.borrow().cam
        {
            self.label_camera(id, cam);
        }
        peer.resent.set(true);
        self.send(id, described("offer", offer.sdp()));
    }

    /// An offer that got no answer for `RESEND_POLLS` may have gone into a friend's dead connection, which nobody hears
    /// of when they resume in time; while the call is down, theirs may have gone into ours. Before the first connect the
    /// watchdog rebuilds the call instead.
    pub(super) async fn resend_overdue(&mut self) {
        for id in self.peers.keys().cloned().collect::<Vec<_>>() {
            let Some(peer) = self.peers.get_mut(&id) else { continue };
            if peer.follow_up > 0 {
                peer.follow_up -= 1;
                if peer.follow_up == 0 {
                    self.follow_up(&id).await;
                }
                continue;
            }
            let unanswered = peer.pc.signaling_state() == RtcSignalingState::HaveLocalOffer;
            let down = peer.pc.connection_state() != RtcPeerConnectionState::Connected;
            peer.waited = if peer.connected && (unanswered || down) {
                peer.waited + 1
            } else {
                0
            };
            if peer.waited > 0 && peer.waited.is_multiple_of(RESEND_POLLS) {
                self.resend(&id);
            }
        }
    }

    /// Makes our end of a call: as its starter (the lower id), or for a friend's offer.
    pub(super) fn open(&mut self, id: &MemberId) {
        let Some(me) = &self.me else { return };
        self.generation += 1;
        let generation = self.generation;
        let polite = me > id;
        let pc = match RtcPeerConnection::new_with_configuration(&self.config()) {
            Ok(pc) => pc,
            Err(e) => return warn(&format!("call to {}", id.0), &e),
        };
        let (i, tx) = (id.clone(), self.tx.clone());
        let on_candidate = Handler::new(move |e: JsValue| {
            let Some(c) = e.unchecked_into::<RtcPeerConnectionIceEvent>().candidate() else {
                return; // gathering done
            };
            let json = js_sys::JSON::stringify(&c.to_json()).ok().and_then(|s| s.as_string());
            if let Some(c) = json.and_then(|j| serde_json::from_str(&j).ok()) {
                let _ = tx.send(In::Candidate(i.clone(), generation, c));
            }
        });
        let (i, tx) = (id.clone(), self.tx.clone());
        let on_state = Handler::new(move |_| {
            let _ = tx.send(In::State(i.clone(), generation));
        });
        let (i, tx) = (id.clone(), self.tx.clone());
        let on_track = Handler::new(move |e: JsValue| {
            let _ = tx.send(In::Track(i.clone(), generation, e.unchecked_into()));
        });
        pc.set_onicecandidate(Some(on_candidate.as_ref().unchecked_ref()));
        pc.set_onconnectionstatechange(Some(on_state.as_ref().unchecked_ref()));
        pc.set_ontrack(Some(on_track.as_ref().unchecked_ref()));
        let sent = self.sent_track();
        let voice = self.media.borrow().mic.as_ref().and_then(|mic| {
            let raw = mic.get_audio_tracks().get(0).dyn_into::<MediaStreamTrack>().ok()?;
            raw.set_enabled(!self.muted); // a mic opened after Mute (a reload's rejoin)
            let sender = pc.add_track_0(sent.as_ref().unwrap_or(&raw), mic);
            if sent.is_none() {
                // held: the sender stays, so the graph's track can take it over; nothing is connected yet
                let swap = JsFuture::from(sender.replace_track(None));
                spawn_local(async move {
                    let _ = swap.await;
                });
            }
            Some(sender)
        });
        if !polite {
            let (tx, i) = (self.tx.clone(), id.clone());
            spawn_local(async move {
                WebClock.sleep(WATCHDOG).await;
                let _ = tx.send(In::Watchdog(i, generation));
            });
        }
        self.peers.insert(
            id.clone(),
            Peer {
                pc,
                generation,
                polite,
                ignore_offer: false,
                connected: false,
                voice,
                cam_out: None,
                pending: false,
                restart: false,
                restarting: false,
                waited: 0,
                follow_up: 0,
                resent: Cell::new(false),
                doubtful: false,
                cam_in: None,
                share_out: Vec::new(),
                share_in: None,
                watched: None,
                kinds: Vec::new(),
                up: UpLoss::default(),
                rtt_ms: 0,
                _handlers: [on_candidate, on_state, on_track],
            },
        );
        let cam = self.media.borrow().cam.clone();
        if cam.is_some() {
            self.attach_camera(id, cam.as_ref());
        }
        let share = self.media.borrow().share.as_ref().map(|(s, _)| s.clone());
        if share.is_some() {
            self.attach_share(id, share.as_ref());
        }
    }

    pub(super) fn close(&mut self, id: &MemberId) {
        self.peers.remove(id);
        self.publish_watchers();
        self.playing.retain(|p| p.from != *id);
        self.labels.remove(id); // a rebuilt call labels again before its offer
        self.cam_labels.remove(id);
        self.watching.remove(id);
        self.loud.remove(id);
    }

    pub(super) fn current(&self, id: &MemberId, generation: u64) -> Option<&Peer> {
        self.peers.get(id).filter(|p| p.generation == generation)
    }

    pub(super) fn send(&self, to: &MemberId, data: Signal) {
        let _ = self.commands.send(Command::Signal { to: to.clone(), data });
    }

    pub(super) async fn signal(&mut self, from: MemberId, data: Signal) {
        match data {
            Signal::Reset { reset: true } => self.close(&from), // the starter rebuilds; we wait for its new offer
            // the wire's `guitar` is the instrument track (today's app's word); a camera's label waits for video
            Signal::Label { label } => {
                if self.members.contains(&from) {
                    match label.kind {
                        StreamKind::Guitar => self.labels.insert(from, label.stream),
                        StreamKind::Camera => self.cam_labels.insert(from, label.stream),
                    };
                }
            }
            Signal::Description { description } => self.description(from, description).await,
            Signal::Candidate { candidate } => {
                let Some(peer) = self.peers.get(&from) else { return };
                let Ok(Ok(init)) = serde_json::to_string(&candidate).map(|j| js_sys::JSON::parse(&j)) else {
                    return;
                };
                let added = peer.pc.add_ice_candidate_with_opt_rtc_ice_candidate_init(Some(
                    init.unchecked_ref::<RtcIceCandidateInit>(),
                ));
                if let Err(e) = JsFuture::from(added).await
                    && let Some(peer) = self.peers.get(&from)
                    && !peer.ignore_offer
                {
                    warn(&format!("candidate from {}", from.0), &e);
                }
            }
            Signal::Watch { watch } => {
                if let Some(peer) = self.peers.get_mut(&from) {
                    peer.watched = Some(watch);
                }
                self.publish_watchers();
                if let Some(peer) = self.peers.get(&from) {
                    self.tune(peer);
                }
            }
            // a file transfer: not calls
            Signal::Reset { .. } | Signal::File { .. } => {}
        }
    }

    async fn description(&mut self, from: MemberId, description: SessionDescription) {
        let kind = match description.kind.as_str() {
            "offer" => RtcSdpType::Offer,
            "answer" => RtcSdpType::Answer,
            _ => return,
        };
        if !self.peers.contains_key(&from) {
            // only an offer from someone in our voice channel starts our end (anyone else could get our mic)
            if kind != RtcSdpType::Offer || !self.members.contains(&from) {
                return;
            }
            self.open(&from);
        }
        let Some(peer) = self.peers.get_mut(&from) else { return };
        let collision = kind == RtcSdpType::Offer && peer.pc.signaling_state() != RtcSignalingState::Stable;
        peer.ignore_offer = !peer.polite && collision;
        if peer.ignore_offer {
            return;
        }
        // an offer sent twice can be answered twice: the second answer isn't the one to a restart made since
        if kind == RtcSdpType::Answer
            && peer.restarting
            && (peer.pc.current_remote_description())
                .is_some_and(|d| ice_ufrag(&d.sdp()) == ice_ufrag(&description.sdp))
        {
            return;
        }
        // an answer to nothing: ours took the second answer of the offer before it for its own, and this is its own
        // (#1589: a camera back on stayed unsent). Offered again, so both ends agree.
        if kind == RtcSdpType::Answer && peer.pc.signaling_state() == RtcSignalingState::Stable {
            if std::mem::take(&mut peer.doubtful) {
                self.offer(&from, false).await;
            }
            return;
        }
        // the polite side's own offer is rolled back by the browser (implicit rollback)
        let pc = peer.pc.clone();
        let accepted = peer.accepted();
        let remote = RtcSessionDescriptionInit::new(kind);
        remote.set_sdp(&munge_opus(&description.sdp));
        if let Err(e) = JsFuture::from(pc.set_remote_description(&remote)).await {
            return warn(&format!("signal from {}", from.0), &e);
        }
        if kind == RtcSdpType::Offer {
            match answer(&pc).await {
                Ok(sdp) => {
                    self.send(&from, described("answer", sdp.clone()));
                    let polite = self.peers.get(&from).is_some_and(|p| p.polite);
                    if polite
                        && negotiated(&pc)
                        && !stopping(&pc)
                        && let Err(e) = settle(&pc, &sdp, &munge_opus(&description.sdp)).await
                    {
                        warn(&format!("settling {}", from.0), &e);
                    }
                }
                Err(e) => warn(&format!("answer to {}", from.0), &e),
            }
        }
        self.revive(&from, accepted);
        if let Some(peer) = self.peers.get(&from) {
            self.tune(peer);
        }
        self.negotiate(&from, false).await; // what was added while that exchange ran
        if let Some(peer) = self.peers.get_mut(&from)
            && std::mem::take(&mut peer.pending)
        {
            let restart = std::mem::take(&mut peer.restart);
            self.offer(&from, restart).await;
        }
    }

    /// Offers what isn't negotiated yet (or new ICE credentials, for a restart). The answering side never starts the
    /// first offer: `open` only adds its track, and its answer carries it.
    pub(super) async fn negotiate(&mut self, id: &MemberId, restart: bool) {
        let Some(peer) = self.peers.get(id) else { return };
        let pc = peer.pc.clone();
        if !restart && negotiated(&pc) {
            return;
        }
        self.offer(id, restart).await;
    }

    /// Offers now, whatever is negotiated (a removed track changes a direction, not the transceivers).
    pub(super) async fn offer(&mut self, id: &MemberId, restart: bool) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        let pc = peer.pc.clone();
        if pc.signaling_state() != RtcSignalingState::Stable {
            peer.pending = true;
            peer.restart |= restart;
            return;
        }
        (peer.restarting, peer.waited) = (restart, 0);
        peer.doubtful = peer.resent.replace(false);
        // the logins this call began with may have run out by now
        if restart && let Err(e) = pc.set_configuration_with_configuration(&self.config()) {
            warn(&format!("new ICE servers for {}", id.0), &e);
        }
        let options = RtcOfferOptions::new();
        options.set_ice_restart(restart);
        let made = async {
            let offer = JsFuture::from(pc.create_offer_with_rtc_offer_options(&options)).await?;
            set_local(&pc, RtcSdpType::Offer, &offer).await
        };
        match made.await {
            Ok(sdp) => self.send(id, described("offer", sdp)),
            Err(e) => warn(&format!("offer to {}", id.0), &e),
        }
    }

    pub(super) async fn state(&mut self, id: MemberId, generation: u64) {
        let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
            return;
        };
        match peer.pc.connection_state() {
            RtcPeerConnectionState::Connected => {
                peer.connected = true;
                if let Some(peer) = self.peers.get(&id) {
                    self.tune(peer);
                }
            }
            // the starter restarts ICE (the polite side waits for its offer, as with any offer)
            RtcPeerConnectionState::Failed if !peer.polite => self.negotiate(&id, true).await,
            _ => {}
        }
    }
}

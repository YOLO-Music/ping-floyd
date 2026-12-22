//! How each call is doing and how it's sent: stats, link quality, bitrates and levels.

use std::collections::HashMap;

use pf_core::{AudioQuality, Command};
use pf_proto::MemberId;
use pf_rtc::share_bitrate;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, future_to_promise, spawn_local};
use web_sys::{
    RtcPeerConnectionState, RtcRtpEncodingParameters, RtcRtpReceiver, RtcRtpSender, RtcRtpTransceiver,
    RtcRtpTransceiverDirection,
};

use super::{Calls, In, Kind, Peer, RING_HOLD_MS, SHARE_SOUND_BPS, SPEAKING, STALE_MS};

/// Changes a sender's first encoding (and the parameters it sits in), when it has one. One change at a time per sender,
/// in the order asked: the browser refuses a `setParameters` started while another is pending, and a friend's "not
/// watching" that was refused left us sending them the share for good.
fn adjust(sender: &RtcRtpSender, change: impl FnOnce(&RtcRtpEncodingParameters, &JsValue) + 'static) {
    const LAST: &str = "pfLastChange";
    let before = js_sys::Reflect::get(sender, &LAST.into())
        .ok()
        .and_then(|p| p.dyn_into::<js_sys::Promise>().ok());
    let changed = sender.clone();
    let done = future_to_promise(async move {
        if let Some(before) = before {
            let _ = JsFuture::from(before).await;
        }
        let params = changed.get_parameters();
        // a dictionary: no class for dyn_into to check against
        if let Some(encoding) = params
            .get_encodings()
            .map(|e| e.get(0))
            .filter(JsValue::is_object)
            .map(JsCast::unchecked_into::<RtcRtpEncodingParameters>)
        {
            change(&encoding, &params);
            // refused mid-negotiation: the next tune sets it
            let _ = JsFuture::from(changed.set_parameters_with_parameters(&params)).await;
        }
        Ok(JsValue::UNDEFINED)
    });
    let _ = js_sys::Reflect::set(sender, &LAST.into(), &done);
}

/// A receiver's newest audio level, 0 to 1 (an unstable web-sys API: read as properties; a browser without it reads 0,
/// so it never lights a ring).
fn level(receiver: &RtcRtpReceiver) -> f64 {
    let get = |o: &JsValue, k: &str| js_sys::Reflect::get(o, &k.into()).ok();
    let Some(sources) = js_sys::Reflect::apply(
        &get(receiver, "getSynchronizationSources")
            .unwrap_or_default()
            .unchecked_into::<js_sys::Function>(),
        receiver,
        &js_sys::Array::new(),
    )
    .ok() else {
        return 0.0;
    };
    let src = js_sys::Array::from(&sources).get(0);
    // a source stays listed for 10 s after its last packet (a friend who muted mid-word): old is silent. Browsers count
    // its timestamp from the epoch (the spec) or from the page's start, so the nearer of the two is its age.
    let at = get(&src, "timestamp").and_then(|t| t.as_f64()).unwrap_or(0.0);
    let page = get(&js_sys::global(), "performance")
        .and_then(|p| {
            let now = get(&p, "now")?.dyn_into::<js_sys::Function>().ok()?;
            now.call0(&p).ok()?.as_f64()
        })
        .unwrap_or(0.0);
    if (js_sys::Date::now() - at).abs().min((page - at).abs()) > STALE_MS {
        return 0.0;
    }
    get(&src, "audioLevel").and_then(|l| l.as_f64()).unwrap_or(0.0)
}

/// pf-rtc's `Quality::voice_bps` in voice mode, or at the music rate with Max everything (`instrument_bps`).
fn voice_bps(q: AudioQuality, max_all: bool) -> u32 {
    match (q, max_all) {
        (AudioQuality::Max, false) | (AudioQuality::DataSaver, true) => 128_000,
        (AudioQuality::High, false) => 96_000,
        (AudioQuality::DataSaver, false) => 64_000,
        (AudioQuality::Max, true) => 510_000,
        (AudioQuality::High, true) => 320_000,
    }
}

impl Calls {
    /// Tells the core who is connected, speaking and sending a camera, an instrument or a share (sorted), when any changed.
    /// Reads each connected call's `getStats`: the round trip and the loss its receiver reports on our audio.
    /// What the page reads: the hint only while we send (a muted mic's last report is stale) and only for friends still here.
    pub(super) fn refresh_links(&self) {
        let mut m = self.media.borrow_mut();
        m.losing = !self.muted && self.peers.values().any(|p| p.up.losing());
        m.links = self.peers.iter().map(|(id, p)| (id.0, p.rtt_ms, p.up.last())).collect();
    }

    pub(super) fn poll_stats(&self) {
        self.refresh_links(); // friends who left, and a mute, show within a poll
        for (id, peer) in &self.peers {
            if peer.pc.connection_state() != RtcPeerConnectionState::Connected {
                continue;
            }
            let (tx, id, generation, report) = (self.tx.clone(), id.clone(), peer.generation, peer.pc.get_stats());
            spawn_local(async move {
                let Ok(report) = JsFuture::from(report).await else {
                    return;
                };
                let (mut rtt, mut lost) = (0.0f64, 0.0f64);
                // the report is map-like: `[key, stats]` entries; the receiver's view of our audio is `remote-inbound-rtp`
                if let Ok(Some(entries)) = js_sys::try_iter(&report) {
                    for entry in entries.flatten() {
                        let stats = js_sys::Reflect::get_u32(&entry, 1).unwrap_or(JsValue::UNDEFINED);
                        let field = |k: &str| js_sys::Reflect::get(&stats, &k.into()).ok();
                        let is = |k: &str, v: &str| field(k).and_then(|x| x.as_string()).as_deref() == Some(v);
                        if is("type", "remote-inbound-rtp") && is("kind", "audio") {
                            lost = lost.max(field("fractionLost").and_then(|x| x.as_f64()).unwrap_or(0.0));
                            rtt = rtt.max(field("roundTripTime").and_then(|x| x.as_f64()).unwrap_or(0.0));
                        }
                    }
                }
                let _ = tx.send(In::Link(id, generation, (rtt * 1000.0).round() as u32, lost));
            });
        }
    }

    pub(super) fn report(&mut self) {
        let mut now: [Vec<MemberId>; 5] = Default::default();
        let at = js_sys::Date::now();
        let (mut cams, mut shares, mut ended) = (HashMap::new(), HashMap::new(), Vec::new());
        let receiving = |t: &RtcRtpTransceiver| {
            matches!(
                t.current_direction(),
                Some(RtcRtpTransceiverDirection::Recvonly | RtcRtpTransceiverDirection::Sendrecv)
            )
        };
        let mut levels = Vec::new();
        for (id, peer) in &self.peers {
            if peer.pc.connection_state() != RtcPeerConnectionState::Connected {
                // a moment of lost connection isn't the end of a share: leaving it out here would end our watching
                if peer.connected
                    && let Some((stream, _)) = &peer.share_in
                {
                    now[4].push(id.clone());
                    shares.insert(id.0, stream.clone());
                }
                continue;
            }
            now[0].push(id.clone());
            let instrument = self
                .playing
                .iter()
                .find(|p| p.from == *id && p.kind == Kind::Instrument);
            let (mut voice, mut played) = (0.0f64, 0.0f64);
            for r in peer.pc.get_receivers().iter() {
                let r: RtcRtpReceiver = r.unchecked_into();
                if instrument.is_some_and(|p| p.stream.get_track_by_id(&r.track().id()).is_some()) {
                    played = played.max(level(&r));
                } else {
                    voice = voice.max(level(&r));
                }
            }
            levels.push((id.0, voice, played));
            if voice.max(played) > SPEAKING {
                self.loud.insert(id.clone(), at);
            }
            if peer.kinds.contains(&Kind::Instrument) {
                now[3].push(id.clone());
            }
            if self.loud.get(id).is_some_and(|t| at - t < RING_HOLD_MS) {
                now[1].push(id.clone());
            }
            // a camera or share whose sender stopped is renegotiated to a direction we no longer receive
            if let Some((stream, t)) = &peer.cam_in
                && receiving(t)
            {
                now[2].push(id.clone());
                cams.insert(id.0, stream.clone());
            }
            if let Some((stream, t)) = &peer.share_in {
                // no direction yet: the answer isn't applied, so it isn't over
                if receiving(t) {
                    now[4].push(id.clone());
                    shares.insert(id.0, stream.clone());
                } else if t.current_direction().is_some() {
                    ended.push(id.clone());
                }
            }
        }
        for id in ended {
            // the share's sound ends with it; the next share asks to be watched again
            self.watching.remove(&id);
            self.playing.retain(|p| !(p.from == id && p.kind == Kind::Share));
            if let Some(peer) = self.peers.get_mut(&id) {
                peer.share_in = None;
                peer.kinds.retain(|k| *k != Kind::Share);
            }
        }
        for v in &mut now {
            v.sort();
        }
        let mut media = self.media.borrow_mut();
        (media.cams, media.shares, media.levels) = (cams, shares, levels);
        drop(media);
        if now != self.shown {
            self.shown.clone_from(&now);
            let [up, speaking, cameras, instruments, shares] = now;
            let _ = self.commands.send(Command::CallState {
                up,
                speaking,
                cameras,
                instruments,
                shares,
            });
        }
    }

    pub(super) fn tune_all(&self) {
        for peer in self.peers.values() {
            self.tune(peer);
        }
    }

    /// Sets the voice track's rate, and turns it off while muted; only takes once negotiated, so it's called on every
    /// change. A share's senders get its rate, maintain-resolution (other modes started at ~417x269 and climbed back
    /// very slowly: voice-call.md) and are off for a friend who doesn't watch.
    pub(super) fn tune(&self, peer: &Peer) {
        if let Some(sender) = &peer.voice {
            let (bps, on) = (voice_bps(self.quality, self.max_all), !self.muted);
            adjust(sender, move |e, _| {
                e.set_max_bitrate(bps);
                e.set_active(on);
            });
        }
        let caps = self.media.borrow().share.as_ref().map(|(_, c)| *c);
        let watched = peer.watched != Some(false);
        for sender in &peer.share_out {
            let video = sender.track().is_some_and(|t| t.kind() == "video");
            adjust(sender, move |e, params| {
                e.set_active(watched);
                if !video {
                    return e.set_max_bitrate(SHARE_SOUND_BPS);
                }
                let (w, h, fps) = caps.unwrap_or((1920, 1080, 60));
                let (w, h) = if w == 0 { (2560, 1440) } else { (w, h) };
                e.set_max_bitrate(share_bitrate(w, h, fps) as u32);
                let _ = js_sys::Reflect::set(params, &"degradationPreference".into(), &"maintain-resolution".into());
            });
        }
    }
}

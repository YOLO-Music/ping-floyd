//! What the rest of the page does to the calls' media: the mic, camera, share and speaker.

use std::rc::Rc;

use pf_core::loss_hint;
use pf_proto::MemberId;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{AudioContext, MediaStream, MediaStreamTrack};

use super::{Handle, In};

/// `setSinkId` on an `<audio>` or an `AudioContext` where the browser has it (Chrome, Edge; not Safari or Firefox's
/// context): those keep playing from the default device.
pub(super) fn set_sink(target: &JsValue, id: &str) {
    let f = js_sys::Reflect::get(target, &"setSinkId".into()).ok();
    if let Some(f) = f.as_ref().and_then(|f| f.dyn_ref::<js_sys::Function>()) {
        // a refused sink (a stale id) leaves the default device; the rejection is dropped, not left unhandled
        if let Ok(p) = f.call1(target, &id.into())
            && let Some(p) = p.dyn_ref::<js_sys::Promise>()
        {
            let nothing = Closure::once(|_: JsValue| ());
            let _ = p.catch(&nothing);
            nothing.forget(); // it runs after this returns
        }
    }
}

impl Handle {
    /// Opens the mic with today's voice mode processing; the calls send it from their next peer on. One already open
    /// and live (a switch of voice channel) is kept: the calls still send it.
    pub(crate) async fn open_mic(self) -> Result<(), JsValue> {
        if self.media.borrow().mic.as_ref().is_some_and(live) {
            return Ok(());
        }
        let stream = self.get_mic().await?;
        let mut media = self.media.borrow_mut();
        match media.mic.take() {
            // two joins raced: the first one's mic may already be on the calls
            Some(first) if live(&first) => {
                stop(&stream);
                media.mic = Some(first);
            }
            dead => {
                media.sent = None; // it listened to the old mic: the page builds its graph again
                if let Some(dead) = dead {
                    stop(&dead);
                }
                media.mic = Some(stream);
            }
        }
        Ok(())
    }

    /// The browser's mic with today's voice mode processing, from the chosen device.
    async fn get_mic(&self) -> Result<MediaStream, JsValue> {
        let noise = !self.media.borrow().raw_noise;
        let constraints = js_sys::JSON::parse(&format!(
            r#"{{"audio":{{"channelCount":1,"sampleRate":48000,"echoCancellation":true,"noiseSuppression":{noise},"autoGainControl":true}}}}"#,
        ))?;
        let mic_id = self.media.borrow().mic_id.clone();
        if !mic_id.is_empty() {
            // ideal, not exact: a device that was unplugged falls back to the default instead of failing the join
            let audio = js_sys::Reflect::get(&constraints, &"audio".into())?;
            let ideal = js_sys::Object::new();
            js_sys::Reflect::set(&ideal, &"ideal".into(), &mic_id.into())?;
            js_sys::Reflect::set(&audio, &"deviceId".into(), &ideal)?;
        }
        let devices = web_sys::window().ok_or("no window")?.navigator().media_devices()?;
        Ok(
            JsFuture::from(devices.get_user_media_with_constraints(constraints.unchecked_ref())?)
                .await?
                .unchecked_into(),
        )
    }

    /// Settings: the chosen mic, now. In a call the new one replaces the old on every call (`replaceTrack`, no
    /// renegotiation), keeping Mute and Trim: the Trim gain and the meter listen to the new mic. A refusal keeps the old.
    pub(crate) async fn switch_mic(self) -> Result<(), JsValue> {
        let take = {
            let mut m = self.media.borrow_mut();
            if m.mic.is_none() {
                return Ok(()); // no call: the next join opens it
            }
            m.mic_take += 1;
            m.mic_take
        };
        let stream = self.get_mic().await?;
        // left the call, or picked again, while the browser asked
        let (mic, now) = {
            let m = self.media.borrow();
            (m.mic.clone(), m.mic_take)
        };
        let Some(old) = mic.filter(|_| now == take) else {
            stop(&stream);
            return Ok(());
        };
        let enabled = old
            .get_audio_tracks()
            .get(0)
            .dyn_into::<MediaStreamTrack>()
            .is_ok_and(|t| t.enabled());
        for t in stream.get_audio_tracks().iter() {
            t.unchecked_into::<MediaStreamTrack>().set_enabled(enabled);
        }
        let mut m = self.media.borrow_mut();
        m.sent = None; // it came from the old mic: the page builds its graph again on the new one
        if let Some(old) = m.mic.replace(stream) {
            stop(&old);
        }
        drop(m);
        let _ = self.tx.send(In::Trim);
        Ok(())
    }

    /// Sends this camera stream (the page opened it: the dialog's preview is the one sent, so the camera opens once).
    /// One already on is swapped on every call (`replaceTrack`: no renegotiation, friends keep the tile).
    pub(crate) fn set_camera(&self, stream: MediaStream) {
        let old = self.media.borrow_mut().cam.replace(stream);
        let swap = old.is_some();
        if let Some(old) = old {
            stop(&old);
        }
        let _ = self.tx.send(if swap { In::CameraSwap } else { In::Camera });
    }

    /// Turns the camera off: the browser's light goes out, friends see it stop.
    pub(crate) fn close_camera(&self) {
        if let Some(cam) = self.media.borrow_mut().cam.take() {
            stop(&cam);
        }
        let _ = self.tx.send(In::Camera);
    }

    /// The packet-loss hint (pf-core's rule on `getStats`), if a friend keeps losing our audio.
    pub(crate) fn loss_hint(&self) -> Option<String> {
        let m = self.media.borrow();
        loss_hint(m.quality, m.losing)
    }

    /// `(member id, round trip ms, loss on our audio)` per connected friend.
    pub(crate) fn links(&self) -> Vec<(u32, u32, f64)> {
        self.media.borrow().links.clone()
    }

    /// `(member id, voice level, instrument level)` per connected friend, read every tick.
    pub(crate) fn levels(&self) -> Vec<(u32, f64, f64)> {
        self.media.borrow().levels.clone()
    }

    /// The open mic, for the mixer's graph to listen to.
    pub(crate) fn mic(&self) -> Option<MediaStream> {
        self.media.borrow().mic.clone().filter(live)
    }

    /// Whether the open mic ended by itself (unplugged, or the browser took it away): friends hear nothing from it.
    pub(crate) fn mic_lost(&self) -> bool {
        self.media.borrow().mic.as_ref().is_some_and(|m| !live(m))
    }

    /// Sends this track (the mixer graph's output) in place of the mic, or the mic itself on `None`. The calls swap it
    /// in place (`replaceTrack`), so the page calls this only when the path changes, not on every slider move.
    pub(crate) fn set_sent(&self, track: Option<MediaStreamTrack>) {
        self.media.borrow_mut().sent = track;
        let _ = self.tx.send(In::Trim);
    }

    /// The mixer's Send is off (`true`): until the graph's track is up, the calls send nothing.
    pub(crate) fn set_hold(&self, on: bool) {
        self.media.borrow_mut().hold = on;
        let _ = self.tx.send(In::Trim);
    }

    /// Asks the browser for a screen (`getDisplayMedia`; its picker and permission are the browser's), capped at `size`
    /// (width, height; 0 for the source's own) and `fps`, with its sound if `sound` and the browser offers it. It is sent
    /// to every friend who watches. `ended` runs when the browser's own Stop sharing ends it. Gives back whether a sound
    /// track came.
    pub(crate) async fn open_share(
        self,
        size: (u32, u32),
        fps: u32,
        sound: bool,
        ended: js_sys::Function,
    ) -> Result<bool, JsValue> {
        let video = if size.0 == 0 {
            format!(r#"{{"frameRate":{{"max":{fps}}}}}"#)
        } else {
            format!(
                r#"{{"width":{{"max":{}}},"height":{{"max":{}}},"frameRate":{{"max":{fps}}}}}"#,
                size.0, size.1
            )
        };
        // without these Chromium runs the computer sound through voice processing (mono, as voice-call.md says)
        let audio = if sound {
            r#"{"echoCancellation":false,"noiseSuppression":false,"autoGainControl":false}"#
        } else {
            "false"
        };
        let constraints = js_sys::JSON::parse(&format!(r#"{{"video":{video},"audio":{audio}}}"#))?;
        let devices = web_sys::window().ok_or("no window")?.navigator().media_devices()?;
        let get = js_sys::Reflect::get(&devices, &"getDisplayMedia".into())?;
        let get = get
            .dyn_into::<js_sys::Function>()
            .map_err(|_| "This browser can't share its screen.")?;
        let stream: MediaStream = JsFuture::from(js_sys::Promise::from(get.call1(&devices, &constraints)?))
            .await?
            .unchecked_into();
        let Ok(track) = stream.get_video_tracks().get(0).dyn_into::<MediaStreamTrack>() else {
            stop(&stream);
            return Err("The browser gave no picture.".into());
        };
        let (media, tx) = (Rc::clone(&self.media), self.tx.clone());
        track.set_onended(Some(
            Closure::once_into_js(move || {
                media.borrow_mut().share = None;
                let _ = tx.send(In::Share);
                let _ = ended.call0(&JsValue::NULL);
            })
            .unchecked_ref(),
        ));
        let has_sound = stream.get_audio_tracks().length() > 0;
        if let Some((old, _)) = self.media.borrow_mut().share.replace((stream, (size.0, size.1, fps))) {
            stop(&old);
        }
        let _ = self.tx.send(In::Share);
        Ok(has_sound)
    }

    /// Stops our share: friends see it end.
    pub(crate) fn close_share(&self) {
        if let Some((share, _)) = self.media.borrow_mut().share.take() {
            stop(&share);
        }
        let _ = self.tx.send(In::Share);
    }

    /// Our share, for our own preview.
    pub(crate) fn my_share(&self) -> Option<MediaStream> {
        self.media.borrow().share.as_ref().map(|(s, _)| s.clone())
    }

    /// A friend's share we receive (their id), playing only once we watch it.
    pub(crate) fn share(&self, id: u32) -> Option<MediaStream> {
        self.media.borrow().shares.get(&id).cloned()
    }

    /// Watch or stop watching a friend's share: they send it to us only while we do.
    pub(crate) fn watch(&self, id: u32, on: bool) {
        let _ = self.tx.send(In::Watch(MemberId(id), on));
    }

    /// The friends (ids) watching our share now.
    pub(crate) fn watchers(&self) -> Vec<u32> {
        self.media.borrow().watchers.clone()
    }

    /// Our camera, for our own tile.
    pub(crate) fn my_camera(&self) -> Option<MediaStream> {
        self.media.borrow().cam.clone()
    }

    /// A friend's camera, while it's on.
    pub(crate) fn camera(&self, id: u32) -> Option<MediaStream> {
        self.media.borrow().cams.get(&id).cloned()
    }

    /// Closes the mic (left voice): the browser's recording light goes out.
    pub(crate) fn close_mic(&self) {
        self.close_camera(); // the camera and a share are only for a call
        self.close_share();
        self.media.borrow_mut().sent = None;
        self.media.borrow_mut().mic_take += 1;
        if let Some(mic) = self.media.borrow_mut().mic.take() {
            stop(&mic);
        }
    }

    /// Plays friends through Web Audio (`true`: the iPhone's loudspeaker) or an `<audio>` each.
    pub(crate) fn set_speaker(&self, on: bool) {
        let mut m = self.media.borrow_mut();
        m.speaker = on;
        if on && m.actx.is_none() {
            m.actx = AudioContext::new().ok();
        }
        drop(m);
        let _ = self.tx.send(In::Speaker);
    }

    /// The microphone to use (settings; empty: the default): the next join opens it, and a call in progress switches now.
    pub(crate) async fn set_noise(self, on: bool) -> Result<(), JsValue> {
        self.media.borrow_mut().raw_noise = !on;
        self.switch_mic().await
    }

    pub(crate) async fn set_input(self, id: &str) -> Result<(), JsValue> {
        id.clone_into(&mut self.media.borrow_mut().mic_id);
        self.switch_mic().await
    }

    /// Where friends are heard (settings; empty: the default): what plays now moves, and what comes later starts there.
    pub(crate) fn set_output(&self, id: &str) {
        let mut m = self.media.borrow_mut();
        id.clone_into(&mut m.sink);
        if let Some(actx) = &m.actx {
            set_sink(actx, id);
        }
        drop(m);
        let _ = self.tx.send(In::Speaker); // the streams start again on the new sink
    }

    /// Called in every tap: starts the speaker path's sound.
    pub(crate) fn resume_audio(&self) {
        if let Some(actx) = &self.media.borrow().actx {
            let _ = actx.resume();
        }
    }
}

/// A mic whose track still records (not unplugged, revoked or taken by a phone call).
fn live(stream: &MediaStream) -> bool {
    (stream.get_audio_tracks().get(0).dyn_into::<MediaStreamTrack>())
        .is_ok_and(|t| t.ready_state() == web_sys::MediaStreamTrackState::Live)
}

fn stop(stream: &MediaStream) {
    for t in stream.get_tracks().iter() {
        t.unchecked_into::<MediaStreamTrack>().stop();
    }
}

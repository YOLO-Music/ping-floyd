//! Video on calls (#1002), today's rules (voice-call.md "Camera", "Screen share"): our share, its sound and our camera
//! each on a sender of their own per friend; the camera labelled before it's added (unlabelled video is a screen);
//! the share at maintain-resolution, sent only to friends who watch it; stopping one stops its transceivers. Friends'
//! video comes out as pictures; a track whose transceiver stops sending ends its pictures (and a share's sound).

use std::time::{Duration, Instant};

use libwebrtc::audio_source::native::NativeAudioSource;
use libwebrtc::media_stream::MediaStream;
use libwebrtc::media_stream_track::MediaStreamTrack;
use libwebrtc::native::create_random_uuid;
use libwebrtc::native::yuv_helper;
use libwebrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use libwebrtc::prelude::{
    NV12Buffer, RtcAudioTrack, RtcVideoTrack, RtpSender, RtpTransceiverDirection, VideoBuffer, VideoFrame,
    VideoResolution, VideoRotation,
};
use libwebrtc::rtp_parameters::DegradationPreference;
use libwebrtc::video_frame::native::VideoFrameBufferExt;
use libwebrtc::video_source::native::NativeVideoSource;
use libwebrtc::video_stream::native::NativeVideoStream;
use pf_proto::{MemberId, Signal, StreamKind, StreamLabel};
use tokio_stream::StreamExt;

use super::peer::{Own, Peer};
use super::{Output, Task, TrackKind, source};
use crate::Source;
use crate::video::{Frame, Picture, Pixels, VideoKind, VideoSend};

/// Shared computer sound's rate, as today.
const SHARE_SOUND_BPS: u64 = 256_000;
/// Friends' video is drawn at up to ~30 fps.
const DRAW_GAP: Duration = Duration::from_millis(33);

/// A video track we send.
pub(crate) struct Out {
    track: RtcVideoTrack,
    /// The stream id friends see (the camera's `label` names it; the share's sound shares it).
    stream: String,
    send: VideoSend,
}

/// What we send besides the voice and the instrument.
#[derive(Default)]
pub(crate) struct Sending {
    screen: Option<Out>,
    /// The share's sound, in the share's stream.
    sound: Option<(RtcAudioTrack, NativeAudioSource)>,
    camera: Option<Out>,
}

/// A peer's video senders and what it receives of ours and theirs.
#[derive(Default)]
pub(crate) struct PeerVideo {
    pub(super) screen: Option<RtpSender>,
    pub(super) sound: Option<RtpSender>,
    pub(super) camera: Option<RtpSender>,
    /// They watch our share (`{watch}`); `None`: not said yet (an older app never does), so they get it.
    watching: Option<bool>,
    /// Their video and share sound being received: the transceiver's mid, the audio kind (to free its place), the
    /// task pumping it.
    pub(crate) receiving: Vec<(String, Option<TrackKind>, tokio::task::JoinHandle<()>)>,
}

impl PeerVideo {
    /// Aborts the received videos' tasks and gives them back, to wait for.
    pub(crate) fn close(&mut self) -> Vec<tokio::task::JoinHandle<()>> {
        (self.receiving.drain(..))
            .map(|(_, _, task)| {
                task.abort();
                task
            })
            .collect()
    }
}

/// Our frames into a libwebrtc source, copied into a buffer of its own.
fn pusher(source: NativeVideoSource) -> Box<dyn FnMut(&Frame<'_>) + Send> {
    Box::new(move |f| {
        let (w, h) = (f.width as usize, f.height as usize);
        if w < 2 || h < 2 {
            return;
        }
        let mut buf = NV12Buffer::new(f.width, f.height);
        let (sy, suv) = buf.strides();
        let (sy, suv) = (sy as usize, suv as usize);
        let (y, uv) = buf.data_mut();
        match f.pixels {
            Pixels::Nv12 { stride, data } => {
                let s = stride as usize;
                let row = w.next_multiple_of(2);
                if s < row || data.len() < s * h + s * h.div_ceil(2) {
                    return;
                }
                for r in 0..h {
                    y[r * sy..r * sy + w].copy_from_slice(&data[r * s..r * s + w]);
                }
                let base = s * h;
                for r in 0..h.div_ceil(2) {
                    let from = base + r * s;
                    uv[r * suv..r * suv + row].copy_from_slice(&data[from..from + row]);
                }
            }
            Pixels::Bgra { stride, data } => {
                if (stride as usize) < w * 4 || data.len() < stride as usize * h {
                    return;
                }
                // libyuv's "ARGB" is B G R A in memory
                yuv_helper::argb_to_nv12(
                    data,
                    stride,
                    y,
                    sy as u32,
                    uv,
                    suv as u32,
                    f.width.cast_signed(),
                    f.height.cast_signed(),
                );
            }
        }
        source.capture_frame(&VideoFrame::new(VideoRotation::VideoRotation0, buf));
    })
}

/// A friend's frame as a picture at most `max_width` wide (every `step`th pixel past it). Software decoders give
/// I420; anything else is converted first. `full` is the worker's scratch for the full-size conversion that a
/// subsampled picture needs, kept between frames so a steady stream allocates only the picture it hands out.
///
/// Colour: libyuv's `i420_to_argb` is BT.601 limited range. That is what the stream says: we send VP8 only (see
/// `Peer::only_vp8`), whose colour-space bit means BT.601, and `pusher` converts with the same matrix; the wrapper
/// doesn't expose a frame's own colour space, so there is nothing else to read.
fn picture(buffer: &dyn VideoBuffer, max_width: u32, full: &mut Vec<u8>) -> Option<Picture> {
    let owned;
    let i420 = match (buffer.as_i420(), buffer.as_native()) {
        (Some(b), _) => b,
        (None, Some(n)) => {
            owned = n.to_i420();
            &owned
        }
        (None, None) => return None,
    };
    let (w, h) = (i420.width(), i420.height());
    if w == 0 || h == 0 {
        return None;
    }
    let step = w.div_ceil(max_width).max(1);
    let (stride_y, stride_u, stride_v) = i420.strides();
    let (luma, cb, cr) = i420.data();
    let mut fresh = Vec::new();
    let dst = if step == 1 { &mut fresh } else { &mut *full };
    dst.resize((w * h * 4) as usize, 0);
    yuv_helper::i420_to_argb(
        luma,
        stride_y,
        cb,
        stride_u,
        cr,
        stride_v,
        dst,
        w * 4,
        w.cast_signed(),
        h.cast_signed(),
    );
    if step == 1 {
        return Some(Picture {
            width: w,
            height: h,
            bgra: fresh,
        });
    }
    let (ow, oh) = (w / step, h / step);
    let mut out = Vec::with_capacity((ow * oh * 4) as usize);
    for r in 0..oh {
        let row = (r * step * w * 4) as usize;
        for c in 0..ow {
            let i = row + (c * step * 4) as usize;
            out.extend_from_slice(&full[i..i + 4]);
        }
    }
    Some(Picture {
        width: ow,
        height: oh,
        bgra: out,
    })
}

/// Stops the transceiver that sends `sender`'s track (`removeTrack` would leave a dead slot in every later offer), unless
/// the friend sends in it too: a web friend's or today's app's camera takes the slot ours made, and would end with it.
/// shortcut: one of theirs whose offer is still on its way ends with ours; they turn it on again. Always `remove_track`
/// if that's ever noticed.
fn stop(peer: &Peer, sender: Option<RtpSender>) {
    let Some(id) = sender.and_then(|s| s.track()).map(|t| t.id()) else {
        return;
    };
    let theirs = peer.theirs();
    for t in peer.pc.transceivers() {
        if t.sender().track().is_none_or(|tr| tr.id() != id) {
            continue;
        }
        let shared = t.mid().is_some_and(|m| theirs.contains(&m));
        let done = if shared {
            peer.pc.remove_track(t.sender())
        } else {
            t.stop()
        };
        if let Err(e) = done {
            tracing::debug!("stopping a transceiver: {e}");
        }
    }
}

impl Task {
    /// Starts, changes or stops sending a screen share or the camera.
    pub(super) async fn video(&mut self, kind: VideoKind, send: Option<VideoSend>) {
        let slot = match kind {
            VideoKind::Screen => &mut self.media.screen,
            VideoKind::Camera => &mut self.media.camera,
        };
        if let (Some(out), Some(next)) = (slot.as_mut(), &send) {
            // the same track, new caps (the share's own feed is kept: a camera flip keeps friends' tile)
            out.send.bitrate = next.bitrate;
            out.send.fps = next.fps;
            return self.tune_all();
        }
        if slot.is_none() && send.is_none() {
            return;
        }
        if let Some(old) = slot.take() {
            old.send.feed.attach(None);
            let sound = kind == VideoKind::Screen && self.media.sound.take().is_some();
            if sound {
                let _ = self.share_tx.send(None);
            }
            for peer in self.peers.values_mut() {
                let v = &mut peer.video;
                let (sender, sound) = match kind {
                    VideoKind::Screen => (v.screen.take(), v.sound.take()),
                    VideoKind::Camera => (v.camera.take(), None),
                };
                if kind == VideoKind::Screen {
                    v.watching = None; // the next share asks again
                }
                stop(peer, sender);
                stop(peer, sound);
            }
        }
        if let Some(send) = send {
            let (size, screencast, label) = match kind {
                VideoKind::Screen => ((1920, 1080), true, "screen"),
                VideoKind::Camera => ((1280, 720), false, "camera"),
            };
            let src = NativeVideoSource::new(
                VideoResolution {
                    width: size.0,
                    height: size.1,
                },
                screencast,
            );
            send.feed.attach(Some(pusher(src.clone())));
            let out = Out {
                track: self.factory.create_video_track(label, src),
                stream: create_random_uuid(),
                send,
            };
            match kind {
                VideoKind::Screen => self.media.screen = Some(out),
                VideoKind::Camera => self.media.camera = Some(out),
            }
            for id in self.peers.keys().cloned().collect::<Vec<_>>() {
                self.add_video(&id, kind);
            }
        }
        for id in self.peers.keys().cloned().collect::<Vec<_>>() {
            self.negotiate(&id, false).await;
        }
    }

    /// Starts or stops sending the share's sound (only with a share: it rides in its stream).
    pub(super) async fn share_sound(&mut self, ring: Option<Box<dyn Source>>) {
        match (ring, &self.media.sound) {
            // the same track, a new ring
            (Some(ring), Some((_, src))) => {
                let _ = self.share_tx.send(Some((ring, src.clone())));
                return;
            }
            (Some(ring), None) => {
                if self.media.screen.is_none() {
                    return;
                }
                let src = source();
                let _ = self.share_tx.send(Some((ring, src.clone())));
                let track = self.factory.create_audio_track("share-sound", src.clone());
                self.media.sound = Some((track, src));
                for id in self.peers.keys().cloned().collect::<Vec<_>>() {
                    self.add_sound(&id);
                }
            }
            (None, None) => return,
            (None, Some(_)) => {
                self.media.sound = None;
                let _ = self.share_tx.send(None);
                for peer in self.peers.values_mut() {
                    let sender = peer.video.sound.take();
                    stop(peer, sender);
                }
            }
        }
        for id in self.peers.keys().cloned().collect::<Vec<_>>() {
            self.negotiate(&id, false).await;
        }
    }

    /// Adds what we send of video to a new peer (after the voice and the instrument).
    pub(super) fn video_to(&mut self, id: &MemberId) {
        self.add_video(id, VideoKind::Screen);
        self.add_sound(id);
        self.add_video(id, VideoKind::Camera);
    }

    pub(super) fn label_camera(&self, to: &MemberId) {
        let Some(out) = &self.media.camera else { return };
        let label = StreamLabel {
            stream: out.stream.clone(),
            kind: StreamKind::Camera,
        };
        self.send(to, Signal::Label { label });
    }

    fn add_video(&mut self, id: &MemberId, kind: VideoKind) {
        let out = match kind {
            VideoKind::Screen => &self.media.screen,
            VideoKind::Camera => &self.media.camera,
        };
        let Some(out) = out else { return };
        let (track, stream) = (out.track.clone(), out.stream.clone());
        if kind == VideoKind::Camera {
            self.label_camera(id); // before the offer that carries it, on the same socket, so it lands first
        }
        let Some(peer) = self.peers.get_mut(id) else { return };
        match peer.add_own(MediaStreamTrack::Video(track), &stream) {
            Ok(slot) => {
                let sender = slot.sender();
                match kind {
                    VideoKind::Screen => peer.video.screen = Some(sender),
                    VideoKind::Camera => peer.video.camera = Some(sender),
                }
            }
            Err(e) => tracing::warn!("{kind:?} track: {e}"),
        }
    }

    pub(super) fn add_sound(&mut self, id: &MemberId) {
        let (Some((track, _)), Some(screen)) = (&self.media.sound, &self.media.screen) else {
            return;
        };
        let (track, stream) = (track.clone(), screen.stream.clone());
        let Some(peer) = self.peers.get_mut(id) else { return };
        match peer.add_own(MediaStreamTrack::Audio(track), &stream) {
            Ok(slot) => peer.video.sound = Some(slot.sender()),
            Err(e) => tracing::warn!("share sound track: {e}"),
        }
    }

    /// A friend watches our share or stopped: their share senders follow, and the UI lists who watches.
    pub(super) fn watch(&mut self, from: MemberId, watching: bool) {
        let Some(peer) = self.peers.get_mut(&from) else { return };
        peer.video.watching = Some(watching);
        if let Some(peer) = self.peers.get(&from) {
            self.tune(peer);
        }
        let _ = self.out.send(Output::Watching { from, watching });
    }

    /// The video senders' caps: the share's rate, frame rate and maintain-resolution, off for a friend who doesn't
    /// watch (its sound too); the camera's rate at up to 30 fps.
    pub(super) fn tune_video(&self, peer: &Peer) {
        let v = &peer.video;
        let watched = v.watching != Some(false);
        // the upload back-off (#747) cuts every one of them
        let cut = |bps, floor| super::stats::cut(bps, peer.window.back.level, floor);
        let screen = self
            .media
            .screen
            .as_ref()
            .map(|o| (cut(o.send.bitrate, super::VIDEO_FLOOR), Some(o.send.fps)));
        let camera = self
            .media
            .camera
            .as_ref()
            .map(|o| (cut(o.send.bitrate, super::VIDEO_FLOOR), Some(o.send.fps.min(30))));
        for (sender, caps, on, share) in [
            (&v.screen, screen, watched, true),
            (
                &v.sound,
                Some((cut(SHARE_SOUND_BPS, super::AUDIO_FLOOR), None)),
                watched,
                false,
            ),
            (&v.camera, camera, true, false),
        ] {
            let (Some(sender), Some((bps, fps))) = (sender, caps) else {
                continue;
            };
            let mut params = sender.parameters();
            let Some(encoding) = params.encodings.first_mut() else {
                continue;
            };
            encoding.max_bitrate = Some(bps);
            encoding.max_framerate = fps.map(f64::from);
            encoding.active = on;
            if share {
                // other modes started at ~417×269 and climbed back very slowly
                params.set_degradation_preference(DegradationPreference::MaintainResolution);
            }
            if let Err(e) = sender.set_parameters(params) {
                tracing::debug!("set_parameters (video): {e}");
            }
        }
    }

    /// A friend's video arrived: a camera if they labelled its stream so, else a screen. Its pictures go out on a
    /// channel of their own until the track ends.
    pub(super) fn video_track(
        &mut self,
        id: MemberId,
        generation: u64,
        track: RtcVideoTrack,
        streams: &[MediaStream],
        mid: Option<String>,
    ) {
        let kind = match streams.first() {
            Some(s) if self.cameras.get(&id).is_some_and(|c| *c == s.id()) => VideoKind::Camera,
            _ => VideoKind::Screen,
        };
        let Some(peer) = self.peers.get_mut(&id).filter(|p| p.generation == generation) else {
            return;
        };
        let max_width = match kind {
            VideoKind::Screen => 1920,
            VideoKind::Camera => 640, // a tile
        };
        let (tx, frames) = tokio::sync::mpsc::channel(1);
        // the conversion runs on a thread of its own (a 1080p frame is ~1 ms of libyuv, up to 30 times a second a
        // stream), fed one frame at a time; it ends when this task's sender drops
        let (work, jobs) = std::sync::mpsc::sync_channel::<libwebrtc::video_frame::BoxVideoBuffer>(1);
        let pics = tx.clone();
        let spawned = std::thread::Builder::new().name("pf-video-in".into()).spawn(move || {
            let mut full = Vec::new();
            for buffer in jobs {
                if let Some(p) = picture(buffer.as_ref(), max_width, &mut full)
                    && pics.try_send(p).is_err()
                    && pics.is_closed()
                {
                    break;
                }
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("video thread: {e}");
            return;
        }
        let task = tokio::spawn(async move {
            let mut drawn: Option<Instant> = None;
            let mut stream = NativeVideoStream::new(track);
            while let Some(frame) = stream.next().await {
                if tx.is_closed() {
                    break;
                }
                if tx.capacity() == 0 || drawn.is_some_and(|t| t.elapsed() < DRAW_GAP) {
                    continue;
                }
                if work.try_send(frame.buffer).is_ok() {
                    drawn = Some(Instant::now());
                }
            }
        });
        peer.video.receiving.push((mid.unwrap_or_default(), None, task));
        let _ = self.out.send(Output::Video { from: id, kind, frames });
    }

    /// Today's app stops the whole slot when its camera or share goes off (`stopSenders`), and ours in it with it: what
    /// of ours sat in a slot they had accepted and have now stopped is sent again, in a new one (#1589). A slot they
    /// never accepted isn't in `accepted`, so one they keep refusing isn't offered over and over.
    pub(super) fn revive(&mut self, id: &MemberId, accepted: &[(Own, String)]) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        let gone: Vec<Own> = accepted
            .iter()
            .filter(|(_, track)| peer.slot(track).is_none())
            .map(|(own, _)| *own)
            .collect();
        for own in gone {
            tracing::info!("{} stopped the slot of our {own:?}: sending it again", id.0);
            match own {
                Own::Screen => self.add_video(id, VideoKind::Screen),
                Own::Sound => self.add_sound(id),
                Own::Camera => self.add_video(id, VideoKind::Camera),
                Own::Instrument => self.add_instrument(id),
            }
        }
    }

    /// After a friend's description: their video or share sound that stopped (its transceiver stopped, or gone once
    /// that was negotiated, or it no longer sends in it: a web friend's) ends, so its tile goes and a next share's sound has its place.
    pub(super) fn ended(&mut self, id: &MemberId) {
        let Some(peer) = self.peers.get_mut(id) else { return };
        let theirs = peer.theirs();
        let receiving: Vec<String> = peer
            .pc
            .transceivers()
            .iter()
            // never `current_direction`: unset, it aborts the process
            .filter(|t| t.direction() != RtpTransceiverDirection::Stopped)
            .filter_map(libwebrtc::rtp_transceiver::RtpTransceiver::mid)
            .filter(|m| theirs.contains(m))
            .collect();
        let (list, kinds) = (&mut peer.video.receiving, &mut peer.kinds);
        list.retain(|(mid, kind, task)| {
            let on = receiving.contains(mid);
            if !on {
                task.abort();
                if let Some(k) = kind {
                    kinds.retain(|x| x != k);
                }
            }
            on
        });
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use libwebrtc::prelude::I420Buffer;

    /// A 4x4 frame of one (Y, U, V).
    fn flat(y: u8, u: u8, v: u8) -> I420Buffer {
        let mut b = I420Buffer::new(4, 4);
        let (py, pu, pv) = b.data_mut();
        py.fill(y);
        pu.fill(u);
        pv.fill(v);
        b
    }

    /// The first pixel as [r, g, b].
    fn rgb(b: &I420Buffer) -> [u8; 3] {
        let p = picture(b, 1920, &mut Vec::new()).unwrap();
        [p.bgra[2], p.bgra[1], p.bgra[0]]
    }

    #[test]
    fn colours_are_bt601_limited_range() {
        let near = |got: [u8; 3], want: [u8; 3]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 3);
        assert!(near(rgb(&flat(16, 128, 128)), [0, 0, 0]));
        assert!(near(rgb(&flat(235, 128, 128)), [255, 255, 255]));
        // BT.709 would give this red a green of ~24
        assert!(near(rgb(&flat(81, 90, 240)), [255, 0, 0]));
        assert!(near(rgb(&flat(145, 54, 34)), [0, 255, 0]));
        assert!(near(rgb(&flat(41, 240, 110)), [0, 0, 255]));
    }

    #[test]
    fn a_wide_frame_is_subsampled_with_the_scratch_kept() {
        let mut full = Vec::new();
        let p = picture(&flat(235, 128, 128), 2, &mut full).unwrap();
        assert_eq!((p.width, p.height, p.bgra.len()), (2, 2, 16));
        assert_eq!(full.len(), 64);
    }
}

//! One transfer's peer connection: its place in the limit, its signals and its data channel's events.

#![allow(missing_docs)] // fields named as files.ts names them; each type and variant says what it is

use super::{Ev, FileOutput, GATHER, Transfer};
use crate::transfer::{SERVE_MAX, with_candidates};
use libwebrtc::data_channel::{DataChannel, DataChannelState};
use libwebrtc::prelude::{
    ContinualGatheringPolicy, IceGatheringState, PeerConnection, PeerConnectionState, RtcConfiguration,
    SessionDescription,
};
use pf_proto::{FileSignal, MemberId};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// A transfer's connection: the room's servers, gathering once (continual gathering never completes, and a whole
/// description waits for it).
pub(super) fn config(servers: &[pf_proto::IceServer]) -> RtcConfiguration {
    let mut c = crate::call::rtc_config(servers);
    c.continual_gathering_policy = ContinualGatheringPolicy::GatherOnce;
    c
}

/// One of the [`SERVE_MAX`] serving slots, freed when dropped.
pub(super) struct Slot(Arc<AtomicUsize>);

impl Slot {
    pub(super) fn take(n: &Arc<AtomicUsize>) -> Option<Self> {
        n.try_update(Ordering::AcqRel, Ordering::Acquire, |v| {
            (v < SERVE_MAX).then_some(v + 1)
        })
        .ok()
        .map(|_| Self(Arc::clone(n)))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Transfer {
    pub(super) fn pc(&self) -> Option<&PeerConnection> {
        self.pc.as_ref().ok()
    }

    pub(super) fn signal(&self, file: FileSignal) {
        send(&self.out, &self.peer, file);
    }
}

pub(super) fn send(out: &UnboundedSender<FileOutput>, to: &MemberId, file: FileSignal) {
    let _ = out.send(FileOutput::Signal { to: to.clone(), file });
}

/// A connection's events (its sender, for a channel of our own), and its candidates (`None`: gathering is complete).
type Wired = (
    UnboundedSender<Ev>,
    UnboundedReceiver<Ev>,
    UnboundedReceiver<Option<String>>,
);

/// Wires a connection's callbacks into one channel and its candidates into another.
pub(super) fn wire(pc: &PeerConnection) -> Wired {
    let (ev, ev_rx) = unbounded_channel();
    let (cand, cand_rx) = unbounded_channel();
    let c = cand.clone();
    pc.on_ice_candidate(Some(Box::new(move |x| drop(c.send(Some(x.candidate()))))));
    pc.on_ice_gathering_state_change(Some(Box::new(move |s| {
        if s == IceGatheringState::Complete {
            let _ = cand.send(None);
        }
    })));
    let (e, tx) = (ev.clone(), ev.clone());
    pc.on_connection_state_change(Some(Box::new(move |s| {
        if s == PeerConnectionState::Failed {
            let _ = e.send(Ev::Failed);
        }
    })));
    pc.on_data_channel(Some(Box::new(move |dc| {
        // its handlers before anything can arrive on it
        channel_events(&dc, &ev);
        let _ = ev.send(Ev::Channel(dc));
    })));
    (tx, ev_rx, cand_rx)
}

pub(super) fn channel_events(dc: &DataChannel, ev: &UnboundedSender<Ev>) {
    let e = ev.clone();
    dc.on_state_change(Some(Box::new(move |s| {
        let _ = e.send(match s {
            DataChannelState::Open => Ev::Open,
            DataChannelState::Closing | DataChannelState::Closed => Ev::Closed,
            DataChannelState::Connecting => return,
        });
    })));
    let e = ev.clone();
    dc.on_message(Some(Box::new(move |b| {
        let _ = e.send(if b.binary {
            Ev::Bytes(b.data.to_vec())
        } else {
            let s = String::from_utf8_lossy(b.data).into_owned();
            if s.starts_with("ping:") {
                Ev::Ping(s, Instant::now())
            } else {
                Ev::Text(s)
            }
        });
    })));
}

/// Sets our description and gives it back with its candidates, once gathered (at most [`GATHER`]).
pub(super) async fn local(
    pc: &PeerConnection,
    desc: SessionDescription,
    cands: &mut UnboundedReceiver<Option<String>>,
) -> Result<String, String> {
    let sdp = desc.to_string();
    pc.set_local_description(desc).await.map_err(|e| e.to_string())?;
    let mut got = Vec::new();
    let _ = tokio::time::timeout(GATHER, async {
        while let Some(Some(c)) = cands.recv().await {
            got.push(c);
        }
    })
    .await;
    Ok(with_candidates(&sdp, &got))
}

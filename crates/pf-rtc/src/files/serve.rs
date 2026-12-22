//! The sharing side: answering an ask and sending the bytes, paced by what the other end takes.

#![allow(missing_docs)] // fields named as files.ts names them; each type and variant says what it is

use std::io::{Read as _, Seek as _, SeekFrom};

use super::{BAD_RANGE, Data, Ev, RANGE_IDLE, READ, SERVE_WAIT, Shared, Transfer, local, wire};
use crate::transfer::{BUFFERED_MAX, CHUNK, Meta, PING_EVERY_MS, Pace, RANGED, RATE_WITHOUT_PINGS, piece_ms, range_ok};
use libwebrtc::data_channel::{DataChannel, DataChannelState};
use libwebrtc::prelude::{AnswerOptions, SdpType, SessionDescription};
use pf_proto::{FileError, FileSignal};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

/// Answers a friend's ask and sends them the file once their end says it's ready.
pub(super) async fn serve(
    t: &Transfer,
    file: &Shared,
    ask: &FileSignal,
    offer: &str,
    ours: &AtomicBool,
) -> Result<(), String> {
    let answered = AtomicBool::new(false);
    let pc = t.pc().cloned();
    let result = async {
        let pc = pc.as_ref().ok_or("no connection")?.clone();
        let (_, mut ev, mut cands) = wire(&pc);
        let offer = SessionDescription::parse(offer, SdpType::Offer).map_err(|e| e.to_string())?;
        pc.set_remote_description(offer).await.map_err(|e| e.to_string())?;
        let answer = pc
            .create_answer(AnswerOptions::default())
            .await
            .map_err(|e| e.to_string())?;
        let sdp = local(&pc, answer, &mut cands).await?;
        answered.store(true, Ordering::Relaxed);
        t.signal(FileSignal {
            want: None,
            xfer: t.xfer.clone(),
            description: Some(pf_proto::SessionDescription {
                kind: "answer".into(),
                sdp,
            }),
            voice: None,
            pings: None,
            ready: None,
            ranged: None,
            error: None,
        });
        // their channel, then (askers since #412) their "ready"; older askers: its open
        let start = tokio::time::Instant::now() + SERVE_WAIT;
        // the channel's events are wired before it's handed over, so its open or "ready" can come first
        let (mut dc, mut go): (Option<DataChannel>, bool) = (None, false);
        let dc = loop {
            if go && let Some(c) = &dc {
                break c.clone();
            }
            match tokio::time::timeout_at(start, ev.recv()).await {
                Ok(Some(Ev::Channel(c))) => {
                    go |= c.state() == DataChannelState::Open && ask.ready != Some(true);
                    dc = Some(c);
                }
                Ok(Some(Ev::Open)) if ask.ready != Some(true) => go = true,
                Ok(Some(Ev::Text(_))) if ask.ready == Some(true) => go = true,
                Ok(Some(Ev::Closed | Ev::Failed) | None) | Err(_) => return Err("never opened".to_owned()),
                Ok(Some(_)) => {}
            }
        };
        send_file(&dc, &mut ev, file, ask, ours).await
    }
    .await;
    if let Some(pc) = &pc {
        pc.close();
    }
    if matches!(&result, Err(e) if e == BAD_RANGE) || (result.is_err() && !answered.load(Ordering::Relaxed)) {
        // today's files.ts: an asker isn't left waiting out its 20 s; a request we refuse gets the protocol's error
        t.signal(FileSignal {
            want: None,
            xfer: t.xfer.clone(),
            description: None,
            voice: None,
            pings: None,
            ready: None,
            ranged: None,
            error: Some(FileError::Failed),
        });
    }
    result
}

/// A transfer's pace: the in-call rate, when the next piece may go and when the last ping did.
struct Pacing {
    pace: Pace,
    next: f64,
    pinged: f64,
    pings: bool,
    clock: Instant,
}

impl Pacing {
    fn ms(&self) -> f64 {
        self.clock.elapsed().as_secs_f64() * 1000.0
    }

    /// The asker echoed our ping `s`, which reached us at `at`.
    fn echo(&mut self, s: &str, at: Instant) {
        if let Some(sent) = s.strip_prefix("ping:").and_then(|t| t.parse::<f64>().ok()) {
            self.pace
                .ping(at.duration_since(self.clock).as_secs_f64() * 1000.0 - sent);
        }
    }
}

/// The name line, then the bytes, paced in a call (by pings when the asker echoes them): the whole file, or, to an asker
/// that pulls ranges, only what it asks for.
async fn send_file(
    dc: &DataChannel,
    ev: &mut UnboundedReceiver<Ev>,
    file: &Shared,
    ask: &FileSignal,
    ours: &AtomicBool,
) -> Result<(), String> {
    let meta = serde_json::to_string(&Meta {
        name: file.name.clone(),
        size: file.size,
        kind: file.kind.clone(),
    })
    .map_err(|e| e.to_string())?;
    dc.send(meta.as_bytes(), false).map_err(|e| e.to_string())?;
    let mut pacing = Pacing {
        pace: Pace::new(),
        next: 0.0,
        pinged: f64::NEG_INFINITY,
        pings: ask.pings == Some(true),
        clock: Instant::now(),
    };
    let in_call = || ask.voice == Some(true) || ours.load(Ordering::Relaxed);
    let mut reader = Reader::open(&file.data)?;
    if ask.ranged == Some(true) && file.size > 0 {
        dc.send(RANGED.as_bytes(), false).map_err(|e| e.to_string())?;
        // each request is read and checked here, on its own: nothing the asker sends is trusted
        // idle counts from the last valid request: pings and junk never keep a slot (SERVE_MAX) busy
        let mut idle = tokio::time::Instant::now() + RANGE_IDLE;
        loop {
            let Ok(Some(e)) = tokio::time::timeout_at(idle, ev.recv()).await else {
                return Ok(()); // gone, or idle
            };
            match e {
                Ev::Closed | Ev::Failed => return Ok(()),
                Ev::Ping(s, at) => pacing.echo(&s, at),
                Ev::Text(s) => {
                    let span = range_ok(&s, file.size).ok_or(BAD_RANGE)?;
                    send_span(dc, ev, &mut reader, span, &mut pacing, &in_call).await?;
                    idle = tokio::time::Instant::now() + RANGE_IDLE;
                }
                _ => {}
            }
        }
    }
    send_span(dc, ev, &mut reader, (0, file.size), &mut pacing, &in_call).await?;
    // the asker closes once it has it all; wait for that (or give up) so the last pieces aren't cut off
    let _ = tokio::time::timeout(SERVE_WAIT, async {
        while let Some(e) = ev.recv().await {
            if matches!(e, Ev::Closed | Ev::Failed) {
                break;
            }
        }
    })
    .await;
    Ok(())
}

/// Sends bytes `span.0..span.1` (already checked against the file's size), a read and a piece at a time: never more than
/// [`READ`] in memory.
async fn send_span(
    dc: &DataChannel,
    ev: &mut UnboundedReceiver<Ev>,
    reader: &mut Reader,
    span: (u64, u64),
    p: &mut Pacing,
    in_call: &impl Fn() -> bool,
) -> Result<(), String> {
    let mut off = span.0;
    while off < span.1 {
        let piece = reader.read(off, span.1)?;
        for chunk in piece.chunks(CHUNK) {
            // echoes and a closed channel, between pieces
            while let Ok(e) = ev.try_recv() {
                match e {
                    Ev::Ping(s, at) => p.echo(&s, at),
                    Ev::Closed | Ev::Failed => return Err("closed".into()),
                    // askers make one request at a time, after the last one's bytes: another now is refused
                    Ev::Text(_) => return Err(BAD_RANGE.into()),
                    _ => {}
                }
            }
            while dc.buffered_amount() > BUFFERED_MAX {
                tokio::time::sleep(Duration::from_millis(5)).await;
                if dc.state() != DataChannelState::Open {
                    return Err("closed".into());
                }
            }
            if in_call() {
                if p.pings && p.ms() - p.pinged >= PING_EVERY_MS as f64 {
                    p.pinged = p.ms();
                    let _ = dc.send(format!("ping:{}", p.pinged).as_bytes(), false);
                }
                let rate = if p.pings { p.pace.rate() } else { RATE_WITHOUT_PINGS };
                p.next = p.next.max(p.ms()) + piece_ms(rate);
                let wait = p.next - p.ms();
                if wait > 20.0 {
                    tokio::time::sleep(Duration::from_secs_f64(wait / 1000.0)).await;
                }
            }
            dc.send(chunk, true).map_err(|e| e.to_string())?;
        }
        off += piece.len() as u64;
    }
    Ok(())
}

/// Reads a shared file a megabyte at a time.
enum Reader {
    Disk(std::fs::File),
    Bytes(Arc<[u8]>),
}

impl Reader {
    pub(super) fn open(data: &Data) -> Result<Self, String> {
        Ok(match data {
            Data::Path(p) => Self::Disk(std::fs::File::open(p).map_err(|e| e.to_string())?),
            Data::Bytes(b) => Self::Bytes(Arc::clone(b)),
        })
    }

    /// The next piece from `off`, up to `end` (at most [`READ`]); an error when the file is shorter than it was shared as.
    fn read(&mut self, off: u64, end: u64) -> Result<Vec<u8>, String> {
        let want = usize::try_from(end.saturating_sub(off).min(READ as u64)).unwrap_or(READ);
        let mut buf = vec![0; want];
        match self {
            // shortcut: a 1 MiB blocking read on the runtime's thread per piece; spawn_blocking it if a slow disk
            // ever shows
            Self::Disk(f) => {
                f.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
                f.read_exact(&mut buf).map_err(|e| e.to_string())?;
            }
            Self::Bytes(b) => {
                let start = usize::try_from(off).map_err(|e| e.to_string())?;
                buf.copy_from_slice(b.get(start..start + want).ok_or("short")?);
            }
        }
        Ok(buf)
    }
}

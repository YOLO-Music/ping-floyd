//! The asking side: a download into memory or a file.

#![allow(missing_docs)] // fields named as files.ts names them; each type and variant says what it is

use std::io::Write as _;
use std::path::PathBuf;

use super::{ASK_WAIT, Dest, Ev, FileOutput, SERVE_WAIT, Transfer, channel_events, local, wire};
use crate::transfer::{Failure, Meta, meta_ok};
use libwebrtc::data_channel::DataChannelInit;
use libwebrtc::prelude::{OfferOptions, SdpType, SessionDescription};
use pf_proto::{FileError, FileSignal};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// Asks the sender for the file and takes it in. `Err` says why it stopped.
pub(super) async fn download(
    t: &Transfer,
    id: &str,
    name: &str,
    to: Dest,
    voice: bool,
    mut answers: UnboundedReceiver<FileSignal>,
) -> Result<(), Failure> {
    let pc = t.pc().ok_or(Failure::Connect)?.clone();
    let result = async {
        let (tx, mut ev, mut cands) = wire(&pc);
        let dc = pc
            .create_data_channel("file", DataChannelInit::default())
            .map_err(|_| Failure::Connect)?;
        channel_events(&dc, &tx);
        drop(tx);
        let offer = pc
            .create_offer(OfferOptions::default())
            .await
            .map_err(|_| Failure::Connect)?;
        let sdp = local(&pc, offer, &mut cands).await.map_err(|_| Failure::Connect)?;
        t.signal(FileSignal {
            want: Some(id.to_owned()),
            xfer: t.xfer.clone(),
            description: Some(pf_proto::SessionDescription {
                kind: "offer".into(),
                sdp,
            }),
            voice: Some(voice),
            pings: Some(true),
            ready: Some(true),
            ranged: None,
            error: None,
        });
        let mut sink = Sink::open(&to)?;
        let (mut meta, mut got, mut shown): (Option<Meta>, u64, u64) = (None, 0, u64::MAX);
        let deadline = tokio::time::Instant::now() + ASK_WAIT;
        loop {
            // before the file starts: the ask's deadline; after: a sender gone quiet this long has stalled
            let (started, quiet) = (meta.is_some(), tokio::time::Instant::now() + SERVE_WAIT);
            tokio::select! {
                () = tokio::time::sleep_until(if started { quiet } else { deadline }) => {
                    return Err(if started { Failure::Lost } else { Failure::Connect });
                }
                Some(a) = answers.recv() => {
                    if let Some(e) = a.error {
                        return Err(match e {
                            FileError::Gone => Failure::Gone,
                            FileError::Busy => Failure::Busy,
                            FileError::Failed => Failure::Wrong,
                        });
                    }
                    let answer = a.description.filter(|d| d.kind == "answer").ok_or(Failure::Wrong)?;
                    let answer = SessionDescription::parse(&answer.sdp, SdpType::Answer).map_err(|_| Failure::Connect)?;
                    pc.set_remote_description(answer).await.map_err(|_| Failure::Connect)?;
                }
                e = ev.recv() => match e.ok_or(Failure::Lost)? {
                    // the sender waits for it: sent at once from its side's open, the name line was sometimes lost (#412)
                    Ev::Open => drop(dc.send(b"ready", false)),
                    Ev::Ping(s, _) => drop(dc.send(s.as_bytes(), false)),
                    Ev::Text(s) => {
                        let m = meta_ok(&s, name).filter(|_| meta.is_none()).ok_or(Failure::Wrong)?;
                        if let Dest::Memory(max) = to && m.size > max {
                            return Err(Failure::TooBig);
                        }
                        if m.size == 0 {
                            return sink.finish(&t.out, id);
                        }
                        meta = Some(m);
                    }
                    Ev::Bytes(b) => {
                        let size = meta.as_ref().ok_or(Failure::Wrong)?.size;
                        got += b.len() as u64;
                        if got > size {
                            return Err(Failure::Wrong);
                        }
                        sink.write(&b)?;
                        let pct = got * 100 / size;
                        if pct != shown {
                            shown = pct;
                            let _ = t.out.send(FileOutput::Progress { id: id.to_owned(), got, size });
                        }
                        if got == size {
                            return sink.finish(&t.out, id);
                        }
                    }
                    Ev::Closed => return Err(Failure::Lost),
                    Ev::Failed => return Err(Failure::Connect),
                    Ev::Channel(_) => {}
                },
            }
        }
    }
    .await;
    pc.close();
    result
}

/// Where a download's bytes go: a `.part` file renamed when whole, or memory.
enum Sink {
    Disk {
        part: PathBuf,
        to: PathBuf,
        file: std::io::BufWriter<std::fs::File>,
        done: bool,
    },
    Memory(Vec<u8>),
}

impl Sink {
    pub(super) fn open(to: &Dest) -> Result<Self, Failure> {
        Ok(match to {
            Dest::Disk(path) => {
                let mut part = path.clone().into_os_string();
                part.push(".part");
                let part = PathBuf::from(part);
                let file = std::fs::File::create(&part).map_err(|_| Failure::Disk)?;
                Self::Disk {
                    part,
                    to: path.clone(),
                    file: std::io::BufWriter::new(file),
                    done: false,
                }
            }
            Dest::Memory(_) => Self::Memory(Vec::new()),
        })
    }

    pub(super) fn write(&mut self, b: &[u8]) -> Result<(), Failure> {
        match self {
            // shortcut: buffered writes on the runtime's thread (page cache, 16 KiB each); move to a writer
            // thread if a slow disk ever stalls the core
            Self::Disk { file, .. } => file.write_all(b).map_err(|_| Failure::Disk),
            Self::Memory(v) => {
                v.extend_from_slice(b);
                Ok(())
            }
        }
    }

    fn finish(&mut self, out: &UnboundedSender<FileOutput>, id: &str) -> Result<(), Failure> {
        let bytes = match self {
            Self::Disk { part, to, file, done } => {
                file.flush().map_err(|_| Failure::Disk)?;
                std::fs::rename(&*part, &*to).map_err(|_| Failure::Disk)?;
                *done = true;
                None
            }
            Self::Memory(v) => Some(std::mem::take(v)),
        };
        let _ = out.send(FileOutput::Done {
            id: id.to_owned(),
            bytes,
        });
        Ok(())
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        if let Self::Disk { part, done: false, .. } = self {
            let _ = std::fs::remove_file(part); // a download that stopped leaves nothing behind
        }
    }
}

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::transfer::{Meta, RANGE_MAX, RANGED, range_text};
use libwebrtc::data_channel::DataChannelInit;
use libwebrtc::prelude::{OfferOptions, SdpType, SessionDescription};

/// A web-style asker (pf-wasm's `streamFile`): offers with `ranged` per `ranged`, then speaks the data channel by hand.
struct Asker {
    ev: UnboundedReceiver<Ev>,
    dc: DataChannel,
    /// The sender's room signals after its answer (an error would be here).
    signals: UnboundedReceiver<FileOutput>,
    pc: PeerConnection,
}

impl Asker {
    async fn new(sender: &Files, mut sender_out: UnboundedReceiver<FileOutput>, id: &str, ranged: bool) -> Self {
        let (out, _) = unbounded_channel();
        let mut me = Task {
            loopback: true,
            factory: None,
            rtc: config(&[]),
            shared: HashMap::new(),
            voice: Arc::new(AtomicBool::new(false)),
            serving: Arc::new(AtomicUsize::new(0)),
            downloads: HashMap::new(),
            out,
        };
        let pc = me.connection().unwrap();
        std::mem::forget(me); // its factory outlives the connection
        let (tx, ev, mut cands) = wire(&pc);
        let dc = pc.create_data_channel("file", DataChannelInit::default()).unwrap();
        channel_events(&dc, &tx);
        let offer = pc.create_offer(OfferOptions::default()).await.unwrap();
        let sdp = local(&pc, offer, &mut cands).await.unwrap();
        let xfer = "xfer-1".to_owned();
        sender
            .send(FileInput::Signal {
                from: MemberId(2),
                file: FileSignal {
                    want: Some(id.into()),
                    xfer: xfer.clone(),
                    description: Some(pf_proto::SessionDescription {
                        kind: "offer".into(),
                        sdp,
                    }),
                    voice: Some(false),
                    pings: Some(true),
                    ready: Some(true),
                    ranged: ranged.then_some(true),
                    error: None,
                },
            })
            .unwrap();
        let FileOutput::Signal { file: a, .. } = sender_out.recv().await.unwrap() else {
            panic!("no answer")
        };
        let answer = a.description.unwrap();
        let answer = SessionDescription::parse(&answer.sdp, SdpType::Answer).unwrap();
        pc.set_remote_description(answer).await.unwrap();
        let (signals_tx, signals) = unbounded_channel();
        tokio::spawn(async move {
            while let Some(o) = sender_out.recv().await {
                let _ = signals_tx.send(o);
            }
        });
        let mut me = Self { ev, dc, signals, pc };
        assert!(matches!(me.next().await, Ev::Open), "the channel opens");
        me.dc.send(b"ready", false).unwrap();
        me
    }

    async fn next(&mut self) -> Ev {
        tokio::time::timeout(Duration::from_secs(20), self.ev.recv())
            .await
            .expect("the sender said nothing")
            .expect("events ended")
    }

    /// The next message that isn't a ping or a bare channel event.
    async fn msg(&mut self) -> Ev {
        loop {
            let e = self.next().await;
            if matches!(e, Ev::Text(_) | Ev::Bytes(_) | Ev::Closed | Ev::Failed) {
                return e;
            }
        }
    }

    /// The name line and, to a ranged ask, `ranged`.
    async fn meta(&mut self, ranged: bool) -> Meta {
        let Ev::Text(s) = self.msg().await else {
            panic!("no name line")
        };
        let m: Meta = serde_json::from_str(&s).unwrap();
        if ranged {
            assert!(matches!(self.msg().await, Ev::Text(t) if t == RANGED));
        }
        m
    }

    /// Asks `start..end` and takes exactly those bytes.
    async fn range(&mut self, start: u64, end: u64) -> Vec<u8> {
        self.dc.send(range_text(start, end).as_bytes(), false).unwrap();
        let mut got = Vec::new();
        while (got.len() as u64) < end - start {
            let Ev::Bytes(b) = self.msg().await else {
                panic!("not bytes")
            };
            got.extend_from_slice(&b);
        }
        got
    }

    /// What follows a refused request: the channel closes and nothing but the error signal comes back.
    async fn refused(&mut self) {
        loop {
            match self.msg().await {
                Ev::Closed | Ev::Failed => break,
                Ev::Bytes(b) => panic!("{} bytes for a bad request: {b:?}", b.len()),
                _ => {}
            }
        }
        let FileOutput::Signal { file, .. } = tokio::time::timeout(Duration::from_secs(5), self.signals.recv())
            .await
            .expect("no error answer")
            .unwrap()
        else {
            panic!("not a signal")
        };
        assert_eq!(file.error, Some(FileError::Failed));
    }
}

fn data(n: usize) -> Arc<[u8]> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect::<Vec<u8>>().into()
}

fn started(data: Data, size: u64) -> (Files, UnboundedReceiver<FileOutput>) {
    let (files, out) = Files::start(true);
    files
        .send(FileInput::Share {
            id: "f".into(),
            file: Shared {
                name: "a.wav".into(),
                size,
                kind: "audio/wav".into(),
                data,
            },
        })
        .unwrap();
    (files, out)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ranges_are_byte_exact_from_a_path_and_an_old_asker_still_gets_the_whole_file() {
    // over two reads, so a range crosses a 1 MiB boundary
    let bytes = data(2_500_000);
    let path = std::env::temp_dir().join(format!("pf-rtc-ranged-{}.bin", std::process::id()));
    std::fs::write(&path, &*bytes).unwrap();
    let size = bytes.len() as u64;
    let (files, out) = started(Data::Path(path.clone()), size);
    let mut asker = Asker::new(&files, out, "f", true).await;
    assert_eq!(asker.meta(true).await.size, size);
    for (a, b) in [(0, 1), (7, 300), (1_048_000, 1_049_500), (size - 5, size), (0, 40_000)] {
        assert_eq!(asker.range(a, b).await, &bytes[a as usize..b as usize], "{a}-{b}");
    }
    // idle: the sender drops a transfer whose asker asks for nothing
    assert!(matches!(asker.msg().await, Ev::Closed | Ev::Failed));
    asker.pc.close();

    // an asker from before ranges gets the whole file, without `ranged`
    let (files, out) = started(Data::Path(path.clone()), size);
    let mut old = Asker::new(&files, out, "f", false).await;
    assert_eq!(old.meta(false).await.size, size);
    let mut got = Vec::new();
    while (got.len() as u64) < size {
        let Ev::Bytes(b) = old.msg().await else {
            panic!("not bytes")
        };
        got.extend_from_slice(&b);
    }
    assert_eq!(got, &*bytes);
    old.pc.close();
    let _ = std::fs::remove_file(path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_bad_range_is_refused_with_the_error_answer_and_sends_nothing() {
    let bytes = data(1000);
    let big = RANGE_MAX + 1;
    let (files, out) = started(Data::Bytes(Arc::clone(&bytes)), 1000);
    // one connection per refusal: each ends the transfer
    let (mut files, mut out) = (Some(files), Some(out));
    let bad = [
        "range:5-5",
        "range:6-5",
        "range:0-1001",
        "range:1001-1002",
        "range:-1-5",
        "range:-5",
        "range:a-b",
        "range:1",
        "range:",
        "range:0-18446744073709551616",
        "range:18446744073709551615-18446744073709551616",
        "range: 0-5",
        "range:0-5 ",
        "ready",
        "hello",
        "",
    ];
    for text in bad {
        let (f, o) = files.take().map_or_else(
            || started(Data::Bytes(Arc::clone(&bytes)), 1000),
            |f| (f, out.take().unwrap()),
        );
        let mut asker = Asker::new(&f, o, "f", true).await;
        asker.meta(true).await;
        asker.dc.send(text.as_bytes(), false).unwrap();
        asker.refused().await;
        asker.pc.close();
    }
    // the cap: a range of RANGE_MAX + 1 bytes of a file that holds it is refused too
    let (f, o) = started(Data::Bytes(vec![7; big as usize].into()), big);
    let mut asker = Asker::new(&f, o, "f", true).await;
    asker.meta(true).await;
    asker.dc.send(range_text(0, big).as_bytes(), false).unwrap();
    asker.refused().await;
    asker.pc.close();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_shrank_after_sharing_ends_the_transfer_without_a_panic() {
    let path = std::env::temp_dir().join(format!("pf-rtc-shrunk-{}.bin", std::process::id()));
    std::fs::write(&path, data(100)).unwrap();
    let (files, out) = started(Data::Path(path.clone()), 1000); // shared as 1000 bytes, only 100 on disk
    let mut asker = Asker::new(&files, out, "f", true).await;
    asker.meta(true).await;
    asker.dc.send(range_text(500, 900).as_bytes(), false).unwrap();
    assert!(matches!(asker.msg().await, Ev::Closed | Ev::Failed));
    asker.pc.close();
    let _ = std::fs::remove_file(path);
}

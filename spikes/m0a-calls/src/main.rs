//! Spike M0a (#883): a libwebrtc 0.5 call to Chrome with app-fed audio.
//! `bench`: re-blocking cost at 64/128/256 frames. `aec`: AEC3 offline (standalone APM).
//! `call [opts]`: answers one offer from stdin (JSON line), prints the answer, then audio stats.
//! Throwaway: unwrap is fine here; nothing of this ships.
use std::{
    borrow::Cow,
    f32::consts::TAU,
    io::BufRead,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use futures::StreamExt;
use libwebrtc::{
    audio_source::native::NativeAudioSource, audio_stream::native::NativeAudioStream,
    native::apm::AudioProcessingModule, peer_connection::TrackEvent,
    peer_connection_factory::native::PeerConnectionFactoryExt, prelude::*, stats::RtcStats,
};
use serde_json::json;

const SR: u32 = 48_000;
const CH: usize = 2;
const F10: usize = 480; // NativeAudioSource direct mode takes exactly 10 ms

fn arg(a: &[String], k: &str) -> Option<String> {
    a.iter()
        .position(|x| x == k)
        .and_then(|i| a.get(i + 1).cloned())
}
fn flag(a: &[String], k: &str) -> bool {
    a.iter().any(|x| x == k)
}

/// Today's renderer/sdp.ts mungeOpus, ported: every Opus fmtp line gets stereo, 510k, FEC, cbr; ptime 10.
fn munge(sdp: &str) -> String {
    let pt = sdp.lines().find_map(|l| {
        let (p, c) = l.strip_prefix("a=rtpmap:")?.split_once(' ')?;
        c.eq_ignore_ascii_case("opus/48000/2")
            .then(|| p.to_string())
    });
    let Some(pt) = pt else { return sdp.to_string() };
    let head = format!("a=fmtp:{pt} ");
    let mut out = String::with_capacity(sdp.len() + 128);
    for l in sdp
        .split("\r\n")
        .filter(|l| !l.is_empty() && !l.starts_with("a=ptime:"))
    {
        let Some(params) = l.strip_prefix(&head) else {
            out.push_str(l);
            out.push_str("\r\n");
            continue;
        };
        let mut kv: Vec<(String, String)> = params
            .split(';')
            .filter(|p| !p.is_empty())
            .map(|p| {
                p.split_once('=')
                    .map_or((p.into(), String::new()), |(k, v)| (k.into(), v.into()))
            })
            .collect();
        for (k, v) in [
            ("useinbandfec", "1"),
            ("stereo", "1"),
            ("sprop-stereo", "1"),
            ("maxaveragebitrate", "510000"),
            ("cbr", "1"),
        ] {
            match kv.iter_mut().find(|(x, _)| x == k) {
                Some(e) => e.1 = v.into(),
                None => kv.push((k.into(), v.into())),
            }
        }
        let p: Vec<String> = kv.into_iter().map(|(k, v)| format!("{k}={v}")).collect();
        out.push_str(&format!("{head}{}\r\na=ptime:10\r\n", p.join(";")));
    }
    out
}

/// Real-time side of the re-blocker: copy one callback into the SPSC ring. No alloc, no lock.
fn rt_push(p: &mut rtrb::Producer<f32>, block: &[f32]) -> bool {
    match p.write_chunk_uninit(block.len()) {
        Ok(c) => c.fill_from_iter(block.iter().copied()) == block.len(),
        Err(_) => false,
    }
}

/// Call side: pop exactly 10 ms and convert to the i16 NativeAudioSource takes.
fn pop10(c: &mut rtrb::Consumer<f32>, out: &mut [i16]) -> bool {
    let Ok(chunk) = c.read_chunk(out.len()) else {
        return false;
    };
    let (a, b) = chunk.as_slices();
    for (o, s) in out.iter_mut().zip(a.iter().chain(b)) {
        *o = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
    }
    chunk.commit_all();
    true
}

fn sine(block: &mut [f32], phase: &mut f32, hz: f32, amp: f32) {
    for f in block.chunks_mut(CH) {
        let v = phase.sin() * amp;
        f.fill(v);
        *phase = (*phase + TAU * hz / SR as f32) % TAU;
    }
}

/// Amplitude (0..1) of `hz` in channel 0 of interleaved i16, by Goertzel.
fn goertzel(x: &[i16], ch: usize, hz: f32) -> f32 {
    let k = 2.0 * (TAU * hz / SR as f32).cos();
    let (mut s1, mut s2, mut n) = (0f32, 0f32, 0f32);
    for f in x.chunks(ch) {
        let s0 = f[0] as f32 / 32768.0 + k * s1 - s2;
        s2 = s1;
        s1 = s0;
        n += 1.0;
    }
    2.0 * (s1 * s1 + s2 * s2 - k * s1 * s2).max(0.0).sqrt() / n
}

fn rms(x: &[i16]) -> f32 {
    (x.iter().map(|&s| (s as f32 / 32768.0).powi(2)).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

fn db(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() - 1) as f64 * p) as usize]
}

/// Re-blocking cost: callbacks of `b` frames into 10 ms frames, 60 s of audio per size.
fn bench() {
    for b in [64usize, 128, 256] {
        let (mut p, mut c) = rtrb::RingBuffer::<f32>::new(F10 * CH * 4);
        let mut block = vec![0f32; b * CH];
        let mut out = vec![0i16; F10 * CH];
        let mut phase = 0.0;
        sine(&mut block, &mut phase, 440.0, 0.5);
        let n = SR as usize * 60 / b;
        let (mut push_ns, mut pop_ns, mut frames, mut total_in) =
            (Vec::with_capacity(n), Vec::new(), 0usize, 0usize);
        let mut extra = Vec::new();
        for _ in 0..n {
            let t = Instant::now();
            assert!(rt_push(&mut p, &block));
            push_ns.push(t.elapsed().as_nanos() as f64);
            total_in += b;
            loop {
                let t = Instant::now();
                if !pop10(&mut c, &mut out) {
                    break;
                }
                pop_ns.push(t.elapsed().as_nanos() as f64);
                frames += 1;
                // how long this 10 ms frame waited past its last sample for the callback boundary
                extra.push((total_in - frames * F10) as f64 / SR as f64 * 1000.0);
                std::hint::black_box(&out);
            }
        }
        let m = |v: &Vec<f64>| v.iter().sum::<f64>() / v.len() as f64;
        let (pm, qm, em) = (m(&push_ns), m(&pop_ns), m(&extra));
        println!(
            "{}",
            json!({"bench": {"block": b, "callbacks": n, "push_ns_mean": pm, "push_ns_p999": pct(&mut push_ns, 0.999),
            "pop10_convert_ns_mean": qm, "pop10_ns_p999": pct(&mut pop_ns, 0.999),
            "cpu_per_second_us": (pm * n as f64 + qm * frames as f64) / 60.0 / 1000.0,
            "added_delay_ms_mean": em, "added_delay_ms_max": pct(&mut extra, 1.0)}})
        );
    }
}

/// AEC3 through the safe crate's standalone APM: the engine owns the reference (its own output).
/// Variants: channels, a pure tone added to the far end (like Chrome's 880 Hz), echo delay.
fn aec_offline() {
    for (ch, tone, delay) in [
        (1usize, false, 1440usize),
        (2, false, 1440),
        (2, false, 480),
        (2, false, 0),
        (2, true, 1440),
        (2, true, 0),
    ] {
        let mut apm = AudioProcessingModule::new(true, false, true, false);
        let (mut seed, mut lp, mut fph, mut nph) = (1u32, 0f32, 0f32, 0f32);
        let mut hist = vec![0f32; delay + F10];
        let (mut in_e, mut out_e, mut tone_in, mut tone_out, mut first_s, mut apm_us) =
            (0f64, 0f64, 0f64, 0f64, 0f32, 0f64);
        for i in 0..1000 {
            let sec = i / 100;
            let doubletalk = (6..8).contains(&sec);
            let mut far = vec![0i16; F10 * ch];
            hist.drain(..F10);
            for f in far.chunks_mut(ch) {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let w = (seed >> 9) as f32 / (1 << 23) as f32 * 2.0 - 1.0;
                lp += 0.3 * (w - lp); // speech-ish band-limited noise
                let mut v = lp * 0.5;
                if tone {
                    v = v * 0.2 + fph.sin() * 0.3;
                    fph = (fph + TAU * 880.0 / SR as f32) % TAU;
                }
                hist.push(v);
                f.fill((v * 32767.0) as i16);
            }
            let t = Instant::now();
            apm.process_reverse_stream(&mut far, SR as i32, ch as i32)
                .unwrap();
            let mic_start = Instant::now();
            let mut mic = vec![0i16; F10 * ch];
            for (j, f) in mic.chunks_mut(ch).enumerate() {
                let near = if doubletalk { nph.sin() * 0.1 } else { 0.0 };
                nph = (nph + TAU * 1000.0 / SR as f32) % TAU;
                f.fill(((hist[j] * 0.5 + near) * 32767.0) as i16);
            }
            let mic_build = mic_start.elapsed();
            let before = mic.clone();
            apm.process_stream(&mut mic, SR as i32, ch as i32).unwrap();
            apm_us += (t.elapsed() - mic_build).as_secs_f64() * 1e6;
            let (bi, bo) = (rms(&before) as f64, rms(&mic) as f64);
            if sec == 0 {
                first_s += (bi / bo.max(1e-9)) as f32 / 100.0;
            }
            if (3..6).contains(&sec) {
                in_e += bi * bi;
                out_e += bo * bo;
            }
            if doubletalk && sec == 7 {
                tone_in += goertzel(&before, ch, 1000.0) as f64;
                tone_out += goertzel(&mic, ch, 1000.0) as f64;
            }
        }
        println!(
            "{}",
            json!({"aec_offline": {"channels": ch, "far_has_880_tone": tone, "echo_delay_ms": delay / 48,
            "echo_drop_db_first_second": db(first_s), "erle_db_3_to_6s": 10.0 * (in_e / out_e.max(1e-12)).log10(),
            "near_tone_kept_db": db((tone_out / tone_in) as f32), "apm_us_per_10ms": apm_us / 1000.0}})
        );
    }
}

async fn call(a: Vec<String>) {
    let secs: u64 = arg(&a, "--secs").map_or(20, |s| s.parse().unwrap());
    let block: usize = arg(&a, "--block").map_or(128, |s| s.parse().unwrap());
    let (echo, src_aec, own_apm) = (flag(&a, "--echo"), flag(&a, "--src-aec"), flag(&a, "--apm"));
    let factory = make_factory(&a);
    let pc = factory
        .create_peer_connection(RtcConfiguration::default())
        .unwrap();
    let opts = AudioSourceOptions {
        echo_cancellation: src_aec,
        noise_suppression: false,
        auto_gain_control: false,
    };
    let source = NativeAudioSource::new(opts, SR, CH as u32, 0);
    let track = factory.create_audio_track("pf-send", source.clone());
    let sender = pc
        .add_track(MediaStreamTrack::Audio(track), &["pf"])
        .unwrap();

    let (ttx, mut trx) = tokio::sync::mpsc::unbounded_channel::<TrackEvent>();
    pc.on_track(Some(Box::new(move |e| drop(ttx.send(e)))));
    let (gtx, mut grx) = tokio::sync::mpsc::unbounded_channel();
    pc.on_ice_gathering_state_change(Some(Box::new(move |s| {
        if s == IceGatheringState::Complete {
            let _ = gtx.send(());
        }
    })));
    pc.on_connection_state_change(Some(Box::new(|s| eprintln!("rust: connection {s:?}"))));

    // Our own signalling: one JSON line in (Chrome's offer), one out (our answer).
    let (ltx, mut lrx) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        for l in std::io::stdin().lock().lines().map_while(Result::ok) {
            drop(ltx.send(l));
        }
    });
    let offer: serde_json::Value = serde_json::from_str(&lrx.recv().await.unwrap()).unwrap();
    let offer = munge(offer["sdp"].as_str().unwrap());
    pc.set_remote_description(SessionDescription::parse(&offer, SdpType::Offer).unwrap())
        .await
        .unwrap();
    let ans = pc.create_answer(AnswerOptions::default()).await.unwrap();
    let ans = SessionDescription::parse(&munge(&ans.to_string()), SdpType::Answer).unwrap();
    pc.set_local_description(ans).await.unwrap();
    drop(tokio::time::timeout(Duration::from_secs(3), grx.recv()).await);
    let local = pc.current_local_description().unwrap().to_string();
    println!("{}", json!({ "answer": local }));
    let mut p = sender.parameters();
    if let Some(e) = p.encodings.first_mut() {
        e.max_bitrate = Some(510_000);
    }
    if let Err(e) = sender.set_parameters(p) {
        eprintln!("rust: set_parameters {e:?}");
    }

    let ev = trx.recv().await.unwrap();
    let MediaStreamTrack::Audio(rtrack) = ev.track else {
        panic!("not audio")
    };
    set_min_delay(&a, &ev.receiver);
    let mut stream = NativeAudioStream::new(rtrack, SR as i32, CH as i32);
    let stop = Arc::new(AtomicBool::new(false));

    // Sending: a simulated `block`-frame audio callback, re-blocked to 10 ms on a call thread.
    let send_stats = (!echo).then(|| spawn_sender(source.clone(), block, stop.clone()));

    let start = Instant::now();
    let mut apm = own_apm.then(|| AudioProcessingModule::new(true, false, true, false));
    let mut acc: Vec<i16> = Vec::with_capacity(SR as usize * CH);
    let mut tick = Instant::now();
    let mut frames = 0u32;
    while start.elapsed() < Duration::from_secs(secs) {
        let Ok(Some(f)) = tokio::time::timeout(Duration::from_millis(500), stream.next()).await
        else {
            continue;
        };
        frames += 1;
        acc.extend_from_slice(&f.data);
        if echo {
            // Send what we "played" straight back at -6 dB: a worst-case acoustic echo.
            let mut far = f.data.to_vec();
            let mut mic: Vec<i16> = far.iter().map(|&s| s / 2).collect();
            if let Some(apm) = apm.as_mut() {
                apm.process_reverse_stream(&mut far, SR as i32, CH as i32)
                    .unwrap();
                apm.process_stream(&mut mic, SR as i32, CH as i32).unwrap();
            }
            let fr = AudioFrame {
                data: Cow::Borrowed(&mic),
                sample_rate: SR,
                num_channels: CH as u32,
                samples_per_channel: (mic.len() / CH) as u32,
            };
            source.capture_frame(&fr).await.unwrap();
        }
        if tick.elapsed() >= Duration::from_secs(1) {
            tick = Instant::now();
            let st = inbound(&pc).await;
            println!(
                "{}",
                json!({"rust_rx": {"t": start.elapsed().as_secs(), "frames": frames, "frame_len": f.data.len(),
                "rms_db": db(rms(&acc)), "tone880_db": db(goertzel(&acc, CH, 880.0)), "stats": st}})
            );
            acc.clear();
            frames = 0;
        }
    }
    stop.store(true, Ordering::Relaxed);
    if let Some(h) = send_stats {
        println!("{}", json!({ "rust_send": h.join().unwrap() }));
    }
    std::process::exit(0); // skip libwebrtc teardown: this is a throwaway
}

async fn inbound(pc: &PeerConnection) -> serde_json::Value {
    let Ok(stats) = pc.get_stats().await else {
        return json!(null);
    };
    for s in stats {
        if let RtcStats::InboundRtp(i) = s {
            if i.stream.kind != "audio" {
                continue;
            }
            let n = i.inbound.jitter_buffer_emitted_count.max(1) as f64;
            return json!({"jb_delay_ms": i.inbound.jitter_buffer_delay / n * 1000.0,
                "jb_target_ms": i.inbound.jitter_buffer_target_delay / n * 1000.0,
                "jb_min_ms": i.inbound.jitter_buffer_minimum_delay / n * 1000.0,
                "concealed": i.inbound.concealed_samples, "received": i.inbound.total_samples_received,
                "bytes": i.inbound.bytes_received});
        }
    }
    json!(null)
}

fn spawn_sender(
    source: NativeAudioSource,
    block: usize,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<serde_json::Value> {
    let (mut prod, mut cons) = rtrb::RingBuffer::<f32>::new(F10 * CH * 8);
    let stop2 = stop.clone();
    let call = std::thread::spawn(move || {
        let mut out = vec![0i16; F10 * CH];
        let mut cost = Vec::with_capacity(10_000);
        while !stop2.load(Ordering::Relaxed) {
            std::thread::park_timeout(Duration::from_millis(20));
            while pop10(&mut cons, &mut out) {
                let fr = AudioFrame {
                    data: Cow::Borrowed(&out),
                    sample_rate: SR,
                    num_channels: CH as u32,
                    samples_per_channel: F10 as u32,
                };
                let t = Instant::now();
                // Direct mode completes synchronously (the future is ready at once).
                futures::executor::block_on(source.capture_frame(&fr)).unwrap();
                cost.push(t.elapsed().as_secs_f64() * 1e6);
            }
        }
        cost
    });
    let call_thread = call.thread().clone();
    std::thread::spawn(move || {
        let period = Duration::from_secs_f64(block as f64 / SR as f64);
        let mut buf = vec![0f32; block * CH];
        let (mut phase, mut next, mut push, mut drops) =
            (0f32, Instant::now(), Vec::with_capacity(100_000), 0u32);
        while !stop.load(Ordering::Relaxed) {
            next += period;
            if let Some(d) = next.checked_duration_since(Instant::now()) {
                std::thread::sleep(d);
            }
            // --- what the engine's audio callback would do ---
            sine(&mut buf, &mut phase, 440.0, 0.5);
            let t = Instant::now();
            if !rt_push(&mut prod, &buf) {
                drops += 1;
            }
            if prod.buffer().capacity() - prod.slots() >= F10 * CH {
                call_thread.unpark();
            }
            push.push(t.elapsed().as_nanos() as f64);
            // ---
        }
        let mut cost = call.join().unwrap();
        let n = push.len();
        json!({"block": block, "callbacks": n, "ring_full_drops": drops,
            "rt_push_unpark_ns_mean": push.iter().sum::<f64>() / n as f64, "rt_push_unpark_ns_p999": pct(&mut push, 0.999),
            "capture_frame_us_mean": cost.iter().sum::<f64>() / cost.len().max(1) as f64,
            "capture_frame_us_p99": pct(&mut cost, 0.99), "capture_frame_us_max": pct(&mut cost, 1.0), "frames_sent": cost.len()})
    })
}

#[cfg(not(feature = "patched"))]
fn make_factory(a: &[String]) -> PeerConnectionFactory {
    assert!(
        arg(a, "--trials").is_none(),
        "--trials needs --features patched"
    );
    PeerConnectionFactory::with_options(flag(a, "--zero-playout"), false)
}

#[cfg(feature = "patched")]
fn make_factory(a: &[String]) -> PeerConnectionFactory {
    if let Some(t) = arg(a, "--trials") {
        webrtc_sys::peer_connection_factory::ffi::set_field_trials(&t);
    }
    PeerConnectionFactory::with_options(flag(a, "--zero-playout"), false)
}

#[cfg(not(feature = "patched"))]
fn set_min_delay(a: &[String], _r: &RtpReceiver) {
    assert!(
        arg(a, "--min-delay-ms").is_none(),
        "--min-delay-ms needs --features patched"
    );
}

#[cfg(feature = "patched")]
fn set_min_delay(a: &[String], r: &RtpReceiver) {
    if let Some(ms) = arg(a, "--min-delay-ms") {
        r.set_jitter_buffer_minimum_delay(Some(ms.parse::<f64>().unwrap() / 1000.0));
    }
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("bench") => bench(),
        Some("aec") => aec_offline(),
        Some("call") => call(a).await,
        Some("caps") => {
            let f = make_factory(&a);
            let c = f.get_rtp_sender_capabilities(MediaType::Audio);
            let names: Vec<String> = c.codecs.iter().map(|c| format!("{}/{}", c.mime_type, c.clock_rate.unwrap_or(0))).collect();
            println!("{}", json!({ "audio_send_codecs": names }));
            std::process::exit(0);
        }
        _ => eprintln!("usage: m0a-calls bench | aec | caps [--trials S] | call [--secs N] [--block 64|128|256] [--echo [--apm|--src-aec]] [--zero-playout] [--min-delay-ms N] [--trials S]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn munge_sets_every_opus_param_once() {
        let sdp = "v=0\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10;useinbandfec=0\r\na=ptime:20\r\n";
        let m = munge(sdp);
        assert!(m.contains("a=fmtp:111 minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1;maxaveragebitrate=510000;cbr=1\r\na=ptime:10\r\n"));
        assert_eq!(m.matches("a=ptime").count(), 1);
    }

    #[test]
    fn reblock_128_gives_whole_10ms_frames_in_order() {
        let (mut p, mut c) = rtrb::RingBuffer::<f32>::new(F10 * CH * 4);
        let mut out = vec![0i16; F10 * CH];
        let (mut n, mut got) = (0f32, 0);
        for _ in 0..15 {
            let block: Vec<f32> = (0..128 * CH)
                .map(|_| {
                    n += 1.0;
                    n / 1e5
                })
                .collect();
            assert!(rt_push(&mut p, &block));
            while pop10(&mut c, &mut out) {
                assert_eq!(out[0], ((got * F10 * CH + 1) as f32 / 1e5 * 32767.0) as i16);
                got += 1;
            }
        }
        assert_eq!(got, 15 * 128 / F10); // 1920 frames -> 4 whole 10 ms frames
    }
}

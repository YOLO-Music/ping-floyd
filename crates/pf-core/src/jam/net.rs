//! The jam room's file transfers over HTTP (native; the web's are the browser's): a download into the cache, an upload
//! to the room or to its Google Drive (today's `fetchBlob`, `upload` and `drive-upload.ts`), and the peak file of each
//! file that lands (jam-next.md §2.5). Blocking: the app runs each on a thread of its own and gives the answer back.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use serde_json::Value;
use ureq::Agent;
use ureq::http::Response;

use super::files::{peak_file, peaks};
use super::idle;
use super::rules::DRIVE_MAX;
use super::state::{JamCmd, JamEvent};

/// How long an upload may move nothing: its answer too, once the last byte is in (Google finishing a big file).
const UPLOAD_IDLE: Duration = Duration::from_secs(180);

/// Google's resumable upload takes pieces of a multiple of 256 KiB: 5 MiB, as today's.
const PIECE: u64 = 5 << 20;

/// How far one transfer is, written by its thread and read by the screen that started it (ADR-026's own feed for a
/// fast value): no lock, no view model.
#[derive(Debug)]
pub struct Progress(AtomicU32);

impl Default for Progress {
    fn default() -> Self {
        Self(AtomicU32::new(f32::NAN.to_bits()))
    }
}

impl Progress {
    fn set(&self, got: u64, total: u64) {
        if total > 0 {
            #[allow(clippy::cast_precision_loss)] // a progress bar
            let p = (got as f32 / total as f32).min(1.0);
            self.0.store(p.to_bits(), Ordering::Relaxed);
        }
    }

    /// 0–1; none: not known (yet).
    pub fn get(&self) -> Option<f32> {
        Some(f32::from_bits(self.0.load(Ordering::Relaxed))).filter(|p| !p.is_nan())
    }
}

/// `idle`: the most one socket read or write may wait, so a stalled transfer's thread ends then too, not only its
/// watcher ([`idle::watch`] gives up on the same limit).
fn agent(redirects: u32, idle: Duration) -> Agent {
    Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_per_read(Some(idle))
        .timeout_per_write(Some(idle))
        .timeout_global(None) // a slow transfer that still moves goes on: the idle limits end a stalled one
        .http_status_as_error(false) // a refusal carries the room's {error}
        .max_redirects(redirects)
        .build()
        .into()
}

/// Runs a transfer the core asked for (`JamEvent::Fetch` or `Upload`) and gives its answer; `None` for any other event.
/// `dir` is the jam folder, where the peak file of what landed goes.
pub fn answer(e: JamEvent, dir: &Path, progress: &Arc<Progress>) -> Option<JamCmd> {
    match e {
        JamEvent::Fetch { file, part, to, url } => {
            let got = fetch_idle(&url, &part, &to, idle::IDLE, progress);
            let ok = got.is_ok();
            if ok {
                write_peaks(&to, dir, &file.blob);
            }
            if let Err(why) = got {
                return Some(JamCmd::FetchFailed { blob: file.blob, why });
            }
            Some(JamCmd::Fetched { blob: file.blob, ok })
        }
        JamEvent::Upload {
            out, drive, path, url, ..
        } => {
            let p = path.clone();
            let progress = Arc::clone(progress);
            let result = idle::watch(UPLOAD_IDLE, move || match drive {
                Some(session) => drive_put(&session, &p, &progress),
                None => post(&url, &p, &progress),
            });
            // the blob it lands as (a Drive file's id: a move's cached file is renamed to it)
            if let Ok(id) = &result {
                write_peaks(&path, dir, id);
            }
            Some(JamCmd::Uploaded { out, result })
        }
        _ => None,
    }
}

/// The JSON's `key` text, if any.
fn text_of(res: &mut Response<ureq::Body>, key: &str) -> Option<String> {
    let body = res.body_mut().read_to_string().ok()?;
    serde_json::from_str::<Value>(&body)
        .ok()?
        .get(key)?
        .as_str()
        .map(str::to_owned)
}

/// GET `url` into `part`, then renamed to `to`; a failure leaves neither. Gives up when nothing arrives for
/// [`idle::IDLE`].
pub fn fetch(url: &str, part: &Path, to: &Path) -> Result<(), String> {
    fetch_idle(url, part, to, idle::IDLE, &Arc::default())
}

fn fetch_idle(url: &str, part: &Path, to: &Path, quiet: Duration, progress: &Arc<Progress>) -> Result<(), String> {
    let (u, p, t) = (url.to_owned(), part.to_owned(), to.to_owned());
    let progress = Arc::clone(progress);
    let r = idle::watch(quiet, move || fetch_now(&u, &p, &t, quiet, &progress));
    if r.is_err() {
        let _ = fs::remove_file(part); // a stalled read may still be blocked: its half-file goes now
    }
    r
}

fn fetch_now(url: &str, part: &Path, to: &Path, quiet: Duration, progress: &Progress) -> Result<(), String> {
    let mut res = agent(10, quiet).get(url).call().map_err(|e| match e {
        ureq::Error::Timeout(_) => idle::STALLED.to_owned(), // the socket's own idle limit, the same words
        e => e.to_string(),
    })?;
    if !res.status().is_success() {
        return Err(text_of(&mut res, "error").unwrap_or_else(|| format!("download failed ({})", res.status())));
    }
    let got = part
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| File::create(part))
        .and_then(|mut f| {
            // the room's file is never past the Drive's cap
            let total = res.body().content_length().unwrap_or(0);
            let mut at = 0u64;
            let mut tick = |n: usize| {
                at += n as u64;
                progress.set(at, total);
            };
            io::copy(
                &mut Counting(res.body_mut().with_config().limit(DRIVE_MAX as u64).reader(), &mut tick),
                &mut f,
            )?;
            f.sync_all()
        })
        .and_then(|()| fs::rename(part, to));
    got.map_err(|e| {
        let _ = fs::remove_file(part);
        let ureq_timeout = e
            .get_ref()
            .and_then(|i| i.downcast_ref::<ureq::Error>())
            .is_some_and(|u| matches!(u, ureq::Error::Timeout(_)));
        if e.kind() == io::ErrorKind::TimedOut || ureq_timeout {
            idle::STALLED.to_owned()
        } else {
            e.to_string()
        }
    })
}

/// GET `url` whole into memory, up to `max` bytes (a stored chat file the player takes).
pub fn fetch_bytes(url: &str, max: u64) -> Result<Vec<u8>, String> {
    let mut res = agent(10, idle::IDLE).get(url).call().map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(text_of(&mut res, "error").unwrap_or_else(|| format!("download failed ({})", res.status())));
    }
    res.body_mut()
        .with_config()
        .limit(max)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

/// POST the file's bytes to the room (a bare body: no Content-Type), its blob or the room's words.
fn post(url: &str, path: &Path, progress: &Arc<Progress>) -> Result<String, String> {
    let f = File::open(path).map_err(|e| format!("The file can't be read: {e}"))?;
    let len = f.metadata().map_err(|e| format!("The file can't be read: {e}"))?.len();
    progress.set(0, len);
    post_blob(url, f, len, |n| progress.set(n, len))
}

/// POST `len` bytes read from `body` to the room's `jam/<ticket>` (a chat file's: the room posts its message when they
/// land), calling `progress(bytes sent so far)` as they go; the room's blob, or its words.
/// Gives up with [`idle::STALLED`] when nothing moves for 180 s (its own thread; ureq's own timeouts end that one).
pub fn post_reader(
    url: &str,
    body: impl Read + Send + 'static,
    len: u64,
    progress: impl FnMut(u64) + Send + 'static,
) -> Result<String, String> {
    let url = url.to_owned();
    idle::watch(UPLOAD_IDLE, move || post_blob(&url, body, len, progress))
}

/// [`post_reader`] on this thread (already watched, or a test).
fn post_blob(url: &str, body: impl Read, len: u64, progress: impl FnMut(u64)) -> Result<String, String> {
    let (status, v) = send_body(url, body, len, progress)?;
    match v.get("blob").and_then(Value::as_str) {
        Some(blob) if status.is_success() => Ok(blob.to_owned()),
        _ => Err(refusal(status, &v)),
    }
}

/// POST a file to the room to keep in its Drive (`jam/file/<message id>?key=`): the room streams it on to Google, and
/// answers ok or its words.
pub fn keep_reader(url: &str, body: impl Read + Send + 'static, len: u64) -> Result<(), String> {
    let url = url.to_owned();
    let (status, v) = idle::watch(UPLOAD_IDLE, move || send_body(&url, body, len, |_| {}))?;
    if status.is_success() {
        Ok(())
    } else {
        Err(refusal(status, &v))
    }
}

/// A retry's Google Drive session expired (`JamState` then asks a new ticket).
pub const SESSION_GONE: &str = "The Google Drive upload expired: it starts again.";

/// What a post says when the room never answered.
pub const NO_ROOM: &str = "Couldn't reach the room.";

fn refusal(status: ureq::http::StatusCode, v: &Value) -> String {
    v.get("error")
        .and_then(Value::as_str)
        .map_or_else(|| format!("The upload failed ({}).", status.as_u16()), str::to_owned)
}

fn send_body(
    url: &str,
    body: impl Read,
    len: u64,
    mut progress: impl FnMut(u64),
) -> Result<(ureq::http::StatusCode, Value), String> {
    let mut sent = 0u64;
    let mut body = Counting(body, &mut |n| {
        sent += n as u64;
        progress(sent);
    });
    let mut res = agent(0, UPLOAD_IDLE)
        .post(url)
        .header("Content-Length", len.to_string())
        .send(ureq::SendBody::from_reader(&mut body))
        .map_err(|_| NO_ROOM.to_owned())?;
    let status = res.status();
    let text = res.body_mut().read_to_string().unwrap_or_default();
    Ok((status, serde_json::from_str::<Value>(&text).unwrap_or_default()))
}

/// A reader that says how much each read gave.
struct Counting<'a, R>(R, &'a mut dyn FnMut(usize));

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if idle::given_up() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, idle::STALLED));
        }
        let n = self.0.read(buf)?;
        idle::beat(); // a watched transfer's sign of life
        (self.1)(n);
        Ok(n)
    }
}

/// PUT the file to the room's Google Drive session, [`PIECE`] at a time (each answered 308 with how much Google has,
/// the last with the file's metadata): the Drive file's id. It asks Google first how much the session has (a
/// retry's session: the last try may have sent some, or all of it), so a retry resumes rather than starts a file.
fn drive_put(session: &str, path: &Path, progress: &Progress) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("The file can't be read: {e}"))?;
    let total = f.metadata().map_err(|e| e.to_string())?.len();
    let agent = agent(0, UPLOAD_IDLE); // a 308 here means "more to send", never a redirect
    let mut buf = vec![0u8; PIECE.min(total) as usize];
    let mut at = 0u64;
    let mut ask = true;
    // each round sends at least one byte more than Google had, so this many rounds is plenty
    for _ in 0..=total / PIECE * 2 + 5 {
        let n = if ask { 0 } else { PIECE.min(total - at) as usize };
        f.seek(SeekFrom::Start(at))
            .and_then(|_| f.read_exact(&mut buf[..n]))
            .map_err(|e| format!("The file can't be read: {e}"))?;
        let range = if ask || total == 0 {
            format!("bytes */{total}") // Google's "how much do you have?"
        } else {
            format!("bytes {at}-{}/{total}", at + n as u64 - 1)
        };
        ask = false;
        let mut sent = at;
        let mut res = agent
            .put(session)
            .header("Content-Range", &range)
            .header("Content-Length", n.to_string())
            .send(ureq::SendBody::from_reader(&mut Counting(
                idle::Beating(&buf[..n]),
                &mut |k| {
                    sent += k as u64;
                    progress.set(sent, total);
                },
            )))
            .map_err(|_| "Couldn't reach Google Drive.".to_owned())?;
        if res.status().as_u16() == 308 {
            let has = res
                .headers()
                .get("Range")
                .and_then(|v| v.to_str().ok())
                .and_then(|r| r.strip_prefix("bytes=0-"))
                .and_then(|n| n.parse::<u64>().ok());
            at = has.map_or(0, |h| h + 1);
            if at >= total {
                return Err("Google Drive has the whole file but gave no id.".into());
            }
            continue;
        }
        let status = res.status();
        if matches!(status.as_u16(), 404 | 410) {
            return Err(SESSION_GONE.into()); // the kept session is dead: the next try asks the room for a new one
        }
        return match text_of(&mut res, "id") {
            Some(id) if status.is_success() => Ok(id),
            _ => Err(format!("Google Drive refused the upload ({}).", status.as_u16())),
        };
    }
    Err("Google Drive kept asking for the file again.".into())
}

/// A file's whole audio, read from disk a packet at a time (the compressed file is never in memory too).
fn decode_file(from: &Path) -> Option<pf_files::Decoded> {
    let mut d = pf_files::Decoded {
        samples: Vec::new(),
        rate: 0,
        channels: 0,
    };
    pf_files::decode_chunks(from, |rate, channels, s| {
        (d.rate, d.channels) = (rate, channels);
        d.samples.extend_from_slice(s);
        Ok(())
    })
    .ok()?;
    (d.rate != 0 && d.channels != 0).then_some(d)
}

/// Writes `blob`'s peak file from its audio at `from`, once (one there already is kept). A file that doesn't decode
/// gets none: its region draws without a waveform.
pub fn write_peaks(from: &Path, dir: &Path, blob: &str) {
    let Some(out) = peak_file(dir, blob) else { return };
    if out.exists() {
        return;
    }
    let Some(d) = decode_file(from) else { return };
    let bytes: Vec<u8> = peaks(&d).into_iter().map(i8::cast_unsigned).collect();
    // written aside, then renamed: the view never reads half a file
    let tmp = out.with_extension("pk.part");
    let wrote = out
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&tmp, bytes))
        .and_then(|()| fs::rename(&tmp, &out));
    if wrote.is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

/// Peak files for the cached files that have none (cached before #1064 wrote them): once at launch, off the UI thread.
// shortcut: a cached file that doesn't decode is tried again at every launch; remember it if a big one makes that slow.
pub fn sweep_peaks(dir: &Path) {
    for e in fs::read_dir(dir.join("cache")).into_iter().flatten().flatten() {
        let path = e.path();
        let (Some(blob), Some(ext)) = (
            path.file_stem().and_then(|s| s.to_str()),
            path.extension().and_then(|x| x.to_str()),
        ) else {
            continue;
        };
        if ext != "part" {
            write_peaks(&path, dir, blob); // a download under way is `<blob>.<ext>.part`: left alone
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::jam::pass::FileRef;
    use pf_files::{Depth, wav_bytes};
    use std::io::Write;
    use std::net::TcpListener;

    /// A one-shot HTTP server: answers the first request with `status` and `body`, and gives back what it got.
    fn serve(status: &str, headers: &str, body: Vec<u8>) -> (String, std::thread::JoinHandle<Vec<u8>>) {
        let (url, t) = serve_all(vec![(status, headers, body)]);
        (url, std::thread::spawn(move || t.join().unwrap().remove(0)))
    }

    /// [`serve`] for several requests in turn, each on its own connection.
    fn serve_all(answers: Vec<(&str, &str, Vec<u8>)>) -> (String, std::thread::JoinHandle<Vec<Vec<u8>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let answers: Vec<_> = answers
            .into_iter()
            .map(|(s, h, b)| (s.to_owned(), h.to_owned(), b))
            .collect();
        let t = std::thread::spawn(move || {
            answers
                .into_iter()
                .map(|(status, headers, body)| answer_one(&l, &status, &headers, &body))
                .collect()
        });
        (url, t)
    }

    fn answer_one(l: &TcpListener, status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        {
            let (mut s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
            let mut got = Vec::new();
            let mut b = [0u8; 8192];
            // the head, then as much body as its Content-Length says
            while let Ok(n) = s.read(&mut b) {
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&b[..n]);
                let text = String::from_utf8_lossy(&got).to_lowercase();
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if got.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{headers}Connection: close\r\n\r\n",
                body.len()
            );
            s.write_all(head.as_bytes()).and_then(|()| s.write_all(body)).unwrap();
            got
        }
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("pf-jam-net-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn the_sweep_makes_peaks_for_cached_files_that_have_none() {
        let dir = folder("sweep");
        fs::create_dir_all(dir.join("cache")).unwrap();
        let wav = wav_bytes(&[vec![0.6f32; 1024]], Depth::Int16, 48_000, &mut || 0.0).unwrap();
        fs::write(dir.join("cache/old1.wav"), &wav).unwrap();
        fs::write(dir.join("cache/half.wav.part"), &wav).unwrap();
        fs::write(dir.join("cache/junk.wav"), b"not audio").unwrap();
        sweep_peaks(&dir);
        assert!(dir.join("peaks/old1.pk").exists());
        assert!(!dir.join("peaks/half.pk").exists() && !dir.join("peaks/junk.pk").exists());
        sweep_peaks(&dir.join("nothing")); // no cache yet: nothing to do
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_fetch_lands_in_the_cache_with_its_peaks() {
        let dir = folder("fetch");
        let wav = wav_bytes(&[vec![0.6f32; 1024]], Depth::Int16, 48_000, &mut || 0.0).unwrap();
        let (url, t) = serve("200 OK", "", wav.clone());
        let (part, to) = (dir.join("cache/b1.wav.part"), dir.join("cache/b1.wav"));
        let file = FileRef {
            blob: "b1".into(),
            ext: Some("wav".into()),
            by: None,
            start: 0.0,
            drive: false,
        };
        let url = format!("{url}/room/x/jam/blob/b1?key=k");
        let cmd = answer(
            JamEvent::Fetch {
                file,
                part: part.clone(),
                to: to.clone(),
                url,
            },
            &dir,
            &Arc::default(),
        );
        assert_eq!(
            cmd,
            Some(JamCmd::Fetched {
                blob: "b1".into(),
                ok: true
            })
        );
        assert!(String::from_utf8_lossy(&t.join().unwrap()).starts_with("GET /room/x/jam/blob/b1?key=k "));
        assert_eq!(fs::read(&to).unwrap(), wav);
        assert!(!part.exists());
        // 1024 samples at 0.6: four blocks of (76, 76)
        assert_eq!(fs::read(dir.join("peaks/b1.pk")).unwrap(), [76u8; 8]);

        // a refusal leaves nothing behind
        let (url, t) = serve("403 Forbidden", "", br#"{"error":"Join the room first."}"#.to_vec());
        let file = FileRef {
            blob: "b2".into(),
            ext: None,
            by: None,
            start: 0.0,
            drive: false,
        };
        let (part, to) = (dir.join("cache/b2.wav.part"), dir.join("cache/b2.wav"));
        let cmd = answer(
            JamEvent::Fetch {
                file,
                part: part.clone(),
                to: to.clone(),
                url,
            },
            &dir,
            &Arc::default(),
        );
        t.join().unwrap();
        assert_eq!(
            cmd,
            Some(JamCmd::FetchFailed {
                blob: "b2".into(),
                why: "Join the room first.".into()
            })
        );
        assert!(!part.exists() && !to.exists() && !dir.join("peaks/b2.pk").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_upload_posts_the_bytes_and_says_the_blob_or_the_rooms_words() {
        let dir = folder("post");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.wav");
        let wav = wav_bytes(&[vec![-1.0f32; 300]], Depth::Int16, 48_000, &mut || 0.0).unwrap();
        fs::write(&path, &wav).unwrap();
        let up = |url: String| JamEvent::Upload {
            out: 7,
            ticket: "tk".into(),
            drive: None,
            path: path.clone(),
            size: wav.len() as u64,
            url,
        };
        let (url, t) = serve("200 OK", "", br#"{"blob":"B9"}"#.to_vec());
        let cmd = answer(up(format!("{url}/room/x/jam/tk")), &dir, &Arc::default());
        assert_eq!(
            cmd,
            Some(JamCmd::Uploaded {
                out: 7,
                result: Ok("B9".into())
            })
        );
        let got = t.join().unwrap();
        assert!(String::from_utf8_lossy(&got).starts_with("POST /room/x/jam/tk "));
        assert!(got.ends_with(&wav), "the file's bytes as the body");
        assert_eq!(
            fs::read(dir.join("peaks/B9.pk")).unwrap(),
            [129u8, 129, 129, 129],
            "two blocks of −127"
        );

        let (url, t) = serve(
            "400 Bad Request",
            "",
            br#"{"error":"The room is full (200 MB)."}"#.to_vec(),
        );
        let cmd = answer(up(url), &dir, &Arc::default());
        t.join().unwrap();
        let err = Err("The room is full (200 MB).".into());
        assert_eq!(cmd, Some(JamCmd::Uploaded { out: 7, result: err }));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stalled_download_gives_up_and_leaves_no_file() {
        use std::io::Write;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/jam/x", l.local_addr().unwrap());
        let t = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut b = [0u8; 1024];
            let _ = c.read(&mut b);
            c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nabc")
                .unwrap();
            std::thread::sleep(Duration::from_secs(3)); // then nothing
        });
        let dir = folder("stall");
        let (part, to) = (dir.join("x.part"), dir.join("x"));
        let at = std::time::Instant::now();
        let r = fetch_idle(&url, &part, &to, Duration::from_millis(400), &Arc::default());
        assert_eq!(r, Err(idle::STALLED.to_owned()));
        assert!(at.elapsed() < Duration::from_secs(2));
        assert!(!part.exists() && !to.exists());
        let _ = t.join();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]

    fn a_streamed_post_reports_progress_and_sets_the_length() {
        let (url, t) = serve("200 OK", "", br#"{"blob":"B1"}"#.to_vec());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let data = vec![7u8; 100_000];
        let s = seen.clone();
        let r = post_reader(
            &format!("{url}/room/x/jam/tk"),
            io::Cursor::new(data.clone()),
            data.len() as u64,
            move |n| s.lock().unwrap().push(n),
        );
        assert_eq!(r, Ok("B1".into()));
        assert_eq!(seen.lock().unwrap().last(), Some(&100_000));
        let got = t.join().unwrap();
        assert!(
            String::from_utf8_lossy(&got[..200])
                .to_lowercase()
                .contains("content-length: 100000")
        );
        assert!(got.ends_with(&data));
    }

    #[test]
    fn a_drive_upload_puts_the_file_and_says_its_id() {
        let dir = folder("drive");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.flac");
        fs::write(&path, b"not audio").unwrap();
        // the session has 4 bytes from a try before: only the rest go
        let (session, t) = serve_all(vec![
            ("308 Resume Incomplete", "Range: bytes=0-3\r\n", vec![]),
            ("200 OK", "", br#"{"id":"drive_1"}"#.to_vec()),
        ]);
        let e = JamEvent::Upload {
            out: 3,
            ticket: "tk".into(),
            drive: Some(session),
            path,
            size: 9,
            url: "http://unused".into(),
        };
        assert_eq!(
            answer(e, &dir, &Arc::default()),
            Some(JamCmd::Uploaded {
                out: 3,
                result: Ok("drive_1".into())
            })
        );
        let got: Vec<String> = t
            .join()
            .unwrap()
            .iter()
            .map(|g| String::from_utf8_lossy(g).to_lowercase())
            .collect();
        assert!(
            got[0].starts_with("put / ") && got[0].contains("content-range: bytes */9"),
            "asks first: {}",
            got[0]
        );
        assert!(
            got[1].contains("content-range: bytes 4-8/9") && got[1].ends_with("audio"),
            "{}",
            got[1]
        );
        assert!(!dir.join("peaks/drive_1.pk").exists(), "not audio: no peaks");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dead_drive_session_says_so() {
        let dir = folder("gone");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.flac");
        fs::write(&path, b"audio").unwrap();
        let (session, _t) = serve("404 Not Found", "", vec![]);
        assert_eq!(
            drive_put(&session, &path, &Progress::default()),
            Err(SESSION_GONE.into())
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

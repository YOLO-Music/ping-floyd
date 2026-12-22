//! HTTP for jam audio on the relay's one port: `POST …/jam/<ticket>` (an upload) and `GET …/jam/blob/<id>?key=` (a
//! download). The audio is files in the `jam` folder beside chat.json, named by blob id.
use axum::{
    body::Body,
    extract::Request,
    http::{HeaderValue, Method, StatusCode, header},
    response::Response,
};
use futures_util::StreamExt;
use pf_proto::UploadAnswer;
use tokio::{io::AsyncWriteExt, sync::oneshot};

use crate::{
    room::Room,
    rules::jam::{JAM_CHUNK, audio_ok},
    server::{Event, Shared},
    store::{MARK, PART},
};

pub use crate::room::{HttpEvent, TicketAnswer};

pub fn on_event(room: &mut Room, e: HttpEvent) {
    room.http_event(e);
}

/// The longest an upload may go without a byte.
const IDLE: std::time::Duration = std::time::Duration::from_secs(60);
/// The slowest upload waited for, bytes a second: 50 MB in under two hours.
const SLOWEST: u64 = 8 * 1024;

/// The longest an upload of `size` bytes may take: a trickle must not hold its place in the room for ever.
pub(crate) fn upload_time(size: f64) -> std::time::Duration {
    IDLE + std::time::Duration::from_secs(size as u64 / SLOWEST)
}

fn id_at_end(path: &str, prefix: &str) -> Option<String> {
    let tail = path.rsplit_once(prefix)?.1;
    ((1..=40).contains(&tail.len())
        && tail
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'))
    .then(|| tail.to_string())
}

fn reply(status: u16, answer: &UploadAnswer) -> Response {
    let body = serde_json::to_string(answer).unwrap_or_else(|_| "{}".into());
    let mut r = Response::new(Body::from(body));
    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    r.headers_mut()
        .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*")); // the desktop app's page is a file
    r.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    r
}
fn no(status: u16, error: &str) -> Response {
    reply(
        status,
        &UploadAnswer {
            blob: None,
            error: Some(error.into()),
        },
    )
}

/// An upload under way: if its request is dropped or fails before landing, the room is told so a retry asks a new ticket.
struct Pending {
    tx: tokio::sync::mpsc::UnboundedSender<Event>,
    ticket: String,
    file: Option<std::path::PathBuf>, // its partial audio, gone with it
    armed: bool,
}
impl Drop for Pending {
    fn drop(&mut self) {
        if self.armed {
            if let Some(f) = &self.file {
                let _ = std::fs::remove_file(f); // a cut-off upload leaves no orphan
            }
            let _ = self.tx.send(Event::Http(HttpEvent::Failed {
                ticket: std::mem::take(&mut self.ticket),
            }));
        }
    }
}

async fn ask<T>(shared: &Shared, make: impl FnOnce(oneshot::Sender<T>) -> HttpEvent) -> Option<T> {
    let (tx, rx) = oneshot::channel();
    shared.tx.send(Event::Http(make(tx))).ok()?;
    rx.await.ok()
}

pub async fn handle(req: Request, shared: Shared) -> Response {
    let path = req.uri().path().to_string();
    if req.method() == Method::GET
        && let Some(blob) = id_at_end(&path, "/jam/blob/")
    {
        let key = req
            .uri()
            .query()
            .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("key=")))
            .unwrap_or("")
            .to_string();
        if key.is_empty()
            || !ask(&shared, |reply| HttpEvent::Key { key, reply })
                .await
                .unwrap_or(false)
        {
            return no(403, "Join the room first.");
        }
        let Ok(file) = tokio::fs::File::open(shared.jam_dir.join(&blob)).await else {
            return no(404, "That recording is gone.");
        };
        // streamed from disk (files up to 50 MB, several friends at once): never whole in memory
        let mut r = Response::new(Body::from_stream(tokio_util::io::ReaderStream::new(file)));
        let h = r.headers_mut();
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        ); // blob ids are never reused
        if let Ok(v) = HeaderValue::from_str(&format!("\"{blob}\"")) {
            h.insert(header::ETAG, v);
        }
        return r;
    }
    let Some(ticket) = id_at_end(&path, "/jam/").filter(|_| req.method() == Method::POST) else {
        return no(404, "Not found.");
    };
    let (up, generation) = match ask(&shared, |reply| HttpEvent::Ticket {
        ticket: ticket.clone(),
        reply,
    })
    .await
    {
        Some(Ok(TicketAnswer::Fresh(up, generation))) => (up, generation),
        // a retry of an upload whose answer was lost (#1078): its blob, never a second copy
        Some(Ok(TicketAnswer::Landed(blob))) => {
            return reply(
                200,
                &UploadAnswer {
                    blob: Some(blob),
                    error: None,
                },
            );
        }
        Some(Err((s, e))) => return no(s, &e),
        None => return no(500, "Couldn't save the recording on the host."),
    };
    let mut pending = Pending {
        tx: shared.tx.clone(),
        ticket: ticket.clone(),
        file: None,
        armed: true,
    };
    let size = up.get("size").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
    let announced = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<f64>().ok());
    if announced.is_some_and(|n| n > size) {
        return no(413, "Bigger than announced.");
    }
    let ext = up
        .get("ext")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    let blob = uuid::Uuid::new_v4().to_string(); // never reused
    let file = shared.jam_dir.join(&blob);
    let part = shared.jam_dir.join(format!("{blob}{PART}"));
    pending.file = Some(part.clone());
    let mut outcome = tokio::time::timeout(upload_time(size), receive(req, &part, size, &ext))
        .await
        .unwrap_or_else(|_| Err((408, "The upload took too long.".into())));
    // marked before it takes its own name: a crash before the save then leaves it removable (store::drop_orphans)
    if outcome.is_ok()
        && let Err(e) = async {
            tokio::fs::write(shared.jam_dir.join(format!("{blob}{MARK}")), []).await?;
            tokio::fs::rename(&part, &file).await
        }
        .await
    {
        // deleting the room takes the folder, and the part in it
        outcome = Err(match e.kind() {
            std::io::ErrorKind::NotFound => (410, "The room was deleted.".into()),
            _ => (500, "Couldn't save the recording on the host.".into()),
        });
    }
    if let Err((s, e)) = outcome {
        let _ = tokio::fs::remove_file(&part).await;
        return no(s, &e);
    }
    pending.armed = false; // the room settles the ticket from here
    match ask(&shared, |reply| HttpEvent::Landed {
        ticket,
        up,
        blob: blob.clone(),
        generation,
        reply,
    })
    .await
    {
        Some(Ok(())) => reply(
            200,
            &UploadAnswer {
                blob: Some(blob),
                error: None,
            },
        ),
        Some(Err((s, e))) => {
            let _ = tokio::fs::remove_file(&file).await;
            no(s, &e)
        }
        None => {
            let _ = tokio::fs::remove_file(&file).await;
            no(500, "Couldn't save the recording on the host.")
        }
    }
}

/// Streams the body to `file`, checking it is exactly `size` bytes of `ext` audio.
async fn receive(req: Request, file: &std::path::Path, size: f64, ext: &str) -> Result<(), (u16, String)> {
    let io = |_| (500, "Couldn't save the recording on the host.".to_string());
    if let Some(dir) = file.parent() {
        tokio::fs::create_dir_all(dir).await.map_err(io)?;
    }
    let mut out = tokio::fs::File::create(file).await.map_err(io)?;
    let mut got = 0f64;
    let mut first: Vec<u8> = Vec::new(); // its first 1 MB (as the room server's first row): audioOk
    let mut body = req.into_body().into_data_stream();
    // a stalled body (a sleeping phone, a half-open socket) must not hold its ticket "on its way" for ever
    while let Ok(Some(chunk)) = tokio::time::timeout(IDLE, body.next()).await {
        let Ok(chunk) = chunk else {
            return Err((400, "The upload was cut short, or not the size announced.".into()));
        };
        if first.len() < JAM_CHUNK {
            let take = (JAM_CHUNK - first.len()).min(chunk.len());
            first.extend_from_slice(&chunk[..take]);
        }
        got += chunk.len() as f64;
        if got > size {
            return Err((413, "Bigger than announced.".into()));
        }
        out.write_all(&chunk).await.map_err(io)?;
    }
    out.flush().await.map_err(io)?;
    if (got - size).abs() > f64::EPSILON {
        return Err((400, "The upload was cut short, or not the size announced.".into()));
    }
    if !audio_ok(ext, &first, size > first.len() as f64, false) {
        return Err((415, format!("That file isn't {ext} audio.")));
    }
    Ok(())
}

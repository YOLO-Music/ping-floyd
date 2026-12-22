//! Files in chat (#998, chat.md "Files in chat", today's files.ts): the paperclip, a drop on the chat and a paste
//! into the message box send a file; the chat shows it as a card (icon, name, size, a status line, Download on
//! others'), or a picture's caption under its preview. Friends download it straight from the sender (`crate::files`),
//! into a file the user picks. An audio file's card has a player, which decodes it; a video file's plays in its card
//! (`clip`, #1304).
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, ClipboardEntry, ClipboardItem, Context, ExternalPaths, InteractiveElement,
    IntoElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, WeakEntity, div,
    prelude::FluentBuilder as _, rgb,
};
use pf_core::chat::files::{self as rules, GIF_AS_IS, PREVIEW_MAX, PREVIEW_STEPS, fit};
use pf_core::{Command, FileVm, MessageVm};
use pf_engine::{Kind, Sound};
use pf_rtc::transfer::FILE_MAX;
use pf_rtc::{Data, Dest, FileInput, Shared};

use super::{Shell, pal};
use crate::files::{FilesView, Status, safe_name};
use crate::widgets::button::icon_btn;

#[path = "clip.rs"]
mod clip;

/// A friend's audio file is fetched into memory for the player up to this (today's `PLAY_MAX`).
const PLAY_MAX: u64 = 200_000_000;
/// The player plays files up to this long: decoded, a minute is about 23 MB, and longer ones are downloaded instead.
const PLAY_SECS: u32 = 20 * 60;
/// A picture over this isn't decoded for its preview (a big photo is hundreds of MB decoded); it goes as a file.
const PREVIEW_READ_MAX: u64 = 50 << 20;

/// The most the room's Drive keeps of one chat file (rules.ts `FILE_KEEP_MAX`: the request Cloudflare's free plan takes).
const KEEP_MAX: u64 = 100_000_000;

/// A file on its way to the room's storage (files.ts `storeFile`): its card says how far.
struct Upload {
    id: String,
    name: String,
    /// The room it's for.
    room: Option<String>,
    /// Percent sent, once the bytes are going.
    pct: Option<u8>,
    /// Kept for the case the room says no: the message goes peer to peer instead.
    fallback: Command,
    data: Data,
}

/// What the cards draw, shared with the chat's rows.
#[derive(Clone, Default)]
pub(super) struct Cards {
    /// Each download's progress, by file id.
    status: BTreeMap<String, Status>,
    /// Ours, shared this run (an older copy's are gone: ids are per run).
    mine: HashSet<String>,
    /// A card's own word (they left, the player's).
    notes: HashMap<String, String>,
    /// The audio file playing (or paused): its id, where it is and its length in frames, paused.
    playing: Option<(String, usize, usize, bool)>,
    /// The room is a room server: its files are stored (a chip says "In the room" or "Direct").
    room_files: bool,
    /// The room's Google Drive is linked: our own files may be kept there.
    drive_linked: bool,
    /// The video file playing in its card.
    clip: Option<clip::ClipCard>,
    /// Ours that may be kept in the Drive (up to [`KEEP_MAX`]).
    keepable: HashSet<String>,
}

/// The files' state on the shell.
#[derive(Default)]
pub(super) struct FilesUi {
    view: Option<FilesView>,
    pub(super) cards: Rc<Cards>,
    /// Ours by id, for our own player.
    data: HashMap<String, Data>,
    /// Fetched for the player, not saved: decoded once they arrive.
    to_play: HashSet<String>,
    /// The last friend's file fetched for the player: played again without asking them (they may have left).
    last: Option<(String, Vec<u8>)>,
    /// The playing file's sound on the engine's voices.
    sound: Option<(String, Sound)>,
    /// The video file playing in its card.
    clip: Option<clip::Clip>,
    /// Counts clip starts: a load a later one overtook is dropped.
    clip_gen: u64,
    /// The video file loading for its card (a second Play waits for it).
    clip_loading: Option<String>,
    /// Files going to the room's storage, in the order asked.
    uploads: Vec<Upload>,
}

impl Shell {
    /// Wires the files in (`None`: no transfers, as in tests).
    pub(super) fn start_files(&mut self, view: Option<FilesView>, cx: &mut Context<Self>) {
        let Some(view) = view else { return };
        let mut status = view.status.clone();
        cx.spawn(async move |this, cx| {
            while status.changed().await.is_ok() {
                let s = status.borrow_and_update().clone();
                if this.update(cx, |sh, cx| sh.files_changed(s, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.files_ui.view = Some(view);
    }

    fn files_changed(&mut self, status: BTreeMap<String, Status>, cx: &mut Context<Self>) {
        for (id, s) in &status {
            match s {
                // only a fetch that brought bytes ends the wait: an older Fetched in the map may come round again
                Status::Fetched => {
                    let bytes = self.files_ui.view.as_ref().and_then(|v| {
                        let mut held = v.fetched.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        held.remove(id)
                    });
                    if let Some(bytes) = bytes
                        && self.files_ui.to_play.remove(id)
                    {
                        self.files_ui.last = Some((id.clone(), bytes.clone()));
                        self.decode_for_player(id.clone(), bytes, cx);
                    }
                }
                Status::Failed(_) => drop(self.files_ui.to_play.remove(id)),
                _ => {}
            }
        }
        Rc::make_mut(&mut self.files_ui.cards).status = status;
        cx.notify();
    }

    /// The room says whether it stores files and has a Drive.
    pub(super) fn files_room(&mut self, v: &pf_core::RoomVm) {
        let c = &self.files_ui.cards;
        if c.room_files != v.file_max.is_some() || c.drive_linked != v.drive_linked {
            let c = Rc::make_mut(&mut self.files_ui.cards);
            (c.room_files, c.drive_linked) = (v.file_max.is_some(), v.drive_linked);
        }
    }

    /// What is uploading, for the line above the message box: each file's name and how far.
    pub(super) fn upload_lines(&self) -> Vec<String> {
        self.files_ui
            .uploads
            .iter()
            .map(|u| match u.pct {
                Some(p) => format!("Uploading {} {p}%", u.name),
                None => format!("Uploading {}", u.name),
            })
            .collect()
    }

    /// The room's answer to a file asked to be stored: its ticket (the bytes go over HTTP, the room then posts the
    /// message) or its refusal (a notice says why, and the message goes peer to peer instead).
    pub(super) fn file_ticket(&mut self, id: &str, answer: Result<String, String>, cx: &mut Context<Self>) {
        let Some(i) = self.files_ui.uploads.iter().position(|u| u.id == id) else {
            return;
        };
        match answer {
            Err(why) => self.upload_failed(id, &why, cx),
            Ok(url) => {
                let data = self.files_ui.uploads[i].data.clone();
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Result<u8, String>>();
                std::thread::spawn(move || {
                    let (body, len): (Box<dyn std::io::Read + Send>, u64) = match data {
                        Data::Path(p) => match std::fs::File::open(&p).and_then(|f| f.metadata().map(|m| (f, m.len())))
                        {
                            Ok((f, n)) => (Box::new(f), n),
                            Err(e) => return drop(tx.send(Err(format!("The file can't be read: {e}")))),
                        },
                        Data::Bytes(b) => (Box::new(Cursor::new(b.clone())), b.len() as u64),
                    };
                    let mut last = 0;
                    let steps = tx.clone();
                    let done = pf_core::jam::net::post_reader(&url, body, len, move |sent| {
                        let pct = (sent.saturating_mul(100) / len.max(1)).min(100) as u8;
                        if pct != last {
                            last = pct;
                            let _ = steps.send(Ok(pct));
                        }
                    });
                    // 101: done (its message comes from the room)
                    let _ = tx.send(done.map(|_| 101));
                });
                let id = id.to_owned();
                cx.spawn(async move |this, cx| {
                    while let Some(step) = rx.recv().await {
                        let go = this.update(cx, |s, cx| s.upload_step(&id, step, cx));
                        if !matches!(go, Ok(true)) {
                            break;
                        }
                    }
                })
                .detach();
            }
        }
    }

    /// One step of an upload; false once it ended.
    fn upload_step(&mut self, id: &str, step: Result<u8, String>, cx: &mut Context<Self>) -> bool {
        match step {
            Ok(101) => {
                self.files_ui.uploads.retain(|u| u.id != id);
                cx.notify();
                false
            }
            Ok(p) => {
                if let Some(u) = self.files_ui.uploads.iter_mut().find(|u| u.id == id) {
                    u.pct = Some(p);
                }
                cx.notify();
                true
            }
            Err(why) => {
                self.upload_failed(id, &why, cx);
                false
            }
        }
    }

    fn upload_failed(&mut self, id: &str, why: &str, cx: &mut Context<Self>) {
        let Some(i) = self.files_ui.uploads.iter().position(|u| u.id == id) else {
            return;
        };
        let u = self.files_ui.uploads.remove(i);
        // every byte went but no answer came: the room may have it and posted its message, so no second copy goes
        if u.pct == Some(100) && why == pf_core::jam::net::NO_ROOM {
            self.notice = Some(format!(
                "{} may not have reached the room: check the chat, then send it again.",
                u.name
            ));
            return cx.notify();
        }
        if u.room != self.current_url {
            self.notice = Some(format!("{} wasn't sent: you left its room. {why}", u.name));
            return cx.notify();
        }
        self.notice = Some(format!(
            "{} is shared straight from you instead, while you're in the room. {why}",
            u.name
        ));
        self.send_command(u.fallback);
        cx.notify();
    }

    fn note(&mut self, id: &str, text: impl Into<String>, cx: &mut Context<Self>) {
        Rc::make_mut(&mut self.files_ui.cards)
            .notes
            .insert(id.to_owned(), text.into());
        cx.notify();
    }

    /// The paperclip: pick files to send.
    pub(super) fn pick_files(cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Send".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                this.update(cx, |s, cx| s.share_paths(&paths, cx)).ok();
            }
        })
        .detach();
    }

    /// Files dropped on the chat or pasted: each sent (not while a dialog is open: a picture dropped on the profile
    /// is never posted).
    pub(super) fn share_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        for p in paths {
            let Ok(meta) = std::fs::metadata(p) else { continue };
            if !meta.is_file() {
                continue;
            }
            let name = p
                .file_name()
                .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
            self.share(&name, meta.len(), Data::Path(p.clone()), cx);
        }
    }

    /// A paste with no text into the message box: a screenshot or copied picture, or copied files.
    pub(super) fn paste_files(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) {
        // Windows puts a copied picture file's path and its picture together: the file, once
        let paths = item
            .entries()
            .iter()
            .any(|e| matches!(e, ClipboardEntry::ExternalPaths(_)));
        for e in item.entries() {
            match e {
                ClipboardEntry::Image(_) if paths => {}
                // Windows' Print Screen: a bitmap tens of MB and with no preview; as a PNG it's a screenshot like any
                ClipboardEntry::Image(img) if img.format == gpui::ImageFormat::BMP => {
                    let bmp = img.bytes.clone();
                    let png = cx.background_spawn(async move { as_png(&bmp).unwrap_or(bmp) });
                    cx.spawn(async move |this, cx| {
                        let b: Arc<[u8]> = png.await.into();
                        this.update(cx, |s, cx| s.share("image.png", b.len() as u64, Data::Bytes(b), cx))
                            .ok();
                    })
                    .detach();
                }
                ClipboardEntry::Image(img) => {
                    let ext = img
                        .format
                        .mime_type()
                        .rsplit('/')
                        .next()
                        .unwrap_or("png")
                        .replace("svg+xml", "svg");
                    let bytes: Arc<[u8]> = img.bytes.clone().into();
                    self.share(&format!("image.{ext}"), bytes.len() as u64, Data::Bytes(bytes), cx);
                }
                ClipboardEntry::ExternalPaths(p) => self.share_paths(p.paths(), cx),
                ClipboardEntry::String(_) => {}
            }
        }
    }

    /// Shares a file in the open channel: its preview first, off the UI thread, then the message.
    #[allow(clippy::too_many_lines)] // one story: preview, then stored or direct
    fn share(&mut self, name: &str, size: u64, data: Data, cx: &mut Context<Self>) {
        let name = pf_proto::un_bidi(name);
        let dm = self.dm_here();
        if dm.is_none() && self.dm_open().is_some() {
            self.notice = Some("A file in a direct message goes only while you're both in this room.".into());
            return cx.notify();
        }
        if dm.is_none() && size > FILE_MAX {
            self.notice = Some(format!("{name} is over 1 GB, too big to send here."));
            return cx.notify();
        }
        let channel = self.chat.channels.get(self.channel).map(|c| c.name.clone());
        let picture = is_picture(&name) && size <= PREVIEW_READ_MAX;
        let read = data.clone();
        let preview = cx.background_spawn(async move {
            if !picture {
                return None;
            }
            let bytes = match read {
                Data::Path(p) => std::fs::read(p).ok()?,
                Data::Bytes(b) => b.to_vec(),
            };
            preview_of(&bytes)
        });
        cx.spawn(async move |this, cx| {
            let preview = preview.await;
            this.update(cx, |s, cx| {
                if let Some(to) = dm {
                    // a DM is never stored and has no file to download: only a GIF small enough to go whole
                    if let Some((src, w, h)) = preview.filter(|(src, ..)| src.starts_with("data:image/gif")) {
                        s.send_command(Command::SendDm {
                            to,
                            text: format!("📎 {name} ({})", rules::file_size(size)),
                            image: Some(src),
                            w: Some(w),
                            h: Some(h),
                        });
                    } else {
                        s.notice = Some(
                            "Only a GIF under 75 KB goes in a direct message: other files go in a text channel.".into(),
                        );
                        cx.notify();
                    }
                    return;
                }
                let Some(channel) = channel else { return };
                let id = rules::new_id();
                let shared = Shared {
                    name: name.clone(),
                    size,
                    kind: kind_of(&name).into(),
                    data: data.clone(),
                };
                if let Some(v) = &s.files_ui.view {
                    let _ = v.inputs.send(FileInput::Share {
                        id: id.clone(),
                        file: shared,
                    });
                }
                s.files_ui.data.insert(id.clone(), data.clone());
                Rc::make_mut(&mut s.files_ui.cards).mine.insert(id.clone());
                let text = rules::message(&name, size, &id);
                if size <= KEEP_MAX {
                    Rc::make_mut(&mut s.files_ui.cards).keepable.insert(id.clone());
                }
                let direct = match &preview {
                    Some((image, w, h)) => Command::SendImage {
                        channel: channel.clone(),
                        text: text.clone(),
                        image: image.clone(),
                        w: Some(*w),
                        h: Some(*h),
                    },
                    None => Command::SendChat {
                        channel: channel.clone(),
                        text: text.clone(),
                        reply: None,
                    },
                };
                // a room server stores files up to its limit; a bigger one, or a host (no limit), goes peer to peer
                match s.room.file_max {
                    Some(max) if size <= u64::from(max) => {
                        let (image, w, h) = preview.map_or((None, None, None), |(i, w, h)| (Some(i), Some(w), Some(h)));
                        s.files_ui.uploads.push(Upload {
                            id: id.clone(),
                            name: name.clone(),
                            room: s.current_url.clone(),
                            pct: None,
                            fallback: direct,
                            data,
                        });
                        s.send_command(Command::StoreFile {
                            id,
                            channel,
                            size,
                            text,
                            image,
                            w,
                            h,
                        });
                    }
                    max => {
                        if let Some(max) = max {
                            s.notice = Some(format!(
                                "{name} is over {}, so the room doesn't keep it: it's shared straight from you while you're in the room.",
                                rules::file_size(u64::from(max))
                            ));
                        }
                        s.send_command(direct);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Download: into a file the user picks (Downloads by default), straight from its sender while they're here.
    fn download(&mut self, from: Option<pf_proto::MemberId>, f: &FileVm, cx: &mut Context<Self>) {
        let from = from.filter(|id| self.people.members.iter().any(|p| p.id == *id && !p.ghost));
        // a stored file comes from the room; a kept one too once its sender has gone (files.ts `downloadFile`)
        if let Some(url) = f.url.clone().filter(|_| f.stored.is_some() || from.is_none()) {
            return self.download_room(url, f, cx);
        }
        let Some(from) = from else {
            return self.note(&f.id, "They left: ask them to send it again", cx);
        };
        Rc::make_mut(&mut self.files_ui.cards).notes.remove(&f.id);
        let at = cx.prompt_for_new_path(&crate::jam_export::downloads(), Some(&safe_name(&f.name)));
        let (id, name) = (f.id.clone(), f.name.clone());
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = at.await {
                this.update(cx, |s, _| {
                    if let Some(v) = &s.files_ui.view {
                        let to = Dest::Disk(path);
                        let _ = v.inputs.send(FileInput::Download { id, from, name, to });
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Download from the room's storage (or its Drive) into a file the user picks.
    #[allow(clippy::unused_self)] // a method like its siblings
    fn download_room(&mut self, url: String, f: &FileVm, cx: &mut Context<Self>) {
        let at = cx.prompt_for_new_path(&crate::jam_export::downloads(), Some(&safe_name(&f.name)));
        let id = f.id.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = at.await else { return };
            this.update(cx, |s, cx| s.note(&id, "Downloading from the room…", cx))
                .ok();
            let (tx, rx) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                let mut part = path.clone().into_os_string();
                part.push(".part");
                let _ = tx.send(pf_core::jam::net::fetch(&url, std::path::Path::new(&part), &path));
            });
            let done = rx.await.unwrap_or_else(|_| Err("The download stopped".into()));
            this.update(cx, |s, cx| match done {
                Ok(()) => s.note(&id, "Downloaded", cx),
                Err(why) => s.note(&id, format!("{}. Try again", why.trim_end_matches('.')), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Keep: our file goes to the room, which passes it on to its Google Drive; the room's update then draws the card
    /// kept, and friends download it from there once we've left (files.ts `keepButton`; no progress, as today).
    fn keep(&mut self, f: &FileVm, cx: &mut Context<Self>) {
        let (Some(url), Some(data)) = (f.keep_url.clone(), self.files_ui.data.get(&f.id).cloned()) else {
            return self.note(&f.id, "No longer shared", cx);
        };
        if self
            .files_ui
            .cards
            .notes
            .get(&f.id)
            .is_some_and(|n| n.starts_with("Keeping"))
        {
            return; // already on its way
        }
        self.note(&f.id, "Keeping it in the room's Drive…", cx);
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let sent = match data {
                Data::Path(p) => std::fs::File::open(&p).and_then(|f| {
                    f.metadata()
                        .map(|m| (m.len(), Box::new(f) as Box<dyn std::io::Read + Send>))
                }),
                Data::Bytes(b) => Ok((
                    b.len() as u64,
                    Box::new(Cursor::new(b)) as Box<dyn std::io::Read + Send>,
                )),
            };
            let _ = tx.send(match sent {
                Ok((len, body)) => pf_core::jam::net::keep_reader(&url, body, len),
                Err(e) => Err(format!("The file can't be read: {e}")),
            });
        });
        let id = f.id.clone();
        cx.spawn(async move |this, cx| {
            let done = rx
                .await
                .unwrap_or_else(|_| Err("Couldn't reach the room. Try again".into()));
            this.update(cx, |s, cx| match done {
                // the room's update says it is kept
                Ok(()) => {
                    Rc::make_mut(&mut s.files_ui.cards).notes.remove(&id);
                    cx.notify();
                }
                Err(why) => s.note(&id, why, cx),
            })
            .ok();
        })
        .detach();
    }

    /// The player's Play: pauses or plays on the one playing; else ours from its data, a friend's fetched into memory
    /// first, decoded, then played (one file at a time).
    fn play(&mut self, from: Option<pf_proto::MemberId>, f: &FileVm, cx: &mut Context<Self>) {
        if let (Some((id, sound)), Some(out)) = (&self.files_ui.sound, self.voice_ui.cue_out.clone())
            && *id == f.id
        {
            let sound = *sound;
            let paused = out.state(sound).is_some_and(|p| p.paused);
            if paused {
                self.stop_players(Some(Kind::File), cx); // one at a time with riffs and board previews
            }
            out.pause(sound, !paused);
            return self.player_tick(cx);
        }
        if self.files_ui.cards.clip.as_ref().is_some_and(|c| c.id == f.id) {
            return self.clip_toggle(cx);
        }
        if self.files_ui.clip_loading.as_deref() == Some(f.id.as_str()) {
            return;
        }
        // our own video plays straight from its file
        if clip::plays_here(&f.name)
            && let Some(Data::Path(p)) = self.files_ui.data.get(&f.id)
        {
            return self.start_clip(f.id.clone(), p.clone(), None, cx);
        }
        let fetching = matches!(
            self.files_ui.cards.status.get(&f.id),
            Some(Status::Connecting | Status::Progress(_))
        );
        if fetching || self.files_ui.to_play.contains(&f.id) {
            return;
        }
        if let Some((id, bytes)) = &self.files_ui.last
            && *id == f.id
        {
            return self.decode_for_player(id.clone(), bytes.clone(), cx);
        }
        if let Some(data) = self.files_ui.data.get(&f.id).cloned() {
            let read = cx.background_spawn(async move {
                let size = match &data {
                    Data::Path(p) => std::fs::metadata(p).map_err(|_| "No longer shared")?.len(),
                    Data::Bytes(b) => b.len() as u64,
                };
                if size > PLAY_MAX {
                    return Err("Too big to play here: download it");
                }
                match data {
                    Data::Path(p) => std::fs::read(p).map_err(|_| "No longer shared"),
                    Data::Bytes(b) => Ok(b.to_vec()),
                }
            });
            let id = f.id.clone();
            cx.spawn(async move |this, cx| {
                let bytes = read.await;
                this.update(cx, |s, cx| match bytes {
                    Ok(b) => s.decode_for_player(id, b, cx),
                    Err(why) => s.note(&id, why, cx),
                })
                .ok();
            })
            .detach();
            return self.note(&f.id, "Loading…", cx);
        }
        let from = from.filter(|id| self.people.members.iter().any(|p| p.id == *id && !p.ghost));
        if let Some(url) = f.url.clone().filter(|_| f.stored.is_some() || from.is_none()) {
            let got = cx.background_spawn(async move { pf_core::jam::net::fetch_bytes(&url, PLAY_MAX) });
            let id = f.id.clone();
            cx.spawn(async move |this, cx| {
                let got = got.await;
                this.update(cx, |s, cx| match got {
                    Ok(b) => {
                        s.files_ui.last = Some((id.clone(), b.clone()));
                        s.decode_for_player(id, b, cx);
                    }
                    Err(why) => s.note(&id, format!("{}. Try again", why.trim_end_matches('.')), cx),
                })
                .ok();
            })
            .detach();
            return self.note(&f.id, "Loading…", cx);
        }
        let Some(from) = from else {
            return self.note(&f.id, "They left: ask them to send it again", cx);
        };
        Rc::make_mut(&mut self.files_ui.cards).notes.remove(&f.id);
        self.files_ui.to_play.insert(f.id.clone());
        if let Some(v) = &self.files_ui.view {
            let (id, name) = (f.id.clone(), f.name.clone());
            let _ = v.inputs.send(FileInput::Download {
                id,
                from,
                name,
                to: Dest::Memory(PLAY_MAX),
            });
        }
    }

    fn decode_for_player(&mut self, id: String, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let name = self
            .chat
            .channels
            .iter()
            .flat_map(|c| &c.messages)
            .find_map(|m| m.file.as_ref().filter(|f| f.id == id))
            .map_or_else(String::new, |f| f.name.clone());
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        let video = clip::plays_here(&name);
        if video {
            // the OS decoder reads a file: the fetched bytes go to one of ours, deleted when the clip stops
            let safe: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
            let n = self.files_ui.clip_gen + 1; // each start its own copy: a stopped one deletes only its own
            let temp = std::env::temp_dir().join(format!("pf-clip-{safe}-{n}.{}", ext.as_deref().unwrap_or("mp4")));
            let (t, written) = (
                temp.clone(),
                cx.background_spawn(async move { std::fs::write(&temp, bytes) }),
            );
            cx.spawn(async move |this, cx| {
                let written = written.await;
                this.update(cx, |s, cx| match written {
                    Ok(()) => s.start_clip(id, t.clone(), Some(t), cx),
                    Err(_) => s.note(&id, "This file can't be played here: download it", cx),
                })
                .ok();
            })
            .detach();
            return;
        }
        let Some(out) = self.voice_ui.cue_out.clone() else {
            return self.note(&id, "Nothing to play it on", cx);
        };
        self.stop_players(None, cx); // one at a time with riffs and board previews
        // decoded and handed to the voices (which copy it) off the UI thread; nothing is kept after it ends
        let started = cx.background_spawn(async move {
            let ch = pf_files::decode_48k_max(bytes, ext.as_deref(), PLAY_SECS)?;
            Ok::<_, pf_files::Error>((ch.first().map_or(0, Vec::len), out.play(Kind::File, &ch)))
        });
        cx.spawn(async move |this, cx| {
            let started = started.await;
            this.update(cx, |s, cx| match started {
                Ok((frames, Some(sound))) => {
                    s.stop_players(Some(Kind::File), cx); // one started while this decoded
                    s.start_playing(id, frames, sound, cx);
                }
                Ok((_, None)) => s.note(&id, "Other sounds are playing: try again", cx),
                Err(e) => s.note(&id, format!("This file doesn't play here: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Shows a sound playing on the engine's voices (no engine, as in tests: nothing plays), stopping the one before.
    fn start_playing(&mut self, id: String, frames: usize, sound: Sound, cx: &mut Context<Self>) {
        self.stop_file_sound();
        self.stop_clip(cx);
        Rc::make_mut(&mut self.files_ui.cards).notes.remove(&id);
        self.files_ui.sound = Some((id.clone(), sound));
        Rc::make_mut(&mut self.files_ui.cards).playing = Some((id, 0, frames, false));
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                let going = this.update(cx, |s, cx| {
                    s.player_tick(cx);
                    s.files_ui.sound.as_ref().is_some_and(|(_, x)| *x == sound)
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Pauses the video, if one is up; false when there is none.
    pub(super) fn pause_clip(&mut self, cx: &mut Context<Self>) -> bool {
        if self.files_ui.clip.is_none() {
            return false;
        }
        self.clip_pause(true, cx);
        true
    }

    /// Stops the audio file playing (one file plays at a time).
    fn stop_file_sound(&mut self) {
        if let (Some((_, before)), Some(out)) = (self.files_ui.sound.take(), &self.voice_ui.cue_out) {
            out.stop(before);
        }
        if self.files_ui.cards.playing.is_some() {
            Rc::make_mut(&mut self.files_ui.cards).playing = None;
        }
    }

    /// The player's place and pause from the voices; it ended (or Leave stopped it): back to Play.
    fn player_tick(&mut self, cx: &mut Context<Self>) {
        let Some((id, sound)) = self.files_ui.sound.clone() else {
            return;
        };
        let state = self.voice_ui.cue_out.as_ref().and_then(|o| o.state(sound));
        let cards = Rc::make_mut(&mut self.files_ui.cards);
        match (state, &mut cards.playing) {
            (Some(st), Some((pid, at, _, paused))) if *pid == id => (*at, *paused) = (st.at, st.paused),
            _ => {
                self.files_ui.sound = None;
                cards.playing = None;
            }
        }
        cx.notify();
    }

    /// ← and → on the player: 5 s back or on.
    fn player_seek(&mut self, id: &str, secs: f64, cx: &mut Context<Self>) {
        let (Some((pid, sound)), Some(out)) = (&self.files_ui.sound, &self.voice_ui.cue_out) else {
            return;
        };
        if pid != id {
            return;
        }
        if let Some(st) = out.state(*sound) {
            let to = (st.at as f64 + secs * 48_000.0).max(0.0) as usize;
            out.seek(*sound, to);
        }
        self.player_tick(cx);
    }

    /// The outline while files are dragged over the chat, and where they go.
    pub(super) fn drop_target(el: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        let link = pal().link;
        el.drag_over::<ExternalPaths>(move |s, _, _, _| s.border_2().border_color(rgb(link)))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, _, cx| s.share_paths(paths.paths(), cx)))
    }
}

/// `m:ss` (or `h:mm:ss`).
fn length(secs: f64) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The player's place: `0:12 / 0:42`, and whether it's paused (frames at 48 kHz).
fn player_text(at: usize, frames: usize, paused: bool) -> String {
    let at = format!(
        "{} / {}",
        length(at as f64 / 48_000.0),
        length(frames as f64 / 48_000.0)
    );
    if paused { format!("{at} · paused") } else { at }
}

/// A picture by its name: these get a preview.
/// A pasted bitmap as a PNG.
fn as_png(bmp: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory_with_format(bmp, image::ImageFormat::Bmp).ok()?;
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}

fn is_picture(name: &str) -> bool {
    kind_of(name).starts_with("image/")
}

/// A MIME type by extension, for the sender's `{type}` line (a browser's `File.type`); empty when unknown.
fn kind_of(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg" | "oga" | "opus") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        Some("aif" | "aiff") => "audio/aiff",
        Some("mp4" | "m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("txt") => "text/plain",
        _ => "",
    }
}

/// A picture's preview for the chat message (files.ts `previewOf`): a GIF small enough goes as itself, so it
/// animates; else a JPEG of up to 800 px under the room's 100 KB, transparency over the chat's colour. With its size
/// as drawn (≤ 800 px). `None`: not a picture this can read (HEIC), or it never fits.
#[must_use]
pub(super) fn preview_of(bytes: &[u8]) -> Option<(String, u32, u32)> {
    use base64::Engine as _;
    use image::ImageDecoder as _;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    if reader.format() == Some(image::ImageFormat::Gif) && bytes.len() < GIF_AS_IS {
        let (w, h) = reader.into_dimensions().ok()?;
        let (w, h) = fit(w, h, 800);
        return Some((format!("data:image/gif;base64,{}", b64(bytes)), w, h));
    }
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);
    for (max, q) in PREVIEW_STEPS {
        let (w, h) = fit(img.width(), img.height(), max);
        let small = img
            .resize_exact(w, h, image::imageops::FilterType::Triangle)
            .into_rgba8();
        // JPEG has no transparency: over the chat's dark grey, as today
        let bg = [0x2b_u32, 0x2d, 0x31];
        let rgb = image::RgbImage::from_fn(w, h, |x, y| {
            let p = small.get_pixel(x, y).0;
            let a = u32::from(p[3]);
            image::Rgb(std::array::from_fn(|i| {
                ((u32::from(p[i]) * a + bg[i] * (255 - a)) / 255) as u8
            }))
        });
        let mut out = Cursor::new(Vec::new());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q)
            .encode_image(&rgb)
            .ok()?;
        let url = format!("data:image/jpeg;base64,{}", b64(&out.into_inner()));
        if url.len() <= PREVIEW_MAX {
            return Some((url, w, h));
        }
    }
    None
}

/// A file's card under its message (files.ts `fileCard`): its icon, name and size, a status line, and Download on
/// others' (friends fetch it from you). A picture with a preview: the preview is the attachment and this its caption,
/// without the icon. Names come from other people: text only.
#[allow(clippy::too_many_lines)] // one card
pub(super) fn file_card(
    m: &MessageVm,
    f: &FileVm,
    cards: &Cards,
    this: &WeakEntity<Shell>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> AnyElement {
    let p = pal();
    let pic = m.image.is_some();
    let audio = rules::is_audio(&f.name);
    let video = rules::is_video(&f.name);
    let plays = clip::plays_here(&f.name);
    let shown = cards.clip.as_ref().filter(|c| c.id == f.id);
    let playing = cards.playing.as_ref().filter(|(id, ..)| *id == f.id);
    let status = playing
        .map(|(_, at, frames, paused)| player_text(*at, *frames, *paused))
        .or_else(|| shown.filter(|c| c.paused).map(|_| "Paused".to_string()))
        .or_else(|| cards.notes.get(&f.id).cloned())
        .or_else(|| cards.status.get(&f.id).map(status_text))
        .unwrap_or_else(|| {
            if f.drive.is_some() {
                "Kept in the room's Drive".into()
            } else if m.mine && f.stored.is_none() && cards.mine.contains(&f.id) {
                "Stays available while you're in the room".into()
            } else {
                String::new()
            }
        });
    // on a room server: stored, or (too big, the room was full) straight from its sender, and the card says which
    let chip = if f.stored.is_some() {
        Some((
            "In the room",
            "Stored in the room for 30 days (pinned: until unpinned): anyone here can download it.",
        ))
    } else if cards.room_files && f.drive.is_none() {
        Some((
            "Direct",
            "Not stored in the room: it downloads straight from its sender while they're in the room.",
        ))
    } else {
        None
    };
    let tip = if f.stored.is_some() {
        format!(
            "Stored in the room: it downloads from there, whether {} here or not.",
            if m.mine {
                "you are".to_string()
            } else {
                format!("{} is", m.name)
            }
        )
    } else if f.drive.is_some() {
        "Kept in the room's Google Drive: it downloads from there once its sender has left.".to_string()
    } else if m.mine {
        "Friends download it from you while you stay in the room.".to_string()
    } else {
        format!("Downloads straight from {} while they're in the room.", m.name)
    };
    let meta = div()
        .flex()
        .flex_col()
        .min_w(gpui::px(0.))
        .flex_1()
        .child(
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(f.name.clone()),
        )
        .child(
            div()
                .text_size(gpui::rems(12. / 16.))
                .text_color(rgb(p.muted))
                .child(f.size.clone()),
        )
        .when_some(chip, |d, (text, why)| {
            // in a row of its own: a column would stretch the chip into something like a field
            d.child(
                div().flex().child(
                    div()
                        .id(SharedString::from(format!("file-chip-{}", f.id)))
                        .px_1()
                        .rounded(gpui::rems(4. / 16.))
                        .border_1()
                        .border_color(rgb(p.row))
                        .text_size(gpui::rems(11. / 16.))
                        .text_color(rgb(p.muted))
                        .tooltip(super::call_view::tip(why))
                        .child(text),
                ),
            )
        })
        .when(!status.is_empty(), |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("file-status-{}", f.id)))
                    .role(Role::Status)
                    .text_size(gpui::rems(12. / 16.))
                    .text_color(rgb(p.muted))
                    .child(status),
            )
        });
    let mut card = div()
        .id(SharedString::from(format!("file-{}-{}", m.key, f.id)))
        .flex()
        .items_center()
        .gap_2()
        .max_w(gpui::rems(440. / 16.))
        .tooltip(super::call_view::tip(tip))
        .when(!pic, |d| {
            d.p_2()
                .rounded(gpui::rems(8. / 16.))
                .border_1()
                .border_color(rgb(p.row))
                .bg(rgb(p.panel))
                .child(crate::widgets::icon(
                    if audio {
                        "file-audio"
                    } else if video {
                        "video"
                    } else {
                        "file"
                    },
                    28.,
                    rgb(p.muted),
                ))
        })
        .child(meta);
    if audio || plays {
        let on = playing.is_some_and(|(.., paused)| !paused) || shown.is_some_and(|c| !c.paused);
        card = card.child(play_button(m, f, on, this));
    }
    if !m.mine || f.stored.is_some() {
        let (t, from, file) = (this.clone(), m.from.clone(), f.clone());
        let busy = matches!(cards.status.get(&f.id), Some(Status::Connecting | Status::Progress(_)));
        card = card.child(
            icon_btn(
                SharedString::from(format!("file-get-{}", f.id)),
                "download",
                format!("Download {}", f.name),
                None,
            )
            .when(busy, |b| b.opacity(0.5))
            .on_click(move |_, _, cx| {
                if !busy {
                    t.update(cx, |s, cx| s.download(from.clone(), &file, cx)).ok();
                }
            }),
        );
    }
    // Keep in the room's Drive (a room with a linked Google Drive): our own file, not yet stored or kept
    if m.mine && f.stored.is_none() && f.drive.is_none() && cards.drive_linked && cards.keepable.contains(&f.id) {
        let (t, file) = (this.clone(), f.clone());
        card = card.child(
            icon_btn(
                SharedString::from(format!("file-keep-{}", f.id)),
                "upload",
                format!("Keep {} in the room's Drive", f.name),
                None,
            )
            .on_click(move |_, _, cx| {
                t.update(cx, |s, cx| s.keep(&file, cx)).ok();
            }),
        );
    }
    match shown {
        Some(c) => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(clip::clip_view(c, &f.name, this, window, cx))
            .child(card)
            .into_any_element(),
        None => card.into_any_element(),
    }
}

/// The player's Play (Pause while it plays); ← and → seek 5 s.
fn play_button(m: &MessageVm, f: &FileVm, on: bool, this: &WeakEntity<Shell>) -> gpui::Stateful<gpui::Div> {
    let (t, from, file) = (this.clone(), m.from.clone(), f.clone());
    let (icon, label) = if on { ("pause", "Pause") } else { ("play", "Play") };
    let (keys, id) = (this.clone(), f.id.clone());
    icon_btn(
        SharedString::from(format!("file-play-{}", f.id)),
        icon,
        format!("{label} {}", f.name),
        None,
    )
    .aria_keyshortcuts("ArrowLeft ArrowRight")
    .on_click(move |_, _, cx| {
        t.update(cx, |s, cx| s.play(from.clone(), &file, cx)).ok();
    })
    .on_key_down(move |e: &gpui::KeyDownEvent, _, cx| {
        let secs = match e.keystroke.key.as_str() {
            "left" => -5.,
            "right" => 5.,
            _ => return,
        };
        keys.update(cx, |s, cx| s.player_seek(&id, secs, cx)).ok();
        cx.stop_propagation();
    })
}

/// A download's status line (files.ts' words).
fn status_text(s: &Status) -> String {
    match s {
        Status::Connecting => "Connecting…".into(),
        Status::Progress(pct) => format!("Downloading {pct}%"),
        Status::Saved => "Downloaded".into(),
        Status::Fetched => String::new(), // the player's: it says the rest
        Status::Failed(why) => format!("{}. Try again", why.text()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_picture_previews_as_a_jpeg_of_at_most_800_px_under_100_kb() {
        let (src, w, h) = preview_of(&png(2000, 1000)).unwrap();
        assert_eq!((w, h), (800, 400));
        assert!(src.starts_with("data:image/jpeg;base64,") && src.len() <= PREVIEW_MAX);
        // small stays its size
        let (_, w, h) = preview_of(&png(120, 90)).unwrap();
        assert_eq!((w, h), (120, 90));
        assert!(preview_of(b"not a picture").is_none());
    }

    #[test]
    fn a_pasted_bitmap_goes_as_a_png() {
        let img = image::RgbaImage::from_pixel(64, 32, image::Rgba([10, 200, 10, 255]));
        let mut bmp = Cursor::new(Vec::new());
        img.write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
        let png = as_png(bmp.get_ref()).unwrap();
        assert!(png.starts_with(b"\x89PNG") && png.len() < bmp.get_ref().len());
        assert!(as_png(b"not a bitmap").is_none());
    }

    #[test]
    fn a_small_gif_goes_as_itself_so_it_animates() {
        let img = image::RgbaImage::from_pixel(1600, 40, image::Rgba([200, 10, 10, 255]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Gif).unwrap();
        let gif = out.into_inner();
        assert!(gif.len() < GIF_AS_IS);
        let (src, w, h) = preview_of(&gif).unwrap();
        assert!(src.starts_with("data:image/gif;base64,R0lG"));
        assert_eq!((w, h), (800, 20));
    }

    #[test]
    fn kinds_and_lengths() {
        assert!(is_picture("Shot.PNG") && !is_picture("a.wav") && !is_picture("noext"));
        assert_eq!(kind_of("a.flac"), "audio/flac");
        assert_eq!((length(42.4), length(3725.0)), ("0:42".into(), "1:02:05".into()));
        assert_eq!(player_text(48_000 * 12, 48_000 * 42, false), "0:12 / 0:42");
        assert_eq!(player_text(0, 48_000 * 61, true), "0:00 / 1:01 · paused");
    }
}

#[cfg(test)]
mod shell_tests {
    use std::time::Duration;

    use gpui::TestAppContext;

    use super::super::harness::shell;
    use super::*;

    /// Two seconds of a 16-bit mono tone as a WAV file.
    fn wav() -> Vec<u8> {
        let data: Vec<u8> = (0..96_000i32)
            .flat_map(|i| (((i % 100) * 300) as i16).to_le_bytes())
            .collect();
        let len = data.len() as u32;
        let mut w = b"RIFF".to_vec();
        w.extend((36 + len).to_le_bytes());
        w.extend(b"WAVEfmt ");
        w.extend([16, 0, 0, 0, 1, 0, 1, 0]);
        w.extend(48_000u32.to_le_bytes());
        w.extend(96_000u32.to_le_bytes());
        w.extend([2, 0, 16, 0]);
        w.extend(b"data");
        w.extend(len.to_le_bytes());
        w.extend(data);
        w
    }

    // Through the calls the views make: take `stop_players` out of `play`, `start_playing` or the riff's start and
    // this fails.
    #[gpui::test]
    #[ignore = "needs the engine built"]
    fn a_file_and_a_riff_stop_each_other(cx: &mut TestAppContext) {
        let h = shell("one", true, cx);
        let file = FileVm {
            id: "f1".into(),
            name: "a.wav".into(),
            size: "188 KB".into(),
            stored: None,
            drive: None,
            url: None,
            keep_url: None,
        };
        let riff = pf_core::RiffVm {
            blob: "riff-take-1".into(),
            ext: "mp3".into(),
            length: 2.0,
            peaks: vec![0.5],
            url: String::new(),
        };
        let settle = |cx: &mut TestAppContext| {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(20));
                cx.run_until_parked();
            }
        };
        h.window
            .update(cx, |s, _, cx| {
                s.files_ui.data.insert("f1".into(), Data::Bytes(wav().into()));
                s.player_keep("riff-take-1", vec![vec![0.25; 96_000]]);
                s.riff_press(&riff, cx);
                assert!(s.player_riff_sounding());
                s.play(None, &file, cx);
            })
            .unwrap();
        settle(cx);
        h.window
            .update(cx, |s, _, cx| {
                assert!(s.files_ui.sound.is_some(), "{:?}", s.files_ui.cards.notes);
                assert!(!s.player_riff_sounding(), "the file stopped the riff");
                s.riff_press(&riff, cx);
                assert!(s.player_riff_sounding());
                assert!(
                    s.files_ui.sound.as_ref().is_none_or(|(_, x)| {
                        s.voice_ui
                            .cue_out
                            .as_ref()
                            .is_some_and(|o| o.state(*x).is_none_or(|p| p.paused))
                    }),
                    "the riff stopped the file"
                );
            })
            .unwrap();
    }
}

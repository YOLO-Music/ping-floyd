//! First launch: today's app's local settings, brought over once (ADR-040 "Local-only data", #1091).
//!
//! Today's userData is only read, never written: its localStorage (Chromium's `Local Storage/leveldb`, opened from a
//! copy in memory), `tray.json`, `jam-cache/` and `takes/`. Its `racks/` are read by the mixer's own storage as each
//! strip asks (`mixer::racks`, #993's mapping). Each of Next's files is written only when it
//! doesn't exist yet, so a second run (a launch that quit mid-copy) changes nothing already there. A missing or
//! damaged folder imports what it can and never stops the launch.
use std::collections::BTreeMap;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::{fs, io};

use pf_core::jam::files::{cache_file, safe_name, take_file};
use pf_core::jam::pass::{Pass, Span};
use pf_core::jam::take::{Sidecar, write_sidecar};
use serde_json::Value;

use crate::keys::Keys;
use crate::me::Me;
use crate::prefs::{Prefs, ZOOMS};
use crate::rooms::{SavedRoom, write_atomic};

/// Written in Next's folder once the import has run, with what it said: it never runs again.
const DONE: &str = "imported.json";
/// Today's page's origin in Chromium's localStorage keys: it loads `index.html` from a file.
const ORIGIN: &[u8] = b"_file://\x00";
/// The keys notify.json keeps (pf-core's notify, under today's names), and its per-room prefixes.
const NOTIFY: [&str; 11] = [
    "notify",
    "notifyToast",
    "notifyBadge",
    "notifyFlash",
    "msgSound",
    "msgSoundKind",
    "soundJoin",
    "soundBoard",
    "jamVoice",
    "jamSongs",
    "jamTakes",
];
const NOTIFY_PREFIXES: [&str; 3] = ["notify:", "notifyRoom:", "mute:"];

static SUMMARY: OnceLock<String> = OnceLock::new();

/// What the import brought over, for the join screen's line on the launch that ran it.
#[must_use]
pub fn summary() -> Option<String> {
    SUMMARY.get().cloned()
}

/// Imports today's settings into `settings` on Next's first launch (`base`: the folder both apps' folders are in).
/// The settings land before this returns; the jam cache and takes are copied on a thread of their own.
pub fn run(base: &Path, settings: &Path) {
    if settings.join(DONE).exists() {
        return;
    }
    let from = crate::mixer::racks::today_dir(base);
    if !from.is_dir() {
        return done(settings, &[]); // nothing to bring over: never look again
    }
    let mut notes = Vec::new();
    let local = match local_storage(&from.join("Local Storage").join("leveldb")) {
        Ok(l) => l,
        Err(e) => {
            notes.push(format!(
                "Today's app's settings couldn't be read ({e}): set them again here."
            ));
            BTreeMap::new()
        }
    };
    settings_files(&from, settings, &local, &mut notes);
    let _ = SUMMARY.set(line(&local).into());
    let to = settings.to_path_buf();
    let copying = std::thread::Builder::new().name("pf-import".into()).spawn(move || {
        notes.extend(jam_files(&from, &to.join("jam"), &local));
        done(&to, &notes);
    });
    if let Err(e) = copying {
        tracing::warn!("import: {e}");
    }
}

/// The join screen's line: a signed-in account's session doesn't come over (Next signs in on its own).
fn line(local: &BTreeMap<String, String>) -> &'static str {
    if local.contains_key("account") {
        "Your settings came over from Ping Floyd. Sign in again: your account's sign-in doesn't carry over."
    } else {
        "Your settings came over from Ping Floyd."
    }
}

fn done(settings: &Path, notes: &[String]) {
    for n in notes {
        tracing::info!("{n}");
    }
    let body = serde_json::json!({ "notes": notes });
    if let Err(e) = write_atomic(&settings.join(DONE), body.to_string().as_bytes()) {
        tracing::warn!("import: {e}");
    }
}

/// Today's localStorage (the page's own origin), key → value. Read from a copy in memory: opening the folder itself
/// would write to it (a lock, a recovered log).
fn local_storage(dir: &Path) -> Result<BTreeMap<String, String>, String> {
    let read = || -> Result<BTreeMap<String, String>, Box<dyn std::error::Error>> {
        let opts = rusty_leveldb::in_memory();
        let mem = Path::new("leveldb");
        opts.env.mkdir(mem)?;
        for e in fs::read_dir(dir)? {
            let e = e?;
            // LOCK is held by today's app while it runs, and is empty
            if e.file_name() == "LOCK" || !e.file_type()?.is_file() {
                continue;
            }
            let bytes = fs::read(e.path())?;
            opts.env
                .open_writable_file(&mem.join(e.file_name()))?
                .write_all(&bytes)?;
        }
        let opts = rusty_leveldb::Options {
            create_if_missing: false,
            ..opts
        };
        let mut db = rusty_leveldb::DB::open(mem, opts)?;
        let mut it = db.new_iter()?;
        let mut out = BTreeMap::new();
        while let Some((k, v)) = rusty_leveldb::LdbIterator::next(&mut it) {
            if let (Some(k), Some(v)) = (k.strip_prefix(ORIGIN).and_then(text), text(&v)) {
                out.insert(k, v);
            }
        }
        Ok(out)
    };
    match catch_unwind(AssertUnwindSafe(read)) {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err("its files are damaged".into()),
    }
}

/// One of Chromium's localStorage strings: a 0 byte then UTF-16LE, or a 1 byte then Latin-1.
fn text(b: &[u8]) -> Option<String> {
    match b.split_first()? {
        (1, latin1) => Some(latin1.iter().map(|&c| char::from(c)).collect()),
        (0, utf16) if utf16.len() % 2 == 0 => {
            let units: Vec<u16> = utf16
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_le_bytes(*p))
                .collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    }
}

/// Writes `name` in Next's folder from `make`, unless the file is there already or there is nothing to write.
fn fill(to: &Path, name: &str, make: impl FnOnce() -> Option<Vec<u8>>) {
    let path = to.join(name);
    if path.exists() {
        return;
    }
    if let Some(bytes) = make()
        && let Err(e) = write_atomic(&path, &bytes)
    {
        tracing::warn!("import: {name}: {e}");
    }
}

fn json_of(v: &impl serde::Serialize) -> Option<Vec<u8>> {
    serde_json::to_vec(v).ok()
}

#[allow(clippy::too_many_lines)] // one block per file of Next's
fn settings_files(from: &Path, to: &Path, local: &BTreeMap<String, String>, notes: &mut Vec<String>) {
    let get = |k: &str| local.get(k).map(String::as_str);
    let tray: Value = fs::read_to_string(from.join("tray.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let flag = |k: &str| tray.get(k).and_then(Value::as_bool);

    fill(to, "rooms.json", || {
        let rooms: Vec<SavedRoom> = serde_json::from_str(get("rooms")?).ok()?;
        json_of(&rooms)
    });
    fill(to, "name.txt", || {
        Some(get("name")?.trim().as_bytes().to_vec()).filter(|n| !n.is_empty())
    });
    fill(to, "admin-keys.json", || {
        let keys: BTreeMap<&str, &str> = local
            .iter()
            .filter_map(|(k, v)| Some((k.strip_prefix("adminKey:")?, v.as_str())))
            .collect();
        (!keys.is_empty()).then(|| json_of(&keys)).flatten()
    });
    fill(to, "me.json", || {
        let me = Me {
            pic: get("pic").filter(|p| p.starts_with("data:image/")).map(Into::into),
            profile: get("profile").and_then(|p| serde_json::from_str(p).ok()),
            chat_font: get("chatFont").map(Into::into),
            ..Me::default()
        };
        (me != Me::default()).then(|| json_of(&me)).flatten()
    });
    fill(to, "settings.json", || {
        let d = Prefs::default();
        // today's zoom is a factor (1.1), Next's a percent
        let zoom = get("zoom")
            .and_then(|z| z.parse::<f64>().ok())
            .and_then(|z| ZOOMS.iter().copied().find(|s| (f64::from(*s) - z * 100.0).abs() < 0.5));
        let p = Prefs {
            theme: get("theme").map_or(d.theme.clone(), Into::into),
            accent: get("accent").map(Into::into),
            zoom: zoom.unwrap_or(d.zoom),
            close_quits: flag("closeQuits").unwrap_or(d.close_quits),
            show_menu_bar: !flag("noMenuBar").unwrap_or(!d.show_menu_bar),
            show_dock_icon: !flag("noDock").unwrap_or(!d.show_dock_icon),
            tray_hint_shown: flag("hinted").unwrap_or(d.tray_hint_shown),
            ..d.clone()
        };
        (p != d).then(|| serde_json::to_vec_pretty(&p).ok()).flatten()
    });
    fill(to, "keys.json", || {
        let mut keys = Keys {
            ptt: get("pttKey").filter(|k| !k.is_empty()).map(Into::into),
            ..Keys::default()
        };
        if let Some(Value::Object(global)) = tray.get("keys") {
            for (action, acc) in global {
                let Some(acc) = acc.as_str() else { continue };
                if action == "mute" || action == "deafen" {
                    if keys.set_global(action, Some(acc.into())).is_err() {
                        notes.push(format!(
                            "Your {action} hotkey ({acc}) isn't one Next takes: set it again."
                        ));
                    }
                } else {
                    notes.push(format!("Your {action} hotkey ({acc}) has no place in Next yet."));
                }
            }
        }
        (keys != Keys::default()).then(|| json_of(&keys)).flatten()
    });
    fill(to, "saved.json", || {
        let saved: Value = serde_json::from_str(get("saved")?).ok()?;
        saved.is_array().then(|| json_of(&saved)).flatten()
    });
    fill(to, "notify.json", || {
        let kept: BTreeMap<&str, &str> = local
            .iter()
            .filter(|(k, _)| NOTIFY.contains(&k.as_str()) || NOTIFY_PREFIXES.iter().any(|p| k.starts_with(p)))
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        (!kept.is_empty()).then(|| json_of(&kept)).flatten()
    });
    // the mixer's own keys; its racks it reads from today's folder itself, strip by strip
    fill(to, "mixer.json", || {
        let kept: BTreeMap<&str, &str> = ["inputs", "protect"]
            .into_iter()
            .filter_map(|k| Some((k, get(k)?)))
            .collect();
        (!kept.is_empty()).then(|| json_of(&kept)).flatten()
    });
}

/// The files in `dir` by name; nothing when it can't be read.
fn entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(list) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PathBuf)> = list
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .collect();
    out.sort();
    out
}

/// `name.ext` as (name, ext), each fit for a path of ours.
fn split(file: &str) -> Option<(&str, &str)> {
    file.rsplit_once('.').filter(|(n, e)| safe_name(n) && safe_name(e))
}

/// Copies through a temp name, so a quit mid-copy never leaves half a file under the real one.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = to.with_extension("import");
    fs::copy(from, &tmp)?;
    fs::rename(&tmp, to)
}

/// Today's jam cache and takes into Next's jam folder. A take that never reached its room (`jamTake:<id>` without a
/// blob) gets a sidecar from it, so Next sends it as it would a take of its own a crash left behind.
fn jam_files(from: &Path, jam: &Path, local: &BTreeMap<String, String>) -> Vec<String> {
    let mut notes = Vec::new();
    let mut failed = 0;
    for (file, path) in entries(&from.join("jam-cache")) {
        if let Some(to) = split(&file).and_then(|(blob, ext)| cache_file(jam, blob, ext))
            && !to.exists()
            && copy(&path, &to).is_err()
        {
            failed += 1;
        }
    }
    let mut queued = 0;
    for (file, path) in entries(&from.join("takes")) {
        // `<take>-dry.<ext>`: a dry copy, not a take of its own
        let Some((id, ext)) = split(&file).filter(|(n, e)| !n.ends_with("-dry") && (*e == "flac" || *e == "wav"))
        else {
            continue;
        };
        let Some(to) = take_file(jam, id, ext).filter(|t| !t.exists()) else {
            continue;
        };
        if copy(&path, &to).is_err() {
            failed += 1;
            continue;
        }
        let meta: Option<Value> = local
            .get(&format!("jamTake:{id}"))
            .and_then(|m| serde_json::from_str(m).ok());
        if let Some(s) = meta.and_then(|m| sidecar(id, ext, &m, &to))
            && write_sidecar(jam, &s).is_ok()
        {
            queued += 1;
        }
    }
    if failed > 0 {
        notes.push(format!(
            "{failed} jam file(s) couldn't be copied: they stay in today's folder."
        ));
    }
    if queued > 0 {
        notes.push(format!(
            "{queued} take(s) that never reached their room are sent again."
        ));
    }
    notes
}

/// A take's sidecar from today's `jamTake:<id>` (room, song, track, start, punch); `None` once it landed (a blob) or
/// when its audio can't be read for its length.
fn sidecar(id: &str, ext: &str, meta: &Value, audio: &Path) -> Option<Sidecar> {
    if meta.get("blob").is_some() {
        return None;
    }
    let text = |k: &str| meta.get(k).and_then(Value::as_str).map(str::to_owned);
    let decoded = pf_files::decode(fs::read(audio).ok()?, Some(ext)).ok()?;
    let ch = usize::from(decoded.channels.max(1));
    #[allow(clippy::cast_precision_loss)] // samples: far under 2^53
    let length = (decoded.samples.len() / ch) as f64 * f64::from(pf_files::RATE) / f64::from(decoded.rate.max(1));
    let start = meta.get("start").and_then(Value::as_f64)?;
    Some(Sidecar {
        id: id.into(),
        room: text("room")?,
        song: text("song")?,
        track: meta.get("track").cloned().unwrap_or(Value::Null),
        #[allow(clippy::cast_possible_truncation)] // samples
        start: start.round() as i64,
        punch: meta.get("punch").and_then(|p| serde_json::from_value::<Span>(p.clone()).ok()),
        strip: String::new(),
        ext: ext.into(),
        dry: None,
        passes: vec![Pass {
            start,
            at: 0.0,
            length,
        }],
        done: false,
        offline: false,
        join: None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A temp folder, gone when dropped.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("pf-import-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn latin1(s: &str) -> Vec<u8> {
        std::iter::once(1)
            .chain(s.chars().map(|c| u8::try_from(u32::from(c)).unwrap()))
            .collect()
    }

    fn utf16(s: &str) -> Vec<u8> {
        std::iter::once(0)
            .chain(s.encode_utf16().flat_map(u16::to_le_bytes))
            .collect()
    }

    fn key(origin: &str, k: &[u8]) -> Vec<u8> {
        [b"_", origin.as_bytes(), b"\x00", k].concat()
    }

    /// Chromium's `Local Storage/leveldb` as today's app leaves it: part in a table, part still in the log (a deleted
    /// key among them), Latin-1 and UTF-16 strings, another origin's keys and Chromium's own.
    fn local_storage_dir(dir: &Path, entries: &[(&str, &str)]) {
        use rusty_leveldb::compressor::{CompressorId, SnappyCompressor};
        // Snappy tables, as Chromium writes them
        let opts = rusty_leveldb::Options {
            compressor: SnappyCompressor::ID,
            ..rusty_leveldb::in_memory()
        };
        let env = opts.env.clone();
        let mem = Path::new("db");
        let mut db = rusty_leveldb::DB::open(mem, opts).unwrap();
        db.put(b"VERSION", b"1").unwrap();
        db.put(b"META:file://", b"\x08\x01").unwrap();
        db.put(&key("https://example.com", &latin1("rooms")), &latin1("not ours"))
            .unwrap();
        let (first, rest) = entries.split_at(entries.len() / 2);
        let put = |db: &mut rusty_leveldb::DB, (k, v): &(&str, &str)| {
            let v = if v.is_ascii() { latin1(v) } else { utf16(v) };
            db.put(&key("file://", &latin1(k)), &v).unwrap();
        };
        for e in first {
            put(&mut db, e);
        }
        db.put(&key("file://", &latin1("gone")), &latin1("x")).unwrap();
        db.compact_range(b"", b"\xff\xff").unwrap(); // into a table
        for e in rest {
            put(&mut db, e);
        }
        db.delete(&key("file://", &latin1("gone"))).unwrap();
        db.put(&key("file://", &utf16("wide")), &utf16("ключ")).unwrap();
        db.close().unwrap();
        fs::create_dir_all(dir).unwrap();
        for f in env.children(mem).unwrap() {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut env.open_sequential_file(&mem.join(&f)).unwrap(), &mut bytes).unwrap();
            fs::write(dir.join(&f), bytes).unwrap();
        }
        fs::write(dir.join("LOCK"), b"").unwrap();
    }

    fn wav(frames: usize) -> Vec<u8> {
        let side = vec![0.25f32; frames];
        pf_files::wav_bytes(&[&side, &side], pf_files::Depth::Int24, pf_files::RATE, &mut || 0.5).unwrap()
    }

    /// Everything in a folder, path → bytes: to check nothing changed.
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut out = BTreeMap::new();
        for e in fs::read_dir(dir).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                out.extend(snapshot(&e.path()));
            } else {
                out.insert(e.path(), fs::read(e.path()).unwrap());
            }
        }
        out
    }

    fn today(base: &Path) -> PathBuf {
        let from = base.join("ping-floyd");
        let rooms = r#"[{"address":"jam-night","password":"pw","t":5},{"address":"10.0.0.2","password":"x","t":1}]"#;
        local_storage_dir(
            &from.join("Local Storage/leveldb"),
            &[
                ("rooms", rooms),
                ("name", "  alice "),
                ("adminKey:wss://ping.shittydev.com/room/jam-night", "k1"),
                ("pic", "data:image/jpeg;base64,AAAA"),
                ("profile", r##"{"color":"#ff0000","about":"Bässe 🎸"}"##),
                ("chatFont", "mono"),
                ("theme", "midnight"),
                ("zoom", "1.1"),
                ("pttKey", "CommandOrControl+Space"),
                ("notifyToast", "off"),
                ("mute:wss://ping.shittydev.com/room/jam-night", "0"),
                ("inputs", r#"[{"type":"guitar","native":true,"key":"g1"}]"#),
                ("protect", "off"),
                ("saved", "[]"),
                ("account", "token"),
                ("people", "{}"),
                (
                    "jamTake:t-1",
                    r#"{"room":"jam-night","song":"s1","track":3,"start":96000,"punch":null}"#,
                ),
                (
                    "jamTake:t-2",
                    r#"{"room":"jam-night","song":"s1","track":null,"start":0,"blob":"b9"}"#,
                ),
            ],
        );
        fs::write(
            from.join("tray.json"),
            r#"{"closeQuits":true,"noDock":true,"hinted":true,"keys":{"mute":"CommandOrControl+Shift+M","deafen":"M","clip":"F9"}}"#,
        )
        .unwrap();
        fs::create_dir_all(from.join("jam-cache")).unwrap();
        fs::write(from.join("jam-cache/b1.flac"), b"fLaC").unwrap();
        fs::create_dir_all(from.join("takes")).unwrap();
        fs::write(from.join("takes/t-1.wav"), wav(48_000)).unwrap();
        fs::write(from.join("takes/t-2.wav"), wav(10)).unwrap();
        fs::write(from.join("takes/t-1-dry.wav"), wav(10)).unwrap();
        from
    }

    fn read(dir: &Path, name: &str) -> Value {
        serde_json::from_str(&fs::read_to_string(dir.join(name)).unwrap()).unwrap()
    }

    fn wait_done(to: &Path) -> Value {
        for _ in 0..500 {
            if to.join(DONE).exists() {
                return read(to, DONE);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the import never finished");
    }

    #[test]
    fn chromium_strings_are_latin1_or_utf16() {
        assert_eq!(text(&latin1("café")).as_deref(), Some("café"));
        assert_eq!(text(&utf16("ключ 🎸")).as_deref(), Some("ключ 🎸"));
        assert_eq!(text(&[0, 1]), None, "half a UTF-16 unit");
        assert_eq!(text(&[2, b'x']), None);
        assert_eq!(text(&[]), None);
    }

    #[test]
    fn a_real_shaped_folder_comes_over_once_and_is_never_written() {
        let t = Temp::new("full");
        let from = today(&t.0);
        let before = snapshot(&from);
        let to = t.0.join("Ping Floyd Next");
        fs::create_dir_all(&to).unwrap();

        let ls = local_storage(&from.join("Local Storage/leveldb")).unwrap();
        assert_eq!(ls.get("wide").map(String::as_str), Some("ключ"));
        assert!(!ls.contains_key("gone"), "a deleted key stays deleted");
        assert!(
            ls.get("rooms").is_some_and(|r| r.contains("jam-night")),
            "ours, not the other origin's"
        );

        run(&t.0, &to);
        let notes = wait_done(&to);
        let notes: Vec<&str> = notes["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();

        let rooms = crate::rooms::Saved::load(&to);
        assert_eq!(rooms.rooms.len(), 2);
        assert_eq!(rooms.name, "alice");
        assert_eq!(
            rooms.key_for("wss://ping.shittydev.com/room/jam-night").as_deref(),
            Some("k1")
        );
        let me = crate::me::MeFile::load(&to).me;
        assert_eq!(me.pic.as_deref(), Some("data:image/jpeg;base64,AAAA"));
        assert_eq!(me.chat_font.as_deref(), Some("mono"));
        assert_eq!(me.profile.unwrap().about.as_deref(), Some("Bässe 🎸"));
        let p = crate::prefs::load(&to);
        assert_eq!((p.theme.as_str(), p.zoom, p.close_quits), ("midnight", 110, true));
        assert!(p.show_menu_bar && !p.show_dock_icon && p.tray_hint_shown);
        let keys = Keys::load(&to);
        assert_eq!(
            keys.global.get("mute").map(String::as_str),
            Some("CommandOrControl+Shift+M")
        );
        assert!(!keys.global.contains_key("deafen"), "a bare key isn't a global hotkey");
        assert_eq!(keys.ptt.as_deref(), Some("CommandOrControl+Space"));
        assert!(notes.iter().any(|n| n.contains("deafen hotkey (M)")), "{notes:?}");
        assert!(
            notes.iter().any(|n| n.contains("clip hotkey (F9) has no place")),
            "{notes:?}"
        );
        assert_eq!(read(&to, "saved.json"), serde_json::json!([]));
        let notify = read(&to, "notify.json");
        assert_eq!(notify["notifyToast"], "off");
        assert_eq!(notify["mute:wss://ping.shittydev.com/room/jam-night"], "0");
        assert!(notify.get("people").is_none() && notify.get("account").is_none());

        let mixer = read(&to, "mixer.json");
        assert_eq!(mixer["protect"], "off");
        assert!(mixer["inputs"].as_str().unwrap().contains("g1"));

        let jam = to.join("jam");
        assert_eq!(fs::read(jam.join("cache/b1.flac")).unwrap(), b"fLaC");
        assert!(jam.join("takes/t-1.wav").exists() && jam.join("takes/t-2.wav").exists());
        assert!(!jam.join("takes/t-1-dry.wav").exists(), "dry copies aren't takes");
        let s = pf_core::jam::take::read_sidecar(&jam.join("takes/t-1.json")).unwrap();
        assert_eq!((s.room.as_str(), s.song.as_str(), s.start), ("jam-night", "s1", 96_000));
        assert_eq!(s.track, serde_json::json!(3));
        assert_eq!(
            s.passes,
            [Pass {
                start: 96_000.0,
                at: 0.0,
                length: 48_000.0
            }]
        );
        assert!(!jam.join("takes/t-2.json").exists(), "a landed take isn't sent again");
        assert!(line(&ls).contains("Sign in again"));

        assert_eq!(snapshot(&from), before, "today's folder is never written");

        // never again, and never over Next's own: a second launch changes nothing
        fs::write(to.join("name.txt"), "bob").unwrap();
        fs::remove_file(to.join("rooms.json")).unwrap();
        run(&t.0, &to);
        assert!(!to.join("rooms.json").exists());
        fs::remove_file(to.join(DONE)).unwrap();
        run(&t.0, &to);
        wait_done(&to);
        assert_eq!(fs::read_to_string(to.join("name.txt")).unwrap(), "bob");
        assert!(to.join("rooms.json").exists(), "what's missing is filled");
    }

    #[test]
    fn a_damaged_or_missing_folder_never_stops_the_launch() {
        let t = Temp::new("bad");
        let to = t.0.join("Ping Floyd Next");
        fs::create_dir_all(&to).unwrap();
        run(&t.0, &to);
        assert_eq!(read(&to, DONE)["notes"], serde_json::json!([]), "nothing to import");

        let t = Temp::new("damaged");
        let ldb = t.0.join("ping-floyd/Local Storage/leveldb");
        fs::create_dir_all(&ldb).unwrap();
        fs::write(ldb.join("CURRENT"), "MANIFEST-000009\n").unwrap();
        fs::write(ldb.join("MANIFEST-000009"), b"\xff\x00garbage").unwrap();
        fs::write(ldb.join("000010.ldb"), b"not a table").unwrap();
        fs::write(t.0.join("ping-floyd/tray.json"), "{oops").unwrap();
        let to = t.0.join("Ping Floyd Next");
        fs::create_dir_all(&to).unwrap();
        run(&t.0, &to);
        let notes = wait_done(&to);
        assert!(
            notes["notes"][0].as_str().unwrap().contains("couldn't be read"),
            "{notes}"
        );
        assert!(!to.join("rooms.json").exists());
    }
}

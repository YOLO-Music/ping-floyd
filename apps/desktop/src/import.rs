//! First launch: today's app's local settings, brought over once (ADR-040 "Local-only data", #1091).
//!
//! Today's userData is only read, never written: its localStorage (Chromium's `Local Storage/leveldb`, opened from a
//! copy in memory), `tray.json`, `jam-cache/` and `takes/`. Its `racks/` are read by the mixer's own storage as each
//! strip asks (`mixer::racks`, #993's mapping). Each of Next's files is written only when it
//! doesn't exist yet, so a second run (a launch that quit mid-copy) changes nothing already there. A missing or
//! damaged folder imports what it can (a damaged item is left out, not its list) and never stops the launch. What has
//! no place in Next is in `NOT_BROUGHT`, and `imported.json` says so.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::{fs, io};

use pf_core::jam::files::{cache_file, safe_name, sidecar_file, take_file};
use pf_core::jam::pass::{Pass, Span};
use pf_core::jam::take::{Sidecar, write_sidecar};
use pf_core::jam::vm::{Layout, TrackSize};
use pf_core::presets::{Json, gone_from, presets_from, scenes_from};
use pf_core::{AudioQuality, VoiceBuffer};
use pf_proto::{Presence, Profile};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::account_store::is_notify;
use crate::ingame::Corner;
use crate::keys::{Keys, PEDAL};
use crate::me::Me;
use crate::palette::{Theme, parse_hex};
use crate::prefs::{Prefs, ZOOMS};
use crate::rooms::{DEFAULT_SERVER, SavedRoom, room_url, write_atomic};
use crate::views::jam::rec::{Kept, OFFSET_MAX};
use crate::views::saved::SavedMsg;

/// Launches that try to read today's settings before the import gives up on them (each later one tries once).
const LAUNCHES: u64 = 5;
/// Written in Next's folder once the settings are over, with what the import said (`jam: false` until the jam files are
/// too, which a launch that quit mid-copy leaves for the next): then it never runs again. `tries` instead: today's
/// settings couldn't be read in that many launches, so nothing has come over yet.
const DONE: &str = "imported.json";
/// Today's page's origin in Chromium's localStorage keys: it loads `index.html` from a file.
const ORIGIN: &[u8] = b"_file://\x00";
/// Today's keys (one ending in `:` is a prefix) with no place in Next, and why. Two are in no key: the message sound's own
/// file (Chromium's `IndexedDB`) and Start with the computer (the system's list, by app).
const NOT_BROUGHT: [(&str, &str); 26] = [
    ("account", "Next signs in on its own"),
    ("accountKey", "Next signs in on its own"),
    ("accountKsalt", "Next signs in on its own"),
    ("accountSync", "Next signs in on its own"),
    (
        "syncSkip",
        "signing in to Next asks again whether your rooms go to the account",
    ),
    ("roomsGone", "the account holds the rooms you forgot"),
    ("address", "Next opens the last room of Your rooms"),
    ("guest", "Next's join card keeps its own choice"),
    ("guitarsOff", "Next starts with friends' instruments on"),
    (
        "outputId",
        "today's id for a device means nothing outside today's app: pick the Output again",
    ),
    (
        "camera",
        "today's id for a device means nothing outside today's app: pick the camera again",
    ),
    ("speaker", "iPhone only"),
    ("notifyAsked", "browsers only"),
    ("clipMinutes", "Next has no Clip that"),
    ("clipLen", "Next has no Clip that"),
    ("safeHint", "a limit of today's sound engine"),
    ("lastVersion", "Next's What's new goes by its own versions"),
    ("jamCoach", "a tip of today's jam room"),
    ("jamArmHint", "a tip of today's jam room"),
    ("jamNotesDone", "Next's jam notes have their own filter"),
    ("jamMix:", "the dry copies these play stay with today's app"),
    ("jamSeen:", "Next doesn't mark songs as new"),
    ("seen:", "Next starts with each room's history read"),
    ("peek:", "the room gives it again at the next join"),
    ("jamOffset:default", "it names no device"),
    ("jamTake:", ""), // with the takes themselves (`jam_files`)
];

static SUMMARY: OnceLock<String> = OnceLock::new();

/// What the import brought over, for the join screen's line on the launch that ran it.
#[must_use]
pub fn summary() -> Option<String> {
    SUMMARY.get().cloned()
}

/// Imports today's settings into `settings` on Next's first launch (`base`: the folder both apps' folders are in).
/// The settings land before this returns; the jam cache and takes are copied on a thread of their own.
pub fn run(base: &Path, settings: &Path) {
    let before = settings.join(DONE);
    let before: Option<Value> = (before.exists())
        .then(|| fs::read(before).ok().and_then(|b| serde_json::from_slice(&b).ok()))
        .map(Option::unwrap_or_default);
    let tries = before.as_ref().and_then(|b| b["tries"].as_u64());
    let before = before.filter(|_| tries.is_none());
    if before.as_ref().is_some_and(|b| b["jam"] != false) {
        return;
    }
    let from = crate::mixer::racks::today_dir(base);
    if !from.is_dir() {
        return done(settings, &[], true); // nothing to bring over: never look again
    }
    let mut notes: Vec<String> = (before.as_ref())
        .and_then(|b| serde_json::from_value(b["notes"].clone()).ok())
        .unwrap_or_default();
    let local = match read_today(&from, tries.is_none()) {
        Ok(l) => l,
        // today's app may be tidying its files right now: nothing is brought in part, and the next launch tries again
        Err(e) if tries.unwrap_or(0) + 1 < LAUNCHES && !signed_in(settings) => {
            tracing::warn!("import: today's settings couldn't be read: {e}");
            if tries.is_none() {
                let _ = SUMMARY.set("Ping Floyd's settings couldn't be read. The next launch tries again.".into());
            }
            return keep(settings, &serde_json::json!({ "tries": tries.unwrap_or(0) + 1 }));
        }
        Err(e) => {
            notes.push(format!(
                "Today's app's settings couldn't be read ({e}): set them again here."
            ));
            BTreeMap::new()
        }
    };
    // once only: later, what's missing in Next is missing on purpose, and signed in, an old value brought over then would
    // count as this computer's newest
    let mut kept = true;
    if before.is_none() && !signed_in(settings) {
        kept = settings_files(&from, settings, &local, &mut notes);
        if !local.is_empty() {
            let _ = SUMMARY.set(line(&local).into());
        }
        if kept {
            done(settings, &notes, false);
        }
    }
    let to = settings.to_path_buf();
    let copying = std::thread::Builder::new().name("pf-import".into()).spawn(move || {
        let (said, all) = jam_files(&from, &to.join("jam"), &local);
        notes.extend(said);
        if kept && all {
            done(&to, &notes, true);
        }
    });
    if let Err(e) = copying {
        tracing::warn!("import: {e}");
    }
}

/// Today's localStorage, tried a few times at first (`patient`): under a second in all.
fn read_today(from: &Path, patient: bool) -> Result<BTreeMap<String, String>, String> {
    let dir = from.join("Local Storage").join("leveldb");
    if !dir.is_dir() {
        return Ok(BTreeMap::new()); // today's app never opened its page here
    }
    let read = || match local_storage(&dir) {
        Ok(l) if l.is_empty() => Err("nothing in it".into()),
        read => read,
    };
    for _ in 0..if patient { 3 } else { 0 } {
        match read() {
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
            read => return read,
        }
    }
    read()
}

/// The join screen's line: a signed-in account's session doesn't come over (Next signs in on its own).
fn line(local: &BTreeMap<String, String>) -> &'static str {
    if local.contains_key("account") {
        "Your settings came over from Ping Floyd. Sign in again: your account's sign-in doesn't carry over."
    } else {
        "Your settings came over from Ping Floyd."
    }
}

/// Whether Next is signed in: an import that couldn't finish before is too late for the settings.
fn signed_in(settings: &Path) -> bool {
    (fs::read(settings.join("account.json")).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|a| a.get("account").is_some())
}

/// Keeps what the import said; `jam`: the jam files are over too.
fn done(settings: &Path, notes: &[String], jam: bool) {
    let mut body = serde_json::json!({ "notes": notes });
    if jam {
        for n in notes {
            tracing::info!("{n}");
        }
    } else {
        body["jam"] = false.into();
    }
    keep(settings, &body);
}

fn keep(settings: &Path, body: &Value) {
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

/// Writes `name` in Next's folder from `make`, unless the file is there already or there is nothing to write. False when
/// the write failed: the next launch tries again.
fn fill(to: &Path, name: &str, make: impl FnOnce() -> Option<Vec<u8>>) -> bool {
    let path = to.join(name);
    if path.exists() {
        return true;
    }
    let Some(bytes) = make() else { return true };
    let folder = path.parent().map_or(Ok(()), fs::create_dir_all);
    folder
        .and_then(|()| write_atomic(&path, &bytes))
        .inspect_err(|e| tracing::warn!("import: {name}: {e}"))
        .is_ok()
}

/// As `fill`, for a file of settings by key: only the keys it lacks, since a launch whose import couldn't read today's
/// settings may have made it.
fn fill_keys<V: AsRef<str>>(to: &Path, name: &str, kept: &BTreeMap<&str, V>) -> bool {
    let path = to.join(name);
    let mut all: BTreeMap<String, String> = match fs::read(&path) {
        Ok(b) => match serde_json::from_slice(&b) {
            Ok(all) => all,
            Err(_) => return true, // damaged: Next sets it aside itself
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(_) => return false,
    };
    if all.get("inputs").is_some_and(|i| blank_inputs(i)) && kept.contains_key("inputs") {
        all.remove("inputs");
    }
    let had = all.len();
    for (k, v) in kept {
        all.entry((*k).to_owned()).or_insert_with(|| v.as_ref().to_owned());
    }
    if all.len() == had {
        return true;
    }
    (serde_json::to_vec(&all).map_err(std::io::Error::other))
        .and_then(|b| write_atomic(&path, &b))
        .inspect_err(|e| tracing::warn!("import: {name}: {e}"))
        .is_ok()
}

/// Whether `inputs` is only the one strip Next makes itself, as it made it: nothing set there.
fn blank_inputs(inputs: &str) -> bool {
    let mut strips: Vec<Map<String, Value>> = serde_json::from_str(inputs).unwrap_or_default();
    for s in &mut strips {
        s.remove("arm");
    }
    let made = serde_json::json!([{ "id": "", "gain": 1.0, "channel": null, "muted": false, "send": true }]);
    serde_json::to_value(strips).is_ok_and(|s| s == made)
}

/// The items of a JSON list that read as `T`; a damaged one is left out.
fn list<T: DeserializeOwned>(text: &str) -> Option<Vec<T>> {
    let all: Vec<Value> = serde_json::from_str(text).ok()?;
    Some(all.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// The entries of a JSON object that read as `T`; a damaged one is left out.
fn entries_of<T: DeserializeOwned>(text: &str) -> BTreeMap<String, T> {
    let all: Map<String, Value> = serde_json::from_str(text).unwrap_or_default();
    all.into_iter()
        .filter_map(|(k, v)| Some((k, serde_json::from_value(v).ok()?)))
        .collect()
}

/// A track height by today's name.
fn size_of(name: &str) -> Option<TrackSize> {
    Some(match name {
        "S" => TrackSize::S,
        "M" => TrackSize::M,
        "L" => TrackSize::L,
        "XL" => TrackSize::Xl,
        _ => return None,
    })
}

fn json_of(v: &impl serde::Serialize) -> Option<Vec<u8>> {
    serde_json::to_vec(v).ok()
}

#[allow(clippy::too_many_lines)] // one block per file of Next's
fn settings_files(from: &Path, to: &Path, local: &BTreeMap<String, String>, notes: &mut Vec<String>) -> bool {
    let get = |k: &str| local.get(k).map(String::as_str);
    let on = |k: &str| get(k) == Some("on");
    let under =
        |prefix: &'static str| (local.iter()).filter_map(move |(k, v)| Some((k.strip_prefix(prefix)?, v.as_str())));
    let mut ok = true;
    let tray: Value = fs::read_to_string(from.join("tray.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let flag = |k: &str| tray.get(k).and_then(Value::as_bool);

    ok &= fill(to, "rooms.json", || json_of(&list::<SavedRoom>(get("rooms")?)?));
    ok &= fill(to, "name.txt", || {
        Some(get("name")?.trim().as_bytes().to_vec()).filter(|n| !n.is_empty())
    });
    ok &= fill(to, "admin-keys.json", || {
        let keys: BTreeMap<&str, &str> = under("adminKey:").collect();
        (!keys.is_empty()).then(|| json_of(&keys)).flatten()
    });
    // which songs, tracks and takes in a room are yours goes by the owner keys
    let mut own: BTreeMap<&str, String> = (["ownerKey", "ownerKeysOld"].into_iter())
        .filter_map(|k| Some((k, get(k)?.to_owned())))
        .collect();
    // Next made one of its own while today's couldn't be read: today's is an older one now
    let made = (fs::read(to.join("account.json")).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|a| a["ownerKey"].is_string());
    if let Some(k) = get("ownerKey").filter(|_| made) {
        let mut old = vec![k.to_owned()];
        old.extend(get("ownerKeysOld").and_then(list::<String>).unwrap_or_default());
        old.truncate(2);
        own.insert("ownerKeysOld", serde_json::to_string(&old).unwrap_or_default());
    }
    let people: BTreeMap<String, Map<String, Value>> = entries_of(get("people").unwrap_or_default());
    if !people.is_empty() {
        own.insert("people", serde_json::to_string(&people).unwrap_or_default());
    }
    ok &= fill_keys(to, "account.json", &own);
    ok &= fill(to, "me.json", || {
        let mut me = Me {
            pic: get("pic").filter(|p| p.starts_with("data:image/")).map(Into::into),
            chat_font: get("chatFont")
                .filter(|f| pf_core::people::CHAT_FONTS.contains(f))
                .map(Into::into),
            ..Me::default()
        };
        if let Some(p) = get("profile") {
            let mut p: BTreeMap<String, String> = entries_of(p);
            let profile = Profile {
                color: p.remove("color"),
                font: p.remove("font"),
                about: p.remove("about"),
            };
            me.profile = Some(profile).filter(|p| p.color.is_some() || p.font.is_some() || p.about.is_some());
        }
        let time = |k: &str| get(k).and_then(|t| t.parse::<u64>().ok());
        let s = &mut me.status;
        s.presence = match (get("dnd"), get("presence")) {
            (Some("1"), _) => Some(Presence::Dnd),
            (_, Some("idle")) => Some(Presence::Idle),
            (_, Some("invisible")) => Some(Presence::Invisible),
            _ => None,
        };
        s.presence_until = time("presenceUntil").filter(|_| s.presence.is_some());
        s.text = get("statusText").unwrap_or_default().into();
        s.emoji = get("statusEmoji").unwrap_or_default().into();
        s.status_until = time("statusUntil");
        s.show_daw = on("activity");
        (me != Me::default()).then(|| json_of(&me)).flatten()
    });
    ok &= fill(to, "settings.json", || {
        let d = Prefs::default();
        // today's zoom is a factor (1.1), Next's a percent
        let zoom = get("zoom")
            .and_then(|z| z.parse::<f64>().ok())
            .and_then(|z| ZOOMS.iter().copied().find(|s| (f64::from(*s) - z * 100.0).abs() < 0.5));
        let p = Prefs {
            theme: get("theme")
                .filter(|t| Theme::from_key(t).key() == *t)
                .map_or(d.theme.clone(), Into::into),
            accent: get("accent").filter(|a| parse_hex(a).is_some()).map(Into::into),
            zoom: zoom.unwrap_or(d.zoom),
            close_quits: flag("closeQuits").unwrap_or(d.close_quits),
            show_menu_bar: !flag("noMenuBar").unwrap_or(!d.show_menu_bar),
            show_dock_icon: !flag("noDock").unwrap_or(!d.show_dock_icon),
            tray_hint_shown: flag("hinted").unwrap_or(d.tray_hint_shown),
            overlay: on("overlay"),
            overlay_corner: Corner::from_key(get("overlayCorner").unwrap_or_default()).key().into(),
            signin_hint_off: get("signinHinted").is_some(),
            audio_quality: match get("audioQuality") {
                Some("high") => AudioQuality::High,
                Some("saver") => AudioQuality::DataSaver,
                _ => AudioQuality::Max,
            },
            max_all: on("audioMaxAll"),
            sound_volume: get("soundVolume")
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .map_or(d.sound_volume, |v| v.clamp(0., 1.)),
            voice_buffer: if get("voiceBuffer") == Some("smooth") {
                VoiceBuffer::Smoothest
            } else {
                VoiceBuffer::Lowest
            },
            ..d.clone()
        };
        (p != d).then(|| serde_json::to_vec_pretty(&p).ok()).flatten()
    });
    ok &= fill(to, "keys.json", || {
        let mut keys = Keys {
            ptt: get("pttKey").filter(|k| !k.is_empty()).map(Into::into),
            ..Keys::default()
        };
        if let Some(Value::Object(global)) = tray.get("keys") {
            for (action, acc) in global {
                let Some(acc) = acc.as_str() else { continue };
                if matches!(action.as_str(), "mute" | "deafen" | "overlay") {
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
        // the picked pedal's; another's presses are learned again
        let pedal: Value = get("midi")
            .and_then(|m| serde_json::from_str(m).ok())
            .unwrap_or_default();
        if let Some(device) = pedal["device"].as_str().filter(|d| !d.is_empty()) {
            keys.midi_device = Some(device.into());
            for (action, id) in pedal["binds"][device].as_object().into_iter().flatten() {
                let Some(id) = id.as_str().filter(|id| pedal_id(id)) else {
                    continue;
                };
                if PEDAL.iter().any(|(a, _)| a == action) {
                    keys.bind_midi(action, id.into());
                } else {
                    notes.push(format!("Your pedal's {action} has no place in Next yet."));
                }
            }
        }
        (keys != Keys::default()).then(|| json_of(&keys)).flatten()
    });
    ok &= fill(to, "saved.json", || json_of(&list::<SavedMsg>(get("saved")?)?));
    ok &= fill(to, "reactions.json", || {
        let used: BTreeMap<String, u32> = entries_of(get("reactUse")?);
        (!used.is_empty()).then(|| json_of(&used)).flatten()
    });
    ok &= fill(to, "drafts.json", || {
        let drafts: BTreeMap<String, BTreeMap<String, Draft>> = under("drafts:")
            .map(|(room, d)| (room_url(DEFAULT_SERVER, room).0, entries_of(d)))
            .collect();
        (!drafts.is_empty()).then(|| json_of(&drafts)).flatten()
    });
    let kept: BTreeMap<&str, &str> = (local.iter())
        .filter(|(k, _)| is_notify(k) || k.starts_with("mentionsSeen:"))
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    ok &= fill_keys(to, "notify.json", &kept);
    // the mixer's own keys; its racks (a scene's and a preset's too) it reads from today's folder itself, as each is asked
    // for. The lists have no sync stamp, so a sign-in unites them with the account's, and what was deleted stays deleted
    let text = |l: Vec<Json>| (!l.is_empty()).then(|| Json::Arr(l).stringify());
    let gone = gone_from(get("presetsGone"));
    let kept: BTreeMap<&str, String> = [
        (
            "inputs",
            get("inputs").and_then(|i| serde_json::to_string(&list::<Map<String, Value>>(i)?).ok()),
        ),
        ("protect", get("protect").map(Into::into)),
        (
            "mixerView",
            get("mixerTab")
                .filter(|t| matches!(*t, "inputs" | "friends"))
                .map(Into::into),
        ),
        ("scenes", text(scenes_from(get("scenes")))),
        ("stripPresets", text(presets_from(get("stripPresets")))),
        (
            "presetsGone",
            (!gone.is_empty()).then(|| serde_json::to_string(&gone).ok()).flatten(),
        ),
    ]
    .into_iter()
    .filter_map(|(k, v)| Some((k, v?)))
    .collect();
    ok &= fill_keys(to, "mixer.json", &kept);
    ok &= fill(to, "jam/rec.json", || {
        let mut k = Kept {
            click: on("jamClick"),
            count_in: get("jamCountIn")
                .and_then(|n| n.parse().ok())
                .filter(|n| *n <= 2)
                .unwrap_or(1),
            bt_said: get("jamBtHint").is_some(),
            ..Kept::default()
        };
        for (device, ms) in under("jamOffset:").filter(|(d, _)| *d != "default") {
            if device.ends_with(" (browser)") || device.ends_with(" (shared)") {
                notes.push(format!(
                    "The recording offset of {device} isn't brought over: Next opens the device its own way. Set it again."
                ));
            } else if let Some(ms) = ms.parse::<f64>().ok().filter(|n| n.is_finite() && *n != 0.0) {
                k.offsets.insert(device.into(), ms.clamp(-OFFSET_MAX, OFFSET_MAX));
            }
        }
        let any = ["jamClick", "jamCountIn", "jamBtHint"].iter().any(|k| get(k).is_some()) || !k.offsets.is_empty();
        any.then(|| json_of(&k)).flatten()
    });
    ok &= fill(to, "jam-layout.json", || {
        let mut l = Layout {
            size: get("jamTrackH").and_then(size_of).unwrap_or_default(),
            ..Layout::default()
        };
        for (song, h) in under("jamH:").filter_map(|(k, h)| Some((k.rsplit_once(':')?.1, h))) {
            let h: Value = serde_json::from_str(h).unwrap_or_default();
            if let Some(all) = h["all"].as_str().and_then(size_of) {
                l.sizes.insert(song.into(), all);
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped, as today's clampHeight
            let own: BTreeMap<String, u32> = (h["tracks"].as_object().into_iter().flatten())
                .filter_map(|(id, h)| Some((id.clone(), h.as_f64()?.clamp(56.0, 430.0).round() as u32)))
                .collect();
            if !own.is_empty() {
                l.tracks.insert(song.into(), own);
            }
        }
        (l != Layout::default()).then(|| json_of(&l)).flatten()
    });
    if get("msgSoundKind") == Some("custom") {
        notes.push("Your own message sound isn't brought over: pick its file again.".into());
    }
    for pop in ["mixer", "jam", "share"].iter().filter(|p| tray.get(**p).is_some()) {
        notes.push(format!(
            "{pop}: its window's place isn't brought over: Next remembers its own windows."
        ));
    }
    for (key, why) in NOT_BROUGHT.iter().filter(|(_, why)| !why.is_empty()) {
        if get(key).is_some() || key.ends_with(':') && under(key).next().is_some() {
            notes.push(format!("{key} isn't brought over: {why}."));
        }
    }
    ok
}

/// A half-typed message, as `drafts.json` keeps it (today's shape).
#[derive(serde::Serialize, serde::Deserialize)]
struct Draft {
    t: String,
    at: u64,
}

/// A pedal's message id: `n<channel>:<note>` or `c<channel>:<controller>` (`keys::midi_event`).
fn pedal_id(id: &str) -> bool {
    let n = |s: &str| s.parse::<u8>().is_ok();
    (id.strip_prefix(['n', 'c']).and_then(|r| r.split_once(':'))).is_some_and(|(ch, no)| n(ch) && n(no))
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
/// What it says, and whether everything came: if not, the next launch runs it again.
fn jam_files(from: &Path, jam: &Path, local: &BTreeMap<String, String>) -> (Vec<String>, bool) {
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
    // the takes already over: one Next has sent since has no files left, and isn't brought back to be sent twice
    let list = jam.join("imported-takes.json");
    let mut over: BTreeSet<String> = crate::rooms::read_json(&list);
    for (file, path) in entries(&from.join("takes")) {
        // `<take>-dry.<ext>`: a dry copy, not a take of its own
        let Some((id, ext)) = split(&file).filter(|(n, e)| !n.ends_with("-dry") && (*e == "flac" || *e == "wav"))
        else {
            continue;
        };
        let Some(to) = take_file(jam, id, ext).filter(|_| !over.contains(id)) else {
            continue;
        };
        if !to.exists() && copy(&path, &to).is_err() {
            failed += 1;
            continue;
        }
        // a quit after the copy leaves no sidecar, and without one a take is never sent
        let unsent = (local.get(&format!("jamTake:{id}")))
            .and_then(|m| serde_json::from_str::<Value>(m).ok())
            .filter(|m| m.get("blob").is_none());
        if let Some(m) = unsent.filter(|_| !sidecar_file(jam, id).is_some_and(|p| p.exists())) {
            if sidecar(id, ext, &m, &to).is_none_or(|s| write_sidecar(jam, &s).is_err()) {
                failed += 1;
                continue;
            }
            queued += 1;
        }
        over.insert(id.to_owned());
        if serde_json::to_vec(&over)
            .map_err(std::io::Error::other)
            .and_then(|b| write_atomic(&list, &b))
            .is_err()
        {
            failed += 1;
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
    (notes, failed == 0)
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
        ask: None,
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
            if to.join(DONE).exists() && read(to, DONE)["jam"] != false && read(to, DONE)["tries"].is_null() {
                return read(to, DONE);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the import never finished");
    }

    #[test]
    fn a_take_copied_without_its_sidecar_gets_one_and_a_failed_one_is_tried_again() {
        let t = Temp::new("halfway");
        today(&t.0);
        let to = t.0.join("Ping Floyd Next");
        let takes = to.join("jam/takes");
        fs::create_dir_all(&takes).unwrap();
        // quit between the copy and the sidecar, and now the sidecar can't be written
        fs::write(takes.join("t-1.wav"), wav(48_000)).unwrap();
        fs::create_dir(takes.join("t-1.json.tmp")).unwrap();
        run(&t.0, &to);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert_eq!(read(&to, DONE)["jam"], false, "not finished");
        fs::remove_dir(takes.join("t-1.json.tmp")).unwrap();
        run(&t.0, &to);
        wait_done(&to);
        let s = pf_core::jam::take::read_sidecar(&takes.join("t-1.json")).unwrap();
        assert_eq!(s.room, "jam-night");
        // sent and gone since: a later run doesn't bring it back
        fs::write(to.join(DONE), r#"{"jam":false,"notes":[]}"#).unwrap();
        fs::remove_file(takes.join("t-1.wav")).unwrap();
        fs::remove_file(takes.join("t-1.json")).unwrap();
        run(&t.0, &to);
        wait_done(&to);
        assert!(!takes.join("t-1.wav").exists() && !takes.join("t-1.json").exists());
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

    const U: &str = "wss://ping.shittydev.com/room/jam-night";

    fn uuid(n: u8) -> String {
        format!("0000000{n}-1111-4111-8111-111111111111")
    }

    /// Every key today's app keeps (`data.md`, checked against `renderer/`), each with a value of its own.
    fn every_key() -> Vec<(String, String)> {
        let scene = |n: u8| {
            format!(
                r#"{{"id":"{}","name":"S{n}","at":1,"inputs":[{{"id":"mic"}}]}}"#,
                uuid(n)
            )
        };
        let one = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        let mut out = vec![
            one("rooms", r#"[{"address":"jam-night","password":"pw","t":5}]"#),
            one("name", "Ann"),
            (format!("adminKey:{U}"), "made-up".into()),
            one("ownerKey", "o1"),
            one("ownerKeysOld", r#"["o0"]"#),
            one("people", r#"{"Broken":5,"Sam":{"muted":true,"volume":0.25}}"#),
            one("pic", "data:image/jpeg;base64,AAAA"),
            one("profile", r##"{"color":"#ff0000","font":7,"about":"hi"}"##), // one damaged field
            one("statusText", "practising"),
            one("statusEmoji", "🎸"),
            one("statusUntil", "99999999999999"),
            one("presence", "idle"),
            one("presenceUntil", "99999999999998"),
            one("activity", "on"),
            one("chatFont", "mono"),
            one("theme", "midnight"),
            one("accent", "#14b8a6"),
            one("zoom", "1.25"),
            one("overlay", "on"),
            one("overlayCorner", "bottom-left"),
            one("signinHinted", "1"),
            one("audioQuality", "saver"),
            one("audioMaxAll", "on"),
            one("voiceBuffer", "smooth"),
            one("pttKey", "F13"),
            one(
                "midi",
                r#"{"device":"Pedal","binds":{"Pedal":{"mute":"n0:64","ptt":"c0:64","play":"n0:1"},"Old":{"mute":"n0:2"}}}"#,
            ),
            one(
                "saved",
                r#"[{"channel":"general","id":7,"snippet":"hey"},{"id":"broken"}]"#,
            ),
            one("reactUse", r#"{"🔥":4,"👍":"many"}"#),
            one(
                "drafts:jam-night",
                r#"{"general":{"t":"half ty","at":99999999999999},"x":5}"#,
            ),
            one("inputs", r#"[{"type":"guitar","native":true,"key":"g1"},"broken"]"#),
            one("protect", "off"),
            one("mixerTab", "friends"),
            (
                "scenes".into(),
                format!("[{},{{\"id\":\"broken\"}},{}]", scene(1), scene(2)),
            ),
            (
                "stripPresets".into(),
                format!(r#"[{{"id":"{}","name":"P","at":1,"strip":{{"trim":2}}}},7]"#, uuid(3)),
            ),
            ("presetsGone".into(), format!(r#"["{}",3]"#, uuid(4))),
            one("jamClick", "on"),
            one("jamCountIn", "2"),
            one("jamBtHint", "1"),
            one("jamOffset:Scarlett", "-12.5"),
            one("jamOffset:Cable (browser)", "9"),
            one("jamTrackH", "L"),
            one("jamH:jam-night:s1", r#"{"all":"XL","tracks":{"3":120,"4":"tall"}}"#),
        ];
        // the notifications', under today's keys
        for k in [
            "notifyToast",
            "notifyBadge",
            "notifyFlash",
            "msgSound",
            "soundJoin",
            "soundMute",
            "soundBoard",
        ] {
            out.push(one(k, "off"));
        }
        out.extend([
            one("notify", "all"),
            one("songLevel", "mentions"),
            one("msgSoundKind", "custom"),
            one("jamVoice", "off"),
            one("jamSongs", "off"),
            one("jamTakes", "on"),
            (format!("notify:{U}"), r#"{"general":"all"}"#.into()),
            (format!("notifyRoom:{U}"), "none".into()),
            (format!("mute:{U}"), "0".into()),
            (format!("mentionsSeen:{U}"), "12".into()),
        ]);
        for (k, _) in NOT_BROUGHT {
            let k = if k.ends_with(':') { format!("{k}x") } else { k.into() };
            out.push((k, "1".into()));
        }
        out
    }

    fn profile(base: &Path, keys: &[(String, String)]) -> PathBuf {
        let from = base.join("ping-floyd");
        let keys: Vec<(&str, &str)> = keys.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        local_storage_dir(&from.join("Local Storage/leveldb"), &keys);
        fs::write(
            from.join("tray.json"),
            r#"{"keys":{"overlay":"Alt+O","clip":null},"mixer":{"x":1},"jam":{"x":1},"share":{"x":1}}"#,
        )
        .unwrap();
        let to = base.join("Ping Floyd Next");
        fs::create_dir_all(&to).unwrap();
        to
    }

    #[test]
    fn every_key_is_in_next_or_has_a_line_saying_why_not() {
        let t = Temp::new("every");
        let all = every_key();
        let to = profile(&t.0, &all);
        let before = snapshot(&t.0.join("ping-floyd"));
        run(&t.0, &to);
        let notes = wait_done(&to)["notes"].to_string();

        let me = crate::me::MeFile::load(&to).me;
        let p = me.profile.unwrap();
        assert_eq!(
            (p.color.as_deref(), p.font, p.about.as_deref()),
            (Some("#ff0000"), None, Some("hi"))
        );
        let status = me.status;
        assert_eq!(
            (status.text.as_str(), status.emoji.as_str(), status.show_daw),
            ("practising", "🎸", true)
        );
        assert_eq!(
            (status.presence, status.presence_until),
            (Some(Presence::Idle), Some(99_999_999_999_998))
        );
        assert_eq!(status.status_until, Some(99_999_999_999_999));
        let p = crate::prefs::load(&to);
        assert_eq!((p.accent.as_deref(), p.zoom), (Some("#14b8a6"), 125));
        assert_eq!((p.overlay, p.overlay_corner.as_str()), (true, "bottom-left"));
        assert_eq!((p.audio_quality, p.max_all), (AudioQuality::DataSaver, true));
        assert_eq!((p.voice_buffer, p.signin_hint_off), (VoiceBuffer::Smoothest, true));
        let keys = Keys::load(&to);
        assert_eq!(
            (keys.ptt.as_deref(), keys.global["overlay"].as_str()),
            (Some("F13"), "Alt+O")
        );
        assert_eq!(keys.midi_device.as_deref(), Some("Pedal"));
        assert_eq!(
            (keys.midi.len(), keys.midi["mute"].as_str(), keys.midi["ptt"].as_str()),
            (2, "n0:64", "c0:64")
        );

        let own = read(&to, "account.json");
        assert_eq!(
            own,
            serde_json::json!({"ownerKey": "o1", "ownerKeysOld": r#"["o0"]"#, "people": r#"{"Sam":{"muted":true,"volume":0.25}}"#})
        );
        let saved: Vec<SavedMsg> = serde_json::from_value(read(&to, "saved.json")).unwrap();
        assert_eq!(
            (saved.len(), saved[0].snippet.as_str()),
            (1, "hey"),
            "the broken one is left out"
        );
        assert_eq!(read(&to, "reactions.json"), serde_json::json!({"🔥": 4}));
        let drafts = fs::read_to_string(to.join("drafts.json")).unwrap();
        let drafts = pf_core::chat::drafts::Drafts::parse(&drafts, 5);
        assert_eq!(drafts.get(U, "general", 5), Some("half ty"));

        // as the mixer reads them
        let mixer = crate::mixer::FileStorage::open(to.join("mixer.json"));
        let get = |k: &str| pf_core::Storage::get(&mixer, k).unwrap();
        assert_eq!((get("protect").as_str(), get("mixerView").as_str()), ("off", "friends"));
        assert!(get("inputs").contains("g1") && !get("inputs").contains("broken"));
        let ids = |k: &str| -> Vec<String> {
            let l: Vec<Value> = serde_json::from_str(&get(k)).unwrap();
            l.iter().map(|x| x["id"].as_str().unwrap().into()).collect()
        };
        assert_eq!(ids("scenes"), [uuid(1), uuid(2)]);
        assert_eq!(ids("stripPresets"), [uuid(3)]);
        assert_eq!(get("presetsGone"), format!(r#"["{}"]"#, uuid(4)));

        let rec: Kept = serde_json::from_value(read(&to.join("jam"), "rec.json")).unwrap();
        assert!(rec.click && rec.count_in == 2 && rec.bt_said);
        assert_eq!(rec.offsets, BTreeMap::from([("Scarlett".to_owned(), -12.5)]));
        let layout = crate::views::jam::load_layout(&to);
        assert_eq!((layout.size, layout.sizes["s1"]), (TrackSize::L, TrackSize::Xl));
        assert_eq!(layout.tracks["s1"], BTreeMap::from([("3".to_owned(), 120)]));

        let notify = read(&to, "notify.json");
        for (k, v) in all
            .iter()
            .filter(|(k, _)| is_notify(k) || k.starts_with("mentionsSeen:"))
        {
            assert_eq!(notify[k], *v, "{k}");
        }
        for (k, why) in NOT_BROUGHT.iter().filter(|(_, why)| !why.is_empty()) {
            assert!(
                notes.contains(&format!("{k} isn't brought over: {why}")),
                "{k}: {notes}"
            );
        }
        for part in [
            "pedal's play",
            "Cable (browser)",
            "own message sound",
            "mixer: ",
            "jam: ",
            "share: ",
        ] {
            assert!(notes.contains(part), "{part}: {notes}");
        }
        assert_eq!(
            snapshot(&t.0.join("ping-floyd")),
            before,
            "today's folder is never written"
        );
    }

    #[test]
    fn next_s_own_settings_stay_and_a_half_finished_import_runs_again_safely() {
        let t = Temp::new("half");
        let to = profile(&t.0, &every_key());
        // set in Next before
        fs::write(to.join("mixer.json"), r#"{"protect":"on"}"#).unwrap();
        // one that can't be written now: the settings aren't over
        fs::create_dir_all(to.join("jam")).unwrap();
        fs::write(to.join("jam/rec.json"), "{}").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |m| fs::set_permissions(&to, fs::Permissions::from_mode(m)).unwrap();
            mode(0o500);
            run(&t.0, &to);
            std::thread::sleep(std::time::Duration::from_millis(200));
            mode(0o700);
            assert!(!to.join(DONE).exists() && !to.join("rooms.json").exists());
        }
        run(&t.0, &to);
        wait_done(&to);
        assert!(to.join("rooms.json").exists());
        let mixer = read(&to, "mixer.json");
        assert_eq!(mixer["protect"], "on", "set in Next");
        assert!(mixer["scenes"].is_string(), "what it lacked came over");
        assert_eq!(read(&to.join("jam"), "rec.json"), serde_json::json!({}));

        // quit while the jam files were copied: only those go on, since what's gone by then was removed in Next
        let from = t.0.join("ping-floyd");
        fs::create_dir_all(from.join("jam-cache")).unwrap();
        fs::write(from.join("jam-cache/b1.flac"), b"fLaC").unwrap();
        fs::write(to.join(DONE), r#"{"notes":["said"],"jam":false}"#).unwrap();
        fs::remove_file(to.join("saved.json")).unwrap();
        run(&t.0, &to);
        assert_eq!(wait_done(&to)["notes"], serde_json::json!(["said"]));
        assert!(to.join("jam/cache/b1.flac").exists() && !to.join("saved.json").exists());

        // signed in since: an old value would count as this computer's newest
        fs::remove_file(to.join(DONE)).unwrap();
        fs::write(to.join("account.json"), r#"{"account":"t"}"#).unwrap();
        fs::remove_file(to.join("me.json")).unwrap();
        run(&t.0, &to);
        wait_done(&to);
        assert!(!to.join("me.json").exists());
    }

    #[test]
    fn settings_that_could_not_be_read_come_over_at_a_later_launch() {
        let t = Temp::new("later");
        let to = profile(&t.0, &every_key());
        let current = t.0.join("ping-floyd/Local Storage/leveldb/CURRENT");
        let good = fs::read(&current).unwrap();
        fs::write(&current, "MANIFEST-999999\n").unwrap(); // today's app is just writing it
        run(&t.0, &to);
        assert_eq!(read(&to, DONE), serde_json::json!({ "tries": 1 }));
        // Next is used meanwhile
        fs::write(to.join("name.txt"), "Bea").unwrap();
        fs::write(to.join("account.json"), r#"{"ownerKey":"made-here"}"#).unwrap();
        let blank = r#"[{"id":"","gain":1.0,"channel":null,"muted":false,"send":true,"arm":"a1"}]"#; // as its mixer makes it
        fs::write(
            to.join("mixer.json"),
            serde_json::json!({ "inputs": blank }).to_string(),
        )
        .unwrap();
        fs::write(&current, good).unwrap();
        run(&t.0, &to);
        wait_done(&to);
        assert!(to.join("rooms.json").exists() && to.join("notify.json").exists());
        assert_eq!(fs::read_to_string(to.join("name.txt")).unwrap(), "Bea");
        let own = read(&to, "account.json");
        assert_eq!(
            (&own["ownerKey"], &own["ownerKeysOld"]),
            (&"made-here".into(), &r#"["o1","o0"]"#.into())
        );
        assert!(own["people"].as_str().unwrap().contains("Sam"));
        assert!(read(&to, "mixer.json")["inputs"].as_str().unwrap().contains("g1"));
        assert!(
            !blank_inputs(&blank.replace("1.0", "0.5")),
            "a strip that was set stays"
        );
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
        for n in 1..LAUNCHES {
            let began = std::time::Instant::now();
            run(&t.0, &to);
            assert!(began.elapsed().as_secs() < 5, "the launch goes on");
            assert_eq!(read(&to, DONE), serde_json::json!({ "tries": n }), "not finished");
            assert_eq!(fs::read_dir(&to).unwrap().count(), 1, "nothing half done");
        }
        run(&t.0, &to); // it gives up, once
        let notes = wait_done(&to);
        assert!(
            notes["notes"][0].as_str().unwrap().contains("couldn't be read"),
            "{notes}"
        );
        assert!(!to.join("rooms.json").exists());
    }
}

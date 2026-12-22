//! Today's racks, read once from today's settings folder (ADR-040: read-only, Next never writes there) and turned
//! into Next's 15 slots (ADR-030): `racks/<key>.json`, the racks inside `presets/<uuid>.json` (scenes and strip
//! presets), and the uids today's scan gave its plug-ins (`plugins.json`), so a saved slot finds the same plug-in in
//! Next's scan. Today's app hosted VST3s through JUCE, whose saved state wraps the plug-in's own two blobs; they are
//! unwrapped here into Next's slot state. The cut built-ins stay in the slots, for the mixer to drop with its note.
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use pf_audio::{AMP_UID, LegacyRack, Rack};
use serde_json::{Map, Value};

use super::engine::state_text;

/// Today's settings folder: Electron's `userData`, named after today's package.
#[must_use]
pub fn today_dir(settings_base: &Path) -> PathBuf {
    settings_base.join("ping-floyd")
}

/// The bytes JUCE's saved state starts with, then its XML's length (`u32`, little-endian).
const MAGIC: &[u8; 4] = b"VC2!";
/// JUCE's own base64 alphabet for a memory block (`<bytes>.<chars>`, six bits a char, low bits first).
const ALPHABET: &[u8; 64] = b".ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+";

/// One `<bytes>.<chars>` block back to its bytes; `None` when it isn't one.
fn block(text: &str) -> Option<Vec<u8>> {
    let (len, chars) = text.trim().split_once('.')?;
    let len: usize = len.parse().ok()?;
    if len > chars.len() * 6 / 8 + 1 {
        return None; // more bytes than the chars hold: not a block
    }
    let mut out = vec![0u8; len];
    for (i, c) in chars.bytes().enumerate() {
        let v = ALPHABET.iter().position(|&a| a == c)?;
        for bit in 0..6 {
            let at = i * 6 + bit;
            if v >> bit & 1 == 1 && at / 8 < len {
                out[at / 8] |= 1 << (at % 8);
            }
        }
    }
    Some(out)
}

/// The text between `<tag>` and `</tag>`, or empty for `<tag/>` or no tag.
fn element<'a>(xml: &'a str, tag: &str) -> &'a str {
    let open = format!("<{tag}>");
    xml.find(&open)
        .map(|i| &xml[i + open.len()..])
        .and_then(|rest| rest.find(&format!("</{tag}>")).map(|j| &rest[..j]))
        .unwrap_or("")
}

/// A state today's app saved (base64 of JUCE's wrapper) as Next's slot state; `None` when it isn't that wrapper (an
/// Audio Unit's, say), so the plug-in starts from its defaults rather than from bytes it can't read.
#[must_use]
pub fn juce_state(saved: &str) -> Option<String> {
    let bytes = STANDARD.decode(saved.trim()).ok()?;
    let rest = bytes.strip_prefix(MAGIC)?;
    let len = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
    let xml = std::str::from_utf8(rest.get(4..4 + len.min(rest.len() - 4))?).ok()?;
    let component = block(element(xml, "IComponent"))?;
    let controller = match element(xml, "IEditController") {
        "" => Vec::new(),
        c => block(c)?,
    };
    Some(state_text(&component, &controller))
}

/// Today's rack (its JSON) as Next's saved rack text: pre…, the amp, post…, each state unwrapped.
#[must_use]
pub fn convert(today: &Value) -> Option<String> {
    let legacy: LegacyRack = serde_json::from_value(today.clone()).ok()?;
    let mut rack = Rack::from_legacy(legacy);
    for s in rack.slots.iter_mut().flatten() {
        s.state = s.state.as_deref().and_then(juce_state);
    }
    serde_json::to_string(&rack).ok()
}

fn read(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Today's scan, `plugins.json`'s `plugins` (empty when there is none), read once per scan.
pub fn today_plugins(today: &Path) -> Vec<Value> {
    read(&today.join("plugins.json"))
        .and_then(|mut f| f.get_mut("plugins").map(Value::take))
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// What a storage key reads from today's folder when Next has nothing under it yet: `rack:<key>` is today's
/// `racks/<key>.json`; `presetRacks:<uuid>` is the racks of today's `presets/<uuid>.json`.
#[must_use]
pub fn legacy(today: &Path, key: &str) -> Option<String> {
    let name_ok = |n: &str| {
        !n.is_empty() && n.len() <= 64 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    if let Some(k) = key.strip_prefix("rack:").filter(|k| name_ok(k)) {
        return convert(&read(&today.join("racks").join(format!("{k}.json")))?);
    }
    let id = key.strip_prefix("presetRacks:").filter(|k| name_ok(k))?;
    let file = read(&today.join("presets").join(format!("{id}.json")))?;
    let racks: Map<String, Value> = file
        .get("racks")?
        .as_object()?
        .iter()
        .filter_map(|(k, r)| Some((k.clone(), serde_json::from_str(&convert(r)?).ok()?)))
        .collect();
    serde_json::to_string(&serde_json::json!({ "racks": racks })).ok()
}

/// A VST3 class id as the other platform writes the same plug-in's: Windows lays the first eight bytes out as a GUID,
/// the rest the same. Its uid is an alias, so racks cross between a PC and a Mac.
#[must_use]
pub fn other_platform(mut id: [u8; 16]) -> [u8; 16] {
    id[..4].reverse();
    id[4..6].reverse();
    id[6..8].reverse();
    id
}

/// The uids today's app gave the plug-in `name` by `vendor` (its `plugins.json`), plus today's amp slot for TONE3000:
/// a saved slot holding one of them is that plug-in.
#[must_use]
pub fn aliases(listed: &[Value], name: &str, vendor: &str) -> Vec<String> {
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    let mut out: Vec<String> = (listed.iter())
        .filter(|p| {
            let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("");
            same(s("name"), name) && same(s("vendor"), vendor)
        })
        .filter_map(|p| p.get("uid").and_then(Value::as_str).map(String::from))
        .collect();
    if [name, vendor]
        .iter()
        .any(|s| s.to_ascii_uppercase().contains("TONE3000"))
    {
        out.push(AMP_UID.to_owned());
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    /// JUCE's block encoding, the other way, for the fixtures.
    fn encode(bytes: &[u8]) -> String {
        let chars = (bytes.len() * 8).div_ceil(6);
        let bit = |at: usize| bytes.get(at / 8).map_or(0, |b| b >> (at % 8) & 1);
        let text: String = (0..chars)
            .map(|i| ALPHABET[(0..6).map(|k| usize::from(bit(i * 6 + k)) << k).sum::<usize>()] as char)
            .collect();
        format!("{}.{text}", bytes.len())
    }

    fn wrapper(component: &[u8], controller: Option<&[u8]>) -> String {
        let ctl = controller.map_or("<IEditController/>".into(), |c| {
            format!("<IEditController>{}</IEditController>", encode(c))
        });
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\n<VST3PluginState><IComponent>{}</IComponent>{ctl}</VST3PluginState>\0",
            encode(component)
        );
        let mut b = MAGIC.to_vec();
        b.extend_from_slice(&u32::try_from(xml.len()).unwrap().to_le_bytes());
        b.extend_from_slice(xml.as_bytes());
        STANDARD.encode(b)
    }

    #[test]
    fn todays_juce_state_unwraps_into_the_plug_ins_own_two_blobs() {
        let component: Vec<u8> = (0..=255).chain(0..7).collect();
        let saved = wrapper(&component, Some(b"knobs"));
        assert_eq!(juce_state(&saved).unwrap(), state_text(&component, b"knobs"));
        assert_eq!(
            juce_state(&wrapper(b"T3KB", None)).unwrap(),
            state_text(b"T3KB", &[]),
            "no controller state"
        );
        assert_eq!(
            juce_state(&STANDARD.encode(b"bplist00...")),
            None,
            "an AU's: not ours to read"
        );
        assert_eq!(juce_state("not base64!"), None);
        assert_eq!(block("9.AB"), None, "more bytes than chars");
    }

    #[test]
    fn a_saved_rack_becomes_slots_pre_amp_post_with_states_unwrapped() {
        let today = json!({
            "amp": wrapper(b"tone", None),
            "inputs": [0],
            "outputs": [4, 5],
            "pre": [{"uid": "builtin:eq"}, {"uid": "VST3-Fuzz-1a2b-3c4d", "state": wrapper(b"fz", Some(b"ui")), "bypass": true}],
            "post": [{"uid": "builtin:reverb", "slot": 7}]
        });
        let rack: Value = serde_json::from_str(&convert(&today).unwrap()).unwrap();
        let slots = rack["slots"].as_array().unwrap();
        assert_eq!(slots.len(), 15);
        let uids: Vec<_> = slots.iter().filter_map(|s| s["uid"].as_str()).collect();
        assert_eq!(uids, ["builtin:eq", "VST3-Fuzz-1a2b-3c4d", "amp", "builtin:reverb"]);
        assert_eq!(slots[1]["state"], json!(state_text(b"fz", b"ui")));
        assert_eq!(slots[1]["bypass"], json!(true));
        assert_eq!(slots[2]["state"], json!(state_text(b"tone", &[])));
        assert_eq!(
            (rack["inputs"].clone(), rack["outputs"].clone()),
            (json!([0]), json!([4, 5]))
        );
    }

    #[test]
    fn a_class_id_crosses_between_windows_and_the_mac() {
        // the SDK's INLINE_UID(0x01020304, 0x05060708, 0x090A0B0C, 0x0D0E0F10), as each platform stores it
        let mac = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let windows = [4, 3, 2, 1, 6, 5, 8, 7, 9, 10, 11, 12, 13, 14, 15, 16];
        assert_eq!((other_platform(mac), other_platform(windows)), (windows, mac));
    }

    #[test]
    fn keys_read_todays_files_and_never_leave_its_folder() {
        let dir = std::env::temp_dir().join(format!("pf-today-racks-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("racks")).unwrap();
        std::fs::create_dir_all(dir.join("presets")).unwrap();
        let rack = json!({"ampOn": false, "pre": [{"uid": "VST3-Fuzz-1a2b-3c4d"}]});
        std::fs::write(dir.join("racks/k1.json"), rack.to_string()).unwrap();
        let id = "3b7fee93-6881-4410-a0b4-c14fecc2b87e";
        std::fs::write(
            dir.join(format!("presets/{id}.json")),
            json!({"racks": {"k1": rack}}).to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("plugins.json"),
            json!({"plugins": [{"name": "Fuzz", "vendor": "Acme", "uid": "VST3-Fuzz-1a2b-3c4d"}, {"name": "Fuzz", "vendor": "Other", "uid": "x"}]}).to_string(),
        )
        .unwrap();

        let next: Value = serde_json::from_str(&legacy(&dir, "rack:k1").unwrap()).unwrap();
        assert_eq!(next["slots"][0]["uid"], json!("VST3-Fuzz-1a2b-3c4d"));
        let preset: Value = serde_json::from_str(&legacy(&dir, &format!("presetRacks:{id}")).unwrap()).unwrap();
        assert_eq!(preset["racks"]["k1"], next);
        assert_eq!(legacy(&dir, "rack:../plugins"), None, "a key never names a path");
        assert_eq!(legacy(&dir, "rack:missing"), None);
        assert_eq!(legacy(&dir, "inputs"), None);
        let listed = today_plugins(&dir);
        assert_eq!(aliases(&listed, "fuzz", "ACME"), ["VST3-Fuzz-1a2b-3c4d"]);
        assert_eq!(aliases(&listed, "TONE3000", "TONE3000"), ["amp"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Today's real racks on this computer, if any (read-only): every one converts and its states unwrap.
    #[test]
    #[ignore = "reads this computer's own settings"]
    fn this_computers_racks_convert() {
        let base = crate::settings_base().unwrap();
        let Ok(dir) = std::fs::read_dir(today_dir(&base).join("racks")) else {
            return;
        };
        for f in dir.flatten() {
            let rack = read(&f.path()).unwrap();
            let next: Value = serde_json::from_str(&convert(&rack).unwrap()).unwrap();
            if rack["amp"].is_string() {
                let amp = next["slots"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| s["uid"] == "amp")
                    .unwrap();
                assert!(amp["state"].is_string(), "{f:?}: the amp's state unwraps");
            }
        }
    }
}

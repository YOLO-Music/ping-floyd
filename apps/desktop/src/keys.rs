//! Keybinds' pure helpers, ported from today's `renderer/keys.ts`: a key press as an accelerator
//! (`CommandOrControl+Shift+M`), how to show one, which are fit to take from every other app, the quick switcher's
//! fuzzy ranking, a MIDI pedal's message as a binding, and the push-to-talk rule. No GPUI here, so all of it is tested.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};

/// The modifiers of a key press, whichever toolkit it came from.
#[allow(clippy::struct_excessive_bools)] // the four modifier keys
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    /// Ctrl.
    pub ctrl: bool,
    /// ⌘ on a Mac, the Windows key elsewhere.
    pub meta: bool,
    /// Alt (⌥).
    pub alt: bool,
    /// Shift.
    pub shift: bool,
}

/// The accelerator's name for a GPUI key name (the key's own name, so Shift+1 is still "1"), or `None` for Escape,
/// a modifier alone and anything unnamed.
fn key_name(key: &str) -> Option<String> {
    let named = match key {
        "space" => "Space",
        "enter" => "Enter",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "-" | "=" | "[" | "]" | "\\" | ";" | "'" | "," | "." | "/" | "`" => return Some(key.to_string()),
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.into());
    }
    let mut c = key.chars();
    match (c.next(), c.next()) {
        (Some(ch), None) if ch.is_ascii_alphanumeric() => Some(ch.to_ascii_uppercase().to_string()),
        (Some('f'), Some(_)) => key[1..]
            .parse::<u8>()
            .ok()
            .filter(|n| (1..=24).contains(n))
            .map(|n| format!("F{n}")),
        _ => None,
    }
}

/// A key press as an accelerator (`comboOf`). On a Mac ⌘ is `CommandOrControl` and Ctrl is `Control`.
#[must_use]
pub fn chord_of(key: &str, m: Mods, mac: bool) -> Option<String> {
    let key = key_name(key)?;
    let mut parts: Vec<&str> = Vec::new();
    if if mac { m.meta } else { m.ctrl } {
        parts.push("CommandOrControl");
    }
    if if mac { m.ctrl } else { m.meta } {
        parts.push(if mac { "Control" } else { "Super" });
    }
    if m.alt {
        parts.push("Alt");
    }
    if m.shift {
        parts.push("Shift");
    }
    parts.push(&key);
    Some(parts.join("+"))
}

const MODS: [&str; 5] = ["CommandOrControl", "Control", "Super", "Alt", "Shift"];

/// Fit to take from every other app: a known key, each modifier once, and a modifier besides Shift, or F13–F24 alone
/// (F1–F12 bare would take F5, F11… from every app).
#[must_use]
pub fn global_ok(acc: &str) -> bool {
    let mut parts: Vec<&str> = acc.split('+').collect();
    // a key that is itself "+" can't be told from the separator: it was never in today's key list either
    let Some(key) = parts.pop().filter(|k| !k.is_empty()) else {
        return false;
    };
    let known = key_name(&key.to_lowercase()).is_some_and(|k| k.eq_ignore_ascii_case(key));
    let each_once = parts
        .iter()
        .enumerate()
        .all(|(i, m)| MODS.contains(m) && parts.iter().position(|p| p == m) == Some(i));
    let high_f = key
        .strip_prefix('F')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (13..=24).contains(&n));
    known && each_once && (parts.iter().any(|m| *m != "Shift") || high_f)
}

/// Combos macOS owns (on by default) and every Mac app's: registering them still "works" but the key goes to Spotlight,
/// the screenshot tool… so they are flagged instead of silently never working.
// shortcut: a fixed list, not the owner's com.apple.symbolichotkeys; read that plist if friends hit it.
const MAC_TAKEN: [&str; 27] = [
    "CommandOrControl+Space",
    "CommandOrControl+Alt+Space",
    "CommandOrControl+Control+Space",
    "Control+Space",
    "Control+Alt+Space",
    "CommandOrControl+Tab",
    "CommandOrControl+Shift+Tab",
    "CommandOrControl+`",
    "CommandOrControl+Shift+3",
    "CommandOrControl+Shift+4",
    "CommandOrControl+Shift+5",
    "CommandOrControl+Control+Shift+3",
    "CommandOrControl+Control+Shift+4",
    "CommandOrControl+Q",
    "CommandOrControl+Shift+Q",
    "CommandOrControl+H",
    "CommandOrControl+Alt+H",
    "CommandOrControl+M",
    "CommandOrControl+Control+Q",
    "CommandOrControl+Control+F",
    "CommandOrControl+Alt+D",
    "CommandOrControl+Shift+/",
    "CommandOrControl+F5",
    "Control+Up",
    "Control+Down",
    "Control+Left",
    "Control+Right",
];

/// Is `acc` a combo macOS already owns?
#[must_use]
pub fn mac_taken(acc: &str) -> bool {
    MAC_TAKEN.contains(&acc)
}

/// An accelerator as people read it: `Ctrl+Shift+M`, on a Mac `⌘⇧M`.
#[must_use]
pub fn combo_text(acc: Option<&str>, mac: bool) -> String {
    let Some(acc) = acc.filter(|a| !a.is_empty()) else {
        return "None".into();
    };
    let parts: Vec<&str> = acc.split('+').collect();
    let (last, mods) = parts.split_last().map_or(("", &[][..]), |(l, m)| (*l, m));
    let key = match last {
        "Up" => "↑",
        "Down" => "↓",
        "Left" => "←",
        "Right" => "→",
        k => k,
    };
    let name = |m: &str| -> String {
        match (mac, m) {
            (true, "CommandOrControl") => "⌘".into(),
            (true, "Control") => "⌃".into(),
            (true, "Alt") => "⌥".into(),
            (true, "Shift") => "⇧".into(),
            (false, "CommandOrControl") => "Ctrl".into(),
            (false, "Super") => "Win".into(),
            (_, m) => m.into(),
        }
    };
    let mut out: Vec<String> = mods.iter().map(|m| name(m)).collect();
    out.push(key.into());
    out.join(if mac { "" } else { "+" })
}

/// Quick switcher: how well `query` matches `text` (`None`: not at all). Every query letter in order; a prefix beats a
/// word start beats a run beats scattered letters; shorter names win ties.
#[must_use]
pub fn fuzzy(query: &str, text: &str) -> Option<i64> {
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let len = i64::try_from(t.len()).unwrap_or(i64::MAX);
    if q.is_empty() {
        return Some(0);
    }
    if t.starts_with(&q) {
        return Some(1000 - len);
    }
    let (mut score, mut at) = (0i64, None::<usize>);
    for ch in q {
        let from = at.map_or(0, |a| a + 1);
        let i = from + t.get(from..)?.iter().position(|c| *c == ch)?;
        score += if at.is_some_and(|a| i == a + 1) {
            10
        } else if i == 0 || t.get(i - 1).is_some_and(|p| p.is_whitespace() || "-_#@.".contains(*p)) {
            8
        } else {
            1
        };
        at = Some(i);
    }
    Some(score * 10 - len)
}

/// Items best first for `query`; an empty query keeps the order.
#[must_use]
pub fn rank<'a, T>(query: &str, items: &'a [T], label: impl Fn(&T) -> &str) -> Vec<&'a T> {
    let mut hits: Vec<(i64, usize, &T)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| fuzzy(query, label(it)).map(|s| (s, i, it)))
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|h| h.2).collect()
}

/// Alt + ↑ ↓ (and Alt + Shift + ↑ ↓): where to go from channel `at`. `unread[i]` says channel `i` has unread messages.
/// Plain steps stop at the ends; unread steps wrap round and skip the ones read.
#[must_use]
pub fn step_channel(unread: &[bool], at: usize, by: isize, unread_only: bool) -> Option<usize> {
    let n = isize::try_from(unread.len()).ok().filter(|n| *n > 0)?;
    let at = isize::try_from(at).ok()?;
    if !unread_only {
        return usize::try_from(at + by).ok().filter(|i| *i < unread.len());
    }
    (1..n)
        .map(|i| usize::try_from((at + by * i).rem_euclid(n)).unwrap_or(0))
        .find(|i| unread[*i])
}

/// A pedal's MIDI message: its id (`n<channel>:<note>` or `c<channel>:<controller>`) and whether it went down. A note
/// on is down, a note off (or on at velocity 0) up; a CC is down at 64 or more.
#[must_use]
pub fn midi_event(data: &[u8]) -> Option<(String, bool)> {
    let [status, a, b] = [0, 1, 2].map(|i| data.get(i).copied().unwrap_or(0));
    let (kind, ch) = (status & 0xf0, status & 0x0f);
    match kind {
        0x90 | 0x80 => Some((format!("n{ch}:{a}"), kind == 0x90 && b > 0)),
        0xb0 => Some((format!("c{ch}:{a}"), b >= 64)),
        _ => None,
    }
}

/// The action this message is bound to (`binds`: action → id), and whether it went down.
#[must_use]
pub fn midi_action<'a>(data: &[u8], binds: &'a BTreeMap<String, String>) -> Option<(&'a str, bool)> {
    let (id, down) = midi_event(data)?;
    binds.iter().find(|(_, v)| **v == id).map(|(k, _)| (k.as_str(), down))
}

/// A pedal binding as people read it: `Note 64`, `CC 64 (channel 2)`.
#[must_use]
pub fn midi_text(id: Option<&str>) -> String {
    let Some((kind, rest)) = id.and_then(|i| i.split_at_checked(1)) else {
        return "None".into();
    };
    let (ch, n) = rest.split_once(':').unwrap_or(("0", rest));
    let channel = match ch.parse::<u8>() {
        Ok(0) | Err(_) => String::new(),
        Ok(c) => format!(" (channel {})", c + 1),
    };
    format!("{} {n}{channel}", if kind == "n" { "Note" } else { "CC" })
}

/// Who is holding the push-to-talk down: only what pressed it lets go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Talker {
    /// The keyboard key.
    Key,
    /// A MIDI pedal.
    Pedal,
}

/// Push-to-talk: unmuted while the key (or the pedal) is held, if you were muted. Not while deafened or in a jam
/// take's mute (that one holds).
#[derive(Debug, Default)]
pub struct Ptt {
    talking: Option<Talker>,
}

impl Ptt {
    /// A press: whether the microphone should now be unmuted.
    pub fn down(&mut self, by: Talker, muted: bool, deafened: bool, take_muted: bool) -> bool {
        if self.talking.is_some() || !muted || deafened || take_muted {
            return false;
        }
        self.talking = Some(by);
        true
    }

    /// A release (or the window losing focus, or the pedal unplugged): whether to mute again.
    pub fn up(&mut self, by: Talker) -> bool {
        if self.talking != Some(by) {
            return false;
        }
        self.talking = None;
        true
    }

    /// Is a key held for talking now?
    #[must_use]
    pub fn talking(&self) -> Option<Talker> {
        self.talking
    }
}

/// Is this key-up the end of holding `acc`: its key came up, or a modifier it needs did (`m` is what is still held)?
#[must_use]
pub fn ptt_released(acc: &str, key: &str, m: Mods, mac: bool) -> bool {
    let main = acc.rsplit('+').next().unwrap_or(acc);
    key_name(key).as_deref() == Some(main) || chord_of(&main.to_lowercase(), m, mac).as_deref() != Some(acc)
}

/// A plain key (no Ctrl, Alt or ⌘) set as push-to-talk stays a letter while typing in a text field.
#[must_use]
pub fn ptt_ignored_while_typing(acc: &str) -> bool {
    !(acc.starts_with("CommandOrControl+")
        || acc.contains("+Control+")
        || acc.starts_with("Control+")
        || acc.starts_with("Super+")
        || acc.contains("Alt+"))
}

/// The pedal's actions, in the order the dialog lists them.
pub const PEDAL: [(&str, &str); 2] = [("mute", "Mute (toggle)"), ("ptt", "Hold to talk")];

/// The global hotkeys' actions, in the order the dialog lists them.
pub const HOTKEYS: [(&str, &str); 3] = [("mute", "Mute"), ("deafen", "Deafen"), ("overlay", "Overlay controls")];

/// The keys the user chose: none by default (opt-in). Kept in `keys.json` in Next's settings folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keys {
    /// Global hotkeys: action → accelerator.
    pub global: BTreeMap<String, String>,
    /// The push-to-talk key, when it is on.
    pub ptt: Option<String>,
    /// The MIDI pedal's device (its port name), when one is chosen.
    pub midi_device: Option<String>,
    /// What the pedal does: action (`mute` toggles, `ptt` holds) → message id (see `midi_event`).
    pub midi: BTreeMap<String, String>,
}

impl Keys {
    /// Reads the file; a missing or broken one is the default (nothing bound).
    #[must_use]
    pub fn load(dir: &Path) -> Self {
        fs::read_to_string(Self::file(dir))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn file(dir: &Path) -> PathBuf {
        dir.join("keys.json")
    }

    /// Writes the file through a temp file and a rename.
    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let path = Self::file(dir);
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        fs::rename(&tmp, path)
    }

    /// Binds the pedal message `id` to `action`; one message does one thing, so another action that had it lets go.
    pub fn bind_midi(&mut self, action: &str, id: String) {
        self.midi.retain(|_, v| *v != id);
        self.midi.insert(action.into(), id);
    }

    /// Binds `acc` to `action` (`None` clears it). A key that isn't fit to take from every app is refused with the
    /// words the dialog shows.
    pub fn set_global(&mut self, action: &str, acc: Option<String>) -> Result<(), &'static str> {
        match acc {
            None => {
                self.global.remove(action);
            }
            Some(a) if global_ok(&a) => {
                self.global.insert(action.into(), a);
            }
            Some(_) => return Err("Use Ctrl, Alt or ⌘ with the key (or F13–F24): it works in every app."),
        }
        Ok(())
    }

    /// For each bound action, why it won't work (`""` is fine): macOS owns the key, or two actions share it.
    #[must_use]
    pub fn status(&self, mac: bool) -> BTreeMap<String, &'static str> {
        self.global
            .iter()
            .map(|(action, acc)| {
                let clash = self.global.iter().any(|(o, a)| o != action && a == acc);
                let why = if mac && mac_taken(acc) {
                    "macOS uses this key. Pick another."
                } else if clash {
                    "Another app (or the other hotkey) has this key. Pick another."
                } else {
                    ""
                };
                (action.clone(), why)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[allow(clippy::fn_params_excessive_bools)]
    fn m(ctrl: bool, meta: bool, alt: bool, shift: bool) -> Mods {
        Mods { ctrl, meta, alt, shift }
    }

    #[test]
    fn a_press_becomes_an_accelerator() {
        assert_eq!(
            chord_of("m", m(true, false, false, true), false).as_deref(),
            Some("CommandOrControl+Shift+M")
        );
        assert_eq!(
            chord_of("m", m(false, true, false, false), true).as_deref(),
            Some("CommandOrControl+M")
        );
        assert_eq!(
            chord_of("up", m(true, false, false, false), true).as_deref(),
            Some("Control+Up")
        );
        assert_eq!(chord_of("f13", Mods::default(), false).as_deref(), Some("F13"));
        assert_eq!(
            chord_of("1", m(false, false, true, true), false).as_deref(),
            Some("Alt+Shift+1")
        );
        assert_eq!(chord_of("escape", Mods::default(), false), None);
        assert_eq!(chord_of("shift", Mods::default(), false), None);
        assert_eq!(chord_of("f25", Mods::default(), false), None);
    }

    #[test]
    fn only_keys_fit_for_every_app_are_global() {
        assert!(global_ok("CommandOrControl+Shift+M"));
        assert!(global_ok("F13"));
        assert!(global_ok("F24"));
        assert!(!global_ok("F5"), "bare F1-F12 would take F5 from every app");
        assert!(!global_ok("Shift+M"), "Shift alone is a capital letter");
        assert!(!global_ok("M"));
        assert!(!global_ok("Alt+Alt+M"), "each modifier once");
        assert!(!global_ok("Hyper+M"));
        assert!(!global_ok(""));
    }

    #[test]
    fn macos_owned_keys_are_flagged_on_a_mac_only() {
        let mut k = Keys::default();
        k.set_global("mute", Some("CommandOrControl+Space".into())).unwrap();
        assert_eq!(k.status(true)["mute"], "macOS uses this key. Pick another.");
        assert_eq!(k.status(false)["mute"], "");
    }

    #[test]
    fn two_actions_on_one_key_clash() {
        let mut k = Keys::default();
        k.set_global("mute", Some("Alt+M".into())).unwrap();
        k.set_global("deafen", Some("Alt+M".into())).unwrap();
        assert!(k.status(false)["mute"].starts_with("Another app"));
        k.set_global("deafen", None).unwrap();
        assert_eq!(k.status(false)["mute"], "");
        assert!(k.set_global("overlay", Some("M".into())).is_err());
    }

    #[test]
    fn nothing_is_bound_by_default_and_choices_persist() {
        let dir = std::env::temp_dir().join(format!("pf-keys-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut k = Keys::load(&dir);
        assert_eq!(k, Keys::default());
        assert!(k.global.is_empty() && k.ptt.is_none());
        k.set_global("mute", Some("Alt+M".into())).unwrap();
        k.ptt = Some("F14".into());
        k.save(&dir).unwrap();
        assert_eq!(Keys::load(&dir), k);
        fs::write(dir.join("keys.json"), "{nope").unwrap();
        assert_eq!(Keys::load(&dir), Keys::default(), "a broken file is nothing bound");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn combos_read_as_people_say_them() {
        assert_eq!(combo_text(Some("CommandOrControl+Shift+M"), false), "Ctrl+Shift+M");
        assert_eq!(combo_text(Some("CommandOrControl+Shift+M"), true), "⌘⇧M");
        assert_eq!(combo_text(Some("Alt+Up"), false), "Alt+↑");
        assert_eq!(combo_text(Some("Super+K"), false), "Win+K");
        assert_eq!(combo_text(None, false), "None");
    }

    #[test]
    fn the_switcher_ranks_prefix_then_word_start_then_scatter() {
        assert_eq!(fuzzy("", "general"), Some(0));
        assert_eq!(fuzzy("zz", "general"), None);
        let items = ["jam-room", "general", "big-jam", "ajxm"];
        let got: Vec<_> = rank("jam", &items, |s| s).into_iter().copied().collect();
        assert_eq!(
            got,
            ["jam-room", "big-jam"],
            "prefix first; the others need every letter in order"
        );
        let all: Vec<_> = rank("", &items, |s| s).into_iter().copied().collect();
        assert_eq!(all, items, "an empty query keeps the order");
        assert!(
            fuzzy("gj", "big-jam") > fuzzy("gj", "bigxjam"),
            "a word start beats scattered letters"
        );
    }

    #[test]
    fn alt_arrows_step_and_alt_shift_finds_unread() {
        let unread = [false, true, false, true];
        assert_eq!(step_channel(&unread, 0, 1, false), Some(1));
        assert_eq!(
            step_channel(&unread, 0, -1, false),
            None,
            "plain steps stop at the ends"
        );
        assert_eq!(step_channel(&unread, 3, 1, false), None);
        assert_eq!(step_channel(&unread, 0, 1, true), Some(1));
        assert_eq!(step_channel(&unread, 1, 1, true), Some(3));
        assert_eq!(step_channel(&unread, 3, 1, true), Some(1), "wraps round");
        assert_eq!(step_channel(&unread, 1, -1, true), Some(3));
        assert_eq!(step_channel(&[false, false], 0, 1, true), None);
        assert_eq!(step_channel(&[], 0, 1, false), None);
    }

    #[test]
    fn a_pedal_message_is_a_binding() {
        assert_eq!(midi_event(&[0x90, 64, 100]), Some(("n0:64".into(), true)));
        assert_eq!(midi_event(&[0x90, 64, 0]), Some(("n0:64".into(), false)));
        assert_eq!(midi_event(&[0x81, 60, 0]), Some(("n1:60".into(), false)));
        assert_eq!(midi_event(&[0xb0, 64, 127]), Some(("c0:64".into(), true)));
        assert_eq!(midi_event(&[0xb0, 64, 0]), Some(("c0:64".into(), false)));
        assert_eq!(midi_event(&[0xe0, 1, 1]), None);
        let binds = BTreeMap::from([("mute".to_string(), "c0:64".to_string())]);
        assert_eq!(midi_action(&[0xb0, 64, 127], &binds), Some(("mute", true)));
        assert_eq!(midi_action(&[0xb0, 65, 127], &binds), None);
        assert_eq!(midi_text(Some("n0:64")), "Note 64");
        assert_eq!(midi_text(Some("c1:7")), "CC 7 (channel 2)");
        assert_eq!(midi_text(None), "None");
        let mut k = Keys::default();
        k.bind_midi("mute", "c0:64".into());
        k.bind_midi("ptt", "c0:64".into());
        assert_eq!(k.midi.len(), 1, "one message does one thing");
        assert_eq!(k.midi["ptt"], "c0:64");
    }

    #[test]
    fn push_to_talk_unmutes_while_held_and_only_its_holder_lets_go() {
        let mut p = Ptt::default();
        assert!(!p.down(Talker::Key, false, false, false), "not muted: nothing to do");
        assert!(!p.down(Talker::Key, true, true, false), "deafened");
        assert!(!p.down(Talker::Key, true, false, true), "a take's mute holds");
        assert!(p.down(Talker::Key, true, false, false));
        assert!(!p.down(Talker::Pedal, true, false, false), "already talking");
        assert!(!p.up(Talker::Pedal), "the pedal didn't start this");
        assert!(p.up(Talker::Key));
        assert!(!p.up(Talker::Key), "letting go twice mutes once");
        let held = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert!(
            ptt_released("CommandOrControl+Space", "space", held, false),
            "the key came up"
        );
        assert!(
            ptt_released("CommandOrControl+Space", "control", Mods::default(), false),
            "the modifier came up"
        );
        assert!(
            !ptt_released("CommandOrControl+Space", "shift", held, false),
            "an unrelated key"
        );
        assert!(ptt_ignored_while_typing("F14") || !ptt_ignored_while_typing("Alt+T"));
        assert!(ptt_ignored_while_typing("T"));
        assert!(!ptt_ignored_while_typing("CommandOrControl+T"));
    }
}

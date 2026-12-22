//! The jam room's keys (#1445): ONE table that the bindings, the key map panel, the menus' hints and the buttons'
//! names all read, with your own keys on top. Yours are kept in `jamkeys.json` in Next's settings folder, per computer.
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use gpui::{Action, App, BorrowAppContext as _, Global, KeyBinding, KeyBindingContextPredicate};
use serde_json::{Value, json};

use super::keys as act;
use crate::keys::{Keys, combo_text, mac_taken};

/// This computer is a Mac.
pub(super) const MAC: bool = cfg!(target_os = "macos");

/// What the keys are sorted by, in the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Group {
    Play,
    Move,
    Edit,
    View,
    Notes,
    /// The piano roll's own: their keys work only in it.
    Roll,
}

impl Group {
    pub const ALL: [Group; 6] = [Self::Play, Self::Move, Self::Edit, Self::View, Self::Notes, Self::Roll];

    pub fn words(self) -> &'static str {
        match self {
            Self::Play => "Playing and recording",
            Self::Move => "Moving around",
            Self::Edit => "Editing",
            Self::View => "View",
            Self::Notes => "Notes and markers",
            Self::Roll => "Piano roll",
        }
    }
}

/// Everything in the room you can put a key on; `DEFS` is in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Do {
    Play,
    Record,
    Enter,
    Cycle,
    Click,
    Home,
    BarBack,
    BarFwd,
    Back,
    Fwd,
    BackBar,
    FwdBar,
    BackFine,
    FwdFine,
    Split,
    Join,
    MakeGroup,
    Delete,
    Undo,
    Redo,
    Copy,
    Paste,
    SelectAll,
    GainUp,
    GainDown,
    ZoomIn,
    ZoomOut,
    Fit,
    Taller,
    Shorter,
    FitTracks,
    Mix,
    Inspector,
    KeyMap,
    Note,
    Marker,
    NextChange,
    EditNotes,
    NewRegion,
    NoteUp,
    NoteDown,
    OctaveUp,
    OctaveDown,
    Duplicate,
    Quantize,
    PrevNote,
    NextNote,
    DrawNote,
}

pub(super) struct Def {
    pub act: Do,
    /// Its name in the saved file.
    pub id: &'static str,
    pub group: Group,
    pub words: &'static str,
    /// On the picture's key caps: a few letters.
    pub short: &'static str,
    /// The keys it has until you choose your own (accelerators; `Control` is Ctrl on both systems).
    keys: &'static [&'static str],
    action: fn() -> Box<dyn Action>,
}

macro_rules! defs {
    ($($act:ident $id:literal $group:ident $words:literal $short:literal [$($key:literal),*] $action:ident;)*) => {
        pub(super) const DEFS: &[Def] = &[$(Def {
            act: Do::$act,
            id: $id,
            group: Group::$group,
            words: $words,
            short: $short,
            keys: &[$($key),*],
            action: || Box::new(act::$action),
        }),*];
    };
}

// Logic's keys where it has one; today's otherwise.
defs! {
    Play "play" Play "Play or stop" "Play" ["Space"] PlayStop;
    Record "record" Play "Record the armed inputs" "Rec" ["R"] Record;
    Enter "enter" Play "To the start (or keep the marked take)" "Start" ["Enter"] Enter;
    Cycle "cycle" Play "Cycle on or off" "Cycle" ["C"] ToggleCycle;
    Click "click" Play "Metronome click on or off" "Click" ["K"] ToggleClick;
    Home "home" Move "Go to the start" "Start" ["Home"] ToStart;
    BarBack "bar-back" Move "Back one bar (cycle on: move it)" "Bar ‹" [","] BarBack;
    BarFwd "bar-fwd" Move "Forward one bar (cycle on: move it)" "Bar ›" ["."] BarFwd;
    Back "back" Move "Back one beat (notes: a grid step)" "Beat ‹" ["Left"] Back;
    Fwd "fwd" Move "Forward one beat (notes: a grid step)" "Beat ›" ["Right"] Fwd;
    BackBar "back-bar" Move "Back by bars (mark a take; notes: shorter)" "Bar ‹" ["Shift+Left"] BackBar;
    FwdBar "fwd-bar" Move "Forward by bars (mark a take; notes: longer)" "Bar ›" ["Shift+Right"] FwdBar;
    BackFine "back-fine" Move "Back a hair (10 ms)" "Fine ‹" ["Alt+Left"] BackFine;
    FwdFine "fwd-fine" Move "Forward a hair (10 ms)" "Fine ›" ["Alt+Right"] FwdFine;
    Split "split" Edit "Split at the playhead" "Split" ["S", "CommandOrControl+T"] Split;
    Join "join" Edit "Join with the next part" "Join" ["CommandOrControl+J"] Join;
    MakeGroup "group" Edit "Group the picked tracks" "Group" ["CommandOrControl+G"] GroupTracks;
    Delete "delete" Edit "Delete the selection" "Delete" ["Delete", "Backspace"] Delete;
    Undo "undo" Edit "Undo" "Undo" ["CommandOrControl+Z"] Undo;
    Redo "redo" Edit "Redo" "Redo" ["CommandOrControl+Shift+Z", "Control+Y"] Redo;
    Copy "copy" Edit "Copy the selected regions" "Copy" ["CommandOrControl+C"] Copy;
    Paste "paste" Edit "Paste at the playhead" "Paste" ["CommandOrControl+V"] Paste;
    SelectAll "select-all" Edit "Select every region" "All" ["CommandOrControl+A"] SelectAll;
    GainUp "gain-up" Edit "Gain up 1 dB (notes: velocity)" "Gain +" ["Alt+Up"] GainUp;
    GainDown "gain-down" Edit "Gain down 1 dB (notes: velocity)" "Gain −" ["Alt+Down"] GainDown;
    ZoomIn "zoom-in" View "Zoom in" "Zoom +" ["CommandOrControl+Right"] ZoomIn;
    ZoomOut "zoom-out" View "Zoom out" "Zoom −" ["CommandOrControl+Left"] ZoomOut;
    Fit "fit" View "Zoom to fit" "Fit" ["Z"] Fit;
    Taller "taller" View "Taller tracks" "Taller" ["Alt+Shift+Up"] Taller;
    Shorter "shorter" View "Shorter tracks" "Lower" ["Alt+Shift+Down"] Shorter;
    FitTracks "fit-tracks" View "Fit every track in view" "Fit all" ["Shift+Z"] FitTracks;
    Mix "mix" View "Switch between Jam and Mix" "Mix" ["X"] ToggleMix;
    Inspector "inspector" View "Inspector" "Inspect" ["I"] ToggleInspector;
    KeyMap "keys" View "This key map" "Keys" ["?"] OpenKeys;
    Note "note" Notes "Add a note" "Note" ["N"] AddNote;
    Marker "marker" Notes "Add a marker" "Marker" ["M"] AddMarker;
    NextChange "next-change" Notes "Next change since you were here" "Next" ["Shift+N"] NextChange;
    EditNotes "piano-roll" Edit "Open or close the piano roll" "Roll" ["E"] EditNotes;
    NewRegion "new-region" Edit "New MIDI region at the playhead" "Region" ["Shift+E"] NewRegion;
    NoteUp "note-up" Roll "Notes up a semitone" "Note ↑" ["Up"] NoteUp;
    NoteDown "note-down" Roll "Notes down a semitone" "Note ↓" ["Down"] NoteDown;
    OctaveUp "octave-up" Roll "Notes up an octave" "Oct ↑" ["Shift+Up"] OctaveUp;
    OctaveDown "octave-down" Roll "Notes down an octave" "Oct ↓" ["Shift+Down"] OctaveDown;
    Duplicate "duplicate-notes" Roll "Duplicate the selected notes" "Dupl." ["CommandOrControl+D"] Duplicate;
    Quantize "quantize" Roll "Quantize notes" "Quant." ["Q"] Quantize;
    PrevNote "prev-note" Roll "Select the note before" "Note ‹" ["["] PrevNote;
    NextNote "next-note" Roll "Select the next note" "Note ›" ["]"] NextNote;
    DrawNote "draw-note" Roll "Draw a note at the playhead" "Draw" ["P"] DrawNote;
}

/// Keys that stay as they are, for the panel: what, and (Mac, Windows) keys.
pub(super) const FIXED: [(&str, &str, &str); 11] = [
    ("Close, cancel or clear the selection", "Esc", "Esc"),
    ("Next control (with Shift: back)", "Tab", "Tab"),
    ("Press the control Tab is on", "Enter, Space", "Enter, Space"),
    ("Move a track, resize it or step a value (on its control)", "↑ ↓", "↑ ↓"),
    ("Drag a region: a copy", "⌥ drag", "Alt+drag"),
    ("Drag without Snap", "⌘ or ⇧ drag", "Ctrl or Shift+drag"),
    ("Add to the selection", "⌘ or ⇧ click", "Ctrl or Shift+click"),
    ("Zoom around the pointer", "⌘ wheel", "Ctrl+wheel"),
    ("Track heights", "⌥ wheel", "Alt+wheel"),
    ("Scroll sideways", "⇧ wheel", "Shift+wheel"),
    ("Quick switcher, app shortcuts", "⌘K, ⌘/", "Ctrl+K, Ctrl+/"),
];

const NAMED: [&str; 13] = [
    "Space",
    "Enter",
    "Backspace",
    "Delete",
    "Insert",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Up",
    "Down",
    "Left",
    "Right",
];
const MODS: [&str; 5] = ["CommandOrControl", "Control", "Super", "Alt", "Shift"];

/// Is `acc` spelt as `keybind::combo` spells it? Anything else never reaches `KeyBinding::new`, which panics on it.
fn spelt(acc: &str) -> bool {
    let mut parts: Vec<&str> = acc.split('+').collect();
    let Some(key) = parts.pop() else { return false };
    let one = |f: fn(&char) -> bool| {
        let mut c = key.chars();
        matches!((c.next(), c.next()), (Some(c), None) if f(&c))
    };
    let f_key = key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok());
    let known = NAMED.contains(&key)
        || key == "Plus"
        || f_key.is_some_and(|n| (1..=24).contains(&n))
        || one(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || (c.is_ascii_punctuation() && *c != '+'));
    let no_repeat = parts
        .iter()
        .enumerate()
        .all(|(i, m)| MODS.contains(m) && !parts[..i].contains(m));
    known && no_repeat
}

/// Why the room can't have `acc`: the system or the app owns it.
pub(super) fn reserved(acc: &str, mac: bool) -> Option<&'static str> {
    const APP: [&str; 8] = [
        "CommandOrControl+K",
        "CommandOrControl+/",
        "CommandOrControl+=",
        "CommandOrControl+Plus",
        "CommandOrControl+Shift+=",
        "CommandOrControl+-",
        "CommandOrControl+0",
        "Escape",
    ];
    const MAC_APP: [&str; 5] = [
        "CommandOrControl+,",
        "CommandOrControl+W",
        "CommandOrControl+Q",
        "CommandOrControl+H",
        "CommandOrControl+M",
    ];
    if acc == "Tab" || acc.ends_with("+Tab") || APP.contains(&acc) {
        return Some("the app uses it everywhere");
    }
    if mac && (MAC_APP.contains(&acc) || mac_taken(acc)) {
        return Some("macOS uses it");
    }
    if !mac && (acc == "Alt+F4" || acc.starts_with("Super+") || acc.contains("+Super+")) {
        return Some("Windows uses it");
    }
    None
}

/// An app shortcut a room key would take over while you're in a song.
pub(super) fn shadows(acc: &str) -> Option<&'static str> {
    match acc {
        "Alt+Up" => Some("Previous channel"),
        "Alt+Down" => Some("Next channel"),
        "Alt+Shift+Up" => Some("Previous unread channel"),
        "Alt+Shift+Down" => Some("Next unread channel"),
        _ => None,
    }
}

/// A default as `mac`'s keys are spelt.
fn own(acc: &str, mac: bool) -> String {
    if mac {
        acc.into()
    } else {
        acc.replace("Control+Y", "CommandOrControl+Y")
    }
}

pub(super) fn defaults(d: Do, mac: bool) -> Vec<String> {
    DEFS[d as usize].keys.iter().map(|k| own(k, mac)).collect()
}

/// The saved choice for `d`, when it is one: a list of keys (empty: none on purpose).
fn choice(saved: &BTreeMap<String, Value>, d: &Def, mac: bool) -> Option<Vec<String>> {
    let list = saved.get(d.id)?.as_array()?;
    let ok: Vec<String> = list
        .iter()
        .filter_map(Value::as_str)
        .filter(|k| spelt(k) && reserved(k, mac).is_none())
        .map(str::to_owned)
        .collect();
    // nothing in it can be used: the default, never no keys at all
    (list.is_empty() || !ok.is_empty()).then_some(ok)
}

/// Every action's keys, in `DEFS`' order: yours claim theirs first, then the defaults take what is left, so no key
/// does two things.
pub(super) fn resolve(saved: &BTreeMap<String, Value>, mac: bool) -> Vec<Vec<String>> {
    let choices: Vec<Option<Vec<String>>> = DEFS.iter().map(|d| choice(saved, d, mac)).collect();
    let mut out = vec![Vec::new(); DEFS.len()];
    let mut taken = std::collections::BTreeSet::new();
    for yours in [true, false] {
        for (i, c) in choices.iter().enumerate() {
            if c.is_some() == yours {
                let keys = c.clone().unwrap_or_else(|| defaults(DEFS[i].act, mac));
                out[i] = keys.into_iter().filter(|k| taken.insert(k.clone())).collect();
            }
        }
    }
    out
}

/// The room's keys as chosen, and what else on this computer has keys.
#[derive(Default)]
struct Room {
    saved: BTreeMap<String, Value>,
    file: Option<PathBuf>,
    /// The app's own hotkeys you set: (key, what it is).
    app: Vec<(String, &'static str)>,
}

impl Global for Room {}

fn saved(cx: &App) -> BTreeMap<String, Value> {
    cx.try_global::<Room>().map_or_else(BTreeMap::new, |r| r.saved.clone())
}

/// Reads your keys at start-up (a damaged file is set aside and the defaults apply) and binds them.
pub(crate) fn load(dir: &Path, app: &Keys, cx: &mut App) {
    let file = dir.join("jamkeys.json");
    let saved = crate::rooms::read_json(&file);
    cx.set_global(Room {
        saved,
        file: Some(file),
        app: Vec::new(),
    });
    set_app_keys(cx, app);
    bind(cx);
}

pub(crate) fn set_app_keys(cx: &mut App, k: &Keys) {
    let mut app: Vec<(String, &'static str)> = crate::keys::HOTKEYS
        .iter()
        .filter_map(|(a, label)| Some((k.global.get(*a)?.clone(), *label)))
        .collect();
    app.extend(k.ptt.clone().map(|p| (p, "Hold to talk")));
    cx.default_global::<Room>().app = app;
}

/// Binds the room's keys, dropping the ones it had: everyone else's bindings stay as they were.
pub(super) fn bind(cx: &mut App) {
    let keep: Vec<KeyBinding> = cx
        .key_bindings()
        .borrow()
        .bindings()
        .filter(|b| !b.action().name().starts_with("jam::"))
        .cloned()
        .collect();
    cx.clear_key_bindings();
    cx.bind_keys(keep);
    let keys = resolve(&saved(cx), MAC);
    // a key GPUI can't read is left out, never a panic (every saved one was checked by `spelt`)
    let binding = |key: &str, action: Box<dyn Action>, ctx: &str| {
        let ctx = KeyBindingContextPredicate::parse(ctx).ok()?;
        KeyBinding::load(key, action, Some(ctx.into()), false, None, cx).ok()
    };
    let mut room: Vec<KeyBinding> = binding("escape", Box::new(act::Escape), "Jam && !Menu")
        .into_iter()
        .collect();
    for (d, keys) in DEFS.iter().zip(keys) {
        // a plain letter never fires while you type, and nothing but the map's own key runs under the map
        let mut ctx = "Jam && !TextInput && !Editor && !Menu".to_owned();
        if d.act != Do::KeyMap {
            ctx.push_str(" && !KeyMap");
        }
        if d.group == Group::Roll {
            ctx.push_str(" && Roll");
        }
        for k in keys {
            // Space and Enter press the control Tab is on (the room says so with `Tabbed`); one that only slides or
            // steps (`Slider`) has nothing to press, so there they do the room's thing
            let ctx = match k.as_str() {
                "Space" | "Enter" => {
                    room.extend(binding(&gpui_key(&k, MAC), (d.action)(), "Jam > Slider"));
                    format!("{ctx} && !Tabbed")
                }
                _ => ctx.clone(),
            };
            room.extend(binding(&gpui_key(&k, MAC), (d.action)(), &ctx));
        }
    }
    cx.bind_keys(room);
}

/// An accelerator as GPUI reads it.
fn gpui_key(acc: &str, mac: bool) -> String {
    let mut parts: Vec<&str> = acc.split('+').collect();
    let key = parts.pop().unwrap_or_default();
    let mut out: String = parts
        .iter()
        .map(|m| match *m {
            "CommandOrControl" if mac => "cmd-",
            "CommandOrControl" | "Control" => "ctrl-",
            "Super" => "cmd-",
            "Alt" => "alt-",
            _ => "shift-",
        })
        .collect();
    match key {
        "Plus" => out.push('+'),
        k => out.push_str(&k.to_ascii_lowercase()),
    }
    out
}

/// An accelerator as people read it.
pub(super) fn shown(acc: &str, mac: bool) -> String {
    let text = combo_text(Some(acc), mac);
    match text.strip_suffix("Plus") {
        Some(mods) => format!("{mods}+"),
        None => text,
    }
}

/// All of an action's keys, as text (empty: none).
pub(super) fn text(keys: &[String], mac: bool) -> String {
    keys.iter().map(|k| shown(k, mac)).collect::<Vec<_>>().join(", ")
}

/// The keys `d` has now, for a menu's hint.
pub(super) fn hint(cx: &App, d: Do) -> String {
    text(&resolve(&saved(cx), MAC)[d as usize], MAC)
}

/// A button's name with its keys: "Play or stop (Space)".
pub(super) fn tip(cx: &App, words: &str, d: Do) -> String {
    match hint(cx, d).as_str() {
        "" => words.to_owned(),
        k => format!("{words} ({k})"),
    }
}

/// The room's actions that have `acc` now, in words.
pub(crate) fn users(cx: &App, acc: &str) -> Vec<&'static str> {
    resolve(&saved(cx), MAC)
        .iter()
        .zip(DEFS)
        .filter(|(keys, _)| keys.iter().any(|k| k == acc))
        .map(|(_, d)| d.words)
        .collect()
}

/// The app's hotkey on `acc`, when you set one there.
pub(super) fn app_user(cx: &App, acc: &str) -> Option<&'static str> {
    cx.try_global::<Room>()?
        .app
        .iter()
        .find(|(k, _)| k == acc)
        .map(|(_, w)| *w)
}

/// Every action's keys now.
pub(super) fn now(cx: &App) -> Vec<Vec<String>> {
    resolve(&saved(cx), MAC)
}

/// Has `d` other keys than it came with?
pub(super) fn changed(keys: &[Vec<String>], d: Do) -> bool {
    keys[d as usize] != defaults(d, MAC)
}

/// The saved choices with `acc` moved to `d` (from whatever had it).
fn assigned(mut saved: BTreeMap<String, Value>, d: Do, acc: &str) -> BTreeMap<String, Value> {
    let keys = resolve(&saved, MAC);
    for (other, k) in DEFS.iter().zip(&keys) {
        if other.act != d && k.iter().any(|k| k == acc) {
            let left: Vec<&String> = k.iter().filter(|k| *k != acc).collect();
            saved.insert(other.id.into(), json!(left));
        }
    }
    saved.insert(DEFS[d as usize].id.into(), json!([acc]));
    tidy(saved)
}

/// The saved choices with `d` back on its own keys, taken from whatever has them.
fn defaulted(mut saved: BTreeMap<String, Value>, d: Do) -> BTreeMap<String, Value> {
    let back = defaults(d, MAC);
    let keys = resolve(&saved, MAC);
    for (other, k) in DEFS.iter().zip(&keys) {
        if other.act != d && k.iter().any(|k| back.contains(k)) {
            let left: Vec<&String> = k.iter().filter(|k| !back.contains(k)).collect();
            saved.insert(other.id.into(), json!(left));
        }
    }
    saved.remove(DEFS[d as usize].id);
    tidy(saved)
}

/// Drops the choices that say what the default says.
fn tidy(mut saved: BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    for d in DEFS {
        if saved.get(d.id) == Some(&json!(defaults(d.act, MAC))) {
            saved.remove(d.id);
        }
    }
    saved
}

fn write(file: &Path, saved: &BTreeMap<String, Value>) -> io::Result<()> {
    crate::rooms::write_atomic(file, &serde_json::to_vec_pretty(saved)?)
}

/// Uses `new` from now on; the answer is what to say on screen when it couldn't be kept (else nothing).
fn keep(cx: &mut App, new: BTreeMap<String, Value>) -> String {
    let mut said = String::new();
    cx.default_global::<Room>();
    cx.update_global::<Room, _>(|r, _| {
        r.saved = new;
        if let Some(f) = &r.file
            && let Err(e) = write(f, &r.saved)
        {
            tracing::warn!("saving the jam room's keys: {e}");
            said = format!("Couldn't save the jam room's keys on this computer: {e}");
        }
    });
    bind(cx);
    cx.refresh_windows();
    said
}

/// Puts `acc` on `d`, at once in every window.
pub(super) fn assign(cx: &mut App, d: Do, acc: &str) -> String {
    let new = assigned(saved(cx), d, acc);
    keep(cx, new)
}

/// `d` back to its own keys.
pub(super) fn reset(cx: &mut App, d: Do) -> String {
    let new = defaulted(saved(cx), d);
    keep(cx, new)
}

/// Everything back as it came; names the file holds that this version doesn't know stay.
pub(super) fn reset_all(cx: &mut App) -> String {
    let mut new = saved(cx);
    new.retain(|id, _| !DEFS.iter().any(|d| d.id == id));
    keep(cx, new)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn saved(v: Value) -> BTreeMap<String, Value> {
        serde_json::from_value(v).unwrap()
    }

    fn of(keys: &[Vec<String>], d: Do) -> Vec<&str> {
        keys[d as usize].iter().map(String::as_str).collect()
    }

    #[test]
    fn the_table_is_whole() {
        for mac in [true, false] {
            let mut keys = std::collections::BTreeSet::new();
            let mut ids = std::collections::BTreeSet::new();
            for (i, d) in DEFS.iter().enumerate() {
                assert_eq!(d.act as usize, i, "{}: DEFS is in Do's order", d.id);
                assert!(ids.insert(d.id), "{} twice", d.id);
                assert!(!d.words.is_empty() && !d.short.is_empty());
                assert!(Group::ALL.contains(&d.group));
                assert!(d.short.chars().count() <= 7, "{} fits a key cap", d.short);
                for k in defaults(d.act, mac) {
                    assert!(spelt(&k), "{k}");
                    assert_eq!(reserved(&k, mac), None, "{k}");
                    assert!(keys.insert(k.clone()), "{k} does two things");
                }
            }
        }
    }

    /// The keys the room had before the table, by hand.
    #[test]
    fn the_defaults_are_the_keys_the_room_had() {
        let mac: Vec<String> = resolve(&BTreeMap::new(), true)
            .iter()
            .flatten()
            .map(|k| gpui_key(k, true))
            .collect();
        let had = "space r enter home c , . left right shift-left shift-right alt-left alt-right cmd-right cmd-left z s \
                   cmd-t cmd-j cmd-g delete backspace cmd-z cmd-shift-z ctrl-y cmd-a alt-up alt-down n shift-n m x i k \
                   alt-shift-up alt-shift-down shift-z cmd-c cmd-v ? \
                   e shift-e up down shift-up shift-down cmd-d q [ ] p";
        let mut had: Vec<&str> = had.split_whitespace().collect();
        let mut got: Vec<&str> = mac.iter().map(String::as_str).collect();
        had.sort_unstable();
        got.sort_unstable();
        assert_eq!(got, had);
        let win = resolve(&BTreeMap::new(), false);
        assert_eq!(gpui_key(&win[Do::Redo as usize][1], false), "ctrl-y");
        assert_eq!(gpui_key(&win[Do::Undo as usize][0], false), "ctrl-z");
    }

    #[test]
    fn a_key_taken_over_leaves_the_other_action_without_it() {
        let s = assigned(BTreeMap::new(), Do::Record, "S");
        let k = resolve(&s, MAC);
        assert_eq!(of(&k, Do::Record), ["S"]);
        assert_eq!(of(&k, Do::Split), ["CommandOrControl+T"], "keeps its other key");
        let s = assigned(s, Do::Record, "Space");
        assert!(of(&resolve(&s, MAC), Do::Play).is_empty(), "left without a key");
        assert!(changed(&resolve(&s, MAC), Do::Play));
        // Play gets its key back from Record, which then has none
        let s = defaulted(s, Do::Play);
        let k = resolve(&s, MAC);
        assert_eq!(of(&k, Do::Play), ["Space"]);
        assert_eq!(of(&k, Do::Record), [""; 0]);
        // a choice that says the default is no choice
        let s = assigned(s, Do::Record, "R");
        assert!(!s.contains_key("record"));
    }

    #[test]
    fn a_damaged_or_hand_edited_file_never_loses_a_key_or_crashes() {
        let s = saved(json!({
            "play": "p",
            "record": ["shift-", "Alt+Alt+A", "ü", "Tab"],
            "undo": [],
            "split": ["F5", 3, "nonsense"],
            "join": ["F5"],
            "from-a-newer-version": ["Y"],
        }));
        let k = resolve(&s, MAC);
        assert_eq!(of(&k, Do::Play), ["Space"], "not a list: the default");
        assert_eq!(of(&k, Do::Record), ["R"], "nothing usable: the default");
        assert_eq!(of(&k, Do::Undo), [""; 0], "empty on purpose");
        assert_eq!(of(&k, Do::Split), ["F5"]);
        assert_eq!(
            of(&k, Do::Join),
            [""; 0],
            "one key twice: the first in the table has it"
        );
        // your choice beats another action's default, whatever the table's order
        let k = resolve(&saved(json!({ "next-change": ["Space"] })), MAC);
        assert_eq!(of(&k, Do::Play), [""; 0]);
        assert_eq!(of(&k, Do::NextChange), ["Space"]);
    }

    #[test]
    fn the_system_and_the_apps_keys_are_refused() {
        assert!(reserved("CommandOrControl+K", true).is_some());
        assert!(reserved("Shift+Tab", false).is_some());
        assert!(reserved("CommandOrControl+Q", true).is_some());
        assert!(reserved("CommandOrControl+Q", false).is_none());
        assert!(reserved("Alt+F4", false).is_some());
        assert!(reserved("CommandOrControl+T", true).is_none());
    }

    #[test]
    fn keys_read_right_for_each_computer() {
        assert_eq!(shown("CommandOrControl+Shift+Z", true), "⌘⇧Z");
        assert_eq!(shown("CommandOrControl+Shift+Z", false), "Ctrl+Shift+Z");
        assert_eq!(shown("CommandOrControl+Plus", false), "Ctrl++");
        assert_eq!(text(&defaults(Do::Split, true), true), "S, ⌘T");
    }
}

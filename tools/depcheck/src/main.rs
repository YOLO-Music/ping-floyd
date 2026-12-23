//! The ADR-020 dependency rule (plus ADR-010: only `pf-desktop` reaches `gpui`, and ADR-051: where `unsafe_code` may
//! be allowed). Fails on an edge between our crates the rule doesn't allow, and on a source file over 1,000 lines
//! (ADR-027).
use std::collections::BTreeSet;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::Value;

/// (crate, the crates of ours it may depend on). `pf-desktop` may use any.
const ALLOWED: &[(&str, &[&str])] = &[
    ("pf-proto", &[]),
    ("pf-dsp", &[]),
    ("pf-files", &[]),
    ("pf-core", &["pf-proto", "pf-files"]),
    ("pf-audio", &["pf-dsp", "pf-plugins"]),
    ("pf-audio-io", &["pf-audio"]),
    ("pf-plugins", &[]),
    ("pf-rtc", &["pf-audio", "pf-proto"]),
    // pf-files: the jam engine decodes songs (#1065); pf-capture: Add app's sound plays into an aux slot (#979)
    (
        "pf-engine",
        &["pf-audio", "pf-audio-io", "pf-plugins", "pf-files", "pf-capture"],
    ),
    ("pf-capture", &[]),
    ("pf-mac", &[]),
    ("pf-win", &[]),
    ("pf-midi", &[]), // midir (MIT): the MIDI pedal's input (#985)
    ("pf-relay", &["pf-proto"]),
    ("pf-wasm", &["pf-core", "pf-proto", "pf-rtc"]),
    ("depcheck", &[]),
    ("bench", &["pf-engine"]),
];

/// The crates whose source may say `allow(unsafe_code)` (ADR-051).
const UNSAFE_OK: &[&str] = &[
    "pf-audio-io",
    "pf-plugins",
    "pf-rtc",
    "pf-capture",
    "pf-mac",
    "pf-win",
    "pf-engine",
];

/// Single files elsewhere that may allow `unsafe_code`, each one OS call (ADR-051).
const UNSAFE_FILES: &[&str] = &[
    "apps/desktop/src/widgets/a11y.rs",         // Win32 SystemParametersInfoW
    "apps/desktop/src/platform/win_taskbar.rs", // the taskbar overlay icon and flash
    "apps/desktop/src/platform/win.rs", // the Windows tray: Shell_NotifyIcon, a menu, hiding the windows (#1082)
    "apps/desktop/src/single_instance.rs", // Win32 named mutex + finding the first window (#1081)
    "apps/desktop/src/platform/win_toast.rs", // the toast thread's CoInitializeEx
];

/// A source file's most lines, not counting its `#[cfg(test)]` modules (ADR-027; ADR-022's ~600 stays the aim).
const MAX_LINES: usize = 1_000;

/// Files still over it (#1452), each with why. One that fits again, or is gone, fails the check until it's taken off.
const LONG_FILES: &[(&str, &str)] = &[
    (
        "crates/pf-core/src/jam/rules/change.rs",
        "#1452: `jam_change` is one function, read side by side with rules.ts",
    ),
    (
        "crates/pf-relay/src/rules/jam/change.rs",
        "#1452: `jam_change` is one function, read side by side with rules.ts",
    ),
];

/// The controls `widgets/` has: a view arranges them and doesn't build its own (ADR-027).
const CONTROL_ROLES: [&str; 7] = [
    "Button",
    "Switch",
    "RadioButton",
    "CheckBox",
    "Slider",
    "Tab",
    "MenuItem",
];

/// How many each view still builds by hand: rows, tiles and lamps with a face of their own. More fails; a file with
/// none left comes off.
const OWN_CONTROLS: &[(&str, usize)] = &[
    ("apps/desktop/src/mixer/friends.rs", 1),
    ("apps/desktop/src/mixer/rows.rs", 4),
    ("apps/desktop/src/mixer/settings.rs", 3),
    ("apps/desktop/src/mixer/slots.rs", 3),
    ("apps/desktop/src/mixer/song.rs", 2),
    ("apps/desktop/src/mixer/strip.rs", 2),
    ("apps/desktop/src/views/board.rs", 5), // the tabs, a sound tile and its ×, a preview and Added
    ("apps/desktop/src/views/call_view/mod.rs", 6),
    ("apps/desktop/src/views/chat.rs", 4),
    ("apps/desktop/src/views/chat/row.rs", 5),
    ("apps/desktop/src/views/events.rs", 3),
    ("apps/desktop/src/views/find.rs", 2),
    ("apps/desktop/src/views/frame.rs", 2),
    ("apps/desktop/src/views/inbox.rs", 2),
    ("apps/desktop/src/views/ingame.rs", 1),
    ("apps/desktop/src/views/jam/bar.rs", 2),
    ("apps/desktop/src/views/jam/groups/head.rs", 2),
    ("apps/desktop/src/views/jam/heads.rs", 2),
    ("apps/desktop/src/views/jam/inspector.rs", 1),
    ("apps/desktop/src/views/jam/keys_board.rs", 1),
    ("apps/desktop/src/views/jam/labels.rs", 3),
    ("apps/desktop/src/views/jam/lcd.rs", 1),
    ("apps/desktop/src/views/jam/members.rs", 1),
    ("apps/desktop/src/views/jam/notes/pins.rs", 3),
    ("apps/desktop/src/views/jam/render.rs", 1),
    ("apps/desktop/src/views/jam/roll/view.rs", 1),
    ("apps/desktop/src/views/jam/status.rs", 1),
    ("apps/desktop/src/views/jam/track.rs", 2),
    ("apps/desktop/src/views/join.rs", 4),
    ("apps/desktop/src/views/news.rs", 1),
    ("apps/desktop/src/views/settings/magic.rs", 1),
    ("apps/desktop/src/views/own_dialogs.rs", 3), // a name colour, the font field, the picture button
    ("apps/desktop/src/views/people.rs", 5),
    ("apps/desktop/src/views/player.rs", 3),
    ("apps/desktop/src/views/rail.rs", 2),
    ("apps/desktop/src/views/settings/app.rs", 2),
    ("apps/desktop/src/views/share.rs", 1),
    ("apps/desktop/src/views/share/buttons.rs", 1),
    ("apps/desktop/src/views/share/stage.rs", 3),
    ("apps/desktop/src/views/phone.rs", 4),
    ("apps/desktop/src/views/shortcuts.rs", 1),
    ("apps/desktop/src/views/stickers.rs", 1), // a sticker to send, as the GIF beside it
    ("apps/desktop/src/views/viewer.rs", 2),   // the bar's Copy link, and the round × on the picture
];

fn bad_controls(sources: &[(String, String)], own: &[(&str, usize)]) -> Vec<String> {
    let mut bad = Vec::new();
    let mut found = BTreeSet::new();
    for (path, source) in sources {
        let view = path.starts_with("apps/desktop/src/views/") || path.starts_with("apps/desktop/src/mixer/");
        if !view || !limited(path, source) {
            continue;
        }
        let n: usize = beside_tests(source)
            .iter()
            .map(|l| {
                CONTROL_ROLES
                    .iter()
                    .filter(|r| l.contains(&format!(".role(Role::{r})")))
                    .count()
            })
            .sum();
        if n == 0 {
            continue;
        }
        found.insert(path.as_str());
        let allowed = own.iter().find(|(p, _)| p == path).map_or(0, |(_, n)| *n);
        if n > allowed {
            bad.push(format!(
                "{path}: builds {n} clickable controls of its own, {allowed} listed: use widgets/, or list it in \
                 depcheck's OWN_CONTROLS"
            ));
        }
    }
    let gone = own.iter().filter(|(p, _)| !found.contains(p));
    bad.extend(gone.map(|(p, _)| format!("{p}: builds no control of its own: take it off OWN_CONTROLS")));
    bad
}

/// GPUI leaves a child's text out of the accessibility tree: a status or an alert with no label is silent (#1399).
/// shortcut: reads rustfmt's builder chain, not the syntax tree; `chip` and `problem_line` are the helpers that label.
fn silent_lines(sources: &[(String, String)]) -> Vec<String> {
    let indent = |l: &str| l.len() - l.trim_start().len();
    let mut bad = Vec::new();
    for (path, source) in sources
        .iter()
        .filter(|(p, s)| p.starts_with("apps/desktop/src/") && limited(p, s))
    {
        let lines = beside_tests(source);
        for (i, line) in lines.iter().enumerate() {
            if !line.contains(".role(Role::Status)") && !line.contains(".role(Role::Alert)") {
                continue;
            }
            let inside = |l: &&&str| {
                indent(l) > indent(line) || indent(l) == indent(line) && l.trim_start().starts_with(['.', ')', '/'])
            };
            // the chain: the calls and their arguments around the line, and the line that opens it
            let before = lines.iter().take(i).rev().take_while(inside).count();
            let after = lines.iter().skip(i + 1).take_while(inside).count();
            let from = (i - before).saturating_sub(1);
            let labelled = lines
                .iter()
                .skip(from)
                .take(i + after + 1 - from)
                .any(|l| ["aria_label(", "chip(", "problem_line("].iter().any(|w| l.contains(w)));
            if !labelled {
                bad.push(format!(
                    "{path}: `{}` has no aria_label, so it says nothing to a screen reader",
                    line.trim()
                ));
            }
        }
    }
    bad
}

/// What `source` has beside its `#[cfg(test)]` modules (rustfmt's layout: a module ends at its own indent's `}`).
fn lines_beside_tests(source: &str) -> usize {
    beside_tests(source).len()
}

fn beside_tests(source: &str) -> Vec<&str> {
    let lines: Vec<&str> = source.lines().collect();
    let (mut out, mut i) = (Vec::new(), 0);
    while let Some(line) = lines.get(i) {
        i += 1;
        if line.trim() != "#[cfg(test)]" {
            out.push(*line);
            continue;
        }
        let mut item = i;
        while lines
            .get(item)
            .is_some_and(|l| l.trim_start().starts_with("#[") || l.trim_start().starts_with("//"))
        {
            item += 1;
        }
        let head = lines.get(item).copied().unwrap_or_default();
        let code = head.trim_start();
        if !(code.starts_with("mod ") || code.starts_with("pub") && code.contains(" mod ")) {
            out.push(*line);
            continue;
        }
        let end = format!("{}}}", &head[..head.len() - code.len()]);
        i = if code.ends_with('{') {
            lines
                .iter()
                .skip(item + 1)
                .position(|l| *l == end)
                .map_or(lines.len(), |n| item + 2 + n)
        } else {
            item + 1
        };
    }
    out
}

/// Whether a repo path is a source file the limit is for: not tests (a `tests/` or `test/` folder, or a test module's own file,
/// `tests.rs` or `*_tests.rs`) and not generated.
fn limited(path: &str, source: &str) -> bool {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    ["rs", "ts", "js", "mjs", "svelte", "css"].contains(&ext)
        && !dir.split('/').any(|d| d == "tests" || d == "test")
        && name != "tests.rs"
        && !name.ends_with("_tests.rs")
        && !source
            .lines()
            .take(3)
            .any(|l| l.contains("@generated") || l.contains("This file was generated"))
}

/// What's wrong with the sizes of `files` ((repo path, text)) under the exception list `long`.
fn bad_sizes(files: &[(String, String)], long: &[(&str, &str)]) -> Vec<String> {
    let mut bad = Vec::new();
    let mut over = HashSet::new();
    for (path, source) in files {
        let n = lines_beside_tests(source);
        if n > MAX_LINES && limited(path, source) {
            over.insert(path.as_str());
            if !long.iter().any(|(p, _)| p == path) {
                bad.push(format!(
                    "{path}: {n} lines without its tests, over {MAX_LINES}: split it by what it owns"
                ));
            }
        }
    }
    bad.extend(
        long.iter()
            .filter(|(p, _)| !over.contains(p))
            .map(|(p, _)| format!("{p}: no longer over {MAX_LINES} lines: take it off depcheck's LONG_FILES")),
    );
    bad
}

/// The repo's tracked files under Next's folders, with their text.
fn sources() -> Result<Vec<(String, String)>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = Command::new("git")
        .args(["ls-files", "-z", "--", "crates", "apps", "tools"])
        .current_dir(&root)
        .output()?;
    if !out.status.success() {
        bail!("git ls-files failed");
    }
    Ok(String::from_utf8(out.stdout)?
        .split_terminator('\0')
        // a binary file isn't text, and a deleted one isn't there
        .filter_map(|p| Some((p.to_string(), std::fs::read_to_string(root.join(p)).ok()?)))
        .collect())
}

/// Edges between our crates that the table forbids, as "a -> b".
fn bad_edges(pairs: &[(String, Vec<String>)]) -> Vec<String> {
    let allowed: HashMap<_, _> = ALLOWED.iter().copied().collect();
    let ours: HashSet<_> = pairs.iter().map(|(n, _)| n.as_str()).collect();
    let mut bad = Vec::new();
    for (name, deps) in pairs {
        if name == "pf-desktop" {
            continue;
        }
        let Some(ok) = allowed.get(name.as_str()) else {
            bad.push(format!("{name}: not in the ADR-020 table"));
            continue;
        };
        bad.extend(
            deps.iter()
                .filter(|d| ours.contains(d.as_str()) && !ok.contains(&d.as_str()))
                .map(|d| format!("{name} -> {d}")),
        );
    }
    bad
}

/// Workspace members (other than `pf-desktop`) from which `gpui` is reachable. `graph` maps a package to its
/// dependencies, transitively complete: this is the whole resolved graph, not just direct parents.
fn gpui_leaks<'a>(members: &[&'a str], graph: &HashMap<String, Vec<String>>) -> Vec<&'a str> {
    let reaches = |start: &str| {
        let mut seen = HashSet::new();
        let mut todo = vec![start.to_string()];
        while let Some(n) = todo.pop() {
            if n == "gpui" {
                return true;
            }
            if seen.insert(n.clone()) {
                todo.extend(graph.get(&n).cloned().unwrap_or_default());
            }
        }
        false
    };
    members
        .iter()
        .copied()
        .filter(|m| *m != "pf-desktop" && reaches(m))
        .collect()
}

/// Source files under `dir` that allow `unsafe_code`.
fn allows_unsafe(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().any(|e| {
        let p = e.path();
        if p.is_dir() {
            allows_unsafe(&p)
        } else {
            p.extension().is_some_and(|x| x == "rs")
                && !UNSAFE_FILES.iter().any(|f| p.ends_with(f))
                && std::fs::read_to_string(&p).is_ok_and(|t| t.contains("allow(unsafe_code)"))
        }
    })
}

fn main() -> Result<()> {
    let out = Command::new("cargo")
        .args(["metadata", "--format-version", "1"])
        .output()?;
    if !out.status.success() {
        bail!("cargo metadata failed");
    }
    let meta: Value = serde_json::from_slice(&out.stdout)?;
    let members: HashSet<&str> = meta["workspace_members"]
        .as_array()
        .context("no members")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut name_of = HashMap::new();
    let mut ours = Vec::new();
    for p in meta["packages"].as_array().context("no packages")? {
        let (id, name) = (
            p["id"].as_str().context("no id")?,
            p["name"].as_str().context("no name")?,
        );
        name_of.insert(id, name);
        if members.contains(id) {
            ours.push((
                name.to_string(),
                p["dependencies"]
                    .as_array()
                    .context("no deps")?
                    .iter()
                    .filter_map(|d| d["name"].as_str().map(String::from))
                    .collect::<Vec<_>>(),
                p["manifest_path"].as_str().context("no path")?,
            ));
        }
    }
    let mut graph: HashMap<String, Vec<String>> = HashMap::new();
    for n in meta["resolve"]["nodes"].as_array().context("no resolve")? {
        let name = name_of[n["id"].as_str().context("no node id")?].to_string();
        let deps = n["dependencies"]
            .as_array()
            .context("no node deps")?
            .iter()
            .filter_map(Value::as_str)
            .map(|d| name_of[d].to_string())
            .collect();
        graph.insert(name, deps);
    }
    let pairs: Vec<_> = ours.iter().map(|(n, d, _)| (n.clone(), d.clone())).collect();
    let mut bad = bad_edges(&pairs);
    let names: Vec<&str> = ours.iter().map(|(n, _, _)| n.as_str()).collect();
    bad.extend(
        gpui_leaks(&names, &graph)
            .iter()
            .map(|m| format!("{m} reaches gpui (ADR-010)")),
    );
    for (name, _, manifest) in &ours {
        let dir = Path::new(manifest).parent().context("manifest dir")?;
        if name != "depcheck" && !UNSAFE_OK.contains(&name.as_str()) && allows_unsafe(dir) {
            bad.push(format!("{name} allows unsafe_code (ADR-051)"));
        }
    }
    let sources = sources()?;
    bad.extend(bad_sizes(&sources, LONG_FILES));
    bad.extend(bad_controls(&sources, OWN_CONTROLS));
    bad.extend(silent_lines(&sources));
    if !bad.is_empty() {
        bail!("architecture rule broken:\n{}", bad.join("\n"));
    }
    eprintln!("depcheck: ok ({} crates)", ours.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(n: &str, d: &[&str]) -> (String, Vec<String>) {
        (n.into(), d.iter().map(|x| (*x).into()).collect())
    }

    #[test]
    fn edges() {
        let ok = [pair("pf-core", &["pf-proto", "serde"]), pair("pf-proto", &[])];
        assert_eq!(bad_edges(&ok), Vec::<String>::new());
        let bad = [pair("pf-core", &["pf-audio"]), pair("pf-audio", &[])];
        assert_eq!(bad_edges(&bad), ["pf-core -> pf-audio"]);
        let io = [pair("pf-audio-io", &["pf-plugins"]), pair("pf-plugins", &[])];
        assert_eq!(bad_edges(&io), ["pf-audio-io -> pf-plugins"]);
    }

    #[test]
    fn gpui_only_for_desktop() {
        let g: HashMap<String, Vec<String>> = [
            ("pf-desktop", vec!["gpui_platform"]),
            ("pf-core", vec!["gpui_platform"]),
            ("gpui_platform", vec!["gpui"]),
            ("gpui", vec![]),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.into_iter().map(String::from).collect()))
        .collect();
        assert_eq!(gpui_leaks(&["pf-desktop", "pf-core"], &g), ["pf-core"]);
    }

    #[test]
    fn test_modules_dont_count() {
        assert_eq!(
            lines_beside_tests("a\n#[cfg(test)]\nmod tests {\n    fn f() {\n    }\n}\nb\n"),
            2
        );
        assert_eq!(lines_beside_tests("a\n#[cfg(test)]\n#[allow(x)]\nmod tests;\nb\n"), 2);
        assert_eq!(
            lines_beside_tests("mod m {\n    #[cfg(test)]\n    mod t {\n        x\n    }\n}\n"),
            2
        );
        // a test-only function is not a module
        assert_eq!(lines_beside_tests("#[cfg(test)]\nfn f() {}\n"), 2);
    }

    #[test]
    fn a_view_that_builds_another_control_of_its_own_is_said() {
        let path = "apps/desktop/src/views/x.rs";
        let file = |t: &str| vec![(path.to_string(), t.to_string())];
        let two = ".role(Role::Button)\n.role(Role::Switch)\n#[cfg(test)]\nmod t {\n.role(Role::Tab)\n}\n";
        assert_eq!(bad_controls(&file(two), &[(path, 2)]), Vec::<String>::new());
        assert_eq!(bad_controls(&file(two), &[(path, 1)]).len(), 1);
        assert_eq!(bad_controls(&file("fn f() {}\n"), &[(path, 1)]).len(), 1);
    }

    #[test]
    fn a_status_with_no_label_is_said() {
        let file = |t: &str| vec![("apps/desktop/src/views/x.rs".to_string(), t.to_string())];
        let said = "div()\n    .role(Role::Status)\n    .aria_label(t)\n    .child(t)\n";
        assert_eq!(silent_lines(&file(said)), Vec::<String>::new());
        let helper = "    problem_line(a, b, c)\n        .role(Role::Alert),\n";
        assert_eq!(silent_lines(&file(helper)), Vec::<String>::new());
        let arm = "    A => div().role(Role::Status).child(t),\n    B => div()\n        .aria_label(t),\n";
        assert_eq!(silent_lines(&file(arm)).len(), 1);
        // the label on the next element over is not its own
        let silent = "div()\n    .role(Role::Status)\n    .child(t)\ndiv()\n    .aria_label(t)\n";
        assert_eq!(silent_lines(&file(silent)).len(), 1);
    }

    #[test]
    fn long_files() {
        let long = "x\n".repeat(MAX_LINES + 1);
        let file = |p: &str, t: &str| vec![(p.to_string(), t.to_string())];
        assert_eq!(bad_sizes(&file("crates/a/src/b.rs", &long), &[]).len(), 1);
        assert_eq!(
            bad_sizes(&file("crates/a/src/b.rs", &long), &[("crates/a/src/b.rs", "")]),
            Vec::<String>::new()
        );
        // listed but short, or gone
        assert_eq!(
            bad_sizes(&file("crates/a/src/b.rs", "x\n"), &[("crates/a/src/b.rs", "")]).len(),
            1
        );
        assert_eq!(bad_sizes(&[], &[("gone.rs", "")]).len(), 1);
        for skipped in [
            "crates/a/tests/b.rs",
            "crates/a/src/tests.rs",
            "crates/a/src/b_tests.rs",
            "apps/x.json",
        ] {
            assert_eq!(bad_sizes(&file(skipped, &long), &[]), Vec::<String>::new(), "{skipped}");
        }
        let generated = format!("// This file was generated by ts-rs.\n{long}");
        assert_eq!(
            bad_sizes(&file("apps/web/src/a.ts", &generated), &[]),
            Vec::<String>::new()
        );
    }
}

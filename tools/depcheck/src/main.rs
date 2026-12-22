//! The ADR-020 dependency rule (plus ADR-010: only `pf-desktop` reaches `gpui`, and ADR-051: where `unsafe_code` may
//! be allowed). Fails on an edge between our crates the rule doesn't allow, and on a source file over 1,000 lines
//! (ADR-027).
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
        "apps/desktop/src/mixer/mod.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/mixer/strip.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/call_view/mod.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/chat.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/files.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/jam/mix.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/jam/mod.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/jam/model.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/jam/notes.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/jam/rec.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/join.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/mod.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/notify/mod.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/settings.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/share.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/views/shortcuts.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "apps/desktop/src/widgets/editor.rs",
        "#1452: a UI file, split after its controls move to the library",
    ),
    (
        "crates/pf-core/src/jam/rules/change.rs",
        "#1452: `jam_change` is one function, read side by side with rules.ts",
    ),
    (
        "crates/pf-core/src/jam/state.rs",
        "#1452: split once the open branches editing it have merged",
    ),
    (
        "crates/pf-core/src/jam/state/transfer.rs",
        "#1452: not split yet, goes with jam/state.rs",
    ),
    (
        "crates/pf-core/src/mixer/mod.rs",
        "#1452: split once the mixer work under way has merged",
    ),
    (
        "crates/pf-core/src/store.rs",
        "#1452: split once the open branches editing it have merged",
    ),
    (
        "crates/pf-relay/src/room.rs",
        "#1452: split once the relay work under way has merged",
    ),
    (
        "crates/pf-relay/src/rules/chat.rs",
        "#1452: split once the relay work under way has merged",
    ),
    (
        "crates/pf-relay/src/rules/jam.rs",
        "#1452: split once the relay work under way has merged",
    ),
    (
        "crates/pf-relay/src/rules/text.rs",
        "#1452: split once the relay work under way has merged",
    ),
    ("crates/pf-rtc/src/files.rs", "#1452: not split yet"),
    ("crates/pf-wasm/src/calls.rs", "#1452: not split yet"),
];

/// What `source` has beside its `#[cfg(test)]` modules (rustfmt's layout: a module ends at its own indent's `}`).
fn lines_beside_tests(source: &str) -> usize {
    let lines: Vec<&str> = source.lines().collect();
    let (mut count, mut i) = (0, 0);
    while let Some(line) = lines.get(i) {
        i += 1;
        if line.trim() != "#[cfg(test)]" {
            count += 1;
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
            count += 1;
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
    count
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
    bad.extend(bad_sizes(&sources()?, LONG_FILES));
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

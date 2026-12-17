//! The ADR-020 dependency rule (plus ADR-010: only `pf-desktop` reaches `gpui`, and ADR-051: where `unsafe_code` may
//! be allowed). Fails on an edge between our crates the rule doesn't allow.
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
    if !bad.is_empty() {
        bail!("dependency rule broken:\n{}", bad.join("\n"));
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
}

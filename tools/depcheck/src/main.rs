//! The ADR-020 dependency rule: fails on a path-dependency edge between our crates that the rule doesn't allow.
use std::collections::HashMap;
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::Value;

/// (crate, the crates of ours it may depend on). `pf-desktop` may use any.
const ALLOWED: &[(&str, &[&str])] = &[
    ("pf-proto", &[]),
    ("pf-dsp", &[]),
    ("pf-core", &["pf-proto"]),
    ("pf-audio", &["pf-dsp", "pf-plugins"]),
    ("pf-audio-io", &["pf-audio", "pf-plugins"]),
    ("pf-plugins", &[]),
    ("pf-rtc", &["pf-audio", "pf-proto"]),
    ("pf-rtc-shim", &[]),
    ("pf-capture", &[]),
    ("pf-relay", &[]),
    ("pf-wasm", &["pf-core", "pf-proto"]),
    ("depcheck", &[]),
];

fn main() -> Result<()> {
    let out = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()?;
    if !out.status.success() {
        bail!("cargo metadata failed");
    }
    let meta: Value = serde_json::from_slice(&out.stdout)?;
    let packages = meta["packages"].as_array().context("no packages")?;
    let ours: Vec<&str> = packages.iter().filter_map(|p| p["name"].as_str()).collect();
    let allowed: HashMap<_, _> = ALLOWED.iter().copied().collect();
    let mut bad = Vec::new();
    for p in packages {
        let name = p["name"].as_str().context("no name")?;
        if name == "pf-desktop" {
            continue;
        }
        let Some(ok) = allowed.get(name) else {
            bad.push(format!("{name}: not in the ADR-020 table"));
            continue;
        };
        for d in p["dependencies"].as_array().context("no deps")? {
            let dep = d["name"].as_str().context("no dep name")?;
            if ours.contains(&dep) && !ok.contains(&dep) {
                bad.push(format!("{name} -> {dep}"));
            }
        }
    }
    if !bad.is_empty() {
        bail!("dependency edges ADR-020 doesn't allow:\n{}", bad.join("\n"));
    }
    eprintln!("depcheck: ok ({} crates)", ours.len());
    Ok(())
}

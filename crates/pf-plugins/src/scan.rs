//! Finding installed plug-ins. Each bundle is loaded in a child process (ADR-030, as pf-host's `--scan`), so one
//! that crashes or hangs is skipped and can't take the app down. The child is `pf-plugin-scan <bundle>` (this
//! crate's binary), or the app itself re-invoked with an argument that calls `scan_child`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::error::Error;
use crate::module::{ClassId, Module, PluginInfo};

/// Marks our lines on the child's stdout: a plug-in may print there itself while it loads.
const TAG: &str = "pf-plugin";

/// The standard VST3 folders: per user, then system-wide (Steinberg's "Plug-in Locations").
pub fn vst3_dirs() -> Vec<PathBuf> {
    let mut d = Vec::new();
    if cfg!(windows) {
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            d.push(Path::new(&l).join("Programs").join("Common").join("VST3"));
        }
        if let Some(c) = std::env::var_os("CommonProgramFiles") {
            d.push(Path::new(&c).join("VST3"));
        }
    } else if cfg!(target_os = "macos") {
        if let Some(h) = std::env::var_os("HOME") {
            d.push(Path::new(&h).join("Library/Audio/Plug-Ins/VST3"));
        }
        d.push(PathBuf::from("/Library/Audio/Plug-Ins/VST3"));
    }
    d
}

/// Every `.vst3` bundle (or old single file) under `dirs`, looking into plain folders but not into bundles.
pub fn find_bundles(dirs: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for p in entries.flatten().map(|e| e.path()) {
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vst3")) {
                out.push(p);
            } else if p.is_dir() {
                walk(&p, out);
            }
        }
    }
    let mut out = Vec::new();
    for d in dirs {
        walk(d, &mut out);
    }
    out
}

/// Scans one bundle in a child process: `scanner` with the bundle's path appended. A child that crashes, fails or
/// outlives `timeout` (then killed) is an `Error::ScanFailed`: skip that bundle.
pub fn scan_bundle(mut scanner: Command, bundle: &Path, timeout: Duration) -> Result<Vec<PluginInfo>, Error> {
    let fail = |reason: String| Error::ScanFailed {
        bundle: bundle.to_path_buf(),
        reason,
    };
    let mut child = scanner
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| fail(format!("couldn't start the scanner: {e}")))?;
    let mut stdout = child.stdout.take().ok_or_else(|| fail("no stdout".into()))?;
    // Read on a thread so a chatty child can't fill the pipe and stall.
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let end = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(fail(format!("no answer in {} s", timeout.as_secs())));
            }
            Err(e) => return Err(fail(e.to_string())),
        }
    };
    let out = reader.join().unwrap_or_default();
    if !status.success() {
        return Err(fail(format!("the scanner exited with {status}")));
    }
    Ok(out.lines().filter_map(|l| from_line(l, bundle)).collect())
}

/// The child's side: loads `bundle` and writes what it offers to `out`, one tagged line per plug-in.
pub fn scan_child(bundle: &Path, out: &mut impl Write) -> Result<(), Error> {
    let module = Module::load(bundle)?;
    for p in module.plugins() {
        let line = to_line(&p);
        writeln!(out, "{line}").map_err(|e| Error::ScanFailed {
            bundle: bundle.to_path_buf(),
            reason: e.to_string(),
        })?;
    }
    Ok(())
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\r', '\n'], " ")
}

fn to_line(p: &PluginInfo) -> String {
    format!(
        "{TAG}\t{}\t{}\t{}\t{}",
        p.class,
        clean(&p.name),
        clean(&p.vendor),
        clean(&p.categories)
    )
}

fn from_line(line: &str, bundle: &Path) -> Option<PluginInfo> {
    let mut f = line.strip_suffix('\r').unwrap_or(line).split('\t');
    if f.next()? != TAG {
        return None;
    }
    Some(PluginInfo {
        bundle: bundle.to_path_buf(),
        class: ClassId::from_hex(f.next()?)?,
        name: f.next()?.to_owned(),
        vendor: f.next()?.to_owned(),
        categories: f.next()?.to_owned(),
    })
}

/// Reads lines a child wrote; for tests that check a real scan's output.
#[cfg(test)]
pub(crate) fn parse(out: &[u8], bundle: &Path) -> Vec<PluginInfo> {
    use std::io::BufRead;
    std::io::BufReader::new(out)
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| from_line(&l, bundle))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pf-plugins-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn lines_round_trip_and_ignore_what_the_plug_in_prints() {
        let p = PluginInfo {
            bundle: PathBuf::from("x.vst3"),
            class: ClassId([7; 16]),
            name: "Amp\tOne".into(),
            vendor: "Maker".into(),
            categories: "Fx|Distortion".into(),
        };
        let out = format!("hello from DllMain\n{}\r\n", to_line(&p));
        let got = parse(out.as_bytes(), Path::new("x.vst3"));
        assert_eq!(
            got,
            vec![PluginInfo {
                name: "Amp One".into(),
                ..p
            }]
        );
    }

    #[test]
    fn finds_bundles_in_sub_folders_but_not_inside_bundles() {
        let d = temp("find");
        std::fs::create_dir_all(d.join("Vendor/Inner.vst3/Contents/x86_64-win")).unwrap();
        std::fs::create_dir_all(d.join("Top.VST3")).unwrap();
        std::fs::write(d.join("Inner.vst3.txt"), "").unwrap();
        let mut got = find_bundles(std::slice::from_ref(&d));
        got.sort();
        assert_eq!(got, vec![d.join("Top.VST3"), d.join("Vendor/Inner.vst3")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_hanging_scan_is_killed_at_its_timeout() {
        let sleeper = if cfg!(windows) {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-Command", "Start-Sleep 30; #"]);
            c
        } else {
            let mut c = Command::new("sh");
            c.args(["-c", "sleep 30"]); // the bundle becomes $0
            c
        };
        let t = Instant::now();
        let r = scan_bundle(sleeper, Path::new("Hang.vst3"), Duration::from_millis(300));
        assert!(matches!(r, Err(Error::ScanFailed { .. })), "{r:?}");
        assert!(t.elapsed() < Duration::from_secs(10));
    }
}

//! Finding installed plug-ins. Each bundle is loaded in a child process (ADR-030, as pf-host's `--scan`), so one
//! that crashes or hangs is skipped and can't take the app down. The child is `pf-plugin-scan <bundle>` (this
//! crate's binary), or the app itself re-invoked with an argument that calls `scan_child`.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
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
    /// Folders deep: plug-in makers nest one or two; a link loop stops here at the latest.
    const DEPTH: usize = 8;
    fn walk(dir: &Path, depth: usize, seen: &mut HashSet<PathBuf>, out: &mut Vec<PathBuf>) {
        // Each real folder once: a junction or symlink pointing back up would loop.
        if depth > DEPTH || !dir.canonicalize().is_ok_and(|real| seen.insert(real)) {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for p in entries.flatten().map(|e| e.path()) {
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vst3")) {
                out.push(p);
            } else if p.is_dir() {
                walk(&p, depth + 1, seen, out);
            }
        }
    }
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    for d in dirs {
        walk(d, 0, &mut seen, &mut out);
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
    let stdout = child.stdout.take().ok_or_else(|| fail("no stdout".into()))?;
    // Read on a thread so a chatty child can't fill the pipe and stall. Lines come over a channel: a helper the
    // plug-in started may inherit the pipe and keep it open long after the scanner exits.
    let (lines, read) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                break;
            }
        }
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
    if !status.success() {
        return Err(fail(format!("the scanner exited with {status}")));
    }
    // Everything it wrote is in the pipe by now; a second is plenty to read it.
    let until = end.min(Instant::now() + Duration::from_secs(1));
    let mut found = Vec::new();
    while let Ok(line) = read.recv_timeout(until.saturating_duration_since(Instant::now())) {
        found.extend(from_line(&line, bundle));
    }
    Ok(found)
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
    // Never unloaded: the process exits next, and plug-ins that crash in ExitDll would fail a good scan.
    std::mem::forget(module);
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
    BufReader::new(out)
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

    #[test]
    fn a_link_loop_is_walked_once() {
        let d = temp("loop");
        std::fs::create_dir_all(d.join("Vendor")).unwrap();
        std::fs::create_dir_all(d.join("Amp.vst3")).unwrap();
        let link = d.join("Vendor").join("back");
        #[cfg(windows)] // a junction: needs no privilege, unlike a symlink
        let made = Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(&link)
            .arg(&d)
            .output()
            .is_ok_and(|o| o.status.success());
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&d, &link).is_ok();
        assert!(made, "couldn't make the link");
        assert_eq!(find_bundles(std::slice::from_ref(&d)), vec![d.join("Amp.vst3")]);
        let _ = std::fs::remove_dir(&link); // the link only, never what it points at
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_helper_holding_the_scanners_stdout_doesnt_hang_the_scan() {
        // The scanner writes its line and exits; a process it started keeps the pipe open for 5 s.
        let line = format!("pf-plugin\t{}\tAmp\tMaker\tFx", ClassId([1; 16]));
        let mut scanner;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            scanner = Command::new("cmd");
            scanner.raw_arg(format!("/c start /b ping -n 5 127.0.0.1 & echo {line}& rem"));
        }
        #[cfg(unix)]
        {
            scanner = Command::new("sh");
            scanner.args(["-c", &format!("sleep 5 & printf '{line}\\n'")]); // the bundle becomes $0
        }
        let t = Instant::now();
        let found = scan_bundle(scanner, Path::new("Amp.vst3"), Duration::from_secs(20)).unwrap();
        assert!(t.elapsed() < Duration::from_secs(4), "took {:?}", t.elapsed());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Amp");
    }
}

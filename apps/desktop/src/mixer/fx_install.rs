//! Get free effects (#1135): pinned open-source VST3 releases, downloaded from their makers' GitHub releases (URL,
//! size and SHA-256 are in this file, never taken from the page or the network), unpacked into the per-user VST3
//! folder (no admin), where the scan finds them. Today's `desktop/fx-install.ts`, same list.
//!
//! Windows: zips, unpacked by the system's `tar.exe`. macOS: a zip, or a dmg holding a pkg (`hdiutil attach`,
//! `pkgutil --expand-full`: no admin, nothing runs the maker's installer). Only the wanted `.vst3` bundles are
//! kept. An archive with an unsafe path or a link is refused whole; a bundle already in either VST3 folder is
//! left alone; a download is checked (size, then hash) in a temp file beside the VST3 folder before anything moves
//! into it, so a partial one leaves nothing.
//!
//! Not here: `BYOD` and `ChowTapeModel` on Windows (admin-only Inno Setup installers) and `Airwindows` Consolidated (its
//! release assets are rebuilt under new names every few days, so nothing to pin): the picker's text names them.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

/// One pinned download and the bundles to keep from it.
#[derive(Clone, Debug)]
pub(crate) struct Fx {
    pub name: String,
    /// Bundle names without `.vst3`.
    pub bundles: Vec<String>,
    pub size: u64,
    pub url: String,
    pub sha256: String,
}

/// Where effects go and where they already are.
#[derive(Clone, Debug)]
pub(crate) struct Folders {
    /// The per-user VST3 folder.
    pub target: PathBuf,
    /// Other VST3 folders: a bundle there counts as installed.
    pub existing: Vec<PathBuf>,
}

impl Folders {
    /// The real ones (a test copy with a scratch `HOME` gets that home's).
    pub fn user() -> Option<Self> {
        if (cfg!(target_os = "macos") && std::env::var_os("HOME").is_none())
            || (cfg!(windows) && std::env::var_os("LOCALAPPDATA").is_none())
        {
            return None;
        }
        let mut dirs = pf_plugins::vst3_dirs().into_iter();
        Some(Self {
            target: dirs.next()?,
            existing: dirs.collect(),
        })
    }
}

/// What an install did, by name; `failed` entries are "name: why".
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub installed: Vec<String>,
    pub skipped: Vec<String>,
    pub failed: Vec<String>,
}

impl Outcome {
    /// Nothing happened because there was nothing to do.
    fn is_empty(&self) -> bool {
        self.installed.is_empty() && self.failed.is_empty()
    }
}

/// One plain line for the button: what's new, or why not.
pub(crate) fn summary(o: &Outcome) -> String {
    if let Some(f) = o.failed.first() {
        format!("Couldn't install: {f}")
    } else if o.is_empty() {
        "Already installed".into()
    } else {
        format!("Installed {}", o.installed.join(", "))
    }
}

const GH: &str = "https://github.com";

fn fx(name: &str, bundles: &[&str], size: u64, url: String, sha256: &str) -> Fx {
    Fx {
        name: name.into(),
        bundles: bundles.iter().map(|b| (*b).into()).collect(),
        size,
        url,
        sha256: sha256.into(),
    }
}

const DRAGONFLY: [&str; 4] = [
    "DragonflyHallReverb",
    "DragonflyRoomReverb",
    "DragonflyPlateReverb",
    "DragonflyEarlyReflections",
];

/// The list for this platform: the only URLs the app ever downloads from.
pub(crate) fn pinned() -> Vec<Fx> {
    if cfg!(windows) {
        vec![
            fx(
                "Dragonfly Reverb",
                &DRAGONFLY,
                22_447_365,
                format!(
                    "{GH}/michaelwillis/dragonfly-reverb/releases/download/3.2.10/dragonfly-reverb-3.2.10-win64.zip"
                ),
                "ca5f35f9dcd9a33f06490d3c92f04061a1a798cb81257d5ca5851bdda0824c66",
            ),
            fx(
                "Surge XT Effects",
                &["Surge XT Effects"],
                49_093_875,
                format!(
                    "{GH}/surge-synthesizer/releases-xt/releases/download/1.3.4/surge-xt-win64-1.3.4-pluginsonly.zip"
                ),
                "564e162c560af07ad4ed47fe1bfcd827cf97a575de30d06c48249aad2e7c35e6",
            ),
        ]
    } else if cfg!(target_os = "macos") {
        vec![
            fx(
                "Dragonfly Reverb",
                &DRAGONFLY,
                24_954_281,
                format!(
                    "{GH}/michaelwillis/dragonfly-reverb/releases/download/3.2.10/dragonfly-reverb-3.2.10-macos-universal.dmg"
                ),
                "e0b854b92a4e51ce5851320fb1a9f91ab1a4309f997de070e175b3e5cab4adaf",
            ),
            fx(
                "BYOD",
                &["BYOD"],
                89_127_908,
                format!("{GH}/Chowdhury-DSP/BYOD/releases/download/v1.3.0/BYOD-Mac-1.3.0.dmg"),
                "997a0508b00a583d8563eb0e330c7e318fe43e7f4f3b06ba3d389221aeb7254a",
            ),
            fx(
                "ChowTapeModel",
                &["CHOWTapeModel"],
                28_745_196,
                format!("{GH}/jatinchowdhury18/AnalogTapeModel/releases/download/v2.11.4/ChowTapeModel-Mac-2.11.4.dmg"),
                "9b37e2b6cb6c0a839ee9c65e1a958834ca647b3edfc4bd144115c483b4d64f82",
            ),
            fx(
                "Surge XT Effects",
                &["Surge XT Effects"],
                186_958_216,
                format!(
                    "{GH}/surge-synthesizer/releases-xt/releases/download/1.3.4/surge-xt-macos-1.3.4-pluginsonly.zip"
                ),
                "37d8d809693adc86587b7bc75a2384fc4e905f259aa9b9a21777749d36fbf8aa",
            ),
        ]
    } else {
        Vec::new()
    }
}

/// The agent for the pinned (https) URLs: https only, redirects too (GitHub sends releases to its CDN).
pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .timeout_connect(Some(std::time::Duration::from_secs(15)))
        .timeout_recv_body(Some(std::time::Duration::from_mins(25)))
        .timeout_global(Some(std::time::Duration::from_mins(30)))
        .build()
        .into()
}

type Res<T> = Result<T, String>;

fn io<T>(r: std::io::Result<T>, what: &str) -> Res<T> {
    r.map_err(|e| format!("{what}: {e}"))
}

/// Installs what's missing from `items`; `progress` hears what it's doing. Slow and blocking: run it off the UI
/// thread. Tests pass their own items, folders and agent (a local fake server).
pub(crate) fn install(
    items: &[Fx],
    folders: &Folders,
    agent: &ureq::Agent,
    progress: &mut dyn FnMut(String),
) -> Outcome {
    let mut out = Outcome::default();
    let mut work: Option<PathBuf> = None;
    for item in items {
        let missing: Vec<&String> = (item.bundles.iter())
            .filter(|b| {
                !std::iter::once(&folders.target)
                    .chain(&folders.existing)
                    .any(|d| d.join(format!("{b}.vst3")).exists())
            })
            .collect();
        if missing.is_empty() {
            out.skipped.push(item.name.clone());
            continue;
        }
        // beside the real VST3 folder (a link may put it on another drive): not scanned, and a rename away
        let work = match &work {
            Some(w) => w.clone(),
            None => match work_dir(&folders.target) {
                Ok(w) => work.insert(w).clone(),
                Err(e) => {
                    out.failed.push(format!("{}: {e}", item.name));
                    continue;
                }
            },
        };
        match one(item, &missing, folders, &work, agent, progress) {
            Ok(()) => out.installed.push(item.name.clone()),
            Err(e) => out.failed.push(format!("{}: {e}", item.name)),
        }
        let _ = std::fs::remove_dir_all(&work); // the next item's clean says why, if it fails again
    }
    out
}

fn work_dir(target: &Path) -> Res<PathBuf> {
    io(std::fs::create_dir_all(target), "can't make the VST3 folder")?;
    let real = io(std::fs::canonicalize(target), "can't find the VST3 folder")?;
    // tar.exe takes the plain form, not the `\\?\C:\...` one canonicalize gives
    let real = PathBuf::from(real.to_string_lossy().trim_start_matches(r"\\?\"));
    Ok(real
        .parent()
        .unwrap_or(&real)
        .join(format!(".pf-fx-tmp-{}", std::process::id())))
}

fn one(
    item: &Fx,
    missing: &[&String],
    folders: &Folders,
    work: &Path,
    agent: &ureq::Agent,
    progress: &mut dyn FnMut(String),
) -> Res<()> {
    let _ = std::fs::remove_dir_all(work);
    let (out, x, file) = (work.join("out"), work.join("x"), work.join("download"));
    io(std::fs::create_dir_all(&out), "can't make a temp folder")?;
    download(item, &file, agent, progress)?;
    progress(format!("Installing {}…", item.name));
    if item.url.to_ascii_lowercase().ends_with(".dmg") {
        from_dmg(&file, &x, work)?;
    } else {
        untar(&file, &x)?;
    }
    pick(&x, missing, &out)?;
    for b in missing {
        if !out.join(format!("{b}.vst3")).exists() {
            return Err(format!("{b} wasn't in the download"));
        }
    }
    // macOS checks quarantined code when it's loaded; a plain download isn't quarantined, but be sure
    if cfg!(target_os = "macos") {
        let _ = run(
            "/usr/bin/xattr",
            &["-dr".as_ref(), "com.apple.quarantine".as_ref(), out.as_os_str()],
        );
    }
    let mut moved: Vec<PathBuf> = Vec::new();
    for b in missing {
        let name = format!("{b}.vst3");
        let to = folders.target.join(&name);
        if let Err(e) = io(std::fs::rename(out.join(&name), &to), "can't move it into place") {
            for m in moved {
                let _ = std::fs::remove_dir_all(m); // a half-installed set is worse than none
            }
            return Err(e);
        }
        moved.push(to);
    }
    Ok(())
}

/// Downloads `item.url` into `file`: no more than the pinned size is read, and the size and SHA-256 must match.
fn download(item: &Fx, file: &Path, agent: &ureq::Agent, progress: &mut dyn FnMut(String)) -> Res<()> {
    let mut body = agent
        .get(&item.url)
        .call()
        .map_err(|e| format!("couldn't download it ({e})"))?
        .into_body();
    let mut reader = body.with_config().limit(item.size + 1).reader();
    let mut f = io(std::fs::File::create(file), "can't write the download")?;
    let (mut hash, mut got, mut shown) = (Sha256::new(), 0_u64, u64::MAX);
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("the download broke off ({e})"))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        io(std::io::Write::write_all(&mut f, &buf[..n]), "can't write the download")?;
        got += n as u64;
        let pct = (got * 100 / item.size.max(1)).min(100);
        if pct != shown {
            shown = pct;
            progress(format!("Downloading {}… {pct}%", item.name));
        }
        if got > item.size {
            break;
        }
    }
    drop(f);
    if got != item.size {
        return Err(format!("the download is {got} bytes, not the {} expected", item.size));
    }
    let sum = hash
        .finalize()
        .iter()
        .fold(String::new(), |s, b| s + &format!("{b:02x}"));
    if !sum.eq_ignore_ascii_case(&item.sha256) {
        return Err("the download isn't the file expected (its checksum differs)".into());
    }
    Ok(())
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> Res<String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("can't run {program}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        // the last line that isn't a warning: a deprecation notice before it isn't the reason
        let said = String::from_utf8_lossy(&out.stderr);
        let why = (said.lines().rev()).find(|l| !l.trim().is_empty() && !l.contains("WARNING"));
        Err(format!("{program} failed: {}", why.unwrap_or_default()))
    }
}

/// The system's bsdtar (Windows 10 1803+ and macOS ship it).
fn tar() -> PathBuf {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
        root.join("System32").join("tar.exe")
    } else {
        PathBuf::from("/usr/bin/tar")
    }
}

/// Unpacks the zip into `x`. Refused whole: a name with `..`, an absolute path or a drive (bsdtar would refuse
/// `..` but only strip the others), anything bsdtar itself refuses, a link.
fn untar(file: &Path, x: &Path) -> Res<()> {
    let tar = tar();
    let tar = tar.to_string_lossy();
    for name in run(&tar, &["-tf".as_ref(), file.as_os_str()])?
        .lines()
        .filter(|l| !l.is_empty())
    {
        if unsafe_name(name) {
            return Err(format!("an unsafe path in the archive: {name}"));
        }
    }
    io(std::fs::create_dir(x), "can't make a temp folder")?;
    run(&tar, &["-xf".as_ref(), file.as_os_str(), "-C".as_ref(), x.as_os_str()])?;
    no_links(x)
}

fn unsafe_name(name: &str) -> bool {
    let drive = name.as_bytes().get(1) == Some(&b':') && name.as_bytes()[0].is_ascii_alphabetic();
    name.starts_with(['/', '\\']) || drive || name.contains(['\\', ':']) || name.split('/').any(|p| p == "..")
}

/// Every entry under `dir`, depth first, without following links.
fn walk(dir: &Path, f: &mut dyn FnMut(&Path, bool) -> bool) -> Res<()> {
    for e in io(std::fs::read_dir(dir), "can't read the archive's files")? {
        let path = io(e, "can't read the archive's files")?.path();
        let meta = io(std::fs::symlink_metadata(&path), "can't read the archive's files")?;
        let real_dir = meta.is_dir();
        if f(&path, real_dir) && real_dir {
            walk(&path, f)?;
        }
    }
    Ok(())
}

fn no_links(dir: &Path) -> Res<()> {
    let mut bad = None;
    walk(dir, &mut |p, _| {
        if std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
            bad.get_or_insert_with(|| p.strip_prefix(dir).unwrap_or(p).display().to_string());
        }
        bad.is_none()
    })?;
    bad.map_or(Ok(()), |b| Err(format!("a link in the archive: {b}")))
}

/// macOS: the dmg's pkg expanded into `x` (its payload as files, no scripts run).
#[cfg(target_os = "macos")]
fn from_dmg(dmg: &Path, x: &Path, work: &Path) -> Res<()> {
    let mnt = work.join("mnt");
    io(std::fs::create_dir_all(&mnt), "can't make a temp folder")?;
    run(
        "/usr/bin/hdiutil",
        &[
            "attach".as_ref(),
            "-nobrowse".as_ref(),
            "-readonly".as_ref(),
            "-noverify".as_ref(),
            "-mountpoint".as_ref(),
            mnt.as_os_str(),
            dmg.as_os_str(),
        ],
    )?;
    let expanded = (|| {
        let pkg = io(std::fs::read_dir(&mnt), "can't read the disk image")?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "pkg"))
            .ok_or("no installer package in the disk image")?;
        run(
            "/usr/sbin/pkgutil",
            &["--expand-full".as_ref(), pkg.as_os_str(), x.as_os_str()],
        )
    })();
    let detached = run(
        "/usr/bin/hdiutil",
        &["detach".as_ref(), "-force".as_ref(), mnt.as_os_str()],
    );
    expanded?;
    detached.map(drop)
}

#[cfg(not(target_os = "macos"))]
fn from_dmg(_: &Path, _: &Path, _: &Path) -> Res<()> {
    Err("a disk image can only be opened on a Mac".into())
}

/// Moves the wanted bundles (`<name>.vst3`, wherever they sit in `x`, not inside another bundle), link-free, into
/// `dest`. The first copy wins (BYOD's pkg holds BYOD.vst3 twice).
fn pick(x: &Path, wanted: &[&String], dest: &Path) -> Res<()> {
    let mut found: Vec<PathBuf> = Vec::new();
    walk(x, &mut |p, dir| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if dir && name.to_ascii_lowercase().ends_with(".vst3") {
            if wanted.iter().any(|w| format!("{w}.vst3") == name)
                && !found.iter().any(|f| f.file_name() == p.file_name())
            {
                found.push(p.to_path_buf());
            }
            return false; // not into a bundle
        }
        true
    })?;
    for bundle in found {
        no_links(&bundle)?;
        let to = dest.join(bundle.file_name().unwrap_or_default());
        io(std::fs::rename(&bundle, to), "can't move it into place")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Against a local fake server with tiny fake archives, into temp folders: never the network, never the real VST3
    //! folder.
    use std::collections::HashMap;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use super::*;

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0_u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & 0_u32.wrapping_sub(crc & 1));
            }
        }
        !crc
    }

    /// A minimal stored zip made as on Unix (so the mode counts): `(name, content or None for a folder, link?)`.
    fn zip(entries: &[(&str, Option<&str>, bool)]) -> Vec<u8> {
        let (mut locals, mut centrals) = (Vec::new(), Vec::new());
        for (name, content, link) in entries {
            let data = content.unwrap_or("").as_bytes();
            let mode: u32 = if *link {
                0o120_777
            } else if content.is_none() {
                0o040_755
            } else {
                0o100_644
            };
            let at = locals.len() as u32;
            let (crc, n, len) = (crc32(data), name.as_bytes(), data.len() as u32);
            let mut head = Vec::new();
            head.extend(0x0403_4b50_u32.to_le_bytes());
            head.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            head.extend(crc.to_le_bytes());
            head.extend(len.to_le_bytes());
            head.extend(len.to_le_bytes());
            head.extend((n.len() as u16).to_le_bytes());
            head.extend([0, 0]);
            locals.extend(head);
            locals.extend(n);
            locals.extend(data);
            let mut c = Vec::new();
            c.extend(0x0201_4b50_u32.to_le_bytes());
            c.extend(0x031e_u16.to_le_bytes());
            c.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            c.extend(crc.to_le_bytes());
            c.extend(len.to_le_bytes());
            c.extend(len.to_le_bytes());
            c.extend((n.len() as u16).to_le_bytes());
            c.extend([0; 8]);
            c.extend((mode << 16).to_le_bytes());
            c.extend(at.to_le_bytes());
            centrals.extend(c);
            centrals.extend(n);
        }
        let mut end = Vec::new();
        end.extend(0x0605_4b50_u32.to_le_bytes());
        end.extend([0; 4]);
        end.extend((entries.len() as u16).to_le_bytes());
        end.extend((entries.len() as u16).to_le_bytes());
        end.extend((centrals.len() as u32).to_le_bytes());
        end.extend((locals.len() as u32).to_le_bytes());
        end.extend([0; 2]);
        [locals, centrals, end].concat()
    }

    fn good() -> Vec<u8> {
        zip(&[
            ("pkg/Foo.vst3/", None, false),
            ("pkg/Foo.vst3/Contents/Foo", Some("plug-in code"), false),
            ("pkg/Other.vst3/", None, false),
            ("pkg/Other.vst3/Contents/Other", Some("not wanted"), false),
        ])
    }

    /// Serves `path -> bytes`; a path in `cut` promises all its bytes and sends half.
    struct Server {
        port: u16,
        stop: Arc<AtomicBool>,
    }

    impl Server {
        fn start(files: HashMap<&'static str, Vec<u8>>, cut: &'static [&'static str]) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let stop = Arc::new(AtomicBool::new(false));
            let s = stop.clone();
            std::thread::spawn(move || {
                while !s.load(Ordering::Relaxed) {
                    let Ok((mut c, _)) = listener.accept() else {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        continue;
                    };
                    c.set_nonblocking(false).unwrap();
                    let mut req = [0_u8; 2048];
                    let n = std::io::Read::read(&mut c, &mut req).unwrap_or(0);
                    let text = String::from_utf8_lossy(&req[..n]);
                    let path = text.split_whitespace().nth(1).unwrap_or("");
                    match files.get(path) {
                        Some(body) => {
                            let send = if cut.contains(&path) {
                                &body[..body.len() / 2]
                            } else {
                                body
                            };
                            let _ = write!(
                                c,
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = c.write_all(send);
                        }
                        None => {
                            let _ = write!(
                                c,
                                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                        }
                    }
                }
            });
            Self { port, stop }
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    fn sha(b: &[u8]) -> String {
        Sha256::digest(b)
            .iter()
            .fold(String::new(), |s, x| s + &format!("{x:02x}"))
    }

    fn item(server: &Server, path: &str, body: &[u8]) -> Fx {
        fx(
            "Foo",
            &["Foo"],
            body.len() as u64,
            format!("http://127.0.0.1:{}{path}", server.port),
            &sha(body),
        )
    }

    fn local_agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(10)))
            .build()
            .into()
    }

    fn dirs() -> (PathBuf, Folders) {
        static N: Mutex<u32> = Mutex::new(0);
        let n = {
            let mut n = N.lock().unwrap();
            *n += 1;
            *n
        };
        let root = std::env::temp_dir().join(format!("pf-fx-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sys")).unwrap();
        let f = Folders {
            target: root.join("user").join("VST3"),
            existing: vec![root.join("sys")],
        };
        (root, f)
    }

    /// Nothing but the target folder and the system one is left under `root`.
    fn left_nothing(root: &Path, _: &Folders) {
        let mut names: Vec<_> = std::fs::read_dir(root.join("user"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["VST3"], "no temp folder left beside the VST3 folder");
    }

    fn run_one(
        files: HashMap<&'static str, Vec<u8>>,
        cut: &'static [&'static str],
        path: &str,
        pin: &[u8],
    ) -> (PathBuf, Folders, Outcome) {
        let server = Server::start(files, cut);
        let (root, f) = dirs();
        let out = install(&[item(&server, path, pin)], &f, &local_agent(), &mut |_| ());
        (root, f, out)
    }

    #[test]
    fn a_good_archive_installs_only_the_wanted_bundle_and_a_second_run_skips_it() {
        let body = good();
        let server = Server::start(HashMap::from([("/good.zip", body.clone())]), &[]);
        let (root, f) = dirs();
        let items = [item(&server, "/good.zip", &body)];
        let mut said = Vec::new();
        let out = install(&items, &f, &local_agent(), &mut |t| said.push(t));
        assert_eq!(
            out,
            Outcome {
                installed: vec!["Foo".into()],
                ..Outcome::default()
            }
        );
        assert!(said.iter().any(|t| t.contains("100%")) && said.iter().any(|t| t.starts_with("Installing")));
        assert_eq!(
            std::fs::read_to_string(f.target.join("Foo.vst3/Contents/Foo")).unwrap(),
            "plug-in code"
        );
        assert!(!f.target.join("Other.vst3").exists(), "only the named bundle");
        left_nothing(&root, &f);
        let again = install(&items, &f, &local_agent(), &mut |_| ());
        assert_eq!(again.skipped, ["Foo"]);
        assert!(summary(&again).starts_with("Already"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_bundle_in_the_system_folder_counts_as_installed() {
        let body = good();
        let server = Server::start(HashMap::new(), &[]); // nothing to serve: it must not ask
        let (root, f) = dirs();
        std::fs::create_dir_all(f.existing[0].join("Foo.vst3")).unwrap();
        let out = install(&[item(&server, "/x", &body)], &f, &local_agent(), &mut |_| ());
        assert_eq!(out.skipped, ["Foo"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_wrong_hash_a_wrong_size_and_a_cut_off_download_leave_nothing() {
        let body = good();
        let mut other = body.clone();
        other[0] ^= 1;
        let mut bigger = body.clone();
        bigger.push(0);
        for (name, served, cut, pin, why) in [
            ("hash", other, &[][..], body.clone(), "checksum"),
            ("size", bigger, &[][..], body.clone(), "bytes"),
            ("cut", body.clone(), &["/f.zip"][..], body.clone(), "broke off"),
        ] {
            let (root, f, out) = run_one(HashMap::from([("/f.zip", served)]), cut, "/f.zip", &pin);
            assert!(out.installed.is_empty() && out.failed.len() == 1, "{name}: {out:?}");
            assert!(out.failed[0].contains(why) || name == "cut", "{name}: {out:?}");
            assert!(
                std::fs::read_dir(&f.target).unwrap().next().is_none(),
                "{name}: nothing installed"
            );
            left_nothing(&root, &f);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn an_unsafe_archive_is_refused_whole() {
        let traversal = zip(&[
            ("pkg/Foo.vst3/Contents/Foo", Some("x"), false),
            ("../evil", Some("x"), false),
        ]);
        let drive = zip(&[("C:/evil", Some("x"), false)]);
        let link = zip(&[
            ("pkg/Foo.vst3/Contents/Foo", Some("x"), false),
            ("pkg/Foo.vst3/Contents/L", Some("/etc/passwd"), true),
        ]);
        for (name, body) in [("traversal", traversal), ("drive", drive), ("link", link)] {
            let (root, f, out) = run_one(HashMap::from([("/f.zip", body.clone())]), &[], "/f.zip", &body);
            assert!(out.installed.is_empty() && out.failed.len() == 1, "{name}: {out:?}");
            assert!(
                std::fs::read_dir(&f.target).unwrap().next().is_none(),
                "{name}: not even the good bundle"
            );
            assert!(!root.join("evil").exists() && !root.join("user/evil").exists());
            left_nothing(&root, &f);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn an_archive_without_the_bundle_fails_plainly() {
        let body = zip(&[("pkg/Else.vst3/", None, false), ("pkg/Else.vst3/a", Some("x"), false)]);
        let (root, f, out) = run_one(HashMap::from([("/f.zip", body.clone())]), &[], "/f.zip", &body);
        assert!(out.failed[0].contains("wasn't in the download"), "{out:?}");
        left_nothing(&root, &f);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The Mac path: a dmg holding a pkg (made here with the system's `pkgbuild` and `hdiutil`).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_dmg_with_a_pkg_installs_its_bundle() {
        let (root, f) = dirs();
        let payload = root.join("payload/Library/Audio/Plug-Ins/VST3/Foo.vst3/Contents");
        std::fs::create_dir_all(&payload).unwrap();
        std::fs::write(payload.join("Foo"), "plug-in code").unwrap();
        let disk = root.join("disk");
        std::fs::create_dir_all(&disk).unwrap();
        let (pkg, dmg) = (disk.join("Foo.pkg"), root.join("Foo.dmg"));
        let os = |p: &Path| p.as_os_str().to_owned();
        run(
            "pkgbuild",
            &[
                "--root".as_ref(),
                &os(&root.join("payload")),
                "--identifier".as_ref(),
                "test.foo".as_ref(),
                &os(&pkg),
            ],
        )
        .unwrap();
        // hdiutil can fail on a busy Mac: three tries, each without the last one's half-made image
        let create = || {
            let _ = std::fs::remove_file(&dmg);
            run(
                "hdiutil",
                &[
                    "create".as_ref(),
                    "-srcfolder".as_ref(),
                    &os(&disk),
                    "-format".as_ref(),
                    "UDZO".as_ref(),
                    &os(&dmg),
                ],
            )
        };
        let wait = || std::thread::sleep(std::time::Duration::from_secs(2));
        create()
            .or_else(|_| {
                wait();
                create()
            })
            .or_else(|_| {
                wait();
                create()
            })
            .unwrap();
        let body = std::fs::read(&dmg).unwrap();
        let server = Server::start(HashMap::from([("/Foo.dmg", body.clone())]), &[]);
        let out = install(&[item(&server, "/Foo.dmg", &body)], &f, &local_agent(), &mut |_| ());
        assert_eq!(out.installed, ["Foo"], "{out:?}");
        assert_eq!(
            std::fs::read_to_string(f.target.join("Foo.vst3/Contents/Foo")).unwrap(),
            "plug-in code"
        );
        left_nothing(&root, &f);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_pinned_list_is_https_from_github_with_a_full_hash() {
        for i in pinned() {
            assert!(i.url.starts_with("https://github.com/"), "{}", i.url);
            assert_eq!(i.sha256.len(), 64);
            assert!(i.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(i.size > 1_000_000 && !i.bundles.is_empty());
        }
        assert_eq!(
            pinned().len(),
            if cfg!(windows) {
                2
            } else if cfg!(target_os = "macos") {
                4
            } else {
                0
            }
        );
    }

    #[test]
    fn unsafe_names_are_caught() {
        for n in ["../x", "a/../x", "/abs", "\\abs", "C:/x", "a\\b", "a:b"] {
            assert!(unsafe_name(n), "{n}");
        }
        assert!(!unsafe_name("pkg/Foo.vst3/Contents/x"));
    }
}

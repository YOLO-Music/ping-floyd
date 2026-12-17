//! [`Updater`] on Velopack (ADR-015, #907): Next's GitHub pre-releases `next-v0.N.M` (#888), checked on launch and
//! every 30 minutes. A found update downloads at once; Restart to update installs it silently and relaunches.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

use ::velopack::locator::{self, LocationContext, VelopackLocator, VelopackLocatorConfig};
use ::velopack::sources::{AutoSource, GithubSource, UpdateSource};
use ::velopack::{Error, UpdateCheck, UpdateManager, VelopackAsset};

use super::{UpdateState, Updater};

/// The feed unless `PF_NEXT_UPDATE_FEED` names another: a GitHub repo, a web folder or a local folder.
// shortcut: Velopack reads only the 10 newest GitHub releases, and today's app ships several a day, so an older
// next-v release goes unseen; give Next its own feed (or a tag filter) when publishing lands (#888).
pub const DEFAULT_FEED: &str = "https://github.com/YOLO-Music/ping-floyd";
const EVERY: Duration = Duration::from_mins(30);
#[cfg(target_os = "macos")]
const NOT_SIGNED: &str = "This update isn't signed by Ping Floyd, so it wasn't installed.";

/// Called on the updater's threads with its state lock held: post to the UI thread, never call back into the updater.
type Listener = Box<dyn Fn(UpdateState) + Send>;

/// Velopack's updater. Dropping it stops the 30-minute checks.
pub struct VelopackUpdater(Arc<Inner>);

struct Inner {
    /// The update manager and the installed copy, or why this copy can't update.
    app: Result<(UpdateManager, VelopackLocator), String>,
    /// The running app's designated requirement: None when it's ad-hoc signed (local builds, forks).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    requirement: Result<Option<String>, String>,
    busy: AtomicBool,
    ready: Mutex<Option<VelopackAsset>>,
    state: Mutex<(UpdateState, Vec<Listener>)>,
}

impl VelopackUpdater {
    /// Checks `PF_NEXT_UPDATE_FEED`, or [`DEFAULT_FEED`], now and every 30 minutes.
    #[must_use]
    pub fn start() -> Self {
        let feed = std::env::var("PF_NEXT_UPDATE_FEED").unwrap_or_else(|_| DEFAULT_FEED.into());
        let updater = Self(Arc::new(Inner::new(&feed, None)));
        let weak = Arc::downgrade(&updater.0);
        std::thread::spawn(move || {
            while let Some(inner) = weak.upgrade() {
                if inner.begin() {
                    inner.run_check();
                }
                drop(inner);
                std::thread::sleep(EVERY);
            }
        });
        updater
    }
}

impl Updater for VelopackUpdater {
    fn check(&self) {
        if self.0.begin() {
            let inner = self.0.clone();
            std::thread::spawn(move || inner.run_check());
        }
    }

    fn restart_to_update(&self) {
        let ready = lock(&self.0.ready).take();
        let (Some(asset), Ok((manager, _))) = (ready, &self.0.app) else {
            self.0.emit(failed("No update is ready to install yet."));
            return;
        };
        // Update(Mac) waits for us to exit, installs without a window and relaunches; exiting at once is what
        // Velopack's own apply_updates_and_restart does
        match manager.wait_exit_then_apply_updates(&asset, true, true, Vec::<String>::new()) {
            Ok(()) => std::process::exit(0),
            Err(e) => self.0.emit(failed(&reason(&e))),
        }
    }

    fn subscribe(&self, on_change: Listener) {
        let mut state = lock(&self.0.state);
        // the launch check may already have run: start the listener from where things are
        on_change(dup(&state.0));
        state.1.push(on_change);
    }
}

impl Inner {
    fn new(feed: &str, installed: Option<VelopackLocatorConfig>) -> Self {
        let app = Self::open(feed, installed).map_err(|e| reason(&e));
        #[cfg(target_os = "macos")]
        let requirement = match &app {
            Ok((_, located)) => requirement(&located.get_root_dir()),
            Err(why) => Err(why.clone()),
        };
        #[cfg(not(target_os = "macos"))]
        let requirement = Ok(None);
        Self {
            app,
            requirement,
            busy: AtomicBool::new(false),
            ready: Mutex::new(None),
            state: Mutex::new((UpdateState::Idle, Vec::new())),
        }
    }

    fn open(feed: &str, installed: Option<VelopackLocatorConfig>) -> Result<(UpdateManager, VelopackLocator), Error> {
        let located = match &installed {
            Some(config) => VelopackLocator::new(config)?,
            None => locator::auto_locate_app_manifest(LocationContext::FromCurrentExe)?,
        };
        // AutoSource would skip GitHub pre-releases, and Next ships only those
        let source: Box<dyn UpdateSource> = if feed.starts_with("https://github.com/") {
            Box::new(GithubSource::new(feed, None, true))
        } else {
            Box::new(AutoSource::new(feed))
        };
        Ok((UpdateManager::new_boxed(source, None, installed)?, located))
    }

    /// Claims the one check that may run at a time.
    fn begin(&self) -> bool {
        !self.busy.swap(true, Ordering::SeqCst)
    }

    fn run_check(&self) {
        // a downloaded update stays offered until Restart to update, rather than flickering every 30 minutes
        if lock(&self.ready).is_none() {
            let done = self.check_and_download();
            self.emit(done);
        }
        self.busy.store(false, Ordering::SeqCst);
    }

    fn check_and_download(&self) -> UpdateState {
        let (manager, located) = match &self.app {
            Ok(app) => app,
            Err(why) => return failed(why),
        };
        self.emit(UpdateState::Checking);
        let update = match manager.check_for_updates() {
            Ok(UpdateCheck::UpdateAvailable(update)) => update,
            Ok(UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty) => return UpdateState::UpToDate,
            Err(e) => return failed(&reason(&e)),
        };
        self.emit(UpdateState::Downloading { percent: 0 });
        let (progress, percents) = mpsc::channel::<i16>();
        let downloaded = std::thread::scope(|s| {
            // ends when download_updates drops the sender
            s.spawn(move || {
                for p in percents {
                    self.emit(UpdateState::Downloading {
                        percent: p.clamp(0, 100) as u8,
                    });
                }
            });
            manager.download_updates(&update, Some(progress))
        });
        if let Err(e) = downloaded {
            return failed(&reason(&e));
        }
        let asset = update.TargetFullRelease;
        #[cfg(target_os = "macos")]
        {
            let package = located
                .get_packages_dir()
                .join(::velopack::misc::get_safe_filename(&asset.FileName));
            // shortcut: a refused update is downloaded and refused again at every check; remember its version if
            // that turns out to happen for real.
            if !self.signed_alike(&package) {
                let _ = std::fs::remove_file(&package);
                return failed(NOT_SIGNED);
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = located;
        let version = asset.Version.clone();
        *lock(&self.ready) = Some(asset);
        UpdateState::Ready { version }
    }

    /// Unzips the update's app as Velopack's Mac apply step will and checks its signature: a certificate-signed app
    /// takes only an update signed by the same certificate (today's `desktop/mac-update.ts` `stage()`).
    #[cfg(target_os = "macos")]
    fn signed_alike(&self, package: &std::path::Path) -> bool {
        let requirement = match &self.requirement {
            Ok(r) => r.as_deref(),
            Err(e) => {
                tracing::warn!("update: can't read this app's signature: {e}");
                return false;
            }
        };
        let dir = package.with_extension("check");
        let app = dir.join("Ping Floyd Next.app");
        let _ = std::fs::remove_dir_all(&dir);
        let ok = match ::velopack::bundle::load_bundle_from_file(package)
            .and_then(|b| b.extract_lib_contents_to_path(&app, |_| {}))
        {
            Ok(()) => {
                let mut verify = std::process::Command::new("codesign");
                verify.args(["--verify", "--deep", "--strict"]);
                if let Some(r) = requirement {
                    verify.arg(format!("-R={r}"));
                }
                match verify.arg(&app).output() {
                    Ok(out) if out.status.success() => true,
                    Ok(out) => {
                        tracing::warn!(
                            "update: signature refused: {}",
                            String::from_utf8_lossy(&out.stderr).trim()
                        );
                        false
                    }
                    Err(e) => {
                        tracing::warn!("update: codesign: {e}");
                        false
                    }
                }
            }
            Err(e) => {
                tracing::warn!("update: unzipping {}: {e}", package.display());
                false
            }
        };
        let _ = std::fs::remove_dir_all(&dir);
        ok
    }

    fn emit(&self, now: UpdateState) {
        let mut state = lock(&self.state);
        for on_change in &state.1 {
            on_change(dup(&now));
        }
        state.0 = now;
    }
}

/// The running app's designated requirement when it's certificate-signed, None when ad-hoc (`desktop/mac-update.ts` `signer()`).
#[cfg(target_os = "macos")]
fn requirement(app: &std::path::Path) -> Result<Option<String>, String> {
    let out = std::process::Command::new("codesign")
        .args(["-d", "-r-"])
        .arg(app)
        .output()
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    for line in text.lines() {
        if let Some(dr) = line.trim_start_matches("# ").strip_prefix("designated => ") {
            if dr.contains("certificate leaf = H\"") {
                return Ok(Some(dr.to_owned()));
            }
            if dr.starts_with("cdhash H\"") {
                return Ok(None);
            }
        }
    }
    Err(format!("neither a certificate nor ad-hoc: {}", text.trim()))
}

/// What went wrong, in words for the person at the app; the details go to the log.
fn reason(e: &Error) -> String {
    tracing::warn!("update: {e}");
    match e {
        Error::NotInstalled(_) => "Updates work only in an installed copy of Ping Floyd Next.",
        Error::Network(_) => "Couldn't reach the update server. Check your internet connection and try again.",
        Error::ChecksumInvalid(..) | Error::SizeInvalid(..) => "The update didn't download correctly. Try again.",
        Error::Json(_) | Error::Semver(_) | Error::InvalidPackage(_) => {
            "The update server sent something unexpected. Try again later."
        }
        _ => "The update didn't work. Try again later.",
    }
    .to_owned()
}

fn failed(reason: &str) -> UpdateState {
    UpdateState::Failed {
        reason: reason.to_owned(),
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The contract's state derives nothing, so each listener gets its own copy this way.
fn dup(s: &UpdateState) -> UpdateState {
    match s {
        UpdateState::Idle => UpdateState::Idle,
        UpdateState::Checking => UpdateState::Checking,
        UpdateState::UpToDate => UpdateState::UpToDate,
        UpdateState::Downloading { percent } => UpdateState::Downloading { percent: *percent },
        UpdateState::Ready { version } => UpdateState::Ready {
            version: version.clone(),
        },
        UpdateState::Failed { reason } => UpdateState::Failed { reason: reason.clone() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest as _;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicUsize;

    const PACKAGE: &str = "PingFloydNext-0.0.2-full.nupkg";

    /// An installed copy at 0.0.1 in a temp folder; its Update binary is an empty file, so nothing can ever run.
    struct Installed(PathBuf);

    impl Installed {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("pf-next-update-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("packages")).unwrap();
            std::fs::create_dir_all(root.join("current")).unwrap();
            std::fs::write(root.join("Update"), []).unwrap();
            std::fs::write(
                root.join("app.nuspec"),
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><package><metadata><id>PingFloydNext</id>\
                 <title>Ping Floyd Next</title><version>0.0.1</version><channel>test</channel>\
                 <mainExe>pf-desktop</mainExe></metadata></package>",
            )
            .unwrap();
            Self(root)
        }

        fn updater(&self, feed: &str) -> Inner {
            let config = VelopackLocatorConfig {
                RootAppDir: self.0.clone(),
                UpdateExePath: self.0.join("Update"),
                PackagesDir: self.0.join("packages"),
                ManifestPath: self.0.join("app.nuspec"),
                CurrentBinaryDir: self.0.join("current"),
                IsPortable: true,
            };
            let mut inner = Inner::new(feed, Some(config));
            inner.requirement = Ok(None); // the test binary stands in for an ad-hoc signed app
            inner
        }
    }

    impl Drop for Installed {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Next 0.0.2's package: on the Mac a real, ad-hoc signed app (Velopack unzips `lib/<any>/` into the .app),
    /// with 4 MB of noise so the download reports progress.
    fn package(dir: &Path) -> Vec<u8> {
        let mut x = 1u32;
        let noise: Vec<u8> = (0..4 << 20)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            })
            .collect();
        if !cfg!(target_os = "macos") {
            return noise; // only the Mac unzips and checks the package before Ready
        }
        let app = dir.join("Fake.app/Contents");
        std::fs::create_dir_all(app.join("MacOS")).unwrap();
        std::fs::create_dir_all(app.join("Resources")).unwrap();
        std::fs::write(
            app.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
            <key>CFBundleIdentifier</key><string>app.pingfloyd.next</string>
            <key>CFBundleExecutable</key><string>pf-desktop</string></dict></plist>"#,
        )
        .unwrap();
        std::fs::copy("/usr/bin/true", app.join("MacOS/pf-desktop")).unwrap();
        std::fs::write(app.join("Resources/noise"), noise).unwrap();
        let (app, nupkg) = (dir.join("Fake.app"), dir.join(PACKAGE));
        run("codesign", &["-f", "-s", "-", s(&app)]);
        run("ditto", &[s(&app), s(&dir.join("pkg/lib/app"))]);
        run(
            "ditto",
            &[
                "-c",
                "-k",
                "--norsrc",
                "--noextattr",
                "--keepParent",
                s(&dir.join("pkg/lib")),
                s(&nupkg),
            ],
        );
        std::fs::read(nupkg).unwrap()
    }

    fn s(p: &Path) -> &str {
        p.to_str().unwrap()
    }

    fn run(cmd: &str, args: &[&str]) -> String {
        let out = std::process::Command::new(cmd).args(args).output().unwrap();
        assert!(out.status.success(), "{cmd}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// A local HTTP feed with `files`, answering once `go` is sent; counts the requests.
    fn feed(files: Vec<(String, Vec<u8>)>) -> (String, mpsc::Sender<()>, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (go, wait) = mpsc::channel();
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        std::thread::spawn(move || {
            let _ = wait.recv();
            for mut conn in listener.incoming().flatten() {
                counted.fetch_add(1, Ordering::SeqCst);
                let mut req = [0; 4096];
                let n = conn.read(&mut req).unwrap_or(0);
                let path = String::from_utf8_lossy(&req[..n])
                    .split(' ')
                    .nth(1)
                    .unwrap_or("")
                    .to_owned();
                let path = path.split('?').next().unwrap_or("").trim_start_matches('/');
                let Some((_, body)) = files.iter().find(|(name, _)| name == path) else {
                    let _ = conn.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = conn.write_all(head.as_bytes());
                for piece in body.chunks(64 << 10) {
                    let _ = conn.write_all(piece);
                    std::thread::sleep(Duration::from_millis(1)); // so the download is seen in steps
                }
            }
        });
        (url, go, hits)
    }

    /// The feed's `releases.test.json`, listing `version` with `package` as its file.
    fn releases(version: &str, package: &[u8]) -> (String, Vec<u8>) {
        let sha256 = sha2::Sha256::digest(package)
            .iter()
            .fold(String::new(), |hex, b| hex + &format!("{b:02x}"));
        let json = format!(
            r#"{{"Assets":[{{"PackageId":"PingFloydNext","Version":"{version}","Type":"Full","FileName":"{PACKAGE}","SHA256":"{sha256}","Size":{}}}]}}"#,
            package.len()
        );
        ("releases.test.json".into(), json.into_bytes())
    }

    /// Subscribes and returns the states up to the first final one (the subscribe-time state included).
    fn watch(updater: &VelopackUpdater) -> mpsc::Receiver<UpdateState> {
        let (tx, rx) = mpsc::channel();
        updater.subscribe(Box::new(move |s| {
            let _ = tx.send(s);
        }));
        rx
    }

    fn until_done(rx: &mpsc::Receiver<UpdateState>) -> Vec<UpdateState> {
        let mut seen = Vec::new();
        loop {
            let s = rx.recv_timeout(Duration::from_secs(20)).expect("no final state");
            let done = matches!(
                s,
                UpdateState::UpToDate | UpdateState::Ready { .. } | UpdateState::Failed { .. }
            );
            seen.push(s);
            if done {
                return seen;
            }
        }
    }

    fn reason_of(s: &UpdateState) -> &str {
        match s {
            UpdateState::Failed { reason } => reason,
            _ => "",
        }
    }

    #[test]
    fn up_to_date() {
        let installed = Installed::new("same");
        let (url, go, _) = feed(vec![releases("0.0.1", b"x")]);
        go.send(()).unwrap();
        let updater = VelopackUpdater(Arc::new(installed.updater(&url)));
        let rx = watch(&updater);
        updater.check();
        let seen = until_done(&rx);
        assert!(matches!(
            seen[..],
            [UpdateState::Idle, UpdateState::Checking, UpdateState::UpToDate]
        ));
    }

    #[test]
    fn downloads_with_progress_then_offers_restart() {
        let installed = Installed::new("newer");
        let body = package(&installed.0.join("build"));
        let (url, go, _) = feed(vec![releases("0.0.2", &body), (PACKAGE.into(), body)]);
        go.send(()).unwrap();
        let updater = VelopackUpdater(Arc::new(installed.updater(&url)));
        let rx = watch(&updater);
        updater.restart_to_update();
        assert_eq!(reason_of(&until_done(&rx)[1]), "No update is ready to install yet.");

        updater.check();
        let seen = until_done(&rx);
        assert!(matches!(seen[0], UpdateState::Checking));
        let percents: Vec<u8> = seen
            .iter()
            .filter_map(|s| match s {
                UpdateState::Downloading { percent } => Some(*percent),
                _ => None,
            })
            .collect();
        assert!(
            percents.is_sorted() && percents.first() == Some(&0) && percents.last() == Some(&100),
            "{percents:?}"
        );
        assert!(
            percents.iter().any(|p| (1..100).contains(p)),
            "no progress in between: {percents:?}"
        );
        assert!(matches!(seen.last(), Some(UpdateState::Ready { version }) if version == "0.0.2"));
        let downloaded = installed.0.join("packages").join(PACKAGE);
        assert!(downloaded.exists());

        if cfg!(target_os = "macos") {
            // what Velopack's apply step would swap in carries no quarantine flag
            let staged = installed.0.join("staged.app");
            ::velopack::bundle::load_bundle_from_file(&downloaded)
                .unwrap()
                .extract_lib_contents_to_path(&staged, |_| {})
                .unwrap();
            for path in [&downloaded, &staged] {
                let attrs = run("xattr", &["-lr", s(path)]);
                assert!(!attrs.contains("com.apple.quarantine"), "{attrs}");
            }
            run("codesign", &["--verify", "--deep", "--strict", s(&staged)]);
        }

        // the Update binary here is an empty file: the apply step fails to start, so nothing installs or relaunches
        updater.restart_to_update();
        let seen = until_done(&rx);
        assert!(!reason_of(&seen[0]).is_empty() && reason_of(&seen[0]) != "No update is ready to install yet.");
    }

    #[test]
    fn feed_error_is_failed_in_plain_words() {
        let installed = Installed::new("down");
        let url = "http://127.0.0.1:1"; // nothing listens on port 1
        let updater = VelopackUpdater(Arc::new(installed.updater(url)));
        let rx = watch(&updater);
        updater.check();
        let seen = until_done(&rx);
        assert_eq!(
            reason_of(&seen[2]),
            "Couldn't reach the update server. Check your internet connection and try again."
        );
    }

    #[test]
    fn one_check_at_a_time() {
        let installed = Installed::new("overlap");
        let (url, go, hits) = feed(vec![releases("0.0.1", b"x")]);
        let updater = VelopackUpdater(Arc::new(installed.updater(&url)));
        let rx = watch(&updater);
        updater.check(); // waits on the feed, which hasn't started answering
        updater.check();
        assert!(!updater.0.begin(), "the timer's check must wait too");
        go.send(()).unwrap();
        let seen = until_done(&rx);
        assert!(matches!(
            seen[..],
            [UpdateState::Idle, UpdateState::Checking, UpdateState::UpToDate]
        ));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        while updater.0.busy.load(Ordering::SeqCst) {
            std::thread::yield_now(); // the final state goes out just before the check lets go
        }
        updater.check(); // and once it's done, checking works again
        assert!(matches!(
            until_done(&rx)[..],
            [UpdateState::Checking, UpdateState::UpToDate]
        ));
    }

    /// Checks for the ad-hoc signed 0.0.2 as an app whose designated requirement is `requirement`; the final state
    /// and whether the package is still there.
    #[cfg(target_os = "macos")]
    fn check_signed_as(name: &str, requirement: &str) -> (UpdateState, bool) {
        let installed = Installed::new(name);
        let body = package(&installed.0.join("build"));
        let (url, go, _) = feed(vec![releases("0.0.2", &body), (PACKAGE.into(), body)]);
        go.send(()).unwrap();
        let mut inner = installed.updater(&url);
        inner.requirement = Ok(Some(requirement.into()));
        let updater = VelopackUpdater(Arc::new(inner));
        let rx = watch(&updater);
        updater.check();
        let last = until_done(&rx).pop().unwrap();
        (last, installed.0.join("packages").join(PACKAGE).exists())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn certificate_signed_app_refuses_an_ad_hoc_update() {
        let leaf =
            r#"identifier "app.pingfloyd.next" and certificate leaf = H"0123456789abcdef0123456789abcdef01234567""#;
        let (last, kept) = check_signed_as("adhoc", leaf);
        assert_eq!(reason_of(&last), NOT_SIGNED);
        assert!(!kept, "a refused package is deleted");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_update_meeting_the_requirement_is_offered() {
        let (last, kept) = check_signed_as("meets", r#"identifier "app.pingfloyd.next""#);
        assert!(matches!(last, UpdateState::Ready { .. }), "{}", reason_of(&last));
        assert!(kept);
    }
}

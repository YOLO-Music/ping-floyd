//! [`Updater`] on Velopack (ADR-015, #907): Next's GitHub pre-releases `next-v0.N.M` (#888), checked on launch and
//! every 30 minutes. A found update downloads at once; Restart to update installs it silently and relaunches.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use ::velopack::locator::{self, LocationContext, VelopackLocator, VelopackLocatorConfig};
use ::velopack::sources::{AutoSource, GithubSource, UpdateSource};
use ::velopack::{Error, UpdateCheck, UpdateInfo, UpdateManager, VelopackAsset};
use std::path::{Path, PathBuf};

use super::{UpdateState, Updater};

/// The feed unless `PF_NEXT_UPDATE_FEED` names another: a GitHub repo, a web folder or a local folder.
// shortcut: Velopack reads only the 10 newest GitHub releases, and today's app ships several a day, so an older
// next-v release goes unseen; give Next its own feed (or a tag filter) when publishing lands (#888).
pub const DEFAULT_FEED: &str = "https://github.com/YOLO-Music/ping-floyd";
const EVERY: Duration = Duration::from_mins(30);
/// How long "You're up to date" shows before the box is back to its button.
const UP_TO_DATE_FOR: Duration = Duration::from_secs(4);
/// A download that gets no new bytes for this long is given up.
const STALL: Duration = Duration::from_mins(1);
const STALLED: &str = "The download stopped making progress. Check your internet connection and try again.";
/// The version an install was last started for, in Velopack's packages folder: still older on the next launch means
/// that install failed.
const ATTEMPT: &str = "pf-next-install-attempt";
/// The version this person last saw, in the app's settings folder (What's new).
const LAST_SEEN: &str = "last-version";
const STUCK: &str = "The last download is still stuck. Restart Ping Floyd Next to try again.";
#[cfg(target_os = "macos")]
const NOT_SIGNED: &str = "This update isn't signed by Ping Floyd, so it wasn't installed.";
#[cfg(target_os = "macos")]
const WRONG_VERSION: &str = "This update's app isn't the version it claims to be, so it wasn't installed.";

/// Called on the updater's threads with its state lock held: post to the UI thread, never call back into the updater.
type Listener = Box<dyn Fn(UpdateState) + Send>;

/// Velopack's updater. Copies share one updater; dropping them all stops the 30-minute checks.
#[derive(Clone)]
pub struct VelopackUpdater(Arc<Inner>);

struct Inner {
    /// The update manager and the installed copy, or why this copy can't update.
    app: Result<(UpdateManager, VelopackLocator), String>,
    /// The running app's designated requirement: None when it's ad-hoc signed (local builds, forks).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    requirement: Result<Option<String>, String>,
    busy: AtomicBool,
    /// [`STALL`], shorter in tests.
    stall: Duration,
    /// The version whose install failed (today's `pf-update.failed`): offered as a download, not retried this launch.
    install_failed: Option<String>,
    /// A given-up download that hasn't ended yet: it holds Velopack's lock, so checking again can't work until it does.
    stuck: Arc<AtomicBool>,
    ready: Mutex<Option<VelopackAsset>>,
    state: Mutex<(UpdateState, Vec<Listener>)>,
}

impl VelopackUpdater {
    /// Checks `PF_NEXT_UPDATE_FEED`, or [`DEFAULT_FEED`], now and every 30 minutes (installed copies only).
    #[must_use]
    pub fn start() -> Self {
        let feed = std::env::var("PF_NEXT_UPDATE_FEED").unwrap_or_else(|_| DEFAULT_FEED.into());
        let updater = Self(Arc::new(Inner::new(&feed, None)));
        if updater.0.app.is_err() {
            return updater; // a build that isn't installed (cargo run) says why only when asked
        }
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

    /// Installs a downloaded update after the app quits, without relaunching (today's install on quit); call it from
    /// the app's quit hook. Velopack's updater waits for this process to exit.
    pub fn install_on_quit(&self) {
        let (Some(asset), Ok((manager, located))) = (lock(&self.0.ready).take(), &self.0.app) else {
            return;
        };
        note_attempt(located, &asset.Version);
        if let Err(e) = manager.wait_exit_then_apply_updates(&asset, true, false, Vec::<String>::new()) {
            tracing::warn!("update: installing on quit: {e}");
        }
    }

    /// The installed version, or None in a build that isn't installed (`cargo run`).
    pub fn version(&self) -> Option<String> {
        self.0.app.as_ref().ok().map(|(m, _)| m.get_current_version_as_string())
    }

    /// After an update, the new version and its notes for the What's new pill, until [`Self::mark_seen`]. None on a
    /// first install (it just remembers the version), when nothing changed, after a rollback and in a dev build, as
    /// today's `noteVersion`. `settings` is the app's settings folder.
    // shortcut: the notes are this version's only, from Velopack's manifest, and stay empty until publishing passes
    // `vpk pack --releaseNotes` (#888); the releases skipped since `last` need their notes from the feed then too.
    pub fn whats_new(&self, settings: &Path) -> Option<WhatsNew> {
        let (manager, located) = self.0.app.as_ref().ok()?;
        let now = located.get_manifest_version();
        let last = std::fs::read_to_string(settings.join(LAST_SEEN)).ok();
        match last.as_deref().map(|v| semver::Version::parse(v.trim())) {
            Some(Ok(last)) if last < now => Some(WhatsNew {
                version: now.to_string(),
                notes: manager.get_current_release_notes_markdown().unwrap_or_default(),
            }),
            Some(Ok(last)) if last == now => None,
            _ => {
                self.mark_seen(settings); // a first install, a rollback or an unreadable file: remember, say nothing
                None
            }
        }
    }

    /// The pill was dismissed (or read): What's new stays quiet until the next update.
    pub fn mark_seen(&self, settings: &Path) {
        if let Some(v) = self.version()
            && let Err(e) = std::fs::write(settings.join(LAST_SEEN), v)
        {
            tracing::warn!("update: remembering the version: {e}");
        }
    }
}

/// What the What's new pill shows: the version updated to and its release notes (plain text, never markup).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatsNew {
    /// The version now running.
    pub version: String,
    /// Its release notes as written (Markdown source shown as text).
    pub notes: String,
}

/// Remembers that an install of `version` is starting, so the next launch can tell whether it worked.
fn note_attempt(located: &VelopackLocator, version: &str) {
    if let Err(e) = std::fs::write(attempt_file(located), version) {
        tracing::warn!("update: noting the install: {e}");
    }
}

fn attempt_file(located: &VelopackLocator) -> PathBuf {
    located.get_packages_dir().join(ATTEMPT)
}

/// The version an install was started for and that isn't running now: that install failed. Clears the note.
fn failed_install(located: &VelopackLocator) -> Option<String> {
    let file = attempt_file(located);
    let tried = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file); // one launch shows it; the next tries again
    let tried = tried.trim();
    let newer = semver::Version::parse(tried).is_ok_and(|t| t > located.get_manifest_version());
    newer.then(|| tried.to_owned())
}

impl Updater for VelopackUpdater {
    fn whats_new(&self, settings: &Path) -> Option<WhatsNew> {
        Self::whats_new(self, settings)
    }

    fn mark_seen(&self, settings: &Path) {
        Self::mark_seen(self, settings);
    }

    fn version(&self) -> Option<String> {
        Self::version(self)
    }

    fn check(&self) {
        if self.0.begin() {
            let inner = self.0.clone();
            std::thread::spawn(move || inner.run_check());
        }
    }

    fn restart_to_update(&self) {
        let ready = lock(&self.0.ready).take();
        let (Some(asset), Ok((manager, located))) = (ready, &self.0.app) else {
            self.0.emit(failed("No update is ready to install yet."));
            return;
        };
        note_attempt(located, &asset.Version);
        // Update(Mac) waits for us to exit, installs without a window and relaunches; exiting at once is what
        // Velopack's own apply_updates_and_restart does
        match manager.wait_exit_then_apply_updates(&asset, true, true, Vec::<String>::new()) {
            Ok(()) => {
                crate::mixer::flush_saves(); // exit() skips the quit hooks
                std::process::exit(0)
            }
            Err(e) => self.0.emit(failed(&reason(&e))),
        }
    }

    fn subscribe(&self, on_change: Listener) {
        let mut state = lock(&self.0.state);
        // the launch check may already have run: start the listener from where things are
        on_change(state.0.clone());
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
        let install_failed = app.as_ref().ok().and_then(|(_, located)| failed_install(located));
        let first = install_failed.as_deref().map_or(UpdateState::Idle, didnt_install);
        Self {
            install_failed,
            app,
            requirement,
            busy: AtomicBool::new(false),
            stall: STALL,
            stuck: Arc::new(AtomicBool::new(false)),
            ready: Mutex::new(None),
            state: Mutex::new((first, Vec::new())),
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

    fn run_check(self: &Arc<Self>) {
        // a downloaded update stays offered until Restart to update, rather than flickering every 30 minutes
        if lock(&self.ready).is_none() {
            let done = self.check_and_download();
            let settles = done == UpdateState::UpToDate;
            self.emit(done);
            if settles {
                let inner = Arc::downgrade(self);
                std::thread::spawn(move || {
                    std::thread::sleep(UP_TO_DATE_FOR);
                    if let Some(inner) = inner.upgrade() {
                        inner.replace(Some(&UpdateState::UpToDate), UpdateState::Idle);
                    }
                });
            }
        }
        self.busy.store(false, Ordering::SeqCst);
    }

    fn check_and_download(&self) -> UpdateState {
        let (manager, located) = match &self.app {
            Ok(app) => app,
            Err(why) => return failed(why),
        };
        if self.stuck.load(Ordering::SeqCst) {
            return failed(STUCK);
        }
        self.emit(UpdateState::Checking);
        let update = match manager.check_for_updates() {
            // the version whose install failed isn't retried until the next launch; a newer one is
            Ok(UpdateCheck::UpdateAvailable(update))
                if self.install_failed.as_deref() == Some(update.TargetFullRelease.Version.as_str()) =>
            {
                return didnt_install(&update.TargetFullRelease.Version);
            }
            Ok(UpdateCheck::UpdateAvailable(update)) => update,
            Ok(UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty) => return UpdateState::UpToDate,
            Err(e) => return failed(&reason(&e)),
        };
        #[cfg(target_os = "macos")]
        if let Some(why) = why_not(&located.get_root_dir()) {
            return failed_download(why, &update.TargetFullRelease.Version);
        }
        self.emit(UpdateState::Downloading { percent: 0 });
        let package = located
            .get_packages_dir()
            .join(::velopack::misc::get_safe_filename(&update.TargetFullRelease.FileName));
        if let Err(e) = self.download(manager, &update, &package.with_extension("partial")) {
            return failed(e.as_deref().map_or(STALLED, |e| e));
        }
        let asset = update.TargetFullRelease;
        #[cfg(target_os = "macos")]
        // shortcut: a refused update is downloaded and refused again at every check; remember its version if
        // that turns out to happen for real.
        if let Err(why) = self.staged_ok(&package, &asset.Version) {
            let _ = std::fs::remove_file(&package);
            // an unsigned update gets no link: whatever served it isn't to be trusted
            return if why == WRONG_VERSION {
                failed_download(why, &asset.Version)
            } else {
                failed(why)
            };
        }
        let version = asset.Version.clone();
        *lock(&self.ready) = Some(asset);
        UpdateState::Ready { version }
    }

    /// Downloads with progress, giving up when the `.partial` file stops growing for [`Self::stall`]:
    /// `Err(None)` then, `Err(Some(reason))` for any other failure.
    fn download(&self, manager: &UpdateManager, update: &UpdateInfo, partial: &Path) -> Result<(), Option<String>> {
        let (progress, percents) = mpsc::channel::<i16>();
        let (done_tx, done) = mpsc::channel();
        let (manager, update) = (manager.clone(), update.clone());
        // shortcut: Velopack's download can't be cancelled, so a stalled one is left to end on its own (it holds
        // Velopack's lock until then: `stuck` says so instead of a lock error)
        let stuck = self.stuck.clone();
        let deltas = !update.DeltasToTarget.is_empty();
        std::thread::spawn(move || {
            let _ = done_tx.send(manager.download_updates(&update, Some(progress)));
            stuck.store(false, Ordering::SeqCst);
        });
        let (mut size, mut moved, mut last) = (0, Instant::now(), 0);
        loop {
            let finished = done.recv_timeout(Duration::from_millis(250));
            for p in percents.try_iter() {
                (moved, last) = (Instant::now(), p); // progress counts too: a delta download fills its own .partial
                self.emit(UpdateState::Downloading {
                    percent: p.clamp(0, 100) as u8,
                });
            }
            match finished {
                Ok(result) => return result.map_err(|e| Some(reason(&e))),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(Some(reason(&Error::Other("download ended".into()))));
                }
                Err(RecvTimeoutError::Timeout) => {
                    let now = std::fs::metadata(partial).map_or(0, |m| m.len());
                    if now != size {
                        (size, moved) = (now, Instant::now());
                    } else if moved.elapsed() >= self.stall && !(deltas && last >= 70) {
                        // (from 70 % on, a delta update is patching locally: no bytes arrive, nothing is stuck)
                        tracing::warn!("update: no new bytes for {:?}, giving up", self.stall);
                        self.stuck.store(true, Ordering::SeqCst);
                        return Err(None);
                    }
                }
            }
        }
    }

    /// Unzips the update's app as Velopack's Mac apply step will, then checks its signature (a certificate-signed
    /// app takes only an update signed by the same certificate) and its version, as today's
    /// `desktop/mac-update.ts` `stage()` does.
    #[cfg(target_os = "macos")]
    fn staged_ok(&self, package: &Path, version: &str) -> Result<(), &'static str> {
        let requirement = match &self.requirement {
            Ok(r) => r.as_deref(),
            Err(e) => {
                tracing::warn!("update: can't read this app's signature: {e}");
                return Err(NOT_SIGNED);
            }
        };
        // per process: a second copy of the app checking the same update must not delete this one's folder
        let dir = package.with_extension(format!("check-{}", std::process::id()));
        let app = dir.join("Ping Floyd Next.app");
        let _ = std::fs::remove_dir_all(&dir);
        let checked = ::velopack::bundle::load_bundle_from_file(package)
            .and_then(|b| b.extract_lib_contents_to_path(&app, |_| {}))
            .map_err(|e| format!("unzipping {}: {e}", package.display()))
            .and_then(|()| {
                let mut verify = std::process::Command::new("codesign");
                verify.args(["--verify", "--deep", "--strict"]);
                if let Some(r) = requirement {
                    verify.arg(format!("-R={r}"));
                }
                command(verify.arg(&app)).map_err(|e| format!("signature refused: {e}"))
            })
            .map_err(|e| (NOT_SIGNED, e))
            .and_then(|_| {
                let plist = app.join("Contents/Info.plist");
                let mut read = std::process::Command::new("plutil");
                read.args(["-extract", "CFBundleShortVersionString", "raw"]).arg(plist);
                match command(&mut read) {
                    Ok(v) if v.trim() == version => Ok(()),
                    Ok(v) => Err((WRONG_VERSION, format!("the app is {}, the release {version}", v.trim()))),
                    Err(e) => Err((WRONG_VERSION, e)),
                }
            });
        let _ = std::fs::remove_dir_all(&dir);
        checked.map_err(|(why, detail)| {
            tracing::warn!("update: {detail}");
            why
        })
    }

    fn emit(&self, now: UpdateState) {
        self.replace(None, now);
    }

    /// Moves to `now`; with `from`, only if that's still the state.
    fn replace(&self, from: Option<&UpdateState>, now: UpdateState) {
        let mut state = lock(&self.state);
        if from.is_some_and(|f| *f != state.0) {
            return;
        }
        for on_change in &state.1 {
            on_change(now.clone());
        }
        state.0 = now;
    }
}

/// The running app's designated requirement when it's certificate-signed, None when ad-hoc (`desktop/mac-update.ts` `signer()`).
#[cfg(target_os = "macos")]
fn requirement(app: &Path) -> Result<Option<String>, String> {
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

/// Why this copy can't replace itself (today's `whyNot`): Velopack swaps the bundle inside its folder.
#[cfg(target_os = "macos")]
fn why_not(app: &Path) -> Option<&'static str> {
    if app.to_string_lossy().contains("/AppTranslocation/") {
        return Some("Move Ping Floyd Next to your Applications folder to update it in the app.");
    }
    // the swap renames the bundle within its folder: both must be writable (a disk image is read-only)
    let writable = |p: &Path| {
        std::process::Command::new("test")
            .arg("-w")
            .arg(p)
            .status()
            .is_ok_and(|s| s.success())
    };
    if !app.parent().is_some_and(writable) || !writable(app) {
        return Some(
            "Ping Floyd Next's folder isn't writable (or it runs from the disk image), so it can't update itself.",
        );
    }
    None
}

/// Runs a tool and returns its output, or its error text.
#[cfg(target_os = "macos")]
fn command(cmd: &mut std::process::Command) -> Result<String, String> {
    match cmd.output() {
        Ok(out) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
        Err(e) => Err(e.to_string()),
    }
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
        download: None,
    }
}

/// The update to `version` was started but this is still the old version: offer the download instead.
fn didnt_install(version: &str) -> UpdateState {
    failed_download(
        &format!("The update to {version} didn't install. Download it and install it by hand."),
        version,
    )
}

/// A failure this copy can't get past by itself: `reason` plus the release page to download `version` from by hand.
fn failed_download(reason: &str, version: &str) -> UpdateState {
    UpdateState::Failed {
        reason: reason.to_owned(),
        download: Some(download_page(version)),
    }
}

/// The release page for `version`, built from our repo and the `next-v` tag, never a URL from the feed's text. A
/// version that isn't plain semver characters gets the releases page instead.
fn download_page(version: &str) -> String {
    const RELEASES: &str = "https://github.com/YOLO-Music/ping-floyd/releases";
    if !version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    {
        format!("{RELEASES}/tag/next-v{version}")
    } else {
        RELEASES.to_owned() // not /latest: that skips pre-releases, and every next-v release is one
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// An installed copy at 0.0.1, `Next.app` in a temp folder; its Update binary is an empty file, so nothing can
    /// ever run.
    struct Installed(PathBuf);

    impl Installed {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("pf-next-update-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let root = folder.join("Next.app");
            std::fs::create_dir_all(root.join("packages")).unwrap();
            std::fs::create_dir_all(root.join("current")).unwrap();
            std::fs::write(root.join("Update"), []).unwrap();
            std::fs::write(
                root.join("app.nuspec"),
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><package><metadata><id>PingFloydNext</id>\
                 <title>Ping Floyd Next</title><version>0.0.1</version><channel>test</channel>\
                 <mainExe>pf-desktop</mainExe><releaseNotes>Faster joins.</releaseNotes></metadata></package>",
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
            let folder = self.0.parent().unwrap();
            let _ = std::process::Command::new("chmod").arg("755").arg(folder).status();
            let _ = std::fs::remove_dir_all(folder);
        }
    }

    /// Next's package: on the Mac a real, ad-hoc signed app whose Info.plist says `version` (Velopack unzips
    /// `lib/<any>/` into the .app), with 4 MB of noise so the download reports progress.
    fn package(dir: &Path, version: &str) -> Vec<u8> {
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
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
                <key>CFBundleIdentifier</key><string>app.pingfloyd.next</string>
                <key>CFBundleShortVersionString</key><string>{version}</string>
                <key>CFBundleExecutable</key><string>pf-desktop</string></dict></plist>"#
            ),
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

    /// A local HTTP feed with `files`, answering once `go` is sent; counts the requests. With `stall`, a package
    /// sends its first 64 KB and then nothing.
    fn feed(files: Vec<(String, Vec<u8>)>, stall: bool) -> (String, mpsc::Sender<()>, Arc<AtomicUsize>) {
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
                    if stall && path == PACKAGE {
                        std::thread::sleep(Duration::from_secs(30));
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(1)); // so the download is seen in steps
                }
            }
        });
        (url, go, hits)
    }

    /// The feed's `releases.test.json`, listing `version` with `package` as its file, and notes with a link that
    /// must never reach the app's download link.
    fn releases(version: &str, package: &[u8]) -> (String, Vec<u8>) {
        let sha256 = sha2::Sha256::digest(package)
            .iter()
            .fold(String::new(), |hex, b| hex + &format!("{b:02x}"));
        let json = format!(
            r#"{{"Assets":[{{"PackageId":"PingFloydNext","Version":"{version}","Type":"Full","FileName":"{PACKAGE}","SHA256":"{sha256}","Size":{},"NotesMarkdown":"Get it at https://evil.example/next.dmg"}}]}}"#,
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
            UpdateState::Failed { reason, .. } => reason,
            _ => "",
        }
    }

    #[test]
    fn up_to_date() {
        let installed = Installed::new("same");
        let (url, go, _) = feed(vec![releases("0.0.1", b"x")], false);
        go.send(()).unwrap();
        let updater = VelopackUpdater(Arc::new(installed.updater(&url)));
        let rx = watch(&updater);
        updater.check();
        let seen = until_done(&rx);
        assert!(matches!(
            seen[..],
            [UpdateState::Idle, UpdateState::Checking, UpdateState::UpToDate]
        ));
        // "You're up to date" for a few seconds, then just the button again
        let next = rx.recv_timeout(UP_TO_DATE_FOR + Duration::from_secs(5)).unwrap();
        assert_eq!(next, UpdateState::Idle);
    }

    #[test]
    fn downloads_with_progress_then_offers_restart() {
        let installed = Installed::new("newer");
        let body = package(&installed.0.join("build"), "0.0.2");
        let (url, go, _) = feed(vec![releases("0.0.2", &body), (PACKAGE.into(), body)], false);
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

        // the next launch is still 0.0.1: that install failed, so it offers the download and doesn't retry
        let relaunched = VelopackUpdater(Arc::new(installed.updater(&url)));
        let rx = watch(&relaunched);
        let first = rx.recv().unwrap();
        assert!(reason_of(&first).contains("didn't install"), "{first:?}");
        assert!(matches!(&first, UpdateState::Failed { download: Some(d), .. } if d.ends_with("/tag/next-v0.0.2")));
        relaunched.check(); // the feed still offers 0.0.2: not retried this launch (a newer version would be)
        assert_eq!(until_done(&rx), [UpdateState::Checking, first]);
        // and the launch after that tries again
        let again = VelopackUpdater(Arc::new(installed.updater(&url)));
        assert_eq!(watch(&again).recv().unwrap(), UpdateState::Idle);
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
        let (url, go, hits) = feed(vec![releases("0.0.1", b"x")], false);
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
        let body = package(&installed.0.join("build"), "0.0.2");
        let (url, go, _) = feed(vec![releases("0.0.2", &body), (PACKAGE.into(), body)], false);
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

    #[test]
    fn a_stalled_download_gives_up() {
        let installed = Installed::new("stall");
        let body = vec![7; 1 << 20];
        let (url, go, _) = feed(vec![releases("0.0.2", &body), (PACKAGE.into(), body)], true);
        go.send(()).unwrap();
        let mut inner = installed.updater(&url);
        inner.stall = Duration::from_secs(1);
        let updater = VelopackUpdater(Arc::new(inner));
        let rx = watch(&updater);
        updater.check();
        assert_eq!(reason_of(until_done(&rx).last().unwrap()), STALLED);
        while updater.0.busy.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        updater.check(); // the stuck download still holds Velopack's lock: say restart, not a lock error
        assert_eq!(reason_of(until_done(&rx).last().unwrap()), STUCK);
    }

    #[test]
    fn the_download_link_is_ours_whatever_the_feed_says() {
        let page = "https://github.com/YOLO-Music/ping-floyd/releases";
        assert_eq!(download_page("0.2.3"), format!("{page}/tag/next-v0.2.3"));
        assert_eq!(
            download_page("1.0.0-beta.1+b5"),
            format!("{page}/tag/next-v1.0.0-beta.1+b5")
        );
        for odd in [
            "",
            "https://evil.example",
            "0.2.3/../../evil",
            "0.2.3?x=https://evil.example",
            "0.2 3",
        ] {
            assert_eq!(download_page(odd), page, "{odd}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_copy_that_cant_replace_itself_says_why_and_links_our_release() {
        let installed = Installed::new("readonly");
        run("chmod", &["555", s(installed.0.parent().unwrap())]); // like a disk image
        let (url, go, hits) = feed(vec![releases("0.0.2", b"x")], false);
        go.send(()).unwrap();
        let updater = VelopackUpdater(Arc::new(installed.updater(&url)));
        let rx = watch(&updater);
        updater.check();
        let last = until_done(&rx).pop().unwrap();
        let UpdateState::Failed { reason, download } = last else {
            panic!("{last:?}");
        };
        assert!(reason.contains("isn't writable"), "{reason}");
        // the feed's notes carry a link; the app's is built from our repo and the release's version
        assert_eq!(
            download.as_deref(),
            Some("https://github.com/YOLO-Music/ping-floyd/releases/tag/next-v0.0.2")
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1, "nothing downloaded");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn why_a_copy_cant_replace_itself() {
        let installed = Installed::new("why");
        assert_eq!(why_not(&installed.0), None);
        let moved = Path::new("/private/var/folders/x/T/AppTranslocation/ABC/d/Ping Floyd Next.app");
        assert!(why_not(moved).unwrap().contains("Applications"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_update_whose_app_has_another_version_is_refused_with_a_link() {
        let installed = Installed::new("version");
        let body = package(&installed.0.join("build"), "0.0.3");
        let (url, go, _) = feed(vec![releases("0.0.2", &body), (PACKAGE.into(), body)], false);
        go.send(()).unwrap();
        let updater = VelopackUpdater(Arc::new(installed.updater(&url)));
        let rx = watch(&updater);
        updater.check();
        let last = until_done(&rx).pop().unwrap();
        assert_eq!(reason_of(&last), WRONG_VERSION);
        assert!(matches!(last, UpdateState::Failed { download: Some(_), .. }));
        assert!(!installed.0.join("packages").join(PACKAGE).exists());
    }

    #[test]
    fn install_on_quit_takes_the_ready_update_and_never_exits_here() {
        let installed = Installed::new("quit");
        let body = package(&installed.0.join("build"), "0.0.2");
        let (url, go, _) = feed(vec![releases("0.0.2", &body), (PACKAGE.into(), body)], false);
        go.send(()).unwrap();
        let updater = VelopackUpdater(Arc::new(installed.updater(&url)));
        let rx = watch(&updater);
        updater.check();
        assert!(matches!(until_done(&rx).pop(), Some(UpdateState::Ready { .. })));
        updater.install_on_quit(); // the inert Update binary can't start: logged, and this test process lives on
        assert!(lock(&updater.0.ready).is_none());
    }

    #[test]
    fn an_install_that_worked_is_forgotten() {
        let installed = Installed::new("worked");
        std::fs::write(installed.0.join("packages").join(ATTEMPT), "0.0.1").unwrap(); // tried 0.0.1, running 0.0.1
        let updater = VelopackUpdater(Arc::new(installed.updater("http://127.0.0.1:1")));
        assert_eq!(watch(&updater).recv().unwrap(), UpdateState::Idle);
        assert!(!installed.0.join("packages").join(ATTEMPT).exists());
    }

    #[test]
    fn whats_new_shows_after_an_update_only() {
        let installed = Installed::new("whatsnew");
        let settings = installed.0.join("settings");
        std::fs::create_dir_all(&settings).unwrap();
        let updater = VelopackUpdater(Arc::new(installed.updater("http://127.0.0.1:1")));
        let last = || std::fs::read_to_string(settings.join(LAST_SEEN)).unwrap();
        assert_eq!(updater.whats_new(&settings), None, "a first install says nothing");
        assert_eq!(last(), "0.0.1");
        std::fs::write(settings.join(LAST_SEEN), "0.0.0").unwrap();
        let shown = WhatsNew {
            version: "0.0.1".into(),
            notes: "Faster joins.".into(),
        };
        assert_eq!(updater.whats_new(&settings), Some(shown.clone()));
        assert_eq!(updater.whats_new(&settings), Some(shown), "until it's dismissed");
        updater.mark_seen(&settings);
        assert_eq!(updater.whats_new(&settings), None);
        std::fs::write(settings.join(LAST_SEEN), "0.0.5").unwrap();
        assert_eq!(updater.whats_new(&settings), None, "a rollback says nothing");
        assert_eq!(last(), "0.0.1");
        assert_eq!(updater.version().as_deref(), Some("0.0.1"));
    }
}

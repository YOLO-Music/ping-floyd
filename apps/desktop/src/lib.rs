//! Next's identity and start-up files (ADR-003).
pub mod account_store;
pub mod app_link;
pub mod autostart;
pub mod call;
pub mod capture;
pub mod files;
pub mod host;
mod images;
pub mod import;
pub mod ingame;
pub mod invite;
pub mod jam_export;
pub mod keys;
pub mod me;
pub mod media;
pub mod mixer;
pub mod palette;
pub mod platform;
pub mod prefs;
pub mod rooms;
pub mod settings_nav;
pub mod single_instance;
pub mod speller;
pub mod update;
pub mod views;
pub mod widgets;

use std::path::{Path, PathBuf};
use std::{fs, io};

/// The app's display name.
pub const APP_NAME: &str = "Ping Floyd Next";
/// The app id.
pub const APP_ID: &str = "app.pingfloyd.next";

/// Command-line flags.
#[allow(clippy::struct_excessive_bools)] // independent on/off flags, as on the command line
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    /// Never open an audio device or play sound (test copies).
    pub mute_audio: bool,
    /// Quit once the first frame is drawn (the ADR-003 test uses it).
    pub exit_after_first_frame: bool,
    /// Write a "first interactive frame" line to this file.
    pub bench_log: Option<PathBuf>,
    /// The room server to join rooms on (a local `wrangler dev`, for tests); today's server by default.
    pub server: Option<String>,
    /// Start the fake updater in this state (`idle`, `checking`, `uptodate`, `downloading`, `ready`, `failed`), for UI tests.
    pub fake_update: Option<String>,
    /// Open the mixer's window at start too, for UI tests and screenshots (no room needed).
    pub open_mixer: bool,
    /// Share made-up screens, windows and cameras that draw test pictures (UI tests, and where pf-capture has no backend).
    pub fake_capture: bool,
    /// Keep this copy's settings in `profiles/<name>` of the settings folder, so two copies never share files (#1058).
    pub profile: Option<String>,
    /// A `pingfloyd://` link the system started this launch with (the Discord sign-in's way back).
    pub link: Option<String>,
    /// Test copies only (with `--mute-audio`), for on-screen checks without a mouse: once in a room, open User
    /// settings at this section (`account`, `app`, `appearance`, ...).
    pub open_settings: Option<String>,
    /// Test copies only: once in a room, open the jam room on a new song with the audio and MIDI files of this folder
    /// on new tracks (at least 3), a marker and a note; a song that already has tracks is left alone.
    pub open_jam: Option<PathBuf>,
    /// Test copies only: with `--open-jam`, `--jam-mode mix` shows the Console, `chat` the song chat, `notes` the Notes
    /// panel (`jam` is the plain room).
    pub jam_mode: Option<String>,
    /// Test copies only: a JSON file of timed steps run once in a room (`views/demo.rs`).
    pub smoke: Option<PathBuf>,
}

impl Args {
    /// Parses the arguments after the program name; an unknown flag or a missing value is an error.
    /// What the OS passes at launch: a `pingfloyd://` link is kept (`app_link::proof_of` checks it); a `pingfloyd-next://`
    /// link and macOS's old `-psn_` process id are ignored.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut out = Self::default();
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--mute-audio" => out.mute_audio = true,
                "--fake-capture" => out.fake_capture = true,
                "--profile" => {
                    let n = it.next().ok_or("--profile needs a name")?;
                    // a folder name only: never a path out of the settings folder
                    if n.is_empty()
                        || n.len() > 40
                        || !n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    {
                        return Err("--profile takes letters, digits, - and _".into());
                    }
                    out.profile = Some(n);
                }
                "--exit-after-first-frame" => out.exit_after_first_frame = true,
                "--open-mixer" => out.open_mixer = true,
                "--open-settings" => out.open_settings = Some(it.next().ok_or("--open-settings needs a section")?),
                "--open-jam" => out.open_jam = Some(it.next().ok_or("--open-jam needs a folder")?.into()),
                "--smoke" => out.smoke = Some(it.next().ok_or("--smoke needs a file")?.into()),
                "--jam-mode" => match it.next() {
                    Some(m) if ["mix", "jam", "chat", "notes"].contains(&m.as_str()) => out.jam_mode = Some(m),
                    _ => return Err("--jam-mode takes mix, jam, chat or notes".into()),
                },
                // read from the process arguments (`platform::launched_at_login`): the Run key's flag
                crate::autostart::HIDDEN => {}
                "--bench-log" => out.bench_log = Some(it.next().ok_or("--bench-log needs a file")?.into()),
                "--server" => out.server = Some(it.next().ok_or("--server needs an address")?),
                "--fake-update" => out.fake_update = Some(it.next().ok_or("--fake-update needs a state")?),
                s if s.starts_with("pingfloyd://") => out.link = Some(a),
                // shortcut: other links are dropped, not opened; keep them here when joining by link lands.
                s if s.starts_with("pingfloyd-next://") || s.starts_with("-psn_") => {}
                _ => return Err(format!("unknown argument {a}")),
            }
        }
        Ok(out)
    }
}

/// The folder that holds every app's settings: `%APPDATA%` or `~/Library/Application Support`.
#[must_use]
pub fn settings_base() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("HOME").map(|h| Path::new(&h).join("Library/Application Support"))
    }
}

/// Creates Next's own settings folder under `base` and returns it. Nothing else is written outside it.
pub fn prepare_settings(base: &Path) -> io::Result<PathBuf> {
    let dir = base.join(APP_NAME);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The folder this copy keeps its files in: `settings` itself, or `settings/profiles/<name>` for a `--profile` copy.
pub fn profile_dir(settings: &Path, profile: Option<&str>) -> io::Result<PathBuf> {
    let dir = profile.map_or_else(|| settings.to_path_buf(), |p| settings.join("profiles").join(p));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Appends the bench line the comparison harness reads (ADR-004).
pub fn write_bench_line(file: &Path, started: std::time::Instant) -> io::Result<()> {
    use io::Write;
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let mut f = fs::OpenOptions::new().create(true).append(true).open(file)?;
    writeln!(
        f,
        "first interactive frame unix_ms={unix_ms} since_start_ms={}",
        started.elapsed().as_millis()
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn writes_only_inside_its_settings_folder() {
        let base = std::env::temp_dir().join(format!("pf-next-test-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let dir = prepare_settings(&base).unwrap();
        assert!(dir.ends_with(APP_NAME));
        let names: Vec<_> = fs::read_dir(&base).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, [APP_NAME]);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn parses_flags() {
        let a = Args::parse(["--mute-audio", "--bench-log", "b.txt", "--open-mixer"].map(String::from)).unwrap();
        assert_eq!(
            a,
            Args {
                mute_audio: true,
                exit_after_first_frame: false,
                bench_log: Some("b.txt".into()),
                server: None,
                fake_update: None,
                open_mixer: true,
                fake_capture: false,
                profile: None,
                link: None,
                ..Args::default()
            }
        );
        assert!(Args::parse(["--nope".to_string()]).is_err());
        let d =
            Args::parse(["--open-jam", "d", "--jam-mode", "mix", "--open-settings", "app"].map(String::from)).unwrap();
        assert_eq!(
            (d.open_jam, d.jam_mode.as_deref(), d.open_settings.as_deref()),
            (Some("d".into()), Some("mix"), Some("app"))
        );
        assert!(Args::parse(["--jam-mode", "x"].map(String::from)).is_err());
        let launched = Args::parse(["-psn_0_12345", "pingfloyd-next://join/abc", "--mute-audio"].map(String::from));
        assert!(Args::parse(["--fake-capture".to_string()]).unwrap().fake_capture);
        assert_eq!(
            launched.unwrap(),
            Args {
                mute_audio: true,
                exit_after_first_frame: false,
                bench_log: None,
                server: None,
                fake_update: None,
                open_mixer: false,
                fake_capture: false,
                profile: None,
                link: None,
                ..Args::default()
            }
        );
        let link = "pingfloyd://discord?proof=123456";
        assert_eq!(
            Args::parse([link, "--mute-audio"].map(String::from))
                .unwrap()
                .link
                .as_deref(),
            Some(link)
        );
        assert!(Args::parse(["--bench-log".to_string()]).is_err());
        assert_eq!(
            Args::parse(["--profile", "b2"].map(String::from))
                .unwrap()
                .profile
                .as_deref(),
            Some("b2")
        );
        assert!(Args::parse(["--profile", "../x"].map(String::from)).is_err());
        assert!(Args::parse(["--profile".to_string()]).is_err());
    }
}

//! The app opens once per computer, like Discord: a second launch shows the first window and exits. Test copies
//! (`--mute-audio`) skip this, so several can run side by side (each with its own `--profile`).
#![allow(unsafe_code)] // the Win32 mutex and window calls, each with its SAFETY note
use std::path::Path;

use tokio::sync::mpsc;

/// Held for the life of the process.
pub struct Guard {
    #[allow(dead_code)] // held, never read
    held: Held,
    /// Mac: each later launch, asking this copy to show its window (on Windows that launch raises it itself).
    pub shows: Option<mpsc::UnboundedReceiver<()>>,
}

#[cfg(windows)]
type Held = usize;
#[cfg(target_os = "macos")]
type Held = Option<std::fs::File>;
#[cfg(not(any(windows, target_os = "macos")))]
type Held = ();

/// Takes the lock, or (when another copy holds it) shows that copy's window and returns `None`. `settings`: the Mac
/// keeps its lock file there, Windows the port its first copy listens on. `link`: a `pingfloyd://` link this launch was
/// started with, handed to the first copy, which sends it to `links` (the Mac gets links from the system instead, as
/// events: `Application::on_open_urls`).
#[must_use]
pub fn acquire(settings: &Path, link: Option<&str>, links: mpsc::UnboundedSender<String>) -> Option<Guard> {
    #[cfg(windows)]
    {
        if let Some(held) = win::lock("Local\\PingFloydNext-SingleInstance\0") {
            if let Err(e) = win::listen(settings, links) {
                eprintln!("single-instance: a second launch can't hand this copy a link: {e}");
            }
            return Some(Guard { held, shows: None });
        }
        if let Some(url) = link {
            win::hand_off(settings, url);
        }
        show_first();
        None
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (link, links);
        let (tx, rx) = mpsc::unbounded_channel();
        match mac::acquire(settings, tx) {
            Ok(Some(file)) => Some(Guard {
                held: Some(file),
                shows: Some(rx),
            }),
            Ok(None) => None,
            // an unreadable settings folder fails later with a clearer message; don't refuse to start here
            Err(e) => {
                eprintln!("single-instance lock: {e}");
                Some(Guard {
                    held: None,
                    shows: None,
                })
            }
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (settings, link, links);
        Some(Guard { held: (), shows: None })
    }
}

/// Windows: the first copy listens on a loopback port (127.0.0.1 only) and writes it, with a random token, to
/// `instance.port` (`<port> <token>`, readable by this user only); a later launch that started with a link sends it
/// there as one `open <token> <url>` line. Another local process can reach the port but can't read the file, so a line
/// without the token is dropped; the receiver still takes the link as untrusted (`app_link::proof_of`).
#[cfg(windows)]
mod win {
    use std::fmt::Write as _;
    use std::io::{self, Read as _, Write as _};
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
    use std::os::windows::process::CommandExt as _;
    use std::path::Path;
    use std::time::Duration;

    use tokio::sync::mpsc::UnboundedSender;

    const PORT_FILE: &str = "instance.port";

    /// Takes the mutex `name` (NUL-terminated), or `None` when another copy still holds it after 3 s: an update
    /// restarts us while the old copy is still closing.
    pub fn lock(name: &str) -> Option<usize> {
        use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let name: Vec<u16> = name.encode_utf16().collect();
        for _ in 0..20 {
            // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call.
            let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
            // SAFETY: reads the thread's last error right after the call above.
            let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            if !h.is_null() && !exists {
                return Some(h as usize);
            }
            // our own handle would keep the lock alive after the other copy has closed
            // SAFETY: `h` is the handle just opened, or null, which CloseHandle refuses; nothing uses it after this.
            unsafe { CloseHandle(h) };
            std::thread::sleep(Duration::from_millis(150));
        }
        None
    }

    fn new_token() -> io::Result<String> {
        let mut b = [0u8; 16];
        // SAFETY: `b` is 16 writable bytes; no algorithm handle with the system-preferred RNG flag.
        let st = unsafe {
            windows_sys::Win32::Security::Cryptography::BCryptGenRandom(
                std::ptr::null_mut(),
                b.as_mut_ptr(),
                16,
                windows_sys::Win32::Security::Cryptography::BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if st != 0 {
            return Err(io::Error::other("no random bytes"));
        }
        Ok(b.iter().fold(String::new(), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        }))
    }

    pub fn listen(settings: &Path, links: UnboundedSender<String>) -> io::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let token = new_token()?;
        let file = settings.join(PORT_FILE);
        let _ = std::fs::remove_file(&file);
        // empty first, then user-only, then the secret: it is never readable by others
        std::fs::write(&file, "")?;
        let me = std::env::var("USERNAME").unwrap_or_default();
        let locked = std::process::Command::new("icacls")
            .arg(&file)
            .args(["/inheritance:r", "/grant:r", &format!("{me}:F")])
            .creation_flags(0x0800_0000)
            .output()
            .is_ok_and(|o| o.status.success());
        if !locked {
            return Err(io::Error::other("couldn't restrict instance.port to this user"));
        }
        std::fs::write(&file, format!("{} {token}", listener.local_addr()?.port()))?;
        std::thread::Builder::new()
            .name("single-instance".into())
            .spawn(move || {
                let want = format!("open {token} ");
                for conn in listener.incoming() {
                    let Ok(conn) = conn else { continue };
                    let _ = conn.set_read_timeout(Some(Duration::from_secs(1)));
                    let mut line = String::new();
                    if (&conn).take(300).read_to_string(&mut line).is_ok()
                        && let Some(url) = line.trim().strip_prefix(want.as_str())
                        && links.send(url.to_owned()).is_err()
                    {
                        break; // the app is gone
                    }
                }
            })?;
        Ok(())
    }

    pub fn hand_off(settings: &Path, url: &str) -> bool {
        let Some((port, token)) = std::fs::read_to_string(settings.join(PORT_FILE))
            .ok()
            .and_then(|t| t.trim().split_once(' ').map(|(p, k)| (p.to_owned(), k.to_owned())))
        else {
            return false;
        };
        let Ok(port) = port.parse::<u16>() else { return false };
        let to = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        TcpStream::connect_timeout(&to, Duration::from_millis(500))
            .and_then(|mut s| s.write_all(format!("open {token} {url}\n").as_bytes()))
            .is_ok()
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    mod tests {
        use super::*;

        /// Quit and quickly reopen: the new copy starts trying while the old one still holds the lock.
        #[test]
        fn a_new_copy_gets_the_lock_once_the_old_one_has_closed() {
            let name = format!("Local\\pf-lock-{}\0", std::process::id());
            let old = lock(&name).expect("the first copy takes the lock");
            let closing = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                // SAFETY: `old` is the open handle `lock` returned; nothing uses it after this.
                unsafe { windows_sys::Win32::Foundation::CloseHandle(old as _) };
            });
            assert!(lock(&name).is_some(), "the old copy has closed");
            closing.join().unwrap();
        }

        #[test]
        fn a_link_reaches_the_first_copy_only_with_its_token() {
            let dir = std::env::temp_dir().join(format!("pf-link-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            listen(&dir, tx).unwrap();
            // a stranger who knows the port but not the token
            let port: u16 = std::fs::read_to_string(dir.join(PORT_FILE))
                .unwrap()
                .split(' ')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let mut bad = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            bad.write_all(b"open 00 pingfloyd://discord?proof=999999\n").unwrap();
            drop(bad);
            assert!(hand_off(&dir, "pingfloyd://discord?proof=123456"));
            assert_eq!(rx.blocking_recv().as_deref(), Some("pingfloyd://discord?proof=123456"));
            assert!(rx.try_recv().is_err(), "the tokenless line was dropped");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}

/// The Mac's lock: `instance.lock` in the settings folder, `flock`ed while the first copy runs, holds the path of a
/// socket it listens on. A second launch that finds it locked sends that socket "show" and exits. No Win32-style
/// window search: the first copy may be hidden in the menu bar, and only it can bring itself back.
#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions, TryLockError};
    use std::hash::{Hash as _, Hasher as _};
    use std::io::{self, Read as _, Write as _};
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use tokio::sync::mpsc::UnboundedSender;

    const SHOW: &[u8] = b"show\n";

    /// The lock (`Some`, held while the file is open), or `None` once this launch was handed to the first copy.
    pub fn acquire(dir: &Path, shows: UnboundedSender<()>) -> io::Result<Option<File>> {
        let path = dir.join("instance.lock");
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        // an update restarts us while the old copy is still closing, and a first copy may not listen yet: retry a while
        for _ in 0..20 {
            match file.try_lock() {
                Ok(()) => {
                    // keep the lock even when later launches can't reach us: two copies on one settings folder is worse
                    let socket = listen(dir, shows).and_then(|socket| {
                        file.set_len(0)?;
                        file.write_all(socket.as_os_str().as_bytes())
                    });
                    if let Err(e) = socket {
                        eprintln!("single-instance: a second launch can't reach this copy: {e}");
                    }
                    return Ok(Some(file));
                }
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(e)) => return Err(e),
            }
            if hand_off(&path) {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        Ok(None) // it holds the lock but doesn't answer: one copy still runs, so this one doesn't
    }

    /// Tells the copy holding the lock at `path` to show itself.
    fn hand_off(path: &Path) -> bool {
        let Ok(socket) = std::fs::read(path) else { return false };
        UnixStream::connect(OsStr::from_bytes(&socket))
            .and_then(|mut s| s.write_all(SHOW))
            .is_ok()
    }

    /// Listens for later launches; each "show" goes to `shows`. The socket is named after `dir` (only one copy holds
    /// its lock, so a file there is a dead copy's) and in the temp folder: a socket path must stay under 104 bytes.
    fn listen(dir: &Path, shows: UnboundedSender<()>) -> io::Result<PathBuf> {
        let mut h = std::hash::DefaultHasher::new();
        dir.hash(&mut h);
        let socket = std::env::temp_dir().join(format!("pf-next-{:016x}.sock", h.finish()));
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket)?;
        std::thread::Builder::new()
            .name("single-instance".into())
            .spawn(move || {
                for conn in listener.incoming() {
                    let Ok(mut conn) = conn else { continue };
                    let _ = conn.set_read_timeout(Some(Duration::from_secs(1)));
                    let mut got = [0; SHOW.len()];
                    if conn.read_exact(&mut got).is_ok() && got == SHOW && shows.send(()).is_err() {
                        break; // the app is gone
                    }
                }
            })?;
        Ok(socket)
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    mod tests {
        use tokio::sync::mpsc::unbounded_channel;

        use super::*;

        #[test]
        fn a_second_launch_hands_off_to_the_first_and_the_lock_frees_when_it_ends() {
            let dir = std::env::temp_dir().join(format!("pf-single-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let (tx, mut first_shows) = unbounded_channel();
            let first = acquire(&dir, tx).unwrap().expect("the first copy takes the lock");
            let (tx, _) = unbounded_channel();
            assert!(acquire(&dir, tx).unwrap().is_none(), "the second hands off");
            assert_eq!(
                first_shows.blocking_recv(),
                Some(()),
                "and the first is asked to show itself"
            );
            // a copy that ended no longer answers: its listener thread lives on in this test process, so take its
            // socket away. Without that, a test elsewhere forking while `first` was open can hold the lock a moment
            // longer, and the third launch would hand off to the still-answering listener (the old flake).
            let socket = std::fs::read(dir.join("instance.lock")).unwrap();
            drop(first);
            std::fs::remove_file(OsStr::from_bytes(&socket)).unwrap();
            let (tx, _) = unbounded_channel();
            assert!(acquire(&dir, tx).unwrap().is_some(), "free again once the first ends");
            let _ = std::fs::remove_file(OsStr::from_bytes(&std::fs::read(dir.join("instance.lock")).unwrap()));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}

/// Brings the running copy's window to the front (its title is the app's name, or "<room> - <app's name>").
#[cfg(windows)]
fn show_first() {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> i32 {
        let mut buf = [0u16; 256];
        // SAFETY: `buf` is 256 u16s, which is what is passed.
        let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 256) };
        let title = String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)]);
        // SAFETY: plain window calls on a handle EnumWindows just gave us.
        if title.ends_with(crate::APP_NAME) {
            // hidden in the tray too: ShowWindow(SW_RESTORE) brings it back
            // SAFETY: restoring and raising a window handle EnumWindows just gave us.
            unsafe {
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
            return 0;
        }
        1
    }
    // SAFETY: `each` matches the callback type.
    unsafe { EnumWindows(Some(each), 0) };
}

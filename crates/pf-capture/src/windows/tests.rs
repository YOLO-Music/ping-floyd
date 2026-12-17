//! Synthetic checks on this machine: our own test window, never the user's screen; no sound played.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ::windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use ::windows::Win32::Graphics::Gdi::{CreateSolidBrush, HBRUSH, InvalidateRect};
use ::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use ::windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
    SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use ::windows::core::w;

use super::graphics::own_pid;
use crate::{
    CameraId, CaptureError, Fps, PixelFormat, Res, Source, SourceId, SourceKind, cameras, list_sources,
    start_app_audio, start_camera, start_video,
};

unsafe extern "system" fn proc(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: forwarding the window's own message.
    unsafe { DefWindowProcW(w, msg, wp, lp) }
}

/// A plain green 640×360-ish window of ours, shown without taking focus.
struct TestWindow(HWND);

impl TestWindow {
    fn new() -> Self {
        // SAFETY: a class and window owned by this test; destroyed on drop.
        unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance.into(),
                lpszClassName: w!("pf-capture-test"),
                hbrBackground: HBRUSH(CreateSolidBrush(::windows::Win32::Foundation::COLORREF(0x0000_FF00)).0),
                ..Default::default()
            };
            RegisterClassW(&raw const class); // fails harmlessly when another test registered it
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("pf-capture-test"),
                w!("pf-capture test window"),
                WS_OVERLAPPEDWINDOW,
                40,
                40,
                656,
                399,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .unwrap();
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            Self(window)
        }
    }

    fn source(&self) -> Source {
        Source {
            id: SourceId(format!("window:{}", self.0.0 as isize)),
            kind: SourceKind::Window,
            title: "pf-capture test window".into(),
            app: String::new(),
            thumbnail: None,
        }
    }

    /// Pumps this thread's messages for `d`, so the window paints.
    fn pump(d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end {
            let mut msg = MSG::default();
            // SAFETY: a standard message loop on the thread that owns the window.
            unsafe {
                while PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&raw const msg);
                    DispatchMessageW(&raw const msg);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// A test window in a child process (this test binary again, running only `window_of_a_child`): our own
/// windows are never captured, and a process we started is how plug-in editors look.
struct ChildWindow {
    child: Child,
    window: HWND,
}

impl ChildWindow {
    fn new() -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::tests::window_of_a_child",
                "--ignored",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .stdin(Stdio::piped()) // held open: the child keeps its window until it's killed or we exit
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let window = out
            .lines()
            .map_while(Result::ok)
            .find_map(|l| l.strip_prefix("window=").and_then(|w| w.parse::<isize>().ok()))
            .unwrap();
        Self {
            child,
            window: HWND(window as _),
        }
    }

    fn source(&self) -> Source {
        Source {
            id: SourceId(format!("window:{}", self.window.0 as isize)),
            kind: SourceKind::Window,
            title: "pf-capture test window".into(),
            app: String::new(),
            thumbnail: None,
        }
    }

    /// Asks the child to repaint (the OS sends a frame only when the window changes).
    fn repaint(&self) {
        // SAFETY: any window handle; a gone one just fails.
        let _ = unsafe { InvalidateRect(Some(self.window), None, true) };
    }
}

impl Drop for ChildWindow {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Set for the child that only holds a window.
const CHILD: &str = "PF_CAPTURE_TEST_CHILD";

/// The child's half of `ChildWindow`: shows a window, says its handle, and pumps until killed or its parent goes.
#[test]
#[ignore = "run by ChildWindow in a child process"]
#[expect(clippy::print_stdout, reason = "the parent reads the window handle from stdout")]
fn window_of_a_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let window = TestWindow::new();
    println!("window={}", window.0.0 as isize);
    let (gone_tx, gone) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_line(&mut String::new()); // EOF: the parent exited
        let _ = gone_tx.send(());
    });
    while gone.try_recv().is_err() {
        TestWindow::pump(Duration::from_millis(50));
    }
    drop(window);
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: our window, destroyed once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

#[test]
fn lists_screens_first_and_leaves_out_our_own_windows() {
    let window = TestWindow::new();
    let child = ChildWindow::new();
    TestWindow::pump(Duration::from_millis(100));
    let sources = list_sources().unwrap();
    assert!(
        sources.iter().any(|s| s.id == child.source().id),
        "a window of a process we started (a plug-in editor) can be shared, without its sound"
    );
    assert!(
        sources.first().is_some_and(|s| s.kind == SourceKind::Screen),
        "a screen first: {sources:?}"
    );
    assert!(
        !sources.iter().any(|s| s.id == window.source().id),
        "our own window is never offered"
    );
}

#[test]
fn captures_a_window_as_nv12_at_the_asked_size() {
    let window = ChildWindow::new();
    std::thread::sleep(Duration::from_millis(200));
    let stream = match start_video(&window.source(), Res::P480, Fps::F30) {
        Err(CaptureError::Unsupported(why)) => return eprintln!("skipped: {why}"), // GPU-less CI runners
        stream => stream.unwrap(),
    };
    let mut got = Vec::new();
    let end = Instant::now() + Duration::from_secs(5);
    // the OS sends a frame only when the window changes: repaint it
    while got.len() < 3 && Instant::now() < end {
        window.repaint();
        std::thread::sleep(Duration::from_millis(20));
        while let Ok(frame) = stream.frames.try_recv() {
            got.push(frame);
        }
    }
    assert!(got.len() >= 3, "got {} frames", got.len());
    let frame = &got[got.len() - 1];
    assert_eq!(frame.format, PixelFormat::Nv12);
    assert!(
        frame.height <= 480 && frame.width <= 853 && frame.width % 2 == 0,
        "{frame:?}"
    );
    assert_eq!(frame.pixels.len(), (frame.width * frame.height * 3 / 2) as usize);
    assert!(got.windows(2).all(|p| p[0].at <= p[1].at));
    // the client area is green: Y of BT.601 green (0,255,0) is ~145 limited range; the title bar is lighter or darker
    let mid = (frame.height / 2 * frame.width + frame.width / 2) as usize;
    assert!(
        (120..=175).contains(&frame.pixels[mid]),
        "centre luma {}",
        frame.pixels[mid]
    );
}

#[test]
fn a_closed_window_ends_its_share() {
    use std::sync::mpsc::RecvTimeoutError;
    let window = ChildWindow::new();
    std::thread::sleep(Duration::from_millis(200));
    let stream = match start_video(&window.source(), Res::P480, Fps::F30) {
        Err(CaptureError::Unsupported(why)) => return eprintln!("skipped: {why}"), // GPU-less CI runners
        stream => stream.unwrap(),
    };
    // SAFETY: the child's window; DefWindowProc destroys it on WM_CLOSE.
    let _ = unsafe {
        ::windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(window.window),
            ::windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
            WPARAM(0),
            LPARAM(0),
        )
    };
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match stream.frames.recv_timeout(Duration::from_millis(50)) {
            Err(RecvTimeoutError::Disconnected) => break,
            _ => assert!(Instant::now() < end, "frames still open 5 s after the window closed"),
        }
    }
}

#[test]
fn a_gone_window_is_not_found() {
    let source = Source {
        id: SourceId("window:1".into()),
        kind: SourceKind::Window,
        title: String::new(),
        app: String::new(),
        thumbnail: None,
    };
    assert_eq!(
        start_video(&source, Res::P720, Fps::F30).err(),
        Some(CaptureError::NotFound)
    );
    assert_eq!(start_app_audio(&source).err(), Some(CaptureError::NotFound));
}

#[test]
fn our_own_windows_are_never_captured() {
    let window = TestWindow::new();
    assert_eq!(
        start_video(&window.source(), Res::P480, Fps::F30).err(),
        Some(CaptureError::NotFound)
    );
    assert_eq!(start_app_audio(&window.source()).err(), Some(CaptureError::NotFound));
}

#[test]
fn a_window_of_a_process_we_started_never_gives_its_sound() {
    let window = ChildWindow::new();
    assert_eq!(
        start_app_audio(&window.source()).err(),
        Some(CaptureError::Unsupported(super::tree::OURS))
    );
}

/// Silent: loops back this test process, which plays nothing; checks activation, start and stop.
#[test]
fn process_loopback_starts_and_stops() {
    use ::windows::Win32::Media::Audio::{
        IMMDeviceEnumerator, MMDeviceEnumerator, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, eConsole, eRender,
    };
    use ::windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
    super::com();
    // SAFETY: plain COM calls on a thread with COM.
    let output = unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .and_then(|e| e.GetDefaultAudioEndpoint(eRender, eConsole))
    };
    if output.is_err() {
        return; // no audio output here (CI runners): nothing to loop back
    }
    let mut stream = super::loopback::start(own_pid(), PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let _ = stream.ring.pop(); // silence, or nothing: either is fine
    drop(stream.running);
}

#[test]
fn lists_cameras_and_an_unknown_one_is_not_found_and_frees_the_slot() {
    assert!(cameras().is_ok());
    let id = CameraId::from_saved("no such camera".into());
    let first = start_camera(&id, Res::P720, Fps::F30).err();
    // with camera access off in Windows' privacy settings (CI runners) Media Foundation refuses before it looks
    assert!(
        matches!(first, Some(CaptureError::NotFound | CaptureError::PermissionDenied)),
        "{first:?}"
    );
    assert_eq!(start_camera(&id, Res::P720, Fps::F30).err(), first); // not CameraBusy
}

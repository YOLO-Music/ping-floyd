//! The Windows half of `platform` (#1082): the notification-area (tray) icon with its menu, hiding the app to it and
//! bringing it back. The icon lives on its own thread with a hidden window and a message loop, as Win32 wants; the UI
//! thread only hands it the menu and reads the picks off a channel. Each unsafe call has its SAFETY note.
#![allow(unsafe_code, clippy::borrow_as_ptr)] // the windows crate takes `*const` where we hold references
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;

use tokio::sync::mpsc::UnboundedSender;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, EnumThreadWindows, GetCursorPos, GetMessageW, IsIconic, IsWindowVisible, KillTimer, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow, SetTimer, ShowWindowAsync, TPM_BOTTOMALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};

use super::TrayRow;

/// The icon's message to its window; `lParam` is the mouse message.
const WM_ICON: u32 = WM_APP + 1;
/// The UI thread: the tooltip or a balloon changed (`wParam` 0 or 1).
const WM_CHANGED: u32 = WM_APP + 2;
/// The retry timer's id, and how often (ms) and how many times it tries to add an icon Explorer wouldn't take.
const RETRY: usize = 1;
const RETRY_MS: u32 = 1000;
const RETRIES: u32 = 30;
static TRIES: AtomicU32 = AtomicU32::new(0);
/// Whether the notification area has our icon right now.
static ADDED: AtomicBool = AtomicBool::new(false);

/// Whether the icon is in the notification area (a hidden start needs it, else nothing could show the window).
pub fn tray_icon_added() -> bool {
    ADDED.load(Ordering::Relaxed)
}

/// The tag of the row that shows the window: a click on the icon does the same (views/tray.rs `Pick::Open`).
pub const OPEN_TAG: isize = 0;

struct OwnedRow {
    label: String,
    checked: bool,
    enabled: bool,
    /// `None`: a separator.
    tag: Option<isize>,
}

/// What the icon thread shows; one tray per process.
#[derive(Default)]
struct Shared {
    rows: Vec<OwnedRow>,
    tip: String,
    /// Unread: the icon wears a red dot.
    dot: bool,
    balloon: Option<(String, String)>,
    picks: Option<UnboundedSender<isize>>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    rows: Vec::new(),
    tip: String::new(),
    dot: false,
    balloon: None,
    picks: None,
});

fn shared() -> std::sync::MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The tray icon and its menu. Gone when dropped.
pub struct Tray {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    /// Starts the icon; a picked row's tag goes to `picks`. If Explorer isn't up yet (a login start) the add is retried
    /// every second for a while, and again on `TaskbarCreated`; see `tray_icon_added`. `None` only if the window can't be made.
    pub fn new(picks: UnboundedSender<isize>) -> Option<Self> {
        shared().picks = Some(picks);
        let (ready, hwnd) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || run(&ready))
            .ok()?;
        match hwnd.recv() {
            Ok(Some(hwnd)) => Some(Self {
                hwnd,
                thread: Some(thread),
            }),
            _ => None,
        }
    }

    /// Its menu, and the unread count in its tooltip.
    pub fn set(&self, rows: &[TrayRow], unread: &str) {
        {
            let mut s = shared();
            s.rows = rows
                .iter()
                .map(|r| match *r {
                    TrayRow::Item {
                        label,
                        checked,
                        enabled,
                        tag,
                    } => OwnedRow {
                        label: label.to_owned(),
                        checked,
                        enabled,
                        tag: Some(tag),
                    },
                    TrayRow::Separator => OwnedRow {
                        label: String::new(),
                        checked: false,
                        enabled: false,
                        tag: None,
                    },
                })
                .collect();
            s.dot = !unread.is_empty();
            s.tip = if unread.is_empty() {
                crate::APP_NAME.to_owned()
            } else {
                format!("{} ({unread})", crate::APP_NAME)
            };
        }
        self.poke(0);
    }

    /// A balloon from the icon (the one-time "still running in the tray").
    pub fn balloon(&self, title: &str, text: &str) {
        shared().balloon = Some((title.to_owned(), text.to_owned()));
        self.poke(1);
    }

    fn poke(&self, what: usize) {
        // SAFETY: posts to the icon's window, which lives until `drop`; a failed post (it's gone) is harmless.
        unsafe { PostMessageW(Some(HWND(self.hwnd as _)), WM_CHANGED, WPARAM(what), LPARAM(0)) }.ok();
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: as in `poke`: WM_CLOSE makes the window thread delete the icon and end its loop.
        unsafe { PostMessageW(Some(HWND(self.hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0)) }.ok();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        shared().picks = None;
    }
}

/// The icon thread: a hidden window, the icon, and the message loop until the window closes.
fn run(ready: &std::sync::mpsc::Sender<Option<isize>>) {
    // SAFETY: plain Win32 window setup on this thread; every pointer outlives its call.
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            let _ = ready.send(None);
            return;
        };
        let class = w!("PingFloydNextTray");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc); // a second tray in the process finds it there: fine
        // not message-only: those never get "TaskbarCreated", and the icon must come back when Explorer restarts
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class,
            w!("Ping Floyd Next tray"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            let _ = ready.send(None);
            return;
        };
        if !add(hwnd) {
            TRIES.store(0, Ordering::Relaxed);
            SetTimer(Some(hwnd), RETRY, RETRY_MS, None);
        }
        let _ = ready.send(Some(hwnd.0 as isize));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Adds the icon and remembers whether it took.
fn add(hwnd: HWND) -> bool {
    let ok = icon(hwnd, NIM_ADD);
    ADDED.store(ok, Ordering::Relaxed);
    ok
}

/// Adds or updates the icon (`NIM_ADD` or `NIM_MODIFY`) with the current tooltip and balloon. `true` when it worked.
fn icon(hwnd: HWND, op: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE) -> bool {
    let (tip, dot, balloon) = {
        let mut s = shared();
        (s.tip.clone(), s.dot, s.balloon.take())
    };
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_ICON,
        hIcon: app_icon(dot),
        ..Default::default()
    };
    put(&mut nid.szTip, if tip.is_empty() { crate::APP_NAME } else { &tip });
    if let Some((title, text)) = balloon {
        nid.uFlags |= NIF_INFO;
        nid.dwInfoFlags = NIIF_INFO;
        put(&mut nid.szInfoTitle, &title);
        put(&mut nid.szInfo, &text);
    }
    // SAFETY: `nid` is filled and lives through the call.
    unsafe { Shell_NotifyIconW(op, &nid) }.as_bool()
}

/// Copies `s` into a fixed UTF-16 field, cut to fit, NUL-ended.
fn put(dst: &mut [u16], s: &str) {
    let room = dst.len() - 1;
    let units: Vec<u16> = s.encode_utf16().take(room).collect();
    dst[..units.len()].copy_from_slice(&units);
    dst[units.len()] = 0;
}

/// The app's icon (the build's `icon.png` at 32 px), with a red dot at the corner when `dot` (unread); each made once. A
/// null handle (Windows' blank icon) if it can't be.
fn app_icon(dot: bool) -> windows::Win32::UI::WindowsAndMessaging::HICON {
    static ICONS: [std::sync::OnceLock<isize>; 2] = [std::sync::OnceLock::new(), std::sync::OnceLock::new()];
    let h = *ICONS[usize::from(dot)].get_or_init(|| {
        let png = include_bytes!("../../../../build/icon.png");
        let Ok(img) = image::load_from_memory(png) else {
            return 0;
        };
        let mut img = image::imageops::resize(&img.to_rgba8(), 32, 32, image::imageops::FilterType::Lanczos3);
        if dot {
            red_dot(&mut img);
        }
        icon_from_rgba(32, 32, img.as_raw()).map_or(0, |i| i.0 as isize)
    });
    windows::Win32::UI::WindowsAndMessaging::HICON(h as _)
}

/// A red disc (today's unread dot) in the bottom right of a 32 px icon.
fn red_dot(img: &mut image::RgbaImage) {
    for (x, y, p) in img.enumerate_pixels_mut() {
        let (dx, dy) = (x as f32 - 24., y as f32 - 24.);
        if dx * dx + dy * dy <= 7.5 * 7.5 {
            *p = image::Rgba([0xe5, 0x30, 0x35, 0xff]);
        }
    }
}

/// An icon from `w`×`h` RGBA pixels.
pub fn icon_from_rgba(w: i32, h: i32, rgba: &[u8]) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    let bgra: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[2], p[1], p[0], p[3]])
        .collect();
    let mask = vec![0u8; (w as usize).div_ceil(8).next_multiple_of(2) * h as usize]; // 1-bit AND mask: all opaque
    // SAFETY: both buffers are the size CreateIcon reads (w*h*4 and the 1-bit mask rows, word-aligned) and are copied.
    unsafe {
        CreateIcon(
            GetModuleHandleW(None).ok().map(Into::into),
            w,
            h,
            1,
            32,
            mask.as_ptr(),
            bgra.as_ptr(),
        )
    }
    .ok()
}

/// The icon window's procedure: clicks, the menu, changes from the UI thread, Explorer restarting.
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: RegisterWindowMessageW with a constant string.
    let created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    match msg {
        WM_ICON => match lp.0 as u32 {
            WM_LBUTTONUP => send(OPEN_TAG),
            WM_RBUTTONUP => menu(hwnd),
            _ => {}
        },
        WM_CHANGED => {
            icon(hwnd, NIM_MODIFY);
        }
        WM_CLOSE => {
            // SAFETY: closing our own window from its own thread.
            unsafe { DestroyWindow(hwnd) }.ok();
        }
        WM_DESTROY => {
            let nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                ..Default::default()
            };
            ADDED.store(false, Ordering::Relaxed);
            // SAFETY: removes our icon; the loop ends.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                PostQuitMessage(0);
            }
        }
        WM_TIMER if wp.0 == RETRY => {
            if add(hwnd) || TRIES.fetch_add(1, Ordering::Relaxed) >= RETRIES {
                // SAFETY: our own timer on our own window.
                let _ = unsafe { KillTimer(Some(hwnd), RETRY) };
            }
        }
        m if m == created => {
            add(hwnd);
        }
        _ => {
            // SAFETY: the default handling for what we don't.
            return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
        }
    }
    LRESULT(0)
}

fn send(tag: isize) {
    if let Some(p) = &shared().picks {
        let _ = p.send(tag); // the app is gone only at quit
    }
}

/// Shows the menu at the cursor and sends the row picked. Row ids are the tags plus one (0 means nothing).
fn menu(hwnd: HWND) {
    let rows: Vec<(String, bool, bool, Option<isize>)> = shared()
        .rows
        .iter()
        .map(|r| (r.label.clone(), r.checked, r.enabled, r.tag))
        .collect();
    // SAFETY: a popup menu built, shown and destroyed here; the label buffers live through each call.
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        for (label, checked, enabled, tag) in &rows {
            if let Some(tag) = tag {
                let mut flags = MF_STRING;
                if *checked {
                    flags |= MF_CHECKED;
                }
                if !*enabled {
                    flags |= MF_GRAYED;
                }
                let text: Vec<u16> = label.encode_utf16().chain([0]).collect();
                let _ = AppendMenuW(m, flags, (*tag + 1) as usize, PCWSTR(text.as_ptr()));
            } else {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            }
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // the menu closes on a click elsewhere only if its owner is the foreground window
        let _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenu(
            m,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            at.x,
            at.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        if id.0 > 0 {
            send(id.0 as isize - 1);
        }
    }
}

/// The windows `hide_app` hid, so `show_app` shows exactly those.
static HIDDEN: Mutex<Vec<isize>> = Mutex::new(Vec::new());

/// Hides every visible window of the app (the main one and the mixer's) to the tray. The call goes on.
pub fn hide_app(_cx: &mut gpui::App) {
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> BOOL {
        // posted, not sent: the window is mid-update when this runs, and a sent message would re-enter it
        // SAFETY: plain window calls on a handle EnumThreadWindows just gave us.
        if unsafe { IsWindowVisible(hwnd) }.as_bool() {
            // SAFETY: as above.
            let _ = unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
            HIDDEN
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(hwnd.0 as isize);
        }
        true.into()
    }
    // SAFETY: `each` matches the callback type; it runs inside this call.
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(0));
    }
}

/// Shows what `hide_app` hid, and restores a minimized window.
pub fn show_app() {
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> BOOL {
        let mut hidden = HIDDEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = hwnd.0 as isize;
        // SAFETY: plain window calls on a handle EnumThreadWindows just gave us.
        unsafe {
            if let Some(i) = hidden.iter().position(|h| *h == key) {
                hidden.swap_remove(i);
                let _ = ShowWindowAsync(hwnd, SW_SHOW);
            } else if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
        }
        true.into()
    }
    // SAFETY: as in `hide_app`.
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(0));
    }
}

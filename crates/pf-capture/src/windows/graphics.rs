//! Screens and windows through Windows.Graphics.Capture.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ::windows::Foundation::TypedEventHandler;
use ::windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use ::windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use ::windows::Graphics::DirectX::DirectXPixelFormat;
use ::windows::Graphics::SizeInt32;
use ::windows::Win32::Foundation::{HWND, LPARAM, RECT};
use ::windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
use ::windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use ::windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use ::windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use ::windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use ::windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use ::windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use ::windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetShellWindow, GetWindow, GetWindowLongPtrW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use ::windows::core::{BOOL, Interface, PWSTR, Ref, factory};

use super::convert::Converter;
use super::mta;
use crate::video::{FrameInfo, FrameSink, frame_channel};
use crate::{CaptureError, Fps, PixelFormat, Res, Running, Source, SourceId, SourceKind, VideoStream};

/// Buffers in the OS frame pool.
const OS_BUFFERS: i32 = 2;

pub(crate) fn list_sources() -> Result<Vec<Source>, CaptureError> {
    let mut monitors: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only pushes into `monitors`, which outlives the call.
    unsafe { EnumDisplayMonitors(None, None, Some(push_monitor), LPARAM(&raw mut monitors as isize)) }.ok()?;
    let mut windows: Vec<HWND> = Vec::new();
    // SAFETY: as above, for `windows`.
    unsafe { EnumWindows(Some(push_window), LPARAM(&raw mut windows as isize)) }?;
    // shortcut: no thumbnails (each needs a capture per source); the share picker can add them via start_video.
    let screens = monitors.into_iter().enumerate().map(|(n, m)| Source {
        id: SourceId(format!("screen:{}", m.0 as isize)),
        kind: SourceKind::Screen,
        title: format!("Screen {}", n + 1),
        app: String::new(),
        thumbnail: None,
    });
    let ours = own_pid();
    let windows = windows.into_iter().filter_map(|w| {
        let pid = window_pid(w);
        // ours first, before any call that could message our own (maybe waiting) UI thread
        if pid == ours || !shareable(w) {
            return None;
        }
        // GetWindowText reads another process's caption without messaging it, so a hung app can't stall us
        let title = window_title(w);
        (!title.is_empty()).then(|| Source {
            id: SourceId(format!("window:{}", w.0 as isize)),
            kind: SourceKind::Window,
            title,
            app: app_name(pid),
            thumbnail: None,
        })
    });
    Ok(screens.chain(windows).collect())
}

unsafe extern "system" fn push_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
    // SAFETY: list is the &mut Vec list_sources passed, alive for the enumeration.
    unsafe { &mut *(list.0 as *mut Vec<HMONITOR>) }.push(monitor);
    true.into()
}

unsafe extern "system" fn push_window(window: HWND, list: LPARAM) -> BOOL {
    // SAFETY: list is the &mut Vec list_sources passed, alive for the enumeration.
    unsafe { &mut *(list.0 as *mut Vec<HWND>) }.push(window);
    true.into()
}

/// A top-level window someone would pick: visible, not a tool window, popup or the desktop (its title is checked apart).
fn shareable(w: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: w came from EnumWindows; the out-pointers are valid for their sizes.
    unsafe {
        IsWindowVisible(w).as_bool()
            && GetWindow(w, GW_OWNER).is_err()
            && w != GetShellWindow()
            && (GetWindowLongPtrW(w, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0) == 0
            && DwmGetWindowAttribute(w, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4).is_ok()
            && cloaked == 0
    }
}

pub(super) fn own_pid() -> u32 {
    // SAFETY: no arguments.
    unsafe { GetCurrentProcessId() }
}

pub(super) fn window_pid(w: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: pid is a valid out-pointer.
    unsafe { GetWindowThreadProcessId(w, Some(&raw mut pid)) };
    pid
}

fn window_title(w: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: buf is writable for its length.
    let len = unsafe { GetWindowTextW(w, &mut buf) };
    String::from_utf16_lossy(&buf[..usize::try_from(len).unwrap_or(0)])
}

/// The exe's name without `.exe`, or empty when the process can't be opened.
fn app_name(pid: u32) -> String {
    // SAFETY: a query-only handle, closed when `process` drops.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return String::new();
    };
    let process = super::Owned(process);
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buf is writable for len characters.
    if unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &raw mut len) }
        .is_err()
    {
        return String::new();
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    let file = path.rsplit('\\').next().unwrap_or(&path);
    file.strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file)
        .to_owned()
}

/// The window or monitor a source id names, if it still exists.
pub(super) enum Target {
    Window(HWND),
    Screen(HMONITOR),
}

pub(super) fn target(id: &SourceId) -> Result<Target, CaptureError> {
    let (kind, handle) = id.0.split_once(':').ok_or(CaptureError::NotFound)?;
    let handle: isize = handle.parse().map_err(|_| CaptureError::NotFound)?;
    match kind {
        "window" => {
            let w = HWND(handle as _);
            // SAFETY: IsWindow accepts any value.
            // a gone window's handle may now be one of ours: never captured, as if gone
            if unsafe { IsWindow(Some(w)) }.as_bool() && window_pid(w) != own_pid() {
                Ok(Target::Window(w))
            } else {
                Err(CaptureError::NotFound)
            }
        }
        "screen" => {
            let m = HMONITOR(handle as _);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: GetMonitorInfoW accepts any value; info is a valid MONITORINFO with its size set.
            if unsafe { GetMonitorInfoW(m, &raw mut info) }.as_bool() {
                Ok(Target::Screen(m))
            } else {
                Err(CaptureError::NotFound) // unplugged
            }
        }
        _ => Err(CaptureError::NotFound),
    }
}

pub(crate) fn start_video(source: &Source, res: Res, fps: Fps) -> Result<VideoStream, CaptureError> {
    mta();
    if !::windows::Graphics::Capture::GraphicsCaptureSession::IsSupported()? {
        return Err(CaptureError::Unsupported(
            "Windows.Graphics.Capture needs Windows 10 1903 or later",
        ));
    }
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    // SAFETY: the handle was checked to exist, a window or a screen.
    let item: GraphicsCaptureItem = unsafe {
        match target(&source.id)? {
            Target::Window(w) => interop.CreateForWindow(w),
            Target::Screen(m) => interop.CreateForMonitor(m),
        }
    }?;
    let converter = Converter::new(res, fps)?;
    let device: IDirect3DDevice = converter.winrt_device()?;
    let size = item.Size()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        OS_BUFFERS,
        size,
    )?;
    let session = pool.CreateCaptureSession(&item)?;
    let _ = session.SetIsBorderRequired(false); // Windows 11 only; older ones keep the yellow border
    let _ = session.SetMinUpdateInterval(::windows::Foundation::TimeSpan {
        Duration: 10_000_000 / i64::from(fps.per_second()),
    });
    let (sink, frames) = frame_channel();
    let state = Arc::new(Mutex::new(State {
        converter,
        device,
        size,
        sink: Some(sink),
        gap: frame_gap(fps),
        last: None,
    }));
    let arrived = state.clone();
    pool.FrameArrived(&TypedEventHandler::new(
        move |pool: Ref<Direct3D11CaptureFramePool>, _| {
            if let Some(pool) = pool.as_ref() {
                arrived.lock().unwrap_or_else(PoisonError::into_inner).on_frame(pool)?;
            }
            Ok(())
        },
    ))?;
    session.StartCapture()?;
    let stop = Arc::new(AtomicBool::new(false));
    let watch = watch(source.id.clone(), Arc::downgrade(&state), stop.clone())?;
    let running = Running::new(move || {
        stop.store(true, Ordering::Relaxed);
        watch.thread().unpark();
        let _ = watch.join();
        let _ = session.Close();
        let _ = pool.Close();
    });
    Ok(VideoStream { frames, running })
}

/// Ends the share when its window closes or its screen goes: drops the sink, so `frames` disconnects instead of
/// freezing on the last frame. (The item's Closed event never came in testing, for a closed or a killed window.)
/// Runs until the share stops (unparked) or the source goes.
fn watch(id: SourceId, state: Weak<Mutex<State>>, stop: Arc<AtomicBool>) -> Result<JoinHandle<()>, CaptureError> {
    thread::Builder::new()
        .name("pf-capture share watch".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                thread::park_timeout(Duration::from_millis(250));
                if target(&id).is_err() {
                    if let Some(state) = state.upgrade() {
                        state.lock().unwrap_or_else(PoisonError::into_inner).sink = None;
                    }
                    return;
                }
            }
        })
        .map_err(|e| CaptureError::Os(e.to_string()))
}

/// The least time between sent frames: a little under 1/fps, so a source at exactly fps isn't halved by jitter.
fn frame_gap(fps: Fps) -> Duration {
    Duration::from_micros(900_000 / u64::from(fps.per_second()))
}

// SAFETY: the D3D11 and WinRT device objects are free-threaded (the device is multithread-protected), and State
// is only touched under its mutex, one frame at a time.
unsafe impl Send for State {}

struct State {
    converter: Converter,
    device: IDirect3DDevice,
    size: SizeInt32,
    /// `None` once the window closed or the screen went.
    sink: Option<FrameSink>,
    gap: Duration,
    last: Option<Instant>,
}

impl State {
    fn on_frame(&mut self, pool: &Direct3D11CaptureFramePool) -> ::windows::core::Result<()> {
        let frame = pool.TryGetNextFrame()?;
        let Some(sink) = self.sink.as_mut() else {
            return Ok(());
        };
        let size = frame.ContentSize()?;
        if size != self.size {
            // the window was resized: new buffers at the new size, frames from the next one on
            self.size = size;
            return pool.Recreate(
                &self.device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                OS_BUFFERS,
                size,
            );
        }
        let at = to_instant(frame.SystemRelativeTime()?.Duration);
        if self
            .last
            .is_some_and(|last| at.saturating_duration_since(last) < self.gap)
        {
            return Ok(());
        }
        self.last = Some(at);
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: the surface is a D3D11 texture; it lives until `frame` drops at the end of this call.
        let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a live texture; desc is a valid out-pointer.
        unsafe { texture.GetDesc(&raw mut desc) };
        // a frame queued before a Recreate has the new content size on an old, smaller surface: never read past it
        let (w, h) = (
            u32::try_from(size.Width).unwrap_or(0).min(desc.Width),
            u32::try_from(size.Height).unwrap_or(0).min(desc.Height),
        );
        self.converter.convert(&texture, w, h, |out_w, out_h, copy| {
            let info = FrameInfo {
                format: PixelFormat::Nv12,
                width: out_w,
                height: out_h,
                stride: out_w,
                at,
            };
            sink.send(info, (out_w * out_h * 3 / 2) as usize, |b| copy(b));
        })
    }
}

/// A QPC time in 100 ns units (what `WinRT`'s `SystemRelativeTime` gives) as an `Instant` (also QPC on Windows).
pub(super) fn to_instant(qpc_100ns: i64) -> Instant {
    let (mut now, mut freq) = (0i64, 0i64);
    // SAFETY: valid out-pointers; both calls can't fail on XP and later.
    unsafe {
        let _ = QueryPerformanceCounter(&raw mut now);
        let _ = QueryPerformanceFrequency(&raw mut freq);
    }
    let now_100ns = (i128::from(now) * 10_000_000 / i128::from(freq.max(1))) as i64;
    let age = Duration::from_nanos(u64::try_from(now_100ns - qpc_100ns).unwrap_or(0) * 100);
    let here = Instant::now();
    here.checked_sub(age).unwrap_or(here)
}

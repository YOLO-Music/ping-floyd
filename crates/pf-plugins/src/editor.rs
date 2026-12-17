//! A plug-in's editor in a top-level window of our own, on the UI thread (ADR-025): an `HWND` on Windows, an
//! `NSWindow` on the Mac (the main thread). Its × hides it; the app closes it.

#[cfg(windows)]
pub(crate) use imp::Editor;
#[cfg(all(windows, test))]
pub(crate) use imp::pump;
#[cfg(target_os = "macos")]
pub(crate) use mac::Editor;

/// Never made elsewhere: `open` refuses.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) enum Editor {}

#[cfg(not(any(windows, target_os = "macos")))]
impl Editor {
    pub(crate) fn open(
        _controller: &vst3::ComPtr<vst3::Steinberg::Vst::IEditController>,
        _title: &str,
    ) -> Result<Self, crate::Error> {
        Err(crate::Error::Unsupported("plug-in editors on this OS"))
    }
    pub(crate) fn show(&self) {
        match *self {}
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::ptr;

    use objc2::rc::{Retained, autoreleasepool};
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
    use vst3::Steinberg::Vst::{IEditController, IEditControllerTrait, ViewType};
    use vst3::Steinberg::{
        IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewTrait, ViewRect, kInternalError, kInvalidArgument,
        kPlatformTypeNSView, tresult,
    };
    use vst3::{Class, ComPtr, ComWrapper};

    use crate::error::{Error, check};
    use crate::host::{guard, raw};

    fn size(r: &ViewRect) -> NSSize {
        NSSize::new(f64::from(r.right - r.left), f64::from(r.bottom - r.top))
    }

    /// The editor window's frame: the plug-in asks it to resize.
    struct Frame {
        window: Retained<NSWindow>,
    }

    impl Class for Frame {
        type Interfaces = (IPlugFrame,);
    }

    impl IPlugFrameTrait for Frame {
        unsafe fn resizeView(&self, view: *mut IPlugView, r: *mut ViewRect) -> tresult {
            guard(kInternalError, || {
                // SAFETY: the plug-in's own view pointer, valid through the call, or null.
                let view = unsafe { vst3::ComRef::from_raw(view) };
                let (Some(view), false) = (view, r.is_null()) else {
                    return kInvalidArgument;
                };
                // SAFETY: the plug-in's rect, checked non-null, valid through the call.
                let rect = unsafe { &mut *r };
                self.window.setContentSize(size(rect));
                // SAFETY: the plug-in's own view with its rect, on the main thread.
                unsafe { view.onSize(rect) }
            })
        }
    }

    pub(crate) struct Editor {
        view: Option<ComPtr<IPlugView>>,
        _frame: ComWrapper<Frame>,
        window: Retained<NSWindow>,
    }

    impl Editor {
        pub(crate) fn open(controller: &ComPtr<IEditController>, title: &str) -> Result<Self, Error> {
            // Its own pool, so nothing the view autoreleases outlives the plug-in in an outer one (spike M0f, AU).
            autoreleasepool(|_| Self::open_in_pool(controller, title))
        }

        fn open_in_pool(controller: &ComPtr<IEditController>, title: &str) -> Result<Self, Error> {
            let mtm = MainThreadMarker::new().ok_or(Error::Unsupported("plug-in editors off the main thread"))?;
            // SAFETY: VST3 calls on the main thread with locals that outlive them; createView hands over one
            // reference, which ComPtr owns.
            let (view, rect) = unsafe {
                let view = ComPtr::<IPlugView>::from_raw(controller.createView(ViewType::kEditor))
                    .ok_or(Error::Missing("editor"))?;
                check(
                    view.isPlatformTypeSupported(kPlatformTypeNSView),
                    "isPlatformTypeSupported(NSView)",
                )?;
                let mut r: ViewRect = std::mem::zeroed();
                check(view.getSize(&raw mut r), "getSize")?;
                (view, r)
            };
            // SAFETY: a fresh window on the main thread. We keep it, so AppKit must not free it on close: × only
            // hides it.
            let window = unsafe {
                let w = NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(mtm),
                    NSRect::new(NSPoint::new(0.0, 0.0), size(&rect)),
                    NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable,
                    NSBackingStoreType::Buffered,
                    false,
                );
                w.setReleasedWhenClosed(false);
                w
            };
            window.setTitle(&NSString::from_str(title));
            let content = window.contentView().ok_or(Error::Missing("editor window"))?;
            let frame = ComWrapper::new(Frame { window: window.clone() });
            // SAFETY: the plug-in's view on the main thread; the parent is our window's content view, alive while
            // the view is attached (Drop removes the view first).
            unsafe {
                view.setFrame(raw::<IPlugFrame, _>(&frame));
                let parent = Retained::as_ptr(&content).cast_mut().cast::<c_void>();
                if let Err(e) = check(view.attached(parent, kPlatformTypeNSView), "attached") {
                    view.setFrame(ptr::null_mut());
                    window.close();
                    return Err(e);
                }
            }
            window.center();
            let editor = Self {
                view: Some(view),
                _frame: frame,
                window,
            };
            editor.show();
            Ok(editor)
        }

        /// To the front, even while the app (another process for pf-engine) is the active one.
        pub(crate) fn show(&self) {
            self.window.makeKeyAndOrderFront(None);
            self.window.orderFrontRegardless();
        }
    }

    impl Drop for Editor {
        fn drop(&mut self) {
            // Drained here, before the plug-in is released: the view must be gone first (spike M0f, AU).
            autoreleasepool(|_| {
                // SAFETY: the SDK's order: remove and release the view before its window goes.
                unsafe {
                    if let Some(v) = self.view.take() {
                        v.removed();
                        v.setFrame(ptr::null_mut());
                    }
                }
                self.window.close();
            });
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::cell::Cell;
    use std::ptr;

    use vst3::Steinberg::Vst::{IEditController, IEditControllerTrait, ViewType};
    use vst3::Steinberg::{
        IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewTrait, ViewRect, kInternalError, kInvalidArgument,
        kPlatformTypeHWND, tresult,
    };
    use vst3::{Class, ComPtr, ComWrapper};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRect, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, IDC_ARROW, LoadCursorW,
        RegisterClassW, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetForegroundWindow,
        SetWindowPos, ShowWindow, WM_CLOSE, WNDCLASSW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    };

    use crate::error::{Error, check};
    use crate::host::{guard, raw};

    // Not resizable by dragging: plug-in resizing isn't handled yet (spike M0f didn't exercise it).
    const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// The outer window size for a client area of `w` × `h`.
    fn outer(w: i32, h: i32) -> (i32, i32) {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        // SAFETY: a local RECT.
        unsafe { AdjustWindowRect(&raw mut r, STYLE, 0) };
        (r.right - r.left, r.bottom - r.top)
    }

    unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: Windows calls this with a live window of our class, on its thread.
        unsafe {
            if m == WM_CLOSE {
                ShowWindow(h, SW_HIDE); // × hides; the app closes it
                return 0;
            }
            DefWindowProcW(h, m, w, l)
        }
    }

    /// The editor window's frame: the plug-in asks it to resize (TONE3000 asks for 150% at open).
    struct Frame {
        hwnd: Cell<HWND>,
    }

    impl Class for Frame {
        type Interfaces = (IPlugFrame,);
    }

    impl IPlugFrameTrait for Frame {
        unsafe fn resizeView(&self, view: *mut IPlugView, r: *mut ViewRect) -> tresult {
            guard(kInternalError, || {
                // SAFETY: the plug-in's own view pointer, valid through the call, or null.
                let view = unsafe { vst3::ComRef::from_raw(view) };
                let (Some(view), false) = (view, r.is_null()) else {
                    return kInvalidArgument;
                };
                // SAFETY: the plug-in's rect, checked non-null, valid through the call.
                let rect = unsafe { &mut *r };
                let (w, h) = outer(rect.right - rect.left, rect.bottom - rect.top);
                // SAFETY: our own live window, on the UI thread; then the plug-in's own view with its rect.
                unsafe {
                    SetWindowPos(self.hwnd.get(), ptr::null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER);
                    view.onSize(rect)
                }
            })
        }
    }

    pub(crate) struct Editor {
        view: Option<ComPtr<IPlugView>>,
        frame: ComWrapper<Frame>,
        hwnd: HWND,
    }

    impl Editor {
        pub(crate) fn open(controller: &ComPtr<IEditController>, title: &str) -> Result<Self, Error> {
            // SAFETY: Win32 and VST3 calls on the UI thread with live handles and locals that outlive the calls;
            // createView hands over one reference, which ComPtr owns.
            unsafe {
                let view = ComPtr::<IPlugView>::from_raw(controller.createView(ViewType::kEditor))
                    .ok_or(Error::Missing("editor"))?;
                check(
                    view.isPlatformTypeSupported(kPlatformTypeHWND),
                    "isPlatformTypeSupported(HWND)",
                )?;
                let mut r: ViewRect = std::mem::zeroed();
                check(view.getSize(&raw mut r), "getSize")?;
                let (w, h) = outer(r.right - r.left, r.bottom - r.top);
                let inst = GetModuleHandleW(ptr::null());
                let class = wide("PingFloydPluginEditor");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    hInstance: inst,
                    lpszClassName: class.as_ptr(),
                    hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
                    ..std::mem::zeroed()
                };
                RegisterClassW(&raw const wc); // fails harmlessly when already registered
                let hwnd = CreateWindowExW(
                    0,
                    class.as_ptr(),
                    wide(title).as_ptr(),
                    STYLE,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    w,
                    h,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    inst,
                    ptr::null(),
                );
                if hwnd.is_null() {
                    return Err(Error::Missing("editor window"));
                }
                let frame = ComWrapper::new(Frame { hwnd: Cell::new(hwnd) });
                view.setFrame(raw::<IPlugFrame, _>(&frame));
                if let Err(e) = check(view.attached(hwnd.cast(), kPlatformTypeHWND), "attached") {
                    view.setFrame(ptr::null_mut());
                    DestroyWindow(hwnd);
                    return Err(e);
                }
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                Ok(Self {
                    view: Some(view),
                    frame,
                    hwnd,
                })
            }
        }

        pub(crate) fn show(&self) {
            // SAFETY: our own live window, on the UI thread.
            unsafe {
                ShowWindow(self.hwnd, SW_SHOW);
                SetForegroundWindow(self.hwnd);
            }
        }

        #[cfg(test)]
        pub(crate) fn client_size(&self) -> (i32, i32) {
            let mut r = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: our own live window and a local RECT.
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(self.hwnd, &raw mut r) };
            (r.right, r.bottom)
        }
    }

    impl Drop for Editor {
        fn drop(&mut self) {
            // SAFETY: the SDK's order: remove and release the view before its window is destroyed.
            unsafe {
                if let Some(v) = self.view.take() {
                    v.removed();
                    v.setFrame(ptr::null_mut());
                }
                self.frame.hwnd.set(ptr::null_mut());
                DestroyWindow(self.hwnd);
            }
        }
    }

    /// Dispatches this thread's window messages for `d`. Time-bounded in the inner loop too: an editor that never
    /// validates its `WM_PAINT` (spike M0f: Dragonfly's) keeps the queue non-empty forever.
    #[cfg(test)]
    pub(crate) fn pump(d: std::time::Duration) {
        use std::time::Instant;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
        };
        let end = Instant::now() + d;
        // SAFETY: a standard message loop on this thread; MSG is plain data.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while Instant::now() < end {
                while Instant::now() < end && PeekMessageW(&raw mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&raw const msg);
                    DispatchMessageW(&raw const msg);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::time::{Duration, Instant};
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_PAINT;

        unsafe extern "system" fn never_paints(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            if m == WM_PAINT {
                return 0; // never validates: Windows sends WM_PAINT again at once, forever
            }
            // SAFETY: Windows calls this with a live window of our class.
            unsafe { DefWindowProcW(h, m, w, l) }
        }

        #[test]
        fn pump_returns_on_time_while_a_window_never_validates_its_paint() {
            // SAFETY: Win32 calls on this thread with locals that outlive them.
            let hwnd = unsafe {
                let class = wide("PfNeverPaints");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(never_paints),
                    hInstance: GetModuleHandleW(ptr::null()),
                    lpszClassName: class.as_ptr(),
                    ..std::mem::zeroed()
                };
                RegisterClassW(&raw const wc);
                let hwnd = CreateWindowExW(
                    0,
                    class.as_ptr(),
                    class.as_ptr(),
                    STYLE,
                    0,
                    0,
                    100,
                    100,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    wc.hInstance,
                    ptr::null(),
                );
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                hwnd
            };
            let t = Instant::now();
            pump(Duration::from_millis(100));
            assert!(t.elapsed() < Duration::from_secs(2), "the pump hung");
            // SAFETY: our own window.
            unsafe { DestroyWindow(hwnd) };
        }
    }
}

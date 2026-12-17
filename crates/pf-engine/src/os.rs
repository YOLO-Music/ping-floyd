//! The OS calls pf-engine makes itself, and its only `unsafe`: mapping the shared block (a Windows file mapping;
//! `shm_open` + `mmap` on Mac), and pumping the engine's plug-in editor windows on Windows.
#![allow(unsafe_code)] // FFI (ADR-051): this module only

use std::io;
use std::ops::Deref;
use std::ptr::NonNull;

use crate::shm::{MAGIC, Shared};

/// The shared block, mapped. The app creates it (and owns its name); each engine process opens it.
pub(crate) struct Mapping {
    ptr: NonNull<Shared>,
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
    #[cfg(unix)]
    unlink: Option<std::ffi::CString>,
}

// SAFETY: `Shared` is only atomics, so any number of threads may hold `&Shared`; the mapping stays valid until
// `Drop`, which needs the last owner.
unsafe impl Send for Mapping {}
// SAFETY: as above.
unsafe impl Sync for Mapping {}

impl Deref for Mapping {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        // SAFETY: `ptr` maps `size_of::<Shared>()` writable bytes for as long as `self` lives, zeroed or written
        // only through these atomics, and all-zero is a valid `Shared`.
        unsafe { self.ptr.as_ref() }
    }
}

/// A name no other block on this computer has: this process and a count. Short, for macOS's 31 characters.
pub(crate) fn unique_name() -> String {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let prefix = if cfg!(windows) { "Local\\" } else { "/" };
    format!("{prefix}pfe-{}-{n}", std::process::id())
}

impl Mapping {
    /// Creates a new block named `name` (it must not exist yet) and stamps it with this build's layout.
    pub(crate) fn create(name: &str) -> io::Result<Self> {
        let map = imp::create(name)?;
        map.magic.store(MAGIC, std::sync::atomic::Ordering::Release);
        Ok(map)
    }

    /// Opens the block the app made, refusing one from another build.
    pub(crate) fn open(name: &str) -> io::Result<Self> {
        let map = imp::open(name)?;
        if map.magic.load(std::sync::atomic::Ordering::Acquire) != MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "shared memory from another build",
            ));
        }
        Ok(map)
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::NonNull;

    use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
    use windows::Win32::System::Memory::{
        CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
        PAGE_READWRITE, UnmapViewOfFile,
    };
    use windows::core::PCWSTR;

    use super::Mapping;
    use crate::shm::Shared;

    fn wide(name: &str) -> Vec<u16> {
        std::ffi::OsStr::new(name).encode_wide().chain([0]).collect()
    }

    pub(super) fn create(name: &str) -> io::Result<Mapping> {
        let name = wide(name);
        let size = size_of::<Shared>() as u64;
        // SAFETY: a page-file-backed mapping (no file handle) with a NUL-terminated name that outlives the call.
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                (size >> 32) as u32,
                size as u32,
                PCWSTR(name.as_ptr()),
            )
        }?;
        // SAFETY: read straight after the call that set it.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: the handle the call above returned, closed once.
            let _ = unsafe { CloseHandle(handle) };
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "shared memory name in use",
            ));
        }
        view(handle)
    }

    pub(super) fn open(name: &str) -> io::Result<Mapping> {
        let name = wide(name);
        // SAFETY: a NUL-terminated name that outlives the call.
        let handle = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(name.as_ptr())) }?;
        view(handle)
    }

    fn view(handle: HANDLE) -> io::Result<Mapping> {
        // SAFETY: a live mapping handle; a view of exactly the block's size (MapViewOfFile fails if it's smaller).
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size_of::<Shared>()) };
        if let Some(ptr) = NonNull::new(view.Value.cast::<Shared>()) {
            return Ok(Mapping { ptr, handle });
        }
        let e = io::Error::last_os_error();
        // SAFETY: the live handle, closed once.
        let _ = unsafe { CloseHandle(handle) };
        Err(e)
    }

    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: the view and handle this mapping made, released once; no `&Shared` outlives `self`.
            unsafe {
                let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.ptr.as_ptr().cast(),
                });
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::ffi::CString;
    use std::io;
    use std::ptr::NonNull;

    use super::Mapping;
    use crate::shm::Shared;

    fn c_name(name: &str) -> io::Result<CString> {
        CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in the name"))
    }

    fn check(r: libc::c_int) -> io::Result<libc::c_int> {
        if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
    }

    pub(super) fn create(name: &str) -> io::Result<Mapping> {
        let c = c_name(name)?;
        // SAFETY: a NUL-terminated name; the mode as a `u32`, the variadic int macOS expects and Linux's `mode_t`.
        let fd = check(unsafe { libc::shm_open(c.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o600_u32) })?;
        // SAFETY: the descriptor just opened.
        let sized = size().and_then(|n| check(unsafe { libc::ftruncate(fd, n) }));
        let map = sized.and_then(|_| map(fd));
        // SAFETY: the descriptor just opened, closed once; the mapping keeps the memory.
        unsafe { libc::close(fd) };
        match map {
            Ok(ptr) => Ok(Mapping { ptr, unlink: Some(c) }),
            Err(e) => {
                // SAFETY: the name created above.
                unsafe { libc::shm_unlink(c.as_ptr()) };
                Err(e)
            }
        }
    }

    pub(super) fn open(name: &str) -> io::Result<Mapping> {
        let c = c_name(name)?;
        // SAFETY: a NUL-terminated name.
        let fd = check(unsafe { libc::shm_open(c.as_ptr(), libc::O_RDWR, 0_u32) })?;
        // SAFETY: a zeroed stat the call fills in, on the descriptor just opened.
        let have = unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            check(libc::fstat(fd, &raw mut st)).map(|_| st.st_size)
        };
        let map = match have {
            Ok(n) if size().is_ok_and(|need| n >= need) => map(fd),
            Ok(_) => Err(io::Error::new(io::ErrorKind::InvalidData, "shared memory too small")),
            Err(e) => Err(e),
        };
        // SAFETY: the descriptor just opened, closed once.
        unsafe { libc::close(fd) };
        Ok(Mapping {
            ptr: map?,
            unlink: None,
        })
    }

    fn size() -> io::Result<libc::off_t> {
        libc::off_t::try_from(size_of::<Shared>()).map_err(io::Error::other)
    }

    fn map(fd: libc::c_int) -> io::Result<NonNull<Shared>> {
        // SAFETY: maps the descriptor's first size_of::<Shared>() bytes, which exist (sized or checked above).
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size_of::<Shared>(),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            )
        };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        NonNull::new(p.cast::<Shared>()).ok_or_else(io::Error::last_os_error)
    }

    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: the mapping made above, unmapped once; no `&Shared` outlives `self`. The creator also
            // removes the name, so nothing is left in /dev/shm.
            unsafe {
                libc::munmap(self.ptr.as_ptr().cast(), size_of::<Shared>());
                if let Some(c) = &self.unlink {
                    libc::shm_unlink(c.as_ptr());
                }
            }
        }
    }
}

/// Runs the engine thread's window messages, so plug-in editors draw and take input. Never blocks.
#[cfg(windows)]
pub(crate) fn pump_windows() {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};
    let mut msg = MSG::default();
    // SAFETY: a message struct that outlives each call, on the thread that owns the editor windows.
    unsafe {
        while PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
}

/// Runs the main thread's `AppKit` events, so plug-in editors (VST3 and AU) draw and take input. Never blocks: at
/// most `TICK`'s worth of events, so an editor that keeps posting can't stall the engine's requests. The first call
/// makes the engine an accessory app: windows of its own, no Dock icon or menu bar.
/// shortcut: a native Cocoa control (a slider in Apple's generic AU view) tracks a drag inside `sendEvent` until the
/// mouse is released; meanwhile requests, meters and garbage wait (audio and the call ring don't). Upgrade to a
/// run-loop timer in the tracking mode if a held drag ever shows in the app.
#[cfg(target_os = "macos")]
pub(crate) fn pump_windows() {
    use std::time::Instant;

    use objc2::MainThreadMarker;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask};
    use objc2_foundation::NSDefaultRunLoopMode;

    static LAUNCHED: std::sync::Once = std::sync::Once::new();
    let Some(mtm) = MainThreadMarker::new() else {
        return; // a test's engine on another thread: no editors there
    };
    let app = NSApplication::sharedApplication(mtm);
    LAUNCHED.call_once(|| {
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
    });
    let end = Instant::now() + crate::host::TICK;
    // Our own pool, as `NSApp.run` would make per event: what AppKit and editors autorelease is freed each tick.
    autoreleasepool(|_| {
        while Instant::now() < end {
            // SAFETY: on the main thread; a nil date returns at once; the mode is AppKit's own constant.
            let event = unsafe {
                app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, None, NSDefaultRunLoopMode, true)
            };
            let Some(event) = event else { break };
            app.sendEvent(&event);
        }
    });
}

/// No editors elsewhere: nothing to pump.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn pump_windows() {}

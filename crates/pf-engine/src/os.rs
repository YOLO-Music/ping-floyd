//! The OS calls pf-engine makes itself, and its only `unsafe`: mapping the shared block (a Windows file mapping;
//! `shm_open` + `mmap` on Mac), the events pipe handed to the child, the Windows job that takes the engine down
//! with the app, and the engine thread's window messages and timer on Windows.
#![allow(unsafe_code)] // FFI (ADR-051): this module only

use std::fs::File;
use std::io;
use std::ops::Deref;
use std::ptr::NonNull;

use crate::shm::{MAGIC, Shared};

mod load;
pub(crate) use load::{Load, load};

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

/// The next count [`unique_name`] uses.
static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The block name for this process and count. Short, for macOS's 31 characters.
pub(crate) fn name_for(pid: u32, n: u32) -> String {
    let prefix = if cfg!(windows) { "Local\\" } else { "/" };
    format!("{prefix}pfe-{pid}-{n}")
}

/// A name no other block on this computer should have: this process and a count.
pub(crate) fn unique_name() -> String {
    name_for(
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
    )
}

/// Creates a block under a fresh name, trying the next names while one is taken (by a squatter, or left by a
/// crashed app on Mac).
pub(crate) fn create_fresh() -> io::Result<(String, Mapping)> {
    let mut last = None;
    for _ in 0..16 {
        let name = unique_name();
        match Mapping::create(&name) {
            Ok(map) => return Ok((name, map)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no free shared memory name")))
}

/// The pid in a name [`name_for`] made.
fn pid_in(name: &str) -> Option<u32> {
    name.rsplit_once("pfe-")?.1.split_once('-')?.0.parse().ok()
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

/// Removes a block a crashed app left (Mac keeps it until reboot), unless the app that made it still runs.
#[cfg(unix)]
pub(crate) fn unlink_stale(name: &str) {
    let Some(pid) = pid_in(name).and_then(|p| libc::pid_t::try_from(p).ok()) else {
        return;
    };
    // SAFETY: signal 0 only asks whether the process exists; nothing is sent.
    let alive = unsafe { libc::kill(pid, 0) } == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    if alive {
        return;
    }
    if let Ok(c) = std::ffi::CString::new(name) {
        // SAFETY: a NUL-terminated name; removing a name that's gone just fails.
        unsafe { libc::shm_unlink(c.as_ptr()) };
    }
}

/// Windows removes a block with its last handle: nothing is ever left.
#[cfg(not(unix))]
pub(crate) fn unlink_stale(name: &str) {
    let _ = pid_in(name);
}

/// The app's end of the events pipe, and the child's: its write end made inheritable, with the argument that
/// names it in the child (a handle value on Windows, a descriptor number elsewhere). Drop the writer once the
/// child is spawned, so the reader sees the end when the child goes.
/// shortcut: a process the app spawns on another thread meanwhile inherits a copy too (it outlives the engine:
/// that engine's reader thread waits until it exits); use `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` if the app spawns
/// often.
pub(crate) fn events_pipe() -> io::Result<(io::PipeReader, io::PipeWriter, String)> {
    let (reader, writer) = io::pipe()?;
    #[cfg(windows)]
    let arg = {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
        let raw = writer.as_raw_handle();
        // SAFETY: a live handle this function owns (in `writer`); only its inherit flag changes.
        unsafe { SetHandleInformation(HANDLE(raw), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }?;
        (raw as usize).to_string()
    };
    #[cfg(unix)]
    let arg = {
        use std::os::fd::AsRawFd;
        let fd = writer.as_raw_fd();
        // SAFETY: a live descriptor this function owns (in `writer`); only its close-on-exec flag goes.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        fd.to_string()
    };
    Ok((reader, writer, arg))
}

/// In the engine: the events pipe the app handed down, from its `--events` argument.
pub(crate) fn events_from_arg(arg: &str) -> io::Result<File> {
    let bad = || io::Error::new(io::ErrorKind::InvalidInput, "--events takes the pipe the app made");
    #[cfg(windows)]
    {
        use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
        let raw: usize = arg.parse().map_err(|_| bad())?;
        if raw == 0 {
            return Err(bad());
        }
        // SAFETY: the app made this handle inheritable for this process and passed its value; nothing else here
        // owns it.
        Ok(File::from(unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) }))
    }
    #[cfg(unix)]
    {
        use std::os::fd::{FromRawFd, OwnedFd};
        let fd: libc::c_int = arg.parse().map_err(|_| bad())?;
        // SAFETY: just asks whether the descriptor is open.
        if fd < 3 || unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
            return Err(bad());
        }
        // SAFETY: the app left this descriptor open for this process and passed its number; nothing else here
        // owns it.
        Ok(File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
    }
}

/// On Windows, a job that kills the engine when the app's last handle to it closes, so an app that dies
/// (killed, crashed) never leaves an engine holding the interface. Elsewhere the engine quits when its stdin
/// ends, and its pipe thread exits the process if the main thread doesn't follow.
pub(crate) struct Job {
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
}

// SAFETY: a job handle may be used and closed from any thread.
unsafe impl Send for Job {}
// SAFETY: as above.
unsafe impl Sync for Job {}

impl Job {
    #[cfg(windows)]
    pub(crate) fn new() -> io::Result<Self> {
        use windows::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        };
        // SAFETY: an unnamed job with default security.
        let handle = unsafe { CreateJobObjectW(None, windows::core::PCWSTR::null()) }?;
        let job = Self { handle };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the job just made, and a struct of the size given that outlives the call.
        unsafe {
            SetInformationJobObject(
                job.handle,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }?;
        Ok(job)
    }

    #[cfg(not(windows))]
    #[allow(clippy::unnecessary_wraps)] // the same signature as Windows'
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {})
    }

    /// Puts a just-spawned engine in the job.
    #[cfg(windows)]
    pub(crate) fn assign(&self, child: &std::process::Child) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::AssignProcessToJobObject;
        // SAFETY: the live job and the child's live process handle.
        unsafe { AssignProcessToJobObject(self.handle, HANDLE(child.as_raw_handle())) }?;
        Ok(())
    }

    #[cfg(not(windows))]
    #[allow(clippy::unused_self, clippy::unnecessary_wraps)] // the same call on every OS
    pub(crate) fn assign(&self, _child: &std::process::Child) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the job this made, closed once; an engine still in it is killed, which is the point.
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.handle) };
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
/// A native control's drag, a menu or a file dialog runs a loop of its own inside `sendEvent` until it ends;
/// [`start_timer`]'s timer runs in it.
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
    let held = MODAL.take();
    if !held.is_zero() {
        test_track(&app, held);
    }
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

#[cfg(any(windows, target_os = "macos"))]
thread_local! {
    /// What the engine thread's timer runs.
    static TIMER: std::cell::RefCell<Option<Box<dyn FnMut()>>> = const { std::cell::RefCell::new(None) };
    /// How long the test's modal loop runs.
    static MODAL: std::cell::Cell<std::time::Duration> = const { std::cell::Cell::new(std::time::Duration::ZERO) };
}

/// Runs `f` on this thread every `ms` from its message loop, including the modal loops Windows runs while an
/// editor window is dragged or a plug-in's file dialog is open, which hold up the engine's own loop.
#[cfg(windows)]
pub(crate) fn start_timer(ms: u32, f: Box<dyn FnMut()>) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::SetTimer;
    unsafe extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
        // a timer inside its own run (a modal loop started from `f`) skips that turn
        TIMER.with(|t| {
            if let Ok(mut t) = t.try_borrow_mut()
                && let Some(f) = t.as_mut()
            {
                f();
            }
        });
    }
    TIMER.with(|t| *t.borrow_mut() = Some(f));
    // SAFETY: a thread timer (no window) whose procedure lives for the program.
    unsafe { SetTimer(None, 0, ms, Some(tick)) };
}

/// Runs `f` on this thread every `ms` from its run loop, in the common modes: a native control's drag, a menu and a file
/// dialog each run the loop in a mode of theirs, which hold up the engine's own loop.
#[cfg(target_os = "macos")]
pub(crate) fn start_timer(ms: u32, f: Box<dyn FnMut()>) {
    use objc2_core_foundation::{CFRunLoop, CFRunLoopTimer, kCFRunLoopCommonModes};
    unsafe extern "C-unwind" fn tick(_: *mut CFRunLoopTimer, _: *mut std::ffi::c_void) {
        // a timer inside its own run (a modal loop started from `f`) skips that turn
        TIMER.with(|t| {
            if let Ok(mut t) = t.try_borrow_mut()
                && let Some(f) = t.as_mut()
            {
                f();
            }
        });
    }
    TIMER.with(|t| *t.borrow_mut() = Some(f));
    // SAFETY: the default allocator, and no context (a null one is allowed); the callback lives for the program and
    // runs on this thread, whose run loop the timer is added to. A date long past: due at once.
    let timer = unsafe {
        CFRunLoopTimer::new(
            None,
            0.0,
            f64::from(ms) / 1000.0,
            0,
            0,
            Some(tick),
            std::ptr::null_mut(),
        )
    };
    if let Some(run) = CFRunLoop::current() {
        // SAFETY: a constant of the framework's. The run loop keeps the timer.
        run.add_timer(timer.as_deref(), unsafe { kCFRunLoopCommonModes });
    }
}

/// No editor windows to keep the engine's loop from: the loop itself is enough.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn start_timer(_ms: u32, _f: Box<dyn FnMut()>) {}

/// Test-only: once this thread next pumps its messages, runs a modal loop for `time`, as dragging an editor
/// window does.
#[cfg(windows)]
pub(crate) fn test_modal_loop_soon(time: std::time::Duration) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
    unsafe extern "system" fn modal(_: HWND, _: u32, id: usize, _: u32) {
        // SAFETY: this thread's own timer, stopped once.
        let _ = unsafe { KillTimer(None, id) };
        let end = std::time::Instant::now() + MODAL.with(std::cell::Cell::get);
        while std::time::Instant::now() < end {
            pump_windows();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    MODAL.with(|m| m.set(time));
    // SAFETY: a one-shot thread timer whose procedure lives for the program.
    unsafe { SetTimer(None, 0, 1, Some(modal)) };
}

/// Test-only: when this thread next pumps its events, it's held for `time`, as inside `sendEvent` by a slider's drag.
#[cfg(target_os = "macos")]
pub(crate) fn test_modal_loop_soon(time: std::time::Duration) {
    MODAL.set(time);
}

/// Test-only: waits for the mouse's events for `time` as a Cocoa control tracking a drag does, taking them all.
#[cfg(target_os = "macos")]
fn test_track(app: &objc2_app_kit::NSApplication, time: std::time::Duration) {
    use objc2_app_kit::{NSEventMask, NSEventTrackingRunLoopMode};
    use objc2_foundation::NSDate;
    let until = NSDate::dateWithTimeIntervalSinceNow(time.as_secs_f64());
    while until.timeIntervalSinceNow() > 0.0 {
        // SAFETY: on the main thread (an `NSApplication` is at hand); the mode is AppKit's own constant.
        let _ = unsafe {
            app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&until),
                NSEventTrackingRunLoopMode,
                true,
            )
        };
    }
}

/// Test-only: no modal loops elsewhere.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn test_modal_loop_soon(_time: std::time::Duration) {}

#[cfg(test)]
mod tests {
    use super::{Mapping, create_fresh, name_for, pid_in};

    #[test]
    fn a_squatted_name_is_skipped_for_the_next() {
        let next = super::NEXT.load(std::sync::atomic::Ordering::Relaxed);
        let me = std::process::id();
        let _squat: Vec<_> = (next..next + 3)
            .filter_map(|n| Mapping::create(&name_for(me, n)).ok())
            .collect();
        let (name, _map) = create_fresh().unwrap();
        assert_eq!(pid_in(&name), Some(me));
        assert!(!(next..next + 3).any(|n| name == name_for(me, n)), "{name}");
    }

    #[cfg(unix)]
    #[test]
    fn a_block_left_by_a_dead_app_is_removed_and_a_live_apps_kept() {
        let mut dead = std::process::Command::new("true").spawn().unwrap();
        let pid = dead.id();
        dead.wait().unwrap();
        let stale = name_for(pid, 9_999);
        std::mem::forget(Mapping::create(&stale).unwrap()); // as a crashed app leaves it
        super::unlink_stale(&stale);
        assert!(Mapping::open(&stale).is_err(), "still there");

        let (live, _map) = create_fresh().unwrap();
        super::unlink_stale(&live);
        assert!(Mapping::open(&live).is_ok(), "ours is alive");
    }
}

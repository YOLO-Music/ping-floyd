//! A debug-only count of the heap allocations a plug-in makes inside `process` (ADR-032).
//!
//! `assert_no_alloc` sees only Rust's allocator, so a plug-in's C/C++ allocations are invisible to it (spike M0f).
//! In Windows debug builds each loaded plug-in's import table is patched so its `HeapAlloc`, `HeapReAlloc` and
//! CRT `malloc`/`calloc`/`realloc`/`_aligned_malloc` count on the calling thread while `count` runs, then go on
//! to the real function. In Mac debug builds the default malloc zone's allocating functions are wrapped the same
//! way, so every `malloc`/`new` on the thread counts, whichever library makes it. Release builds and other OSes
//! count nothing.
//! shortcut: on Windows, delay-loaded imports and DLLs the plug-in loads itself aren't patched.

/// Runs `f`, returning its result and the plug-in heap allocations made on this thread meanwhile.
#[cfg(not(all(any(windows, target_os = "macos"), debug_assertions)))]
pub(crate) fn count<R>(f: impl FnOnce() -> R) -> (R, u64) {
    (f(), 0)
}

#[cfg(all(target_os = "macos", debug_assertions))]
pub(crate) use mac::count;

#[cfg(all(target_os = "macos", debug_assertions))]
mod mac {
    use std::sync::OnceLock;

    use libc::{pthread_getspecific, pthread_key_t, pthread_setspecific};

    /// libmalloc's `malloc_logger_t`: (type, zone or arg, arg, arg, result, frames to skip).
    type Logger = unsafe extern "C" fn(u32, usize, usize, usize, usize, u32);
    /// `MALLOC_LOG_TYPE_ALLOCATE`: set for malloc, calloc, valloc, memalign and realloc.
    const ALLOCATE: u32 = 2;

    unsafe extern "C" {
        /// The hook every malloc zone calls when set (`MallocStackLogging` uses it). Patching the default zone's
        /// function table, the older way, sees nothing on macOS 15+: `malloc` takes the xzone fast path around it.
        static mut malloc_logger: Option<Logger>;
    }

    /// The thread's count plus one while `count` runs, 0 otherwise: a TSD slot, which never allocates (a Rust
    /// `thread_local!` may, on a thread's first use, and that malloc would come straight back here).
    static KEY: OnceLock<Option<pthread_key_t>> = OnceLock::new();

    unsafe extern "C" fn log(kind: u32, _: usize, _: usize, _: usize, _: usize, _: u32) {
        if kind & ALLOCATE == 0 {
            return;
        }
        if let Some(Some(key)) = KEY.get() {
            // SAFETY: a key `install` made; the slot holds an integer, never dereferenced.
            unsafe {
                let n = pthread_getspecific(*key) as usize;
                if n != 0 {
                    pthread_setspecific(*key, std::ptr::without_provenance(n + 1));
                }
            }
        }
    }

    /// Makes the key and sets the logger, once per process (debug builds only: it slows every allocation).
    fn install() -> Option<pthread_key_t> {
        let mut key: pthread_key_t = 0;
        // SAFETY: a fresh key with no destructor; then the logger, a process-wide pointer libmalloc reads on each
        // allocation: set once, before any thread can be counting, and never unset.
        unsafe {
            if libc::pthread_key_create(&raw mut key, None) != 0 {
                return None;
            }
            let current = malloc_logger;
            if current.is_none() {
                malloc_logger = Some(log);
            }
        }
        Some(key)
    }

    pub(crate) fn count<R>(f: impl FnOnce() -> R) -> (R, u64) {
        let Some(&Some(key)) = Some(KEY.get_or_init(install)) else {
            return (f(), 0);
        };
        // SAFETY: our own key; the slot holds an integer.
        unsafe { pthread_setspecific(key, std::ptr::without_provenance(1)) };
        let r = f();
        // SAFETY: as above.
        let n = unsafe {
            let n = pthread_getspecific(key) as usize;
            pthread_setspecific(key, std::ptr::null());
            n
        };
        (r, n.saturating_sub(1) as u64)
    }

    #[cfg(test)]
    mod tests {
        use super::count;

        #[test]
        fn counts_allocations_on_this_thread_only() {
            // SAFETY: plain libc allocations, freed below.
            let (p, n) = count(|| unsafe { libc::malloc(64) });
            assert_eq!(n, 1, "malloc");
            // SAFETY: as above.
            let (p, n) = count(|| unsafe { libc::realloc(p, 100_000) });
            assert_eq!(n, 1, "realloc");
            // SAFETY: as above.
            let ((), n) = count(|| unsafe { libc::free(p) });
            assert_eq!(n, 0, "a free isn't an allocation");
            let (v, n) = count(|| Vec::<u8>::with_capacity(4096));
            assert_eq!(n, 1, "Rust's allocator (malloc)");
            drop(v);
            let worker = std::thread::spawn(|| std::thread::sleep(std::time::Duration::from_millis(50)));
            let ((), n) = count(|| {
                for _ in 0..1000 {
                    drop(std::hint::black_box(Box::new(1_u64)));
                }
            });
            assert_eq!(n, 1000);
            worker.join().unwrap();
            assert_eq!(count(|| 1 + 1).1, 0);
        }
    }
}

#[cfg(all(windows, debug_assertions))]
pub(crate) use imp::{count, hook_library};

#[cfg(all(windows, debug_assertions))]
mod imp {
    use std::cell::Cell;
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use windows_sys::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};

    thread_local! {
        static WATCH: Cell<bool> = const { Cell::new(false) };
        static COUNT: Cell<u64> = const { Cell::new(0) };
    }

    pub(crate) fn count<R>(f: impl FnOnce() -> R) -> (R, u64) {
        let before = COUNT.with(Cell::get);
        WATCH.with(|w| w.set(true));
        let r = f();
        WATCH.with(|w| w.set(false));
        (r, COUNT.with(Cell::get) - before)
    }

    fn note() {
        if WATCH.with(Cell::get) {
            COUNT.with(|c| c.set(c.get() + 1));
        }
    }

    /// The real function behind each hook, set before the first import is patched to it.
    static REAL: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];

    /// # Safety
    /// `REAL[i]` holds a function of type `F` (it is set before any import points at the hook that reads it).
    unsafe fn real<F: Copy>(i: usize) -> F {
        let p = REAL[i].load(Ordering::Acquire);
        // SAFETY: the caller's contract: a non-null function pointer of type F, the same size as usize.
        unsafe { std::mem::transmute_copy::<usize, F>(&p) }
    }

    type HeapAllocFn = unsafe extern "system" fn(*mut c_void, u32, usize) -> *mut c_void;
    type HeapReAllocFn = unsafe extern "system" fn(*mut c_void, u32, *mut c_void, usize) -> *mut c_void;
    type MallocFn = unsafe extern "C" fn(usize) -> *mut c_void;
    type CallocFn = unsafe extern "C" fn(usize, usize) -> *mut c_void;
    type ReallocFn = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;

    unsafe extern "system" fn heap_alloc(h: *mut c_void, flags: u32, n: usize) -> *mut c_void {
        note();
        // SAFETY: REAL[0] is HeapAlloc (HOOKS' order).
        unsafe { real::<HeapAllocFn>(0)(h, flags, n) }
    }
    unsafe extern "system" fn heap_realloc(h: *mut c_void, flags: u32, p: *mut c_void, n: usize) -> *mut c_void {
        note();
        // SAFETY: REAL[1] is HeapReAlloc.
        unsafe { real::<HeapReAllocFn>(1)(h, flags, p, n) }
    }
    unsafe extern "C" fn malloc(n: usize) -> *mut c_void {
        note();
        // SAFETY: REAL[2] is malloc.
        unsafe { real::<MallocFn>(2)(n) }
    }
    unsafe extern "C" fn calloc(k: usize, n: usize) -> *mut c_void {
        note();
        // SAFETY: REAL[3] is calloc.
        unsafe { real::<CallocFn>(3)(k, n) }
    }
    unsafe extern "C" fn realloc(p: *mut c_void, n: usize) -> *mut c_void {
        note();
        // SAFETY: REAL[4] is realloc.
        unsafe { real::<ReallocFn>(4)(p, n) }
    }
    unsafe extern "C" fn aligned_malloc(n: usize, align: usize) -> *mut c_void {
        note();
        // SAFETY: REAL[5] is _aligned_malloc, which takes (size, alignment) like `CallocFn`'s two sizes.
        unsafe { real::<CallocFn>(5)(n, align) }
    }

    /// (DLL is the CRT, function name); the index is its slot in `REAL` and `hook`.
    const HOOKS: [(bool, &[u8]); 6] = [
        (false, b"HeapAlloc"),
        (false, b"HeapReAlloc"),
        (true, b"malloc"),
        (true, b"calloc"),
        (true, b"realloc"),
        (true, b"_aligned_malloc"),
    ];

    fn hook(i: usize) -> usize {
        match i {
            0 => heap_alloc as HeapAllocFn as usize,
            1 => heap_realloc as HeapReAllocFn as usize,
            2 => malloc as MallocFn as usize,
            3 => calloc as CallocFn as usize,
            4 => realloc as ReallocFn as usize,
            _ => aligned_malloc as CallocFn as usize,
        }
    }

    fn dll_kind(name: &[u8]) -> Option<bool> {
        let n = name.to_ascii_lowercase();
        if n == b"kernel32.dll" {
            Some(false)
        } else if n == b"ucrtbase.dll" || n.starts_with(b"api-ms-win-crt-heap-") {
            Some(true)
        } else {
            None
        }
    }

    /// Patches a freshly loaded plug-in's imports; returns the library unchanged otherwise.
    pub(crate) fn hook_library(lib: libloading::Library) -> libloading::Library {
        let lib: libloading::os::windows::Library = lib.into();
        let base = lib.into_raw();
        // SAFETY: `base` is the module just loaded and still loaded: a mapped PE image.
        unsafe { patch(base as *mut u8) };
        // SAFETY: the handle `into_raw` just gave up, still loaded.
        unsafe { libloading::os::windows::Library::from_raw(base) }.into()
    }

    unsafe fn u32_at(p: *const u8) -> u32 {
        // SAFETY: the caller passes a readable address inside the image.
        unsafe { p.cast::<u32>().read_unaligned() }
    }

    /// Walks the import table (Microsoft's PE format: PE32+ only) and points each hooked import at its hook.
    ///
    /// # Safety
    /// `base` is a loaded PE32+ module's base address.
    unsafe fn patch(base: *mut u8) {
        // SAFETY: offsets from the PE format, inside the mapped headers and import table of a loaded image.
        unsafe {
            let nt = base.add(u32_at(base.add(0x3C)) as usize);
            let optional = nt.add(24);
            if optional.cast::<u16>().read_unaligned() != 0x20B {
                return; // not PE32+
            }
            let imports = u32_at(optional.add(120)) as usize; // DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT]
            if imports == 0 {
                return;
            }
            let mut desc = base.add(imports);
            loop {
                let (names, name, thunks) = (u32_at(desc), u32_at(desc.add(12)), u32_at(desc.add(16)));
                if name == 0 {
                    break;
                }
                let dll = CStr::from_ptr(base.add(name as usize).cast::<c_char>()).to_bytes();
                if let Some(crt) = dll_kind(dll) {
                    patch_dll(base, if names == 0 { thunks } else { names }, thunks, crt);
                }
                desc = desc.add(20);
            }
        }
    }

    /// # Safety
    /// `names` and `thunks` are one import descriptor's thunk tables in the loaded image at `base`.
    #[allow(clippy::cast_ptr_alignment)] // IAT slots are pointer-aligned by the PE format; names are read unaligned
    unsafe fn patch_dll(base: *mut u8, names: u32, thunks: u32, crt: bool) {
        // SAFETY: the thunk tables are arrays of u64 ending in 0, inside the image.
        unsafe {
            let (mut n, mut t) = (
                base.add(names as usize).cast::<u64>(),
                base.add(thunks as usize).cast::<usize>(),
            );
            while n.read_unaligned() != 0 {
                let entry = n.read_unaligned();
                if entry >> 63 == 0 {
                    // IMAGE_IMPORT_BY_NAME: a u16 hint, then the name.
                    let func = CStr::from_ptr(base.add(entry as usize + 2).cast::<c_char>()).to_bytes();
                    if let Some(i) = HOOKS.iter().position(|&(c, f)| c == crt && f == func) {
                        install(t, i);
                    }
                }
                n = n.add(1);
                t = t.add(1);
            }
        }
    }

    /// # Safety
    /// `slot` is an import address table entry of a loaded image.
    unsafe fn install(slot: *mut usize, i: usize) {
        // SAFETY: the slot holds the resolved import; it is made writable only for our one aligned write.
        unsafe {
            let current = slot.read();
            // The first module seen fixes the real function; another CRT's (a different address) is left alone.
            let real = match REAL[i].compare_exchange(0, current, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => current,
                Err(r) => r,
            };
            if current != real {
                return;
            }
            let mut old: PAGE_PROTECTION_FLAGS = 0;
            if VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_READWRITE, &raw mut old) == 0 {
                return;
            }
            slot.write(hook(i));
            VirtualProtect(slot.cast(), size_of::<usize>(), old, &raw mut old);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn counts_heap_allocations_made_through_a_patched_module() {
            // The test binary itself stands in for a plug-in: Rust's allocator calls HeapAlloc through its imports.
            // SAFETY: GetModuleHandleW(null) is this process's own loaded image.
            let base = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) };
            // SAFETY: as above.
            unsafe { patch(base.cast()) };
            let (v, n) = count(|| Vec::<u8>::with_capacity(64));
            assert!(n >= 1, "HeapAlloc wasn't counted");
            drop(v);
            assert_eq!(count(|| 1 + 1).1, 0);
        }
    }
}

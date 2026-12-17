//! The host-side COM objects a VST3 plug-in asks its host for: the host context (with `IMessage` and
//! `IAttributeList` for the component <-> controller connection), a memory `IBStream` for state, the
//! component handler (edits from the plug-in's own editor) and preallocated parameter changes for the callback.
//! Written from Steinberg's MIT-licensed VST3 headers and docs only (spike M0f's `com.rs`).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

use vst3::Steinberg::Vst::IAttributeList_::AttrID;
use vst3::Steinberg::Vst::{
    IAttributeList, IAttributeListTrait, IComponentHandler, IComponentHandlerTrait, IHostApplication,
    IHostApplicationTrait, IMessage, IMessageTrait, IParamValueQueue, IParamValueQueueTrait, IParameterChanges,
    IParameterChangesTrait, ParamID, ParamValue, String128, TChar,
};
use vst3::Steinberg::{
    FIDString, IBStream, IBStream_, IBStreamTrait, TUID, int32, int64, kInternalError, kInvalidArgument, kResultFalse,
    kResultOk, tresult, uint32,
};
use vst3::{Class, ComWrapper, Interface};

/// A parameter change on its way to the processor's next block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Edit {
    pub id: ParamID,
    pub value: f64,
}

/// Runs a COM method body so that a panic never unwinds into the plug-in (ADR-024).
pub(crate) fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// A borrowed interface pointer to one of our objects, for passing into a plug-in call.
pub(crate) fn raw<I: Interface, C: Class>(w: &ComWrapper<C>) -> *mut I
where
    C::Interfaces: vst3::com_scrape_types::MakeHeader<C, ComWrapper<C>>,
{
    w.as_com_ref::<I>().map_or(ptr::null_mut(), |r| r.as_ptr())
}

fn copy_wstring(src: &str, dst: &mut [TChar]) {
    let Some(n) = dst.len().checked_sub(1) else { return };
    let mut i = 0;
    for (s, d) in src.encode_utf16().take(n).zip(dst.iter_mut()) {
        *d = s as TChar;
        i += 1;
    }
    dst[i] = 0;
}

// ---- host context ----

pub(crate) struct HostApp;

impl Class for HostApp {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApp {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        guard(kInternalError, || {
            if name.is_null() {
                return kInvalidArgument;
            }
            // SAFETY: the caller passes a String128 to fill; checked non-null.
            copy_wstring("Ping Floyd", unsafe { &mut *name });
            kResultOk
        })
    }

    unsafe fn createInstance(&self, cid: *mut TUID, iid: *mut TUID, obj: *mut *mut c_void) -> tresult {
        guard(kInternalError, || {
            if cid.is_null() || iid.is_null() || obj.is_null() {
                return kInvalidArgument;
            }
            // SAFETY: TUIDs are 16 bytes; checked non-null.
            let (cid, iid) = unsafe { (&*cid.cast::<[u8; 16]>(), &*iid.cast::<[u8; 16]>()) };
            // The SDK's host classes: the plug-in asks for a new IMessage or IAttributeList by class id.
            let made = if cid == &IMessage::IID && iid == &IMessage::IID {
                ComWrapper::new(HostMessage::default())
                    .to_com_ptr::<IMessage>()
                    .map_or(ptr::null_mut(), |p| p.into_raw().cast::<c_void>())
            } else if cid == &IAttributeList::IID && iid == &IAttributeList::IID {
                ComWrapper::new(AttrList::default())
                    .to_com_ptr::<IAttributeList>()
                    .map_or(ptr::null_mut(), |p| p.into_raw().cast::<c_void>())
            } else {
                ptr::null_mut()
            };
            // SAFETY: checked non-null; the plug-in owns the one reference handed over.
            unsafe { *obj = made };
            if made.is_null() { kResultFalse } else { kResultOk }
        })
    }
}

pub(crate) struct HostMessage {
    id: RefCell<Option<CString>>,
    attrs: ComWrapper<AttrList>,
}

impl Default for HostMessage {
    fn default() -> Self {
        Self {
            id: RefCell::new(None),
            attrs: ComWrapper::new(AttrList::default()),
        }
    }
}

impl Class for HostMessage {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for HostMessage {
    unsafe fn getMessageID(&self) -> FIDString {
        guard(ptr::null(), || {
            self.id
                .try_borrow()
                .ok()
                .and_then(|id| id.as_ref().map(|s| s.as_ptr()))
                .unwrap_or(ptr::null())
        })
    }
    unsafe fn setMessageID(&self, id: FIDString) {
        guard((), || {
            // SAFETY: a null-terminated string from the plug-in, checked non-null.
            let id = (!id.is_null()).then(|| unsafe { CStr::from_ptr(id) }.to_owned());
            if let Ok(mut slot) = self.id.try_borrow_mut() {
                *slot = id;
            }
        });
    }
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        // Not add-ref'd: the SDK's getAttributes returns a borrowed pointer.
        guard(ptr::null_mut(), || raw::<IAttributeList, _>(&self.attrs))
    }
}

enum Attr {
    Int(i64),
    Float(f64),
    Str(Vec<TChar>),
    Bin(Vec<u8>),
}

#[derive(Default)]
pub(crate) struct AttrList(RefCell<HashMap<CString, Attr>>);

impl Class for AttrList {
    type Interfaces = (IAttributeList,);
}

impl AttrList {
    fn set(&self, id: AttrID, v: Attr) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: a null-terminated id from the plug-in, checked non-null.
        let key = unsafe { CStr::from_ptr(id) }.to_owned();
        match self.0.try_borrow_mut() {
            Ok(mut map) => {
                map.insert(key, v);
                kResultOk
            }
            Err(_) => kResultFalse,
        }
    }

    /// Runs `f` on the attribute named `id`, or answers `kResultFalse`.
    fn with(&self, id: AttrID, f: impl FnOnce(&Attr) -> tresult) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: as in `set`.
        let key = unsafe { CStr::from_ptr(id) };
        match self.0.try_borrow() {
            Ok(map) => map.get(key).map_or(kResultFalse, f),
            Err(_) => kResultFalse,
        }
    }
}

impl IAttributeListTrait for AttrList {
    unsafe fn setInt(&self, id: AttrID, value: int64) -> tresult {
        guard(kInternalError, || self.set(id, Attr::Int(value)))
    }
    unsafe fn getInt(&self, id: AttrID, value: *mut int64) -> tresult {
        guard(kInternalError, || {
            self.with(id, |a| match a {
                Attr::Int(v) if !value.is_null() => {
                    // SAFETY: an out pointer from the plug-in, checked non-null.
                    unsafe { *value = *v };
                    kResultOk
                }
                _ => kResultFalse,
            })
        })
    }
    unsafe fn setFloat(&self, id: AttrID, value: f64) -> tresult {
        guard(kInternalError, || self.set(id, Attr::Float(value)))
    }
    unsafe fn getFloat(&self, id: AttrID, value: *mut f64) -> tresult {
        guard(kInternalError, || {
            self.with(id, |a| match a {
                Attr::Float(v) if !value.is_null() => {
                    // SAFETY: as in getInt.
                    unsafe { *value = *v };
                    kResultOk
                }
                _ => kResultFalse,
            })
        })
    }
    unsafe fn setString(&self, id: AttrID, s: *const TChar) -> tresult {
        guard(kInternalError, || {
            if s.is_null() {
                return kInvalidArgument;
            }
            let mut n = 0;
            // SAFETY: a null-terminated UTF-16 string from the plug-in, checked non-null; read up to its 0.
            let text = unsafe {
                while *s.add(n) != 0 {
                    n += 1;
                }
                std::slice::from_raw_parts(s, n + 1).to_vec()
            };
            self.set(id, Attr::Str(text))
        })
    }
    unsafe fn getString(&self, id: AttrID, s: *mut TChar, size_in_bytes: uint32) -> tresult {
        guard(kInternalError, || {
            let cap = size_in_bytes as usize / 2;
            self.with(id, |a| match a {
                Attr::Str(v) if !s.is_null() && cap > 0 => {
                    let n = v.len().min(cap);
                    // SAFETY: the plug-in's buffer holds `cap` >= n chars; `v` holds n; n >= 1 (v ends in its 0).
                    unsafe {
                        ptr::copy_nonoverlapping(v.as_ptr(), s, n);
                        *s.add(n - 1) = 0;
                    }
                    kResultOk
                }
                _ => kResultFalse,
            })
        })
    }
    unsafe fn setBinary(&self, id: AttrID, data: *const c_void, size: uint32) -> tresult {
        guard(kInternalError, || {
            let bytes = if data.is_null() {
                Vec::new()
            } else {
                // SAFETY: the plug-in passes `size` readable bytes at `data`, checked non-null.
                unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size as usize) }.to_vec()
            };
            self.set(id, Attr::Bin(bytes))
        })
    }
    unsafe fn getBinary(&self, id: AttrID, data: *mut *const c_void, size: *mut uint32) -> tresult {
        guard(kInternalError, || {
            self.with(id, |a| match a {
                Attr::Bin(v) if !data.is_null() && !size.is_null() => {
                    // SAFETY: out pointers, checked non-null. The bytes stay valid until the attribute is set
                    // again or the list is released, as with the SDK's own list.
                    unsafe {
                        *data = v.as_ptr().cast::<c_void>();
                        *size = uint32::try_from(v.len()).unwrap_or(uint32::MAX);
                    }
                    kResultOk
                }
                _ => kResultFalse,
            })
        })
    }
}

// ---- state stream ----

#[derive(Default)]
pub(crate) struct MemStream {
    data: RefCell<Vec<u8>>,
    pos: Cell<usize>,
}

impl MemStream {
    pub(crate) fn from_bytes(b: &[u8]) -> Self {
        Self {
            data: RefCell::new(b.to_vec()),
            pos: Cell::new(0),
        }
    }
    pub(crate) fn bytes(&self) -> Vec<u8> {
        self.data.borrow().clone()
    }
}

impl Class for MemStream {
    type Interfaces = (IBStream,);
}

/// A state bigger than this is refused: a plug-in seeking far past the end can't make us allocate gigabytes.
const STATE_MAX: usize = 256 << 20;

impl IBStreamTrait for MemStream {
    unsafe fn read(&self, buffer: *mut c_void, n: int32, read: *mut int32) -> tresult {
        guard(kInternalError, || {
            let (Ok(n), false) = (usize::try_from(n), buffer.is_null()) else {
                return kInvalidArgument;
            };
            let Ok(data) = self.data.try_borrow() else {
                return kResultFalse;
            };
            let pos = self.pos.get().min(data.len());
            let k = n.min(data.len() - pos);
            // SAFETY: the plug-in's buffer holds n >= k bytes; data holds k bytes from pos.
            unsafe { ptr::copy_nonoverlapping(data.as_ptr().add(pos), buffer.cast::<u8>(), k) };
            self.pos.set(pos + k);
            if !read.is_null() {
                // SAFETY: an out pointer, checked non-null; k <= n fits an int32.
                unsafe { *read = k as int32 };
            }
            kResultOk
        })
    }
    unsafe fn write(&self, buffer: *mut c_void, n: int32, written: *mut int32) -> tresult {
        guard(kInternalError, || {
            let (Ok(k), false) = (usize::try_from(n), buffer.is_null()) else {
                return kInvalidArgument;
            };
            let Ok(mut data) = self.data.try_borrow_mut() else {
                return kResultFalse;
            };
            let pos = self.pos.get();
            let Some(end) = pos.checked_add(k).filter(|&e| e <= STATE_MAX) else {
                return kResultFalse;
            };
            if data.len() < end {
                data.resize(end, 0);
            }
            // SAFETY: the plug-in's buffer holds k bytes; data now holds `end` = pos + k bytes.
            unsafe { ptr::copy_nonoverlapping(buffer.cast::<u8>(), data.as_mut_ptr().add(pos), k) };
            self.pos.set(end);
            if !written.is_null() {
                // SAFETY: an out pointer, checked non-null.
                unsafe { *written = n };
            }
            kResultOk
        })
    }
    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        guard(kInternalError, || {
            use IBStream_::IStreamSeekMode_::{kIBSeekCur, kIBSeekEnd, kIBSeekSet};
            let len = self.data.try_borrow().map_or(0, |d| d.len());
            let base = match mode {
                m if m == kIBSeekSet as int32 => 0,
                m if m == kIBSeekCur as int32 => self.pos.get(),
                m if m == kIBSeekEnd as int32 => len,
                _ => return kInvalidArgument,
            };
            let Some(p) = i64::try_from(base).ok().and_then(|b| b.checked_add(pos)) else {
                return kInvalidArgument;
            };
            let Ok(p) = usize::try_from(p) else {
                return kInvalidArgument;
            };
            self.pos.set(p);
            if !result.is_null() {
                // SAFETY: an out pointer, checked non-null.
                unsafe { *result = p as int64 };
            }
            kResultOk
        })
    }
    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        guard(kInternalError, || {
            if pos.is_null() {
                return kInvalidArgument;
            }
            // SAFETY: an out pointer, checked non-null.
            unsafe { *pos = self.pos.get() as int64 };
            kResultOk
        })
    }
}

// ---- component handler: edits made in the plug-in's own editor ----

/// The plug-in calls this on the UI thread (the SDK's rule); every other thread's call is refused, since its
/// state is the UI thread's alone.
pub(crate) struct Handler {
    ui: std::thread::ThreadId,
    /// Where edits go to reach the processor's next block; `None` until the plug-in is activated.
    edits: RefCell<Option<rtrb::Producer<Edit>>>,
    /// Parameters edited while no processor took them: re-sent from the controller at the next `activate`.
    pending: RefCell<HashSet<ParamID>>,
    /// `restartComponent` flags not yet taken.
    restart: Cell<int32>,
    warned: AtomicBool,
}

impl Handler {
    /// Made on the UI thread, which it then answers alone.
    pub(crate) fn new() -> Self {
        Self {
            ui: std::thread::current().id(),
            edits: RefCell::default(),
            pending: RefCell::default(),
            restart: Cell::new(0),
            warned: AtomicBool::new(false),
        }
    }
    /// The new processor's ring; returns the parameters edited while none was out, to send again.
    pub(crate) fn set_ring(&self, edits: rtrb::Producer<Edit>) -> Vec<ParamID> {
        if let Ok(mut slot) = self.edits.try_borrow_mut() {
            *slot = Some(edits);
        }
        self.pending
            .try_borrow_mut()
            .map_or_else(|_| Vec::new(), |mut p| p.drain().collect())
    }
    /// Queues an edit for the processor, or remembers it when no processor is out.
    /// shortcut: a full ring (1,024 edits between two blocks) drops it.
    pub(crate) fn push(&self, edit: Edit) {
        let Ok(mut slot) = self.edits.try_borrow_mut() else {
            return;
        };
        match slot.as_mut() {
            Some(p) if !p.is_abandoned() => {
                let _ = p.push(edit);
            }
            _ => {
                if let Ok(mut pending) = self.pending.try_borrow_mut() {
                    pending.insert(edit.id);
                }
            }
        }
    }
    /// The restart flags the plug-in asked for since the last call.
    pub(crate) fn take_restart(&self) -> int32 {
        self.restart.replace(0)
    }
    /// True on the UI thread; else logs once and the call is refused.
    fn on_ui_thread(&self, call: &str) -> bool {
        if std::thread::current().id() == self.ui {
            return true;
        }
        if !self.warned.swap(true, Ordering::Relaxed) {
            tracing::warn!("a plug-in called {call} off the UI thread; refused");
        }
        false
    }
}

impl Class for Handler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        // Spike M0f: Surge's editor sends 10 of these on open; the processor must get them.
        guard(kInternalError, || {
            if !self.on_ui_thread("performEdit") {
                return kResultFalse;
            }
            self.push(Edit { id, value });
            kResultOk
        })
    }
    unsafe fn endEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        // Kept for the app (`Plugin::take_restart_flags`): a latency change moves ADR-030's compensation.
        guard(kInternalError, || {
            if !self.on_ui_thread("restartComponent") {
                return kResultFalse;
            }
            self.restart.set(self.restart.get() | flags);
            kResultOk
        })
    }
}

// ---- parameter changes for one block, all storage made before the stream starts ----

const POINTS: usize = 16;

pub(crate) struct Queue {
    id: Cell<ParamID>,
    n: Cell<usize>,
    points: [Cell<(int32, ParamValue)>; POINTS],
}

impl Class for Queue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for Queue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.get()
    }
    unsafe fn getPointCount(&self) -> int32 {
        self.n.get() as int32
    }
    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        guard(kInternalError, || {
            let Some(point) = usize::try_from(index)
                .ok()
                .filter(|&i| i < self.n.get())
                .map(|i| self.points[i].get())
            else {
                return kInvalidArgument;
            };
            if offset.is_null() || value.is_null() {
                return kInvalidArgument;
            }
            // SAFETY: out pointers, checked non-null.
            unsafe { (*offset, *value) = point };
            kResultOk
        })
    }
    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        guard(kInternalError, || {
            // shortcut: past POINTS points a block the last one is overwritten (the newest value wins).
            let i = self.n.get().min(POINTS - 1);
            self.points[i].set((offset, value));
            self.n.set(i + 1);
            if !index.is_null() {
                // SAFETY: an out pointer, checked non-null.
                unsafe { *index = i as int32 };
            }
            kResultOk
        })
    }
}

/// `inputParameterChanges` or `outputParameterChanges`: up to `queues.len()` parameters a block.
/// The callback only uses `clear`, `add` and the interface: no allocation.
pub(crate) struct Changes {
    n: Cell<usize>,
    queues: Vec<ComWrapper<Queue>>,
}

impl Changes {
    pub(crate) fn new(cap: usize) -> Self {
        let q = || Queue {
            id: Cell::new(0),
            n: Cell::new(0),
            points: std::array::from_fn(|_| Cell::new((0, 0.0))),
        };
        Self {
            n: Cell::new(0),
            queues: (0..cap).map(|_| ComWrapper::new(q())).collect(),
        }
    }
    pub(crate) fn clear(&self) {
        self.n.set(0);
    }
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.n.get()
    }
    /// Adds a point at the block's start; false when every queue holds another parameter.
    pub(crate) fn add(&self, edit: Edit) -> bool {
        let Some(i) = self.queue_for(edit.id) else { return false };
        // SAFETY: our own queue; a null index pointer is allowed.
        unsafe { self.queues[i].addPoint(0, edit.value, ptr::null_mut()) };
        true
    }
    /// The queue holding `id`, or a fresh one.
    fn queue_for(&self, id: ParamID) -> Option<usize> {
        let n = self.n.get();
        match self.queues[..n].iter().position(|q| q.id.get() == id) {
            Some(i) => Some(i),
            None if n < self.queues.len() => {
                self.queues[n].id.set(id);
                self.queues[n].n.set(0);
                self.n.set(n + 1);
                Some(n)
            }
            None => None,
        }
    }
    #[cfg(test)]
    pub(crate) fn first(&self) -> Option<Edit> {
        let q = self.queues.first().filter(|_| self.n.get() > 0)?;
        let (_, value) = q.points[q.n.get().checked_sub(1)?].get();
        Some(Edit { id: q.id.get(), value })
    }
}

impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> int32 {
        self.n.get() as int32
    }
    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        guard(ptr::null_mut(), || match usize::try_from(index) {
            Ok(i) if i < self.n.get() => raw::<IParamValueQueue, _>(&self.queues[i]),
            _ => ptr::null_mut(),
        })
    }
    unsafe fn addParameterData(&self, id: *const ParamID, index: *mut int32) -> *mut IParamValueQueue {
        guard(ptr::null_mut(), || {
            if id.is_null() {
                return ptr::null_mut();
            }
            // SAFETY: an in pointer from the plug-in, checked non-null.
            let Some(i) = self.queue_for(unsafe { *id }) else {
                return ptr::null_mut();
            }; // full: the plug-in drops it
            if !index.is_null() {
                // SAFETY: an out pointer, checked non-null.
                unsafe { *index = i as int32 };
            }
            raw::<IParamValueQueue, _>(&self.queues[i])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mem_stream_round_trips_and_refuses_huge_seeks() {
        let s = ComWrapper::new(MemStream::default());
        let mut b = *b"state";
        let (mut w, mut pos) = (0, 0);
        // SAFETY: our own stream with locals that outlive the calls.
        unsafe {
            assert_eq!(s.write(b.as_mut_ptr().cast(), 5, &raw mut w), kResultOk);
            assert_eq!(
                s.seek(1, IBStream_::IStreamSeekMode_::kIBSeekSet as int32, &raw mut pos),
                kResultOk
            );
            let mut out = [0u8; 8];
            let mut r = 0;
            assert_eq!(s.read(out.as_mut_ptr().cast(), 8, &raw mut r), kResultOk);
            assert_eq!(&out[..r as usize], b"tate");
            assert_eq!(
                s.seek(i64::MAX, IBStream_::IStreamSeekMode_::kIBSeekSet as int32, &raw mut pos),
                kResultOk
            );
            assert_eq!(s.write(b.as_mut_ptr().cast(), 5, &raw mut w), kResultFalse);
        }
        assert_eq!(s.bytes(), b"state");
    }

    #[test]
    fn changes_hold_one_queue_per_parameter_until_full() {
        let c = Changes::new(2);
        assert!(c.add(Edit { id: 7, value: 0.1 }));
        assert!(c.add(Edit { id: 7, value: 0.2 }));
        assert!(c.add(Edit { id: 8, value: 0.3 }));
        assert!(!c.add(Edit { id: 9, value: 0.4 }));
        assert_eq!(c.len(), 2);
        assert_eq!(c.first(), Some(Edit { id: 7, value: 0.2 }));
        c.clear();
        assert_eq!(c.len(), 0);
    }

    #[test]
    fn edits_with_no_processor_out_are_kept_for_the_next() {
        let h = Handler::new();
        h.push(Edit { id: 1, value: 0.5 }); // before the first activate
        let (to, from) = rtrb::RingBuffer::new(4);
        assert_eq!(h.set_ring(to), vec![1]);
        h.push(Edit { id: 2, value: 0.5 });
        drop(from); // the processor is dropped (a device change)
        h.push(Edit { id: 3, value: 0.5 });
        let (to, mut from) = rtrb::RingBuffer::new(4);
        assert_eq!(h.set_ring(to), vec![3]);
        h.push(Edit { id: 4, value: 0.5 });
        assert_eq!(from.pop().map(|e| e.id), Ok(4));
    }

    #[test]
    fn the_handler_answers_only_its_own_thread_and_keeps_restart_flags() {
        use vst3::Steinberg::Vst::IComponentHandlerTrait;
        let h = ComWrapper::new(Handler::new());
        // SAFETY: our own handler, as a plug-in would call it.
        unsafe {
            assert_eq!(h.restartComponent(8), kResultOk);
            assert_eq!(h.restartComponent(2), kResultOk);
        }
        let other = h.to_com_ptr::<IComponentHandler>().unwrap(); // what the plug-in holds
        // SAFETY: as above, from another thread: refused, nothing touched.
        let off = std::thread::spawn(move || unsafe { (other.performEdit(1, 0.5), other.restartComponent(1)) });
        assert_eq!(off.join().unwrap(), (kResultFalse, kResultFalse));
        assert_eq!(h.take_restart(), 10);
        assert_eq!(h.take_restart(), 0);
        let (to, _from) = rtrb::RingBuffer::new(4);
        assert!(h.set_ring(to).is_empty(), "the off-thread edit was refused, not kept");
    }
}

//! The host-side COM objects a VST3 plug-in asks its host for: the host context (with IMessage and
//! IAttributeList for the component <-> controller connection), a memory IBStream for state, a
//! component handler, the editor's plug frame and one-point parameter changes for the callback.
//! Written from Steinberg's MIT-licensed VST3 headers and docs only.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_void, CStr, CString};
use std::ptr;

use vst3::Steinberg::Vst::IAttributeList_::AttrID;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComRef, ComWrapper, Interface};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRect, SetWindowPos, SWP_NOMOVE, SWP_NOZORDER, WS_OVERLAPPEDWINDOW,
};

fn copy_wstring(src: &str, dst: &mut [TChar]) {
    let n = dst.len() - 1;
    let mut i = 0;
    for (s, d) in src.encode_utf16().take(n).zip(dst.iter_mut()) {
        *d = s as TChar;
        i += 1;
    }
    dst[i] = 0;
}

// ---- host context ----

pub struct HostApp;

impl Class for HostApp {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApp {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        if name.is_null() {
            return kInvalidArgument;
        }
        copy_wstring("Ping Floyd Next (M0f spike)", &mut *name);
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        if cid.is_null() || iid.is_null() || obj.is_null() {
            return kInvalidArgument;
        }
        let (cid, iid) = (&*(cid as *const [u8; 16]), &*(iid as *const [u8; 16]));
        // The SDK's host classes: the plug-in asks for a new IMessage or IAttributeList by class id.
        *obj = if cid == &IMessage::IID && iid == &IMessage::IID {
            let m = ComWrapper::new(HostMessage::default());
            m.to_com_ptr::<IMessage>()
                .map_or(ptr::null_mut(), |p| p.into_raw() as *mut c_void)
        } else if cid == &IAttributeList::IID && iid == &IAttributeList::IID {
            let a = ComWrapper::new(AttrList::default());
            a.to_com_ptr::<IAttributeList>()
                .map_or(ptr::null_mut(), |p| p.into_raw() as *mut c_void)
        } else {
            ptr::null_mut()
        };
        if (*obj).is_null() {
            kResultFalse
        } else {
            kResultOk
        }
    }
}

pub struct HostMessage {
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
        self.id
            .borrow()
            .as_ref()
            .map_or(ptr::null(), |s| s.as_ptr())
    }
    unsafe fn setMessageID(&self, id: FIDString) {
        *self.id.borrow_mut() = (!id.is_null()).then(|| CStr::from_ptr(id).to_owned());
    }
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        // Not add-ref'd: the SDK's getAttributes returns a borrowed pointer.
        self.attrs
            .as_com_ref::<IAttributeList>()
            .map_or(ptr::null_mut(), |r| r.as_ptr())
    }
}

enum Attr {
    Int(i64),
    Float(f64),
    Str(Vec<TChar>),
    Bin(Vec<u8>),
}

#[derive(Default)]
pub struct AttrList(RefCell<HashMap<CString, Attr>>);

impl Class for AttrList {
    type Interfaces = (IAttributeList,);
}

impl AttrList {
    unsafe fn set(&self, id: AttrID, v: Attr) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        self.0.borrow_mut().insert(CStr::from_ptr(id).to_owned(), v);
        kResultOk
    }
}

impl IAttributeListTrait for AttrList {
    unsafe fn setInt(&self, id: AttrID, value: int64) -> tresult {
        self.set(id, Attr::Int(value))
    }
    unsafe fn getInt(&self, id: AttrID, value: *mut int64) -> tresult {
        match (id.is_null(), self.0.borrow().get(CStr::from_ptr(id))) {
            (false, Some(Attr::Int(v))) if !value.is_null() => {
                *value = *v;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn setFloat(&self, id: AttrID, value: f64) -> tresult {
        self.set(id, Attr::Float(value))
    }
    unsafe fn getFloat(&self, id: AttrID, value: *mut f64) -> tresult {
        match (id.is_null(), self.0.borrow().get(CStr::from_ptr(id))) {
            (false, Some(Attr::Float(v))) if !value.is_null() => {
                *value = *v;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn setString(&self, id: AttrID, s: *const TChar) -> tresult {
        if s.is_null() {
            return kInvalidArgument;
        }
        let mut n = 0;
        while *s.add(n) != 0 {
            n += 1;
        }
        self.set(id, Attr::Str(std::slice::from_raw_parts(s, n + 1).to_vec()))
    }
    unsafe fn getString(&self, id: AttrID, s: *mut TChar, size_in_bytes: uint32) -> tresult {
        let cap = size_in_bytes as usize / 2;
        match (id.is_null(), self.0.borrow().get(CStr::from_ptr(id))) {
            (false, Some(Attr::Str(v))) if !s.is_null() && cap > 0 => {
                let n = v.len().min(cap);
                ptr::copy_nonoverlapping(v.as_ptr(), s, n);
                *s.add(n - 1) = 0;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn setBinary(&self, id: AttrID, data: *const c_void, size: uint32) -> tresult {
        let bytes = if data.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(data as *const u8, size as usize).to_vec()
        };
        self.set(id, Attr::Bin(bytes))
    }
    unsafe fn getBinary(&self, id: AttrID, data: *mut *const c_void, size: *mut uint32) -> tresult {
        match (id.is_null(), self.0.borrow().get(CStr::from_ptr(id))) {
            (false, Some(Attr::Bin(v))) if !data.is_null() && !size.is_null() => {
                // Valid until the attribute is set again or the list is released, as the SDK's own list.
                *data = v.as_ptr() as *const c_void;
                *size = v.len() as uint32;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
}

// ---- state stream ----

#[derive(Default)]
pub struct MemStream {
    pub data: RefCell<Vec<u8>>,
    pos: Cell<usize>,
}

impl MemStream {
    pub fn from_bytes(b: &[u8]) -> Self {
        Self {
            data: RefCell::new(b.to_vec()),
            pos: Cell::new(0),
        }
    }
}

impl Class for MemStream {
    type Interfaces = (IBStream,);
}

impl IBStreamTrait for MemStream {
    unsafe fn read(&self, buffer: *mut c_void, n: int32, read: *mut int32) -> tresult {
        if buffer.is_null() || n < 0 {
            return kInvalidArgument;
        }
        let data = self.data.borrow();
        let pos = self.pos.get().min(data.len());
        let k = (n as usize).min(data.len() - pos);
        ptr::copy_nonoverlapping(data.as_ptr().add(pos), buffer as *mut u8, k);
        self.pos.set(pos + k);
        if !read.is_null() {
            *read = k as int32;
        }
        kResultOk
    }
    unsafe fn write(&self, buffer: *mut c_void, n: int32, written: *mut int32) -> tresult {
        if buffer.is_null() || n < 0 {
            return kInvalidArgument;
        }
        let mut data = self.data.borrow_mut();
        let pos = self.pos.get();
        let end = pos + n as usize;
        if data.len() < end {
            data.resize(end, 0);
        }
        ptr::copy_nonoverlapping(buffer as *const u8, data.as_mut_ptr().add(pos), n as usize);
        self.pos.set(end);
        if !written.is_null() {
            *written = n;
        }
        kResultOk
    }
    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        let base = match mode {
            IBStream_::IStreamSeekMode_::kIBSeekSet => 0,
            IBStream_::IStreamSeekMode_::kIBSeekCur => self.pos.get() as i64,
            IBStream_::IStreamSeekMode_::kIBSeekEnd => self.data.borrow().len() as i64,
            _ => return kInvalidArgument,
        };
        let p = base + pos;
        if p < 0 {
            return kInvalidArgument;
        }
        self.pos.set(p as usize);
        if !result.is_null() {
            *result = p;
        }
        kResultOk
    }
    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        if pos.is_null() {
            return kInvalidArgument;
        }
        *pos = self.pos.get() as int64;
        kResultOk
    }
}

// ---- component handler (edits coming from the plug-in's own editor) ----

#[derive(Default)]
pub struct Handler {
    pub edits: Cell<u32>,
    pub restarts: Cell<u32>,
}

impl Class for Handler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, _id: ParamID, _v: ParamValue) -> tresult {
        // shortcut: the spike only counts editor edits; the app forwards them to the processor's next block.
        self.edits.set(self.edits.get() + 1);
        kResultOk
    }
    unsafe fn endEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, _flags: int32) -> tresult {
        self.restarts.set(self.restarts.get() + 1);
        kResultOk
    }
}

// ---- the editor window's frame ----

#[derive(Default)]
pub struct Frame {
    pub hwnd: Cell<isize>,
    pub resizes: Cell<u32>,
}

impl Class for Frame {
    type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, view: *mut IPlugView, r: *mut ViewRect) -> tresult {
        let (Some(view), false) = (ComRef::<IPlugView>::from_raw(view), r.is_null()) else {
            return kInvalidArgument;
        };
        let r = &mut *r;
        let mut wr = windows_sys::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: r.right - r.left,
            bottom: r.bottom - r.top,
        };
        AdjustWindowRect(&mut wr, WS_OVERLAPPEDWINDOW, 0);
        SetWindowPos(
            self.hwnd.get() as _,
            ptr::null_mut(),
            0,
            0,
            wr.right - wr.left,
            wr.bottom - wr.top,
            SWP_NOMOVE | SWP_NOZORDER,
        );
        self.resizes.set(self.resizes.get() + 1);
        view.onSize(r)
    }
}

// ---- parameter changes for one block, input and output, all storage made before the stream starts ----

const POINTS: usize = 16;

pub struct Queue {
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
        if index < 0 || index as usize >= self.n.get() || offset.is_null() || value.is_null() {
            return kInvalidArgument;
        }
        (*offset, *value) = self.points[index as usize].get();
        kResultOk
    }
    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        // shortcut: past POINTS points a block the last one is overwritten (the newest value wins);
        // the app sizes this from the plug-in's parameter count.
        let i = self.n.get().min(POINTS - 1);
        self.points[i].set((offset, value));
        self.n.set(i + 1);
        if !index.is_null() {
            *index = i as int32;
        }
        kResultOk
    }
}

/// `inputParameterChanges` or `outputParameterChanges`: up to `queues.len()` parameters a block.
/// The callback only uses `clear`, `add` and the interface: no allocation.
pub struct Changes {
    n: Cell<usize>,
    queues: Vec<ComWrapper<Queue>>,
}

impl Changes {
    pub fn new(cap: usize) -> Self {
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
    pub fn clear(&self) {
        self.n.set(0);
    }
    pub fn len(&self) -> usize {
        self.n.get()
    }
    pub fn add(&self, id: ParamID, offset: i32, value: f64) {
        // SAFETY: our own queue; a null index pointer is allowed.
        unsafe {
            let q = self.addParameterData(&id, ptr::null_mut());
            if let Some(q) = ComRef::<IParamValueQueue>::from_raw(q) {
                q.addPoint(offset, value, ptr::null_mut());
            }
        }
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
        if index < 0 || index as usize >= self.n.get() {
            return ptr::null_mut();
        }
        self.queues[index as usize]
            .as_com_ref::<IParamValueQueue>()
            .map_or(ptr::null_mut(), |r| r.as_ptr())
    }
    unsafe fn addParameterData(
        &self,
        id: *const ParamID,
        index: *mut int32,
    ) -> *mut IParamValueQueue {
        if id.is_null() {
            return ptr::null_mut();
        }
        let n = self.n.get();
        let i = match self.queues[..n].iter().position(|q| q.id.get() == *id) {
            Some(i) => i,
            None if n < self.queues.len() => {
                self.queues[n].id.set(*id);
                self.queues[n].n.set(0);
                self.n.set(n + 1);
                n
            }
            None => return ptr::null_mut(), // full: the plug-in drops this change
        };
        if !index.is_null() {
            *index = i as int32;
        }
        self.queues[i]
            .as_com_ref::<IParamValueQueue>()
            .map_or(ptr::null_mut(), |r| r.as_ptr())
    }
}

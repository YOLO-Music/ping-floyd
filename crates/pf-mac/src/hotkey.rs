//! Global hotkeys through Carbon's `RegisterEventHotKey`: they work while another app has the focus and need no
//! Accessibility or other permission. The press arrives on the main thread's run loop (the application event
//! target), so there is no thread of our own.
use std::collections::HashMap;
use std::ffi::c_void;

type OsStatus = i32;
type EventRef = *mut c_void;
type TargetRef = *mut c_void;
type HotKeyRef = *mut c_void;
type HandlerRef = *mut c_void;
type Handler = extern "C" fn(next: *mut c_void, event: EventRef, user: *mut c_void) -> OsStatus;

/// `EventHotKeyID`.
#[repr(C)]
#[derive(Clone, Copy)]
struct HotKeyId {
    signature: u32,
    id: u32,
}

/// `EventTypeSpec`.
#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> TargetRef;
    fn InstallEventHandler(
        target: TargetRef,
        handler: Handler,
        count: u32,
        types: *const EventType,
        user: *mut c_void,
        out: *mut HandlerRef,
    ) -> OsStatus;
    fn RemoveEventHandler(handler: HandlerRef) -> OsStatus;
    fn RegisterEventHotKey(
        code: u32,
        mods: u32,
        id: HotKeyId,
        target: TargetRef,
        options: u32,
        out: *mut HotKeyRef,
    ) -> OsStatus;
    fn UnregisterEventHotKey(key: HotKeyRef) -> OsStatus;
    fn GetEventParameter(
        event: EventRef,
        name: u32,
        want: u32,
        actual: *mut u32,
        size: usize,
        actual_size: *mut usize,
        out: *mut c_void,
    ) -> OsStatus;
}

const CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const KIND_HOTKEY_PRESSED: u32 = 5;
const PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const TYPE_HOTKEY_ID: u32 = u32::from_be_bytes(*b"hkid");
const EVENT_NOT_HANDLED: OsStatus = -9874;
const SIGNATURE: u32 = u32::from_be_bytes(*b"PFhk");

/// Carbon modifier bits for `HotKeys::register`.
pub const CMD: u32 = 1 << 8;
/// Shift.
pub const SHIFT: u32 = 1 << 9;
/// Option.
pub const OPTION: u32 = 1 << 11;
/// Control.
pub const CONTROL: u32 = 1 << 12;

type OnPress = Box<dyn Fn(u32)>;

extern "C" fn pressed(_next: *mut c_void, event: EventRef, user: *mut c_void) -> OsStatus {
    let mut id = HotKeyId { signature: 0, id: 0 };
    // SAFETY: `event` is the live hot-key event Carbon is handing us; `id` is the size it is asked to fill.
    let status = unsafe {
        GetEventParameter(
            event,
            PARAM_DIRECT_OBJECT,
            TYPE_HOTKEY_ID,
            std::ptr::null_mut(),
            size_of::<HotKeyId>(),
            std::ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status == 0 && id.signature == SIGNATURE {
        // SAFETY: `user` is the boxed closure `HotKeys::new` installed; it lives until `Drop` removes this handler,
        // and Carbon calls us on the main thread only, the thread that owns it.
        let on_press = unsafe { &*user.cast::<OnPress>() };
        on_press(id.id);
        0
    } else {
        EVENT_NOT_HANDLED
    }
}

/// The registered global hotkeys. Lives on the main thread; dropping it unregisters them all.
pub struct HotKeys {
    handler: HandlerRef,
    on_press: *mut OnPress,
    keys: HashMap<u32, HotKeyRef>,
}

impl HotKeys {
    /// Installs the press handler: `on_press` gets the id a key was registered with, on the main thread (create and drop
    /// this there too). `None` if Carbon refuses.
    pub fn new(on_press: impl Fn(u32) + 'static) -> Option<Self> {
        let on_press = Box::into_raw(Box::new(Box::new(on_press) as OnPress));
        let spec = EventType {
            class: CLASS_KEYBOARD,
            kind: KIND_HOTKEY_PRESSED,
        };
        let mut handler = std::ptr::null_mut();
        // SAFETY: the spec outlives the call (Carbon copies it); `on_press` stays valid until `Drop`.
        let status = unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                pressed,
                1,
                &raw const spec,
                on_press.cast(),
                &raw mut handler,
            )
        };
        if status != 0 {
            // SAFETY: the handler was not installed, so nothing else holds the box.
            drop(unsafe { Box::from_raw(on_press) });
            return None;
        }
        Some(Self {
            handler,
            on_press,
            keys: HashMap::new(),
        })
    }

    /// Registers `code` (a macOS virtual key code) with `mods` (`CMD | SHIFT | OPTION | CONTROL`) under `id`. `false`
    /// when another app holds the key or the id is in use.
    pub fn register(&mut self, id: u32, mods: u32, code: u32) -> bool {
        if self.keys.contains_key(&id) {
            return false;
        }
        let mut key = std::ptr::null_mut();
        // SAFETY: plain values and an out pointer we own; the application target is always there.
        let status = unsafe {
            RegisterEventHotKey(
                code,
                mods,
                HotKeyId {
                    signature: SIGNATURE,
                    id,
                },
                GetApplicationEventTarget(),
                0,
                &raw mut key,
            )
        };
        if status == 0 {
            self.keys.insert(id, key);
        }
        status == 0
    }

    /// Lets every registered key go.
    pub fn unregister_all(&mut self) {
        for (_, key) in self.keys.drain() {
            // SAFETY: a key this value registered and has not released.
            unsafe { UnregisterEventHotKey(key) };
        }
    }
}

impl Drop for HotKeys {
    fn drop(&mut self) {
        self.unregister_all();
        // SAFETY: removes our handler first, so nothing can reach the box; then the box is ours alone again.
        unsafe {
            RemoveEventHandler(self.handler);
            drop(Box::from_raw(self.on_press));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real register-then-unregister on this Mac: F19 is on no keyboard; a second holder is refused.
    #[test]
    #[ignore = "takes a real OS hotkey (another Mac session could hold it): run by hand with --ignored"]
    fn a_key_registers_once_and_lets_go() {
        let mut a = HotKeys::new(|_| {}).expect("handler");
        assert!(a.register(1, CMD | SHIFT | CONTROL | OPTION, 80));
        assert!(!a.register(1, CMD | SHIFT | CONTROL | OPTION, 80), "the id is in use");
        let mut b = HotKeys::new(|_| {}).expect("handler");
        assert!(!b.register(1, CMD | SHIFT | CONTROL | OPTION, 80), "the key is held");
        a.unregister_all();
        assert!(b.register(1, CMD | SHIFT | CONTROL | OPTION, 80), "free again");
        b.unregister_all();
    }
}

//! In-process AppKit driving. The shell here has no Accessibility or event-posting
//! permission, so instead of an outside tool we call the same AppKit entry points
//! (NSTextInputClient, NSAccessibility, NSApp sendEvent) that the IME, VoiceOver and
//! the window server use. Callers run them from an async task between awaits, i.e.
//! outside any GPUI update, just like a real event.
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::msg_send;
use objc2_foundation::{NSAttributedString, NSPoint, NSRange, NSRect, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub type Obj = *mut AnyObject;
pub const NOT_FOUND: usize = isize::MAX as usize;

pub fn ns_view(window: &gpui::Window) -> Obj {
    match HasWindowHandle::window_handle(window).unwrap().as_raw() {
        RawWindowHandle::AppKit(h) => h.ns_view.as_ptr() as Obj,
        _ => unreachable!(),
    }
}

pub fn ns_window(view: Obj) -> Obj {
    unsafe { msg_send![view, window] }
}

pub fn window_number(view: Obj) -> isize {
    unsafe { msg_send![ns_window(view), windowNumber] }
}

pub fn content_height(view: Obj) -> f64 {
    let r: NSRect = unsafe { msg_send![view, frame] };
    r.size.height
}

/// Window-only screenshot (-x: no shutter sound, -o: no shadow).
pub fn screenshot(view: Obj, path: &str) {
    let n = window_number(view).to_string();
    let ok = std::process::Command::new("screencapture")
        .args(["-x", "-o", "-l", &n, path])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    println!("screenshot {path}: {}", if ok { "ok" } else { "FAILED" });
}

fn s(o: Option<Retained<AnyObject>>) -> String {
    match o {
        None => "-".into(),
        Some(o) => {
            let d: Retained<NSString> = unsafe { msg_send![&*o, description] };
            d.to_string()
        }
    }
}

// ---- NSTextInputClient: the exact calls an input method makes ----

pub fn set_marked(view: Obj, text: &str, sel_loc: usize, sel_len: usize) {
    let t = NSString::from_str(text);
    unsafe {
        let _: () = msg_send![view, setMarkedText: &*t, selectedRange: NSRange::new(sel_loc, sel_len), replacementRange: NSRange::new(NOT_FOUND, 0)];
    }
}

pub fn insert(view: Obj, text: &str) {
    let t = NSString::from_str(text);
    unsafe {
        let _: () = msg_send![view, insertText: &*t, replacementRange: NSRange::new(NOT_FOUND, 0)];
    }
}

pub fn ime_state(view: Obj) -> String {
    unsafe {
        let has: bool = msg_send![view, hasMarkedText];
        let marked: NSRange = msg_send![view, markedRange];
        let selected: NSRange = msg_send![view, selectedRange];
        let all = NSRange::new(0, 64);
        let sub: Option<Retained<NSAttributedString>> = msg_send![view, attributedSubstringForProposedRange: all, actualRange: std::ptr::null_mut::<NSRange>()];
        let text = sub.map(|a| a.string().to_string()).unwrap_or_default();
        let rect: NSRect = msg_send![view, firstRectForCharacterRange: marked, actualRange: std::ptr::null_mut::<NSRange>()];
        format!(
            "hasMarkedText={has} markedRange=({},{}) selectedRange=({},{}) text={text:?} firstRect(screen)=({:.0},{:.0} {:.0}x{:.0})",
            if marked.location == NOT_FOUND { -1 } else { marked.location as i64 },
            marked.length,
            selected.location,
            selected.length,
            rect.origin.x,
            rect.origin.y,
            rect.size.width,
            rect.size.height
        )
    }
}

// ---- Events through NSApp, as the window server delivers them ----

fn send(ev: Option<Retained<AnyObject>>) {
    let app: *mut AnyObject = unsafe { msg_send![AnyClass::get(c"NSApplication").unwrap(), sharedApplication] };
    let ev = ev.expect("NSEvent");
    unsafe {
        let _: () = msg_send![app, sendEvent: &*ev];
    }
}

/// kind: 1 down, 2 up, 6 dragged, 5 moved. (x, y) are GPUI window coords (top-left origin).
pub fn mouse(view: Obj, kind: usize, x: f64, y: f64) {
    let p = NSPoint::new(x, content_height(view) - y);
    let ev: Option<Retained<AnyObject>> = unsafe {
        msg_send![AnyClass::get(c"NSEvent").unwrap(), mouseEventWithType: kind, location: p, modifierFlags: 0usize, timestamp: 0.0f64, windowNumber: window_number(view), context: std::ptr::null_mut::<AnyObject>(), eventNumber: 0isize, clickCount: 1isize, pressure: if kind == 2 { 0.0f32 } else { 1.0f32 }]
    };
    send(ev);
}

/// Ctrl+Cmd+Space key down/up, the system shortcut for the emoji & symbols picker.
pub fn ctrl_cmd_space(view: Obj) {
    let sp = NSString::from_str(" ");
    for kind in [10usize, 11] {
        let ev: Option<Retained<AnyObject>> = unsafe {
            msg_send![AnyClass::get(c"NSEvent").unwrap(), keyEventWithType: kind, location: NSPoint::new(0., 0.), modifierFlags: (1usize << 18) | (1 << 20), timestamp: 0.0f64, windowNumber: window_number(view), context: std::ptr::null_mut::<AnyObject>(), characters: &*sp, charactersIgnoringModifiers: &*sp, isARepeat: false, keyCode: 49u16]
        };
        send(ev);
    }
}

// ---- NSAccessibility: what VoiceOver reads through the AX server ----

pub fn ax_dump(el: Obj, depth: usize, out: &mut Vec<(String, Obj)>) {
    unsafe {
        let role: Option<Retained<AnyObject>> = msg_send![el, accessibilityRole];
        let label: Option<Retained<AnyObject>> = msg_send![el, accessibilityLabel];
        let title: Option<Retained<AnyObject>> = msg_send![el, accessibilityTitle];
        let value: Option<Retained<AnyObject>> = msg_send![el, accessibilityValue];
        let line = format!(
            "{}{} label={} title={} value={}",
            "  ".repeat(depth),
            s(role),
            s(label),
            s(title),
            s(value)
        );
        println!("{line}");
        out.push((line, el));
        if depth > 8 {
            return;
        }
        let kids: Option<Retained<AnyObject>> = msg_send![el, accessibilityChildren];
        if let Some(kids) = kids {
            let n: usize = msg_send![&*kids, count];
            for i in 0..n {
                let k: Obj = msg_send![&*kids, objectAtIndex: i];
                ax_dump(k, depth + 1, out);
            }
        }
    }
}

pub fn ax_value(el: Obj) -> String {
    unsafe { s(msg_send![el, accessibilityValue]) }
}

pub fn ax_press(el: Obj) -> bool {
    unsafe { msg_send![el, accessibilityPerformPress] }
}

pub fn ax_increment(el: Obj) -> bool {
    unsafe { msg_send![el, accessibilityPerformIncrement] }
}

pub fn app_window_count() -> (usize, usize) {
    unsafe {
        let app: Obj = msg_send![AnyClass::get(c"NSApplication").unwrap(), sharedApplication];
        let wins: Retained<AnyObject> = msg_send![app, windows];
        let n: usize = msg_send![&*wins, count];
        let mut visible = 0;
        for i in 0..n {
            let w: Obj = msg_send![&*wins, objectAtIndex: i];
            let v: bool = msg_send![w, isVisible];
            visible += v as usize;
        }
        (n, visible)
    }
}

pub fn screen_max_fps(view: Obj) -> isize {
    unsafe {
        let screen: Obj = msg_send![ns_window(view), screen];
        msg_send![screen, maximumFramesPerSecond]
    }
}

/// Whether the AX server would let a client call this setter (AXValue / AXSelected settable).
pub fn ax_allows(el: Obj, setter: &std::ffi::CStr) -> bool {
    unsafe { msg_send![el, isAccessibilitySelectorAllowed: objc2::runtime::Sel::register(setter)] }
}

pub fn ax_set_value(el: Obj, v: f64) {
    unsafe {
        let n: Retained<AnyObject> = msg_send![AnyClass::get(c"NSNumber").unwrap(), numberWithDouble: v];
        let _: () = msg_send![el, setAccessibilityValue: &*n];
    }
}

pub fn ax_selected(el: Obj) -> bool {
    unsafe { msg_send![el, isAccessibilitySelected] }
}

/// NSWindowAnimationBehaviorNone (2): no AppKit open/close animation.
pub fn no_window_animation(view: Obj) {
    unsafe {
        let _: () = msg_send![ns_window(view), setAnimationBehavior: 2isize];
    }
}

pub fn app_active() -> bool {
    unsafe {
        let app: Obj = msg_send![AnyClass::get(c"NSApplication").unwrap(), sharedApplication];
        msg_send![app, isActive]
    }
}

pub fn describe(view: Obj) -> String {
    unsafe {
        let w = ns_window(view);
        let cls: Retained<NSString> = msg_send![view, className];
        let vis: bool = msg_send![w, isVisible];
        let key: bool = msg_send![w, isKeyWindow];
        let fr: Obj = msg_send![w, firstResponder];
        format!("view={cls} win#={} visible={vis} key={key} firstResponderIsView={} appActive={}", window_number(view), fr == view, app_active())
    }
}

pub fn ax_set_selected(el: Obj) {
    unsafe {
        let _: () = msg_send![el, setAccessibilitySelected: true];
    }
}

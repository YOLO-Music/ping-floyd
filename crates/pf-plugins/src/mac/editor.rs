//! An Audio Unit's editor in a window of our own, on the main thread (ADR-025): its Cocoa view, or `CoreAudioKit`'s
//! generic one when it has none. Its × hides it; the app closes it.

use std::ptr::NonNull;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, msg_send, sel};
use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
use objc2_audio_toolbox::{AudioUnit, AudioUnitCocoaViewInfo, kAudioUnitProperty_CocoaUI, kAudioUnitScope_Global};
use objc2_core_audio_kit::AUGenericView;
use objc2_core_foundation::CFRetained;
use objc2_foundation::{NSBundle, NSClassFromString, NSSize, NSString, NSURL};

use super::property;
use crate::error::Error;

/// `uiViewForAudioUnit:withSize:`'s implementation.
type UiView = unsafe extern "C-unwind" fn(&AnyObject, Sel, AudioUnit, NSSize) -> *mut NSView;

pub(crate) struct Editor {
    window: Retained<NSWindow>,
}

impl Editor {
    pub(crate) fn open(au: AudioUnit, title: &str) -> Result<Self, Error> {
        let mtm = MainThreadMarker::new().ok_or(Error::Unsupported("plug-in editors off the main thread"))?;
        // Its own pool: the view comes back autoreleased, and must not outlive the AU in an outer one.
        let view = autoreleasepool(|_| cocoa_view(au)).unwrap_or_else(|| {
            // SAFETY: a live instance; the view holds it only while the editor is open (the AuPlugin drops the
            // editor before disposing of it).
            let v = unsafe { AUGenericView::initWithAudioUnit(AUGenericView::alloc(mtm), au) };
            Retained::into_super(v)
        });
        // SAFETY: a fresh window on the main thread. We keep it, so AppKit must not free it on close: × only hides
        // it.
        let window = unsafe {
            let w = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                view.frame(),
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable,
                NSBackingStoreType::Buffered,
                false,
            );
            w.setReleasedWhenClosed(false);
            w
        };
        window.setTitle(&NSString::from_str(title));
        window.setContentView(Some(&view));
        window.center();
        let editor = Self { window };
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
        self.window.close();
        self.window.setContentView(None);
    }
}

/// The AU's own Cocoa view, if it has one (`kAudioUnitProperty_CocoaUI`, then `uiViewForAudioUnit:withSize:`).
fn cocoa_view(au: AudioUnit) -> Option<Retained<NSView>> {
    // SAFETY: a live instance; the property's C type is an AudioUnitCocoaViewInfo (its first class is the one used).
    let info: AudioUnitCocoaViewInfo =
        unsafe { property(au, kAudioUnitProperty_CocoaUI, kAudioUnitScope_Global, 0) }.ok()?;
    // SAFETY: both come back +1 retained; adopting them releases them.
    let (url, class) = unsafe {
        (
            CFRetained::from_raw(info.mCocoaAUViewBundleLocation),
            CFRetained::from_raw(info.mCocoaAUViewClass[0]),
        )
    };
    let class = NSString::from_str(&class.to_string());
    // TONE3000 (JUCE) names the host's own folder as its view bundle: its class is already registered, so look it
    // up by name first (spike M0f).
    let class = NSClassFromString(&class).or_else(|| {
        // SAFETY: CFURL and NSURL are toll-free bridged.
        let url: &NSURL = unsafe { &*NonNull::from(&*url).cast::<NSURL>().as_ptr() };
        NSBundle::bundleWithURL(url)?.classNamed(&class)
    })?;
    // SAFETY: the AU names a factory class conforming to AUCocoaUIBase; `new` returns it +1.
    let factory: Retained<AnyObject> = unsafe { msg_send![class, new] };
    // objc2-audio-toolbox's AUCocoaUIBase lacks this method, and `msg_send!`'s debug check refuses the argument:
    // views encode the unit by their own names for it (Apple: `^{OpaqueAudioComponentInstance=}`, JUCE:
    // `^{ComponentInstanceRecord=[1q]}`). So call the method's implementation directly.
    let imp = factory
        .class()
        .instance_method(sel!(uiViewForAudioUnit:withSize:))?
        .implementation();
    // SAFETY: AUCocoaUIBase's `- (NSView *)uiViewForAudioUnit:(AudioUnit)inAudioUnit withSize:(NSSize)inPreferredSize`,
    // called as objc_msgSend would; the view comes back autoreleased, so retain it.
    unsafe {
        let ui_view: UiView = std::mem::transmute(imp);
        Retained::retain(ui_view(
            &factory,
            sel!(uiViewForAudioUnit:withSize:),
            au,
            NSSize::new(800.0, 600.0),
        ))
    }
}

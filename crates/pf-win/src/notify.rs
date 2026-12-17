//! The announcer's Windows half: a UI Automation notification (what Narrator and NVDA speak) on the window's own
//! provider. GPUI/AccessKit has no live-region flag, so the words go out as an event instead.
#![allow(clippy::ref_as_ptr, clippy::inline_always)] // the `implement` macro writes both
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    IRawElementProviderSimple, IRawElementProviderSimple_Impl, NotificationKind_Other,
    NotificationProcessing_ImportantMostRecent, ProviderOptions, ProviderOptions_ServerSideProvider, UIA_PATTERN_ID,
    UIA_PROPERTY_ID, UiaHostProviderFromHwnd, UiaRaiseNotificationEvent,
};
use windows::core::{BSTR, IUnknown, implement};

/// An element that only hosts notifications: nothing to see, nothing to pattern-match, hosted by the window.
#[implement(IRawElementProviderSimple)]
struct Source(HWND);

impl IRawElementProviderSimple_Impl for Source_Impl {
    fn ProviderOptions(&self) -> windows::core::Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, _: UIA_PATTERN_ID) -> windows::core::Result<IUnknown> {
        Err(windows::core::Error::empty())
    }
    fn GetPropertyValue(&self, _: UIA_PROPERTY_ID) -> windows::core::Result<VARIANT> {
        Ok(VARIANT::default())
    }
    fn HostRawElementProvider(&self) -> windows::core::Result<IRawElementProviderSimple> {
        // SAFETY: a plain call with the window handle the shell gave us; it only reads the handle.
        unsafe { UiaHostProviderFromHwnd(self.0) }
    }
}

/// Says things to screen readers for one window.
pub struct Announcer(IRawElementProviderSimple);

impl Announcer {
    /// For the window with this handle (`raw`, as GPUI's `HasWindowHandle` gives it).
    #[must_use]
    pub fn new(raw: isize) -> Self {
        Self(Source(HWND(raw as _)).into())
    }

    /// Has the screen reader say `text` now, dropping what it was still saying.
    pub fn say(&self, text: &str) {
        // SAFETY: the provider lives as long as `self`; both strings are owned for the call.
        let _ = unsafe {
            UiaRaiseNotificationEvent(
                &self.0,
                NotificationKind_Other,
                NotificationProcessing_ImportantMostRecent,
                &BSTR::from(text),
                &BSTR::from("pf-announce"),
            )
        };
    }
}

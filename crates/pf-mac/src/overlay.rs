//! The in-game overlay's panel. GPUI's pop-up window is already an `NSPanel` (non-activating, all Spaces, full-screen
//! auxiliary); this makes sure of that and sets what the overlay needs on top: it survives the app losing focus
//! (panels hide on deactivate by default), takes no mouse until it goes live, and floats over full-screen apps.
use objc2::MainThreadMarker;
use objc2_app_kit::{NSScreen, NSView, NSWindowCollectionBehavior};
use raw_window_handle::{RawWindowHandle, WindowHandle};

/// Styles the overlay window behind `handle`: on every Space and over full-screen apps, kept when the app is not
/// active, and click-through unless `live`. Does nothing, and says so with `false`, off the main thread, for a handle that isn't an
/// `AppKit` one, or while the view has no window yet (the caller retries).
pub fn overlay_style(handle: WindowHandle<'_>, live: bool) -> bool {
    let Some(_mtm) = MainThreadMarker::new() else {
        return false;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return false;
    };
    // SAFETY: raw-window-handle guarantees the pointer is a live NSView for as long as `handle` is borrowed; this
    // runs on the main thread.
    let view: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
    let Some(window) = view.window() else { return false };
    window.setHidesOnDeactivate(false);
    window.setIgnoresMouseEvents(!live);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    true
}

/// The main display's work area (the screen less the menu bar and Dock) in points, top-left origin: `x, y, w, h`.
pub fn work_area() -> Option<(f32, f32, f32, f32)> {
    let mtm = MainThreadMarker::new()?;
    let screen = NSScreen::screens(mtm).firstObject()?; // the first is the one with the menu bar
    let (full, vis) = (screen.frame(), screen.visibleFrame());
    #[allow(clippy::cast_possible_truncation)] // screen points fit an f32
    Some((
        (vis.origin.x - full.origin.x) as f32,
        (full.origin.y + full.size.height - (vis.origin.y + vis.size.height)) as f32,
        vis.size.width as f32,
        vis.size.height as f32,
    ))
}

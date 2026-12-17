use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSCellImagePosition, NSControlStateValueOff, NSControlStateValueOn, NSImage, NSMenu, NSMenuItem,
    NSPasteboard, NSPasteboardTypeHTML, NSSpellChecker, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio, AVMediaTypeVideo};
use objc2_core_graphics::CGPreflightScreenCaptureAccess;
use objc2_foundation::{NSAppleEventManager, NSData, NSError, NSObject, NSSize, NSString};

use crate::{Access, LoginItem, MenuRow};

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// The general pasteboard's HTML (a web page, Word or Docs selection), if it holds any: only read, never kept.
#[must_use]
pub fn clipboard_html() -> Option<String> {
    // SAFETY: a framework constant.
    let html = unsafe { NSPasteboardTypeHTML };
    NSPasteboard::generalPasteboard()
        .stringForType(html)
        .map(|s| s.to_string())
}

/// Whether the notification centre lets the app show notifications (System Settings > Notifications). Only reads the
/// settings: it never asks, and `NotAsked` is the "ask on first use" state. An unbundled copy (a build run from the
/// target folder) has no notification settings of its own: `Allowed`, as is a centre that doesn't answer in a second.
#[must_use]
pub fn notifications_access() -> Access {
    use objc2_foundation::NSBundle;
    use objc2_user_notifications::{UNAuthorizationStatus, UNNotificationSettings, UNUserNotificationCenter};
    // the centre throws without a bundle id
    let bundle = NSBundle::mainBundle();
    if bundle.bundleIdentifier().is_none() || !bundle.bundlePath().to_string().to_ascii_lowercase().ends_with(".app") {
        return Access::Allowed;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let done = block2::RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
        // SAFETY: the centre hands the block a live settings object.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let _ = tx.send(status);
    });
    UNUserNotificationCenter::currentNotificationCenter().getNotificationSettingsWithCompletionHandler(&done);
    match rx.recv_timeout(std::time::Duration::from_secs(1)) {
        Ok(UNAuthorizationStatus::Denied) => Access::Denied,
        Ok(UNAuthorizationStatus::NotDetermined) => Access::NotAsked,
        _ => Access::Allowed,
    }
}

/// Sets the Dock icon's badge; `""` clears it. Does nothing off the main thread.
pub fn set_dock_badge(label: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let label = (!label.is_empty()).then(|| NSString::from_str(label));
    NSApplication::sharedApplication(mtm)
        .dockTile()
        .setBadgeLabel(label.as_deref());
}

/// Shows the standard About panel (name, version and icon from Info.plist). Does nothing off the main thread.
pub fn show_about_panel() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(mtm).orderFrontStandardAboutPanel(None);
}

/// Unhides the app after `hide` (the window's close button, a hidden start). Does nothing off the main thread.
pub fn unhide_app() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(mtm).unhide(None);
}

/// Closes the key window the way its close button does, so the app's should-close hooks run (GPUI's
/// `remove_window` skips them). Does nothing off the main thread or with no key window.
pub fn close_key_window() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    if let Some(window) = NSApplication::sharedApplication(mtm).keyWindow() {
        window.performClose(None);
    }
}

/// Brings every window of the app in front of other apps' (Window > Bring All to Front). Does nothing off the main
/// thread.
pub fn bring_all_to_front() {
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).arrangeInFront(None);
    }
}

/// The microphone's (`camera` false) or the camera's status. Only reads it: never asks.
pub fn media_access(camera: bool) -> Access {
    // SAFETY: framework constants.
    let Some(kind) = (unsafe { if camera { AVMediaTypeVideo } else { AVMediaTypeAudio } }) else {
        return Access::NotAsked;
    };
    // SAFETY: audio and video are the two media types this accepts.
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(kind) } {
        AVAuthorizationStatus::Authorized => Access::Allowed,
        AVAuthorizationStatus::NotDetermined => Access::NotAsked,
        _ => Access::Denied,
    }
}

/// Screen and System Audio Recording: macOS answers only yes or no, so "not asked yet" reads as denied. Never asks.
pub fn screen_access() -> Access {
    if CGPreflightScreenCaptureAccess() {
        Access::Allowed
    } else {
        Access::Denied
    }
}

/// `SMAppService.mainApp` (macOS 13+), or None when the class is missing.
fn main_app() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"SMAppService")?;
    // SAFETY: a class method that returns the app's own service object.
    unsafe { msg_send![class, mainAppService] }
}

/// The login item's status.
pub fn login_item() -> LoginItem {
    let Some(app) = main_app() else {
        return LoginItem::NotFound;
    };
    // SAFETY: `status` is an NSInteger property (SMAppServiceStatus).
    let status: isize = unsafe { msg_send![&app, status] };
    match status {
        0 => LoginItem::Off,
        1 => LoginItem::On,
        2 => LoginItem::NeedsApproval,
        _ => LoginItem::NotFound,
    }
}

/// Adds the app to the user's Login Items (`register`), or removes it. Changes the user's real settings.
pub fn set_login_item(on: bool) -> Result<(), String> {
    let app = main_app().ok_or("Start with the computer needs macOS 13 or later")?;
    // SAFETY: both take an NSError out-pointer, which `_` turns into the Result.
    let done: Result<(), Retained<NSError>> = unsafe {
        if on {
            msg_send![&app, registerAndReturnError: _]
        } else {
            msg_send![&app, unregisterAndReturnError: _]
        }
    };
    done.map_err(|e| e.localizedDescription().to_string())
}

/// Whether macOS opened the app as a login item. Only right while the app finishes launching (GPUI's `run` callback).
pub fn launched_at_login() -> bool {
    const OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp"); // kAEOpenApplication
    const PROP_DATA: u32 = u32::from_be_bytes(*b"prdt"); // keyAEPropData
    const LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit"); // keyAELaunchedAsLogInItem
    let Some(event) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else {
        return false;
    };
    // SAFETY: eventID is an AEEventID (FourCharCode) property; paramDescriptorForKeyword: takes an AEKeyword and returns
    // an optional descriptor, whose enumCodeValue is an OSType. (Called by selector: the typed ones need CoreServices.)
    unsafe {
        let id: u32 = msg_send![&event, eventID];
        let param: Option<Retained<AnyObject>> = msg_send![&event, paramDescriptorForKeyword: PROP_DATA];
        id == OPEN_APPLICATION
            && param.is_some_and(|p| {
                let code: u32 = msg_send![&p, enumCodeValue];
                code == LOGIN_ITEM
            })
    }
}

/// Whether the spell checker flags `word` in the user's languages (off the main thread is fine).
pub fn is_misspelt(word: &str) -> bool {
    NSSpellChecker::sharedSpellChecker()
        .checkSpellingOfString_startingAt(&NSString::from_str(word), 0)
        .length
        != 0
}

/// The spell checker's guesses for `word` (at most 5), or `None` when it is spelt right in the user's languages.
pub fn spelling_fixes(word: &str) -> Option<Vec<String>> {
    let checker = NSSpellChecker::sharedSpellChecker();
    let s = NSString::from_str(word);
    let bad = checker.checkSpellingOfString_startingAt(&s, 0);
    if bad.length == 0 {
        return None; // {NSNotFound, 0}: nothing misspelt
    }
    let guesses = checker.guessesForWordRange_inString_language_inSpellDocumentWithTag(bad, &s, None, 0)?;
    Some(guesses.iter().take(5).map(|g| g.to_string()).collect())
}

/// Adds `word` to the user's dictionary (the menu's Learn spelling).
pub fn learn_spelling(word: &str) {
    NSSpellChecker::sharedSpellChecker().learnWord(&NSString::from_str(word));
}

/// Milliseconds since the last key or pointer input anywhere on the computer (auto idle looks past our window, as
/// today's `powerMonitor.getSystemIdleTime`).
pub fn idle_ms() -> Option<u64> {
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
    // kCGAnyInputEventType is ~0
    let s =
        CGEventSource::seconds_since_last_event_type(CGEventSourceStateID::CombinedSessionState, CGEventType(u32::MAX));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a finite, non-negative number of seconds
    (s.is_finite() && s >= 0.).then_some((s * 1000.) as u64)
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `Picker` doesn't implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PFMenuBarPicker"]
    #[ivars = Box<dyn Fn(isize)>]
    struct Picker;

    impl Picker {
        // SAFETY: an action method: takes the sender (the menu item), returns nothing.
        #[unsafe(method(picked:))]
        fn picked(&self, item: &NSMenuItem) {
            (self.ivars())(item.tag());
        }
    }
);

/// The app's icon in the menu bar (an `NSStatusItem`), with a title beside it and a menu. Removed when dropped.
pub struct MenuBarItem {
    item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    /// The rows' target: a menu item holds it weakly.
    picker: Retained<Picker>,
}

impl MenuBarItem {
    /// Adds the icon: `icon_png` (a black and clear template, drawn 16 pt high, so a 32 px PNG is sharp on Retina),
    /// `tooltip` on hover. A picked row calls `on_pick` with its tag, on the main thread, while `AppKit` runs the menu:
    /// queue the work, don't run it there. `None` off the main thread or for an unreadable PNG.
    pub fn new(icon_png: &[u8], tooltip: &str, on_pick: impl Fn(isize) + 'static) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let icon = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(icon_png))?;
        icon.setSize(NSSize::new(16., 16.));
        icon.setTemplate(true); // macOS tints it to the menu bar
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let Some(button) = item.button(mtm) else {
            NSStatusBar::systemStatusBar().removeStatusItem(&item);
            return None;
        };
        button.setImage(Some(&icon));
        button.setImagePosition(NSCellImagePosition::ImageLeft); // the title (the unread count) after it
        button.setToolTip(Some(&NSString::from_str(tooltip)));
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false); // rows are enabled as told, not by AppKit's target check
        item.setMenu(Some(&menu));
        let picker = Picker::alloc(mtm).set_ivars(Box::new(on_pick) as Box<dyn Fn(isize)>);
        // SAFETY: NSObject's plain init, on an instance whose ivars are set.
        let picker: Retained<Picker> = unsafe { msg_send![super(picker), init] };
        Some(Self { item, menu, picker })
    }

    /// The text beside the icon (the unread count); `""` for none.
    pub fn set_title(&self, title: &str) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        if let Some(button) = self.item.button(mtm) {
            button.setTitle(&NSString::from_str(title));
        }
    }

    /// Replaces the menu's rows.
    pub fn set_menu(&self, rows: &[MenuRow]) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        self.menu.removeAllItems();
        for row in rows {
            let MenuRow::Item {
                label,
                checked,
                enabled,
                tag,
            } = *row
            else {
                self.menu.addItem(&NSMenuItem::separatorItem(mtm));
                continue;
            };
            // SAFETY: `picked:` is a method `Picker` defines (above), with an action method's signature.
            let row = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(label),
                    Some(sel!(picked:)),
                    &NSString::new(),
                )
            };
            // SAFETY: the target is a `Picker`, which answers `picked:`; `self.picker` keeps it alive (a weak property).
            unsafe { row.setTarget(Some(&self.picker)) };
            row.setTag(tag);
            row.setEnabled(enabled);
            row.setState(if checked {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
            self.menu.addItem(&row);
        }
    }
}

impl Drop for MenuBarItem {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Queries only: no prompt, no change. The real register and unregister are a hands-on check (#959).
    #[test]
    fn reads_statuses_without_asking() {
        let _ = (media_access(false), media_access(true), screen_access());
        let _ = login_item();
        assert!(!launched_at_login()); // a test isn't a login item
        assert!(idle_ms().is_some(), "the computer gives an idle time");
        set_dock_badge("1"); // off the main thread: does nothing
        set_dock_badge("");
        close_key_window();
    }

    #[test]
    fn a_word_spelt_right_has_no_fixes() {
        assert_eq!(spelling_fixes("the"), None);
        assert!(!is_misspelt("the") && is_misspelt("zzqxwvk"));
    }

    #[test]
    fn an_unbundled_run_has_no_notification_settings_and_is_never_asked() {
        // the test binary has no bundle id: answered at once, never touching the notification centre
        assert_eq!(notifications_access(), Access::Allowed);
    }
}

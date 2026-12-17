//! The OS's side of notifications: a desktop notification whose click comes back to the UI (`WinRT` toasts on Windows,
//! the notification centre on macOS), and the message sound's output.
use pf_core::{SoundKind, Toast};
use tokio::sync::mpsc::UnboundedSender;

/// Shows desktop notifications; a click sends its toast back on `clicks`.
pub struct Toaster {
    clicks: UnboundedSender<Toast>,
}

impl Toaster {
    /// Registers the app for notifications (Windows) and sends clicks to `clicks`.
    #[must_use]
    pub fn new(clicks: UnboundedSender<Toast>) -> Self {
        #[cfg(windows)]
        win::register();
        Self { clicks }
    }

    /// Shows `t`; its click comes back on `clicks`.
    pub fn show(&self, t: &Toast) {
        tracing::info!("notification: {} ({})", t.title, t.tag);
        let (clicks, back) = (self.clicks.clone(), t.clone());
        // the UI may be gone at quit: nothing to open then
        let on_click = move || drop(clicks.send(back.clone()));
        #[cfg(windows)]
        win::show(&t.title, &t.body, t.silent, on_click);
        #[cfg(target_os = "macos")]
        mac::show(t.title.clone(), t.body.clone(), t.silent, on_click);
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = on_click;
    }
}

/// Plays the message sound.
pub trait SoundOut {
    /// Plays `kind` once.
    fn play(&self, kind: SoundKind);
}

/// shortcut: pf-desktop has no audio output yet (devices are the engine's, crates/pf-engine), so the sound's choice,
/// switch and 1/s limit work but nothing plays; give this trait a real output when the engine offers one.
pub struct NoSound;

impl SoundOut for NoSound {
    fn play(&self, kind: SoundKind) {
        tracing::info!("message sound ({}): no audio output yet", kind.key());
    }
}

#[cfg(windows)]
mod win {
    use tauri_winrt_notification::{Sound, Toast};

    use crate::{APP_ID, APP_NAME};

    /// An unpackaged app's toasts show under an `AppUserModelID` registered with a display name.
    pub fn register() {
        let key = format!(r"Software\Classes\AppUserModelId\{APP_ID}");
        if let Err(e) = windows_registry::CURRENT_USER
            .create(key)
            .and_then(|k| k.set_string("DisplayName", APP_NAME))
        {
            tracing::warn!("registering for notifications: {e}");
        }
    }

    pub fn show(title: &str, body: &str, silent: bool, on_click: impl Fn() + Send + 'static) {
        let mut t = Toast::new(APP_ID).title(title).text1(body).on_activated(move |_| {
            on_click();
            Ok(())
        });
        if silent {
            t = t.sound(None);
        } else {
            t = t.sound(Some(Sound::Default));
        }
        if let Err(e) = t.show() {
            tracing::warn!("a notification: {e}");
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use mac_notification_sys::{Notification, NotificationResponse, get_bundle_identifier_or_default, set_application};

    /// Waits for its click on a thread of its own (the call blocks until then).
    pub fn show(title: String, body: String, silent: bool, on_click: impl Fn() + Send + 'static) {
        std::thread::spawn(move || {
            // only the first call sets it; later ones say it's set already
            let _ = set_application(&get_bundle_identifier_or_default(crate::APP_NAME));
            let mut n = Notification::new();
            n.title(&title).message(&body).wait_for_click(true);
            if !silent {
                n.default_sound();
            }
            match n.send() {
                Ok(NotificationResponse::Click) => on_click(),
                Ok(_) => {}
                Err(e) => tracing::warn!("a notification: {e}"),
            }
        });
    }
}

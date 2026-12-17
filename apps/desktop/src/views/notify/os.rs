//! The OS's side of desktop notifications: one shown in the notification centre whose click comes back to the UI.
//! Mac: mac-notification-sys (MIT or Apache-2.0; the legacy centre, which works for an unbundled binary too).
//! shortcut: Windows shows none yet (its toasts need the app's `AppUserModelID` registered); add them with the Windows
//! notification work (a "windows" issue).
use tokio::sync::mpsc::UnboundedSender;

/// Shows `title` and `body`, silently (the message sound is ours); a click sends `back` on `clicks`.
pub fn show<T: Send + 'static>(title: &str, body: &str, clicks: &UnboundedSender<T>, back: T) {
    tracing::info!("notification: {title}");
    #[cfg(target_os = "macos")]
    {
        let (title, body, clicks) = (title.to_owned(), body.to_owned(), clicks.clone());
        // shortcut: waiting for the click holds a thread until the notification is dismissed; fine at a few an hour,
        // move to the UNUserNotificationCenter delegate once Next is always bundled
        std::thread::spawn(move || {
            // only the first call sets it; later ones say so, which is fine
            // our id, set once: looking it up runs an AppleScript, which belongs on the main thread
            static APP: std::sync::Once = std::sync::Once::new();
            APP.call_once(|| drop(mac_notification_sys::set_application(crate::APP_ID)));
            let mut n = mac_notification_sys::Notification::new();
            n.title(&title).message(&body).wait_for_click(true);
            match n.send() {
                // the UI may be gone at quit: nothing to open then
                Ok(mac_notification_sys::NotificationResponse::Click) => drop(clicks.send(back)),
                Ok(_) => {}
                Err(e) => tracing::warn!("a notification: {e}"),
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (body, clicks, back);
}

//! Windows toast notifications (#1082): a notification whose click comes back to the UI (the same rule as the Mac's:
//! a click opens the chat or the song). `WinRT`'s toast API; an unpackaged app needs its `AppUserModelID` named under
//! HKCU once (`autostart::toast_name`), which the uninstaller removes. This is the `windows` crate's safe projection,
//! so the file needs no `unsafe` but the thread's COM start.
//!
//! Not done (#1153): a click after the app quit starts nothing. That needs a registered COM activator (a CLSID under the
//! AUMID plus a `LocalServer32` entry and `ToastActivatorCLSID` on a Start-menu shortcut), the installer's job; the
//! toast just goes to the Action Center and does nothing until the app is opened.
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, Once, OnceLock};

use tokio::sync::mpsc::UnboundedSender;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{HSTRING, IInspectable};

/// Toasts shown but not yet dismissed: dropping one would drop its click handler.
static LIVE: Mutex<Vec<ToastNotification>> = Mutex::new(Vec::new());

/// The toast's XML: a title, a body, silent (the message sound is ours).
fn xml(title: &str, body: &str) -> String {
    format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual><audio silent=\"true\"/></toast>",
        escape(title),
        escape(body)
    )
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

type Job = Box<dyn FnOnce() + Send>;

/// `Show` pumps window messages, so called on the UI thread it re-entered GPUI mid-update ("`RefCell` already
/// borrowed"): toasts are made and shown on this one worker thread instead, in a multithreaded apartment.
#[allow(unsafe_code)] // one COM start call
fn worker() -> &'static Sender<Job> {
    static TX: OnceLock<Sender<Job>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("toasts".into())
            .spawn(move || {
                // SAFETY: first thing on this thread, which holds no COM objects yet.
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                while let Ok(job) = rx.recv() {
                    job();
                }
            })
            .ok(); // no thread: every `show` then logs that it is gone
        tx
    })
}

/// Shows `title` and `body`; a click sends `back` on `clicks`.
pub fn show<T: Send + 'static>(title: &str, body: &str, clicks: &UnboundedSender<T>, back: T) {
    let (title, body, clicks) = (title.to_owned(), body.to_owned(), clicks.clone());
    let job: Job = Box::new(move || show_now(&title, &body, &clicks, back));
    if worker().send(job).is_err() {
        tracing::warn!("a notification: the toast thread is gone");
    }
}

/// The app's toast name is in the registry (once).
fn named() {
    static NAMED: Once = Once::new();
    NAMED.call_once(|| crate::autostart::toast_name(true));
}

fn show_now<T: Send + 'static>(title: &str, body: &str, clicks: &UnboundedSender<T>, back: T) {
    named();
    let clicks = clicks.clone();
    let back = Mutex::new(Some(back));
    let made = (|| -> windows::core::Result<()> {
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml(title, body)))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, _| {
                // the UI may be gone at quit: nothing to open then
                if let Some(b) = back.lock().ok().and_then(|mut b| b.take()) {
                    let _ = clicks.send(b);
                }
                Ok(())
            },
        ))?;
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(crate::APP_ID))?;
        notifier.Show(&toast)?;
        let mut live = LIVE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        live.push(toast);
        if live.len() > 16 {
            live.remove(0);
        }
        Ok(())
    })();
    if let Err(e) = made {
        tracing::warn!("a notification: {e}");
    }
}

/// Whether Windows has toasts off for the app (Settings > System > Notifications, a group policy, the manifest): read only,
/// on the toast thread (a `WinRT` call needs its apartment), waiting at most a second. Not blocked when no answer comes.
pub fn blocked() -> bool {
    let (tx, rx) = channel();
    let job: Job = Box::new(move || {
        named();
        let setting = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(crate::APP_ID))
            .and_then(|n| n.Setting());
        let _ = tx.send(setting.is_ok_and(|s| s != NotificationSetting::Enabled));
    });
    worker().send(job).is_ok() && rx.recv_timeout(std::time::Duration::from_secs(1)).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_xml_escapes_what_a_friend_typed() {
        let x = xml("A & B <i>", "say \"hi\" it's");
        assert!(x.contains("<text>A &amp; B &lt;i&gt;</text>"));
        assert!(x.contains("say &quot;hi&quot; it&apos;s"));
        assert!(x.ends_with("<audio silent=\"true\"/></toast>"));
    }
}

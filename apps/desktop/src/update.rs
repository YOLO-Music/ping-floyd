//! The app's update state, its contract with the updater, and the one box that shows it (#960). The join screen and the
//! room view (Settings › App once that screen exists) all draw `UpdateBox` from the shell's single `UpdateState`, so none
//! of them can lose the progress or the Restart button.
use std::sync::{Arc, Mutex};

pub mod velopack;

use crate::widgets::a11y::focus_ring;
use crate::widgets::button::{ghost, go};
use crate::widgets::tokens as t;
use gpui::{
    App, InteractiveElement, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, rgb, rgba,
};

/// Where an update is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateState {
    /// Nothing asked yet.
    #[default]
    Idle,
    /// Asking the feed.
    Checking,
    /// The newest version is installed.
    UpToDate,
    /// Downloading a newer version.
    Downloading {
        /// 0 to 100.
        percent: u8,
    },
    /// Downloaded; restarting installs it.
    Ready {
        /// The version that will be installed.
        version: String,
    },
    /// The check or download failed.
    Failed {
        /// What went wrong, in words for the user.
        reason: String,
        /// The release page to download from by hand, when this copy can't update itself. The updater builds it
        /// from our repo and the release's version, never from the feed's text.
        download: Option<String>,
    },
}

/// What the app asks of the update flow: `velopack::VelopackUpdater`, or `FakeUpdater` for tests and `--fake-update`.
pub trait Updater: Send + 'static {
    /// Checks the feed; also starts the download when a newer version is found.
    fn check(&self);
    /// Installs the downloaded update and restarts.
    fn restart_to_update(&self);
    /// The installed version. None for a fake or a dev build.
    fn version(&self) -> Option<String> {
        None
    }
    /// Calls `on_change` with every new state (from any thread).
    fn subscribe(&self, on_change: Box<dyn Fn(UpdateState) + Send>);
    /// After an update: the version now running and its notes, once (the What's new pill). None for a fake or dev build.
    fn whats_new(&self, _settings: &std::path::Path) -> Option<velopack::WhatsNew> {
        None
    }
    /// The pill was dismissed: stay quiet until the next update.
    fn mark_seen(&self, _settings: &std::path::Path) {}
}

type Subscribers = Arc<Mutex<Vec<Box<dyn Fn(UpdateState) + Send>>>>;

/// An updater that does nothing but report: tests and `--fake-update` drive its state by hand.
#[derive(Clone, Default)]
pub struct FakeUpdater {
    initial: Option<UpdateState>,
    subscribers: Subscribers,
    calls: Arc<Mutex<Vec<&'static str>>>,
}

impl FakeUpdater {
    /// A fake that reports `state` to each new subscriber (the `--fake-update` flag).
    #[must_use]
    pub fn starting_in(state: UpdateState) -> Self {
        Self {
            initial: Some(state),
            ..Self::default()
        }
    }

    /// The state a `--fake-update` word names.
    #[must_use]
    pub fn parse(word: &str) -> Option<UpdateState> {
        Some(match word {
            "idle" => UpdateState::Idle,
            "checking" => UpdateState::Checking,
            "uptodate" => UpdateState::UpToDate,
            "downloading" => UpdateState::Downloading { percent: 42 },
            "ready" => UpdateState::Ready {
                version: "9.9.9".into(),
            },
            "failed" => UpdateState::Failed {
                reason: "offline".into(),
                download: None,
            },
            "cantupdate" => UpdateState::Failed {
                reason: "Move Ping Floyd Next to your Applications folder to update it in the app.".into(),
                download: Some("https://github.com/YOLO-Music/ping-floyd/releases".into()),
            },
            _ => return None,
        })
    }

    /// Moves to `state`, telling every subscriber.
    pub fn set(&self, state: &UpdateState) {
        if let Ok(subs) = self.subscribers.lock() {
            for f in subs.iter() {
                f(state.clone());
            }
        }
    }

    /// The calls made so far (`"check"`, `"restart"`).
    #[must_use]
    pub fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().map_or_else(|_| Vec::new(), |c| c.clone())
    }

    fn record(&self, call: &'static str) {
        if let Ok(mut c) = self.calls.lock() {
            c.push(call);
        }
    }
}

impl Updater for FakeUpdater {
    fn check(&self) {
        self.record("check");
        self.set(&UpdateState::Checking);
    }

    fn restart_to_update(&self) {
        self.record("restart");
    }

    fn subscribe(&self, on_change: Box<dyn Fn(UpdateState) + Send>) {
        if let Some(s) = &self.initial {
            on_change(s.clone());
        }
        if let Ok(mut s) = self.subscribers.lock() {
            s.push(on_change);
        }
    }
}

/// What the box says and which button it offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateBox {
    /// The status line.
    pub text: String,
    /// The button's label, if any.
    pub button: Option<&'static str>,
    /// The release page, for a copy that can't update itself.
    pub link: Option<String>,
}

impl UpdateBox {
    /// The box for a state (the same for every place that shows it).
    #[must_use]
    pub fn of(state: &UpdateState) -> Self {
        let (text, button) = match state {
            UpdateState::Idle => (String::new(), Some("Check for updates")),
            UpdateState::Checking => ("Checking for updates…".to_string(), None),
            UpdateState::UpToDate => ("You're up to date.".to_string(), Some("Check for updates")),
            UpdateState::Downloading { percent } => (format!("Downloading the update… {percent}%"), None),
            UpdateState::Ready { version } => (format!("Version {version} is ready."), Some("Restart to update")),
            UpdateState::Failed { reason, .. } => (format!("Couldn't update: {reason}"), Some("Check for updates")),
        };
        let link = match state {
            UpdateState::Failed { download, .. } => download.clone(),
            _ => None,
        };
        Self { text, button, link }
    }
}

/// Draws the box; `on_press` runs the button (Check for updates, or Restart to update).
pub fn update_box(state: &UpdateState, on_press: impl Fn(&mut Window, &mut App) + 'static) -> gpui::Div {
    let b = UpdateBox::of(state);
    let mut col = div().max_w_full().flex().flex_col().gap_1();
    if !b.text.is_empty() {
        col = col.child(
            div()
                .id("update-status")
                .debug_selector(|| "update-status".into())
                .max_w_full() // a long reason wraps in its card
                .role(Role::Status)
                .aria_label(b.text.clone())
                .child(SharedString::from(b.text)),
        );
    }
    if let Some(label) = b.button {
        col = col.child(
            // the main action only once there is one to install
            if matches!(state, UpdateState::Ready { .. }) {
                go("update-button", label).w_full()
            } else {
                // today's `.check-update`: a small outlined pill
                ghost("update-button", label)
                    .py(t::u(2.))
                    .px(t::u(10.))
                    .border_1()
                    .border_color(rgba(crate::palette::pal().line_2))
                    .rounded_full()
                    .text_size(t::FS_XS)
                    .text_color(rgb(crate::palette::pal().text_2))
            }
            .text_center()
            .on_click(move |_, w, cx| on_press(w, cx)),
        );
    }
    if let Some(url) = b.link {
        col = col.child(
            div()
                .id("update-download")
                .role(Role::Link)
                .aria_label("Download from the release page")
                .focusable()
                .tab_stop(true)
                .map(focus_ring)
                .self_center()
                .cursor_pointer()
                .underline()
                .text_color(rgb(crate::palette::pal().accent))
                .on_click(move |_, _, cx| crate::platform::open_url(&url, cx))
                .child("Download from the release page"),
        );
    }
    col
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn states() -> Vec<UpdateState> {
        vec![
            UpdateState::Idle,
            UpdateState::Checking,
            UpdateState::UpToDate,
            UpdateState::Downloading { percent: 42 },
            UpdateState::Ready {
                version: "1.2.3".into(),
            },
            UpdateState::Failed {
                reason: "offline".into(),
                download: None,
            },
        ]
    }

    #[test]
    fn every_state_has_its_words_and_button() {
        let b: Vec<_> = states().iter().map(UpdateBox::of).collect();
        let buttons: Vec<_> = b.iter().map(|x| x.button).collect();
        assert_eq!(
            buttons,
            [
                Some("Check for updates"),
                None,
                Some("Check for updates"),
                None,
                Some("Restart to update"),
                Some("Check for updates")
            ]
        );
        assert_eq!(b[3].text, "Downloading the update… 42%");
        assert_eq!(b[4].text, "Version 1.2.3 is ready.");
        assert_eq!(b[5].text, "Couldn't update: offline");
        assert_eq!(b[5].link, None);
        let page = "https://github.com/YOLO-Music/ping-floyd/releases";
        let cant = UpdateState::Failed {
            reason: "this copy can't update itself".into(),
            download: Some(page.into()),
        };
        assert_eq!(UpdateBox::of(&cant).link.as_deref(), Some(page));
    }

    #[test]
    fn the_fake_reports_to_subscribers_and_records_calls() {
        let fake = FakeUpdater::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        fake.subscribe(Box::new(move |st| s.lock().unwrap().push(st)));
        fake.check();
        fake.set(&UpdateState::Downloading { percent: 7 });
        fake.restart_to_update();
        assert_eq!(
            *seen.lock().unwrap(),
            [UpdateState::Checking, UpdateState::Downloading { percent: 7 }]
        );
        assert_eq!(fake.calls(), ["check", "restart"]);
    }
}

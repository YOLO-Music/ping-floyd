//! The admins' "running out of space" banner (#644), in the jam room and Room settings: one view, so a Dismiss in
//! either hides both. Dismissed is kept per room on this device, for good.
use gpui::{
    Context, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div,
};
use pf_core::{Command, Storage};
use pf_proto::DriveReq;
use tokio::sync::mpsc::UnboundedSender;

use crate::mixer::FileStorage;
use crate::widgets::{banner::banner, button};

pub struct SpaceBanner {
    store: FileStorage,
    commands: UnboundedSender<Command>,
    /// This room's key in `store`, while an admin of a room low on space is in it.
    warn: Option<String>,
}

impl SpaceBanner {
    pub(crate) fn new(store: FileStorage, commands: UnboundedSender<Command>) -> Self {
        Self {
            store,
            commands,
            warn: None,
        }
    }

    pub(crate) fn set(&mut self, room: Option<&str>, warn: bool, cx: &mut Context<Self>) {
        let key = room.filter(|_| warn).map(|r| format!("space-dismissed:{r}"));
        if key != self.warn {
            self.warn = key;
            cx.notify();
        }
    }
}

impl SpaceBanner {
    /// The key a Dismiss writes, while the banner is up.
    fn shown(&self) -> Option<String> {
        self.warn.clone().filter(|k| self.store.get(k).is_none())
    }
}

impl Render for SpaceBanner {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(key) = self.shown() else {
            return div().absolute(); // no gap in the column it sits in
        };
        div().child(
            banner(
                "space-banner",
                "This room is running out of space. Link your Google Drive for up to 10 GB more.",
            )
            .child(
                button::button("space-link", "Link Google Drive").on_click(cx.listener(|s, _, _, _| {
                    let _ = s.commands.send(Command::Drive(DriveReq::Link));
                })),
            )
            .child(
                button::quiet("space-dismiss", "Dismiss").on_click(cx.listener(move |s, _, _, cx| {
                    s.store.set(&key, "1");
                    cx.notify();
                })),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use super::*;

    #[gpui::test]
    fn dismissed_stays_dismissed_for_that_room(cx: &mut TestAppContext) {
        let path = std::env::temp_dir().join(format!("pf-space-{}.json", std::process::id()));
        let store = FileStorage::open(path);
        let (commands, _sent) = tokio::sync::mpsc::unbounded_channel();
        let banner = cx.new(|_| SpaceBanner::new(store.clone(), commands));
        banner.update(cx, |b, cx| {
            b.set(Some("ws://a"), true, cx);
            let key = b.shown().unwrap_or_default();
            assert_eq!(key, "space-dismissed:ws://a");
            b.store.set(&key, "1"); // what Dismiss writes
            assert_eq!(b.shown(), None);
            b.set(Some("ws://a"), false, cx);
            b.set(Some("ws://a"), true, cx);
            assert_eq!(
                b.shown(),
                None,
                "still dismissed after the room empties and fills again"
            );
            b.set(Some("ws://b"), true, cx);
            assert!(b.shown().is_some(), "another room warns");
        });
    }
}

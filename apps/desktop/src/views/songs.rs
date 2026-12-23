//! The sidebar's songs (#631): each with its Chat and Jam voice under it. What starts expanded, the counts and who is
//! in voice are pf-core's (`jam::tree`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use gpui::prelude::*;
use gpui::{Context, FocusHandle, Focusable as _, KeyDownEvent, Role, SharedString, Window, div, px, rgb};
use pf_core::Command;
use pf_core::jam::tree::{self, Row, SongNode, Step};

use super::call_view::voice_people;
use super::frame::badge;
use super::people::now_ms;
use super::{Shell, pal};
use crate::widgets::Motion as _;
use crate::widgets::a11y::focus_ring;
use crate::widgets::icon;

const FOLDS: &str = "jam-tree.json";

pub(super) struct SongUi {
    /// The tree is one Tab stop; the arrows move inside it.
    focus: FocusHandle,
    /// The cursor's row, by its song and kind: songs above it come, go and open.
    cursor: Option<(String, Row)>,
    /// The songs you opened or closed yourself, kept on this device.
    fold: BTreeMap<String, bool>,
}

impl SongUi {
    pub fn new(settings: &Path, cx: &mut Context<Shell>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            cursor: None,
            fold: crate::rooms::read_json(&settings.join(FOLDS)),
        }
    }
}

impl Shell {
    fn song_tree(&self) -> Vec<SongNode> {
        let jam = self.jam_vm.borrow();
        let url = self.here_url().unwrap_or_default();
        let muted: BTreeSet<String> = (self.chat.songs.iter())
            .filter(|c| (self.notify_ui.core.muted(&url, Some(&c.name), now_ms())).is_some())
            .map(|c| c.name.clone())
            .collect();
        tree::song_tree(
            &jam.songs,
            jam.open.as_ref().map(|o| o.id.as_str()),
            self.people.members.iter().map(|p| (&p.id, &p.voice)),
            self.people.members.iter().find(|p| p.is_me).map(|p| &p.id),
            &self.chat.songs,
            &muted,
            &self.song_ui.fold,
        )
    }

    /// What the voice panel calls where we are: a song's jam voice by its name.
    pub(super) fn voice_name(&self, channel: &str) -> String {
        let songs = self.voice_songs();
        let jam = songs.borrow();
        let song = channel.strip_prefix("jam:");
        match jam.songs.iter().find(|s| song == Some(s.id.as_str())) {
            Some(s) => format!("♪ {}", s.name),
            None => pf_core::people::voice_title(channel),
        }
    }

    fn fold_song(&mut self, id: String, open: bool, cx: &mut Context<Self>) {
        self.song_ui.fold.insert(id, open);
        let saved = serde_json::to_vec(&self.song_ui.fold)
            .map_err(std::io::Error::other)
            .and_then(|b| crate::rooms::write_atomic(&self.settings.join(FOLDS), &b));
        if let Err(e) = saved {
            tracing::warn!("keeping the open songs: {e}");
        }
        cx.notify();
    }

    /// Opens a song from the sidebar, with its chat beside it when asked.
    fn go_to_song(&mut self, id: &str, chat: bool, window: &mut Window, cx: &mut Context<Self>) {
        let may = self.jam.update(cx, |j, cx| j.may_open(id, cx));
        if !may {
            self.front_jam_window(cx);
            return;
        }
        let out = self.open_song(id, cx);
        let jam = self.jam.clone();
        if let Some(h) = self.jam_window.filter(|_| out) {
            if chat {
                // a window that went meanwhile has no chat to show
                h.update(cx, |_, w, cx| jam.update(cx, |j, cx| j.show_chat(id, w, cx)))
                    .ok();
            }
        } else if chat {
            jam.update(cx, |j, cx| j.show_chat(id, window, cx));
        } else {
            window.focus(&jam.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn jam_voice(&mut self, id: &str, cx: &mut Context<Self>) {
        // what was asked for, not the roster, which trails a click (as the jam room's button)
        if self.me_in_voice().is_some_and(|v| v.strip_prefix("jam:") == Some(id)) {
            self.send_command(Command::LeaveJamVoice);
        } else {
            // joining from here leaves the middle column as it is
            self.voice_ui.show_chat = true;
            // macOS turned the mic off for us: friends would hear silence, so say where to allow it (#1031)
            if crate::platform::permission(crate::platform::Permission::Mic) == crate::platform::Access::Denied {
                self.notice = Some(crate::platform::how_to_allow(crate::platform::Permission::Mic));
            }
            self.send_command(Command::SetVoice(Some(format!("jam:{id}"))));
        }
        cx.notify();
    }

    fn cursor_at(&self, tree: &[SongNode]) -> usize {
        (self.song_ui.cursor.as_ref()).map_or(0, |(id, kind)| tree::find(tree, id, *kind))
    }

    /// A click, or Enter, on a row.
    fn press_song_row(&mut self, id: &str, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(song) = self.song_tree().into_iter().find(|s| s.id == id) else {
            return;
        };
        self.song_ui.cursor = Some((song.id.clone(), row));
        match row {
            Row::Song(_) => self.go_to_song(&song.id, false, window, cx),
            Row::Chat(_) => self.go_to_song(&song.id, true, window, cx),
            Row::Voice(_) => self.jam_voice(&song.id, cx),
        }
    }

    fn song_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        // a friend's row inside the tree takes its own keys
        if e.keystroke.modifiers.modified() || !self.song_ui.focus.is_focused(window) {
            return;
        }
        let tree = self.song_tree();
        let rows = tree::rows(&tree);
        let at = self.cursor_at(&tree);
        let on = |at: usize| {
            let row = *rows.get(at)?;
            let (Row::Song(i) | Row::Chat(i) | Row::Voice(i)) = row;
            Some((tree.get(i)?.id.clone(), row))
        };
        if key == "enter" || key == "space" {
            let Some((id, row)) = on(at) else { return };
            self.press_song_row(&id, row, window, cx);
        } else {
            match tree::key(&tree, at, key) {
                Some(Step::To(to)) => self.song_ui.cursor = on(to),
                Some(Step::Fold(id, open)) => self.fold_song(id, open, cx),
                None => return,
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The song on the screen: its row is the picked one, not "Back to chat".
    pub(super) fn open_song_shown(&self, cx: &gpui::App) -> Option<String> {
        if self.pane != super::Pane::Jam || self.jam_window.is_some() {
            return None;
        }
        self.jam.read(cx).song_label().map(|(id, _)| id)
    }

    /// The songs under the Jam room row.
    pub(super) fn render_songs(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let tree = self.song_tree();
        if tree.is_empty() {
            return None;
        }
        let rows = tree::rows(&tree);
        let cursor = self.cursor_at(&tree);
        let focused = self.song_ui.focus.is_focused(window);
        let mut out = focus_ring(div().id("songs"))
            .track_focus(&self.song_ui.focus)
            .flex()
            .flex_col()
            .gap(gpui::rems(2. / 16.))
            .on_key_down(cx.listener(Self::song_key));
        let mut list = Vec::new();
        let open = self.open_song_shown(cx);
        for (at, row) in rows.iter().enumerate() {
            let (Row::Song(i) | Row::Chat(i) | Row::Voice(i)) = *row;
            let Some(song) = tree.get(i) else { continue };
            // the focus stays on the tree: the cursor's row is what a screen reader is told of
            let (id, row) = (song.id.clone(), *row);
            let picked = matches!(row, Row::Song(_)) && open.as_ref() == Some(&song.id);
            let about =
                (self.jam_vm.borrow().songs.iter().find(|s| s.id == id)).map(|s| (s.tracks, s.bpm, s.by.clone()));
            let (tracks, bpm, by) = about.unwrap_or_default();
            let about = (matches!(row, Row::Song(_))).then(|| {
                let s = if tracks == 1 { "" } else { "s" };
                format!("{bpm} BPM · {tracks} track{s} · by {by}")
            });
            let el = (Self::song_row(row, song, tracks, cx))
                .when_some(about, |d, t| d.tooltip(crate::widgets::tooltip::tip(t)))
                .when(picked, |d| d.bg(rgb(pal().row)))
                .on_click(cx.listener(move |s, _, w, cx| s.press_song_row(&id, row, w, cx)))
                .aria_selected(cursor == at)
                .when(cursor == at, gpui::StatefulInteractiveElement::aria_active_descendant)
                .when(cursor == at && focused, |d| d.bg(rgb(pal().row)));
            list.push(el.into_any_element());
            if matches!(row, Row::Voice(_)) && !song.voice.is_empty() {
                // the same people rows as a voice channel's
                let channel = format!("jam:{}", song.id);
                let on = Self::on_action(cx);
                for c in super::call_model::voice_list(&[channel], &self.people, self.view_feed()) {
                    let people = voice_people(&c, &self.live_rows(), &on).into_iter();
                    list.push(div().pl(gpui::rems(1.)).children(people).into_any_element());
                }
            }
        }
        out = out.children(list);
        Some(div().child(out.role(Role::Tree).aria_label("Songs")))
    }

    #[allow(clippy::too_many_lines)] // one row's three looks
    fn song_row(row: Row, song: &SongNode, tracks: u32, cx: &mut Context<Self>) -> crate::widgets::motion::Eased {
        let p = pal();
        let count = song.voice.len();
        // what the row says, and whether it looks new
        let (kind, mut label, bright) = match row {
            Row::Song(_) => ("song", song.name.clone(), song.news || song.unread),
            Row::Chat(_) => ("song-chat", format!("{} chat", song.name), song.unread),
            Row::Voice(_) if song.here => ("song-voice", format!("Leave {} jam voice", song.name), false),
            Row::Voice(_) => ("song-voice", format!("Join {} jam voice", song.name), false),
        };
        // a closed song says for its chat and voice
        let closed = matches!(row, Row::Song(_)) && !song.expanded;
        let mentions = if closed || matches!(row, Row::Chat(_)) {
            song.mentions
        } else {
            0
        };
        if mentions > 0 {
            let _ = write!(label, ", {mentions} mentioning you");
        } else if bright {
            label.push_str(", unread");
        }
        if closed && count > 0 {
            let _ = write!(label, ", {count} in jam voice");
        }
        let el = div()
            .id(SharedString::from(format!("{kind}-{}", song.id)))
            .debug_selector(|| format!("{kind}-{}", song.id))
            .role(Role::TreeItem)
            .aria_label(SharedString::from(label))
            .when(matches!(row, Row::Song(_)), |d| d.aria_expanded(song.expanded))
            .relative()
            .flex()
            .items_center()
            .gap(gpui::rems(6. / 16.))
            .px_2()
            .py(gpui::rems(6. / 16.))
            .rounded(gpui::rems(6. / 16.))
            .cursor_pointer()
            .text_color(rgb(if bright {
                p.hi_line
            } else if song.here && kind == "song-voice" {
                p.text
            } else {
                p.muted
            }))
            .when(bright, |d| {
                d.font_weight(gpui::FontWeight::BOLD).child(
                    div()
                        .absolute()
                        .left(gpui::rems(-8. / 16.))
                        .top(gpui::rems(10. / 16.))
                        .w(gpui::rems(4. / 16.))
                        .h(gpui::rems(8. / 16.))
                        .rounded_r(gpui::rems(4. / 16.))
                        .bg(rgb(p.hi_line)),
                )
            });
        let name = |text: String| div().flex_1().min_w(px(0.)).truncate().child(text);
        let el = match row {
            // today's columns: `♫` where a channel's icon is, its name under theirs, the track count at the right edge;
            // the fold chevron (ours) sits beside the count
            Row::Song(_) => el
                .child(
                    div()
                        .flex_none()
                        .w(gpui::rems(18. / 16.))
                        .flex()
                        .justify_center()
                        .child("♫"),
                )
                .child(name(song.name.clone()))
                .children(rec_pill(&song.id, &song.recording))
                .when(closed && count > 0, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(gpui::rems(2. / 16.))
                            .text_size(gpui::rems(12. / 16.))
                            .text_color(rgb(p.positive))
                            .child(icon("volume-2", 14., rgb(p.positive)))
                            .child(count.to_string()),
                    )
                }),
            Row::Chat(_) => el
                .pl(gpui::rems(32. / 16.))
                .child(icon("message-square", 16., rgb(p.muted)))
                .child(name("Chat".into())),
            Row::Voice(_) => el
                .pl(gpui::rems(32. / 16.))
                .child(icon("volume-2", 16., rgb(if song.here { p.positive } else { p.muted })))
                .child(name("Jam voice".into())),
        };
        let fold = matches!(row, Row::Song(_)).then(|| {
            let (id, open) = (song.id.clone(), !song.expanded);
            div()
                .id(SharedString::from(format!("fold-{}", song.id)))
                .debug_selector(|| format!("fold-{}", song.id))
                .flex_none()
                .rounded(gpui::rems(4. / 16.))
                .hover(|s| s.bg(rgb(pal().deep)))
                .child(icon(
                    if song.expanded { "chevron-down" } else { "chevron-right" },
                    16.,
                    rgb(p.muted),
                ))
                .on_click(cx.listener(move |s, _, _, cx| {
                    cx.stop_propagation();
                    s.fold_song(id.clone(), open, cx);
                }))
        });
        let song_row = fold.is_some();
        el.when(mentions > 0, |d| d.child(badge(mentions)))
            .children(fold)
            // today's phone rows (`.jams-tab .channel`): 44 px, and the count in words (`.jam-count-long`)
            .when(crate::views::frame::touch(), |d| {
                d.min_h(gpui::rems(44. / 16.))
                    .when(song_row, |d| d.text_size(gpui::rems(1.)))
            })
            // today's `.jam-count`: how many tracks it has
            .when(song_row && crate::views::frame::touch(), |d| {
                let many = if tracks == 1 { "" } else { "s" };
                let words = div()
                    .flex_none()
                    .text_size(gpui::rems(11. / 16.))
                    .text_color(rgb(p.muted));
                d.child(words.child(format!("{tracks} track{many}")))
            })
            .when(song_row && !crate::views::frame::touch(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(gpui::rems(6. / 16.))
                        .rounded(gpui::rems(8. / 16.))
                        .bg(rgb(p.deep))
                        .text_size(gpui::rems(11. / 16.))
                        .text_color(rgb(p.muted))
                        .child(tracks.to_string()),
                )
            })
            .hover_ease(|s| s.bg(rgb(pal().raised)))
    }
}

/// Today's `.jam-rec-dot`: who is recording in the song, on its tooltip.
fn rec_pill(song: &str, here: &[String]) -> Option<gpui::Stateful<gpui::Div>> {
    let are = if here.len() > 1 || here.first().is_some_and(|n| n == "You") {
        "are"
    } else {
        "is"
    };
    let who = format!("{} {are} recording", here.join(" and "));
    (!here.is_empty()).then(|| {
        div()
            .id(SharedString::from(format!("rec-{song}")))
            .aria_label(SharedString::from(who.clone()))
            .flex_none()
            .px(gpui::rems(5. / 16.))
            .rounded(gpui::rems(4. / 16.))
            .bg(rgb(pal().red))
            .text_color(rgb(pal().on_accent))
            .text_size(gpui::rems(11. / 16.))
            .line_height(gpui::rems(1.))
            .font_weight(gpui::FontWeight::BOLD)
            .tooltip(crate::widgets::tooltip::tip(who))
            .child("REC")
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;

    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use pf_core::jam::state::JamCmd;
    use pf_core::jam::storage::Meter;
    use pf_core::jam::vm::{JamVm, SongRowVm, SongVm};

    use super::super::harness::{Harness, shell};
    use super::*;

    fn songs(open: Option<bool>) -> JamVm {
        JamVm {
            songs: vec![SongRowVm {
                id: "s1".into(),
                name: "Sunrise".into(),
                by: "Ada".into(),
                changed: 0.0,
                tracks: 0,
                bpm: 120,
                news: false,
                recording: Vec::new(),
                kept: false,
            }],
            // `Some(false)`: opened, its doc still on the way
            open: open.map(|arrived| SongVm {
                coming: std::collections::BTreeSet::new(),
                id: "s1".into(),
                song: arrived.then(|| Arc::new(serde_json::json!({ "name": "Sunrise", "bpm": 120, "tracks": [] }))),
                offline: false,
                pending: 0,
                can_undo: false,
                can_redo: false,
                locks: Vec::new(),
                news: Vec::new(),
                meter: Meter {
                    mine: 0.0,
                    member_max: 1.0,
                    room: 0.0,
                    room_max: 1.0,
                },
                unused: Vec::new(),
                movable: 0,
                moves: Vec::new(),
                since: 0,
                next: 0,
            }),
            ..JamVm::default()
        }
    }

    fn click(h: &Harness, what: &'static str, cx: &mut TestAppContext) {
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        v.run_until_parked();
        let at = v.debug_bounds(what).unwrap_or_else(|| panic!("no {what}")).center();
        v.simulate_click(at, Modifiers::none());
        v.run_until_parked();
    }

    fn shown(h: &Harness, what: &'static str, cx: &mut TestAppContext) -> bool {
        let mut v = VisualTestContext::from_window(h.window.into(), cx);
        v.run_until_parked();
        v.debug_bounds(what).is_some()
    }

    fn asked(h: &mut Harness) -> Vec<Command> {
        std::iter::from_fn(|| h.commands.try_recv().ok()).collect()
    }

    fn room(name: &str, cx: &mut TestAppContext) -> Harness {
        let h = shell(name, false, cx);
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        h.window.update(cx, |s, _, _| s.entered = true).unwrap();
        h.jam.send(songs(None)).unwrap();
        cx.run_until_parked();
        h
    }

    #[gpui::test]
    fn a_song_folds_by_its_arrow_or_the_keys_and_its_rows_join_voice(cx: &mut TestAppContext) {
        let mut h = room("song-tree", cx);
        assert!(shown(&h, "song-s1", cx) && !shown(&h, "song-chat-s1", cx));
        click(&h, "fold-s1", cx);
        assert!(shown(&h, "song-chat-s1", cx) && shown(&h, "song-voice-s1", cx));
        let folds = h.window.update(cx, |s, _, _| s.settings.join(FOLDS)).unwrap();
        let kept: BTreeMap<String, bool> = crate::rooms::read_json(&folds);
        assert_eq!(kept.get("s1"), Some(&true), "kept on this device");

        asked(&mut h);
        h.window.update(cx, |s, w, cx| w.focus(&s.song_ui.focus, cx)).unwrap();
        cx.simulate_keystrokes(h.window.into(), "left");
        assert!(!shown(&h, "song-chat-s1", cx), "Left closes it");
        cx.simulate_keystrokes(h.window.into(), "right down down enter");
        let sent = asked(&mut h);
        let voice = Command::SetVoice(Some("jam:s1".into()));
        assert!(sent.contains(&voice), "{sent:?}");
    }

    /// The Chat row on a song whose doc is still on the way, then again once it's there.
    fn chat_row(name: &str, own_window: bool, cx: &mut TestAppContext) {
        let mut h = room(name, cx);
        h.window
            .update(cx, |s, _, _| s.prefs.jam_own_window = own_window)
            .unwrap();
        click(&h, "fold-s1", cx);
        asked(&mut h);
        click(&h, "song-chat-s1", cx);
        let sent = asked(&mut h);
        assert!(sent.contains(&Command::Jam(JamCmd::Open("s1".into()))), "{sent:?}");
        let chat = |h: &Harness, cx: &mut TestAppContext| {
            h.window.update(cx, |s, _, cx| s.jam.read(cx).song_chat_open()).unwrap()
        };
        let here = Some("jam:s1".to_owned());
        for (arrived, want) in [(false, None), (true, here.clone())] {
            h.jam.send(songs(Some(arrived))).unwrap();
            cx.run_until_parked();
            assert_eq!(chat(&h, cx), want, "doc arrived: {arrived}");
        }
        assert_eq!(cx.windows().len(), if own_window { 2 } else { 1 });
        click(&h, "song-chat-s1", cx);
        assert_eq!(chat(&h, cx), here, "and stays when pressed again");
        assert_eq!(cx.windows().len(), if own_window { 2 } else { 1 });
    }

    #[gpui::test]
    fn the_chat_row_shows_the_chat_in_the_songs_own_window(cx: &mut TestAppContext) {
        chat_row("song-chat-out", true, cx);
    }

    #[gpui::test]
    fn the_chat_row_shows_the_chat_in_place(cx: &mut TestAppContext) {
        chat_row("song-chat-here", false, cx);
    }

    fn two_songs(open: Option<bool>) -> JamVm {
        let mut vm = songs(open);
        let mut second = vm.songs[0].clone();
        (second.id, second.name) = ("s2".into(), "Dusk".into());
        vm.songs.push(second);
        vm
    }

    /// Recording s1, with s2 in the list; the question up, if any.
    fn recording(name: &str, own_window: bool, cx: &mut TestAppContext) -> Harness {
        let h = room(name, cx);
        h.window
            .update(cx, |s, _, cx| {
                s.prefs.jam_own_window = own_window;
                s.open_song("s1", cx);
            })
            .unwrap();
        h.jam.send(two_songs(Some(true))).unwrap();
        cx.run_until_parked();
        let jam = h.window.update(cx, |s, _, _| s.jam.clone()).unwrap();
        jam.update(cx, |j, _| j.pretend_taking());
        h
    }

    fn question(h: &Harness, cx: &mut TestAppContext) -> Option<String> {
        h.window
            .update(cx, |s, _, cx| {
                cx.notify(); // the question's backdrop goes with it
                s.confirm.take().map(|c| c.text)
            })
            .unwrap()
    }

    #[gpui::test]
    fn another_song_is_not_opened_over_a_take_without_asking(cx: &mut TestAppContext) {
        type Way = fn(&Harness, &mut TestAppContext);
        for own_window in [false, true] {
            let mut h = recording(&format!("take-{own_window}"), own_window, cx);
            asked(&mut h);
            let opens = |sent: &[Command]| sent.iter().any(|c| matches!(c, Command::Jam(JamCmd::Open(_))));
            // the sidebar's name and Chat rows, a notification, a shared spot's link
            click(&h, "fold-s2", cx);
            let ways: [Way; 4] = [
                |h, cx| click(h, "song-s2", cx),
                |h, cx| click(h, "song-chat-s2", cx),
                |h, cx| {
                    h.window.update(cx, |s, _, cx| s.open_song("s2", cx)).unwrap();
                },
                |h, cx| {
                    h.window
                        .update(cx, |s, w, cx| s.open_song_link("s2", 3, w, cx))
                        .unwrap();
                },
            ];
            for (n, way) in ways.into_iter().enumerate() {
                way(&h, cx);
                cx.run_until_parked();
                let sent = asked(&mut h);
                assert!(!opens(&sent), "way {n}: {sent:?}");
                let q = question(&h, cx);
                assert!(
                    q.as_deref().is_some_and(|q| q.starts_with("Stop recording?")),
                    "way {n}: {q:?}"
                );
            }
            // the song you're recording opens as ever
            click(&h, "song-s1", cx);
            cx.run_until_parked();
            assert_eq!(question(&h, cx), None);
        }
    }

    #[gpui::test]
    fn a_second_click_on_jam_voice_before_the_roster_leaves_once(cx: &mut TestAppContext) {
        let mut h = room("voice-twice", cx);
        click(&h, "fold-s1", cx);
        // asked for, and the roster not back yet
        h.room.send_modify(|r| r.call.voice = Some("jam:s1".into()));
        cx.run_until_parked();
        asked(&mut h);
        click(&h, "song-voice-s1", cx);
        assert_eq!(asked(&mut h), [Command::LeaveJamVoice]);
    }

    #[gpui::test]
    fn keys_on_what_is_inside_the_tree_leave_its_cursor_alone(cx: &mut TestAppContext) {
        let mut h = room("tree-keys", cx);
        click(&h, "fold-s1", cx);
        h.window
            .update(cx, |s, w, cx| {
                w.focus(&s.song_ui.focus, cx);
                w.focus_next(cx);
            })
            .unwrap();
        cx.run_until_parked();
        asked(&mut h);
        h.window
            .update(cx, |s, w, cx| {
                assert!(!s.song_ui.focus.is_focused(w));
                let enter = gpui::KeyDownEvent {
                    keystroke: gpui::Keystroke::parse("enter").unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                };
                s.song_key(&enter, w, cx);
            })
            .unwrap();
        assert_eq!(asked(&mut h), []);
    }

    #[gpui::test]
    fn the_cursor_stays_on_its_row_when_a_song_above_it_grows(cx: &mut TestAppContext) {
        let mut h = room("tree-cursor", cx);
        h.jam.send(two_songs(None)).unwrap();
        cx.run_until_parked();
        h.window.update(cx, |s, w, cx| w.focus(&s.song_ui.focus, cx)).unwrap();
        cx.simulate_keystrokes(h.window.into(), "down");
        h.window
            .update(cx, |s, _, cx| s.fold_song("s1".into(), true, cx))
            .unwrap();
        cx.run_until_parked();
        asked(&mut h);
        cx.simulate_keystrokes(h.window.into(), "enter");
        let sent = asked(&mut h);
        assert!(sent.contains(&Command::Jam(JamCmd::Open("s2".into()))), "{sent:?}");
    }

    #[gpui::test]
    fn stop_opens_the_song_that_was_asked_for(cx: &mut TestAppContext) {
        for own_window in [false, true] {
            let mut h = recording(&format!("take-stop-{own_window}"), own_window, cx);
            h.window
                .update(cx, |s, _, _| s.pane = super::super::Pane::Chat)
                .unwrap();
            asked(&mut h);
            h.window
                .update(cx, |s, _, cx| {
                    s.open_song("s2", cx);
                })
                .unwrap();
            cx.run_until_parked();
            let yes = h
                .window
                .update(cx, |s, _, cx| {
                    cx.notify();
                    s.confirm.take().map(|c| c.then)
                })
                .unwrap()
                .expect("the question");
            h.window.update(cx, |s, _, cx| yes(s, cx)).unwrap();
            cx.run_until_parked();
            let sent = asked(&mut h);
            assert!(sent.contains(&Command::Jam(JamCmd::Open("s2".into()))), "{sent:?}");
            assert!(!sent.contains(&Command::Jam(JamCmd::Close)), "{sent:?}");
        }
    }
}

//! Who is in the song (#1194): the contributors' avatar stack in the control bar, and its popover (Logic's collaboration
//! avatars). A member is anyone whose track is in the song; those in the song's jam voice carry the online dot.

use gpui::{
    Context, InteractiveElement, IntoElement, MouseDownEvent, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, rgb,
};

use super::model::Song;
use super::{JamView, u};
use crate::palette::pal;
use crate::widgets::MenuItem;

/// The distinct names in the song, in the order their first track appears.
pub(super) fn members(s: &Song) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for t in &s.tracks {
        match out.iter_mut().find(|(n, _)| *n == t.by) {
            Some((_, k)) => *k += 1,
            None if !t.by.is_empty() => out.push((t.by.clone(), 1)),
            None => {}
        }
    }
    out
}

impl JamView {
    /// The avatar stack (up to four faces and a +N), a button that opens the member list.
    pub(super) fn avatar_stack(&self, s: &Song, cx: &Context<Self>) -> Option<gpui::AnyElement> {
        let all = members(s);
        if all.is_empty() {
            return None;
        }
        let voice = self
            .song_id
            .as_ref()
            .and_then(|id| self.vm.voices.get(id))
            .cloned()
            .unwrap_or_default();
        let shown = all.len().min(4);
        let mut stack = div().flex().items_center().pl(u(6.));
        for (n, _) in all.iter().take(shown) {
            let on = voice.contains(n);
            stack = stack.child(
                div()
                    .ml(u(-6.))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(pal().panel))
                    .child(super::super::people::avatar(
                        n,
                        None,
                        on.then_some(pf_core::people::Shown::Online),
                        u_px(22.),
                    )),
            );
        }
        if all.len() > shown {
            stack = stack.child(
                div()
                    .ml(u(4.))
                    .text_size(u(11.))
                    .text_color(rgb(pal().muted))
                    .child(format!("+{}", all.len() - shown)),
            );
        }
        let names = all.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
        Some(
            div()
                .id("jam-members")
                .role(Role::Button)
                .aria_label(SharedString::from(format!("In this song: {names}")))
                .focusable()
                .tab_stop(true)
                .flex_none()
                .rounded(u(12.))
                .hover(|d| d.bg(rgb(pal().hover)))
                .child(stack)
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|s, e: &MouseDownEvent, window, cx| s.members_menu(e, window, cx)),
                )
                .into_any_element(),
        )
    }

    fn members_menu(&mut self, e: &MouseDownEvent, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(song) = self.song.clone() else { return };
        let voice = self
            .song_id
            .as_ref()
            .and_then(|id| self.vm.voices.get(id))
            .cloned()
            .unwrap_or_default();
        let items: Vec<MenuItem> = members(&song)
            .into_iter()
            .map(|(n, k)| {
                let tracks = if k == 1 {
                    "1 track".to_owned()
                } else {
                    format!("{k} tracks")
                };
                let live = if voice.contains(&n) { " · in jam voice" } else { "" };
                MenuItem::new(format!("{n} · {tracks}{live}"), |_, _| {})
            })
            .collect();
        self.open_menu("In this song", e.position, items, window, cx);
    }
}

/// A length in design pixels as real pixels (the avatar takes plain pixels).
pub(super) fn u_px(v: f32) -> f32 {
    f32::from(super::u(v))
}

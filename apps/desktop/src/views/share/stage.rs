//! The shares on the stage: yours and friends', as today's `.stage` tiles.
use super::{
    AnyElement, App, Command, Context, InteractiveElement, IntoElement, MemberId, ParentElement, Role, SHARE_VOLUME,
    ShareCommand, SharedString, Shell, StatefulInteractiveElement, Styled, VideoKind, Window, button, div, gain_db,
    icon_btn, open_friend, pal, px, resets, rgb, sends, slider, video, with_share_volume,
};

impl Shell {
    /// The live shares' ids as rows go: who wears LIVE.
    pub(in crate::views) fn live_rows(&self) -> std::collections::BTreeSet<MemberId> {
        let people = self.voice_people();
        let mut live: std::collections::BTreeSet<_> = (self.sharers().iter())
            .map(|id| people.caller(id).map_or_else(|| id.clone(), |p| p.id.clone()))
            .collect();
        if self.share.vm.screen.is_some() {
            live.extend(people.members.iter().find(|m| m.is_me).map(|m| m.id.clone()));
        }
        live
    }

    /// Your share and friends' as today's `.stage` tiles; `fill`: the call view's, filling its area.
    pub(super) fn stage(
        &self,
        fill: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let vm = &self.share.vm;
        let sharers = self.sharers();
        if vm.screen.is_none() && sharers.is_empty() {
            return None;
        }
        // today's grid: as many columns of 320 px as fit, the rows sharing the height
        let stage = div()
            .id("stage")
            .role(Role::Group)
            .aria_label("Screen shares")
            .flex()
            .flex_wrap()
            .gap_2();
        let mut stage = if fill {
            stage.size_full().px_2()
        } else {
            // today's phone chat tab: a third of the screen
            stage
                .w_full()
                .flex_none()
                .h(window.viewport_size().height * 0.34)
                .px_2()
        };
        if let Some(s) = &vm.screen {
            let picture = if s.popped {
                video(&None, "Your share is in its own window.")
            } else {
                video(&self.share.screen, "Starting your share…")
            };
            let names: Vec<_> = self.share.remote.watching.iter().map(|id| self.name_of(id)).collect();
            let watchers = if names.is_empty() {
                "Nobody watching".to_string()
            } else {
                format!("Watching: {}", names.join(", "))
            };
            let (popped, this) = (s.popped, cx.weak_entity());
            stage = stage.child(
                tile("your-share".into(), "Your share")
                    .child(video_box("own-video", picture).on_click(move |_, _, cx| {
                        this.update(cx, |s, _| s.share_full_screen()).ok();
                    }))
                    .child(
                        caption()
                            .id("watchers")
                            .role(Role::Status)
                            .aria_label(watchers.clone())
                            .child(format!("Your screen · {watchers}")),
                    )
                    .child(pop_button("pop-out", popped).on_click(sends(cx, ShareCommand::PopOut(!popped)))),
            );
        }
        for id in sharers {
            stage = stage.child(self.friend_share(&id, window, cx));
        }
        Some(stage)
    }

    /// A click on your own picture: its window, full screen.
    fn share_full_screen(&mut self) {
        if self.share.vm.screen.as_ref().is_some_and(|s| !s.popped) {
            self.share.full_next = true;
            self.share_cmd(ShareCommand::PopOut(true));
        }
    }

    /// A friend's share: a Watch card until you watch it (today's: nothing is sent to you before), then its picture
    /// with its name, pop-out, and Stop watching beside its sound's own mute and volume.
    fn friend_share(&self, id: &MemberId, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let name = self.name_of(id);
        let card = tile(
            gpui::ElementId::Name(format!("share-of-{}", id.0).into()),
            format!("{name}'s screen"),
        );
        let media = self.share.media.clone();
        let (who, on) = (id.clone(), !self.share.remote.watched.contains(id));
        let watch = move |_: &gpui::ClickEvent, _: &mut Window, _: &mut App| media.watch(&who, on);
        if on {
            return card
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .p_4()
                .bg(rgb(pal().panel))
                .rounded(crate::widgets::tokens::R_SM)
                .child(format!("{name} is sharing their screen"))
                .child(button("watch", "Watch").on_click(watch))
                .into_any_element();
        }
        let picture = self
            .share
            .remote
            .pictures
            .get(&(id.clone(), VideoKind::Screen))
            .cloned();
        let windowed = self
            .share
            .friend_win
            .as_ref()
            .is_some_and(|(w, kind, _)| w == id && *kind == VideoKind::Screen);
        let shown = if windowed {
            video(&None, "This share is in its own window.")
        } else {
            video(&picture, "Waiting for their picture…")
        };
        let pop = pop_button("friend-pop-out", windowed);
        let pop = if windowed {
            pop.on_click(cx.listener(|s, _, _, cx| s.close_friend_win(cx)))
        } else {
            pop.on_click(open_friend(id, VideoKind::Screen, false, cx))
        };
        let controls = chip()
            .absolute()
            .right_2()
            .bottom_2()
            .flex()
            .items_center()
            .gap(gpui::rems(6. / 16.))
            .px(gpui::rems(6. / 16.))
            .py(gpui::rems(2. / 16.))
            // today's `.share-sound button`: no fill of its own on the chip
            .child(
                crate::widgets::a11y::focus_ring(div().id("stop-watching"))
                    .role(Role::Button)
                    .focusable()
                    .tab_stop(true)
                    .cursor_pointer()
                    .p(gpui::rems(4. / 16.))
                    .rounded(crate::widgets::tokens::R_XS)
                    .child("Stop watching")
                    .on_click(watch),
            )
            .children(self.share_sound(id, window, cx));
        card.child(video_box("friend-video", shown).on_click(open_friend(id, VideoKind::Screen, true, cx)))
            .child(caption().child(format!("{name}'s screen")))
            .child(pop)
            .child(controls)
            .into_any_element()
    }

    /// A friend's share sound: its own mute and volume (today's `shareVolume`/`shareMuted`); Deafen still wins.
    fn share_sound(&self, id: &MemberId, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let p = self.voice_people().caller(id)?;
        let (name, ears) = (p.name.clone(), p.ears);
        let this = cx.weak_entity();
        let set = |ears: pf_core::Ears| {
            let (this, name) = (this.clone(), name.clone());
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let c = Command::SetEars {
                    name: name.clone(),
                    ears,
                };
                this.update(cx, |s, _| s.send_command(c)).ok();
            }
        };
        let mute = pf_core::Ears {
            share_muted: !ears.share_muted,
            ..ears
        };
        let db = gain_db(if ears.share_muted { 0.0 } else { ears.share_volume });
        let fader = slider(
            "share-vol",
            &format!("{name}'s share volume"),
            f64::from(db),
            SHARE_VOLUME,
            {
                let (this, name) = (cx.weak_entity(), name.clone());
                move |v, _, cx| {
                    let c = Command::SetEars {
                        name: name.clone(),
                        ears: with_share_volume(ears, v),
                    };
                    this.update(cx, |s, _| s.send_command(c)).ok();
                }
            },
            window,
            cx,
        )
        .w(gpui::rems(80. / 16.)); // today's compact fader
        let full = pf_core::Ears {
            share_volume: 1.0,
            share_muted: false,
            ..ears
        };
        let (this, who) = (cx.weak_entity(), name.clone());
        let fader = resets(fader, move |_, cx| {
            let c = Command::SetEars {
                name: who.clone(),
                ears: full,
            };
            this.update(cx, |s, _| s.send_command(c)).ok();
        });
        Some(
            div()
                .id("share-sound-level")
                .role(Role::Group)
                .aria_label(format!("{name}'s share sound"))
                .flex()
                .gap_1()
                .items_center()
                .child(
                    icon_btn(
                        "share-mute",
                        if ears.share_muted { "volume-x" } else { "volume-2" },
                        if ears.share_muted {
                            "Unmute stream"
                        } else {
                            "Mute stream"
                        },
                        Some(ears.share_muted),
                    )
                    .on_click(set(mute)),
                )
                .child(fader),
        )
    }
}

/// A share's tile on the stage (today's `.tile`); what it shows is laid over it.
fn tile(id: gpui::ElementId, label: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(label.into())
        .relative()
        .flex_1()
        .min_w(gpui::rems(320. / 16.))
        .min_h(px(0.))
}

/// The picture filling its tile: a click shows it full screen.
fn video_box(id: &'static str, picture: AnyElement) -> gpui::Stateful<gpui::Div> {
    crate::widgets::a11y::focus_ring(div().id(id))
        .role(Role::Button)
        .aria_label("Full screen")
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .rounded(crate::widgets::tokens::R_SM)
        .bg(rgb(0))
        .child(picture)
}

/// The dark chip the stage's words and buttons sit on, over video in either theme.
fn chip() -> gpui::Div {
    div()
        .rounded(crate::widgets::tokens::R_XS)
        .bg(gpui::rgba(0x0000_00b3))
        .text_color(rgb(0x00ff_ffff))
        .occlude()
}

/// Today's `.tile figcaption`.
fn caption() -> gpui::Div {
    chip()
        .absolute()
        .left_2()
        .bottom_2()
        .px_2()
        .py(gpui::rems(2. / 16.))
        .text_size(crate::widgets::tokens::FS_MD)
}

/// Today's `.share-pop`: top right, "Put back" while the share is in its own window.
fn pop_button(id: &'static str, popped: bool) -> gpui::Stateful<gpui::Div> {
    crate::widgets::a11y::focus_ring(chip().id(id))
        .role(Role::Button)
        .aria_label(if popped { "Put back in the call" } else { "Pop out" })
        .focusable()
        .tab_stop(true)
        .cursor_pointer()
        .absolute()
        .right_2()
        .top_2()
        .p(gpui::rems(6. / 16.))
        .child(crate::widgets::icon("external-link", 16., rgb(0x00ff_ffff)))
}

//! Screen share and camera (#1002): the Share screen and Camera toggles, the share picker, the camera dialog, the
//! shares on the stage (yours, and friends' behind Watch), cameras on the call's tiles, and your share's own window.
//! Drawn from `ShareVm` and the calls' `Remote`; clicks send `ShareCommand`s (Watch goes to the calls).
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ObjectFit, ParentElement, Render, RenderImage,
    Role, SharedString, StatefulInteractiveElement, Styled, StyledImage, Toggled, Window, WindowBounds, WindowHandle,
    WindowOptions, div, img, prelude::*, px, rgb, size,
};
use pf_core::{
    Allow, CameraRes, Command, ShareCommand, ShareCore, ShareFps, ShareRes, ShareVm, SourceId, SourceKind, SourceVm,
    Thumb,
};
use pf_core::{CameraDevice, CameraId};
use pf_proto::MemberId;
use pf_rtc::VideoKind;
use tokio::sync::mpsc;

use super::call_view::Extras;
use super::ears::{FLOOR_DB, db_gain, db_text, gain_db};
use super::shortcuts::CloseDialog;
use super::{Shell, button, pal};
use crate::capture::{Preview, Previews};
use crate::media::{CallMedia, Remote};
use crate::palette::RED;
use crate::platform::Permission;
use crate::widgets::a11y::FocusRule;
use crate::widgets::button::{danger, icon_btn, pick, quiet};
use crate::widgets::modal::{card, scrim};
use crate::widgets::picker::{Choice, Content, Face, Picked, Picker, Section};
use crate::widgets::resets;
use crate::widgets::switch::switch;
use crate::widgets::{Slider, slider};

/// What the shell keeps for screen share and camera.
pub(super) struct ShareView {
    tx: mpsc::UnboundedSender<ShareCommand>,
    vm: ShareVm,
    screen: Preview,
    camera: Preview,
    /// The picker's thumbnails, by source.
    thumbs: Vec<(SourceId, Arc<RenderImage>)>,
    popout: Option<WindowHandle<PopOut>>,
    /// A friend's share in a window of its own (a pop-out or full screen), and whose it is.
    friend_win: Option<(MemberId, VideoKind, WindowHandle<FriendWin>)>,
    /// The pop-out window is on its way (opening is async).
    opening: bool,
    /// Friends' shares and cameras, and who watches ours.
    media: CallMedia,
    remote: Remote,
    /// Set while the picker or the camera dialog is up: the focus it takes, and gives back.
    dialog: Option<FocusRule>,
    /// The camera's picker (#1450's).
    camera_pick: Entity<Picker>,
}

/// The strip over a share's picture: a panel, so the quiet buttons show on a light theme's call view, and buttons
/// that wrap stay at the right.
fn share_bar(bar: gpui::Div) -> gpui::Div {
    bar.flex()
        .flex_wrap()
        .justify_end()
        .items_center()
        .gap_2()
        .p_1()
        .pl_2()
        .rounded_md()
        .bg(rgb(pal().panel))
}

impl ShareView {
    /// Watches the share's view model and both previews for the shell.
    pub(super) fn start(core: ShareCore, previews: Previews, cx: &mut Context<Shell>) -> Self {
        let mut vm = core.vm;
        cx.spawn(async move |this, cx| {
            while vm.changed().await.is_ok() {
                let v = vm.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_share(v, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut remote = previews.media.remote();
        cx.spawn(async move |this, cx| {
            while remote.changed().await.is_ok() {
                let r = remote.borrow_and_update().clone();
                if this.update(cx, |s, cx| s.set_remote(r, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        for (mut rx, camera) in [(previews.screen, false), (previews.camera, true)] {
            cx.spawn(async move |this, cx| {
                while rx.changed().await.is_ok() {
                    let p = rx.borrow_and_update().clone();
                    if this.update(cx, |s, cx| s.set_preview(camera, p, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        let tx = core.commands.clone();
        let camera_pick = cx.new(|cx| {
            Picker::new(
                move |picked, _, _| {
                    let Picked::Row(id) = picked else { return };
                    let _ = tx.send(ShareCommand::PickCamera(CameraId(id)));
                },
                cx,
            )
        });
        Self {
            camera_pick,
            tx: core.commands,
            vm: ShareVm::default(),
            screen: None,
            camera: None,
            thumbs: Vec::new(),
            popout: None,
            friend_win: None,
            opening: false,
            media: previews.media,
            remote: Remote::default(),
            dialog: None,
        }
    }
}

/// The cameras as the picker's rows.
fn camera_choices(cameras: &[CameraDevice], selected: Option<&CameraId>) -> Content {
    let named = cameras.iter().find(|c| Some(&c.id) == selected);
    let name = named.map_or("Choose a camera", |c| c.name.as_str());
    Content {
        face: Face {
            lines: (name.into(), String::new()),
            label: format!("Camera: {name}. Change"),
            selector: "camera-input".into(),
            ..Face::default()
        },
        title: "Camera".into(),
        sections: vec![Section {
            rows: cameras
                .iter()
                .map(|c| Choice {
                    key: c.id.0.clone(),
                    name: c.name.clone(),
                    label: c.name.clone(),
                    picked: Some(&c.id) == selected,
                    ..Choice::default()
                })
                .collect(),
            ..Section::default()
        }],
        empty: "No camera found".into(),
        ..Content::default()
    }
}

fn picture(t: &Thumb) -> Option<Arc<RenderImage>> {
    let frame = gpui::ImageFrame::from_bgra(t.width, t.height, t.bgra.to_vec(), std::time::Duration::ZERO).ok()?;
    Some(Arc::new(RenderImage::from_frames([frame])))
}

/// A segment or chip: one of a set, its state on the surface.
fn choice(id: impl Into<SharedString>, label: impl Into<SharedString>, on: bool) -> gpui::Stateful<gpui::Div> {
    pick(gpui::ElementId::Name(id.into()), label.into(), on)
        .role(Role::RadioButton)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
}

/// A labelled row of choices.
fn row(label: &'static str, items: impl IntoIterator<Item = gpui::Stateful<gpui::Div>>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(gpui::rems(90. / 16.)).child(label))
        .child(
            div()
                .id(label)
                .flex()
                .flex_wrap()
                .gap_1()
                .role(Role::RadioGroup)
                .aria_label(label)
                .children(items),
        )
}

/// A dialog card over the room.
fn dialog(label: &'static str) -> gpui::Stateful<gpui::Div> {
    let card = card(660.).id(label).role(Role::Dialog).aria_label(label);
    // a press on the card is not one beside it
    card.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// The reason, and on a Mac that refused a permission the button that opens its pane (the mic notice's wording).
fn error(id: &'static str, e: Option<&String>, allow: Option<Allow>) -> Option<gpui::Stateful<gpui::Div>> {
    e.map(|e| {
        let open = allow.filter(|_| cfg!(target_os = "macos")).map(|a| {
            let (id, label, what) = match a {
                Allow::Camera => ("open-camera-settings", "Open Camera settings", Permission::Camera),
                Allow::Screen => ("open-screen-settings", "Open settings", Permission::Screen),
            };
            button(id, label).on_click(move |_, _, cx| crate::platform::open_settings(what, cx))
        });
        div()
            .id(id)
            .role(Role::Alert)
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(div().text_color(rgb(pal().error)).child(e.clone()))
            .children(open)
    })
}

/// A friend's share sound level: 0 to 100 %, in 5 % steps.
/// In dB, like every friend's fader; the floor is silence.
const SHARE_VOLUME: Slider = Slider {
    min: FLOOR_DB as f64,
    max: 0.0,
    step: 0.5,
};

/// `ears` with the share's sound at `db` and not muted.
fn with_share_volume(ears: pf_core::Ears, db: f64) -> pf_core::Ears {
    pf_core::Ears {
        share_volume: db_gain(SHARE_VOLUME.clamp(db) as f32),
        share_muted: false,
        ..ears
    }
}

/// A click handler that opens a friend's share or camera in its own window, or full screen.
fn open_friend(
    id: &MemberId,
    kind: VideoKind,
    full: bool,
    cx: &mut Context<Shell>,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + use<> {
    let (id, this) = (id.clone(), cx.weak_entity());
    move |_, _, cx| {
        this.update(cx, |s, cx| s.open_friend_win(id.clone(), kind, full, cx))
            .ok();
    }
}
/// A video picture, or what to say instead.
fn video(p: &Preview, instead: &'static str) -> AnyElement {
    match p {
        // absolute: a percent height in a plain div follows the picture's own aspect and spills out of its box
        Some(i) => img(i.clone())
            .absolute()
            .inset_0()
            .size_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        None => div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(instead)
            .into_any_element(),
    }
}

/// A click handler that sends `c`.
fn sends(cx: &mut Context<Shell>, c: ShareCommand) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + use<> {
    let this = cx.weak_entity();
    move |_, _, cx| {
        this.update(cx, |s, _| s.share_cmd(c.clone())).ok();
    }
}

impl Shell {
    pub(super) fn share_cmd(&self, c: ShareCommand) {
        let _ = self.share.tx.send(c); // the task ends only with the app
    }

    fn set_share(&mut self, v: ShareVm, cx: &mut Context<Self>) {
        fn sources(vm: &ShareVm) -> Option<&Vec<SourceVm>> {
            vm.picker.as_ref()?.sources.as_ref()
        }
        if sources(&v) != sources(&self.share.vm) {
            for (_, old) in self.share.thumbs.drain(..) {
                cx.drop_image(old, None);
            }
            self.share.thumbs = sources(&v)
                .into_iter()
                .flatten()
                .filter_map(|s| Some((s.id.clone(), picture(s.thumb.as_ref()?)?)))
                .collect();
        }
        if let Some(n) = &v.notice {
            self.notice = Some(n.clone());
        }
        let popped = v.screen.as_ref().is_some_and(|s| s.popped);
        match (popped, self.share.popout.is_some() || self.share.opening) {
            (true, false) => self.open_popout(v.screen.as_ref().map(|s| s.title.clone()), cx),
            (false, true) => {
                if let Some(h) = self.share.popout.take() {
                    h.update(cx, |_, w, _| w.remove_window()).ok();
                }
            }
            _ => {}
        }
        (self.voice_ui.feed.sharing, self.voice_ui.feed.camera) = (v.screen.is_some(), v.camera.is_some());
        self.share.vm = v;
        cx.notify();
    }

    fn set_remote(&mut self, r: Remote, cx: &mut Context<Self>) {
        // each picture is drawn once: free the ones replaced from the atlas
        for (key, old) in &self.share.remote.pictures {
            if r.pictures.get(key).is_none_or(|new| !Arc::ptr_eq(new, old)) {
                cx.drop_image(old.clone(), None);
            }
        }
        self.share.remote = r;
        if let Some((who, kind, h)) = &self.share.friend_win {
            let key = (who.clone(), *kind);
            // a share shows while we watch it; a camera while it is on
            let watching = (*kind != VideoKind::Screen || self.share.remote.watched.contains(who))
                && self.share.remote.live.contains_key(&key);
            let picture = self.share.remote.pictures.get(&key).cloned();
            // gone (they stopped, or we did) or its window closed: no window
            let kept = watching
                && h.update(cx, |w, _, cx| {
                    w.picture = picture;
                    cx.notify();
                })
                .is_ok();
            if !kept {
                h.update(cx, |_, w, _| w.remove_window()).ok();
                self.share.friend_win = None;
            }
        }
        cx.notify();
    }

    fn name_of(&self, id: &MemberId) -> String {
        (self.voice_people().members.iter())
            .find(|p| p.id == *id)
            .map_or_else(|| "Someone".into(), |p| p.name.clone())
    }

    /// Friends sharing their screen now, by when they started.
    fn sharers(&self) -> Vec<MemberId> {
        let mut list: Vec<_> = (self.share.remote.live.iter())
            .filter(|((_, kind), _)| *kind == VideoKind::Screen)
            .map(|((id, _), n)| (*n, id.clone()))
            .collect();
        list.sort();
        list.into_iter().map(|(_, id)| id).collect()
    }

    /// What the call view adds for screen share and camera: the stage, cameras on the tiles, LIVE, your Flip.
    pub(super) fn call_extras(&self, me: Option<MemberId>, window: &mut Window, cx: &mut Context<Self>) -> Extras {
        let vm = &self.share.vm;
        let r = &self.share.remote;
        let mut cameras: std::collections::BTreeMap<_, _> = (r.pictures.iter())
            .filter(|((_, kind), _)| *kind == VideoKind::Camera)
            .map(|((id, _), p)| (id.clone(), p.clone()))
            .collect();
        let mut live: std::collections::BTreeSet<_> = self.sharers().into_iter().collect();
        if let Some(me) = me {
            if vm.camera.is_some()
                && let Some(p) = &self.share.camera
            {
                cameras.insert(me.clone(), p.clone()); // mirrored already: yours only
            }
            if vm.screen.is_some() {
                live.insert(me);
            }
        }
        let flip = vm.camera.as_ref().filter(|c| c.can_flip).map(|_| {
            button("flip", "Flip")
                .on_click(sends(cx, ShareCommand::FlipCamera))
                .into_any_element()
        });
        Extras {
            stage: self.stage(true, window, cx).map(IntoElement::into_any_element),
            cameras,
            live,
            flip,
        }
    }

    fn set_preview(&mut self, camera: bool, p: Preview, cx: &mut Context<Self>) {
        let slot = if camera {
            &mut self.share.camera
        } else {
            &mut self.share.screen
        };
        let old = std::mem::replace(slot, p.clone());
        if !camera && let Some(h) = &self.share.popout {
            h.update(cx, |w, _, cx| {
                w.picture = p;
                cx.notify();
            })
            .ok();
        }
        // a frame is drawn once: free the one before from every window's atlas (both windows now hold the new one)
        if let Some(old) = old {
            cx.drop_image(old, None);
        }
        cx.notify();
    }

    fn open_popout(&mut self, title: Option<String>, cx: &mut Context<Self>) {
        let tx = self.share.tx.clone();
        let picture = self.share.screen.clone();
        let bounds = gpui::Bounds::centered(None, size(px(960.), px(540.)), cx);
        let title: SharedString = format!("Your share: {}", title.unwrap_or_default()).into();
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(crate::widgets::title_bar::options(title.clone())),
            ..Default::default()
        };
        let opening = cx.open_window(opts, move |window, cx| {
            let back = tx.clone();
            // its × puts the share back in the call
            crate::widgets::title_bar::on_should_close(window, cx, move |_, _| {
                let _ = back.send(ShareCommand::PopOut(false));
                true
            });
            cx.new(|_| PopOut { picture, tx, title })
        });
        self.share.opening = true;
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |s, cx| {
                s.share.opening = false;
                match opened {
                    // Put back (or the share ending) came while it opened
                    Ok(h) if !s.share.vm.screen.as_ref().is_some_and(|s| s.popped) => {
                        h.update(cx, |_, w, _| w.remove_window()).ok();
                    }
                    Ok(h) => s.share.popout = Some(h),
                    Err(e) => tracing::warn!("opening the share's window: {e:#}"),
                }
            })
            .ok();
        })
        .detach();
    }

    /// The person card's Full screen, while their camera is on.
    pub(super) fn camera_full_screen(
        &self,
        id: &MemberId,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let on = self.share.remote.live.contains_key(&(id.clone(), VideoKind::Camera));
        on.then(|| button("card-full-screen", "Full screen").on_click(open_friend(id, VideoKind::Camera, true, cx)))
    }

    /// Opens a friend's share or camera in a window of its own, or full screen.
    fn open_friend_win(&mut self, who: MemberId, kind: VideoKind, full: bool, cx: &mut Context<Self>) {
        self.close_friend_win(cx);
        let picture = self.share.remote.pictures.get(&(who.clone(), kind)).cloned();
        let what = if kind == VideoKind::Screen { "share" } else { "camera" };
        let title: SharedString = format!("{}'s {what}", self.name_of(&who)).into();
        let bounds = gpui::Bounds::centered(None, size(px(960.), px(540.)), cx);
        let opts = WindowOptions {
            window_bounds: Some(if full {
                WindowBounds::Fullscreen(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            }),
            titlebar: Some(crate::widgets::title_bar::options(title.clone())),
            ..Default::default()
        };
        let this = cx.weak_entity();
        let opening = cx.open_window(opts, move |window, cx| {
            let gone = this.clone();
            // its × puts the share back on its card
            crate::widgets::title_bar::on_should_close(window, cx, move |_, cx| {
                gone.update(cx, |s, cx| {
                    s.share.friend_win = None;
                    cx.notify();
                })
                .ok();
                true
            });
            cx.new(|_| FriendWin {
                picture,
                title,
                shell: this,
            })
        });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |s, _| match opened {
                Ok(h) => s.share.friend_win = Some((who, kind, h)),
                Err(e) => tracing::warn!("opening the friend's share window: {e:#}"),
            })
            .ok();
        })
        .detach();
    }

    fn close_friend_win(&mut self, cx: &mut Context<Self>) {
        if let Some((.., h)) = self.share.friend_win.take() {
            h.update(cx, |_, w, _| w.remove_window()).ok();
        }
        cx.notify();
    }

    /// Our voice ended (left the room, or the roster has us out of voice): nothing of ours stays shared.
    pub(super) fn left_voice(&self) {
        self.share_cmd(ShareCommand::LeftVoice);
    }

    /// Share screen and Camera: toggles that say Stop while live.
    pub(super) fn render_share_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (screen, camera) = (self.share.vm.screen.is_some(), self.share.vm.camera.is_some());
        // today's voice panel row: wide icon buttons, the label their name (and tooltip)
        let toggle = |id: &'static str, on: bool, label: &'static str, glyph: &'static str| {
            crate::widgets::a11y::focus_ring(div().id(id))
                .role(Role::Button)
                .aria_label(label)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .tooltip(super::call_view::tip(label))
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .flex_1()
                .h(gpui::rems(32. / 16.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(gpui::rems(6. / 16.))
                .bg(rgb(if on { RED } else { super::pal().row }))
                .child(crate::widgets::icon(
                    glyph,
                    20.,
                    rgb(if on { 0x00ff_ffff } else { super::pal().text }),
                ))
        };
        let share = toggle(
            "share-screen",
            screen,
            if screen { "Stop sharing" } else { "Share screen" },
            if screen { "screen-share-off" } else { "screen-share" },
        )
        .on_click(sends(
            cx,
            if screen {
                ShareCommand::StopShare
            } else {
                ShareCommand::OpenPicker
            },
        ));
        let cam = toggle(
            "camera",
            camera,
            if camera { "Stop camera" } else { "Camera" },
            if camera { "video-off" } else { "video" },
        )
        .on_click(sends(
            cx,
            if camera {
                ShareCommand::StopCamera
            } else {
                ShareCommand::OpenCamera
            },
        ));
        div().flex().gap_2().child(cam).child(share)
    }

    /// The shares, above the messages while one is live (cameras are on the call's tiles).
    pub(super) fn render_stage(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        self.stage(false, window, cx)
    }

    /// Your share and friends' side by side; `fill`: the call view's, filling its area.
    fn stage(&self, fill: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let vm = &self.share.vm;
        let sharers = self.sharers();
        if vm.screen.is_none() && sharers.is_empty() {
            return None;
        }
        let stage = div()
            .id("stage")
            .role(Role::Group)
            .aria_label("Screen shares")
            .flex()
            .gap_2();
        let mut stage = if fill {
            stage.size_full()
        } else {
            stage.w_full().h(gpui::rems(260. / 16.)).px_4()
        };
        if let Some(s) = &vm.screen {
            let pop = if s.popped {
                quiet("put-back", "Put back").on_click(sends(cx, ShareCommand::PopOut(false)))
            } else {
                quiet("pop-out", "Pop out").on_click(sends(cx, ShareCommand::PopOut(true)))
            };
            let picture = if s.popped {
                video(&None, "Your share is in its own window.")
            } else {
                video(&self.share.screen, "Starting your share…")
            };
            let caption = if s.sound {
                format!("LIVE · Your screen: {} · with sound", s.title)
            } else {
                format!("LIVE · Your screen: {}", s.title)
            };
            let names: Vec<_> = self.share.remote.watching.iter().map(|id| self.name_of(id)).collect();
            let watchers = if names.is_empty() {
                "Nobody is watching yet".to_string()
            } else {
                format!("Watching: {}", names.join(", "))
            };
            stage = stage.child(
                div()
                    .id("your-share")
                    .role(Role::Group)
                    .aria_label("Your share")
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        share_bar(div())
                            .child(div().flex_1().text_color(rgb(pal().error)).child(caption))
                            .child(pop)
                            .child(danger("stop-sharing", "Stop sharing").on_click(sends(cx, ShareCommand::StopShare))),
                    )
                    .child(div().flex_1().min_h(px(0.)).bg(rgb(0x0011_111b)).child(picture))
                    .child(
                        div()
                            .id("watchers")
                            .role(Role::Status)
                            .text_size(px(12.))
                            .child(watchers),
                    ),
            );
        }
        for id in sharers {
            stage = stage.child(self.friend_share(&id, window, cx));
        }
        Some(stage)
    }

    /// A friend's share: a Watch card until you watch it (today's: nothing is sent to you before), then its picture
    /// with Stop watching and its sound's own volume and mute.
    fn friend_share(&self, id: &MemberId, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let name = self.name_of(id);
        let card = div()
            .id(gpui::ElementId::Name(format!("share-of-{}", id.0).into()))
            .role(Role::Group)
            .aria_label(format!("{name}'s screen"))
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_1();
        let media = self.share.media.clone();
        let (who, on) = (id.clone(), !self.share.remote.watched.contains(id));
        let watch = move |_: &gpui::ClickEvent, _: &mut Window, _: &mut App| media.watch(&who, on);
        if on {
            return card
                .items_center()
                .justify_center()
                .bg(rgb(0x0011_111b))
                .rounded_md()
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
        let bar = share_bar(div())
            .child(
                div()
                    .flex_1()
                    .text_color(rgb(pal().error))
                    .child(format!("LIVE · {name}'s screen")),
            )
            .children(self.share_sound(id, window, cx))
            .child(if windowed {
                quiet("friend-put-back", "Put back").on_click(cx.listener(|s, _, _, cx| s.close_friend_win(cx)))
            } else {
                quiet("friend-pop-out", "Pop out").on_click(open_friend(id, VideoKind::Screen, false, cx))
            })
            .child(quiet("friend-full-screen", "Full screen").on_click(open_friend(id, VideoKind::Screen, true, cx)))
            .child(danger("stop-watching", "Stop watching").on_click(watch));
        let shown = if windowed {
            video(&None, "This share is in its own window.")
        } else {
            video(&picture, "Waiting for their picture…")
        };
        card.child(bar)
            .child(div().flex_1().min_h(px(0.)).bg(rgb(0x0011_111b)).child(shown))
            .into_any_element()
    }

    /// A friend's share sound: its own mute and volume (today's `shareVolume`/`shareMuted`); Deafen still wins.
    fn share_sound(&self, id: &MemberId, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let p = self.voice_people().members.iter().find(|p| p.id == *id)?;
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
        .w(px(120.));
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
                .child(switch("share-mute", "Sound", "", !ears.share_muted, set(mute)))
                .child(fader)
                .child(
                    div()
                        .w(gpui::rems(56. / 16.))
                        .flex_none()
                        .text_size(gpui::rems(12. / 16.))
                        .child(db_text(db)),
                ),
        )
    }

    /// The share picker or the camera dialog, over the room. Escape closes it.
    pub(super) fn render_share_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        // it comes and goes with the core's state, so the focus follows it from here
        let picker = self.share.vm.picker.is_some();
        let open = picker || self.share.vm.camera_dialog.is_some();
        if open {
            let rule = self.share.dialog.get_or_insert_with(|| {
                let mut r = FocusRule::new(cx);
                r.opening(window, cx);
                r
            });
            rule.settle(window, cx, true, None);
        } else if let Some(mut rule) = self.share.dialog.take() {
            rule.closing();
            rule.settle(window, cx, false, None);
        }
        let (card, close) = if picker {
            (self.render_picker(cx)?, ShareCommand::ClosePicker)
        } else {
            (self.render_camera_dialog(cx)?, ShareCommand::CloseCamera)
        };
        Some(
            scrim()
                .id("share-overlay")
                .key_context("Dialog")
                .on_mouse_down(gpui::MouseButton::Left, {
                    let close = close.clone();
                    cx.listener(move |s, _, _, _| s.share_cmd(close.clone()))
                })
                .on_action(cx.listener(move |s, _: &CloseDialog, _, _| s.share_cmd(close.clone())))
                .child(card)
                .into_any_element(),
        )
    }

    fn render_picker(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let p = self.share.vm.picker.as_ref()?;
        let sources: Option<Vec<_>> = p.sources.as_ref().map(|list| {
            list.iter()
                .enumerate()
                .map(|(i, s)| self.source_card(i, s, p.selected.as_ref() == Some(&s.id), cx))
                .collect()
        });
        let list = match sources {
            None => div().child("Finding screens and windows…").into_any_element(),
            Some(cards) => div()
                .id("sources")
                .role(Role::ListBox)
                .aria_label("Screens and windows")
                .flex()
                .flex_wrap()
                .gap_2()
                .children(cards)
                .into_any_element(),
        };
        let o = p.options;
        let res = ShareRes::ALL.map(|r| {
            choice(format!("res-{}", r.label()), r.label(), o.res == r)
                .on_click(sends(cx, ShareCommand::SetShareRes(r)))
        });
        let fps = ShareFps::ALL.map(|f| {
            choice(format!("fps-{}", f.label()), f.label(), o.fps == f)
                .on_click(sends(cx, ShareCommand::SetShareFps(f)))
        });
        let sound = switch(
            "share-sound",
            "Include computer sound",
            "",
            o.sound,
            sends(cx, ShareCommand::SetShareSound(!o.sound)),
        );
        let go = if p.starting { "Starting…" } else { "Go live" };
        let mut go_live = button("go-live", go).aria_disabled(!p.can_go_live);
        if p.can_go_live {
            go_live = go_live.on_click(sends(cx, ShareCommand::GoLive));
        } else {
            go_live = go_live.opacity(0.5);
        }
        Some(
            dialog("Share your screen")
                .child(Self::dialog_head(
                    "Share your screen",
                    "close-share",
                    ShareCommand::ClosePicker,
                    self.share.dialog.as_ref().map(|r| &r.first),
                    cx,
                ))
                .child(list)
                .child(row("Resolution", res))
                .child(row("Frame rate", fps))
                .child(sound)
                .child(div().text_size(gpui::rems(12. / 16.)).child(
                    "Sends what your computer plays, without Ping Floyd's own sound, so friends don't hear themselves.",
                ))
                .children(error("share-error", p.error.as_ref(), p.allow))
                .child(Self::dialog_buttons(
                    "cancel-share",
                    ShareCommand::ClosePicker,
                    go_live,
                    cx,
                )),
        )
    }

    fn source_card(&self, i: usize, s: &SourceVm, selected: bool, cx: &mut Context<Self>) -> AnyElement {
        let thumb = self
            .share
            .thumbs
            .iter()
            .find(|(id, _)| *id == s.id)
            .map(|(_, t)| t.clone());
        let kind = match s.kind {
            SourceKind::Screen => "Screen".to_string(),
            SourceKind::Window => s.app.clone(),
        };
        div()
            .id(("source", i))
            .role(Role::ListBoxOption)
            .aria_label(format!("{} ({kind})", s.title))
            .aria_selected(selected)
            .focusable()
            .tab_stop(true)
            .w(gpui::rems(196. / 16.))
            .p_1()
            .flex()
            .flex_col()
            .gap_1()
            .rounded_md()
            .border_2()
            .border_color(rgb(if selected { pal().accent } else { pal().panel }))
            .bg(rgb(pal().row))
            .child(
                div()
                    .h(gpui::rems(100. / 16.))
                    .bg(rgb(0x0011_111b))
                    .child(video(&thumb, "")),
            )
            .child(div().truncate().child(s.title.clone()))
            .child(div().text_size(gpui::rems(12. / 16.)).truncate().child(kind))
            .on_click(sends(cx, ShareCommand::PickSource(s.id.clone())))
            .into_any_element()
    }

    fn render_camera_dialog(&self, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        let d = self.share.vm.camera_dialog.as_ref()?;
        let preview = video(
            if d.open { &self.share.camera } else { &None },
            if d.error.is_none() { "Starting camera…" } else { "" },
        );
        let choices = camera_choices(&d.cameras, d.selected.as_ref());
        self.share.camera_pick.update(cx, |p, _| p.set(choices));
        let cams = div().flex().items_center().gap_2();
        let cams = cams
            .child(div().w(gpui::rems(90. / 16.)).child("Camera"))
            .child(div().flex_1().min_w(px(0.)).child(self.share.camera_pick.clone()));
        let res = CameraRes::ALL.map(|r| {
            choice(format!("cam-res-{}", r.label()), r.label(), d.res == r)
                .on_click(sends(cx, ShareCommand::SetCameraRes(r)))
        });
        let mut turn_on = button("turn-on", "Turn on").aria_disabled(!d.can_turn_on);
        if d.can_turn_on {
            turn_on = turn_on.on_click(sends(cx, ShareCommand::TurnOnCamera));
        } else {
            turn_on = turn_on.opacity(0.5);
        }
        Some(
            dialog("Turn on your camera")
                .child(Self::dialog_head(
                    "Turn on your camera",
                    "close-camera",
                    ShareCommand::CloseCamera,
                    self.share.dialog.as_ref().map(|r| &r.first),
                    cx,
                ))
                .child(div().h(gpui::rems(300. / 16.)).bg(rgb(0x0011_111b)).child(preview))
                .child(cams)
                .child(row("Quality", res))
                .child(div().text_size(gpui::rems(12. / 16.)).child(
                    "A phone can be your camera too: on a Mac with an iPhone nearby it shows up here (Continuity \
                     Camera), or join the room from the phone's browser.",
                ))
                .children(error("camera-error", d.error.as_ref(), d.allow))
                .child(Self::dialog_buttons(
                    "cancel-camera",
                    ShareCommand::CloseCamera,
                    turn_on,
                    cx,
                )),
        )
    }

    fn dialog_head(
        title: &'static str,
        close_id: &'static str,
        close: ShareCommand,
        focus: Option<&gpui::FocusHandle>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .child(div().flex_1().text_size(gpui::rems(18. / 16.)).child(title))
            .child(
                icon_btn(close_id, "x", "Close", None)
                    .aria_label(format!("Close {}", title.to_lowercase()))
                    .when_some(focus, gpui::InteractiveElement::track_focus)
                    .on_click(sends(cx, close)),
            )
    }

    fn dialog_buttons(
        cancel_id: &'static str,
        cancel: ShareCommand,
        primary: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .justify_end()
            .gap_2()
            .child(quiet(cancel_id, "Cancel").on_click(sends(cx, cancel)))
            .child(primary)
    }
}

/// Your share in its own window; its × puts it back.
pub(super) struct PopOut {
    picture: Preview,
    tx: mpsc::UnboundedSender<ShareCommand>,
    title: SharedString,
}

impl Render for PopOut {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let tx = self.tx.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0011_111b))
            .text_color(rgb(pal().text))
            .child(crate::widgets::title_bar::title_bar(self.title.clone(), window))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(video(&self.picture, "Starting your share…")),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .p_2()
                    .child(button("put-back", "Put back").on_click(move |_, _, _| {
                        let _ = tx.send(ShareCommand::PopOut(false));
                    })),
            )
    }
}

/// A friend's share in its own window (or full screen), with its picture; Put back closes it.
pub(super) struct FriendWin {
    picture: Preview,
    title: SharedString,
    shell: gpui::WeakEntity<Shell>,
}

impl Render for FriendWin {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let shell = self.shell.clone();
        let full = window.is_fullscreen();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0011_111b))
            .text_color(rgb(pal().text))
            .child(crate::widgets::title_bar::title_bar(self.title.clone(), window))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .child(video(&self.picture, "Waiting for their picture…")),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .p_2()
                    .child(
                        button("friend-win-full", if full { "Exit full screen" } else { "Full screen" })
                            .on_click(|_, w, _| w.toggle_fullscreen()),
                    )
                    .child(button("friend-win-back", "Put back").on_click(move |_, _, cx| {
                        shell.update(cx, super::Shell::close_friend_win).ok();
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_slider_sets_the_gain_and_unmutes() {
        let ears = pf_core::Ears {
            share_muted: true,
            ..pf_core::Ears::default()
        };
        let e = with_share_volume(ears, -8.0);
        assert!((e.share_volume - db_gain(-8.0)).abs() < 1e-6 && !e.share_muted);
        assert!((with_share_volume(ears, 3.0).share_volume - 1.0).abs() < 1e-6);
        assert!(with_share_volume(ears, -90.0).share_volume.abs() < 1e-6);
    }
}

#[cfg(test)]
mod shell_tests {
    use gpui::TestAppContext;

    use super::super::harness::shell;
    use super::*;

    #[gpui::test]
    fn escape_and_a_click_outside_close_the_share_picker_and_the_camera_dialog(cx: &mut TestAppContext) {
        let h = shell("share-escape", false, cx);
        cx.update(super::super::shortcuts::bind_keys);
        // the dialogs are drawn in a room only
        h.room.send_modify(|r| r.phase = pf_core::Phase::Joined);
        h.window.update(cx, |s, _, _| s.entered = true).unwrap();
        cx.run_until_parked();
        // the capture task is a real thread: wait for what it says
        let settle = |cx: &mut TestAppContext, want: bool| {
            for _ in 0..400 {
                cx.run_until_parked();
                let open = h
                    .window
                    .update(cx, |s, _, _| {
                        s.share.vm.picker.is_some() || s.share.vm.camera_dialog.is_some()
                    })
                    .unwrap();
                if open == want {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            false
        };
        for open in [ShareCommand::OpenPicker, ShareCommand::OpenCamera] {
            let what = format!("{open:?}");
            h.window.update(cx, |s, _, _| s.share_cmd(open.clone())).unwrap();
            assert!(settle(cx, true), "{what} opens");
            cx.simulate_keystrokes(h.window.into(), "escape");
            assert!(settle(cx, false), "Escape closes after {what}");
            h.window.update(cx, |s, _, _| s.share_cmd(open.clone())).unwrap();
            assert!(settle(cx, true), "{what} opens again");
            let mut v = gpui::VisualTestContext::from_window(h.window.into(), cx);
            v.simulate_click(gpui::point(px(4.), px(300.)), gpui::Modifiers::none());
            assert!(settle(cx, false), "a click beside it closes after {what}");
        }
    }

    #[gpui::test]
    fn a_friends_camera_opens_full_screen_from_their_card_and_closes_when_it_goes(cx: &mut TestAppContext) {
        let h = shell("camera", false, cx);
        cx.run_until_parked();
        let bob = MemberId(2);
        h.window
            .update(cx, |s, _, cx| {
                assert!(s.camera_full_screen(&bob, cx).is_none(), "no camera, no button");
                let mut r = Remote::default();
                r.live.insert((bob.clone(), VideoKind::Camera), 1);
                s.set_remote(r, cx);
                assert!(s.camera_full_screen(&bob, cx).is_some());
                s.open_friend_win(bob.clone(), VideoKind::Camera, true, cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
        h.window
            .update(cx, |s, _, cx| s.set_remote(Remote::default(), cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
    }
}

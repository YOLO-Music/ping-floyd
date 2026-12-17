//! Screen share and camera (#1002): the Share screen and Camera toggles, the share picker, the camera dialog, your
//! share and camera on the stage, and the share's own window. Drawn from `ShareVm`; clicks send `ShareCommand`s.
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ObjectFit, ParentElement, Render, RenderImage, Role,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Toggled, Window, WindowBounds, WindowHandle,
    WindowOptions, div, img, prelude::*, px, rgb, size,
};
use pf_core::{CameraRes, ShareCommand, ShareCore, ShareFps, ShareRes, ShareVm, SourceId, SourceKind, SourceVm, Thumb};
use tokio::sync::mpsc;

use super::{Shell, button, pal};
use crate::capture::{Preview, Previews};

const LIVE: u32 = 0x00fa_777c;

/// What the shell keeps for screen share and camera.
pub(super) struct ShareView {
    tx: mpsc::UnboundedSender<ShareCommand>,
    vm: ShareVm,
    screen: Preview,
    camera: Preview,
    /// The picker's thumbnails, by source.
    thumbs: Vec<(SourceId, Arc<RenderImage>)>,
    popout: Option<WindowHandle<PopOut>>,
    /// The pop-out window is on its way (opening is async).
    opening: bool,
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
        Self {
            tx: core.commands,
            vm: ShareVm::default(),
            screen: None,
            camera: None,
            thumbs: Vec::new(),
            popout: None,
            opening: false,
        }
    }
}

fn picture(t: &Thumb) -> Option<Arc<RenderImage>> {
    let frame = gpui::ImageFrame::from_bgra(t.width, t.height, t.bgra.to_vec(), std::time::Duration::ZERO).ok()?;
    Some(Arc::new(RenderImage::from_frames([frame])))
}

/// A segment or chip: one of a set, its state on the surface.
fn choice(id: impl Into<SharedString>, label: impl Into<SharedString>, on: bool) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    div()
        .id(gpui::ElementId::Name(id.into()))
        .role(Role::RadioButton)
        .aria_label(label.clone())
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .focusable()
        .tab_stop(true)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(if on { pal().accent } else { pal().row }))
        .text_color(rgb(if on { 0x001e_1e2e } else { pal().text }))
        .child(label)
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
    div()
        .id(label)
        .role(Role::Dialog)
        .aria_label(label)
        .w(gpui::rems(660. / 16.))
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .bg(rgb(pal().panel))
        .rounded_md()
}

fn error(id: &'static str, e: Option<&String>) -> Option<gpui::Stateful<gpui::Div>> {
    e.map(|e| {
        div()
            .id(id)
            .role(Role::Alert)
            .text_color(rgb(pal().error))
            .child(e.clone())
    })
}

/// A video picture, or what to say instead.
fn video(p: &Preview, instead: &'static str) -> AnyElement {
    match p {
        Some(i) => img(i.clone())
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
    fn share_cmd(&self, c: ShareCommand) {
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
        self.share.vm = v;
        cx.notify();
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
            window.on_window_should_close(cx, move |_, _| {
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
                .bg(rgb(if on { LIVE } else { super::pal().row }))
                .child(crate::widgets::icon(
                    glyph,
                    20.,
                    rgb(if on { 0x001e_1f22 } else { super::pal().text }),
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

    /// Your share and your camera, above the messages while either is live.
    pub(super) fn render_stage(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let vm = &self.share.vm;
        if vm.screen.is_none() && vm.camera.is_none() {
            return None;
        }
        let mut stage = div().id("stage").h(gpui::rems(260. / 16.)).flex().gap_2();
        if let Some(s) = &vm.screen {
            let pop = if s.popped {
                button("put-back", "Put back").on_click(sends(cx, ShareCommand::PopOut(false)))
            } else {
                button("pop-out", "Pop out").on_click(sends(cx, ShareCommand::PopOut(true)))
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
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(div().flex_1().text_color(rgb(LIVE)).child(caption))
                            .child(pop)
                            .child(button("stop-sharing", "Stop sharing").on_click(sends(cx, ShareCommand::StopShare))),
                    )
                    .child(div().flex_1().min_h(px(0.)).bg(rgb(0x0011_111b)).child(picture)),
            );
        }
        if let Some(c) = &vm.camera {
            let mut bar = div().flex().gap_1().items_center().child(div().flex_1().child("You"));
            if c.can_flip {
                bar = bar.child(button("flip", "Flip").on_click(sends(cx, ShareCommand::FlipCamera)));
            }
            bar = bar.child(button("stop-camera", "Stop camera").on_click(sends(cx, ShareCommand::StopCamera)));
            stage = stage.child(
                div()
                    .id("your-camera")
                    .role(Role::Group)
                    .aria_label(format!("Your camera: {}", c.camera.name))
                    .w(gpui::rems(300. / 16.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(bar)
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .bg(rgb(0x0011_111b))
                            .child(video(&self.share.camera, "Starting camera…")),
                    ),
            );
        }
        Some(stage)
    }

    /// The share picker or the camera dialog, over the room.
    pub(super) fn render_share_dialogs(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let card = if self.share.vm.picker.is_some() {
            self.render_picker(cx)?
        } else {
            self.render_camera_dialog(cx)?
        };
        Some(
            div()
                .id("share-overlay")
                .occlude() // the room under it takes no clicks
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::rgba(0x0000_00aa))
                .child(card),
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
        let sound = div()
            .id("share-sound")
            .role(Role::Switch)
            .aria_label("Include computer sound")
            .aria_toggled(if o.sound { Toggled::True } else { Toggled::False })
            .focusable()
            .tab_stop(true)
            .flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .w(gpui::rems(34. / 16.))
                    .h(gpui::rems(18. / 16.))
                    .rounded_full()
                    .bg(rgb(if o.sound { pal().accent } else { pal().row }))
                    .flex()
                    .when(o.sound, gpui::Styled::justify_end)
                    .child(div().size(gpui::rems(18. / 16.)).rounded_full().bg(rgb(pal().text))),
            )
            .child(if o.sound {
                "Include computer sound: on"
            } else {
                "Include computer sound: off"
            })
            .on_click(sends(cx, ShareCommand::SetShareSound(!o.sound)));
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
                    cx,
                ))
                .child(list)
                .child(row("Resolution", res))
                .child(row("Frame rate", fps))
                .child(sound)
                .child(div().text_size(gpui::rems(12. / 16.)).child(
                    "Sends what your computer plays, without Ping Floyd's own sound, so friends don't hear themselves.",
                ))
                .children(error("share-error", p.error.as_ref()))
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
        let cams = d
            .cameras
            .iter()
            .enumerate()
            .map(|(i, c)| {
                choice(format!("cam-{i}"), c.name.clone(), d.selected.as_ref() == Some(&c.id))
                    .on_click(sends(cx, ShareCommand::PickCamera(c.id.clone())))
            })
            .collect::<Vec<_>>();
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
                    cx,
                ))
                .child(div().h(gpui::rems(300. / 16.)).bg(rgb(0x0011_111b)).child(preview))
                .child(row("Camera", cams))
                .child(row("Quality", res))
                .child(div().text_size(gpui::rems(12. / 16.)).child(
                    "A phone can be your camera too: on a Mac with an iPhone nearby it shows up here (Continuity \
                     Camera), or join the room from the phone's browser.",
                ))
                .children(error("camera-error", d.error.as_ref()))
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
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .child(div().flex_1().text_size(gpui::rems(18. / 16.)).child(title))
            .child(
                div()
                    .id(close_id)
                    .role(Role::Button)
                    .aria_label(format!("Close {}", title.to_lowercase()))
                    .focusable()
                    .tab_stop(true)
                    .px_2()
                    .child("×")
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
            .child(
                button(cancel_id, "Cancel")
                    .bg(rgb(pal().row))
                    .text_color(rgb(pal().text))
                    .on_click(sends(cx, cancel)),
            )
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

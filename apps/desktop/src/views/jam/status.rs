//! What is going on: transfers, sync, who plays for whom and jam voice.
use super::bar::btn;
use super::keymap::Do;
use super::model::RATE;
use super::{FOLD_W, JamView, keymap, u};
use crate::palette::pal;
use crate::widgets::MenuItem;
use crate::widgets::motion::{Enter, Motion as _, T_3};
use gpui::{
    ClickEvent, Context, CursorStyle, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, rgb,
};
use pf_core::jam::state::JamCmd;
use std::collections::BTreeSet;

pub(super) fn pct(p: Option<f32>) -> String {
    p.map_or_else(String::new, |p| format!(" {}%", (p * 100.).round()))
}

/// A ring's or the shimmer's moment, 0..1 over a second and a half.
pub(super) fn phase() -> f32 {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    (ms % 1500) as f32 / 1500.
}

impl JamView {
    /// Move N takes to Google Drive (with its progress and Cancel), and the takes the room won't take: Retry, Save to a
    /// file, Discard (#1007).
    #[allow(clippy::too_many_lines)] // one flat element tree
    pub(super) fn render_transfers(&self, cx: &mut Context<Self>) -> Option<crate::widgets::motion::Eased> {
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        if let Some(m) = self.vm.moving {
            let line = if m.cancel {
                "Stopping after this take…".to_owned()
            } else {
                format!("Moving take {} of {} to Google Drive…", m.at, m.total)
            };
            rows.push(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .id("jam-moving")
                            .role(Role::Status)
                            .aria_label(line.clone())
                            .child(line),
                    )
                    .when(!m.cancel, |d| {
                        d.child(
                            btn("jam-move-cancel", "Cancel", "Cancel moving takes to Google Drive")
                                .on_click(cx.listener(|s, _, _, _| s.send(JamCmd::CancelMove))),
                        )
                    })
                    .into_any_element(),
            );
        } else if let Some(n) = self.vm.open.as_ref().map(|o| o.movable).filter(|n| *n > 0)
            && !self.read_only()
        {
            let label = if n == 1 {
                "Move 1 take to Google Drive".to_owned()
            } else {
                format!("Move {n} takes to Google Drive")
            };
            rows.push(
                btn("jam-move-drive", label.clone(), &label)
                    .on_click(cx.listener(|s, _, _, _| s.send(JamCmd::MoveToDrive)))
                    .into_any_element(),
            );
        }
        let n = self.xfer.loading.len();
        if n > 0 {
            let w = if n == 1 { "take" } else { "takes" };
            let list = self.xfer.chip.clone();
            rows.push(
                div()
                    .id("jam-loading")
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{n} {w} still loading: list them")))
                    .focusable()
                    .tab_stop(true)
                    .cursor(CursorStyle::PointingHand)
                    .child(format!("{n} {w} still loading"))
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        let me = cx.weak_entity();
                        let items = list
                            .iter()
                            .map(|(key, name, p, at)| {
                                let (me, key, at) = (me.clone(), key.clone(), *at);
                                MenuItem::new(name.clone(), move |_, cx| {
                                    me.update(cx, |s, cx| {
                                        s.sel = BTreeSet::from([key.clone()]);
                                        s.link_sel();
                                        s.geo.x0 = (at - s.geo.width / s.geo.pps * RATE / 4.).max(0.);
                                        cx.notify();
                                    })
                                    .ok();
                                })
                                .hint(p.map_or_else(|| "…".to_owned(), |p| format!("{}%", (p * 100.).round())))
                            })
                            .collect();
                        s.open_menu("Still loading", e.position(), items, w, cx);
                    }))
                    .into_any_element(),
            );
        }
        for t in &self.vm.transfers {
            if let Some(blob) = t.id.strip_prefix("fetch:") {
                // a download that stalled or failed: its words, and Retry
                let blob = blob.to_owned();
                rows.push(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(div().child(format!("{}: {}", t.name, t.error.clone().unwrap_or_default())))
                        .child(
                            btn(
                                SharedString::from(format!("jam-retry-fetch-{blob}")),
                                "Retry",
                                "Download this file again",
                            )
                            .on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::RetryFetch(blob.clone())))),
                        )
                        .into_any_element(),
                );
                continue;
            }
            let Some(id) = t.id.parse::<i64>().ok() else { continue };
            let name = self.transfer_name(t);
            let mut row = div().flex().gap_2().items_center().child(div().child(match &t.error {
                Some(e) => format!("{name}: {e}"),
                None => format!("{} {name}…", if t.up { "Uploading" } else { "Downloading" }),
            }));
            if t.error.is_some() {
                row = row.child(
                    btn(
                        SharedString::from(format!("jam-retry-{id}")),
                        "Retry",
                        "Upload this take again",
                    )
                    .on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::Retry(id)))),
                );
                if let Some(path) = t.path.clone() {
                    let name = t.name.clone();
                    row = row.child(
                        btn(
                            SharedString::from(format!("jam-save-{id}")),
                            "Save to a file",
                            "Save this take to a file",
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            let (path, name) = (path.clone(), name.clone());
                            cx.spawn(async move |this, cx| {
                                let said = match crate::jam_export::save_file(path, &name, cx).await {
                                    Ok(Some(to)) => format!("Saved to {}.", to.display()),
                                    Ok(None) => return,
                                    Err(e) => e,
                                };
                                let _ = this.update(cx, |s, cx| {
                                    s.status = Some(said);
                                    cx.notify();
                                });
                            })
                            .detach();
                        })),
                    );
                }
                row = row.child(
                    btn(
                        SharedString::from(format!("jam-discard-{id}")),
                        "Discard",
                        "Discard this take",
                    )
                    .on_click(cx.listener(move |s, _, _, _| s.send(JamCmd::Discard(id)))),
                );
            }
            rows.push(row.into_any_element());
        }
        (!rows.is_empty()).then(|| {
            div()
                .id("jam-transfers")
                .enter(Enter::RISE, T_3)
                .role(Role::Group)
                .aria_label("Transfers")
                .flex()
                .flex_col()
                .gap_1()
                .px_2()
                .py_1()
                .text_color(rgb(pal().muted))
                .children(rows)
        })
    }

    pub(super) fn render_status(&self) -> Option<crate::widgets::motion::Eased> {
        let o = self.vm.open.as_ref();
        let mut lines: Vec<String> = Vec::new();
        lines.extend(self.status.clone());
        lines.extend(self.vm.status.clone());
        if o.is_some_and(|o| o.offline) {
            lines.push("Offline: edits wait for the room.".into());
        }
        let taken = self.taken_over();
        lines.extend(taken.clone());
        for l in o.map_or(&[][..], |o| o.locks.as_slice()) {
            if !l.mine {
                if taken.is_none() {
                    lines.push(format!("{} is recording.", l.name));
                }
            } else if self.vm.rec_muted {
                lines.push("You are recording: muted in voice while recording.".into());
            }
        }
        (!lines.is_empty()).then(|| {
            let line = lines.join("  ·  ");
            div()
                .id("jam-status")
                .enter(Enter::RISE, T_3)
                .role(Role::Status)
                .aria_label(line.clone())
                .px_2()
                .text_size(u(11.))
                .text_color(rgb(pal().muted))
                .child(line)
        })
    }

    #[allow(clippy::too_many_lines)] // the control bar: one flat row
    /// The room clock, the group click's tempo and the room's note: its own quiet spot over the track heads, where it
    /// moves nothing.
    pub(super) fn sync_status(&self) -> String {
        (self.vm.together.sync_ms).map_or("Syncing the clock…".to_owned(), |ms| {
            format!("Clock in sync ±{ms} ms")
        })
    }

    fn together_status(&self) -> String {
        let t = &self.vm.together;
        let tempo = t.click.as_ref().map(|k| format!("{} BPM, {}/4", k.bpm, k.beats));
        [tempo, t.note.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// Plays for; then the Join offer and jam voice.
    pub(super) fn render_together(
        &self,
        cx: &mut Context<Self>,
    ) -> (Option<gpui::Stateful<gpui::Div>>, Vec<gpui::AnyElement>) {
        let (mut plays_for, mut out) = (None, vec![]);
        if let Some((song, text)) = &self.join_offer {
            let song = song.clone();
            out.push(
                div()
                    .flex_none()
                    .max_w(u(180.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(u(12.))
                    .child(text.clone())
                    .into_any_element(),
            );
            out.push(
                btn("jam-join", "Join", "Open the song and play it with everyone")
                    .flex_none()
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.join(song.clone(), cx);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        // Plays for (the Song strip's picker too, in the mixer): Everyone makes the transport's Play a play for the voice channel
        if let Some(v) = self.player.mixer_vms().map(|v| v.borrow().clone()) {
            let this = cx.weak_entity();
            if let Some(text) = v.in_sync.clone() {
                let note = div().flex_none().text_xs().text_color(rgb(pal().muted)).child(text);
                out.push(note.into_any_element());
            }
            plays_for = Some(crate::mixer::plays_for_picker("jam-plays-for", &v, move |p, _, cx| {
                this.update(cx, |s, cx| s.pick_plays_for(p, cx)).ok();
            }));
        }
        if self.room_width() >= FOLD_W {
            out.extend(self.voice_button(cx));
        }
        (plays_for, out)
    }

    /// The tracks' corner: the room clock, "Saving…" and what changed since you were here.
    pub(super) fn render_corner(&self, cx: &mut Context<Self>) -> gpui::Div {
        let open = self.vm.open.as_ref();
        let (news, pending) = open.map_or((0, 0), |o| (o.news.len(), o.pending));
        let line = if pending > 0 {
            "Saving…".to_owned()
        } else {
            self.together_status()
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .w_full()
            .gap(u(2.))
            .child(
                div()
                    .id("jam-together-status")
                    .role(Role::Status)
                    .aria_label(line.clone())
                    .w_full()
                    .truncate()
                    .child(line),
            )
            .children((news > 0).then(|| {
                btn(
                    "jam-news",
                    format!("{news} new"),
                    &keymap::tip(cx, "Step through what changed since you were here", Do::NextChange),
                )
                .py_0()
                .on_click(cx.listener(|s, _, _, cx| s.next_change(cx)))
            }))
    }
}

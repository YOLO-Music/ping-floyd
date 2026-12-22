//! The Song strip (#1134, parity rows 199-201, today's `songStrip`/`trackStrip`): the backing track, after the
//! inputs. Load an audio file, play and pause, seek, loop, its volume and meter, remove. pf-engine plays it on the
//! monitor pair (`Request::Backing`), Hear or not; it comes back paused after a restart, with its loop and volume.
use std::path::PathBuf;
use std::time::Instant;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled, Window, div, px,
    rgb,
};
use pf_core::{PlaysFor, Storage as _};
use pf_engine::Request;

use super::meter::Meter;
use super::{LIT, MixerWindow, chip, lamp, look, strip, x_chip};
use crate::palette::pal;
use crate::widgets::fader::{FADER_H, FLOOR_DB, fader, scale};
use crate::widgets::{Slider, slider};

/// Where the backing track is kept.
const KEY: &str = "backingTrack";
/// The fader's top, as the inputs' without a Low latency strip.
const TOP_DB: f64 = 6.0;
const RATE: f64 = 48_000.0;

/// What's kept: the file, its loop and its volume (never whether it played: it comes back paused).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Saved {
    path: PathBuf,
    #[serde(rename = "loop", default)]
    looped: bool,
    #[serde(rename = "gainDb", default)]
    gain_db: f64,
}

/// The Song strip's state in the mixer window.
#[derive(Default)]
pub(crate) struct Song {
    saved: Option<Saved>,
    /// The engine's playhead, length, status and peak this frame.
    pub(super) now: pf_engine::Backing,
    pub(super) meter: Meter,
}

/// `m:ss`.
fn clock(samples: u64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // whole seconds, positive
    let s = (samples as f64 / RATE) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

impl MixerWindow {
    /// At the window's opening: the kept backing track, loaded paused unless the engine has it already.
    pub(super) fn song_open(&mut self) {
        self.song.saved = self.saved.get(KEY).and_then(|t| serde_json::from_str(&t).ok());
        let now = self.backing();
        if self.song.saved.is_some() && now.len == 0 && !now.loading {
            self.song_load();
        }
    }

    fn backing(&self) -> pf_engine::Backing {
        self.engine.client().map_or_else(Default::default, |c| c.backing())
    }

    fn backing_send(&self, r: &Request) {
        if let Some(c) = self.engine.client() {
            c.send(r);
        }
    }

    /// The kept file into the engine, paused at its top.
    fn song_load(&self) {
        let Some(s) = &self.song.saved else { return };
        self.backing_send(&Request::Backing {
            path: Some(s.path.clone()),
        });
        self.song_set(false);
    }

    /// Its transport and level to the engine, and kept.
    fn song_set(&self, playing: bool) {
        let Some(s) = &self.song.saved else { return };
        #[allow(clippy::cast_possible_truncation)] // a gain
        let gain = 10f64.powf(s.gain_db / 20.0) as f32;
        self.backing_send(&Request::BackingSet {
            playing,
            looped: s.looped,
            gain: if s.gain_db <= FLOOR_DB { 0.0 } else { gain },
        });
        if let Ok(t) = serde_json::to_string(s) {
            self.saved.set(KEY, &t);
        }
    }

    /// The meter and playhead, at the window's 30 Hz.
    pub(super) fn song_tick(&mut self, now: Instant, calm: bool) {
        self.song.now = self.backing();
        self.song.meter.feed(self.song.now.peak, now, calm);
    }

    /// + Backing track: the file picker; the file loads paused.
    fn pick_backing(cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Load".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |m, cx| {
                m.song.saved = Some(Saved {
                    path,
                    looped: false,
                    gain_db: 0.0,
                });
                m.song_load();
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_backing(&mut self) {
        self.song.saved = None;
        self.saved.remove(KEY);
        self.backing_send(&Request::Backing { path: None });
    }

    /// The Song strip: shown with a Low latency input or a backing track (else it would be an empty column).
    #[allow(clippy::too_many_lines)] // one strip's element tree, top to bottom
    pub(super) fn render_song(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let low = self.vm.strips.iter().any(|s| s.low_latency);
        if !low && self.song.saved.is_none() {
            return None;
        }
        let this = cx.weak_entity();
        let b = self.song.now;
        let mut col = div()
            .id("song-strip")
            .role(Role::Group)
            .aria_label("Song")
            .w(px(strip::WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded(px(10.))
            .bg(rgb(pal().panel))
            .border_1()
            .border_color(rgb(look::line()))
            .child(
                div()
                    .text_size(gpui::rems(13. / 16.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Song"),
            );
        // Plays for: who hears the backing track and the jam song (main #733), not saved
        let t = this.clone();
        let picker = plays_for_picker("song-plays-for", &self.vm, move |p, _, cx| {
            t.update(cx, |m, _| m.send(pf_core::MixerCommand::PlaysFor(p))).ok();
        });
        // under it, how much later the song goes (Into the call)
        let send = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(picker)
            .children(self.vm.in_sync.clone().map(|text| {
                div()
                    .text_size(gpui::rems(11. / 16.))
                    .text_color(rgb(pal().muted))
                    .child(text)
            }));
        let Some(s) = self.song.saved.clone() else {
            return Some(
                col.child(
                    chip("backing-add", "Load a backing track".into(), "＋ Backing track".into())
                        .on_click(cx.listener(|_, _, _, cx| Self::pick_backing(cx))),
                )
                .child(send)
                .into_any_element(),
            );
        };
        let name = s
            .path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let muted = |t: String| {
            div()
                .text_color(rgb(pal().muted))
                .text_size(gpui::rems(11. / 16.))
                .child(t)
        };
        col = col.child(div().truncate().child(name.clone()));
        if b.failed {
            col = col.child(muted(format!(
                "Couldn't play {name}: is it an audio file under 20 minutes?"
            )));
        } else if b.loading {
            col = col.child(muted("Loading…".into()));
        }
        let (playing, looped) = (b.playing, s.looped);
        let play = div()
            .id("backing-play")
            .role(Role::Button)
            .aria_label(if playing {
                "Pause the backing track"
            } else {
                "Play the backing track"
            })
            .focusable()
            .tab_stop(true)
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(rgb(look::well_color()))
            .hover(|d| d.border_color(rgb(LIT)))
            .border_1()
            .border_color(rgb(look::line()))
            .child(crate::widgets::icon(
                if playing { "pause" } else { "play" },
                14.,
                rgb(pal().text),
            ))
            // nothing to play until it's decoded (a Play then would be undone by the next loop or level change)
            .when(b.loading || b.len == 0, |d| d.opacity(0.45))
            .on_click(cx.listener(move |m, _, _, cx| {
                if m.song.now.len > 0 {
                    m.song_set(!playing);
                    cx.notify();
                }
            }));
        let lp = lamp("backing-loop", "Loop the backing track".into(), "Loop", looped, LIT).on_click(cx.listener(
            move |m, _, _, cx| {
                if let Some(s) = m.song.saved.as_mut() {
                    s.looped = !looped;
                }
                m.song_set(playing);
                cx.notify();
            },
        ));
        let rm = x_chip("backing-remove", "Remove the backing track".into()).on_click(cx.listener(|m, _, _, cx| {
            m.remove_backing();
            cx.notify();
        }));
        col = col
            .child(div().flex().items_center().gap_1().child(play).child(lp).child(rm))
            .child(send);
        let t = this.clone();
        #[allow(clippy::cast_precision_loss)] // samples, far below 2^52
        let (pos, len) = (b.pos as f64, b.len as f64);
        col = col
            .child(
                slider(
                    "backing-seek",
                    "Backing track position",
                    pos,
                    Slider {
                        min: 0.0,
                        max: len.max(1.0),
                        step: 5.0 * RATE,
                    },
                    move |v, _, cx| {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // samples, positive
                        let to = v.max(0.0) as u64;
                        t.update(cx, |m, _| m.backing_send(&Request::BackingSeek { to })).ok();
                    },
                    window,
                    cx,
                )
                .w_full()
                .h(px(12.)),
            )
            .child(muted(format!("{} / {}", clock(b.pos), clock(b.len))));
        let t = this.clone();
        let text = crate::views::ears::db_text(s.gain_db as f32);
        let level = div()
            .flex()
            .flex_shrink(super::look::FADER_YIELDS)
            .gap(px(look::FADER_GAP))
            .h(px(FADER_H))
            .min_h(px(crate::widgets::fader::FADER_MIN))
            .child(fader(
                "backing-fader",
                "Backing track volume",
                s.gain_db.max(FLOOR_DB),
                TOP_DB,
                &text,
                None,
                LIT,
                move |v, _, cx| {
                    t.update(cx, |m, cx| {
                        if let Some(s) = m.song.saved.as_mut() {
                            s.gain_db = v;
                        }
                        m.song_set(m.song.now.playing);
                        cx.notify();
                    })
                    .ok();
                },
                window,
                cx,
            ))
            .child(scale(TOP_DB))
            .child(look::meter(
                "backing-meter",
                "Backing track level".into(),
                self.song.meter.now_db,
                self.song.meter.held_db,
                self.song.meter.clipping(Instant::now()),
                TOP_DB,
                look::METER_W,
                FADER_H,
            ));
        col = col.child(div().flex_1()).child(level).child(muted(text));
        // it plays with every Hear off: playing along needs your own strip heard too (today's hint)
        if !self.vm.strips.iter().any(|s| s.listen) {
            col = col.child(muted("Turn on Hear on your strip to play along.".into()));
        }
        Some(
            col.when(b.failed, |d| d.border_color(rgb(super::RED)))
                .into_any_element(),
        )
    }
}

/// The Song's Plays for picker (today's `playsForPick`, main #733), the same in the Song strip and the jam bar: three
/// icon choices, the picked one lit. Into the call needs a Low latency strip, Everyone a voice channel; `pick` is told
/// only of one that can be.
pub(crate) fn plays_for_picker(
    id: &'static str,
    vm: &pf_core::MixerVm,
    pick: impl Fn(PlaysFor, &mut Window, &mut gpui::App) + Clone + 'static,
) -> gpui::Stateful<gpui::Div> {
    let choices = [
        (PlaysFor::Me, "Just me", "headphones", true, "Only you hear the song"),
        (
            PlaysFor::Call,
            "Into the call",
            "audio-lines",
            vm.can_play_call,
            if vm.can_play_call {
                "Friends hear your copy through the call, delayed by your interface's round trip (a few ms), in line with your playing"
            } else {
                "Needs a Low latency input"
            },
        ),
        (
            PlaysFor::Everyone,
            "Everyone",
            "users",
            vm.can_play_all,
            if vm.can_play_all {
                "Each app in your voice channel plays its own copy, in sync: Play starts it for all"
            } else {
                "Join a voice channel first"
            },
        ),
    ];
    let mut row = div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label("Song plays for")
        .flex()
        .gap_1();
    for (i, (p, name, ic, ok, tip)) in choices.into_iter().enumerate() {
        let on = vm.plays_for == p;
        let pick = pick.clone();
        row = row.child(
            div()
                .id((id, i))
                .role(Role::RadioButton)
                .aria_label(format!("{name}: {tip}"))
                .aria_toggled(if on {
                    accesskit::Toggled::True
                } else {
                    accesskit::Toggled::False
                })
                .focusable()
                .tab_stop(ok)
                .flex_1()
                .min_w(px(0.))
                .h(px(look::LAMP_H))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(if on {
                    look::tint(LIT, 0.6)
                } else {
                    rgb(look::line()).into()
                })
                .when(on, |d| d.bg(look::tint(LIT, 0.28)))
                .when(!ok, |d| d.opacity(0.4))
                .focus_visible(|s| s.shadow(vec![look::ring()]))
                // icon-only choices: the name and why one is off show on hover
                .tooltip(crate::views::people::tip(format!("{name}: {tip}")))
                .child(crate::widgets::icon(
                    ic,
                    14.,
                    rgb(if on { look::lamp_text(LIT) } else { pal().muted }),
                ))
                .when(ok, |d| d.on_click(move |_, w, cx| pick(p, w, cx))),
        );
    }
    row
}

#[cfg(test)]
mod tests {
    use super::{Saved, clock};

    #[test]
    fn the_kept_track_reads_todays_keys_and_the_clock_is_m_ss() {
        let s: Saved = serde_json::from_str(r#"{"path":"/a/b.wav","loop":true,"gainDb":-6}"#).unwrap();
        assert!(s.looped && (s.gain_db + 6.0).abs() < 1e-9);
        assert_eq!(clock(48_000 * 75), "1:15");
        assert_eq!(clock(0), "0:00");
    }
}

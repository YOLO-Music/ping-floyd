//! What the app holds to send again when the engine restarts.

use super::State;
use crate::host::set_state;
use crate::shm::{DEVICE_CLOSED, DEVICE_OPENING};
use crate::wire::{self, MAX_MESSAGE, Request, StripSpec};
use pf_audio::MAX_STRIPS;
use pf_plugins::PluginState;

/// Whether strips this big still go to a restarted engine in one message.
pub(super) fn fits(strips: &[StripSpec]) -> Result<(), String> {
    let len = serde_json::to_vec(strips).map_err(|e| e.to_string())?.len();
    if len + 64 > MAX_MESSAGE {
        return Err(format!(
            "the strips' plug-in states come to {} MB, over the {} MB a restart can send",
            len >> 20,
            MAX_MESSAGE >> 20
        ));
    }
    Ok(())
}

impl State {
    /// `Shared::device` for an engine that starts now.
    pub(super) fn device_at_start(&self) -> u32 {
        if self.device.is_some() {
            DEVICE_OPENING
        } else {
            DEVICE_CLOSED
        }
    }

    /// Refuses what the engine couldn't take again after a restart.
    pub(super) fn admits(&self, request: &Request) -> Result<(), String> {
        match request {
            Request::Strips { strips } if strips.len() > MAX_STRIPS => Err(format!("more than {MAX_STRIPS} strips")),
            Request::Aux { slot, .. } if *slot >= crate::AUX => Err(format!("aux slots are 0 to {}", crate::AUX - 1)),
            Request::Place { insert: Some(_), .. } => {
                let mut next = self.clone();
                next.apply(request);
                fits(&next.strips)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn apply(&mut self, request: &Request) {
        match request {
            Request::Open { .. } | Request::OpenInput { .. } => self.device = Some(request.clone()),
            Request::Close => self.device = None,
            Request::Devices { .. } => self.list = Some(request.clone()),
            Request::Strips { strips } => self.strips.clone_from(strips),
            Request::Mix { strip, mix } => {
                if let Some(s) = self.strips.get_mut(*strip) {
                    s.mix = *mix;
                }
            }
            Request::Monitor { on, first_output } => self.monitor = Some((*on, *first_output)),
            Request::Protect { on } => self.protect = Some(*on),
            Request::Direct { on } => self.direct = Some(*on),
            Request::TrackSend { on } => self.track_send = Some(*on),
            Request::SongOut { gain } => self.song_out = Some(*gain),
            Request::Gate { strip, gate } => {
                if let Some(s) = self.strips.get_mut(*strip) {
                    s.gate = Some(*gate);
                }
            }
            Request::Place { strip, slot, insert } => {
                if let Some(s) = self.strips.get_mut(*strip).filter(|_| *slot < pf_audio::SLOTS) {
                    if s.slots.len() <= *slot {
                        s.slots.resize(*slot + 1, None);
                    }
                    s.slots[*slot].clone_from(insert);
                }
            }
            Request::Bypass { strip, slot, on } => {
                if let Some(s) = self.slot(*strip, *slot) {
                    s.bypass = *on;
                }
            }
            Request::Reorder { strip, order } => {
                let valid = order.len() == pf_audio::SLOTS && {
                    let mut seen = [false; pf_audio::SLOTS];
                    order
                        .iter()
                        .all(|&i| i < pf_audio::SLOTS && !std::mem::replace(&mut seen[i], true))
                };
                if let Some(s) = self.strips.get_mut(*strip).filter(|_| valid) {
                    s.slots.resize(pf_audio::SLOTS.max(s.slots.len()), None);
                    let mut old: Vec<_> = s.slots.drain(..pf_audio::SLOTS).collect();
                    let rest = std::mem::take(&mut s.slots);
                    s.slots = order.iter().map(|&i| old[i].take()).chain(rest).collect();
                }
            }
            Request::Move { from, to } => {
                let ok = |(s, k): (usize, usize)| s < self.strips.len() && k < pf_audio::SLOTS;
                if ok(*from) && ok(*to) {
                    for (s, _) in [from, to] {
                        let slots = &mut self.strips[*s].slots;
                        slots.resize(pf_audio::SLOTS.max(slots.len()), None);
                    }
                    let a = self.strips[from.0].slots[from.1].take();
                    let b = std::mem::replace(&mut self.strips[to.0].slots[to.1], a);
                    self.strips[from.0].slots[from.1] = b;
                }
            }
            Request::JamSong { .. } => self.jam_song = Some(request.clone()),
            Request::JamLoop { .. } => self.jam_loop = Some(request.clone()),
            Request::JamClick { .. } => self.jam_click = Some(request.clone()),
            Request::Aux { slot, source } => {
                if let Some(s) = self.aux.get_mut(*slot) {
                    s.clone_from(source);
                }
            }
            Request::Output { output } => self.output.clone_from(output),
            Request::JamGroupClick { .. } => self.jam_group = Some(request.clone()),
            Request::Backing { .. } => self.backing = Some(request.clone()),
            Request::BackingSet { looped, gain, .. } => {
                self.backing_set = Some(Request::BackingSet {
                    playing: false,
                    looped: *looped,
                    gain: *gain,
                });
            }
            // a restart ends a take: it isn't armed again, but its files are closed for it ([`crate::jam::recover`])
            Request::JamArm { takes, .. } => {
                self.jam_takes.retain(|p| crate::jam::rec_file(p).exists());
                self.jam_takes.extend(takes.iter().map(|t| t.path.clone()));
            }
            Request::JamRecord { .. }
            | Request::OpenEditor { .. }
            | Request::Measure { .. }
            | Request::JamPlay { .. }
            | Request::JamPlayAt { .. }
            | Request::JamStop
            | Request::JamKey { .. }
            | Request::JamKeysUp
            | Request::JamSeek { .. }
            | Request::BackingSeek { .. } => {}
        }
    }

    pub(super) fn slot(&mut self, strip: usize, slot: usize) -> Option<&mut wire::SlotSpec> {
        self.strips.get_mut(strip)?.slots.get_mut(slot)?.as_mut()
    }

    /// Everything, in the order the engine builds it once: the strips, the monitor, the sides, then the device.
    pub(super) fn requests(&self) -> Vec<Request> {
        let mut all: Vec<Request> = self.list.iter().cloned().collect();
        all.push(Request::Strips {
            strips: self.strips.clone(),
        });
        if let Some((on, first_output)) = self.monitor {
            all.push(Request::Monitor { on, first_output });
        }
        if let Some(on) = self.protect {
            all.push(Request::Protect { on });
        }
        if let Some(on) = self.direct {
            all.push(Request::Direct { on });
        }
        if let Some(on) = self.track_send {
            all.push(Request::TrackSend { on });
        }
        if let Some(gain) = self.song_out {
            all.push(Request::SongOut { gain });
        }
        for (slot, source) in self.aux.iter().enumerate().filter(|(_, s)| s.is_some()) {
            all.push(Request::Aux {
                slot,
                source: source.clone(),
            });
        }
        if self.output.is_some() {
            all.push(Request::Output {
                output: self.output.clone(),
            });
        }
        all.extend(self.device.clone());
        all.extend(self.jam_song.clone());
        all.extend(self.jam_loop.clone());
        all.extend(self.jam_click.clone());
        all.extend(self.jam_group.clone());
        all.extend(self.backing.clone());
        all.extend(self.backing_set.clone());
        all
    }

    /// Keeps a plug-in state the engine reported for strip `id` (at `strip` then; strips made without ids go by that),
    /// wherever it is now, unless the slot holds another plug-in by now, or it would make
    /// the restart's state too big to send.
    pub(super) fn keep_state(
        &mut self,
        (id, strip): (u32, usize),
        slot: usize,
        uid: &str,
        state: &PluginState,
    ) -> Result<(), String> {
        let strip = if self.strips.get(strip).is_some_and(|s| s.id == id) {
            strip
        } else {
            self.strips.iter().position(|s| s.id == id).unwrap_or(usize::MAX) // gone: no strip
        };
        let Some(s) = self.slot(strip, slot).filter(|s| s.uid == uid) else {
            return Ok(());
        };
        let was = s.insert.clone();
        set_state(&mut s.insert, state);
        let fit = fits(&self.strips);
        if fit.is_err()
            && let Some(s) = self.slot(strip, slot)
        {
            s.insert = was;
        }
        fit
    }
}

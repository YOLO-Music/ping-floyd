//! Each request from the app, handled.

use super::{Host, set_state};
use crate::edge::AUX;

use crate::shm::{DEVICE_CLOSED, DEVICE_OPENING, DEVICE_RUNNING};
use crate::wire::{self, InputSpec, Request};
use pf_audio::{Command, StripIndex};

use std::sync::Arc;
use std::sync::atomic::Ordering::{Relaxed, Release};

impl Host {
    pub(super) fn handle_message(&mut self, message: Result<Request, String>) {
        match message {
            Ok(request) => self.handle(request),
            Err(reason) => self.fail("request", None, reason),
        }
    }

    pub(super) fn handle(&mut self, request: Request) {
        match request {
            Request::Devices { backend } => self.slow(|h| h.devices(backend)),
            Request::Open { device } => self.opens(|h| h.open(&device)),
            Request::OpenInput { input } => self.opens(|h| h.open_input(&input)),
            Request::Measure { output, input } => {
                if self.run.is_some() {
                    self.probe.ask(output, input);
                    self.measuring = true;
                } else {
                    self.fail("measure", None, "no device is open".into());
                }
            }
            Request::Close => {
                self.opening = None;
                self.shared.device.store(DEVICE_CLOSED, Release);
                self.slow(Self::close);
            }
            Request::Strips { strips } => {
                self.cuts = self.next_cuts.try_recv().unwrap_or_default();
                self.set_strips(strips);
            }
            Request::Mix { strip, mix } => {
                if let Some(s) = self.strips.get_mut(strip) {
                    s.mix = mix;
                    self.send(Command::Mix {
                        strip: StripIndex(strip),
                        mix: mix.to_mix(),
                    });
                }
            }
            Request::Gate { strip, gate } => self.gate(strip, gate),
            Request::Protect { on } => {
                self.protect = on;
                self.send(Command::Protect { on });
            }
            Request::TrackSend { on } => self.track_send.on.store(on, Relaxed),
            Request::SongOut { gain } => {
                let gain = if gain.is_finite() { gain.clamp(0.0, 2.0) } else { 1.0 };
                self.song_out.store(gain.to_bits(), Relaxed);
            }
            Request::Direct { on } => {
                self.direct = on;
                self.send(Command::Direct { on });
            }
            Request::Monitor { on, first_output } => {
                self.monitor = (on, first_output);
                self.send_monitor();
            }
            Request::Aux { slot, source } => {
                if slot >= AUX {
                    return self.fail("aux", None, format!("aux slots are 0 to {}", AUX - 1));
                }
                self.aux[slot] = source;
                self.reopened[slot] = None; // picked again: a later stop is reopened once more
                self.slow(|h| h.start_aux(slot, None));
            }
            Request::Output { output } => {
                self.output = output;
                self.slow(Self::start_output);
            }
            Request::Place { strip, slot, insert } => self.place(strip, slot, insert),
            Request::Bypass { strip, slot, on } => self.bypass(strip, slot, on),
            Request::OpenEditor { strip, slot } => self.open_editor(strip, slot),
            Request::Reorder { strip, order } => self.reorder(strip, &order),
            Request::Move { from, to } => self.move_slots(from, to),
            Request::JamSong { .. }
            | Request::JamPlay { .. }
            | Request::JamPlayAt { .. }
            | Request::JamGroupClick { .. }
            | Request::JamStop
            | Request::JamKey { .. }
            | Request::JamKeysUp
            | Request::JamSeek { .. }
            | Request::JamLoop { .. }
            | Request::JamClick { .. }
            | Request::JamRecord { .. } => self.jam.request(request),
            Request::Backing { path } => self.backing.load(path, &self.shared),
            Request::BackingSet { playing, looped, gain } => self.backing.set(playing, looped, gain),
            Request::BackingSeek { to } => self.backing.seek(to, &self.shared),
            // its plug-ins load here: marked slow, so the watchdog gives a heavy one its time
            Request::JamRender(r) => self.slow(|h| h.render(r)),
            Request::JamArm { mut takes, adjust } => {
                // a group's rack has no input of its own: its dry copy would be the device's first one
                let groups = |i: usize| self.strips.get(i).is_some_and(|s| matches!(s.input, InputSpec::Bus(_)));
                let asked = takes.len();
                takes.retain(|t| !(t.dry && groups(t.strip)));
                if takes.len() < asked {
                    self.fail("arm", None, "a track group's rack has no dry signal to record".into());
                }
                let strips = &self.strips;
                let mono = |i: usize| strips.get(i).is_some_and(|s| matches!(s.input, InputSpec::Mono(_)));
                // a strip on a running aux source comes in through it (a silent slot: as the device, nothing to place)
                let (sides, block) = (&self.sides, self.run.as_ref().map_or(0, |r| r.block));
                let aux = |i: usize| match strips.get(i)?.input {
                    InputSpec::Aux(k) => sides.get(k)?.as_ref().map(|s| s.delay(block)),
                    _ => None,
                };
                self.jam.arm(takes, adjust, mono, aux);
            }
        }
    }

    /// A rebounce: a second instance of each plug-in on the strip, with the live one's state now, run apart.
    pub(super) fn render(&mut self, r: wire::JamRender) {
        crate::render::mark_started(&r.out); // before any plug-in loads: one that crashes the engine ends this one
        let Some(strip) = self.strips.get(r.strip) else {
            return crate::render::refuse(&r.out, "That track has no rack.");
        };
        let token = Arc::new(());
        let (mut instances, mut chain) = (Vec::new(), Vec::new());
        for (k, spec) in strip.slots.iter().enumerate() {
            let Some(spec) = spec.as_ref().filter(|s| !s.bypass) else {
                continue;
            };
            if spec.insert.is_instrument() {
                drop(chain); // as below
                return crate::render::refuse(&r.out, "An instrument plays notes: there's no take to rebounce.");
            }
            let mut insert = spec.insert.clone();
            let live = self.live.get(r.strip).and_then(|l| l.get(k)?.as_ref());
            if let Some(state) = live.filter(|s| s.uid == spec.uid).and_then(|s| s.instance.state()) {
                set_state(&mut insert, &state);
            }
            let made = self.load(&insert).and_then(|mut i| {
                let p = i.activate(token.clone())?;
                Ok((i, p))
            });
            match made {
                Ok((i, p)) => {
                    instances.push(i);
                    chain.push(p);
                }
                Err(e) => {
                    drop(chain); // the processors before their instances
                    return crate::render::refuse(&r.out, &format!("{} won't load for a rebounce: {e}", spec.name));
                }
            }
        }
        self.renders.push(crate::render::start(r, instances, token, chain));
    }

    /// Runs `f` marked slow, so the watchdog gives a driver's open or close its time.
    pub(super) fn slow(&mut self, f: impl FnOnce(&mut Self)) {
        self.shared.slow.store(1, Release);
        f(self);
        self.shared.unmark(&self.shared.slow);
    }

    /// Opens a device with `f`, telling the app meanwhile and how it went.
    fn opens(&mut self, f: impl FnOnce(&mut Self)) {
        self.shared.device.store(DEVICE_OPENING, Release);
        self.slow(f);
        let next = |m: &Result<Request, String>| matches!(m, Ok(Request::Open { .. } | Request::OpenInput { .. }));
        let now = if self.run.is_some() {
            DEVICE_RUNNING
        } else if self.deferred.iter().any(next) {
            DEVICE_OPENING // cancelled by the one sent after it
        } else {
            DEVICE_CLOSED
        };
        self.shared.device.store(now, Release);
    }
}

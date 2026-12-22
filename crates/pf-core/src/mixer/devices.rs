//! The audio device: what's wanted open, the lead strip, reopening, and the aux inputs.

use std::time::Duration;

use crate::platform::Storage;

use super::{
    AUX, AuxSource, Device, EngineChange, EngineInput, EngineOpen, GRACE, Mixer, MixerCommand, NoiseMode, PlaysFor,
    REDIAL, Strip, device,
};

impl Mixer {
    /// The track bus goes to friends: only while the Song plays Into the call.
    pub(crate) fn track_sends(&self) -> bool {
        self.plays_for == PlaysFor::Call
    }

    /// The instrument track carries something: a Low latency strip sends, or the track bus does.
    pub(crate) fn instrument_sends(&self) -> bool {
        self.track_sends()
            || self
                .strips
                .iter()
                .any(|s| self.on_instrument(s) && s.input.send && !s.input.muted)
    }

    /// On the instrument track: every Low latency strip, but a vocal only once an amp is on it.
    pub(super) fn on_instrument(&self, s: &Strip) -> bool {
        s.low_latency() && (!s.vocal() || (s.slots.iter().flatten()).any(|x| self.is_amp(&x.saved.uid)))
    }

    /// A single plain input: its Mute is the call's and its fader stays at 0 dB.
    pub(super) fn lone_plain(&self) -> bool {
        let [s] = self.strips.as_slice() else { return false };
        !s.low_latency() && s.input.app.is_none() && !s.daw()
    }

    pub(super) fn settle_lone(&mut self) {
        if self.lone_plain() {
            self.strips[0].input.gain = 1.0;
        }
    }

    /// A lone plain input's Mute is the call's, but one it had of its own stays until the call is muted
    /// ([`MixerCommand::CallMuted`]): a muted mic never goes on air by itself.
    pub(crate) fn mute_the_call(&self) -> bool {
        self.lone_plain() && self.strips[0].input.muted
    }

    /// A lone plain mic, nothing on it that adds gain: it goes to friends as captured (today's direct mic, whose
    /// capture never passes full scale). Auto level and noise suppression need Protect behind them.
    pub(crate) fn direct(&self) -> bool {
        let [s] = self.strips.as_slice() else { return false };
        self.jam_shown().is_empty()
            && s.has_gate()
            && !s.daw()
            && s.input.send
            && !s.input.muted
            && s.input.gain <= 1.0
            && s.input.trim.unwrap_or(0.0) == 0.0
            && s.input.pan.unwrap_or(0.0) == 0.0
            && !s.auto_level()
            && s.noise() == NoiseMode::Off
            && s.slots.iter().flatten().all(|x| x.saved.bypass)
    }

    /// How long the device stays open with nothing holding it, before the mixer wants [`MixerCommand::Sleep`].
    #[must_use]
    pub fn idle(&self) -> Option<Duration> {
        self.idle
    }

    /// Each aux slot's source: the ones told keep their slot (a running capture isn't restarted), new ones take a
    /// free slot, in strip order.
    pub(crate) fn aux_slots(&self) -> [Option<AuxSource>; AUX] {
        let mut wanted: Vec<AuxSource> = Vec::new();
        for a in self.strips.iter().filter_map(|s| self.aux_of(s)) {
            if !wanted.contains(&a) {
                wanted.push(a);
            }
        }
        let mut slots: [Option<AuxSource>; AUX] = Default::default();
        for (slot, sent) in slots.iter_mut().zip(&self.sent.aux) {
            *slot = sent.clone().filter(|a| wanted.contains(a));
        }
        for a in wanted {
            if !slots.iter().flatten().any(|x| *x == a)
                && let Some(free) = slots.iter_mut().find(|x| x.is_none())
            {
                *free = Some(a);
            }
        }
        slots
    }

    /// An aux strip's slot; [`AUX`] (silence) for a fifth source.
    pub(super) fn aux_slot(&self, s: &Strip) -> usize {
        let mine = self.aux_of(s);
        self.aux_slots()
            .iter()
            .position(|x| x.is_some() && *x == mine)
            .unwrap_or(AUX)
    }

    /// The window and calls holding the device, Measure, and what the engine says of the device.
    pub(super) fn device_command(&mut self, cmd: MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        use MixerCommand as C;
        match cmd {
            C::Shown => {
                self.held.0 = true;
                self.reopen().into_iter().collect()
            }
            C::Retry => {
                self.engine_problem = None;
                self.device = Device::default(); // forgets the open asked, so it's asked again
                self.reopen()
            }
            C::Sleep if self.idle.is_some() => self.settle(true),
            C::Closed => {
                self.call_let_go = false;
                self.held.0 = false;
                let mut out = self.closed();
                out.extend(self.reopen());
                out
            }
            C::InCall(on) => {
                self.call_let_go = !on;
                self.held.1 = on;
                self.reopen().into_iter().collect()
            }
            C::Jam(on) => {
                self.call_let_go = false;
                self.held.2 = on;
                self.reopen().into_iter().collect()
            }
            C::Measure => {
                let (Some(_), Some((lead, _))) = (&self.device.running, self.wanted()) else {
                    return vec![];
                };
                let (EngineInput::Mono(input) | EngineInput::Stereo(input)) =
                    self.engine_strip(&self.strips[lead]).input
                else {
                    return vec![]; // the lead is never an app
                };
                self.device.round_trip = Some("Measuring…".into());
                // shortcut: the click goes out on Out 1 whatever pair the monitor plays on
                vec![EngineChange::Measure {
                    output: 0,
                    input: usize::from(input),
                }]
            }
            C::Picked {
                device,
                path,
                refused,
                driver,
            } => {
                self.device.driver = driver.map(|(inputs, outputs)| self.keep_driver(&device, inputs, outputs, st));
                self.device.exclusive = path == "WASAPI exclusive";
                self.device.running = Some(format!("Running on {device} · {path}"));
                self.device.name = Some(device);
                self.device.problem =
                    refused.map(|r| format!("Exclusive mode didn't work ({r}), so it runs shared: a little later"));
                vec![]
            }
            C::OpenFailed { label: Some(l), .. }
                if (self.device.asked.as_ref())
                    .is_some_and(|o| l != if self.device.by_name { &*o.label } else { &*o.id }) =>
            {
                vec![]
            }
            C::OpenFailed { reason, .. }
                if let Some(id) = (self.device.asked.as_ref())
                    .map(|o| o.id.clone())
                    .filter(|id| device::is_driver(id)) =>
            {
                // no list says a driver is gone: its open does, and what's left opens
                self.device = Device::default();
                self.gone_drivers.insert(id, reason);
                let mut out = vec![self.layout()];
                out.extend(self.reopen());
                out
            }
            C::DeviceProblem(reason) | C::OpenFailed { reason, .. } => {
                self.device = Device {
                    problem: Some(reason),
                    ..Device::default()
                };
                vec![]
            }
            C::Reported(frames) => {
                self.device.reported = frames;
                vec![]
            }
            C::TrackDelay(frames) => {
                self.track_delay = Some(frames);
                vec![]
            }
            C::Measured(r) => {
                self.device.round_trip = Some(match r {
                    // the engine runs at 48 kHz (ADR-013)
                    Ok(Some(frames)) => format!("Round trip {:.1} ms ({frames} frames)", f64::from(frames) / 48.0),
                    Ok(None) => "No click came back: connect a cable from Out 1 to this input".into(),
                    Err(reason) => reason,
                });
                vec![]
            }
            _ => vec![],
        }
    }

    /// The strip whose input the device is, and how to open it. With only app and cable strips, the system's output
    /// alone (no inputs: the first of them shows it), which clocks them so they play and record (#1323); the same while
    /// every mic is unplugged, so friends are still heard.
    pub(super) fn wanted(&self) -> Option<(usize, EngineOpen)> {
        let Some(lead) = self.lead() else {
            let first = (self.strips.iter().position(|s| s.aux().is_some()))
                .or_else(|| self.strips.iter().position(|s| self.missing(s)))?;
            let open = EngineOpen {
                label: String::new(),
                id: String::new(),
                others: Vec::new(),
                shared: true,
                inputs: 0,
                outputs: 2,
                buffer: self.buffer,
            };
            return Some((first, open));
        };
        let label = |s: &Strip| s.input.label.clone().unwrap_or_default();
        let others = (self.strips.iter().enumerate())
            .filter(|&(i, s)| i != lead && s.aux().is_none())
            .map(|(_, s)| label(s))
            .filter(|l| !l.is_empty())
            .collect();
        let on = self.lead_device();
        let label = match on {
            Some(d) if device::follows_default(&self.strips[lead].input) => d.name.clone(), // the default's name now
            _ => label(&self.strips[lead]),
        };
        let open = EngineOpen {
            shared: !self.strips[lead].low_latency() || self.shared_inputs.contains(&label),
            label,
            id: on.map_or_else(|| device::chosen_id(&self.strips[lead].input), |d| d.id.clone()),
            others,
            inputs: self.open_inputs(),
            outputs: self.open_outputs(),
            buffer: self.buffer,
        };
        Some((lead, open))
    }

    /// The strip whose input the device is: one on an ASIO driver (it can't play beside another device), else the first
    /// Low latency strip that's plugged in, else the first device strip.
    pub(super) fn lead(&self) -> Option<usize> {
        let driver = |s: &Strip| s.aux().is_none() && device::is_driver(&s.input.id) && !self.missing(s);
        if let Some(i) = self.strips.iter().position(driver) {
            return Some(i);
        }
        let first = |low: bool| {
            (self.strips.iter()).position(|s| s.aux().is_none() && (!low || s.low_latency()) && !self.missing(s))
        };
        first(true).or_else(|| first(false))
    }

    /// Opens the device the strips want, if it isn't the one asked; closes it once nothing holds it (the window, a
    /// call, the jam room) or no strip wants one.
    pub(super) fn reopen(&mut self) -> Vec<EngineChange> {
        self.settle(false)
    }

    /// [`Self::reopen`]; with nothing holding it, an open device first idles a while ([`Self::idle`]) unless
    /// `sleep`: today's 30 s grace while no mic is open (an interface isn't closed and opened again between the
    /// song and the mixer), a few seconds after a call (a redial's roster blip), else at once (the OS mic light).
    fn settle(&mut self, sleep: bool) -> Vec<EngineChange> {
        let held = self.held.0 || self.held.1 || self.held.2;
        let want = self.wanted().map(|(_, o)| o).filter(|_| held);
        let mic = self.strips.iter().any(|s| s.aux().is_none() && !s.low_latency());
        let grace = match (mic, self.call_let_go) {
            (false, _) => Some(GRACE),
            (true, true) => Some(REDIAL),
            (true, false) => None,
        };
        self.idle = grace.filter(|_| !sleep && !held && want.is_none() && self.device.asked.is_some());
        if self.idle.is_some() {
            return vec![];
        }
        // the other strips' inputs only help find a device: one added or removed never reopens it (friends hear a gap)
        let alone = |o: &EngineOpen| EngineOpen {
            others: Vec::new(),
            id: String::new(),
            ..o.clone()
        };
        // an open device is never swapped or reconfigured under a take: it reopens when that ends
        if self.taking.0
            && self.device.asked.is_some()
            && want.is_some()
            && want.as_ref().map(alone) != self.device.asked.as_ref().map(alone)
        {
            self.taking.1 = true;
            return vec![];
        }
        if want.as_ref().map(alone) == self.device.asked.as_ref().map(alone) {
            let id = want.as_ref().map_or_default(|o| o.id.clone());
            // of two named alike the engine opens neither by name
            let alike = self
                .lead_device()
                .is_some_and(|on| (self.listed().iter()).any(|d| d.inputs > 0 && d.name == on.name && d.id != on.id));
            match &mut self.device.asked {
                Some(o) if o.id.is_empty() && !alike => o.id = id, // opened by its name, before it was listed
                Some(o) if o.id != id => return self.open_anew(want),
                _ => {}
            }
            return vec![];
        }
        self.open_anew(want)
    }

    /// Opens `want` in place of what was asked last, or closes that.
    fn open_anew(&mut self, want: Option<EngineOpen>) -> Vec<EngineChange> {
        let was = std::mem::take(&mut self.device).asked;
        self.device.asked.clone_from(&want);
        self.device.by_name = want.as_ref().is_some_and(|o| o.id.is_empty());
        match want {
            // the pair again: the new device may not have the last one
            Some(o) => vec![EngineChange::Open(o), self.monitor_change()],
            None => was.map(|_| EngineChange::Close).into_iter().collect(),
        }
    }

    /// Hear and Solo off on every strip (the window that shows them closed).
    pub(super) fn closed(&mut self) -> Vec<EngineChange> {
        let mut out = Vec::new();
        for i in 0..self.strips.len() {
            let s = &mut self.strips[i];
            if s.listen || s.solo {
                (s.listen, s.solo) = (false, false);
                out.push(EngineChange::Mix {
                    strip: i,
                    mix: self.engine_mix(&self.strips[i]),
                });
            }
        }
        out.push(self.monitor_change()); // off: nothing listens now
        out
    }
}

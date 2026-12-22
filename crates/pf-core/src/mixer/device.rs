//! The device picker (#957): the devices the engine lists, the one the strips run on, and each strip's input on it.
//! The engine runs one device, so a pick moves every device strip onto it; each strip then picks its input.

use super::{AuxSource, EngineChange, Mixer, MixerCommand, StripId};
use crate::platform::Storage;

/// Most inputs a strip can pick (and the engine opens): In 1 to In 8.
const CHANNELS: u16 = 8;

/// Before an ASIO driver's name in its id (`pf_audio_io::policy::ASIO_ID`): the engine opens it, no list has it.
const ASIO_ID: &str = "asio:";

/// A device the engine listed, or an ASIO driver it opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    /// The engine's id for it.
    pub id: String,
    pub name: String,
    pub inputs: u16,
    pub outputs: u16,
    /// The first input of its Loopback pair, found by the inputs' names (`pf_engine::loopback_pair`): where a DAW
    /// strip goes.
    pub loopback: Option<u16>,
    /// The system's default output device.
    pub default_output: bool,
    /// The system's default input device: where a strip saved on "default" goes.
    pub default_input: bool,
}

/// One device in the picker.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceChoiceVm {
    /// What [`MixerCommand::Device`] takes.
    pub id: String,
    pub name: String,
    /// `2 in · 2 out`.
    pub detail: String,
    /// The strips run on it.
    pub picked: bool,
    /// For screen readers.
    pub label: String,
    pub inputs: u16,
    pub outputs: u16,
    /// The system's default for what's picked here (an input, or an output).
    pub default: bool,
}

/// One of a strip's input choices on the device: In 1 + 2 (`None`), or one input.
#[derive(Clone, Debug, PartialEq)]
pub struct InputChoiceVm {
    pub channel: Option<u16>,
    pub text: String,
    pub picked: bool,
}

impl Mixer {
    /// The devices plugged in now: the strips find theirs in them.
    fn devices_listed(&mut self, list: Vec<AudioDevice>, st: &impl Storage) -> Vec<EngineChange> {
        let was: Vec<_> = self.strips.iter().map(|s| self.engine_strip(s).input).collect();
        let inputs: Vec<_> = list.iter().filter(|d| d.inputs > 0).collect();
        let known = self.twins.len();
        for (a, b) in inputs.iter().flat_map(|a| inputs.iter().map(move |b| (a, b))) {
            if a.id != b.id && a.name == b.name {
                self.twins.insert(a.id.clone());
            }
        }
        let outputs: Vec<_> = list.iter().filter(|d| d.outputs > 0).collect();
        for (a, b) in outputs.iter().flat_map(|a| outputs.iter().map(move |b| (a, b))) {
            if a.id != b.id && a.name == b.name {
                self.twins.insert(format!("out:{}", a.id));
            }
        }
        if self.twins.len() > known
            && let Ok(text) = serde_json::to_string(&self.twins)
        {
            st.set("twins", &text);
        }
        self.devices = Some(list);
        self.gone_drivers.clear(); // tried again
        if let Some(id) = self.picked_output().filter(|id| self.output_pick.as_ref() != Some(id)) {
            st.set("monitorDevice", &id); // found by its name: its id from now on
            self.output_pick = Some(id);
        }
        self.keep_ids(st);
        self.aux_back(st);
        // one unplugged, or back
        let now = self.strips.iter().map(|s| self.engine_strip(s).input);
        let mut out = if now.eq(was) { vec![] } else { vec![self.layout()] };
        out.extend(self.reopen()); // and the device's channel counts are known now: open them
        out
    }

    /// The device picker's commands.
    pub(super) fn picker_command(&mut self, cmd: MixerCommand, st: &impl Storage) -> Vec<EngineChange> {
        match cmd {
            // every device: the strips' are the ones with inputs, friends can play on any with outputs
            MixerCommand::DevicesFailed => {
                self.devices.get_or_insert_default();
                vec![]
            }
            MixerCommand::Taking(on) => {
                if on != self.taking.0 {
                    self.take_output = on.then(|| self.output_device().unwrap_or_default());
                }
                self.taking.0 = on;
                if on {
                    return vec![];
                }
                let held = std::mem::take(&mut self.taking.1);
                match self.held_list.take() {
                    Some(list) => self.picker_command(MixerCommand::Devices(list), st), // it reopens too
                    None if held => self.reopen(),
                    None => vec![],
                }
            }
            MixerCommand::Devices(list) if self.taking.0 => {
                self.held_list = Some(list);
                vec![]
            }
            MixerCommand::Devices(list) => self.devices_listed(list, st),
            MixerCommand::StripDevice { strip, id } => self.pick_strip_device(strip, &id, st),
            MixerCommand::Device(id) => self.pick_device(&id, st),
            MixerCommand::AddDaw => {
                if !self.add(String::new(), String::new(), false, st) {
                    return vec![];
                }
                // the device's Loopback when its inputs are named so, else a virtual cable listed, else In 1 + 2
                let loopback = self.current_device().and_then(|d| d.loopback);
                let cable = (self.listed().iter())
                    .find(|d| d.inputs > 0 && is_cable(&d.name))
                    .filter(|_| loopback.is_none())
                    .cloned();
                if let Some(s) = self.strips.last_mut() {
                    s.input.rest.insert("music".into(), true.into());
                    s.input.channel = loopback.map(f64::from);
                    if let Some(c) = cable {
                        s.input.rest.insert("cable".into(), c.id.into());
                        s.input.label = Some(c.name);
                    }
                }
                self.save_inputs(st);
                let mut out = vec![self.layout()];
                out.extend(self.reopen());
                out
            }
            MixerCommand::Channel { strip, channel } => self.pick_channel(strip, channel, st),
            MixerCommand::Output(first) if self.output_device().is_some() => {
                if first % 2 == 0 && first + 1 < self.outputs_elsewhere() {
                    self.other_output = first;
                    st.set("monitorDeviceOutput", &first.to_string());
                }
                vec![] // `sync` tells the engine
            }
            MixerCommand::Output(first) if first % 2 == 0 && first + 1 < self.opened_outputs() => {
                self.first_output = first;
                st.set("monitorOutput", &first.to_string());
                vec![self.monitor_change()]
            }
            MixerCommand::OutputDevice(id) => {
                self.pick_output(id, st);
                vec![] // `sync` tells the engine
            }
            MixerCommand::OutputProblem(problem) => {
                self.output_problem = problem;
                vec![]
            }
            MixerCommand::AddApp(name) => {
                let slots = self.aux_slots();
                let app = AuxSource::App(name.clone());
                let room = slots.iter().any(Option::is_none) || slots.iter().flatten().any(|a| *a == app);
                if name.is_empty() || !room || !self.add(String::new(), String::new(), false, st) {
                    return vec![];
                }
                if let Some(s) = self.strips.last_mut() {
                    s.input.id.clear();
                    s.input.label = None;
                    s.input.app = Some(name);
                }
                self.save_inputs(st);
                vec![self.layout()]
            }
            MixerCommand::AppProblem { slot, problem } => {
                if let Some(p) = self.app_problems.get_mut(slot) {
                    *p = problem;
                }
                vec![]
            }
            _ => vec![],
        }
    }

    fn pick_output(&mut self, id: Option<String>, st: &impl Storage) {
        // a menu left open while its device was unplugged: nothing to switch to, and the saved pick stays
        if id
            .as_ref()
            .is_some_and(|id| !self.outputs_now().iter().any(|d| d.id == *id && d.outputs > 0))
        {
            return;
        }
        st.set("monitorDevice", id.as_deref().unwrap_or_default());
        // the device already heard (picked, or the default standing in) keeps its output pair
        if id != self.output_device() {
            self.other_output = 0;
            st.set("monitorDeviceOutput", "0");
        }
        self.output_name = (id.as_deref())
            .and_then(|id| self.outputs_now().iter().find(|d| d.id == id))
            .map(|d| d.name.clone());
        st.set("monitorDeviceName", self.output_name.as_deref().unwrap_or_default());
        self.output_pick = id;
    }

    /// A strip whose device was found by its name (moved to another port, or saved by today's app) is saved on that
    /// device's id from now on, so another strip saved on it never counts as someone else's.
    pub(super) fn keep_ids(&mut self, st: &impl Storage) {
        let found: Vec<_> = (self.strips.iter())
            .map(|s| {
                let d = self
                    .strip_device(s)
                    .filter(|_| s.aux().is_none() && !follows_default(&s.input))?;
                (d.id != s.input.id).then(|| d.id.clone())
            })
            .collect();
        if found.iter().all(Option::is_none) {
            return;
        }
        for (s, id) in self.strips.iter_mut().zip(found) {
            s.input.id = id.unwrap_or_else(|| std::mem::take(&mut s.input.id));
        }
        self.save_inputs(st);
    }

    /// Remembers the ASIO driver the engine opened, with its channels as they are now: its id.
    pub(super) fn keep_driver(&mut self, name: &str, inputs: u16, outputs: u16, st: &impl Storage) -> String {
        let now = driver(name, inputs, outputs);
        let id = now.id.clone();
        if !self.drivers.contains(&now) {
            self.drivers.retain(|d| d.id != id);
            self.drivers.push(now);
            let all: Vec<_> = (self.drivers.iter()).map(|d| (&d.name, d.inputs, d.outputs)).collect();
            if let Ok(text) = serde_json::to_string(&all) {
                st.set("drivers", &text);
            }
        }
        id
    }

    /// The device `id` a strip can run on: a listed one, or an ASIO driver.
    fn input_device(&self, id: &str) -> Option<&AudioDevice> {
        (self.listed().iter().chain(self.drivers_here())).find(|d| d.id == id && d.inputs > 0)
    }

    /// The ASIO drivers the picker offers: those opened on this computer before, but none that just didn't open.
    fn drivers_here(&self) -> impl Iterator<Item = &AudioDevice> {
        (self.drivers.iter()).filter(|d| !self.gone_drivers.contains_key(&d.id))
    }

    /// The output picked, while it's there: by its id, else the only one with its name (a USB one has another id in
    /// another port), unless either was ever connected beside one named the same.
    fn picked_output(&self) -> Option<String> {
        let id = self.output_pick.as_ref()?;
        let outputs = || self.outputs_now().iter().filter(|d| d.outputs > 0);
        if outputs().any(|d| d.id == *id) {
            return Some(id.clone());
        }
        let twin = |id: &str| self.twins.contains(&format!("out:{id}"));
        let mut like = outputs().filter(|d| !d.name.is_empty() && Some(&d.name) == self.output_name.as_ref());
        like.next()
            .filter(|d| like.next().is_none() && !twin(id) && !twin(&d.id))
            .map(|d| d.id.clone())
    }

    /// The devices friends can play on: as plugged in now, also while a take holds back what concerns the inputs.
    fn outputs_now(&self) -> &[AudioDevice] {
        self.held_list.as_deref().unwrap_or(self.listed())
    }

    /// Where friends and Hear play when not on the device the strips run on: the device picked, while listed; else,
    /// for a device without an output pair (a built-in mic), the system's default output, else (a platform that
    /// can't say) the first listed one with a pair. During a take, the one in use for as long as it's there.
    pub(super) fn output_device(&self) -> Option<String> {
        let Some(own) = self.own_device().map(|d| d.id.clone()) else {
            return self.picked_output();
        };
        let list = self.outputs_now();
        match &self.take_output {
            Some(id) if id.is_empty() && self.own_pair() => return None,
            Some(id) if list.iter().any(|d| d.id == *id && d.outputs > 0) => return Some(id.clone()),
            _ => {}
        }
        let picked = self.picked_output().filter(|id| *id != own);
        if picked.is_some() {
            return picked;
        }
        if self.own_pair() {
            return None;
        }
        let other = |d: &&AudioDevice| d.outputs >= 2 && d.id != own;
        list.iter()
            .filter(other)
            .find(|d| d.default_output)
            .or_else(|| list.iter().find(other))
            .map(|d| d.id.clone())
    }

    /// The device the strips run on: the lead's; with none named (a "Default mic" strip, or no input at all) the one
    /// the engine opened, else (not open) the system's default output.
    fn own_device(&self) -> Option<&AudioDevice> {
        self.lead_device()
            .or_else(|| self.current_device())
            .or_else(|| self.listed().iter().find(|d| d.default_output))
    }

    /// The strips' device has an output pair, so friends can play on it. Not [`Self::open_outputs`]: with no device
    /// named that's what is asked, whatever the engine then gets.
    pub(super) fn own_pair(&self) -> bool {
        self.own_device().is_some_and(|d| d.outputs >= 2)
    }

    /// The device picked for friends isn't there: which one, and where they play meanwhile.
    pub(super) fn output_unplugged(&self) -> Option<String> {
        if self.output_pick.is_none() || self.outputs_now().is_empty() || self.picked_output().is_some() {
            return None;
        }
        let name = self.output_name.as_deref().unwrap_or("The output you picked");
        let now = self.output_devices_vm().into_iter().find(|d| d.picked)?.name;
        Some(format!("{name} is unplugged: you hear on {now} until it's back"))
    }

    /// The devices friends can play on, as chips: the strips' own (when it has an output pair), then the others.
    pub(super) fn output_devices_vm(&self) -> Vec<DeviceChoiceVm> {
        let own = self.own_device();
        let is_own = |d: &AudioDevice| own.is_some_and(|o| o.id == d.id);
        let elsewhere = self.output_device();
        // an ASIO driver is in no list; only the strips' own can play friends
        (own.filter(|d| is_driver(&d.id)).into_iter())
            .chain(self.outputs_now())
            .filter(|d| if is_own(d) { d.outputs >= 2 } else { d.outputs > 0 })
            .map(|d| {
                let picked = elsewhere.as_ref().map_or(is_own(d), |e| *e == d.id);
                DeviceChoiceVm {
                    label: format!("Hear friends on {}", d.name),
                    // empty: back on the device the strips run on
                    id: if is_own(d) { String::new() } else { d.id.clone() },
                    name: d.name.clone(),
                    detail: if d.default_output {
                        format!("{} out · system default", d.outputs)
                    } else {
                        format!("{} out", d.outputs)
                    },
                    picked,
                    inputs: d.inputs,
                    outputs: d.outputs,
                    default: d.default_output,
                }
            })
            .collect()
    }

    /// Runs the strips on the device `id`: every device strip's source becomes it, and an input it doesn't have goes
    /// back to In 1 + 2 (In 1 on a one-input device).
    fn pick_device(&mut self, id: &str, st: &impl Storage) -> Vec<EngineChange> {
        let Some(d) = self.input_device(id).cloned() else {
            return vec![];
        };
        for s in self.strips.iter_mut().filter(|s| s.aux().is_none()) {
            s.input.id.clone_from(&d.id);
            s.input.label = Some(d.name.clone());
            let pair = f64::from(u8::from(pair(&s.input)));
            if d.inputs == 1 {
                s.input.channel = Some(0.0);
            } else if s.input.channel.is_some_and(|c| c + pair >= f64::from(d.inputs)) {
                s.input.channel = None;
            }
        }
        self.save_inputs(st);
        let mut out = vec![self.layout()];
        out.extend(self.reopen());
        out
    }

    /// Strip `strip` alone on the device `id`, In 1 + 2 of it: another one than the others' plays in an aux slot,
    /// unless it's the lead (then the engine moves to it). A DAW strip on a cable stays on one.
    fn pick_strip_device(&mut self, strip: StripId, id: &str, st: &impl Storage) -> Vec<EngineChange> {
        let d = self.input_device(id).cloned();
        let i = self.at(strip).filter(|&i| self.strips[i].input.app.is_none());
        let (Some(d), Some(i)) = (d, i) else {
            return vec![];
        };
        let cable = self.strips[i].daw() && is_cable(&d.name) && !is_driver(&d.id);
        let input = &mut self.strips[i].input;
        input.rest.remove("cable");
        if cable {
            input.rest.insert("cable".into(), d.id.clone().into());
        }
        input.channel = (d.inputs == 1 && !cable).then_some(0.0);
        input.id = d.id;
        input.label = Some(d.name);
        self.save_inputs(st);
        let mut out = vec![self.layout()];
        out.extend(self.reopen());
        out
    }

    /// The listed input device `id` or `label` names: by id, else the only one with its name, unless that one may be
    /// another: a strip is saved on it, another strip's mic has its name too, or `id` or it was connected beside one
    /// named the same. A replugged mic under Windows' new number ("2- …") can't be told from a second one alike: the
    /// strip asks ([`Self::pick_mic`]).
    fn find_input(&self, id: &str, label: &str) -> Option<&AudioDevice> {
        if is_driver(id) {
            return (self.drivers_here().chain(self.listed())).find(|d| d.id == id);
        }
        let by_id = (self.listed().iter()).find(|d| d.inputs > 0 && !id.is_empty() && d.id == id);
        by_id.or_else(|| {
            let named =
                || (self.listed().iter()).filter(|d| d.inputs > 0 && !d.name.is_empty() && names(label, &d.name));
            let most = named().map(|d| d.name.len()).max()?;
            let mut like = named().filter(|d| d.name.len() == most);
            let another = |d: &AudioDevice| {
                self.twins.contains(id)
                    || self.twins.contains(&d.id)
                    || (self.strips.iter()).filter(|s| s.aux().is_none()).any(|s| {
                        let i = &s.input;
                        let alike = || names(i.label.as_deref().unwrap_or_default(), &d.name);
                        i.id == d.id || (!i.id.is_empty() && i.id != id && !follows_default(i) && alike())
                    })
            };
            like.next().filter(|d| like.next().is_none() && !another(d))
        })
    }

    /// Its mic isn't found, but one alike is there: which it is, only the user knows.
    pub(super) fn pick_mic(&self, s: &super::Strip) -> bool {
        let label = unnumbered(s.input.label.as_deref().unwrap_or_default());
        self.missing(s)
            && (self.listed().iter()).any(|d| d.inputs > 0 && !d.name.is_empty() && names(&label, &unnumbered(&d.name)))
    }

    /// The listed device a strip on a device asks for.
    pub(super) fn strip_device(&self, s: &super::Strip) -> Option<&AudioDevice> {
        if follows_default(&s.input)
            && let Some(d) = self.listed().iter().find(|d| d.default_input && d.inputs > 0)
        {
            return Some(d);
        }
        self.find_input(&s.input.id, s.input.label.as_deref().unwrap_or_default())
    }

    /// Its device isn't connected: known by name, and not in the list (an empty one says nothing). One on the
    /// system's default, or not picked yet, is only while there's no input at all.
    pub(super) fn missing(&self, s: &super::Strip) -> bool {
        let named = s.input.label.as_ref().is_some_and(|l| !l.is_empty()) && !follows_default(&s.input);
        if s.aux().is_none() && self.gone_drivers.contains_key(&s.input.id) {
            return true; // before the list too, or it would be opened again and again
        }
        s.aux().is_none()
            && !self.listed().is_empty()
            && (named || !self.listed().iter().any(|d| d.inputs > 0))
            && self.strip_device(s).is_none()
    }

    /// Nothing is listed yet and it names another device than the lead's: silent until the list says where it is,
    /// never the lead's input.
    pub(super) fn not_found_yet(&self, s: &super::Strip) -> bool {
        let named = |s: &super::Strip| s.input.label.clone().filter(|l| !l.is_empty());
        let lead = self.lead().and_then(|i| named(&self.strips[i]));
        self.listed().is_empty() && s.aux().is_none() && named(s).is_some_and(|l| lead.is_some_and(|lead| lead != l))
    }

    /// The other strips that go where strip `i` goes: the lead takes those with no device named with it.
    pub(super) fn moves_with(&self, i: usize) -> usize {
        if self.lead() != Some(i) {
            return 0;
        }
        (self.strips.iter().enumerate())
            .filter(|(k, s)| *k != i && s.aux().is_none() && fresh(s))
            .count()
    }

    /// What a strip plays through an aux slot: its app or cable, or a device beside the one the strips run on.
    pub(super) fn aux_of(&self, s: &super::Strip) -> Option<AuxSource> {
        s.aux().or_else(|| {
            let (own, lead) = (self.strip_device(s)?, self.lead_device()?);
            (own.id != lead.id).then(|| s.aux_device(&own.id))
        })
    }

    /// A relist: a cable back on a new id is found by its name, and a device that wouldn't start is tried again.
    fn aux_back(&mut self, st: &impl Storage) {
        let mut moved = false;
        for i in 0..self.strips.len() {
            let input = &self.strips[i].input;
            let Some(id) = input.rest.get("cable").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let now = self.find_input(id, input.label.as_deref().unwrap_or_default());
            if let Some(now) = now.filter(|d| d.id != id).map(|d| d.id.clone()) {
                self.strips[i].input.rest.insert("cable".into(), now.into());
                moved = true;
            }
        }
        if moved {
            self.save_inputs(st);
        }
        for k in 0..self.sent.aux.len() {
            if self.app_problems[k].is_some() && matches!(self.sent.aux[k], Some(AuxSource::Device { .. })) {
                self.sent.aux[k] = None; // `sync` sends it again
            }
        }
    }

    /// A strip's input on its device: one channel, or `None` for In 1 + 2.
    fn pick_channel(&mut self, strip: StripId, channel: Option<u16>, st: &impl Storage) -> Vec<EngineChange> {
        let Some(i) = self.at(strip).filter(|&i| self.strips[i].input.app.is_none()) else {
            return vec![];
        };
        let last = channel.map_or(1, |c| c + u16::from(pair(&self.strips[i].input)));
        let closed = self.device.asked.as_ref().is_some_and(|o| last >= o.inputs);
        self.strips[i].input.channel = channel.map(f64::from);
        // with no device named only two inputs open (#1396): from now on it's on the one it plays, all of them open;
        // the lead too, whose device that is
        let on = (self.current_device().filter(|_| closed && fresh(&self.strips[i])))
            .map(|d| (d.id.clone(), d.name.clone()));
        if let Some((id, name)) = &on {
            let lead = self.lead();
            for k in [Some(i), lead].into_iter().flatten() {
                if fresh(&self.strips[k]) {
                    self.strips[k].input.id.clone_from(id);
                    self.strips[k].input.label = Some(name.clone());
                }
            }
        }
        self.save_inputs(st);
        let mut out = vec![self.layout()];
        if on.is_some() {
            out.extend(self.reopen());
        }
        out
    }

    pub(super) fn listed(&self) -> &[AudioDevice] {
        self.devices.as_deref().unwrap_or_default()
    }

    /// The device the strips run on: the listed one the engine opened, else the one the lead strip asks for, by id, then
    /// by name (its ASIO driver may run in its place), else the ASIO driver the engine opened by itself.
    pub(super) fn current_device(&self) -> Option<&AudioDevice> {
        let list = self.listed();
        // of two named alike, the lead's
        let by_name =
            |n: &str| (self.lead_device().filter(|d| d.name == n)).or_else(|| list.iter().find(|d| d.name == n));
        let driver = self.device.driver.as_ref();
        (self.device.name.as_deref().filter(|_| driver.is_none()))
            .and_then(by_name)
            .or_else(|| self.lead_device())
            .or_else(|| self.drivers.iter().find(|d| Some(&d.id) == driver))
    }

    /// The listed device the lead strip asks for (by id, then name): what the next open is for, whatever the engine
    /// opened last.
    pub(super) fn lead_device(&self) -> Option<&AudioDevice> {
        self.strip_device(&self.strips[self.lead()?])
    }

    /// The outputs of the device friends play on when it isn't the strips' ([`Self::output_device`]).
    fn outputs_elsewhere(&self) -> u16 {
        let on = self.output_device();
        (self.outputs_now().iter().find(|d| Some(&d.id) == on.as_ref())).map_or(0, |d| d.outputs.min(CHANNELS))
    }

    /// The pair friends and Hear play on there: the one picked while it has it, else Out 1 + 2.
    pub(super) fn other_output(&self) -> u16 {
        Some(self.other_output)
            .filter(|f| f % 2 == 0 && f + 1 < self.outputs_elsewhere())
            .unwrap_or(0)
    }

    /// The input channels to open: the device's own count, up to In 8; two until it is listed.
    pub(super) fn open_inputs(&self) -> u16 {
        self.lead_device().map_or(2, |d| d.inputs.min(CHANNELS))
    }

    /// The output channels to open: the device's own count, up to Out 8; two until it is listed; none without a pair
    /// (friends then play on another device).
    pub(super) fn open_outputs(&self) -> u16 {
        self.lead_device()
            .map_or(2, |d| if d.outputs >= 2 { d.outputs.min(CHANNELS) } else { 0 })
    }

    /// The output channels the engine was last asked to open.
    fn opened_outputs(&self) -> u16 {
        self.device.asked.as_ref().map_or(2, |o| o.outputs)
    }

    /// The pair friends and Hear play on: the saved one while the open device has it, else Out 1 + 2.
    pub(super) fn first_output(&self) -> u16 {
        Some(self.first_output)
            .filter(|f| f % 2 == 0 && f + 1 < self.opened_outputs())
            .unwrap_or(0)
    }

    /// The output pairs friends and Hear can play on, as chips: Out 1 + 2, Out 3 + 4…
    pub(super) fn outputs_vm(&self) -> Vec<InputChoiceVm> {
        let (count, on) = match (self.output_device(), self.current_device()) {
            (Some(_), _) => match self.outputs_elsewhere() / 2 {
                1 => return vec![], // the device's chip says it all
                n => (n, self.other_output()),
            },
            (None, Some(_)) => (self.opened_outputs() / 2, self.first_output()),
            (None, None) => return vec![],
        };
        (0..count)
            .map(|k| InputChoiceVm {
                channel: Some(k * 2),
                text: format!("Out {} + {}", k * 2 + 1, k * 2 + 2),
                picked: on == k * 2,
            })
            .collect()
    }

    pub(super) fn devices_vm(&self) -> (Vec<DeviceChoiceVm>, Option<String>) {
        let on = self.current_device().map(|d| d.id.clone());
        let list: Vec<_> = (self.listed().iter().chain(self.drivers_here()))
            .filter(|d| d.inputs > 0)
            .map(|d| {
                let detail = format!("{} in · {} out", d.inputs, d.outputs);
                DeviceChoiceVm {
                    label: format!("Run the mixer on {}, {detail}", d.name),
                    id: d.id.clone(),
                    name: d.name.clone(),
                    detail,
                    picked: on.as_ref() == Some(&d.id),
                    inputs: d.inputs,
                    outputs: d.outputs,
                    default: d.default_input,
                }
            })
            .collect();
        let text = match &self.devices {
            None => Some("Looking for audio devices…".into()),
            Some(_) if list.is_empty() => Some("No audio device the mixer can run on: plug one in, then Rescan".into()),
            Some(_) => None,
        };
        (list, text)
    }

    /// A device strip's input chips, once the engine listed its device; none for an app or a cable with one pair.
    pub(super) fn channels_vm(&self, i: usize) -> Vec<InputChoiceVm> {
        let s = &self.strips[i];
        let d = match (s.aux(), self.aux_of(s)) {
            (Some(_), Some(AuxSource::Device { id, .. })) => self.listed().iter().find(|d| d.id == id && d.inputs > 2),
            (Some(_), _) => None,
            (None, Some(_)) => self.strip_device(s),
            (None, None) if self.missing(s) => None,
            (None, None) => self.current_device(),
        };
        let Some(d) = d else {
            return vec![];
        };
        let pair = pair(&s.input);
        let inputs = d.inputs.min(CHANNELS);
        let now = s.input.channel.map(|c| c as u16);
        let mut out = Vec::new();
        if inputs >= 2 {
            out.push(InputChoiceVm {
                channel: None,
                text: "In 1 + 2".into(),
                picked: now.is_none() || (pair && now == Some(0)),
            });
        }
        for c in u16::from(pair)..inputs {
            if pair && c + 1 >= inputs {
                break;
            }
            out.push(InputChoiceVm {
                channel: Some(c),
                text: if pair {
                    format!("In {} + {}", c + 1, c + 2)
                } else {
                    format!("In {}", c + 1)
                },
                // a one-input device's In 1 + 2 is its In 1
                picked: now == Some(c) || (inputs == 1 && now.is_none()),
            });
        }
        out
    }
}

/// An ASIO driver's id.
pub(super) fn is_driver(id: &str) -> bool {
    id.starts_with(ASIO_ID)
}

fn driver(name: &str, inputs: u16, outputs: u16) -> AudioDevice {
    AudioDevice {
        id: format!("{ASIO_ID}{name}"),
        name: name.to_owned(),
        inputs,
        outputs,
        loopback: None,
        default_output: false,
        default_input: false,
    }
}

/// The ASIO drivers opened before, as [`Mixer::keep_driver`] saved them.
pub(super) fn saved_drivers(st: &impl Storage) -> Vec<AudioDevice> {
    let all: Vec<(String, u16, u16)> = (st.get("drivers"))
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    all.iter().map(|(n, i, o)| driver(n, *i, *o)).collect()
}

/// A device's name without the number Windows puts before a device it saw on another port ("Microphone (2- Scarlett Solo
/// USB)").
fn unnumbered(name: &str) -> String {
    let numbered = name.split_once('(').and_then(|(kind, own)| {
        let (digits, rest) = own.split_once("- ")?;
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| format!("{kind}({rest}"))
    });
    numbered.unwrap_or_else(|| name.to_owned())
}

/// The saved id of a choice that names one thing: a Windows audio endpoint or an ASIO driver. Asked for even before
/// the list arrives, so the engine can't take another that only the name matches; any other id finds by name.
pub(super) fn chosen_id(i: &super::Input) -> String {
    let chosen = (i.id.starts_with("{0.0.") || is_driver(&i.id)) && !follows_default(i);
    if chosen { i.id.clone() } else { String::new() }
}

/// Saved on the system's default input (today's "default"), so it follows it.
pub(super) fn follows_default(i: &super::Input) -> bool {
    let label = i.label.as_deref().unwrap_or_default().to_lowercase();
    i.id == "default" || label == "default" || label.starts_with("default - ")
}

/// A saved label is device `name`'s: that name, with a browser's "Default - " before it or " (046d:0ab7)" after (the
/// engine's own rule, `pf_audio_io::policy`).
pub(super) fn names(label: &str, name: &str) -> bool {
    let label = (label.strip_prefix("Default - "))
        .or_else(|| label.strip_prefix("Communications - "))
        .unwrap_or(label);
    (label.strip_prefix(name)).is_some_and(|rest| rest.is_empty() || rest.starts_with(" ("))
}

/// No device named: it plays on whatever the engine runs.
fn fresh(s: &super::Strip) -> bool {
    let i = &s.input;
    s.aux().is_none() && i.id.is_empty() && i.label.as_ref().is_none_or(String::is_empty)
}

/// A DAW (music) strip holds a pair from its channel, as today's.
fn pair(i: &super::Input) -> bool {
    i.rest.get("music").and_then(serde_json::Value::as_bool) == Some(true)
}

/// An audio interface by its name (an instrument's input, not a mic you talk into): today's `INTERFACE`.
pub(super) fn is_interface(name: &str) -> bool {
    let n = name.to_lowercase();
    let part = [
        "focusrite",
        "scarlett",
        "clarett",
        "audient",
        "presonus",
        "behringer",
        "steinberg",
        "universal audio",
        "apollo",
        "babyface",
        "fireface",
        "quad cortex",
        "helix",
        "line 6",
        "line6",
        "tascam",
        "roland",
        "m-audio",
        "komplete",
        "arturia",
        "minifuse",
        "irig",
        "apogee",
        "antelope",
        "analogue",
        "analog ",
        "instrument",
        "hi-z",
        "hiz",
    ];
    // short names only as a whole word ("rme" is in "performer")
    let word = [
        "evo", "motu", "volt", "ssl", "rme", "boss", "zoom", "umc", "umc22", "umc202hd", "umc404hd",
    ];
    let digits = n.replace(' ', "");
    part.iter().any(|k| n.contains(k))
        || n.split(|c: char| !c.is_alphanumeric()).any(|w| word.contains(&w))
        || digits
            .as_bytes()
            .windows(3)
            .any(|w| w[0].is_ascii_digit() && w[1] == b'+' && w[2].is_ascii_digit())
}

/// A virtual cable by its name: VB-CABLE's "CABLE Output (VB-Audio Virtual Cable)", `BlackHole 2ch`.
pub(super) fn is_cable(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        "vb-audio",
        "virtual audio cable",
        "voicemeeter",
        "cable output",
        "blackhole",
    ]
    .iter()
    .any(|k| n.contains(k))
}

/// The output a DAW plays into, for the cable input picked here, lowercased (today's `dawOut`): "CABLE-A Output (…)"
/// is "cable-a input"; `BlackHole` has one name for both ends.
pub(super) fn cable_end(name: &str) -> String {
    let n = name.to_lowercase();
    if n.contains("voicemeeter") {
        // B2 and B3 (the newer driver's "Voicemeeter Out B2") are the AUX and VAIO3 inputs' buses
        let bus = [
            ("aux", "aux "),
            ("vaio3", "vaio3 "),
            ("out b2", "aux "),
            ("out b3", "vaio3 "),
        ]
        .iter()
        .find_map(|(key, bus)| n.contains(key).then_some(bus));
        return format!("voicemeeter {}input", bus.copied().unwrap_or_default());
    }
    let bare = n.split(" (").next().unwrap_or_default();
    if n.contains("vb-audio") || n.contains("virtual audio cable") || n.contains("cable output") {
        bare.replace("output", "input")
    } else {
        bare.into()
    }
}

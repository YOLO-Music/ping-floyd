//! What the mixer window draws: every label, value text and lamp state, so the UI formats nothing (ADR-026).

use super::{
    COLORS, DeviceChoiceVm, FLOOR_DB, GATE_DB, InputChoiceVm, Mixer, NoiseMode, Plugin, SLOTS, SavedVm, Strip, StripId,
    to_db,
};

use crate::vm::Revised;

/// Which of the two call tracks a strip is sent on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Track {
    Voice,
    /// The generic second track every Low latency strip sends onto.
    Instrument,
}

/// A mic strip's noise gate, on its Gate slot.
#[derive(Clone, Debug, PartialEq)]
pub struct GateVm {
    /// The strip's noise suppression, the Noise segment.
    pub noise: NoiseMode,
    pub on: bool,
    /// Auto level's toggle.
    pub auto_level: bool,
    pub threshold_db: f32,
    /// The slot's value: the threshold when on, else `Off`.
    pub text: String,
    /// The threshold slider's value text.
    pub threshold_text: String,
}

/// One insert slot. Empty slots have no `name`.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotVm {
    pub index: usize,
    pub uid: Option<String>,
    pub name: Option<String>,
    pub bypass: bool,
    /// The engine couldn't load it.
    pub problem: Option<String>,
    /// A built-in Ping Floyd no longer has (#993): shown by name, bypassed, with Remove; its uid stays saved.
    pub unavailable: bool,
    /// TONE3000's credit on any slot that holds it (ADR-030).
    pub credit: Option<String>,
    /// For screen readers: `Input 1 slot 3: Fuzz, bypassed`.
    pub label: String,
}

/// One channel strip.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // a strip's lamps, as the UI draws them
pub struct StripVm {
    pub id: StripId,
    /// Its name that outlasts a restart (`id` doesn't): what the jam room's arms are saved under.
    pub arm: String,
    /// Its place, from 1: `Input N` in every label.
    pub number: usize,
    /// Its own name, else what it is (Voice, Instrument, the app's name).
    pub name: String,
    /// Its colour, `#rrggbb`.
    pub color: String,
    /// Its own colour's name, if one was picked.
    pub color_name: Option<String>,
    pub source: String,
    pub low_latency: bool,
    /// An app or DAW strip has no Low latency lamp.
    pub can_low_latency: bool,
    /// A DAW (music) strip: its hookup help shows under it.
    pub daw: bool,
    /// A DAW strip on a virtual cable (an aux slot), not on the device.
    pub cable: bool,
    /// The listed device it's on (one of [`MixerVm::devices`]), for [`super::MixerCommand::StripDevice`]; `None` for an
    /// app or a cable, or while it isn't plugged in.
    pub source_id: Option<String>,
    /// How many other strips a pick of another device here moves too (the lead's: those with none of their own).
    pub moves: usize,
    pub track: Track,
    /// `Voice track` or `Instrument track`.
    pub track_text: String,
    /// The only input and a plain mic: no fader of its own, its Mute is the call's.
    pub lone: bool,
    /// Why Hear should be off, on a DAW strip with it on.
    pub hear_warning: Option<String>,
    /// A DAW strip with Hear and Solo off: why it starts that way.
    pub hear_why: Option<String>,
    pub fader_db: f32,
    pub fader_max_db: f32,
    pub fader_text: String,
    pub pan: f32,
    pub pan_text: String,
    pub trim_db: f32,
    pub trim_text: String,
    pub send: bool,
    pub mute: bool,
    pub listen: bool,
    pub solo: bool,
    /// Mic strips only.
    pub gate: Option<GateVm>,
    /// All 15, top to bottom.
    pub slots: Vec<SlotVm>,
    /// How many slots to draw: the filled ones and one empty below, as Logic shows them.
    pub slots_shown: usize,
    /// One line under the strip: the hint for a cut built-in it holds.
    pub note: Option<String>,
    /// Its mic isn't there, but one alike is: silent until the user picks which (its `note` says so).
    pub pick_mic: bool,
    /// Its device isn't connected: it keeps its place and stays silent.
    pub unplugged: bool,
    /// Its rack at a glance: `2 plug-ins · 3.1 ms` (the ones on, and the delay they add); `None` while empty.
    pub status: Option<String>,
    /// A lone plain mic: sent to friends as captured (the Direct chip).
    pub direct: bool,
    /// Its jam takes also keep a dry copy (today's Record a dry copy, `recordDry`); `None` for an app strip.
    pub record_dry: Option<bool>,
    /// The device the strips run on, on the strip whose input it is.
    pub device: Option<AudioDeviceVm>,
    /// More than one strip: its × and grip show.
    pub removable: bool,
    /// Its input on the device, as chips; empty until the engine lists the device, and for an app.
    pub channels: Vec<InputChoiceVm>,
    /// The strip presets that fit it (Low latency ones only on Low latency strips), and how many are for the other kind.
    pub presets: Vec<SavedVm>,
    pub other_presets: usize,
}

/// A jam track's rack in Mix mode (the jam room's Console).
#[derive(Clone, Debug, PartialEq)]
pub struct JamStripVm {
    pub id: StripId,
    /// The song's track id.
    pub track: String,
    pub name: String,
    /// All 15, top to bottom.
    pub slots: Vec<SlotVm>,
    /// The filled ones and one empty below.
    pub slots_shown: usize,
    /// Its rack's storage key, `jam-<song>-<track>`.
    pub key: String,
    /// The regions flipped to Dry (Wet/Dry, Re-amp), kept with the rack.
    pub dry: Vec<serde_json::Value>,
    /// Slot 0 is the track's instrument.
    pub instrument: bool,
    /// How often its instrument's sound changed since it loaded.
    pub turns: u32,
}

/// The device line on its strip, as today's Running on and red strip line.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioDeviceVm {
    /// `Running on Focusrite USB ASIO · ASIO`, or `Opening…`; empty when it isn't open.
    pub text: String,
    /// The red line: why it couldn't open, why it stopped, why exclusive mode was passed over.
    pub problem: Option<String>,
    /// Measure runs (a device is open).
    pub can_measure: bool,
    /// The last round trip, or why there's none.
    pub round_trip: Option<String>,
    /// `You hear yourself 7 ms late: feels instant`: the driver's in + out plus this strip's plug-ins, once the
    /// engine says what the driver reports.
    pub latency: Option<String>,
    /// The same, short, for its slot: `8 ms`.
    pub late: Option<String>,
    /// Why the buffer went up by itself (dropouts).
    pub buffer_note: Option<String>,
    /// Frames per callback it runs with (the buffer chips).
    pub buffer: u32,
    /// Windows audio: `Some(false)` runs exclusive (offer Use shared mode), `Some(true)` runs shared by the user's choice
    /// (offer Try exclusive mode).
    pub shared_choice: Option<bool>,
}

/// To call, the master strip: what friends get.
#[derive(Clone, Debug, PartialEq)]
pub struct MasterVm {
    pub protect: bool,
    /// Under the Protect lamp.
    pub protect_text: String,
    /// Strips on each track, for the master's track chips.
    pub voice_strips: usize,
    pub instrument_strips: usize,
    /// What the faders' top is and why.
    pub fader_note: String,
}

/// The mixer window.
#[derive(Clone, Debug, PartialEq, Default)]
#[allow(clippy::struct_excessive_bools)] // independent things the window shows
pub struct MixerVm {
    pub revision: u64,
    pub strips: Vec<StripVm>,
    /// The jam's Mix mode racks that run (the rest of the 16 strips), stem `n` the `n`th.
    pub jam: Vec<JamStripVm>,
    /// Jam tracks (ids) whose rack is off because all 16 strips are taken.
    pub jam_over: Vec<String>,
    pub master: MasterVm,
    /// The slot picker's plug-ins, by name.
    pub plugins: Vec<Plugin>,
    /// The first look for plug-ins is done.
    pub scanned: bool,
    /// Add input is off at the engine's strip limit.
    pub can_add: bool,
    /// Add input's likely choice, focused so Enter adds it, by the device the strips run on.
    pub add_guess: AddGuess,
    /// The device picker: every input device the engine listed, the one the strips run on lit.
    pub devices: Vec<DeviceChoiceVm>,
    /// Instead of the chips: still looking, or none listed.
    pub devices_text: Option<String>,
    /// No virtual cable listed and no Loopback on the device: a DAW strip's help links VB-CABLE and `BlackHole`.
    pub cable_links: bool,
    /// Where friends and Hear play: the device's output pairs, the one in use lit.
    pub outputs: Vec<InputChoiceVm>,
    /// Where friends and Hear play, by device: the strips' own (id empty) and the others, the one in use lit.
    pub output_devices: Vec<DeviceChoiceVm>,
    /// Why friends can't play on the device picked (they play on the strips' own meanwhile).
    pub output_problem: Option<String>,
    /// Add app has room: fewer than four apps, and fewer than 16 strips.
    pub can_add_app: bool,
    pub scenes: Vec<SavedVm>,
    pub presets: Vec<SavedVm>,
    /// Effect racks on the account: `None` when signed out, without the sync key, or the server doesn't keep them.
    pub account_racks: Option<super::RacksVm>,
    /// Loading a scene asks first: the mix isn't a saved scene, or a Low latency strip is in it.
    pub ask_before_load: bool,
    /// The Scenes panel's last word.
    pub scene_status: Option<String>,
    /// A take is recording: Reset strip and strip presets wait for its end.
    pub taking: bool,
    /// The lone strip was muted: the app mutes the voice channel, then sends [`super::MixerCommand::CallMuted`].
    pub mute_the_call: bool,
    /// The audio engine can't run: why, over the console, with Retry.
    pub engine_problem: Option<String>,
    /// Who the Song plays for (the Song strip's and the jam bar's pick).
    pub plays_for: super::PlaysFor,
    /// The jam song's own volume, dB (−60 is −∞, at most +6), as text, and its Mute. Its level: `Client::jam().song_peak()`.
    pub song_db: f32,
    pub song_text: String,
    pub song_muted: bool,
    /// "In sync (+N ms)", while the song plays Into the call: it goes that much later, in line with your playing.
    pub in_sync: Option<String>,
    /// Into the call needs a Low latency strip (the engine delays the song by its round trip).
    pub can_play_call: bool,
    /// Everyone needs someone else in your voice channel.
    pub can_play_all: bool,
    /// You're in a voice channel, maybe alone.
    pub in_channel: bool,
    /// The instrument track carries something (a Low latency strip or the track bus sends): the call sends it.
    pub instrument_sends: bool,
}

/// What Add input is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AddGuess {
    #[default]
    Voice,
    Instrument,
    Daw,
}

enum HearRisk {
    Feeds,
    Twice,
    Cable,
}

impl Revised for MixerVm {
    fn revision_mut(&mut self) -> &mut u64 {
        &mut self.revision
    }
}

impl Default for MasterVm {
    fn default() -> Self {
        Self {
            protect: true,
            protect_text: String::new(),
            voice_strips: 0,
            instrument_strips: 0,
            fader_note: String::new(),
        }
    }
}

/// How late you hear yourself, in today's words (native-strip's thresholds; the driver's figure, not a cable's).
fn hear_text(frames: u32) -> String {
    let ms = f64::from(frames) / 48.0;
    let feel = match ms {
        m if m < 10.0 => "feels instant",
        m if m < 15.0 => "playable",
        m if m < 25.0 => "OK",
        _ => "laggy",
    };
    format!("You hear yourself {ms:.0} ms late: {feel}")
}

/// A volume as the fader pill says it: `−∞`, `0.0 dB`, `+3.5 dB`, `−6.0 dB` (fader.ts `dbText`).
#[must_use]
pub fn db_text(db: f32) -> String {
    if db <= FLOOR_DB {
        return "−∞".into();
    }
    let db = (db * 10.0).round() / 10.0; // −0.04 reads 0.0, not −0.0
    let sign = if db > 0.0 {
        "+"
    } else if db < 0.0 {
        "−"
    } else {
        ""
    };
    format!("{sign}{:.1} dB", db.abs())
}

fn pan_text(pan: f32) -> String {
    let n = (pan * 100.0).round() as i32;
    match n {
        0 => "C".into(),
        n if n < 0 => format!("L {}", -n),
        n => format!("R {n}"),
    }
}

/// How many slots to draw: the filled ones and one empty below, as Logic shows them.
fn shown(s: &Strip) -> usize {
    s.slots
        .iter()
        .rposition(Option::is_some)
        .map_or(1, |k| (k + 2).min(SLOTS))
}

impl Mixer {
    /// The view model for the mixer window.
    pub fn vm(&self) -> MixerVm {
        let max = self.fader_max();
        let count = self.strips.len();
        let strips: Vec<StripVm> = self
            .strips
            .iter()
            .enumerate()
            .map(|(i, s)| self.strip_vm(i, s, max, count))
            .collect();
        let instrument_strips = strips.iter().filter(|s| s.track == Track::Instrument).count();
        let (devices, devices_text) = self.devices_vm();
        let (scenes, presets) = self.scenes_vm();
        MixerVm {
            revision: 0,
            master: MasterVm {
                protect: self.protect,
                protect_text: if self.protect {
                    "Peaks past full scale are turned down before friends hear them".into()
                } else {
                    "Off: a hot mix only soft-clips".into()
                },
                voice_strips: count - instrument_strips,
                instrument_strips,
                fader_note: if strips.iter().any(|s| s.low_latency) {
                    "Faders reach +18 dB while a Low latency strip is in the mix".into()
                } else {
                    "Faders reach +6 dB".into()
                },
            },
            strips,
            jam_over: (self.jam.iter().skip(self.jam_shown().len()))
                .map(|s| s.input.id.clone())
                .collect(),
            jam: (self.jam_shown().iter().enumerate())
                .map(|(k, s)| JamStripVm {
                    id: s.id,
                    track: s.input.id.clone(),
                    name: s.input.name.clone().unwrap_or_default(),
                    // a track's (or group's) rack is told by its name, not by a place among the inputs
                    slots: (0..SLOTS)
                        .map(|n| self.slot_vm(s, s.input.name.as_deref().unwrap_or_default(), n))
                        .collect(),
                    slots_shown: shown(s),
                    key: s.input.key.clone().unwrap_or_default(),
                    dry: (s.input.rest.get(super::JAM_DRY).and_then(serde_json::Value::as_array))
                        .map_or_else(Vec::new, Clone::clone),
                    instrument: self.is_instrument(count + k, 0),
                    turns: s.slots[0].as_ref().map_or(0, |x| x.turns),
                })
                .collect(),
            plugins: {
                let mut p = self.plugins.clone();
                p.sort_by_key(|p| p.name.to_lowercase());
                p
            },
            scanned: self.scanned,
            can_add: count < super::MAX_STRIPS,
            add_guess: match self.current_device() {
                Some(d) if super::device::is_cable(&d.name) => AddGuess::Daw,
                Some(d) if super::device::is_interface(&d.name) => AddGuess::Instrument,
                _ => AddGuess::Voice,
            },
            cable_links: self.devices.is_some()
                && !self
                    .listed()
                    .iter()
                    .any(|d| d.inputs > 0 && super::device::is_cable(&d.name))
                && self.current_device().is_none_or(|d| d.loopback.is_none()),
            devices,
            devices_text,
            outputs: self.outputs_vm(),
            output_devices: self.output_devices_vm(),
            output_problem: self
                .output_problem
                .clone()
                .or_else(|| self.output_unplugged())
                .or_else(|| {
                    (self.current_device().is_some() && !self.own_pair() && self.output_device().is_none())
                        .then(|| "No output to hear on: plug in headphones or speakers, then Rescan".into())
                }),
            can_add_app: count < super::MAX_STRIPS && self.aux_slots().iter().any(Option::is_none),
            scenes,
            presets,
            account_racks: self.account_racks.clone(),
            ask_before_load: self.ask_before_load(),
            scene_status: self.scene_status.clone(),
            taking: self.taking.0,
            mute_the_call: self.mute_the_call(),
            engine_problem: self.engine_problem.clone(),
            plays_for: self.plays_for,
            song_db: self.song.0,
            song_text: db_text(self.song.0),
            song_muted: self.song.1,
            in_sync: (self.track_delay.filter(|_| self.plays_for == super::PlaysFor::Call))
                .map(|f| format!("In sync (+{:.0} ms)", f64::from(f) / 48.0)),
            can_play_call: self.strips.iter().any(super::Strip::low_latency),
            can_play_all: self.channel == Some(true),
            in_channel: self.channel.is_some(),
            instrument_sends: self.instrument_sends(),
        }
    }

    /// Slot `k` of strip `s`, told to screen readers as `who`'s ("Input 2", a track's name).
    fn slot_vm(&self, s: &Strip, who: &str, k: usize) -> SlotVm {
        let x = s.slots[k].as_ref();
        let plugin = x.and_then(|x| self.plugins.iter().find(|p| p.uid == x.saved.uid));
        let cut = x.and_then(|x| super::CUT.iter().find(|(uid, _)| *uid == x.saved.uid));
        let name = x.map(|x| cut.map_or_else(|| self.plugin_name(&x.saved.uid), |c| c.1.to_owned()));
        let bypass = cut.is_some() || x.is_some_and(|x| x.saved.bypass);
        let missing = !self.plugins.is_empty() && plugin.is_none();
        let problem = match cut {
            Some(_) => Some("No longer built in".to_owned()),
            None => x.and_then(|x| x.failed.clone().or_else(|| missing.then(|| "Not installed".to_owned()))),
        };
        let label = match &name {
            None => format!("{who} slot {}: empty", k + 1),
            Some(n) if cut.is_some() => format!("{who} slot {}: {n}, unavailable", k + 1),
            Some(n) => format!(
                "{who} slot {}: {n}{}{}",
                k + 1,
                if bypass { ", bypassed" } else { "" },
                if problem.is_some() { ", couldn't load" } else { "" }
            ),
        };
        let t3000 = |t: &str| t.to_ascii_uppercase().contains("TONE3000");
        SlotVm {
            index: k,
            uid: x.map(|x| x.saved.uid.clone()),
            credit: (name.as_deref().is_some_and(t3000) || plugin.is_some_and(|p| t3000(&p.vendor)))
                .then(|| "Powered by TONE3000".into()),
            name,
            bypass,
            problem,
            unavailable: cut.is_some(),
            label,
        }
    }

    /// A DAW strip played to you anyway (Hear or Solo): its cable's other end is where you hear (it feeds back), or
    /// the DAW already plays on this device (heard twice).
    fn hear_warning(&self, s: &Strip) -> Option<String> {
        if !s.daw() || !(s.listen || s.solo) {
            return None;
        }
        let off = if s.listen { "Hear" } else { "Solo" };
        match self.hear_risk(s) {
            HearRisk::Feeds => Some(format!("Feeds back: turn {off} off")),
            HearRisk::Twice => Some(format!("Heard twice? Your DAW already plays here: turn {off} off")),
            HearRisk::Cable => None,
        }
    }

    /// Why Hear is off on a DAW strip (it always starts off), in the strip's popover.
    fn hear_why(&self, s: &Strip) -> Option<String> {
        if !s.daw() || s.listen || s.solo {
            return None;
        }
        let voicemeeter = |id: &str| {
            self.listed()
                .iter()
                .any(|d| d.id == id && d.name.to_lowercase().contains("voicemeeter"))
        };
        let why = match (self.hear_risk(s), s.aux()) {
            (HearRisk::Feeds, _) => "your output is the other end of this cable, so it would feed back.",
            (HearRisk::Twice, _) => "your DAW already plays here. Hear nothing? Turn Hear on.",
            (HearRisk::Cable, Some(super::AuxSource::Device { id: c, .. })) if voicemeeter(&c) => {
                "Voicemeeter plays your DAW on A1 (when its A1 is on). Hear nothing? Turn Hear on."
            }
            (HearRisk::Cable, _) => "turn it on to hear your DAW (it plays only into the cable).",
        };
        Some(format!("Hear is off: {why}"))
    }

    /// What Hear on a DAW strip would do: feed back into its cable, play it twice, or be the only way to hear it.
    fn hear_risk(&self, s: &Strip) -> HearRisk {
        let Some(super::AuxSource::Device { id: cable, .. }) = s.aux() else {
            return HearRisk::Twice; // a Loopback: the DAW already plays on this device
        };
        let list = self.listed();
        let Some(end) = list
            .iter()
            .find(|d| d.id == cable)
            .map(|d| super::device::cable_end(&d.name))
        else {
            return HearRisk::Cable;
        };
        // where it plays: the output picked or stood in for, else the strips' own device, else the system's
        let out = (self.output_device())
            .and_then(|id| list.iter().find(|d| d.id == id))
            .or_else(|| self.current_device().filter(|d| d.outputs >= 2))
            .or_else(|| list.iter().find(|d| d.default_output));
        // VB-CABLE's 16-channel end is the same cable as its "Input"
        let out = out.map(|d| {
            d.name
                .to_lowercase()
                .replace(" in 16ch", " input")
                .replace(" in 16 ch", " input")
        });
        match out {
            Some(o) if o.contains(&end) => HearRisk::Feeds,
            Some(o) if o.contains("multi-output") => HearRisk::Twice, // a Mac's Multi-Output Device plays it
            _ => HearRisk::Cable,
        }
    }

    #[allow(clippy::too_many_lines)] // one strip's view, field by field
    fn strip_vm(&self, i: usize, s: &Strip, max: f32, count: usize) -> StripVm {
        let number = i + 1;
        let low = s.low_latency();
        let name = s.input.name.clone().unwrap_or_else(|| match &s.input.app {
            Some(app) => app.clone(),
            None if s.vocal() => "Vocal".into(),
            None if low => "Instrument".into(),
            None if s.daw() => "DAW".into(),
            None => "Voice".into(),
        });
        let color = s
            .input
            .color
            .as_deref()
            .and_then(|c| COLORS.iter().find(|(n, _)| *n == c))
            .unwrap_or(&COLORS[i % COLORS.len()])
            .1
            .to_owned();
        // unrounded, so a fine (Alt) step moves from where it is; the text rounds
        let fader_db = to_db(s.input.gain).clamp(FLOOR_DB, max);
        let trim = s.input.trim.unwrap_or(0.0);
        let who = format!("Input {number}");
        let slots: Vec<SlotVm> = (0..SLOTS).map(|k| self.slot_vm(s, &who, k)).collect();
        let (presets, other_presets) = self.presets_for(i);
        let slots_shown = shown(s);
        StripVm {
            id: s.id,
            arm: (s.input.rest.get("arm").and_then(serde_json::Value::as_str))
                .unwrap_or_default()
                .to_owned(),
            number,
            name,
            color,
            color_name: s.input.color.clone(),
            source: s
                .input
                .app
                .clone()
                .or_else(|| s.input.label.clone())
                // nothing picked: the ASIO driver the engine took for it
                .or_else(|| (self.device.driver.as_ref()).and(self.device.name.clone()))
                .unwrap_or_else(|| "Default mic".into()),
            low_latency: low,
            can_low_latency: s.input.app.is_none() && !s.daw(),
            daw: s.daw(),
            cable: matches!(s.aux(), Some(super::AuxSource::Device { .. })),
            source_id: self.strip_device(s).filter(|_| s.aux().is_none()).map(|d| d.id.clone()),
            moves: self.moves_with(i),
            track: if self.on_instrument(s) { Track::Instrument } else { Track::Voice },
            track_text: if self.on_instrument(s) { "Instrument track" } else { "Voice track" }.into(),
            lone: self.lone_plain(),
            hear_warning: self.hear_warning(s),
            hear_why: self.hear_why(s),
            fader_db,
            fader_max_db: max,
            fader_text: db_text(fader_db),
            pan: s.input.pan.unwrap_or(0.0),
            pan_text: pan_text(s.input.pan.unwrap_or(0.0)),
            trim_db: trim,
            trim_text: db_text(trim),
            send: s.input.send,
            mute: s.input.muted,
            listen: s.listen,
            solo: s.solo,
            gate: s.has_gate().then(|| {
                let db = s.input.threshold.unwrap_or(GATE_DB);
                let threshold_text = format!("{}{} dB", if db < 0.0 { "−" } else { "" }, db.abs().round());
                GateVm {
                    noise: s.noise(),
                    on: s.input.gate,
                    auto_level: s.auto_level(),
                    threshold_db: db,
                    text: if s.input.gate {
                        threshold_text.clone()
                    } else {
                        "Off".into()
                    },
                    threshold_text,
                }
            }),
            slots,
            slots_shown,
            // why its app doesn't play, else the hint for a cut built-in: where its kind went
            note: match self.aux_slot(s) {
                k if k < super::AUX => self.app_problems[k].clone(),
                _ if self.aux_of(s).is_some() => {
                    Some("Four apps, cables or other devices already play: remove one to hear this one".into())
                }
                _ if self.pick_mic(s) => Some(format!(
                    "Can't tell which mic is {}: silent until you pick it",
                    s.input.label.as_deref().unwrap_or_default()
                )),
                _ if self.gone_drivers.contains_key(&s.input.id) => self.gone_drivers.get(&s.input.id).cloned(),
                _ if self.missing(s) => Some(match s.input.label.as_deref().unwrap_or_default() {
                    "" => "No mic is plugged in: silent until one is".into(),
                    name => format!("{name} isn't plugged in: silent until it is, or pick another input"),
                }),
                _ => None,
            }
            .or_else(|| {
                (s.slots.iter().flatten())
                .any(|x| super::CUT.iter().any(|(uid, _)| *uid == x.saved.uid))
                    .then(|| {
                        "Built-in effects are gone: Remove them and add a free plug-in (Dragonfly Reverb, Surge XT Effects)"
                            .into()
                    })
            }),
            status: {
                let on = (s.slots.iter().flatten()).filter(|x| !x.saved.bypass).count();
                let ms = f64::from(s.latency) / 48.0;
                (on > 0).then(|| match (on, s.latency) {
                    (1, 0) => "1 plug-in".to_owned(),
                    (n, 0) => format!("{n} plug-ins"),
                    (1, _) => format!("1 plug-in · {ms:.1} ms"),
                    (n, _) => format!("{n} plug-ins · {ms:.1} ms"),
                })
            },
            pick_mic: self.pick_mic(s),
            unplugged: self.missing(s),
            direct: self.direct(),
            record_dry: s.input.app.is_none().then(|| s.input.rest.get("recordDry") == Some(&serde_json::Value::Bool(true))),
            device: self.device_vm(i),
            removable: count > 1,
            channels: self.channels_vm(i),
            presets,
            other_presets,
        }
    }
}

impl Mixer {
    fn device_vm(&self, i: usize) -> Option<AudioDeviceVm> {
        let d = &self.device;
        if self.wanted().map(|(lead, _)| lead) != Some(i) || (d.asked.is_none() && d.problem.is_none()) {
            return None;
        }
        let late = d.reported.map(|f| f + self.strips[i].latency);
        let text = match (&d.running, &d.asked) {
            (Some(r), _) => r.clone(),
            (None, Some(_)) if d.problem.is_none() => "Opening…".into(),
            _ => String::new(),
        };
        Some(AudioDeviceVm {
            text,
            problem: d.problem.clone(),
            can_measure: d.running.is_some(),
            round_trip: d.round_trip.clone(),
            latency: late.map(hear_text),
            late: late.map(|f| format!("{:.0} ms", f64::from(f) / 48.0)),
            buffer_note: self.buffer_note.clone(),
            buffer: self.buffer,
            shared_choice: match (d.exclusive, d.asked.as_ref()) {
                (true, _) => Some(false),
                (false, Some(o)) if o.shared && self.shared_inputs.contains(&o.label) && d.running.is_some() => {
                    Some(true)
                }
                _ => None,
            },
        })
    }
}

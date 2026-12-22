//! What the mixer tells the engine, as plain data, and building it from the strips.

use serde_json::Value;

use super::{AUX, FLOOR_DB, GATE_DB, Mixer, NoiseMode, SONG_MAX_DB, Saved, Strip};

/// One jam track in Mix mode: its rack's strip plays the track's stem (`EngineInput::Jam`), at its gain and pan.
#[derive(Clone, Debug, PartialEq)]
pub struct JamRack {
    /// The song's track id.
    pub track: String,
    pub name: String,
    pub gain_db: f32,
    /// −1 (left) to 1 (right).
    pub pan: f32,
    /// Load its rack even with no saved insert (Mix shows every track; an insert being added).
    pub keep: bool,
    /// Where it sits among the track groups' racks (#672).
    pub route: JamRoute,
    /// The uid of the instrument it plays its notes with, in slot 0.
    pub instrument: Option<String>,
    /// The track has an instrument whose plug-in isn't known here (yet): the one saved stays.
    pub unplaced: bool,
}

/// How a jam rack and the track groups' racks connect.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum JamRoute {
    /// Heard as it is.
    #[default]
    Own,
    /// A group's rack: `track` names the group, and its members without a rack play into its stem.
    Bus,
    /// A track into the rack of this group (the other entry's `track`), while that one has a strip.
    Into(String),
}

/// A strip's mix as the engine takes it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // one lamp each, as the engine's
pub struct EngineMix {
    pub trim_db: f32,
    /// −100 or lower is silence.
    pub fader_db: f32,
    pub pan: f32,
    pub send: bool,
    pub listen: bool,
    pub solo: bool,
    pub mute: bool,
}

/// Which device input feeds a strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineInput {
    Mono(u16),
    /// This channel and the next.
    Stereo(u16),
    /// Aux slot `n` (an app's sound); past the last, silence.
    Aux(u16),
    /// Jam stem `n`: a Mix mode track, through this strip's rack.
    Jam(u16),
    /// [`EngineInput::Jam`] into the group rack on the second stem.
    JamInto(u16, u16),
    /// A track group's rack: stem `n` and what goes into it.
    Bus(u16),
}

/// One slot's insert as the engine loads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineSlot {
    pub uid: String,
    pub name: String,
    /// Its saved state, base64, as the plug-in gave it.
    pub state: Option<String>,
    pub bypass: bool,
}

/// One strip as the engine builds it.
#[derive(Clone, Debug, PartialEq)]
pub struct EngineStrip {
    /// The mixer's own id for it, the same in every layout.
    pub id: u32,
    pub input: EngineInput,
    pub mix: EngineMix,
    /// On the instrument track instead of the voice track (every Low latency strip).
    pub instrument: bool,
    /// A mic strip's gate: (on, threshold dBFS).
    pub gate: Option<(bool, f32)>,
    /// A mic strip's Strong noise suppression (`RNNoise`), ahead of its gate.
    pub strong: bool,
    /// A mic strip's Auto level, after its gate.
    pub auto_level: bool,
    pub slots: Vec<Option<EngineSlot>>,
}

/// What the mixer asks of the engine; strips are by place, as the engine numbers them.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineChange {
    /// Every strip, replacing the running ones.
    Strips(Vec<EngineStrip>),
    Mix {
        strip: usize,
        mix: EngineMix,
    },
    /// The monitor master: on while any strip listens or is soloed; friends and it play on the output pair from
    /// `first_output`.
    Monitor {
        on: bool,
        first_output: u16,
    },
    Place {
        strip: usize,
        slot: usize,
        insert: Option<EngineSlot>,
    },
    Bypass {
        strip: usize,
        slot: usize,
        on: bool,
    },
    OpenEditor {
        strip: usize,
        slot: usize,
    },
    /// A drag within a strip: slot `i` takes what was in `order[i]` (the running plug-ins move, nothing reloads).
    Reorder {
        strip: usize,
        order: Vec<usize>,
    },
    /// Two slots swap, on two strips, plug-ins and all.
    Move {
        from: (usize, usize),
        to: (usize, usize),
    },
    Protect {
        on: bool,
    },
    /// The track bus (the backing track and the jam song) onto the instrument track to friends.
    TrackSend {
        on: bool,
    },
    /// The jam song's level, heard and sent: linear, 0 while muted.
    SongOut {
        gain: f32,
    },
    Gate {
        strip: usize,
        on: bool,
        threshold_db: f32,
        /// Strong noise suppression.
        strong: bool,
        auto_level: bool,
    },
    /// Open the device the strips run on (replacing the one open), picked as today's app picks it.
    Open(EngineOpen),
    /// Close the device.
    Close,
    /// A lone plain mic goes to friends as it is: no Protect, no soft clip (today's direct mic).
    Direct(bool),
    /// Aux slot `slot` plays this, or nothing.
    Aux {
        slot: usize,
        source: Option<AuxSource>,
    },
    /// Friends and Hear play on another device (its id, the output pair's first channel), or `None` for the device the
    /// strips run on.
    Output(Option<(String, u16)>),
    /// A round trip: a click out on `output`, found again on `input`.
    Measure {
        output: usize,
        input: usize,
    },
}

/// What an aux slot plays: a strip not on the device the strips run on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuxSource {
    /// An app's sound, by its process name (Add app).
    App(String),
    /// Another device than the one the strips run on, by its id: a mic beside the interface, or a DAW strip's virtual
    /// cable (VB-CABLE, `BlackHole`).
    Device {
        id: String,
        /// The pair's first input, or the one input.
        first: u16,
        /// `first` alone, on both sides.
        mono: bool,
    },
}

/// The device the strips run on: the first Low latency strip's input, else the first device strip's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineOpen {
    /// That strip's input as listed (empty: the system's).
    pub label: String,
    /// The listed device's id, so of two with the same name the right one opens (empty: not listed yet).
    pub id: String,
    /// The other strips' inputs, for when no driver matches `label`.
    pub others: Vec<String>,
    /// Never exclusive: no Low latency strip needs it, and a mic is shared with other apps.
    pub shared: bool,
    /// Input channels to open: the device's own, up to 8.
    pub inputs: u16,
    /// Output channels to open: the device's own, up to 8 (friends and Hear play on a pair of them).
    pub outputs: u16,
    /// Frames per callback: one of [`BUFFERS`].
    pub buffer: u32,
}

/// The buffer sizes the picker offers (frames at 48 kHz): smaller is lower latency and less forgiving.
pub const BUFFERS: [u32; 3] = [64, 128, 256];

pub(super) fn to_db(gain: f64) -> f32 {
    if gain <= 0.001 {
        FLOOR_DB
    } else {
        20.0 * gain.log10() as f32
    }
}

/// A song volume within its fader; 0 dB for one that isn't a number.
pub(super) fn song_db(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(FLOOR_DB, SONG_MAX_DB)
    } else {
        0.0
    }
}

pub(super) fn from_db(db: f32) -> f64 {
    if db <= FLOOR_DB {
        0.0
    } else {
        10f64.powf(f64::from(db) / 20.0)
    }
}

impl Mixer {
    /// Everything the engine needs after a start (or its restart): the strips, the monitor and Protect.
    pub fn start(&self) -> Vec<EngineChange> {
        vec![
            self.layout(),
            self.monitor_change(),
            EngineChange::Protect { on: self.protect },
        ]
    }

    pub(super) fn layout(&self) -> EngineChange {
        let jam = self.jam_shown().iter().enumerate().map(|(k, s)| self.jam_strip(k, s));
        EngineChange::Strips(self.strips.iter().map(|s| self.engine_strip(s)).chain(jam).collect())
    }

    /// The strip at engine place `i`: the mixer's, then the jam's.
    pub(super) fn place(&self, i: usize) -> Option<&Strip> {
        self.strips
            .get(i)
            .or_else(|| self.jam_shown().get(i - self.strips.len()))
    }

    pub(super) fn place_mut(&mut self, i: usize) -> Option<&mut Strip> {
        let n = self.strips.len();
        if i < n {
            self.strips.get_mut(i)
        } else {
            let shown = self.jam_shown().len();
            self.jam[..shown].get_mut(i - n)
        }
    }

    pub(super) fn monitor(&self) -> bool {
        !self.deafened && self.strips.iter().any(|s| s.listen || s.solo)
    }

    pub(super) fn monitor_change(&self) -> EngineChange {
        EngineChange::Monitor {
            on: self.monitor(),
            first_output: self.first_output(),
        }
    }

    pub(super) fn fader_max(&self) -> f32 {
        // +18 dB with a Low latency strip: a quiet capture needs ~+13 to sit with voices (mixer.js)
        if self.strips.iter().any(Strip::low_latency) {
            18.0
        } else {
            6.0
        }
    }

    pub(super) fn engine_mix(&self, s: &Strip) -> EngineMix {
        let db = to_db(s.input.gain).min(self.fader_max());
        EngineMix {
            trim_db: s.input.trim.unwrap_or(0.0),
            fader_db: if db <= FLOOR_DB { -100.0 } else { db },
            pan: s.input.pan.unwrap_or(0.0),
            send: s.input.send,
            listen: s.listen,
            solo: s.solo,
            mute: s.input.muted,
        }
    }

    pub(super) fn engine_strip(&self, s: &Strip) -> EngineStrip {
        EngineStrip {
            id: s.id.0,
            // shortcut: In 1/In 2 of the engine's one device; picking a strip's device lands with device settings.
            // today's `music` strip holds a pair from its channel (mixer.js), kept in `rest`
            input: match (s.input.channel, s.input.rest.get("music").and_then(Value::as_bool)) {
                _ if self.aux_of(s).is_some() => EngineInput::Aux(self.aux_slot(s) as u16),
                // unplugged, or not known yet: silence, never another mic
                _ if self.missing(s) || self.not_found_yet(s) => EngineInput::Aux(AUX as u16),
                (None, _) => EngineInput::Stereo(0),
                (Some(c), Some(true)) => EngineInput::Stereo(c as u16),
                (Some(c), _) => EngineInput::Mono(c as u16),
            },
            mix: self.engine_mix(s),
            instrument: self.on_instrument(s),
            gate: s
                .has_gate()
                .then(|| (s.input.gate, s.input.threshold.unwrap_or(GATE_DB))),
            strong: s.has_gate() && s.noise() == NoiseMode::Strong,
            auto_level: s.has_gate() && s.auto_level(),
            slots: s
                .slots
                .iter()
                .map(|x| x.as_ref().map(|x| self.engine_slot(&x.saved)))
                .collect(),
        }
    }

    pub(super) fn engine_slot(&self, s: &Saved) -> EngineSlot {
        EngineSlot {
            uid: s.uid.clone(),
            name: self.plugin_name(&s.uid),
            state: s.state.clone(),
            bypass: s.bypass,
        }
    }
}

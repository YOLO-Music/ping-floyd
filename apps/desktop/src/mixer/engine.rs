//! The mixer's engine side: `pf-core`'s [`EngineChange`]s onto `pf-engine`'s wire as it is on `rewrite`, the scanned
//! plug-ins, and the levels for the 30 Hz meters. One engine per app: the call wiring takes its call bus from here.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use pf_core::{EngineChange, EngineInput, EngineMix, EngineSlot, EngineStrip, Plugin};
use pf_engine::{Client, Config, InputSpec, InsertSpec, MixSpec, Request, SlotSpec, StripSpec};

/// How long one bundle may take to scan before it's skipped (a hung plug-in).
const SCAN_TIMEOUT: Duration = Duration::from_secs(20);
/// The argument that makes the app scan one bundle and exit (`pf_plugins::scan_child`).
pub const SCAN_ARG: &str = "--scan-plugin";

/// A scanned VST3 plug-in: what makes it, by the uid slots save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub bundle: PathBuf,
    /// 32 hex digits.
    pub class: String,
    pub plugin: Plugin,
}

/// Next's uid for a plug-in it scanned. A uid only today's app wrote (JUCE's) isn't found, so its slot says so.
#[must_use]
pub fn uid_of(class: &str) -> String {
    format!("VST3-{class}")
}

fn mix(m: EngineMix) -> MixSpec {
    MixSpec {
        trim_db: m.trim_db,
        fader_db: m.fader_db,
        pan: m.pan,
        send: m.send,
        listen: m.listen,
        solo: m.solo,
        mute: m.mute,
    }
}

fn slot(s: &EngineSlot, found: &BTreeMap<String, Found>) -> Option<SlotSpec> {
    let f = found.get(&s.uid)?;
    Some(SlotSpec {
        uid: s.uid.clone(),
        name: s.name.clone(),
        // shortcut: no saved state goes in yet: the engine's State event (#979) defines Next's state format.
        insert: InsertSpec::Vst3 {
            bundle: f.bundle.clone(),
            class: f.class.clone(),
            component: Vec::new(),
            controller: Vec::new(),
        },
        bypass: s.bypass,
    })
}

fn strip(s: &EngineStrip, found: &BTreeMap<String, Found>) -> StripSpec {
    StripSpec {
        input: match s.input {
            EngineInput::Mono(c) => InputSpec::Mono(usize::from(c)),
            EngineInput::Stereo(c) => InputSpec::Stereo(usize::from(c)),
        },
        mix: mix(s.mix),
        slots: s.slots.iter().map(|x| x.as_ref().and_then(|x| slot(x, found))).collect(),
    }
}

/// The request for `change`, or `None` where today's wire has no word for it yet: Protect, the gate and the
/// instrument track wait for #979 (pf-audio already runs them).
#[must_use]
pub fn to_request(change: &EngineChange, found: &BTreeMap<String, Found>) -> Option<Request> {
    Some(match change {
        EngineChange::Strips(s) => Request::Strips {
            strips: s.iter().map(|s| strip(s, found)).collect(),
        },
        EngineChange::Mix { strip, mix: m } => Request::Mix {
            strip: *strip,
            mix: mix(*m),
        },
        // shortcut: outputs 1 + 2; the monitor pair picker lands with device settings.
        EngineChange::Monitor { on } => Request::Monitor {
            on: *on,
            first_output: 0,
        },
        EngineChange::Place { strip, slot: k, insert } => Request::Place {
            strip: *strip,
            slot: *k,
            insert: insert.as_ref().and_then(|s| slot(s, found)),
        },
        EngineChange::Bypass { strip, slot, on } => Request::Bypass {
            strip: *strip,
            slot: *slot,
            on: *on,
        },
        EngineChange::OpenEditor { strip, slot } => Request::OpenEditor {
            strip: *strip,
            slot: *slot,
        },
        EngineChange::Protect { .. } | EngineChange::Gate { .. } => return None,
    })
}

/// Levels for one meter frame, linear (1.0 is full scale).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Levels {
    /// Each strip's post-fader peak, by place.
    pub strips: Vec<f32>,
    /// Each strip's raw input peak (the gate's threshold sits over it).
    pub inputs: Vec<f32>,
    /// What friends get, before Protect.
    pub call: f32,
}

/// The app's one engine: started on first use (never with `--mute-audio`), fed the mixer's changes.
#[derive(Default)]
pub struct Engine {
    client: Mutex<Option<Client>>,
    found: Mutex<BTreeMap<String, Found>>,
}

impl Engine {
    /// Starts `pf-engine` (beside the app's binary) if it isn't running. A failure is logged: the mixer still works,
    /// silent.
    pub fn start(&self, state_dir: &Path) {
        let Ok(mut c) = self.client.lock() else { return };
        if c.is_some() {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        let config = Config {
            exe: exe.with_file_name(if cfg!(windows) { "pf-engine.exe" } else { "pf-engine" }),
            state_dir: state_dir.to_path_buf(),
            args: Vec::new(),
        };
        match Client::start(config) {
            Ok((client, notices)) => {
                // shortcut: notices are logged; slot failures and crash names reach the strips with #979's events.
                std::thread::spawn(move || {
                    for n in notices {
                        tracing::info!("engine: {n:?}");
                    }
                });
                *c = Some(client);
            }
            Err(e) => tracing::warn!("the audio engine didn't start: {e}"),
        }
    }

    /// Sends one change, if an engine runs and the wire has a word for it.
    pub fn apply(&self, change: &EngineChange) {
        let found = self.found.lock().map(|f| to_request(change, &f));
        if let (Ok(Some(request)), Ok(c)) = (found, self.client.lock())
            && let Some(c) = c.as_ref()
        {
            c.send(&request);
        }
    }

    /// The meters' levels for `strips` strips; silence with no engine.
    pub fn levels(&self, strips: usize) -> Levels {
        let Ok(c) = self.client.lock() else { return Levels::default() };
        let Some(c) = c.as_ref() else {
            return Levels {
                strips: vec![0.0; strips],
                inputs: vec![0.0; strips],
                call: 0.0,
            };
        };
        let each: Vec<_> = (0..strips).map(|i| c.strip_level(i)).collect();
        Levels {
            strips: each.iter().map(|l| l.map_or(0.0, |l| l.peak)).collect(),
            inputs: each.iter().map(|l| l.map_or(0.0, |l| l.input_peak)).collect(),
            call: c.call_peak(),
        }
    }

    /// Scans the installed VST3 plug-ins, each bundle in a child (this app with [`SCAN_ARG`]), and keeps them for
    /// the slots. Slow: run it off the UI thread.
    pub fn scan(&self) -> Vec<Plugin> {
        let Ok(exe) = std::env::current_exe() else { return Vec::new() };
        let mut found = BTreeMap::new();
        for bundle in pf_plugins::find_bundles(&pf_plugins::vst3_dirs()) {
            let mut scanner = std::process::Command::new(&exe);
            scanner.arg(SCAN_ARG);
            match pf_plugins::scan_bundle(scanner, &bundle, SCAN_TIMEOUT) {
                Ok(list) => {
                    for p in list {
                        let class = p.class.to_string();
                        let uid = uid_of(&class);
                        found.insert(
                            uid.clone(),
                            Found {
                                bundle: p.bundle,
                                class,
                                plugin: Plugin {
                                    uid,
                                    name: p.name,
                                    vendor: p.vendor,
                                },
                            },
                        );
                    }
                }
                Err(e) => tracing::info!("skipped a plug-in: {e}"),
            }
        }
        let list = found.values().map(|f| f.plugin.clone()).collect();
        if let Ok(mut f) = self.found.lock() {
            *f = found;
        }
        list
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn found() -> BTreeMap<String, Found> {
        let class = "0123456789ABCDEF0123456789ABCDEF".to_string();
        let f = Found {
            bundle: "/x/Fuzz.vst3".into(),
            class: class.clone(),
            plugin: Plugin {
                uid: uid_of(&class),
                name: "Fuzz".into(),
                vendor: "Acme".into(),
            },
        };
        BTreeMap::from([(f.plugin.uid.clone(), f)])
    }

    fn engine_slot(uid: &str) -> EngineSlot {
        EngineSlot {
            uid: uid.into(),
            name: "x".into(),
            state: None,
            bypass: true,
        }
    }

    #[test]
    fn the_mixers_changes_map_onto_todays_wire() {
        let f = found();
        let uid = f.keys().next().unwrap().clone();
        let mix = EngineMix {
            trim_db: 1.0,
            fader_db: -100.0,
            pan: 0.5,
            send: true,
            listen: false,
            solo: true,
            mute: false,
        };
        let s = EngineStrip {
            input: EngineInput::Mono(1),
            mix,
            instrument: true,
            gate: None,
            slots: vec![Some(engine_slot(&uid)), None, Some(engine_slot("VST3-Old Juce-1a2b-3c4d"))],
        };
        let Some(Request::Strips { strips }) = to_request(&EngineChange::Strips(vec![s]), &f) else { panic!() };
        assert_eq!(strips[0].input, InputSpec::Mono(1));
        assert_eq!((strips[0].mix.fader_db, strips[0].mix.solo), (-100.0, true));
        let Some(SlotSpec {
            insert: InsertSpec::Vst3 { bundle, class, .. },
            bypass: true,
            ..
        }) = &strips[0].slots[0]
        else {
            panic!("{:?}", strips[0].slots[0])
        };
        assert_eq!((bundle.to_str().unwrap(), class.len()), ("/x/Fuzz.vst3", 32));
        assert!(strips[0].slots[2].is_none(), "a plug-in that isn't installed isn't loaded");
        assert!(to_request(&EngineChange::Protect { on: true }, &f).is_none());
        assert!(matches!(
            to_request(
                &EngineChange::Gate {
                    strip: 0,
                    on: true,
                    threshold_db: -50.0
                },
                &f
            ),
            None
        ));
        assert_eq!(
            to_request(&EngineChange::Monitor { on: true }, &f),
            Some(Request::Monitor {
                on: true,
                first_output: 0
            })
        );
    }

    #[test]
    fn no_engine_means_silent_meters_and_dropped_changes() {
        let e = Engine::default();
        e.apply(&EngineChange::Monitor { on: true });
        let l = e.levels(2);
        assert_eq!((l.strips, l.call), (vec![0.0, 0.0], 0.0));
    }
}

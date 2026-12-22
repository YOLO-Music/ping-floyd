//! The control channel's messages: requests on the child's stdin, events on a pipe of their own (never its
//! stdout, which plug-ins print to). Each is a little-endian `u32` length, then that many bytes of JSON. Audio
//! and meters never go here: they're in shared memory (`shm`).

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

mod event;
mod jam;
mod plugins;
mod request;
mod spec;
pub use event::EngineEvent;
pub use jam::{JamArmTake, JamNote, JamPiece, JamRender, JamTakeDone, JamTrack};
pub(crate) use plugins::{LIVE_PLUGINS, LivePlugin, LivePlugins};
pub use request::Request;
pub use spec::{
    AuxSource, BackendKind, DeviceEntry, DeviceSpec, GateSpec, InputPick, InputSpec, InsertSpec, MixSpec, OutputSpec,
    SlotSpec, StripSpec, loopback_pair,
};

/// The longest message either side writes or reads. Plug-in states go as base64, so this holds ~48 MB of them.
pub(crate) const MAX_MESSAGE: usize = 64 << 20;

/// Base64 for plug-in states: a JSON number array took ~3.5 bytes a byte.
mod base64_bytes {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

/// A message's body, refused (`InvalidInput`, nothing written) past what [`read`] takes.
pub(crate) fn encode<T: Serialize>(message: &T) -> io::Result<Vec<u8>> {
    let body = serde_json::to_vec(message)?;
    if body.len() > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "a {} MB message, over the {} MB limit",
                body.len() >> 20,
                MAX_MESSAGE >> 20
            ),
        ));
    }
    Ok(body)
}

/// Writes one message body from [`encode`].
pub(crate) fn write_body(out: &mut impl Write, body: &[u8]) -> io::Result<()> {
    let len = u32::try_from(body.len()).map_err(|_| io::Error::other("message too long"))?;
    out.write_all(&len.to_le_bytes())?;
    out.write_all(body)?;
    out.flush()
}

/// Writes one message; one [`read`] would refuse is refused here instead (`InvalidInput`, nothing written).
pub(crate) fn write<T: Serialize>(out: &mut impl Write, message: &T) -> io::Result<()> {
    write_body(out, &encode(message)?)
}

/// Reads one message; `Ok(None)` at a clean end of the stream. A body that isn't a `T` is `InvalidData`, after
/// which the stream is still in step; any other error ends it.
pub(crate) fn read<T: for<'de> Deserialize<'de>>(input: &mut impl Read) -> io::Result<Option<T>> {
    let mut len = [0; 4];
    match input.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "message too long"));
    }
    let mut body = vec![0; len];
    input.read_exact(&mut body)?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn engine_rate() -> u32 {
    48_000
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::{BackendKind, EngineEvent, InsertSpec, MAX_MESSAGE, Request, SlotSpec, StripSpec, read, write};

    #[test]
    fn messages_round_trip_length_prefixed() {
        let sent = [
            Request::Monitor {
                on: true,
                first_output: 2,
            },
            Request::Strips {
                strips: vec![StripSpec {
                    id: 0,
                    input: super::InputSpec::Mono(0),
                    mix: super::MixSpec::default(),
                    slots: vec![None],
                    instrument: true,
                    gate: Some(super::GateSpec {
                        on: true,
                        threshold_db: -42.5,
                        strong: true,
                        auto_level: true,
                    }),
                }],
            },
            Request::Move {
                from: (0, 1),
                to: (1, 0),
            },
            Request::Gate {
                strip: 1,
                gate: super::GateSpec {
                    on: false,
                    threshold_db: -60.0,
                    strong: false,
                    auto_level: false,
                },
            },
            Request::Protect { on: false },
            Request::TrackSend { on: true },
            Request::SongOut { gain: 0.5 },
            Request::OpenInput {
                input: super::InputPick {
                    label: "Default - Microphone (Yeti)".into(),
                    id: "y1".into(),
                    others: vec!["Line (Focusrite USB Audio)".into()],
                    backend: BackendKind::Wasapi,
                    output: None,
                    shared: true,
                    browser_mics: Vec::new(),
                    friends_output: "Speakers".into(),
                    sample_rate: 48_000,
                    buffer: 128,
                    inputs: 2,
                    outputs: 2,
                },
            },
            Request::Close,
            Request::Measure { output: 1, input: 0 },
            Request::Devices {
                backend: BackendKind::Null,
            },
            Request::JamSong {
                private: false,
                tracks: vec![super::JamTrack {
                    gain: 0.5,
                    pan: -0.25,
                    mono: true,
                    mute: false,
                    stem: None,
                    rack: 0,
                    notes: Vec::new(),
                    pieces: vec![super::JamPiece {
                        path: "jam/cache/b1.wav".into(),
                        start: 960.0,
                        at: 10.0,
                        len: 480.0,
                        gain: 1.0,
                        fade_in: 48.0,
                        fade_out: 0.0,
                    }],
                }],
            },
            Request::JamPlay {
                from: 96_000.0,
                lead: 0.0,
            },
            Request::JamStop,
            Request::JamSeek { to: 12.5 },
            Request::JamLoop {
                span: Some((0.0, 192_000.0)),
            },
            Request::JamLoop { span: None },
        ];
        let mut pipe = Vec::new();
        for m in &sent {
            write(&mut pipe, m).unwrap();
        }
        let mut input = pipe.as_slice();
        for m in &sent {
            assert_eq!(read::<Request>(&mut input).unwrap().as_ref(), Some(m));
        }
        assert_eq!(read::<Request>(&mut input).unwrap(), None);
    }

    #[test]
    fn aux_sources_and_the_output_elsewhere_round_trip() {
        let sent = [
            Request::Aux {
                slot: 1,
                source: Some(super::AuxSource::App { name: "Spotify".into() }),
            },
            Request::Aux {
                slot: 0,
                source: Some(super::AuxSource::Device {
                    backend: BackendKind::Wasapi,
                    id: "{0.0.1.00000000}.{cable}".into(),
                    first_input: 0,
                    mono: false,
                }),
            },
            Request::Aux { slot: 2, source: None },
            Request::Output {
                output: Some(super::OutputSpec {
                    backend: BackendKind::Wasapi,
                    id: "{0.0.0.00000000}.{speakers}".into(),
                    first_output: 0,
                }),
            },
            Request::Output { output: None },
        ];
        let mut pipe = Vec::new();
        for m in &sent {
            write(&mut pipe, m).unwrap();
        }
        let mut input = pipe.as_slice();
        for m in &sent {
            assert_eq!(read::<Request>(&mut input).unwrap().as_ref(), Some(m));
        }
    }

    #[test]
    fn an_insert_failure_carries_its_uid_and_older_events_read_without_one() {
        let failed = EngineEvent::Failed {
            what: "insert".into(),
            at: Some((0, 1)),
            reason: "gone".into(),
            uid: Some("ABCD".into()),
        };
        let text = serde_json::to_string(&failed).unwrap();
        assert!(text.contains(r#""uid":"ABCD""#), "{text}");
        assert_eq!(serde_json::from_str::<EngineEvent>(&text).unwrap(), failed);
        // without one it's as before, so an older reader takes it and it reads back
        let other = EngineEvent::Failed {
            what: "open".into(),
            at: None,
            reason: "busy".into(),
            uid: None,
        };
        let none = serde_json::to_string(&other).unwrap();
        assert!(!none.contains("uid"), "{none}");
        assert_eq!(serde_json::from_str::<EngineEvent>(&none).unwrap(), other);
    }

    #[test]
    fn the_loopback_pair_is_found_by_its_inputs_names() {
        let names = |n: &[&str]| n.iter().map(|&s| s.to_owned()).collect::<Vec<_>>();
        assert_eq!(
            super::loopback_pair(&names(&["Mic 1", "Mic 2", "Loopback 1", "Loopback 2"])),
            Some(2)
        );
        assert_eq!(
            super::loopback_pair(&names(&["In 1", "LOOP-BACK L", "Loop-back R"])),
            Some(1)
        );
        assert_eq!(
            super::loopback_pair(&names(&["Loopback", "In 2"])),
            None,
            "one alone isn't a pair"
        );
        assert_eq!(super::loopback_pair(&[]), None);
    }

    #[test]
    fn an_aux_input_reads_its_slot_past_the_device_and_past_the_last_slot_silence() {
        use pf_audio::InputRoute;
        let base = crate::edge::AUX_BASE as u16;
        assert_eq!(super::InputSpec::Aux(0).to_route(), InputRoute::Stereo(base));
        assert_eq!(super::InputSpec::Aux(3).to_route(), InputRoute::Stereo(base + 6));
        assert_eq!(
            super::InputSpec::Aux(4).to_route(),
            InputRoute::Stereo(u16::MAX - 1),
            "no slot: no channel"
        );
        let stems = crate::jam::STEM_BASE as u16;
        assert_eq!(stems, base + 8, "the stems follow the aux slots");
        assert_eq!(super::InputSpec::Jam(1).to_route(), InputRoute::Stereo(stems + 2));
        assert_eq!(super::InputSpec::Jam(16).to_route(), InputRoute::Stereo(u16::MAX - 1));
    }

    #[test]
    fn an_audio_unit_slot_round_trips_tagged_au() {
        let slot = super::SlotSpec {
            uid: "au:aufx:dely:appl".into(),
            name: "AUDelay".into(),
            insert: super::InsertSpec::Au {
                component_type: u32::from_be_bytes(*b"aufx"),
                sub_type: u32::from_be_bytes(*b"dely"),
                manufacturer: u32::from_be_bytes(*b"appl"),
                state: vec![0x62, 0x70, 0x6c, 0x69],
            },
            bypass: false,
        };
        let json = serde_json::to_string(&slot).unwrap();
        assert!(json.contains(r#""kind":"au""#), "{json}");
        assert_eq!(serde_json::from_str::<super::SlotSpec>(&json).unwrap(), slot);
        let stateless =
            r#"{"uid":"u","name":"n","insert":{"kind":"au","component_type":1,"sub_type":2,"manufacturer":3}}"#;
        assert!(
            serde_json::from_str::<super::SlotSpec>(stateless).is_ok(),
            "the state is optional"
        );
    }

    #[test]
    fn an_oversized_length_is_refused_before_allocating() {
        let mut input: &[u8] = &u32::MAX.to_le_bytes();
        let e = read::<Request>(&mut input).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{e}"); // not read_exact's end of input
    }

    fn vst3(component: Vec<u8>) -> SlotSpec {
        SlotSpec {
            uid: "vst3:x".into(),
            name: "X".into(),
            insert: InsertSpec::Vst3 {
                bundle: "x.vst3".into(),
                class: "0".repeat(32),
                component,
                controller: vec![1, 2],
                instrument: false,
            },
            bypass: false,
        }
    }

    #[test]
    fn notes_and_live_keys_round_trip_and_a_message_without_them_reads_as_before() {
        let track = r#"{"gain":1.0,"pan":0.0,"mono":false,"mute":false,"pieces":[]}"#;
        let mut track: super::JamTrack = serde_json::from_str(track).unwrap();
        assert_eq!(track.notes, []);
        track.notes.push(super::JamNote {
            start: 480.0,
            len: 240.0,
            key: 60,
            velocity: 100,
        });
        for m in [
            Request::JamSong {
                tracks: vec![track],
                private: false,
            },
            Request::JamKey {
                stem: 2,
                key: 60,
                velocity: 0,
            },
            Request::JamKeysUp,
        ] {
            let json = serde_json::to_string(&m).unwrap();
            assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), m, "{json}");
        }
        let insert = r#"{"kind":"vst3","bundle":"x.vst3","class":"0"}"#;
        assert!(!serde_json::from_str::<InsertSpec>(insert).unwrap().is_instrument());
    }

    #[test]
    fn plugin_state_goes_as_base64_not_a_number_array() {
        let state: Vec<u8> = (0..=255).cycle().take(3_000).collect();
        let json = serde_json::to_string(&vst3(state.clone())).unwrap();
        assert!(json.len() < 4_200, "{} bytes for 3,000", json.len());
        assert!(json.contains("\"controller\":\"AQI=\""), "{json}");
        let back: SlotSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(back, vst3(state));
    }

    #[test]
    fn a_message_too_long_to_read_is_refused_on_write_with_nothing_written() {
        let huge = Request::Place {
            strip: 0,
            slot: 0,
            insert: Some(vst3(vec![0; MAX_MESSAGE / 4 * 3 + 3])), // its base64 just past the limit
        };
        let mut pipe = Vec::new();
        let e = write(&mut pipe, &huge).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        assert!(pipe.is_empty(), "the stream stays in step");
        let event = EngineEvent::Ready;
        write(&mut pipe, &event).unwrap();
        assert_eq!(read::<EngineEvent>(&mut pipe.as_slice()).unwrap(), Some(event));
    }
}

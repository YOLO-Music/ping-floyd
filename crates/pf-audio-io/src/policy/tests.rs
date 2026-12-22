//! The device policy against made-up devices and backends: the cases today's `native-pick.test.js` covers.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use pf_audio::{BufferSize, Planar, SampleRate};

use super::*;
use crate::StreamStats;

fn devices(names: &[&str]) -> Vec<DeviceInfo> {
    names
        .iter()
        .map(|&n| DeviceInfo {
            id: DeviceId(n.into()),
            name: n.into(),
            inputs: 2,
            outputs: 2,
            sample_rates: vec![SampleRate::ENGINE],
            buffer_sizes: vec![BufferSize::F128],
            input_names: Vec::new(),
        })
        .collect()
}

const ASIO: [&str; 4] = [
    "ASIO Stadium",
    "Focusrite USB ASIO",
    "NeuralDSP Quad Cortex",
    "Realtek ASIO",
];
const MICS: [&str; 5] = [
    "Analogue 1 + 2 (Focusrite USB Audio)",
    "Microphone (Logitech BRIO)",
    "Microphone (Realtek(R) Audio)",
    "Quad Cortex (1+2) (Quad Cortex)",
    "Microphone (Yeti Stereo Microphone)",
];

fn picked(p: Option<Pick<'_>>) -> (&'static str, String) {
    match p {
        Some(Pick::Asio(d)) => ("ASIO", d.name.clone()),
        Some(Pick::WindowsAudio(d)) => ("Windows audio", d.name.clone()),
        None => ("none", String::new()),
    }
}

#[test]
fn its_asio_driver_when_one_matches_else_the_same_device_through_windows_audio() {
    let (asio, mics) = (devices(&ASIO), devices(&MICS));
    let pick = |label, others: &[&str]| picked(device_for(label, "", &asio, &mics, others));
    let asio_ = |n: &str| ("ASIO", n.to_owned());
    let wasapi = |n: &str| ("Windows audio", n.to_owned());
    assert_eq!(
        pick("Analogue 1 + 2 (Focusrite USB Audio)", &[]),
        asio_("Focusrite USB ASIO")
    );
    assert_eq!(
        pick("Quad Cortex (1+2) (Quad Cortex)", &[]),
        asio_("NeuralDSP Quad Cortex")
    );
    assert_eq!(
        pick("Default - Microphone (Realtek(R) Audio)", &[]),
        asio_("Realtek ASIO")
    );
    // no driver for it: Windows audio, by the endpoint name the browser shows around it
    assert_eq!(
        pick("Microphone (Logitech BRIO)", &[]),
        wasapi("Microphone (Logitech BRIO)")
    );
    assert_eq!(
        pick("Default - Microphone (Yeti Stereo Microphone) (046d:0ab7)", &[]),
        wasapi("Microphone (Yeti Stereo Microphone)")
    );
    // no label (nothing picked): a driver matching another input, else the default input's, else the first
    assert_eq!(
        pick("", &["Analogue 1 + 2 (Focusrite USB Audio)"]),
        asio_("Focusrite USB ASIO")
    );
    assert_eq!(pick("", &[]), asio_("Focusrite USB ASIO"));
    let webcam = devices(&["Microphone (Logitech BRIO)"]);
    assert_eq!(picked(device_for("", "", &asio, &webcam, &[])), asio_("ASIO Stadium"));
    // no driver at all: another input's endpoint, else the first
    assert_eq!(
        picked(device_for("", "", &[], &mics, &["Microphone (Logitech BRIO)"])),
        wasapi("Microphone (Logitech BRIO)")
    );
    assert_eq!(
        picked(device_for("", "", &[], &mics, &[])),
        wasapi("Analogue 1 + 2 (Focusrite USB Audio)")
    );
    assert_eq!(picked(device_for("", "", &[], &[], &[])).0, "none");
}

#[test]
fn a_named_input_that_isnt_there_is_never_swapped_for_another() {
    let (asio, mics) = (devices(&ASIO), devices(&MICS));
    let gone = "Microphone (Jabra Evolve)";
    let others = ["Microphone (Logitech BRIO)"];
    assert_eq!(device_for(gone, "", &asio, &mics, &others), None);
    assert_eq!(device_for(gone, "", &[], &mics, &others), None);
    // a name that only starts like it is another device's
    let short = devices(&["USB Audio"]);
    assert_eq!(device_for("USB Audio CODEC (08bb:2902)", "", &[], &short, &[]), None);
    // the system's default follows it, whatever it was called when it was saved
    for label in ["default", "Default - Microphone (Jabra Evolve)"] {
        assert_eq!(
            picked(device_for(label, "", &[], &mics, &others)).0,
            "Windows audio",
            "{label}"
        );
    }
}

/// #1386's review: a Mac gives two mics alike the very same name.
#[test]
fn of_two_inputs_with_one_name_the_id_says_which() {
    let mut mics = devices(&["USB Audio Device", "USB Audio Device"]);
    mics[0].id = DeviceId("a".into());
    mics[1].id = DeviceId("b".into());
    let pick = |id: &str| match device_for("USB Audio Device", id, &[], &mics, &[]) {
        Some(Pick::WindowsAudio(d)) => d.id.0.clone(),
        other => format!("{other:?}"),
    };
    assert_eq!((pick("a").as_str(), pick("b").as_str()), ("a", "b"));
    assert_eq!(pick("gone"), "None", "never the other one");
    assert_eq!(pick(""), "None", "not known yet: neither");
}

#[test]
fn usb_only_breaks_a_tie() {
    let drivers = devices(&["Focusrite Thunderbolt ASIO", "Focusrite USB ASIO"]);
    let name = |l| asio_for(l, &drivers, &[], None).map(|d| d.name.as_str());
    assert_eq!(name("Analogue 1 + 2 (Focusrite USB Audio)"), Some("Focusrite USB ASIO"));
    assert_eq!(
        name("Analogue 1 + 2 (Focusrite Audio)"),
        Some("Focusrite Thunderbolt ASIO"),
        "a tie stays first"
    );
    let asio = devices(&ASIO);
    assert_eq!(
        asio_for("Microphone (Logitech BRIO)", &asio, &[], None).map(|d| d.name.as_str()),
        Some("ASIO Stadium"),
        "nothing shared: the first"
    );
}

#[test]
fn exclusive_is_not_asked_for_when_the_browser_or_friends_output_needs_the_device() {
    let (mic, out) = ("Microphone (Realtek(R) Audio)", Some("Speakers (Realtek(R) Audio)"));
    assert!(!must_share(
        mic,
        out,
        false,
        &["Microphone (Logitech BRIO)"],
        "Headphones (USB)"
    ));
    assert!(must_share(
        mic,
        out,
        false,
        &["Default - Microphone (Realtek(R) Audio)"],
        "Headphones (USB)"
    ));
    assert!(must_share(
        mic,
        out,
        false,
        &[],
        "Default - Speakers (Realtek(R) Audio)"
    ));
    assert!(
        must_share(mic, out, true, &[], "Headphones (USB)"),
        "Use shared mode is kept"
    );
    // one name for both sides: compared as its own output
    assert!(must_share(
        "Headset (Jabra Evolve)",
        None,
        false,
        &[],
        "Default - Headset (Jabra Evolve)"
    ));
    assert!(!must_share(
        "Headset (Jabra Evolve)",
        None,
        false,
        &[],
        "Speakers (Realtek(R) Audio)"
    ));
}

/// A made-up backend: refuses with `refuse`, else streams adding `clicks` dropouts per stats call.
struct Fake {
    name: &'static str,
    refuse: Option<Error>,
    clicks: u64,
    calls: RefCell<Vec<String>>,
}

impl Fake {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            refuse: None,
            clicks: 0,
            calls: RefCell::new(Vec::new()),
        }
    }
}

struct FakeStream {
    clicks: u64,
    asked: Arc<AtomicU64>,
}

impl Stream for FakeStream {
    fn stats(&self) -> StreamStats {
        StreamStats {
            dropouts: self.clicks * self.asked.fetch_add(1, Relaxed),
            ..StreamStats::default()
        }
    }
}

impl Backend for Fake {
    fn name(&self) -> &'static str {
        self.name
    }

    fn devices(&self) -> Result<Vec<DeviceInfo>, Error> {
        Ok(Vec::new())
    }

    fn open(&self, _: &DeviceId, config: StreamConfig, _: Box<dyn AudioCallback>) -> Result<Box<dyn Stream>, Error> {
        self.calls.borrow_mut().push(format!("open {}", config.buffer.frames()));
        match &self.refuse {
            Some(e) => Err(e.clone()),
            None => Ok(Box::new(FakeStream {
                clicks: self.clicks,
                asked: Arc::new(AtomicU64::new(0)),
            })),
        }
    }
}

struct Silent;
impl AudioCallback for Silent {
    fn process(&mut self, _: &Planar<'_>, output: &mut Planar<'_>) {
        output.silence();
    }
}

fn config(buffer: BufferSize) -> StreamConfig {
    StreamConfig {
        sample_rate: SampleRate::ENGINE,
        buffer,
        inputs: 1,
        outputs: 0,
    }
}

fn open(exclusive: &Fake, shared: &Fake, exclusive_first: bool) -> Result<Opened, Error> {
    let shared_try = Attempt {
        backend: shared,
        config: config(BufferSize::Device(std::num::NonZeroU32::new(480).unwrap())),
        must_run_clean: false,
    };
    let tries = if exclusive_first {
        vec![
            Attempt {
                backend: exclusive,
                config: config(BufferSize::F64),
                must_run_clean: true,
            },
            shared_try,
        ]
    } else {
        vec![shared_try]
    };
    let waited = RefCell::new(Duration::ZERO);
    let r = open_first(&DeviceId("mic".into()), &tries, &mut || Box::new(Silent), &|d| {
        *waited.borrow_mut() += d;
    });
    assert!(*waited.borrow() <= SETTLE + LISTEN);
    r
}

#[test]
fn exclusive_first_kept_only_when_clean_else_shared_at_its_own_period() {
    let (ex, sh) = (Fake::new("WASAPI exclusive"), Fake::new("WASAPI"));
    let o = open(&ex, &sh, true).unwrap();
    assert_eq!(
        (o.path, o.config.buffer, o.refused),
        ("WASAPI exclusive", BufferSize::F64, None)
    );
    assert!(sh.calls.borrow().is_empty());

    let busy = Fake {
        refuse: Some(Error::DeviceBusy),
        ..Fake::new("WASAPI exclusive")
    };
    let o = open(&busy, &sh, true).unwrap();
    assert_eq!(o.path, "WASAPI");
    assert_eq!(o.config.buffer.frames(), 480);
    assert_eq!(o.refused.as_deref(), Some("the audio device is busy"));

    let clicks = Fake {
        clicks: 3,
        ..Fake::new("WASAPI exclusive")
    };
    let o = open(&clicks, &sh, true).unwrap();
    assert_eq!(
        (o.path, o.refused.as_deref()),
        ("WASAPI", Some("it clicked in WASAPI exclusive"))
    );

    let ex = Fake::new("WASAPI exclusive");
    assert_eq!(
        open(&ex, &sh, false).unwrap().path,
        "WASAPI",
        "shared asked: straight there"
    );
    assert!(ex.calls.borrow().is_empty());

    let rate = Fake {
        refuse: Some(Error::Rate(Some(44_100))),
        ..Fake::new("WASAPI")
    };
    assert!(
        matches!(open(&busy, &rate, true), Err(Error::Rate(Some(44_100)))),
        "the last error"
    );
}

#[test]
fn a_failed_open_says_where_to_set_48_khz_or_what_to_close() {
    assert_eq!(
        open_failed("Microphone (Yeti)", Api::WindowsAudio, &Error::Rate(Some(44_100))),
        "Microphone (Yeti) runs at 44,100 Hz. Set it to 48,000 Hz (Sound settings → the device → Properties → Advanced), then pick it again."
    );
    assert_eq!(
        open_failed("Quad Cortex", Api::CoreAudio, &Error::Rate(Some(96_000))),
        "Quad Cortex runs at 96,000 Hz. Set it to 48,000 Hz (Audio MIDI Setup → the device → Format), then pick it again."
    );
    assert!(open_failed("Focusrite USB ASIO", Api::Asio, &Error::Rate(None)).contains("can't run at 48 kHz now"));
    assert_eq!(
        open_failed("Microphone (BRIO)", Api::WindowsAudio, &Error::DeviceBusy),
        "Windows couldn't open Microphone (BRIO) (the audio device is busy). Close other apps using it, or install its maker's ASIO driver, then pick it again."
    );
    assert!(open_failed("Focusrite USB ASIO", Api::Asio, &Error::DeviceBusy).contains("close other apps"));
    assert_eq!(thousands(48_000), "48,000");
    assert_eq!(thousands(1_000_000), "1,000,000");
    assert_eq!(thousands(800), "800");
    assert!(no_device_how(Api::Asio).contains("ASIO driver is best"));
    assert!(no_device_how(Api::CoreAudio).contains("Audio MIDI Setup"));
}

/// A stream that reports what it's given.
struct Ended(StreamStats, Option<Error>);
impl Stream for Ended {
    fn stats(&self) -> StreamStats {
        self.0
    }

    fn ended(&self) -> Option<Error> {
        self.1.clone()
    }
}

#[test]
fn a_stream_that_stops_says_why_and_only_a_reset_reopens_by_itself() {
    let none = StreamStats::default();
    let moved = StreamStats {
        rate_changes: 1,
        ..none
    };
    assert_eq!(Stopped::of(&Ended(none, None)), None);
    assert_eq!(
        Stopped::of(&Ended(moved, None)),
        Some(Stopped::RateMoved),
        "closed even while it runs"
    );
    assert_eq!(
        Stopped::of(&Ended(moved, Some(Error::DeviceGone))),
        Some(Stopped::RateMoved),
        "the rate first"
    );
    assert_eq!(
        Stopped::of(&Ended(none, Some(Error::DeviceGone))),
        Some(Stopped::Unplugged)
    );
    let reset = Stopped::of(&Ended(none, Some(Error::Reset))).unwrap();
    assert!(reset.reopens_by_itself());
    assert!(!Stopped::Unplugged.reopens_by_itself());
    assert_eq!(
        Stopped::Unplugged.says("Focusrite USB ASIO", Api::Asio),
        "Focusrite USB ASIO stopped (unplugged?). Plug it back in, then pick it again."
    );
    assert!(
        Stopped::RateMoved
            .says("Speakers", Api::WindowsAudio)
            .contains("Set it to 48,000 Hz (Sound settings")
    );
    assert!(matches!(
        Stopped::of(&Ended(none, Some(Error::Driver("x".into())))),
        Some(Stopped::Failed(_))
    ));
}

#[test]
fn a_fresh_strip_opens_the_default_input_not_the_first_listed_and_only_the_channels_it_has() {
    let mut mics = devices(&["USB interface", "Built-in mic"]);
    default_first(&mut mics, Some("Built-in mic"));
    let pick = picked(device_for("", "", &[], &mics, &[]));
    assert_eq!(pick, ("Windows audio", "Built-in mic".into()));
    // another strip's input still comes before the default
    let pick = picked(device_for("", "", &[], &mics, &["USB interface"]));
    assert_eq!(pick.1, "USB interface");
    // a Mac's built-in mic: 1 in, 0 out, asked for 2 and 2
    let mic = DeviceInfo {
        inputs: 1,
        outputs: 0,
        ..mics[0].clone()
    };
    // and a Windows capture endpoint, which refuses any output: friends play on the default output (#1396)
    assert_eq!(channels(&mic, 2, 2), (1, 0));
    assert_eq!(channels(&mics[0], 2, 2), (2, 2));
}

/// #1396: an output-only driver (a DAC's) opened with no inputs, and the mic was silent without a word.
#[test]
fn an_asio_driver_without_inputs_is_never_a_mics() {
    let mics = devices(&MICS);
    let mut asio = devices(&["Focusrite USB ASIO", "Realtek ASIO"]);
    asio[0].inputs = 0;
    let own = picked(device_for(MICS[0], "", &asio, &mics, &[]));
    assert_eq!(own, ("Windows audio", MICS[0].into()));
    assert_eq!(picked(device_for("", "", &asio, &mics, &[])).1, "Realtek ASIO");
    asio.truncate(1);
    assert_eq!(
        picked(device_for("", "", &asio, &mics, &[])),
        ("Windows audio", MICS[0].into())
    );
}

#[test]
fn a_strip_saved_on_an_asio_driver_opens_that_one_or_nothing() {
    let (asio, mics) = (
        devices(&["Focusrite Thunderbolt ASIO", "Focusrite USB ASIO"]),
        devices(&MICS),
    );
    let pick = |name: &str| picked(device_for(name, &format!("{ASIO_ID}{name}"), &asio, &mics, &[]));
    assert_eq!(pick("Focusrite USB ASIO"), ("ASIO", "Focusrite USB ASIO".into()));
    assert_eq!(pick("Focusrite Thunderbolt ASIO").1, "Focusrite Thunderbolt ASIO");
    // gone: another driver of its brand isn't it, nor is its brand's mic
    assert_eq!(pick("Focusrite Red ASIO").0, "none");
}

#[test]
fn a_chosen_windows_endpoint_is_never_swapped_for_its_asio_driver() {
    let asio = devices(&ASIO);
    let pair = "Analogue 3 + 4 (Focusrite USB Audio)";
    let id = "{0.0.1.00000000}.{made-up}";
    let mut mics = devices(&[pair]);
    mics[0].id = DeviceId(id.into());
    let open = |label, id, mics| picked(device_for(label, id, drivers_for(label, id, &asio), mics, &[]));
    assert_eq!(open(pair, id, &mics), ("Windows audio", pair.to_owned()));
    // unplugged: said to be missing, not opened on the driver
    assert_eq!(open(pair, id, &[]).0, "none");
    // saved under another id (another port or computer): the same name, still not the driver
    let other = "{0.0.1.00000000}.{another}";
    assert_eq!(open(pair, other, &mics), ("Windows audio", pair.to_owned()));
    // the system's default, and a name saved by today's app (no Windows id), still take the driver
    let driver = ("ASIO", "Focusrite USB ASIO".to_owned());
    assert_eq!(
        open("Default - Analogue 3 + 4 (Focusrite USB Audio)", id, &mics),
        driver
    );
    assert_eq!(open(pair, "3f9a0c-browser-id", &mics), driver);
}

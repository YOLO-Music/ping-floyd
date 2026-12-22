//! The device policy for a Low latency strip (parity.md, "The native engine and effects"): which
//! device it opens, how, and what the user is told. Data and plain words; the engine acts on them and
//! the mixer shows them. Ported from today's `renderer/native-pick.ts`.

use std::time::Duration;

use pf_audio::{AudioCallback, StreamConfig};

use crate::{Backend, DeviceId, DeviceInfo, Error, Stream};

/// A device API, as the user's words name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Api {
    /// An ASIO driver (Windows).
    Asio,
    /// WASAPI, exclusive or shared (Windows).
    WindowsAudio,
    /// The Mac's HAL.
    CoreAudio,
}

impl Api {
    /// Where the user sets a device to 48,000 Hz.
    #[must_use]
    pub const fn rate_setting(self) -> &'static str {
        match self {
            Self::Asio => "its control panel",
            Self::WindowsAudio => "Sound settings → the device → Properties → Advanced",
            Self::CoreAudio => "Audio MIDI Setup → the device → Format",
        }
    }
}

/// What a Low latency strip says when no device is listed at all; [`no_device_how`] says what to do.
pub const NO_DEVICE: &str = "Low latency needs an audio device: none is listed.";

/// What to do about [`NO_DEVICE`] on this computer.
#[must_use]
pub const fn no_device_how(api: Api) -> &'static str {
    match api {
        Api::CoreAudio => {
            "Plug it in (most need no driver on a Mac), set it to 48 kHz in Audio MIDI Setup, then open the mixer again."
        }
        Api::Asio | Api::WindowsAudio => {
            "Plug in your mic or interface (its maker's ASIO driver is best, if it has one), then open the mixer again."
        }
    }
}

/// Words that say nothing about a device's brand.
const NOISE: [&str; 17] = [
    "asio",
    "audio",
    "usb",
    "driver",
    "microphone",
    "mic",
    "input",
    "line",
    "analogue",
    "analog",
    "generic",
    "low",
    "latency",
    "device",
    "virtual",
    "default",
    "communications",
];

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
}

fn brand_words(s: &str) -> impl Iterator<Item = String> + '_ {
    words(s).filter(|w| w.len() > 2 && !NOISE.contains(&w.as_str()))
}

/// An ASIO driver can be outputs only (a DAC's): never a mic's.
fn with_inputs(drivers: &[DeviceInfo]) -> impl Iterator<Item = &DeviceInfo> {
    drivers.iter().filter(|d| d.inputs > 0)
}

/// The device sharing the most brand words with `labels`; "usb" only breaks a tie (Focusrite USB
/// over Focusrite Thunderbolt for a USB interface). None shares one: `None`.
fn brand_match<'a>(labels: &[&str], devices: &'a [DeviceInfo]) -> Option<&'a DeviceInfo> {
    let said: Vec<String> = labels.iter().flat_map(|l| words(l)).collect();
    let usb = said.iter().any(|w| w == "usb");
    let score = |d: &DeviceInfo| {
        2 * brand_words(&d.name).filter(|w| said.contains(w)).count()
            + usize::from(usb && words(&d.name).any(|w| w == "usb"))
    };
    let mut best: Option<(&DeviceInfo, usize)> = None;
    for d in with_inputs(devices) {
        let s = score(d);
        if s > best.map_or(1, |(_, b)| b) {
            best = Some((d, s));
        }
    }
    best.map(|(d, _)| d)
}

/// The ASIO driver for a Windows input name: the one sharing the most brand words with it ("Focusrite
/// USB ASIO" for "Analogue 1 + 2 (Focusrite USB Audio)"), else the first matching any of `others`
/// (the other inputs), else the `default` input's, else the first.
#[must_use]
pub fn asio_for<'a>(
    label: &str,
    drivers: &'a [DeviceInfo],
    others: &[&str],
    default: Option<&str>,
) -> Option<&'a DeviceInfo> {
    brand_match(&[label], drivers)
        .or_else(|| brand_match(others, drivers))
        .or_else(|| brand_match(&[default?], drivers))
        .or(with_inputs(drivers).next())
}

/// The name among `names` that an input's label is ("Default - Microphone (Yeti) (046d:0ab7)" is
/// "Microphone (Yeti)"): Windows audio and the browser both use the endpoint's friendly name.
fn named<'a>(label: &str, names: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let label = label
        .strip_prefix("Default - ")
        .or_else(|| label.strip_prefix("Communications - "))
        .unwrap_or(label);
    // the browser adds only a " (046d:0ab7)" after it: a longer name is another device's
    let is = |n: &str| (label.strip_prefix(n)).is_some_and(|rest| rest.is_empty() || rest.starts_with(" ("));
    names.filter(|n| !n.is_empty() && is(n)).max_by_key(|n| n.len())
}

/// An input saved as the system's default ("Default - Microphone (Yeti)", "default"): it follows the default.
#[must_use]
pub fn is_default(label: &str) -> bool {
    label == "default" || label.starts_with("Default - ")
}

/// The system's default (`id`) ahead of the rest, so "the first listed" means it.
pub fn default_first(devices: &mut [DeviceInfo], id: Option<&str>) {
    devices.sort_by_key(|d| Some(d.id.0.as_str()) != id);
}

/// The channels to open on `device`: what was asked, but never more than it has, and no outputs without a pair (friends
/// then play on another device: a Windows audio input has none, and refuses to open with any).
#[must_use]
pub fn channels(device: &DeviceInfo, inputs: u16, outputs: u16) -> (u16, u16) {
    let outputs = match device.outputs {
        0 | 1 => 0,
        has => outputs.min(has),
    };
    (inputs.min(device.inputs), outputs)
}

/// Which device a Low latency strip opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick<'a> {
    /// Its ASIO driver.
    Asio(&'a DeviceInfo),
    /// The same device through Windows audio: open it with `windows::open_windows_audio`.
    WindowsAudio(&'a DeviceInfo),
}

/// Before an ASIO driver's name in the id of a strip saved on it (no device list has drivers; pf-core writes the same).
pub const ASIO_ID: &str = "asio:";

/// The ASIO drivers that may run in place of the input saved as `label` and `id`: none when `id` is a Windows audio
/// endpoint the user chose (not the system's default), which opens as chosen or says it isn't there.
#[must_use]
pub fn drivers_for<'a>(label: &str, id: &str, asio: &'a [DeviceInfo]) -> &'a [DeviceInfo] {
    if id.starts_with("{0.0.") && !is_default(label) {
        &[]
    } else {
        asio
    }
}

/// The device for a strip whose input is `label` (Windows): an ASIO driver matching it, else that
/// very input through Windows audio, else nothing: friends never get another mic than the one named.
/// An empty label (nothing picked yet) or the system's default ([`is_default`]; pass the default's own name
/// where it's known) takes an ASIO driver matching one of `others`, else the default input's, else the first; with no driver at all,
/// another input's endpoint, else the first. `windows` is Windows audio's capture endpoints, the system's default
/// input listed first where the platform names one ([`default_first`]): that's the last fallback. `id` is the endpoint meant
/// (empty: not known), so of two with the same name the right one opens; without it, two alike are neither. An
/// [`ASIO_ID`] means that very driver.
#[must_use]
pub fn device_for<'a>(
    label: &str,
    id: &str,
    asio: &'a [DeviceInfo],
    windows: &'a [DeviceInfo],
    others: &[&str],
) -> Option<Pick<'a>> {
    let own = |l: &str| {
        let name = named(l, windows.iter().map(|d| d.name.as_str()))?;
        let mut like = windows.iter().filter(|d| d.name == name);
        like.next().filter(|_| like.next().is_none())
    };
    if let Some(name) = id.strip_prefix(ASIO_ID) {
        return with_inputs(asio).find(|d| d.name == name).map(Pick::Asio);
    }
    if let Some(d) = brand_match(&[label], asio) {
        return Some(Pick::Asio(d));
    }
    if !id.is_empty() {
        // an endpoint saved on another computer or port: the same name's
        let same = || id.starts_with("{0.0.").then(|| own(label)).flatten();
        return (windows.iter().find(|d| d.id.0 == id))
            .or_else(same)
            .map(Pick::WindowsAudio);
    }
    if let Some(d) = own(label) {
        return Some(Pick::WindowsAudio(d));
    }
    if !label.is_empty() && !is_default(label) {
        return None;
    }
    if let Some(d) = asio_for(label, asio, others, windows.first().map(|d| d.name.as_str())) {
        return Some(Pick::Asio(d));
    }
    others
        .iter()
        .find_map(|l| own(l))
        .or(windows.first())
        .map(Pick::WindowsAudio)
}

/// Whether a Windows audio device must run shared, never exclusive (which takes it from every other
/// app): the user chose Use shared mode, a browser strip (`browser_mics`) uses the same mic, or
/// friends play through its output (`output`, or the device's own when it has none).
#[must_use]
pub fn must_share(
    device: &str,
    output: Option<&str>,
    chose_shared: bool,
    browser_mics: &[&str],
    friends_output: &str,
) -> bool {
    let same = |label: &str, name: &str| named(label, std::iter::once(name)).is_some();
    chose_shared || browser_mics.iter().any(|l| same(l, device)) || same(friends_output, output.unwrap_or(device))
}

/// How long an exclusive stream runs before its clicks count (a few while it starts are normal).
pub const SETTLE: Duration = Duration::from_millis(700);
/// How long it must then run without a click to be kept.
pub const LISTEN: Duration = Duration::from_millis(1500);

/// One way to open a device, in the order tried.
pub struct Attempt<'a> {
    /// The backend in its mode.
    pub backend: &'a dyn Backend,
    /// What to ask it for.
    pub config: StreamConfig,
    /// Kept only if it runs [`LISTEN`] without a dropout after [`SETTLE`] (WASAPI exclusive:
    /// some pairs glitched several times a second there, measured on today's app).
    pub must_run_clean: bool,
}

/// An open stream and how it got there.
pub struct Opened {
    /// The running stream.
    pub stream: Box<dyn Stream>,
    /// Its backend's name, for "Running on …".
    pub path: &'static str,
    /// What it runs at (a shared fallback runs at the device's own period).
    pub config: StreamConfig,
    /// Why an earlier way was passed over, in plain words.
    pub refused: Option<String>,
}

/// Opens `device` the first way that works and, where asked, runs clean; `make` gives each try its
/// callback. Blocks for [`SETTLE`] + [`LISTEN`] on a try that must run clean (`wait` sleeps).
///
/// # Errors
/// The last try's error when none worked.
pub fn open_first(
    device: &DeviceId,
    attempts: &[Attempt<'_>],
    make: &mut dyn FnMut() -> Box<dyn AudioCallback>,
    wait: &dyn Fn(Duration),
) -> Result<Opened, Error> {
    try_each(device, attempts, make, wait).map_err(|(last, _)| last)
}

/// [`open_first`], with why the first try was passed over beside the last error.
pub(crate) fn try_each(
    device: &DeviceId,
    attempts: &[Attempt<'_>],
    make: &mut dyn FnMut() -> Box<dyn AudioCallback>,
    wait: &dyn Fn(Duration),
) -> Result<Opened, (Error, Option<String>)> {
    let mut refused: Option<String> = None;
    let mut last = Error::DeviceGone;
    for a in attempts {
        match a.backend.open(device, a.config, make()) {
            Ok(stream) => {
                if a.must_run_clean {
                    wait(SETTLE);
                    let before = stream.stats().dropouts;
                    wait(LISTEN);
                    if stream.stats().dropouts > before {
                        let why = format!("it clicked in {}", a.backend.name());
                        refused.get_or_insert_with(|| why.clone());
                        last = Error::Driver(why);
                        continue; // dropping it closes it
                    }
                }
                return Ok(Opened {
                    stream,
                    path: a.backend.name(),
                    config: a.config,
                    refused,
                });
            }
            Err(e) => {
                refused.get_or_insert_with(|| e.to_string());
                last = e;
            }
        }
    }
    Err((last, refused))
}

/// 44100 as "44,100".
fn thousands(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What a failed open tells the user about `device`: where to set 48,000 Hz, or what else to try.
#[must_use]
pub fn open_failed(device: &str, api: Api, e: &Error) -> String {
    let where_ = api.rate_setting();
    match (e, api) {
        (Error::Rate(Some(hz)), _) => format!(
            "{device} runs at {} Hz. Set it to 48,000 Hz ({where_}), then pick it again.",
            thousands(*hz)
        ),
        (Error::Rate(None), _) => {
            format!("{device} can't run at 48 kHz now. Set it to 48,000 Hz ({where_}), then pick it again.")
        }
        (_, Api::WindowsAudio) => format!(
            "Windows couldn't open {device} ({e}). Close other apps using it, or install its maker's ASIO driver, then pick it again."
        ),
        (Error::DeviceBusy, _) => format!("{device} is busy: close other apps using it, then pick it again."),
        _ => format!("{device} didn't open ({e}). Check it's plugged in, then pick it again."),
    }
}

/// Why an open stream stopped by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// Unplugged, or its driver went away.
    Unplugged,
    /// Another app (or the driver's panel) moved its rate off 48 kHz.
    RateMoved,
    /// The ASIO driver asked to be restarted: reopen it at once.
    DriverReset,
    /// Anything else, in the driver's words.
    Failed(String),
}

impl Stopped {
    /// What `stream` reports, polled beside [`Stream::stats`]: `Some` once the engine must close it.
    #[must_use]
    pub fn of(stream: &dyn Stream) -> Option<Self> {
        if stream.stats().rate_changes > 0 {
            return Some(Self::RateMoved);
        }
        Some(match stream.ended()? {
            Error::DeviceGone => Self::Unplugged,
            Error::Reset => Self::DriverReset,
            e => Self::Failed(e.to_string()),
        })
    }

    /// Whether the engine reopens it without the user (a driver reset); the rest wait until the
    /// user picks the device again.
    #[must_use]
    pub const fn reopens_by_itself(&self) -> bool {
        matches!(self, Self::DriverReset)
    }

    /// What the strip says about `device`.
    #[must_use]
    pub fn says(&self, device: &str, api: Api) -> String {
        match self {
            Self::Unplugged => format!("{device} stopped (unplugged?). Plug it back in, then pick it again."),
            Self::RateMoved => format!(
                "Another app moved {device} off 48 kHz, so it stopped. Set it to 48,000 Hz ({}), then pick it again.",
                api.rate_setting()
            ),
            Self::DriverReset => format!("{device}'s driver restarted: reopening it…"),
            Self::Failed(why) => format!("{device} stopped ({why}). Pick it again."),
        }
    }
}

#[cfg(test)]
mod tests;

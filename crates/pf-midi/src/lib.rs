//! MIDI pedal input (#985): the devices on this computer and one open device's messages. The meaning of a message
//! (which note or controller, down or up) lives in pf-desktop's `keys.rs`; this crate only delivers the bytes, and
//! says when the device goes away (midir has no hot-plug callback, so a watcher thread looks once a second).
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use midir::{Ignore, MidiInput, MidiInputConnection};

/// What an open pedal says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    /// One MIDI message (status byte first).
    Data(Vec<u8>),
    /// The device is gone (unplugged); the pedal has closed itself.
    Unplugged,
}

/// The names of the MIDI inputs now present.
#[must_use]
pub fn inputs() -> Vec<String> {
    let Ok(input) = MidiInput::new("pf-list") else {
        return Vec::new();
    };
    input.ports().iter().filter_map(|p| input.port_name(p).ok()).collect()
}

/// An open MIDI input. Dropping it closes the device.
pub struct Pedal {
    _conn: MidiInputConnection<()>,
    stop: Arc<AtomicBool>,
}

impl Drop for Pedal {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Pedal {
    /// Opens the input called `name` and calls `on` (from other threads) with each message, and once with
    /// [`Msg::Unplugged`] if the device disappears.
    pub fn open(name: &str, on: impl Fn(Msg) + Send + Sync + 'static) -> Result<Self, String> {
        let mut input = MidiInput::new("pf-pedal").map_err(|e| e.to_string())?;
        input.ignore(Ignore::All); // no sysex, clock or sensing: a pedal's notes and controllers only
        let port = input
            .ports()
            .into_iter()
            .find(|p| input.port_name(p).is_ok_and(|n| n == name))
            .ok_or_else(|| format!("{name} isn't plugged in."))?;
        let on = Arc::new(on);
        let on2 = on.clone();
        let conn = input
            .connect(
                &port,
                "pf-pedal",
                move |_, bytes, ()| on2(Msg::Data(bytes.to_vec())),
                (),
            )
            .map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, name) = (stop.clone(), name.to_string());
        std::thread::spawn(move || {
            while !stop2.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(1));
                if !stop2.load(Ordering::Relaxed) && !inputs().contains(&name) {
                    on(Msg::Unplugged);
                    return;
                }
            }
        });
        Ok(Self { _conn: conn, stop })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_is_not_there_does_not_open() {
        assert!(Pedal::open("no such pedal", |_| {}).is_err());
    }
}

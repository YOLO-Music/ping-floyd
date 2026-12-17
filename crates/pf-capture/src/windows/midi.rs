//! MIDI in through winmm: every Windows has it, and it needs no async runtime.

use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

use ::windows::Win32::Media::Audio::{
    CALLBACK_FUNCTION, HMIDIIN, MIDIINCAPSW, midiInClose, midiInGetDevCapsW, midiInGetNumDevs, midiInOpen, midiInReset,
    midiInStart, midiInStop,
};
use ::windows::Win32::Media::{MM_MIM_DATA, MMSYSERR_NOERROR};

use crate::{CaptureError, MidiEvent, MidiInput, MidiPort, MidiPortId, Running};

/// Unread events kept before new ones are dropped.
const QUEUE: usize = 1024;

/// What the driver's callback writes to; boxed so its address stays put while the port is open.
struct Context {
    tx: SyncSender<MidiEvent>,
    started: Instant,
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the backend contract: listing can fail on other OSes"
)]
pub(crate) fn midi_inputs() -> Result<Vec<MidiPort>, CaptureError> {
    Ok(ports()
        .into_iter()
        .map(|(_, name, id)| MidiPort {
            id: MidiPortId(id),
            name,
        })
        .collect())
}

/// `(device index, name, id)`: winmm indexes shift on hot-plug, so the id is the name, `#2` on for repeats.
fn ports() -> Vec<(u32, String, String)> {
    // SAFETY: no arguments.
    let count = unsafe { midiInGetNumDevs() };
    let mut out: Vec<(u32, String, String)> = Vec::new();
    for index in 0..count {
        let mut caps = MIDIINCAPSW::default();
        // SAFETY: caps is a valid MIDIINCAPSW of the size we pass.
        if unsafe { midiInGetDevCapsW(index as usize, &raw mut caps, size_of::<MIDIINCAPSW>() as u32) }
            != MMSYSERR_NOERROR
        {
            continue;
        }
        let pname = caps.szPname; // a copy: the struct is packed
        let len = pname.iter().position(|&c| c == 0).unwrap_or(pname.len());
        let name = String::from_utf16_lossy(&pname[..len]);
        let repeat = out.iter().filter(|(_, n, _)| *n == name).count();
        let id = if repeat == 0 {
            name.clone()
        } else {
            format!("{name}#{}", repeat + 1)
        };
        out.push((index, name, id));
    }
    out
}

pub(crate) fn open_midi(id: &MidiPortId) -> Result<MidiInput, CaptureError> {
    let index = ports()
        .into_iter()
        .find(|(_, _, i)| *i == id.0)
        .map(|(index, ..)| index)
        .ok_or(CaptureError::NotFound)?;
    let (tx, events) = mpsc::sync_channel(QUEUE);
    let context = Box::into_raw(Box::new(Context {
        tx,
        started: Instant::now(),
    }));
    let mut handle = HMIDIIN::default();
    // SAFETY: on_midi matches MIDIINPROC; context stays valid until after midiInClose below (or on failure here).
    let opened = unsafe {
        midiInOpen(
            &raw mut handle,
            index,
            Some(on_midi as *const () as usize),
            Some(context as usize),
            CALLBACK_FUNCTION,
        )
    };
    if opened != MMSYSERR_NOERROR {
        // SAFETY: the port didn't open, so the driver never saw context.
        drop(unsafe { Box::from_raw(context) });
        return Err(CaptureError::Os(format!("midiInOpen failed: {opened}")));
    }
    // SAFETY: handle is open; started is set just before the driver's clock starts.
    unsafe {
        (*context).started = Instant::now();
        midiInStart(handle);
    }
    let handle = handle.0 as usize; // HMIDIIN isn't Send; the handle itself is process-wide
    let context = context as usize;
    let running = Running::new(move || {
        let handle = HMIDIIN(handle as _);
        // SAFETY: handle is open; after midiInClose returns the driver calls on_midi no more, so context can go.
        unsafe {
            midiInStop(handle);
            midiInReset(handle);
            midiInClose(handle);
            drop(Box::from_raw(context as *mut Context));
        }
    });
    Ok(MidiInput { events, running })
}

/// The driver's callback: no allocation or blocking (it runs on the driver's thread).
unsafe extern "system" fn on_midi(_: HMIDIIN, msg: u32, instance: usize, param1: usize, param2: usize) {
    if msg != MM_MIM_DATA {
        return;
    }
    // SAFETY: instance is the Context we passed to midiInOpen; it outlives the open port.
    let context = unsafe { &*(instance as *const Context) };
    let bytes = (param1 as u32).to_le_bytes();
    let event = MidiEvent {
        at: context.started + Duration::from_millis(param2 as u64), // ms since midiInStart
        bytes: [bytes[0], bytes[1], bytes[2]],
        len: message_len(bytes[0]),
    };
    let _ = context.tx.try_send(event); // full: the reader is behind, drop the newest
}

/// A short message's length from its status byte.
fn message_len(status: u8) -> u8 {
    match status {
        0xC0..=0xDF | 0xF1 | 0xF3 => 2,
        0xF6..=0xFF => 1,
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_message_lengths() {
        assert_eq!(message_len(0x90), 3); // note on
        assert_eq!(message_len(0xB3), 3); // control change
        assert_eq!(message_len(0xC0), 2); // program change
        assert_eq!(message_len(0xD5), 2); // channel pressure
        assert_eq!(message_len(0xE0), 3); // pitch bend
        assert_eq!(message_len(0xF8), 1); // clock
    }

    #[test]
    fn lists_ports_and_rejects_an_unknown_one() {
        assert!(midi_inputs().is_ok());
        let e = open_midi(&MidiPortId("no such port".into())).err();
        assert_eq!(e, Some(CaptureError::NotFound));
    }

    #[test]
    fn the_driver_callback_never_allocates() {
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let started = Instant::now();
        let context = Context { tx, started };
        let instance = (&raw const context) as usize;
        // SAFETY: instance points at a live Context, as midiInOpen's would.
        assert_no_alloc::assert_no_alloc(|| unsafe {
            on_midi(HMIDIIN::default(), MM_MIM_DATA, instance, 0x7F_3C_90, 5);
        });
        let event = rx.try_recv().unwrap();
        assert_eq!(event.message(), &[0x90, 0x3C, 0x7F]);
        assert_eq!(event.at, started + Duration::from_millis(5));
    }
}

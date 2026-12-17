//! MIDI in through winmm: every Windows has it, and it needs no async runtime.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ::windows::Win32::Foundation::HANDLE;
use ::windows::Win32::Media::Audio::{
    CALLBACK_FUNCTION, HMIDIIN, MIDIINCAPSW, midiInClose, midiInGetDevCapsW, midiInGetNumDevs, midiInOpen, midiInReset,
    midiInStart, midiInStop,
};
use ::windows::Win32::Media::{MM_MIM_DATA, MMSYSERR_NOERROR};
use ::windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject};

use super::Owned;

use crate::{CaptureError, MidiEvent, MidiInput, MidiPort, MidiPortId, Running};

/// Unread events kept before new ones are dropped.
const QUEUE: usize = 1024;

/// What the driver's callback writes to; boxed so its address stays put while the port is open. A lock-free ring
/// and an event: winmm's callback may only call a few functions, `SetEvent` among them, and must never lock.
struct Context {
    ring: rtrb::Producer<MidiEvent>,
    /// The forwarding thread's auto-reset event, as a raw handle (`HANDLE` isn't Send).
    wake: usize,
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
    let (ring, mut incoming) = rtrb::RingBuffer::new(QUEUE);
    // SAFETY: a new unnamed auto-reset event, closed by `finish`.
    let wake = Owned(unsafe { CreateEventW(None, false, false, None) }?);
    let wake_raw = wake.0.0 as usize;
    let done = Arc::new(AtomicBool::new(false));
    let (tx, events) = mpsc::sync_channel(QUEUE);
    let flag = done.clone();
    // moves events from the ring to `events`, off the driver's thread
    let forward = thread::Builder::new()
        .name("pf-capture midi".into())
        .spawn(move || {
            while !flag.load(Ordering::Acquire) {
                // SAFETY: the event outlives this thread (closed after the join).
                unsafe { WaitForSingleObject(HANDLE(wake_raw as _), INFINITE) };
                while let Ok(event) = incoming.pop() {
                    let _ = tx.try_send(event); // full: the reader is behind, drop the newest
                }
            }
        })
        .map_err(|e| CaptureError::Os(e.to_string()))?;
    let context = Box::into_raw(Box::new(Context {
        ring,
        wake: wake_raw,
        started: Instant::now(),
    }));
    let mut handle = HMIDIIN::default();
    // SAFETY: on_midi matches MIDIINPROC; context stays valid until midiInClose succeeds (or forever, see finish).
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
        finish(forward, &done, wake, context, true); // the driver never saw context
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
        // SAFETY: handle is open; once midiInClose succeeds the driver calls on_midi no more.
        let closed = unsafe {
            midiInStop(handle);
            midiInReset(handle);
            midiInClose(handle)
        } == MMSYSERR_NOERROR;
        finish(forward, &done, wake, context as *mut Context, closed);
    });
    Ok(MidiInput { events, running })
}

/// Stops the forwarding thread, then frees the callback's context and event if the driver can no longer use them.
fn finish(forward: JoinHandle<()>, done: &AtomicBool, wake: Owned, context: *mut Context, free: bool) {
    done.store(true, Ordering::Release);
    // SAFETY: the event is open until `wake` drops below.
    let _ = unsafe { SetEvent(wake.0) };
    let _ = forward.join();
    if free {
        // SAFETY: made by Box::into_raw in open_midi; the driver no longer has it.
        drop(unsafe { Box::from_raw(context) });
    } else {
        // shortcut: the port didn't close, so the driver may still call on_midi: its context and event leak on
        // purpose (a few bytes, only on a driver error) rather than be freed under it.
        std::mem::forget(wake);
    }
}

/// The driver's callback: no allocation or blocking (it runs on the driver's thread).
unsafe extern "system" fn on_midi(_: HMIDIIN, msg: u32, instance: usize, param1: usize, param2: usize) {
    if msg != MM_MIM_DATA {
        return;
    }
    // SAFETY: instance is the Context we passed to midiInOpen; it outlives the open port, and the driver calls this
    // one message at a time, so the borrow is exclusive.
    let context = unsafe { &mut *(instance as *mut Context) };
    let bytes = (param1 as u32).to_le_bytes();
    let event = MidiEvent {
        at: context.started + Duration::from_millis(param2 as u64), // ms since midiInStart
        bytes: [bytes[0], bytes[1], bytes[2]],
        len: message_len(bytes[0]),
    };
    let _ = context.ring.push(event); // full: the reader is behind, drop the newest
    // SAFETY: the event is open while the port is (see finish).
    let _ = unsafe { SetEvent(HANDLE(context.wake as _)) };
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
        let (ring, mut rx) = rtrb::RingBuffer::new(QUEUE);
        // SAFETY: a new event, closed when `wake` drops.
        let wake = Owned(unsafe { CreateEventW(None, false, false, None) }.unwrap());
        let started = Instant::now();
        let mut context = Context {
            ring,
            wake: wake.0.0 as usize,
            started,
        };
        let instance = (&raw mut context) as usize;
        // SAFETY: instance points at a live Context, as midiInOpen's would.
        assert_no_alloc::assert_no_alloc(|| unsafe {
            on_midi(HMIDIIN::default(), MM_MIM_DATA, instance, 0x7F_3C_90, 5);
        });
        // SAFETY: a live event; 0 ms: already set by the callback.
        let woken = unsafe { WaitForSingleObject(wake.0, 0) };
        assert_eq!(woken.0, 0, "the callback wakes the reader");
        let event = rx.pop().unwrap();
        assert_eq!(event.message(), &[0x90, 0x3C, 0x7F]);
        assert_eq!(event.at, started + Duration::from_millis(5));
    }
}

//! `CoreMIDI`: inputs (events in, with timestamps) and outputs (send).

use std::ffi::c_void;
use std::ptr::{NonNull, addr_of, null_mut};
use std::sync::OnceLock;
use std::sync::mpsc::sync_channel;
use std::time::Instant;

use block2::{DynBlock, RcBlock};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_midi::{
    MIDIClientCreateWithBlock, MIDIClientRef, MIDIEndpointRef, MIDIEventList, MIDIEventPacket, MIDIGetDestination,
    MIDIGetNumberOfDestinations, MIDIGetNumberOfSources, MIDIGetSource, MIDIInputPortCreateWithProtocol,
    MIDIObjectGetIntegerProperty, MIDIObjectGetStringProperty, MIDIObjectRef, MIDIOutputPortCreate,
    MIDIPortConnectSource, MIDIPortDispose, MIDIPortRef, MIDIProtocolID, MIDISendEventList, kMIDIPropertyDisplayName,
    kMIDIPropertyUniqueID,
};

use super::{Sendable, instant_at, ticks_to_ns};
use crate::{CaptureError, MidiEvent, MidiInput, MidiPort, MidiPortId, Running};

/// Unread events kept per input; past that new ones are dropped rather than blocking `CoreMIDI`'s thread.
const QUEUE: usize = 1024;

#[allow(clippy::unnecessary_wraps)] // the platform contract
pub(crate) fn midi_inputs() -> Result<Vec<MidiPort>, CaptureError> {
    Ok(ports(true))
}

/// MIDI outputs. shortcut: not in #987's API yet (proposed on #985); wire it into lib.rs once it is.
#[allow(dead_code)] // until then only the tests use it
#[allow(clippy::unnecessary_wraps)] // as above
pub(crate) fn midi_outputs() -> Result<Vec<MidiPort>, CaptureError> {
    Ok(ports(false))
}

pub(crate) fn open_midi(id: &MidiPortId) -> Result<MidiInput, CaptureError> {
    let source = find(id, true)?;
    let client = client()?;
    let (tx, events) = sync_channel(QUEUE);
    let receive = RcBlock::new(move |list: NonNull<MIDIEventList>, _: *mut c_void| {
        // SAFETY: CoreMIDI passes a valid event list for this call.
        for_each_message(unsafe { list.as_ref() }, |at, bytes, len| {
            let _ = tx.try_send(MidiEvent { at, bytes, len });
        });
    });
    let mut port: MIDIPortRef = 0;
    // SAFETY: a valid client, name and out pointer; the block is kept alive with the port.
    let status = unsafe {
        MIDIInputPortCreateWithProtocol(
            client,
            &CFString::from_str("Ping Floyd in"),
            MIDIProtocolID::Protocol_1_0,
            NonNull::from(&mut port),
            block_ptr(&receive),
        )
    };
    check(status)?;
    // SAFETY: a port we made and a source CoreMIDI listed.
    if let Err(e) = check(unsafe { MIDIPortConnectSource(port, source, null_mut()) }) {
        // SAFETY: our own port.
        unsafe { MIDIPortDispose(port) };
        return Err(e);
    }
    let held = Sendable((port, receive));
    let running = Running::new(move || {
        // SAFETY: disposing our own port disconnects it. CoreMIDI copied the receive block when the port was made
        // and keeps that copy until the port is gone, so dropping ours never frees a block a callback is in.
        let _ = unsafe { MIDIPortDispose(held.get().0) };
    });
    Ok(MidiInput { events, running })
}

/// An open MIDI output. shortcut: Mac-only until #987's API has outputs (proposed on #985).
#[allow(dead_code)] // as `midi_outputs`
pub(crate) struct MidiOut {
    port: MIDIPortRef,
    dest: MIDIEndpointRef,
}

#[allow(dead_code)] // as `midi_outputs`
pub(crate) fn open_midi_out(id: &MidiPortId) -> Result<MidiOut, CaptureError> {
    let dest = find(id, false)?;
    let mut port: MIDIPortRef = 0;
    // SAFETY: a valid client, name and out pointer.
    check(unsafe {
        MIDIOutputPortCreate(
            client()?,
            &CFString::from_str("Ping Floyd out"),
            NonNull::from(&mut port),
        )
    })?;
    Ok(MidiOut { port, dest })
}

#[allow(dead_code)] // as `midi_outputs`
impl MidiOut {
    /// Sends one short message now.
    pub(crate) fn send(&self, message: &[u8]) -> Result<(), CaptureError> {
        let word = to_ump(message).ok_or(CaptureError::Os("not a short MIDI message".into()))?;
        let mut words = [0; 64];
        words[0] = word;
        let mut list = MIDIEventList {
            protocol: MIDIProtocolID::Protocol_1_0,
            numPackets: 1,
            packet: [MIDIEventPacket {
                timeStamp: 0,
                wordCount: 1,
                words,
            }],
        };
        // SAFETY: our own port, a destination CoreMIDI listed, and a one-packet list; time 0 is now.
        check(unsafe { MIDISendEventList(self.port, self.dest, NonNull::from(&mut list)) })
    }
}

impl Drop for MidiOut {
    fn drop(&mut self) {
        // SAFETY: our own port.
        unsafe { MIDIPortDispose(self.port) };
    }
}

/// The process's one `CoreMIDI` client.
fn client() -> Result<MIDIClientRef, CaptureError> {
    static CLIENT: OnceLock<Result<MIDIClientRef, CaptureError>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let mut client: MIDIClientRef = 0;
            // SAFETY: a valid name and out pointer; no notifications wanted.
            let status = unsafe {
                MIDIClientCreateWithBlock(
                    &CFString::from_str("Ping Floyd"),
                    NonNull::from(&mut client),
                    null_mut(),
                )
            };
            check(status).map(|()| client)
        })
        .clone()
}

fn check(status: i32) -> Result<(), CaptureError> {
    if status == 0 {
        Ok(())
    } else {
        Err(CaptureError::Os(format!("CoreMIDI error {status}")))
    }
}

fn block_ptr<F: ?Sized>(block: &RcBlock<F>) -> *mut DynBlock<F> {
    std::ptr::from_ref::<DynBlock<F>>(block).cast_mut()
}

/// The sources (inputs) or destinations (outputs) `CoreMIDI` lists now.
fn endpoints(input: bool) -> Vec<MIDIEndpointRef> {
    // SAFETY: plain `CoreMIDI` getters; each index is below the count just read.
    unsafe {
        if input {
            (0..MIDIGetNumberOfSources()).map(|i| MIDIGetSource(i)).collect()
        } else {
            (0..MIDIGetNumberOfDestinations())
                .map(|i| MIDIGetDestination(i))
                .collect()
        }
    }
}

fn ports(input: bool) -> Vec<MidiPort> {
    endpoints(input)
        .into_iter()
        .filter_map(|e| {
            Some(MidiPort {
                id: MidiPortId(unique_id(e)?.to_string()),
                name: name(e),
            })
        })
        .collect()
}

fn unique_id(object: MIDIObjectRef) -> Option<i32> {
    let mut id = 0;
    // SAFETY: a valid property key and out pointer.
    (unsafe { MIDIObjectGetIntegerProperty(object, kMIDIPropertyUniqueID, NonNull::from(&mut id)) } == 0).then_some(id)
}

fn name(object: MIDIObjectRef) -> String {
    let mut name: *const CFString = std::ptr::null();
    // SAFETY: a valid property key and out pointer; on success `name` is a +1 string we now own.
    let status = unsafe { MIDIObjectGetStringProperty(object, kMIDIPropertyDisplayName, NonNull::from(&mut name)) };
    match NonNull::new(name.cast_mut()) {
        // SAFETY: as above.
        Some(n) if status == 0 => unsafe { CFRetained::from_raw(n) }.to_string(),
        _ => String::new(),
    }
}

/// The source (an input) or destination (an output) a port id names, if it's still listed.
fn find(id: &MidiPortId, input: bool) -> Result<MIDIEndpointRef, CaptureError> {
    let wanted: i32 = id.as_str().parse().map_err(|_| CaptureError::NotFound)?;
    endpoints(input)
        .into_iter()
        .find(|&e| unique_id(e) == Some(wanted))
        .ok_or(CaptureError::NotFound)
}

/// Calls `f` with each short MIDI 1.0 message in a list (Universal MIDI Packets), and when it arrived.
fn for_each_message(list: &MIDIEventList, mut f: impl FnMut(Instant, [u8; 3], u8)) {
    let mut packet = addr_of!(list.packet).cast::<MIDIEventPacket>();
    for _ in 0..list.numPackets {
        // SAFETY: CoreMIDI lays out `numPackets` packets back to back, each `wordCount` words long (at most 64);
        // the fields may be unaligned (the struct is packed).
        unsafe {
            let ticks = addr_of!((*packet).timeStamp).read_unaligned();
            let count = (addr_of!((*packet).wordCount).read_unaligned() as usize).min(64);
            let words = addr_of!((*packet).words).cast::<u32>();
            let at = if ticks == 0 {
                Instant::now()
            } else {
                instant_at(ticks_to_ns(ticks))
            };
            let mut i = 0;
            while i < count {
                let word = words.add(i).read_unaligned();
                if let Some((bytes, len)) = from_ump(word) {
                    f(at, bytes, len);
                }
                i += ump_words(word);
            }
            packet = words.add(count).cast();
        }
    }
}

/// How many 32-bit words a Universal MIDI Packet takes, by its type (the top 4 bits).
fn ump_words(word: u32) -> usize {
    [1, 1, 1, 2, 2, 4, 1, 1, 2, 2, 2, 3, 3, 4, 4, 4][(word >> 28) as usize]
}

/// A MIDI 1.0 message in a one-word packet (types 1 and 2); anything else (system exclusive, MIDI 2.0) is `None`.
fn from_ump(word: u32) -> Option<([u8; 3], u8)> {
    let [_, status, d1, d2] = word.to_be_bytes();
    let len = match (word >> 28, status) {
        (2, 0xC0..=0xDF) | (1, 0xF1 | 0xF3) => 2,
        (2, 0x80..=0xEF) | (1, 0xF2) => 3,
        (1, 0xF6 | 0xF8..=0xFF) => 1,
        _ => return None,
    };
    Some(([status, d1 & 0x7F, d2 & 0x7F], len))
}

/// A short MIDI 1.0 message as a one-word packet (group 0).
fn to_ump(message: &[u8]) -> Option<u32> {
    let (&status, data) = message.split_first()?;
    let kind: u32 = match status {
        0x80..=0xEF => 2,
        0xF1..=0xF3 | 0xF6 | 0xF8..=0xFF => 1,
        _ => return None,
    };
    let (_, len) = from_ump(kind << 28 | u32::from(status) << 16)?;
    if message.len() != usize::from(len) || data.iter().any(|&d| d >= 0x80) {
        return None;
    }
    let d = |i: usize| u32::from(data.get(i).copied().unwrap_or(0));
    Some(kind << 28 | u32::from(status) << 16 | d(0) << 8 | d(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_messages_round_trip_through_ump() {
        for m in [
            &[0x90, 60, 100][..],
            &[0x80, 60, 0],
            &[0xB3, 64, 127],
            &[0xC1, 5],
            &[0xE0, 0, 64],
            &[0xF8],
            &[0xF2, 1, 2],
        ] {
            let word = to_ump(m).unwrap();
            let (bytes, len) = from_ump(word).unwrap();
            assert_eq!(&bytes[..usize::from(len)], m);
            assert_eq!(ump_words(word), 1);
        }
        assert_eq!(to_ump(&[0x90, 60, 100]), Some(0x2090_3C64));
        assert!(to_ump(&[0x90, 60]).is_none()); // short
        assert!(to_ump(&[0x90, 60, 200]).is_none()); // a data byte with the top bit
        assert!(to_ump(&[0xF0, 1, 0xF7]).is_none()); // SysEx
        assert!(from_ump(0x3001_0203).is_none()); // a SysEx packet
        assert!(from_ump(0x4090_3C00).is_none()); // MIDI 2.0
        assert_eq!(ump_words(0x4090_3C00), 2);
    }

    /// Through two virtual endpoints of our own: nothing is sent to a real device.
    #[test]
    #[ignore = "needs CoreMIDI's server (run on a Mac: cargo test -p pf-capture -- --ignored)"]
    fn loopback_through_our_own_virtual_endpoints() {
        use objc2_core_midi::{
            MIDIDestinationCreateWithProtocol, MIDIEndpointDispose, MIDIReceivedEventList, MIDISourceCreateWithProtocol,
        };
        use std::time::Duration;

        let client = client().unwrap();
        let note = [0x90, 60, 100];
        let one = |message: &[u8]| {
            let mut words = [0; 64];
            words[0] = to_ump(message).unwrap();
            MIDIEventList {
                protocol: MIDIProtocolID::Protocol_1_0,
                numPackets: 1,
                packet: [MIDIEventPacket {
                    timeStamp: 0,
                    wordCount: 1,
                    words,
                }],
            }
        };

        // in: a virtual source of ours, listed as an input, opened, then fed
        let mut source = 0;
        // SAFETY: a valid client, name and out pointer.
        check(unsafe {
            MIDISourceCreateWithProtocol(
                client,
                &CFString::from_str("pf-capture test in"),
                MIDIProtocolID::Protocol_1_0,
                NonNull::from(&mut source),
            )
        })
        .unwrap();
        let id = MidiPortId(unique_id(source).unwrap().to_string());
        assert!(
            midi_inputs()
                .unwrap()
                .iter()
                .any(|p| p.id == id && p.name == "pf-capture test in")
        );
        let input = open_midi(&id).unwrap();
        let mut list = one(&note);
        // SAFETY: our own source and a one-packet list.
        check(unsafe { MIDIReceivedEventList(source, NonNull::from(&mut list)) }).unwrap();
        let got = input.events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(got.message(), note);
        assert!(got.at <= Instant::now());

        // out: a virtual destination of ours, listed as an output, sent to
        let (tx, rx) = std::sync::mpsc::channel();
        let read = RcBlock::new(move |list: NonNull<MIDIEventList>, _: *mut c_void| {
            // SAFETY: CoreMIDI passes a valid list for this call.
            for_each_message(unsafe { list.as_ref() }, |_, bytes, len| {
                drop(tx.send(bytes[..usize::from(len)].to_vec()));
            });
        });
        let mut dest = 0;
        // SAFETY: a valid client, name, out pointer and block (kept alive below).
        check(unsafe {
            MIDIDestinationCreateWithProtocol(
                client,
                &CFString::from_str("pf-capture test out"),
                MIDIProtocolID::Protocol_1_0,
                NonNull::from(&mut dest),
                block_ptr(&read),
            )
        })
        .unwrap();
        let id = MidiPortId(unique_id(dest).unwrap().to_string());
        assert!(midi_outputs().unwrap().iter().any(|p| p.id == id));
        open_midi_out(&id).unwrap().send(&note).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), note);
        assert!(open_midi_out(&id).unwrap().send(&[0x90, 60]).is_err()); // not a whole message

        drop(input);
        // SAFETY: our own endpoints.
        unsafe {
            MIDIEndpointDispose(source);
            MIDIEndpointDispose(dest);
        }
        assert_eq!(open_midi(&MidiPortId("1".into())).err(), Some(CaptureError::NotFound));
    }

    #[test]
    fn a_list_of_packets_gives_each_message() {
        let mut words = [0; 64];
        words[..4].copy_from_slice(&[0x2090_3C64, 0x3001_0203, 0x0405_0000, 0x10F8_0000]); // note on, a 2-word SysEx, clock
        let list = MIDIEventList {
            protocol: MIDIProtocolID::Protocol_1_0,
            numPackets: 1,
            packet: [MIDIEventPacket {
                timeStamp: 0,
                wordCount: 4,
                words,
            }],
        };
        let mut got = Vec::new();
        for_each_message(&list, |_, bytes, len| got.push(bytes[..usize::from(len)].to_vec()));
        assert_eq!(got, [vec![0x90, 60, 100], vec![0xF8]]);
    }
}

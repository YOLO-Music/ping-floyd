//! `CoreMIDI`: inputs, their events with timestamps.

use std::ffi::c_void;
use std::ptr::{NonNull, addr_of, null_mut};
use std::sync::OnceLock;
use std::sync::mpsc::sync_channel;
use std::time::Instant;

use block2::{DynBlock, RcBlock};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_midi::{
    MIDIClientCreateWithBlock, MIDIClientRef, MIDIEndpointRef, MIDIEventList, MIDIEventPacket, MIDIGetNumberOfSources,
    MIDIGetSource, MIDIInputPortCreateWithProtocol, MIDIObjectGetIntegerProperty, MIDIObjectGetStringProperty,
    MIDIObjectRef, MIDIPortConnectSource, MIDIPortDispose, MIDIPortRef, MIDIProtocolID, kMIDIPropertyDisplayName,
    kMIDIPropertyUniqueID,
};

use super::{Sendable, instant_at, ticks_to_ns};
use crate::{CaptureError, MidiEvent, MidiInput, MidiPort, MidiPortId, Running};

/// Unread events kept per input; past that new ones are dropped rather than blocking `CoreMIDI`'s thread.
const QUEUE: usize = 1024;

#[allow(clippy::unnecessary_wraps)] // the platform contract
pub(crate) fn midi_inputs() -> Result<Vec<MidiPort>, CaptureError> {
    Ok(ports())
}

pub(crate) fn open_midi(id: &MidiPortId) -> Result<MidiInput, CaptureError> {
    let source = find(id)?;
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

/// The sources (inputs) `CoreMIDI` lists now.
fn sources() -> Vec<MIDIEndpointRef> {
    // SAFETY: plain `CoreMIDI` getters; each index is below the count just read.
    unsafe { (0..MIDIGetNumberOfSources()).map(|i| MIDIGetSource(i)).collect() }
}

fn ports() -> Vec<MidiPort> {
    sources()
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

/// The source a port id names, if it's still listed.
fn find(id: &MidiPortId) -> Result<MIDIEndpointRef, CaptureError> {
    let wanted: i32 = id.as_str().parse().map_err(|_| CaptureError::NotFound)?;
    sources()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_word_packets_give_short_messages() {
        for (word, m) in [
            (0x2090_3C64, &[0x90, 60, 100][..]),
            (0x2080_3C00, &[0x80, 60, 0]),
            (0x20B3_407F, &[0xB3, 64, 127]),
            (0x20C1_0500, &[0xC1, 5]),
            (0x20E0_0040, &[0xE0, 0, 64]),
            (0x10F8_0000, &[0xF8]),
            (0x10F2_0102, &[0xF2, 1, 2]),
        ] {
            let (bytes, len) = from_ump(word).unwrap();
            assert_eq!(&bytes[..usize::from(len)], m);
            assert_eq!(ump_words(word), 1);
        }
        assert!(from_ump(0x3001_0203).is_none()); // a SysEx packet
        assert!(from_ump(0x4090_3C00).is_none()); // MIDI 2.0
        assert_eq!(ump_words(0x4090_3C00), 2);
    }

    /// Through a virtual source of our own: no real device is involved.
    #[test]
    #[ignore = "needs CoreMIDI's server (run on a Mac: cargo test -p pf-capture -- --ignored)"]
    fn events_from_our_own_virtual_source() {
        use objc2_core_midi::{MIDIEndpointDispose, MIDIReceivedEventList, MIDISourceCreateWithProtocol};
        use std::time::Duration;

        let client = client().unwrap();
        let note = [0x90, 60, 100];
        let mut words = [0; 64];
        words[0] = 0x2090_3C64; // the note on, as a one-word packet
        let mut list = MIDIEventList {
            protocol: MIDIProtocolID::Protocol_1_0,
            numPackets: 1,
            packet: [MIDIEventPacket {
                timeStamp: 0,
                wordCount: 1,
                words,
            }],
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
        // SAFETY: our own source and a one-packet list.
        check(unsafe { MIDIReceivedEventList(source, NonNull::from(&mut list)) }).unwrap();
        let got = input.events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(got.message(), note);
        assert!(got.at <= Instant::now());

        drop(input);
        // SAFETY: our own endpoint.
        unsafe {
            MIDIEndpointDispose(source);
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

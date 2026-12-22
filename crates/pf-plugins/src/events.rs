//! An instrument's notes for its next block: the `IEventList` its `process` reads, made whole before the stream starts,
//! so the callback only writes into it (ADR-032).

use std::cell::Cell;

use vst3::Class;
use vst3::Steinberg::Vst::{
    Event, Event_::EventTypes_, Event__type0, IEventList, IEventListTrait, NoteOffEvent, NoteOnEvent,
};
use vst3::Steinberg::{int32, kInvalidArgument, kResultFalse, kResultOk, tresult};

use crate::host::guard;

/// Events a block holds.
pub(crate) const EVENTS: usize = 1_024;

/// Not `Sync`: only the thread that runs the processor touches it (and the plug-in within that `process`).
pub(crate) struct Events {
    list: Box<[Cell<Event>]>,
    len: Cell<usize>,
    /// The keys the plug-in was told are down, a bit each. Room for each one's note-off is kept free always, so a
    /// full list turns note-ons away and never a note-off.
    down: Cell<u128>,
}

impl Class for Events {
    type Interfaces = (IEventList,);
}

/// A note-on, or a note-off at `velocity` 0.
fn event(offset: usize, key: u8, velocity: u8) -> Event {
    let (pitch, on) = (i16::from(key), velocity > 0);
    Event {
        busIndex: 0,
        sampleOffset: offset as int32,
        ppqPosition: 0.0,
        flags: 0,
        r#type: if on {
            EventTypes_::kNoteOnEvent as u16
        } else {
            EventTypes_::kNoteOffEvent as u16
        },
        __field0: if on {
            Event__type0 {
                noteOn: NoteOnEvent {
                    channel: 0,
                    pitch,
                    tuning: 0.0,
                    velocity: f32::from(velocity) / 127.0,
                    length: 0,
                    noteId: -1, // none: a key has one note at a time
                },
            }
        } else {
            Event__type0 {
                noteOff: NoteOffEvent {
                    channel: 0,
                    pitch,
                    velocity: 0.0,
                    noteId: -1,
                    tuning: 0.0,
                },
            }
        },
    }
}

impl Events {
    pub(crate) fn new() -> Self {
        Self {
            list: vec![Cell::new(event(0, 0, 0)); EVENTS].into(),
            len: Cell::new(0),
            down: Cell::new(0),
        }
    }

    /// Adds a note-on (`velocity` 1 to 127) or, at 0, a note-off, `offset` frames into the next block. A key pressed
    /// again is let go of first; a note-off for a key that isn't down is nothing. `false`: a note-on there was no
    /// room for.
    pub(crate) fn note(&self, offset: usize, key: u8, velocity: u8) -> bool {
        let (key, down) = (key & 127, self.down.get());
        let (bit, held) = (1 << key, down >> key & 1);
        if velocity == 0 {
            if held == 1 {
                self.push(event(offset, key, 0));
                self.down.set(down & !bit);
            }
            return true;
        }
        if self.len.get() + held as usize + 1 + (down | bit).count_ones() as usize > EVENTS {
            return false;
        }
        if held == 1 {
            self.push(event(offset, key, 0));
        }
        self.push(event(offset, key, velocity));
        self.down.set(down | bit);
        true
    }

    /// Lets go of every key that's down, at the next block's start.
    pub(crate) fn all_off(&self) {
        for key in 0..128 {
            self.note(0, key, 0);
        }
    }

    fn push(&self, event: Event) {
        // always there: `note` counts what it takes
        if let Some(slot) = self.list.get(self.len.get()) {
            slot.set(event);
            self.len.set(self.len.get() + 1);
        }
    }

    /// The block is over.
    pub(crate) fn clear(&self) {
        self.len.set(0);
    }
}

impl IEventListTrait for Events {
    unsafe fn getEventCount(&self) -> int32 {
        guard(0, || self.len.get() as int32)
    }

    unsafe fn getEvent(&self, index: int32, e: *mut Event) -> tresult {
        guard(kInvalidArgument, || {
            let at = usize::try_from(index).ok().filter(|&i| i < self.len.get());
            match at.and_then(|i| self.list.get(i)) {
                Some(event) if !e.is_null() => {
                    // SAFETY: the plug-in's own Event to fill, checked non-null; Event is plain data.
                    unsafe { e.write(event.get()) };
                    kResultOk
                }
                _ => kInvalidArgument,
            }
        })
    }

    /// The host's list: a plug-in only reads it.
    unsafe fn addEvent(&self, _: *mut Event) -> tresult {
        kResultFalse
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processor::Processor;
    use crate::processor::tests::rust_allocations;
    use std::sync::Arc;
    use vst3::ComWrapper;
    use vst3::Steinberg::Vst::{IAudioProcessor, IAudioProcessorTrait, ProcessData, ProcessSetup, SpeakerArrangement};
    use vst3::Steinberg::{TBool, kInternalError, uint32};

    /// An instrument that says what it's told: key / 128 at the frame of each note-on (left) and note-off (right).
    struct Teller {
        /// It was given a list at all.
        given: Cell<bool>,
    }

    impl Class for Teller {
        type Interfaces = (IAudioProcessor,);
    }

    impl IAudioProcessorTrait for Teller {
        unsafe fn setBusArrangements(
            &self,
            _: *mut SpeakerArrangement,
            _: int32,
            _: *mut SpeakerArrangement,
            _: int32,
        ) -> tresult {
            kResultOk
        }
        unsafe fn getBusArrangement(&self, _: int32, _: int32, _: *mut SpeakerArrangement) -> tresult {
            kResultOk
        }
        unsafe fn canProcessSampleSize(&self, _: int32) -> tresult {
            kResultOk
        }
        unsafe fn getLatencySamples(&self) -> uint32 {
            0
        }
        unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
            kResultOk
        }
        unsafe fn setProcessing(&self, _: TBool) -> tresult {
            kResultOk
        }
        unsafe fn process(&self, data: *mut ProcessData) -> tresult {
            guard(kInternalError, || {
                // SAFETY: the host's ProcessData, valid through the call: two outputs of numSamples frames, and a list
                // of events within them.
                unsafe {
                    let d = &*data;
                    let sides = (*d.outputs).__field0.channelBuffers32;
                    let frames = d.numSamples as usize;
                    for side in 0..2 {
                        std::slice::from_raw_parts_mut(*sides.add(side), frames).fill(0.0);
                    }
                    let list = vst3::ComRef::from_raw(d.inputEvents);
                    self.given.set(list.is_some());
                    let Some(list) = list else { return kResultOk };
                    let mut e = event(0, 0, 0);
                    for i in 0..list.getEventCount() {
                        assert_eq!(list.getEvent(i, &raw mut e), kResultOk);
                        let (side, key) = if e.r#type == EventTypes_::kNoteOnEvent as u16 {
                            (0, e.__field0.noteOn.pitch)
                        } else {
                            (1, e.__field0.noteOff.pitch)
                        };
                        let at = e.sampleOffset as usize;
                        assert!(at < frames);
                        *(*sides.add(side)).add(at) = f32::from(key) / 128.0;
                    }
                }
                kResultOk
            })
        }
        unsafe fn getTailSamples(&self) -> uint32 {
            0
        }
    }

    fn processor(teller: &ComWrapper<Teller>) -> Processor {
        let (_, edits) = rtrb::RingBuffer::new(8);
        Processor::new(
            teller.to_com_ptr().unwrap(),
            0,
            2,
            48_000.0,
            128,
            0,
            edits,
            Arc::new(()),
        )
    }

    /// The frames that aren't 0, with their keys.
    fn told(side: &[f32]) -> Vec<(usize, u8)> {
        let at = side.iter().enumerate().filter(|(_, x)| **x != 0.0);
        at.map(|(i, x)| (i, (x * 128.0) as u8)).collect()
    }

    #[test]
    fn notes_reach_an_instrument_at_their_frame_once_and_nothing_allocates() {
        let teller = ComWrapper::new(Teller {
            given: Cell::new(false),
        });
        let mut p = processor(&teller).with_notes();
        let (mut l, mut r) = ([0f32; 128], [0f32; 128]);
        let allocations = rust_allocations(|| {
            p.note(0, 60, 100);
            p.note(17, 64, 1);
            p.note(127, 60, 0);
            p.process(&[], &mut [&mut l, &mut r]).unwrap();
        });
        assert_eq!(allocations, 0, "allocated or freed");
        assert_eq!((told(&l), told(&r)), (vec![(0, 60), (17, 64)], vec![(127, 60)]));
        p.process(&[], &mut [&mut l, &mut r]).unwrap();
        assert_eq!((told(&l), told(&r)), (vec![], vec![]), "each once");
        p.all_notes_off();
        p.process(&[], &mut [&mut l, &mut r]).unwrap();
        assert_eq!(told(&r), [(0, 64)], "what was still down");
    }

    #[test]
    fn an_effect_is_given_no_note_list_as_before() {
        let teller = ComWrapper::new(Teller { given: Cell::new(true) });
        let mut p = processor(&teller);
        p.note(0, 60, 100);
        p.process(&[], &mut [&mut [0f32; 64][..], &mut [0f32; 64][..]]).unwrap();
        assert!(!teller.given.get());
    }

    /// (offset, key, on) of each event, as a plug-in reads them.
    fn read(events: &ComWrapper<Events>) -> Vec<(i32, i16, bool)> {
        let list = events.as_com_ref::<IEventList>().unwrap();
        let mut e = event(0, 0, 0);
        // SAFETY: our own live object and a local it fills in; the union is read as the type each event says.
        unsafe {
            assert_eq!(list.getEvent(list.getEventCount(), &raw mut e), kInvalidArgument);
            assert_eq!(list.getEvent(-1, &raw mut e), kInvalidArgument);
            assert_eq!(list.getEvent(0, std::ptr::null_mut()), kInvalidArgument);
            assert_eq!(list.addEvent(&raw mut e), kResultFalse);
            (0..list.getEventCount())
                .map(|i| {
                    assert_eq!(list.getEvent(i, &raw mut e), kResultOk);
                    if e.r#type == EventTypes_::kNoteOnEvent as u16 {
                        (e.sampleOffset, e.__field0.noteOn.pitch, true)
                    } else {
                        (e.sampleOffset, e.__field0.noteOff.pitch, false)
                    }
                })
                .collect()
        }
    }

    #[test]
    fn a_key_pressed_again_is_let_go_of_first_and_one_not_down_has_no_note_off() {
        let events = ComWrapper::new(Events::new());
        events.note(3, 60, 0);
        assert!(events.note(5, 60, 100));
        assert!(events.note(9, 60, 90));
        events.note(9, 61, 0);
        assert_eq!(read(&events), [(5, 60, true), (9, 60, false), (9, 60, true)]);
        events.clear();
        assert_eq!(read(&events), []);
        events.all_off();
        assert_eq!(read(&events), [(0, 60, false)], "still down from the block before");
    }

    #[test]
    fn a_full_list_turns_note_ons_away_and_never_a_note_off() {
        let events = ComWrapper::new(Events::new());
        for key in 0..100 {
            assert!(events.note(0, key, 1));
        }
        let mut refused = 0;
        for i in 0..2_000 {
            refused += usize::from(!events.note(1, (i % 128) as u8, 1));
        }
        assert!(refused > 0, "it filled up");
        events.all_off();
        let mut down = std::collections::BTreeSet::new();
        for (_, key, on) in read(&events) {
            assert!(if on { down.insert(key) } else { down.remove(&key) }, "in pairs");
        }
        assert!(down.is_empty(), "every key that went down came up: {down:?}");
    }

    #[test]
    fn a_plug_in_may_hold_on_to_the_list_past_its_processor() {
        let events = ComWrapper::new(Events::new());
        let kept = events.to_com_ptr::<IEventList>().unwrap(); // a plug-in holding on to it
        drop(events);
        // SAFETY: `kept` holds a reference, so the object is alive.
        assert_eq!(unsafe { kept.getEventCount() }, 0);
    }
}

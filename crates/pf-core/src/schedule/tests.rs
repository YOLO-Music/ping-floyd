use pf_proto::{EventReq, Ms, RoomEvent};

use super::*;

const T0: u64 = 1_800_000_000_000;

fn ev(id: &str, when: u64, going: &[&str]) -> RoomEvent {
    RoomEvent {
        id: id.into(),
        title: format!("Jam {id}"),
        when: Ms(when),
        voice: Some("Lounge".into()),
        by: "ann".into(),
        going: going.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn vm(id: &str, title: &str, when: u64) -> JamEventVm {
    JamEventVm {
        id: id.into(),
        title: title.into(),
        when: Ms(when),
        voice: None,
        by: "ann".into(),
        going: vec![],
        me: None,
        mine: false,
    }
}

#[test]
fn utc_times_and_leap_days() {
    assert_eq!(ics::utc_for_test(0), "19700101T000000Z");
    assert_eq!(
        ics::utc_for_test(951_782_400_000 + 3_661_000),
        "20000229T010101Z",
        "a leap day"
    );
    assert_eq!(ics::utc_for_test(T0), "20270115T080000Z");
}

#[test]
fn the_file_is_rfc_5545_basics() {
    let mut e = vm("a1", "Riff; night, \\ new\r\nline: DTSTART:evil", T0);
    e.voice = Some("Lounge".into());
    let f = ics(&e, "jam", T0 - 1000);
    assert!(f.starts_with("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n"));
    assert!(f.ends_with("END:VEVENT\r\nEND:VCALENDAR\r\n"));
    assert!(!f.replace("\r\n", "").contains('\n'), "CRLF only");
    assert!(
        f.contains("\r\nDTSTART:20270115T080000Z\r\n"),
        "UTC with Z, whatever the zone"
    );
    assert!(f.contains("\r\nDTEND:20270115T100000Z\r\n"));
    assert!(f.contains("\r\nDTSTAMP:20270115T075959Z\r\n"));
    assert!(
        f.contains("\r\nSUMMARY:Riff\\; night\\, \\\\ new line: DTSTART:evil\r\n"),
        "{f}"
    );
    assert!(f.contains("\r\nLOCATION:Ping Floyd: jam\\, Lounge\r\n"));
    assert!(f.contains("UID:a1@ping-floyd\r\n") && f.contains("TRIGGER:-PT10M"));
    assert_eq!(f.matches("\r\nDTSTART").count(), 1, "their text added no property");
}

#[test]
fn long_lines_fold_at_75_octets_and_unfold_to_the_same_text() {
    let title = "é".repeat(100) + &"x".repeat(100);
    let f = ics(&vm("a", &title, T0), "jam", T0);
    for line in f.split("\r\n") {
        assert!(line.len() <= 75, "{} octets: {line}", line.len());
    }
    let unfolded = f.replace("\r\n ", "");
    assert!(
        unfolded.contains(&format!("SUMMARY:{title}\r\n")),
        "no character was split"
    );
}

#[test]
fn file_names_keep_letters_only() {
    assert_eq!(file_name("Riff/night: 2!"), "Riffnight 2.ics");
    assert_eq!(file_name("///"), "jam.ics");
}

#[test]
fn answers_and_what_goes_to_the_room() {
    let mut s = Schedule::default();
    s.set(vec![ev("a", T0, &["ann"]), ev("b", T0 + 1, &[])], vec!["a".into()]);
    let v = s.vm("bob");
    assert!(v.known && v.events[0].mine && !v.events[1].mine);
    assert_eq!(v.events[0].me, None);
    let going = |id: &str| EventReq::Rsvp {
        id: id.into(),
        going: true,
    };
    assert_eq!(
        s.request(
            ScheduleCmd::Rsvp {
                id: "b".into(),
                rsvp: Rsvp::Going
            },
            "bob"
        ),
        Some(going("b"))
    );
    // Maybe is ours alone: nothing goes to the room unless we were listed as going
    assert_eq!(
        s.request(
            ScheduleCmd::Rsvp {
                id: "b".into(),
                rsvp: Rsvp::Maybe
            },
            "bob"
        ),
        None
    );
    assert_eq!(s.vm("bob").events[1].me, Some(Rsvp::Maybe));
    s.set(vec![ev("a", T0, &["ann"]), ev("b", T0 + 1, &["bob"])], vec![]);
    assert_eq!(s.vm("bob").events[1].me, Some(Rsvp::Going), "the room's word wins");
    assert_eq!(
        s.request(
            ScheduleCmd::Rsvp {
                id: "b".into(),
                rsvp: Rsvp::No
            },
            "bob"
        ),
        Some(EventReq::Rsvp {
            id: "b".into(),
            going: false
        })
    );
    s.set(vec![ev("a", T0, &["ann"])], vec![]);
    assert_eq!(s.vm("bob").events.len(), 1);
    assert!(s.local.is_empty(), "an answer to a jam that went is forgotten");
    assert_eq!(
        s.request(
            ScheduleCmd::Rsvp {
                id: "zz".into(),
                rsvp: Rsvp::Going
            },
            "bob"
        ),
        None
    );
}

#[test]
fn reminders_come_ten_minutes_before_once_for_going_and_maybe() {
    let mut s = Schedule::default();
    s.set(
        vec![
            ev("a", T0, &["bob"]),
            ev("b", T0, &[]),
            ev("c", T0 + 3_600_000, &["bob"]),
        ],
        vec![],
    );
    s.request(
        ScheduleCmd::Rsvp {
            id: "b".into(),
            rsvp: Rsvp::Maybe,
        },
        "bob",
    );
    assert_eq!(s.wake_at("bob", T0 - 3_600_000), Some(T0 - REMIND_MS));
    assert_eq!(s.due("bob", T0 - REMIND_MS - 1), vec![]);
    let d = s.due("bob", T0 - REMIND_MS);
    assert_eq!(d.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(d[0].text, "Jam a starts in 10 min, in Lounge.");
    assert!(s.due("bob", T0 - REMIND_MS + 1).is_empty(), "once");
    assert!(s.due("ann", T0 - 1000).is_empty(), "not for someone who isn't going");
    // woke late: still before the start it says so; after it, nothing
    assert_eq!(
        s.due("bob", T0 + 3_600_000 - 90_000)[0].text,
        "Jam c starts in 2 min, in Lounge."
    );
    s.set(vec![ev("d", T0, &["bob"])], vec![]);
    assert_eq!(s.due("bob", T0 + 1), vec![]);
    assert_eq!(s.wake_at("bob", T0 + 1), None);
}

#[test]
fn a_moved_jam_reminds_again() {
    let mut s = Schedule::default();
    s.set(vec![ev("a", T0, &["bob"])], vec![]);
    assert_eq!(s.due("bob", T0 - REMIND_MS).len(), 1);
    s.set(vec![ev("a", T0 + 3_600_000, &["bob"])], vec![]);
    assert_eq!(s.due("bob", T0 + 3_600_000 - REMIND_MS).len(), 1);
}

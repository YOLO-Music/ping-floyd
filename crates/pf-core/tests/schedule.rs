//! Scheduled jams against a fake room: the list from `events`, what an add, edit, answer and delete send, and the
//! reminder 10 minutes before (the test clock stands at `1_700_000_000_000` ms).
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use pf_core::schedule::{Rsvp, ScheduleCmd};
use pf_core::testing::{FakeSocket, ServerEnd};
use pf_core::{Clock, Command, Core, Event, JoinRequest, MaybeSend, RoomUrl, spawn};
use pf_proto::Ms;
use serde_json::{Value, json};

const NOW: u64 = 1_700_000_000_000;

/// The test clock stands still; reminders need one that moves with tokio's paused time.
#[derive(Clone)]
struct Moving(tokio::time::Instant);

impl Clock for Moving {
    fn now_ms(&self) -> u64 {
        NOW + u64::try_from(self.0.elapsed().as_millis()).unwrap()
    }
    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + MaybeSend + use<> {
        tokio::time::sleep(d)
    }
}

async fn next_json(s: &mut ServerEnd) -> Value {
    loop {
        let t = s.from_client.recv().await.unwrap();
        if t != "ping" && !t.contains(r#""t":"time""#) {
            return serde_json::from_str(&t).unwrap();
        }
    }
}

async fn joined() -> (Core, ServerEnd) {
    let (socket, mut net) = FakeSocket::new();
    let (core, task) = spawn(socket, Moving(tokio::time::Instant::now()));
    tokio::spawn(task);
    let req = JoinRequest {
        url: RoomUrl("ws://x/room/jam".into()),
        name: "alice".into(),
        ..JoinRequest::default()
    };
    core.commands.send(Command::Join(Box::new(req))).unwrap();
    let mut s = net.accept().await.unwrap();
    assert_eq!(next_json(&mut s).await["t"], "join");
    let welcome = json!({"t":"welcome","v":2,"id":5,"channels":["general"],"topics":{},"voiceChannels":["Lounge"],
        "history":{},"pics":{},"profiles":{},"board":[],"emoji":[],"jams":[]});
    s.to_client.send(welcome.to_string()).unwrap();
    let members = json!({"t":"members","members":[{"id":5,"name":"alice","voice":false,"admin":false}]});
    s.to_client.send(members.to_string()).unwrap();
    let mut core = core;
    core.room.wait_for(|r| r.phase == pf_core::Phase::Joined).await.unwrap();
    (core, s)
}

fn events(list: &[(&str, u64, &[&str])], mine: &[&str]) -> String {
    let events: Vec<Value> = list
        .iter()
        .map(|(id, when, going)| json!({"id": id, "title": format!("Jam {id}"), "when": when, "voice": "Lounge", "by": "bob", "going": going}))
        .collect();
    json!({"t":"events","events":events,"mine":mine}).to_string()
}

#[tokio::test(start_paused = true)]
async fn the_list_and_what_each_command_sends() {
    let (mut core, mut s) = joined().await;
    assert!(!core.room.borrow().schedule.known, "an older server sends none");
    s.to_client
        .send(events(
            &[("b", NOW + 7_200_000, &[]), ("a", NOW + 3_600_000, &["bob"])],
            &["a"],
        ))
        .unwrap();
    let v = core.room.wait_for(|r| r.schedule.known).await.unwrap().schedule.clone();
    assert_eq!(
        v.events.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["a", "b"],
        "soonest first"
    );
    assert!(v.events[0].mine && !v.events[1].mine);
    assert_eq!(v.events[1].me, None);

    let send = |c| core.commands.send(Command::Schedule(c)).unwrap();
    send(ScheduleCmd::Add {
        title: "Riff".into(),
        when: Ms(NOW + 9_000_000),
        voice: Some("Lounge".into()),
    });
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"event","do":"add","title":"Riff","when":NOW + 9_000_000,"voice":"Lounge"})
    );
    send(ScheduleCmd::Edit {
        id: "a".into(),
        title: "Late".into(),
        when: Ms(NOW + 9_000_000),
        voice: None,
    });
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"event","do":"edit","id":"a","title":"Late","when":NOW + 9_000_000})
    );
    send(ScheduleCmd::Rsvp {
        id: "b".into(),
        rsvp: Rsvp::Going,
    });
    assert_eq!(
        next_json(&mut s).await,
        json!({"t":"event","do":"rsvp","id":"b","going":true})
    );
    send(ScheduleCmd::Rsvp {
        id: "b".into(),
        rsvp: Rsvp::Maybe,
    });
    send(ScheduleCmd::Delete { id: "a".into() });
    // Maybe stays on this device (the going we gave is withdrawn from the room only if the room lists us)
    assert_eq!(next_json(&mut s).await, json!({"t":"event","do":"delete","id":"a"}));
    let me = core
        .room
        .wait_for(|r| r.schedule.events[1].me == Some(Rsvp::Maybe))
        .await
        .unwrap()
        .schedule
        .events[1]
        .me;
    assert_eq!(me, Some(Rsvp::Maybe));
}

#[tokio::test(start_paused = true)]
async fn the_reminder_comes_ten_minutes_before_for_those_going() {
    let (mut core, s) = joined().await;
    s.to_client
        .send(events(
            &[("a", NOW + 11 * 60_000, &["alice"]), ("b", NOW + 11 * 60_000, &[])],
            &[],
        ))
        .unwrap();
    core.room.wait_for(|r| r.schedule.known).await.unwrap();
    tokio::time::advance(Duration::from_secs(61)).await;
    let r = loop {
        if let Event::Reminder(r) = core.events.recv().await.unwrap() {
            break r;
        }
    };
    assert_eq!(
        (r.id.as_str(), r.text.as_str()),
        ("a", "Jam a starts in 10 min, in Lounge.")
    );
}

//! The core's view models as JSON for the page (ADR-026), camelCase as the page's JS reads them.
//!
//! shortcut: hand-written because pf-core's view models don't derive `Serialize` yet; once they do (asked on #1003),
//! this file becomes `serde_json::to_value`. Only what the web UI draws is here (no GIFs, previews or polls yet).

use pf_core::{ChannelVm, ChatVm, Delivery, DmVm, Event, MessageVm, PeopleVm, PersonVm, Phase, Problem, RoomVm};
use serde_json::{Value, json};

fn problem(p: &Problem) -> Value {
    json!({ "message": p.message, "code": p.code })
}

/// The session: `phase` is `idle | connecting | joined | reconnecting | failed | removed`.
pub fn room_json(r: &RoomVm) -> Value {
    let (phase, attempt, problem) = match &r.phase {
        Phase::Idle => ("idle", 0, Value::Null),
        Phase::Connecting => ("connecting", 0, Value::Null),
        Phase::Joined => ("joined", 0, Value::Null),
        Phase::Reconnecting { attempt } => ("reconnecting", *attempt, Value::Null),
        Phase::Failed(p) => ("failed", 0, problem(p)),
        Phase::Removed(p) => ("removed", 0, problem(p)),
    };
    json!({
        "phase": phase,
        "attempt": attempt,
        "problem": problem,
        "me": r.me,
        "open": r.open,
        "voiceChannels": r.voice_channels,
        "key": r.key,
    })
}

fn message(m: &MessageVm) -> Value {
    json!({
        "key": m.key,
        "id": m.id,
        "from": m.from,
        "name": m.name,
        "text": m.text,
        "ts": m.ts,
        "mine": m.mine,
        "edited": m.edited,
        "delivery": match m.delivery {
            Delivery::Sent => "sent",
            Delivery::Pending => "pending",
            Delivery::Failed => "failed",
        },
        "pinned": m.pinned,
        "reply": m.reply,
        "image": m.image.as_ref().map(|i| json!({ "src": i.src, "w": i.w, "h": i.h })),
        "reactions": m.reactions.iter().map(|r| json!({ "emoji": r.emoji, "who": r.who, "mine": r.mine })).collect::<Vec<_>>(),
        "fwd": m.fwd,
        "mentionsMe": m.mentions_me,
        "file": m.file.as_ref().map(|f| json!({ "name": f.name, "size": f.size })),
    })
}

fn channel(c: &ChannelVm) -> Value {
    json!({
        "name": c.name,
        "topic": c.topic,
        "messages": c.messages.iter().map(message).collect::<Vec<_>>(),
        "unread": c.unread,
        "mentions": c.mentions,
        "typing": c.typing,
        "pins": c.pins.iter().map(message).collect::<Vec<_>>(),
    })
}

fn dm(d: &DmVm) -> Value {
    json!({
        "with": d.with,
        "name": d.name,
        "messages": d.messages.iter().map(message).collect::<Vec<_>>(),
        "unread": d.unread,
        "gone": d.gone,
    })
}

/// Text channels, DMs and the last search.
pub fn chat_json(c: &ChatVm) -> Value {
    json!({
        "channels": c.channels.iter().map(channel).collect::<Vec<_>>(),
        "dms": c.dms.iter().map(dm).collect::<Vec<_>>(),
        "search": c.search.as_ref().map(|s| json!({ "q": s.q, "loading": s.loading, "hits": s.hits, "error": s.error })),
    })
}

fn person(p: &PersonVm) -> Value {
    json!({
        "id": p.id,
        "name": p.name,
        "isMe": p.is_me,
        "admin": p.admin,
        "voice": p.voice,
        "muted": p.muted,
        "deafened": p.deafened,
        "status": p.status,
        "emoji": p.emoji,
        "presence": p.presence,
        "pic": p.pic,
        "profile": p.profile,
        "guest": p.guest,
        "ghost": p.ghost,
    })
}

/// The roster and the Offline group.
pub fn people_json(p: &PeopleVm) -> Value {
    json!({
        "members": p.members.iter().map(person).collect::<Vec<_>>(),
        "offline": p.offline.iter().map(|o| json!({ "name": o.name, "pic": o.pic, "seen": o.seen })).collect::<Vec<_>>(),
    })
}

/// A one-off event: `{t: 'notice' | 'key' | 'moved' | 'reset', text?}`.
pub fn event_json(e: &Event) -> Value {
    match e {
        Event::Notice(t) => json!({ "t": "notice", "text": t }),
        Event::Key(k) => json!({ "t": "key", "text": k }),
        Event::Moved => json!({ "t": "moved" }),
        Event::SessionReset => json!({ "t": "reset" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pf_core::{PersonVm, ReactionVm};
    use pf_proto::{MemberId, Ms, MsgId, Voice};

    #[test]
    fn phases_and_problems() {
        let r = RoomVm {
            phase: Phase::Reconnecting { attempt: 3 },
            ..RoomVm::default()
        };
        assert_eq!(room_json(&r)["phase"], "reconnecting");
        assert_eq!(room_json(&r)["attempt"], 3);
        let r = RoomVm {
            phase: Phase::Failed(Problem {
                message: "Wrong password.".into(),
                code: None,
            }),
            ..RoomVm::default()
        };
        assert_eq!(room_json(&r)["problem"]["message"], "Wrong password.");
    }

    #[test]
    fn a_message_and_a_person_keep_the_pages_names() {
        let m = MessageVm {
            key: "k1".into(),
            id: Some(MsgId(4)),
            from: Some(MemberId(2)),
            name: "<b>bo</b>".into(),
            text: "hi".into(),
            ts: Ms(10),
            mine: false,
            edited: false,
            delivery: Delivery::Failed,
            pinned: false,
            reply: None,
            image: None,
            poll: None,
            reactions: vec![ReactionVm {
                emoji: "👍".into(),
                who: vec!["ann".into()],
                mine: true,
            }],
            fwd: None,
            mentions_me: true,
            file: None,
        };
        let v = message(&m);
        assert_eq!((v["id"].as_u64(), v["delivery"].as_str()), (Some(4), Some("failed")));
        assert_eq!(v["name"], "<b>bo</b>"); // as typed: the page sets it as text
        assert_eq!(v["reactions"][0]["mine"], true);
        assert_eq!(v["mentionsMe"], true);
        let p = PersonVm {
            id: MemberId(2),
            name: "bo".into(),
            is_me: false,
            admin: false,
            voice: Voice::In("Lounge".into()),
            muted: true,
            deafened: false,
            status: None,
            emoji: None,
            presence: None,
            activity: None,
            ghost: false,
            pic: None,
            profile: None,
            guest: true,
            devices: vec![],
        };
        let v = person(&p);
        assert_eq!(
            (v["voice"].as_str(), v["isMe"].as_bool()),
            (Some("Lounge"), Some(false))
        );
        let v = person(&PersonVm { voice: Voice::Out, ..p });
        assert_eq!(v["voice"], false);
    }
}

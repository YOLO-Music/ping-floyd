//! The web UI's commands as JSON (`{t: 'chat', channel, text}`) into the core's [`Command`] (ADR-026). The page is our
//! own code, but its strings came from people: the core's own limits still apply past here.

use pf_core::{Command, JoinRequest, RoomUrl};
use pf_proto::{MemberId, MsgId, Reply, Search};
use serde_json::Value;

fn text(v: &Value, k: &str) -> Result<String, String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("{k}: a string"))
}

fn opt_text(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

fn num(v: &Value, k: &str) -> Result<u32, String> {
    v.get(k)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| format!("{k}: a number"))
}

fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn join(v: &Value) -> Result<Command, String> {
    Ok(Command::Join(Box::new(JoinRequest {
        url: RoomUrl(text(v, "url")?),
        name: text(v, "name")?,
        password: opt_text(v, "password").unwrap_or_default(),
        key: opt_text(v, "key"),
        owner_key: opt_text(v, "ownerKey"),
        retry: flag(v, "retry"),
        ..JoinRequest::default()
    })))
}

/// One command from the page.
pub fn command_of(v: &Value) -> Result<Command, String> {
    let t = text(v, "t")?;
    let channel = || text(v, "channel");
    let id = || num(v, "id").map(MsgId);
    let to = || num(v, "to").map(MemberId);
    Ok(match t.as_str() {
        "join" => join(v)?,
        "leave" => Command::Leave,
        "chat" => Command::SendChat {
            channel: channel()?,
            text: text(v, "text")?,
            reply: match v.get("reply") {
                Some(r) if !r.is_null() => {
                    Some(serde_json::from_value::<Reply>(r.clone()).map_err(|e| format!("reply: {e}"))?)
                }
                _ => None,
            },
        },
        "retry" => Command::Retry {
            channel: channel()?,
            key: text(v, "key")?,
        },
        "dm" => Command::SendDm {
            to: to()?,
            text: text(v, "text")?,
            image: None,
            w: None,
            h: None,
        },
        "retryDm" => Command::RetryDm {
            to: to()?,
            key: text(v, "key")?,
        },
        "readDm" => Command::ReadDm { with: to()? },
        "closeDm" => Command::CloseDm { with: to()? },
        "edit" => Command::Edit {
            channel: channel()?,
            id: id()?,
            text: text(v, "text")?,
        },
        "delete" => Command::Delete {
            channel: channel()?,
            id: id()?,
        },
        "react" => Command::React {
            channel: channel()?,
            id: id()?,
            emoji: text(v, "emoji")?,
        },
        "pin" => Command::Pin {
            channel: channel()?,
            id: id()?,
            pinned: flag(v, "pinned"),
        },
        "pins" => Command::Pins { channel: channel()? },
        "markUnread" => Command::MarkUnread {
            channel: channel()?,
            id: id()?,
        },
        "markRead" => Command::MarkRead { channel: channel()? },
        "flushReads" => Command::FlushReads,
        "typing" => Command::Typing { channel: channel()? },
        "search" => Command::Search(Search {
            q: text(v, "q")?,
            from: None,
            in_: opt_text(v, "in"),
            has: None,
            before: None,
            after: None,
        }),
        "voice" => Command::SetVoice(opt_text(v, "channel")),
        "mic" => Command::SetMic {
            muted: flag(v, "muted"),
            deafened: flag(v, "deafened"),
        },
        other => return Err(format!("unknown command {other}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_pages_commands_parse() {
        let join = command_of(&json!({"t": "join", "url": "ws://x/room/a", "name": "ann", "retry": true})).unwrap();
        let Command::Join(r) = join else { panic!("{join:?}") };
        assert_eq!(
            (r.url.0.as_str(), r.name.as_str(), r.retry),
            ("ws://x/room/a", "ann", true)
        );
        assert_eq!(
            command_of(&json!({"t": "react", "channel": "general", "id": 7, "emoji": "👍"})).unwrap(),
            Command::React {
                channel: "general".into(),
                id: MsgId(7),
                emoji: "👍".into()
            }
        );
        assert_eq!(
            command_of(&json!({"t": "voice", "channel": null})).unwrap(),
            Command::SetVoice(None)
        );
        assert_eq!(
            command_of(&json!({"t": "voice", "channel": "Lounge"})).unwrap(),
            Command::SetVoice(Some("Lounge".into()))
        );
        let reply = json!({"t": "chat", "channel": "g", "text": "hi", "reply": {"id": 3, "name": "bo", "text": "yo"}});
        assert!(matches!(
            command_of(&reply).unwrap(),
            Command::SendChat { reply: Some(_), .. }
        ));
    }

    #[test]
    fn bad_commands_are_errors_not_panics() {
        for v in [
            json!({}),
            json!({"t": "nope"}),
            json!({"t": "react", "channel": "g", "id": -1, "emoji": "x"}),
            json!({"t": "chat", "channel": 5, "text": "x"}),
            json!({"t": "delete", "channel": "g", "id": 4_294_967_296_u64}),
        ] {
            assert!(command_of(&v).is_err(), "{v}");
        }
    }
}

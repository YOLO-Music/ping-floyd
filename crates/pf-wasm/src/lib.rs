//! wasm-bindgen exports for the web (ADR-012): the core on the browser's socket, timers and localStorage, with commands
//! in and view models out as JSON (pf-core's own serde forms). `apps/web` is the page.

mod address;
#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(target_arch = "wasm32")]
mod calls;

pub use address::room_url;
#[cfg(target_arch = "wasm32")]
pub use browser::App;

// The JSON the page sends and reads: pf-core's serde forms, pinned here so a rename there shows up as a failing test.
#[cfg(test)]
mod tests {
    use pf_core::{Command, Delivery, Event, MessageVm, PersonVm, Phase, Problem, ReactionVm, RoomVm};
    use pf_proto::{MemberId, Ms, MsgId, Voice};
    use serde_json::{from_value, json, to_value};

    #[test]
    fn the_pages_commands_parse() {
        let join: Command =
            from_value(json!({"t": "join", "c": {"url": "ws://x/room/a", "name": "ann", "retry": true}})).unwrap();
        let Command::Join(r) = join else { panic!("{join:?}") };
        assert_eq!(
            (r.url.0.as_str(), r.name.as_str(), r.retry),
            ("ws://x/room/a", "ann", true)
        );
        let react: Command =
            from_value(json!({"t": "react", "c": {"channel": "general", "id": 7, "emoji": "👍"}})).unwrap();
        assert_eq!(
            react,
            Command::React {
                channel: "general".into(),
                id: MsgId(7),
                emoji: "👍".into()
            }
        );
        let out: Command = from_value(json!({"t": "setVoice", "c": null})).unwrap();
        assert_eq!(out, Command::SetVoice(None));
        let chat = json!({"t": "sendChat", "c": {"channel": "g", "text": "hi", "reply": {"id": 3, "name": "bo", "text": "yo"}}});
        assert!(matches!(
            from_value(chat).unwrap(),
            Command::SendChat { reply: Some(_), .. }
        ));
        let mic = json!({"t": "setMic", "c": {"muted": true, "deafened": false}});
        assert_eq!(
            from_value::<Command>(mic).unwrap(),
            Command::SetMic {
                muted: true,
                deafened: false
            }
        );
        assert_eq!(
            from_value::<Command>(json!({"t": "markRead", "c": {"channel": "g"}})).unwrap(),
            Command::MarkRead { channel: "g".into() }
        );
    }

    #[test]
    fn bad_commands_are_errors_not_panics() {
        for v in [
            json!({}),
            json!({"t": "nope"}),
            json!({"t": "react", "c": {"channel": "g", "id": -1, "emoji": "x"}}),
            json!({"t": "sendChat", "c": {"channel": 5, "text": "x"}}),
            json!({"t": "delete", "c": {"channel": "g", "id": 4_294_967_296_u64}}),
        ] {
            assert!(from_value::<Command>(v.clone()).is_err(), "{v}");
        }
    }

    #[test]
    fn view_models_keep_the_pages_names() {
        let r = RoomVm {
            phase: Phase::Reconnecting { attempt: 3 },
            ..RoomVm::default()
        };
        let v = to_value(&r).unwrap();
        assert_eq!(
            (v["phase"]["kind"].as_str(), v["phase"]["attempt"].as_u64()),
            (Some("reconnecting"), Some(3))
        );
        let failed = Phase::Failed(Problem {
            message: "Wrong password.".into(),
            code: None,
        });
        assert_eq!(to_value(&failed).unwrap()["message"], "Wrong password.");
        assert_eq!(
            to_value(Event::Notice("x".into())).unwrap(),
            json!({"t": "notice", "c": "x"})
        );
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
        let v = to_value(&m).unwrap();
        assert_eq!((v["id"].as_u64(), v["delivery"].as_str()), (Some(4), Some("failed")));
        assert_eq!(v["name"], "<b>bo</b>"); // as typed: the page sets it as text
        assert_eq!(
            (v["reactions"][0]["mine"].as_bool(), v["mentionsMe"].as_bool()),
            (Some(true), Some(true))
        );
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
            clip: false,
            ears: pf_core::Ears::default(),
        };
        let v = to_value(&p).unwrap();
        assert_eq!(
            (v["voice"].as_str(), v["isMe"].as_bool()),
            (Some("Lounge"), Some(false))
        );
        assert_eq!(to_value(PersonVm { voice: Voice::Out, ..p }).unwrap()["voice"], false);
    }
}

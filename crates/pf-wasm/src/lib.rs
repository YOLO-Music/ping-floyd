//! wasm-bindgen exports for the web (ADR-012): the core on the browser's socket, timers and localStorage, with commands
//! in and view models out as JSON (pf-core's own serde forms). `apps/web` is the page.

mod address;
#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(target_arch = "wasm32")]
mod calls;
#[cfg(target_arch = "wasm32")]
mod chat;
#[cfg(any(target_arch = "wasm32", test))]
mod colour;
#[cfg(target_arch = "wasm32")]
mod files;
#[cfg(target_arch = "wasm32")]
mod inbox;
#[cfg(any(target_arch = "wasm32", test))]
mod jam;
#[cfg(target_arch = "wasm32")]
mod notify;
#[cfg(any(target_arch = "wasm32", test))]
mod pictures;
#[cfg(target_arch = "wasm32")]
mod slash;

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
            riff: None,
            system: false,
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
            who: None,
            lite: false,
            ears: pf_core::Ears::default(),
        };
        let v = to_value(&p).unwrap();
        assert_eq!(
            (v["voice"].as_str(), v["isMe"].as_bool()),
            (Some("Lounge"), Some(false))
        );
        assert_eq!(to_value(PersonVm { voice: Voice::Out, ..p }).unwrap()["voice"], false);
    }

    #[test]
    fn the_jam_schedule_emoji_and_admin_forms_keep_the_pages_names() {
        use pf_core::jam::state::JamCmd;
        use pf_core::jam::vm::{JamVm, SongRowVm};
        use pf_core::schedule::{Rsvp, ScheduleCmd};
        use pf_proto::{AdminReq, EmojiReq, MagicOp};
        let cmd = |v| from_value::<Command>(v).unwrap();
        assert_eq!(
            cmd(json!({"t": "jam", "c": {"Open": "s1"}})),
            Command::Jam(JamCmd::Open("s1".into()))
        );
        assert_eq!(cmd(json!({"t": "jam", "c": "Close"})), Command::Jam(JamCmd::Close));
        assert!(matches!(
            cmd(json!({"t": "jam", "c": {"New": {"name": null, "bpm": null, "beats": null}}})),
            Command::Jam(JamCmd::New { name: None, .. })
        ));
        assert_eq!(
            cmd(json!({"t": "schedule", "c": {"t": "rsvp", "c": {"id": "e1", "rsvp": "Going"}}})),
            Command::Schedule(ScheduleCmd::Rsvp {
                id: "e1".into(),
                rsvp: Rsvp::Going
            })
        );
        assert!(matches!(
            cmd(json!({"t": "schedule", "c": {"t": "add", "c": {"title": "t", "when": 5, "voice": null}}})),
            Command::Schedule(ScheduleCmd::Add { .. })
        ));
        assert_eq!(
            cmd(json!({"t": "emoji", "c": {"do": "remove", "name": "pf"}})),
            Command::Emoji(EmojiReq::Remove {
                name: "pf".into(),
                pic: None
            })
        );
        assert_eq!(
            cmd(json!({"t": "admin", "c": {"do": "kick", "id": 3}})),
            Command::Admin(AdminReq::Kick { id: MemberId(3) })
        );
        assert_eq!(
            cmd(json!({"t": "admin", "c": {"do": "newvoice", "name": "booth"}})),
            Command::Admin(AdminReq::NewVoice { name: "booth".into() })
        );
        let Command::Admin(AdminReq::Magic(m)) = cmd(
            json!({"t": "admin", "c": {"do": "magic", "op": "save", "word": "gg", "style": "burst", "emoji": ["🎸"], "sound": ""}}),
        ) else {
            panic!("magic")
        };
        assert_eq!(
            (m.op, m.word.as_deref(), m.emoji),
            (MagicOp::Save, Some("gg"), Some(vec!["🎸".to_owned()]))
        );
        // the view models the Jams tab and Room settings read
        let vm = JamVm {
            blob_url: "https://x/room/a/jam/blob/{blob}?key=k".into(),
            songs: vec![SongRowVm {
                id: "s".into(),
                name: "n".into(),
                by: "b".into(),
                changed: 1.0,
                tracks: 2,
                bpm: 120,
                news: true,
                recording: Vec::new(),
                kept: false,
            }],
            ..JamVm::default()
        };
        let v = to_value(&vm).unwrap();
        assert_eq!(
            (
                v["blobUrl"].as_str(),
                v["songs"][0]["tracks"].as_u64(),
                v["songs"][0]["news"].as_bool(),
                v["open"].is_null()
            ),
            (
                Some("https://x/room/a/jam/blob/{blob}?key=k"),
                Some(2),
                Some(true),
                true
            )
        );
        assert!(to_value(RoomVm::default()).unwrap()["magic"].is_null());
        let ev = to_value(pf_core::schedule::ScheduleVm::default()).unwrap();
        assert_eq!((ev["known"].as_bool(), ev["events"].is_array()), (Some(false), true));
    }

    #[test]
    fn the_account_keeps_the_pages_names() {
        use pf_core::{AccountCommand, AccountEvent, AccountVm, SignedInVm};
        let start: AccountCommand =
            from_value(json!({"t": "discordStart", "c": {"link": false, "web": true}})).unwrap();
        assert_eq!(start, AccountCommand::DiscordStart { link: false, web: true });
        assert_eq!(
            from_value::<AccountCommand>(json!({"t": "discordResume", "c": "flow1"})).unwrap(),
            AccountCommand::DiscordResume("flow1".into())
        );
        assert_eq!(
            from_value::<AccountCommand>(json!({"t": "discordCancel"})).unwrap(),
            AccountCommand::DiscordCancel
        );
        assert_eq!(
            from_value::<AccountCommand>(json!({"t": "signOut", "c": {"everywhere": false}})).unwrap(),
            AccountCommand::SignOut { everywhere: false }
        );
        assert!(from_value::<AccountCommand>(json!({"t": "signOut"})).is_err());
        let vm = AccountVm {
            ready: true,
            discord_on: true,
            private: true,
            signed_in: Some(SignedInVm {
                user: "<b>dev</b>".into(),
                discord: true,
                ..SignedInVm::default()
            }),
            ..AccountVm::default()
        };
        let v = to_value(&vm).unwrap();
        assert_eq!(
            (
                v["ready"].as_bool(),
                v["discordOn"].as_bool(),
                v["private"].as_bool(),
                v["discordWaiting"].as_bool()
            ),
            (Some(true), Some(true), Some(true), Some(false))
        );
        assert_eq!(
            (v["signedIn"]["user"].as_str(), v["signedIn"]["relink"].as_bool()),
            (Some("<b>dev</b>"), Some(false))
        );
        assert_eq!(
            to_value(AccountVm::default()).unwrap()["signedIn"],
            serde_json::Value::Null
        );
        assert_eq!(
            to_value(AccountEvent::NotListed("outsider".into())).unwrap(),
            json!({"t": "notListed", "c": "outsider"})
        );
        assert_eq!(
            to_value(AccountEvent::OpenDiscord {
                url: "u".into(),
                flow: "f".into()
            })
            .unwrap(),
            json!({"t": "openDiscord", "c": {"url": "u", "flow": "f"}})
        );
        assert_eq!(to_value(AccountEvent::SignedOut).unwrap(), json!({"t": "signedOut"}));
    }
}

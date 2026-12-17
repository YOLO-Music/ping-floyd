#![allow(missing_docs)] // a field per command column
//! Admin commands typed in chat (`/kick`, `/ban` …), as renderer/admin.ts runs them. A `/word` that is no command says so and
//! is never sent; anything else that starts with a slash (`/r/music`, a path) is chat.
use pf_core::PersonVm;
use pf_proto::AdminReq;

/// One command in the `/` button's list.
pub struct Cmd {
    pub name: &'static str,
    /// What it takes, in `<…>` in the list.
    pub arg: Option<&'static str>,
    pub help: &'static str,
    /// Everyone may use it.
    pub everyone: bool,
    /// Anyone may use it while the room has no admin.
    pub anyone: bool,
}

const fn c(name: &'static str, arg: Option<&'static str>, help: &'static str) -> Cmd {
    Cmd {
        name,
        arg,
        help,
        everyone: false,
        anyone: false,
    }
}

/// Every command, in the list's order.
pub const COMMANDS: [Cmd; 15] = [
    c("kick", Some("person"), "Remove someone (they can join again)"),
    c(
        "ban",
        Some("person"),
        "Remove someone and keep their internet connection out",
    ),
    c("unban", None, "Let everyone banned join again"),
    c("admin", Some("person"), "Make someone a room admin"),
    c("unadmin", Some("person"), "Take away an admin"),
    c("newchannel", Some("name"), "Add a text channel"),
    c(
        "deletechannel",
        Some("channel"),
        "Delete a text channel and its messages",
    ),
    c("newvoice", Some("name"), "Add a voice channel"),
    c(
        "deletevoice",
        Some("voice channel"),
        "Delete a voice channel (its people leave voice)",
    ),
    c(
        "password",
        Some("new password"),
        "Change the room password (people here stay)",
    ),
    Cmd {
        everyone: true,
        ..c(
            "poll",
            Some("question | option | option"),
            "Ask the channel: /poll [2h] Which song? | Wonderwall | Creep",
        )
    },
    Cmd {
        everyone: true,
        ..c("nick", Some("name"), "Change your name in this room")
    },
    c("topic", Some("topic"), "Set this channel's topic (empty clears it)"),
    c(
        "babytalk",
        None,
        "Turn every new message into baby talk, or back (/babytalk on, /babytalk off) 🍼",
    ),
    Cmd {
        anyone: true,
        ..c("claim", None, "Become the admin of a room that has none")
    },
];

/// The commands this person sees: everyone's, and an admin's (or `/claim` while nobody is admin).
#[must_use]
pub fn mine(members: &[PersonVm]) -> Vec<&'static Cmd> {
    let am_admin = members.iter().any(|m| m.is_me && m.admin);
    let nobody = !members.iter().any(|m| m.admin);
    COMMANDS
        .iter()
        .filter(|c| c.everyone || (if c.anyone { nobody } else { am_admin }))
        .collect()
}

/// What typing a command does.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Not a command: send it as chat.
    Chat,
    /// Tell the user; nothing is sent.
    Notice(String),
    /// Ask the room.
    Admin(AdminReq),
    /// Change our name.
    Rename(String),
    /// The new password, to keep once the room says it changed.
    Password(String),
    /// A poll (`/poll …`): chat's to post.
    Poll(String),
}

/// Runs `text` (which starts with `/`) for the open `channel`.
#[must_use]
pub fn run(text: &str, members: &[PersonVm], channels: &[String], voice: &[String], channel: &str) -> Outcome {
    let Some(rest) = text.strip_prefix('/') else {
        return Outcome::Chat;
    };
    let (word, arg) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let arg = arg.trim();
    let Some(cmd) = COMMANDS.iter().find(|c| c.name.eq_ignore_ascii_case(word)) else {
        return if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphabetic()) {
            Outcome::Notice(format!("Unknown command: /{word}"))
        } else {
            Outcome::Chat
        };
    };
    let name = arg.to_string();
    match cmd.name {
        "poll" => return Outcome::Poll(name),
        "unban" => return Outcome::Admin(AdminReq::Unban),
        "claim" => return Outcome::Admin(AdminReq::Claim),
        "babytalk" => {
            return match arg.to_lowercase().as_str() {
                "on" => Outcome::Admin(AdminReq::Babytalk { on: true }),
                "off" => Outcome::Admin(AdminReq::Babytalk { on: false }),
                _ => Outcome::Notice("Type /babytalk on or /babytalk off".into()),
            };
        }
        "topic" => {
            return Outcome::Admin(AdminReq::Topic {
                name: channel.to_string(),
                text: name,
            });
        }
        _ => {}
    }
    if let (Some(a), true) = (cmd.arg, arg.is_empty()) {
        return Outcome::Notice(format!("Type /{} <{a}>", cmd.name));
    }
    let person = || {
        members
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(arg))
            .map(|m| m.id.clone())
            .ok_or_else(|| format!("Nobody called \"{arg}\" is in the room."))
    };
    let known = |pool: &[String], what: &str| {
        pool.iter()
            .find(|c| c.eq_ignore_ascii_case(arg))
            .cloned()
            .ok_or_else(|| format!("There is no {what} called \"{arg}\"."))
    };
    let req = match cmd.name {
        "kick" => person().map(|id| AdminReq::Kick { id }),
        "ban" => person().map(|id| AdminReq::Ban { id }),
        "admin" => person().map(|id| AdminReq::Admin { id }),
        "unadmin" => person().map(|id| AdminReq::Unadmin { id }),
        "newchannel" => Ok(AdminReq::NewChannel { name }),
        "newvoice" => Ok(AdminReq::NewVoice { name }),
        "deletechannel" => known(channels, "channel").map(|name| AdminReq::DeleteChannel { name }),
        "deletevoice" => known(voice, "voice channel").map(|name| AdminReq::DeleteVoice { name }),
        "password" => return Outcome::Password(name),
        "nick" => return Outcome::Rename(name),
        _ => Ok(AdminReq::Claim),
    };
    req.map_or_else(Outcome::Notice, Outcome::Admin)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use pf_proto::{MemberId, Voice};

    fn person(id: &str, name: &str, me: bool, admin: bool) -> PersonVm {
        PersonVm {
            id: MemberId(id.parse().unwrap()),
            name: name.into(),
            is_me: me,
            admin,
            voice: Voice::Out,
            muted: false,
            deafened: false,
            status: None,
            emoji: None,
            presence: None,
            activity: None,
            ghost: false,
            pic: None,
            profile: None,
            guest: false,
            devices: vec![],
        }
    }

    #[test]
    fn commands_run_by_name_and_unknown_words_are_not_sent() {
        let ms = [person("1", "Ann", true, true), person("2", "Bo", false, false)];
        let go = |t: &str| run(t, &ms, &["general".into()], &["Lounge".into()], "general");
        assert!(matches!(go("/kick bo"), Outcome::Admin(AdminReq::Kick { .. })));
        assert_eq!(go("/kick"), Outcome::Notice("Type /kick <person>".into()));
        assert_eq!(
            go("/kick Zed"),
            Outcome::Notice("Nobody called \"Zed\" is in the room.".into())
        );
        assert_eq!(go("/nope"), Outcome::Notice("Unknown command: /nope".into()));
        assert_eq!(go("/r/music"), Outcome::Chat);
        assert_eq!(go("/nick Ann2"), Outcome::Rename("Ann2".into()));
        assert_eq!(go("/password hunter2"), Outcome::Password("hunter2".into()));
        assert_eq!(
            go("/deletechannel General"),
            Outcome::Admin(AdminReq::DeleteChannel { name: "general".into() })
        );
        assert!(matches!(go("/deletevoice nope"), Outcome::Notice(_)));
        assert_eq!(
            go("/topic hi there"),
            Outcome::Admin(AdminReq::Topic {
                name: "general".into(),
                text: "hi there".into()
            })
        );
        assert_eq!(go("/babytalk on"), Outcome::Admin(AdminReq::Babytalk { on: true }));
        assert!(matches!(go("/babytalk maybe"), Outcome::Notice(_)));
    }

    #[test]
    fn the_list_is_what_you_may_use() {
        let names = |ms: &[PersonVm]| mine(ms).iter().map(|c| c.name).collect::<Vec<_>>();
        let admin = [person("1", "Ann", true, true)];
        assert!(names(&admin).contains(&"kick") && !names(&admin).contains(&"claim"));
        let member = [person("1", "Ann", true, false), person("2", "Bo", false, true)];
        assert_eq!(names(&member), ["poll", "nick"]);
        let none = [person("1", "Ann", true, false)];
        assert_eq!(names(&none), ["poll", "nick", "claim"]);
    }
}

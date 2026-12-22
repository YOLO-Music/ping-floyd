//! The `/` commands typed in the message box (`COMMANDS`, `runCommand` and `suggestions` in today's admin.ts), as
//! commands for the `Store`. The room checks who may do what; this only picks what to send and what to say.
use pf_proto::{AdminReq, MemberId};

use crate::Command;
use crate::inviting::{self, Near, No, Plan};

/// A command: its name, its argument's kind, its help, and who sees it.
pub struct Slash {
    pub name: &'static str,
    pub arg: Option<&'static str>,
    pub help: &'static str,
    who: Who,
}

#[derive(PartialEq, Eq)]
enum Who {
    Admins,
    Everyone,
    /// Only while the room has no admin (`/claim`).
    Anyone,
}

const fn admin(name: &'static str, arg: Option<&'static str>, help: &'static str) -> Slash {
    Slash {
        name,
        arg,
        help,
        who: Who::Admins,
    }
}

/// Today's list, in its order.
pub const COMMANDS: [Slash; 16] = [
    admin("kick", Some("person"), "Remove someone (they can join again)"),
    admin(
        "ban",
        Some("person"),
        "Remove someone and keep their internet connection out",
    ),
    admin("unban", None, "Let everyone banned join again"),
    admin("admin", Some("person"), "Make someone a room admin"),
    admin("unadmin", Some("person"), "Take away an admin"),
    admin("newchannel", Some("name"), "Add a text channel"),
    admin(
        "deletechannel",
        Some("channel"),
        "Delete a text channel and its messages",
    ),
    admin("newvoice", Some("name"), "Add a voice channel"),
    admin(
        "deletevoice",
        Some("voice channel"),
        "Delete a voice channel (its people leave voice)",
    ),
    admin(
        "password",
        Some("new password"),
        "Change the room password (people here stay)",
    ),
    Slash {
        name: "poll",
        arg: Some("question | option | option"),
        help: "Ask the channel: /poll [2h] Which song? | Wonderwall | Creep",
        who: Who::Everyone,
    },
    Slash {
        name: "nick",
        arg: Some("name"),
        help: "Change your name in this room",
        who: Who::Everyone,
    },
    Slash {
        name: "invite",
        arg: Some("person [room]"),
        help: "Let someone into this room, or another you're in",
        who: Who::Everyone,
    },
    admin("topic", Some("topic"), "Set this channel's topic (empty clears it)"),
    admin(
        "babytalk",
        None,
        "Turn every new message into baby talk, or back (/babytalk on, /babytalk off) 🍼",
    ),
    Slash {
        name: "claim",
        arg: None,
        help: "Become the admin of a room that has none",
        who: Who::Anyone,
    },
];

/// What the room view knows when a command runs.
pub struct Here<'a> {
    pub am_admin: bool,
    pub room_has_admin: bool,
    /// The open text channel, or `None` in a DM.
    pub channel: Option<&'a str>,
    /// Who is here: id and name.
    pub members: &'a [(MemberId, String)],
    /// Baby talk is on now (`/babytalk` alone flips it).
    pub babytalk: bool,
    /// Our own room server's rooms this device is in now, and the one on screen (`/invite`).
    pub near: &'a [Near],
    pub room: Option<&'a str>,
}

/// What typing `text` and pressing Enter does.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Not a command: send it as chat (`/r/music`, a path).
    Chat,
    /// Send these to the `Store`.
    Run(Box<Command>),
    /// Invite them (`Inviter::start`).
    Invite(Plan),
    /// They're a guest: ask with `text` whether to copy an invite link to `room`.
    InviteLink { text: String, room: String },
    /// Say this in the chat (never sent to the room).
    Say(String),
}

impl Outcome {
    fn run(c: Command) -> Self {
        Self::Run(Box::new(c))
    }
}

fn mine(c: &Slash, here: &Here) -> bool {
    match c.who {
        Who::Everyone => true,
        Who::Anyone => !here.room_has_admin,
        Who::Admins => here.am_admin,
    }
}

/// What a message that isn't a command sends: `//word` sends `/word`.
#[must_use]
pub fn literal(text: &str) -> &str {
    if text.starts_with("//") { &text[1..] } else { text }
}

/// Runs a typed `/word arg`.
#[must_use]
pub fn run(text: &str, here: &Here) -> Outcome {
    let Some(body) = text.strip_prefix('/') else {
        return Outcome::Chat;
    };
    let (word, rest) = body.split_once(' ').unwrap_or((body, ""));
    let arg = rest.trim();
    let lower = word.to_lowercase();
    // /ee: admins only, no suggestion or help entry (chat.md); for anyone else an unknown command
    if lower == "ee" && here.am_admin {
        let (op, phrase) = arg.split_once(char::is_whitespace).unwrap_or((arg, ""));
        if op.is_empty() {
            return Outcome::Say("Type /ee add <phrase> or /ee remove <phrase>".into());
        }
        return Outcome::run(Command::Admin(AdminReq::Ee {
            op: op.to_lowercase(),
            phrase: phrase.trim().to_owned(),
        }));
    }
    let Some(cmd) = COMMANDS.iter().find(|c| c.name == lower) else {
        if word.is_empty() || !word.chars().all(|c| c.is_ascii_alphabetic()) {
            return Outcome::Chat;
        }
        return Outcome::Say(format!("Unknown command: /{word}"));
    };
    let req = |r| Outcome::run(Command::Admin(r));
    match cmd.name {
        "poll" => poll(arg, here.channel),
        "babytalk" => match arg.to_lowercase().as_str() {
            "" => req(AdminReq::Babytalk { on: !here.babytalk }),
            "on" => req(AdminReq::Babytalk { on: true }),
            "off" => req(AdminReq::Babytalk { on: false }),
            _ => Outcome::Say("Type /babytalk, /babytalk on or /babytalk off".into()),
        },
        "topic" => match here.channel {
            None => Outcome::Say("A topic belongs to a channel.".into()),
            Some(c) => req(AdminReq::Topic {
                name: c.to_owned(),
                text: arg.to_owned(),
            }),
        },
        _ if cmd.arg.is_some() && arg.is_empty() => {
            Outcome::Say(format!("Type /{} <{}>", cmd.name, cmd.arg.unwrap_or("")))
        }
        "kick" | "ban" | "admin" | "unadmin" => {
            let Some((id, _)) = here
                .members
                .iter()
                .find(|(_, n)| n.to_lowercase() == arg.to_lowercase())
            else {
                return Outcome::Say(format!("Nobody called \"{arg}\" is in the room."));
            };
            let id = id.clone();
            req(match cmd.name {
                "kick" => AdminReq::Kick { id },
                "ban" => AdminReq::Ban { id },
                "admin" => AdminReq::Admin { id },
                _ => AdminReq::Unadmin { id },
            })
        }
        "invite" => match inviting::parse(arg, here.near, here.room) {
            Ok(plan) => Outcome::Invite(plan),
            Err(No::Say(s)) => Outcome::Say(s),
            Err(No::Link { text, room }) => Outcome::InviteLink { text, room },
        },
        "nick" => Outcome::run(Command::Rename(arg.to_owned())),
        "password" => req(AdminReq::Password {
            password: arg.to_owned(),
        }),
        "unban" => req(AdminReq::Unban),
        "claim" => req(AdminReq::Claim),
        "newchannel" => req(AdminReq::NewChannel { name: arg.to_owned() }),
        "deletechannel" => req(AdminReq::DeleteChannel { name: arg.to_owned() }),
        "newvoice" => req(AdminReq::NewVoice { name: arg.to_owned() }),
        _ => req(AdminReq::DeleteVoice { name: arg.to_owned() }),
    }
}

/// `/poll [2h|3d] Question | option | option`.
fn poll(arg: &str, channel: Option<&str>) -> Outcome {
    let Some(channel) = channel else {
        return Outcome::Say("Polls go in a channel.".into());
    };
    let (hours, rest) = match arg.split_once(char::is_whitespace) {
        Some((t, rest)) if t.len() > 1 && t[..t.len() - 1].chars().all(|c| c.is_ascii_digit()) => {
            let n: f64 = t[..t.len() - 1].parse().unwrap_or(0.0);
            match t.as_bytes()[t.len() - 1] {
                b'h' => (Some(n), rest),
                b'd' => (Some(n * 24.0), rest),
                _ => (None, arg),
            }
        }
        _ => (None, arg),
    };
    let mut parts = rest.split('|').map(str::trim);
    let question = parts.next().unwrap_or("").to_owned();
    let options: Vec<String> = parts.map(str::to_owned).collect();
    if question.is_empty() || !(2..=10).contains(&options.len()) || options.iter().any(String::is_empty) {
        return Outcome::Say("Type /poll [2h] Question | option | option (2 to 10 options).".into());
    }
    Outcome::run(Command::SendPoll {
        channel: channel.to_owned(),
        question,
        options,
        hours: hours.filter(|h| *h > 0.0),
    })
}

/// What to suggest while typing a command: commands for the first word, then a person's or channel's name. Each is
/// (text the box becomes, label, help).
#[must_use]
pub fn suggestions(
    text: &str,
    here: &Here,
    channels: &[String],
    voice: &[String],
) -> Vec<(String, String, &'static str)> {
    let Some(body) = text.strip_prefix('/') else {
        return Vec::new();
    };
    let Some((word, rest)) = body.split_once(' ') else {
        let w = body.to_lowercase();
        return COMMANDS
            .iter()
            .filter(|c| mine(c, here) && c.name.starts_with(&w))
            .map(|c| {
                let text = format!("/{}{}", c.name, if c.arg.is_some() { " " } else { "" });
                let label = c
                    .arg
                    .map_or_else(|| format!("/{}", c.name), |a| format!("/{} <{a}>", c.name));
                (text, label, c.help)
            })
            .filter(|s| s.0 != text)
            .collect();
    };
    let Some(cmd) = COMMANDS.iter().find(|c| mine(c, here) && c.name == word.to_lowercase()) else {
        return Vec::new();
    };
    if cmd.name == "invite" {
        return (inviting::suggestions(rest, here.near).into_iter())
            .map(|(text, label)| (format!("/invite {text}"), label, ""))
            .collect();
    }
    let pool: Vec<&str> = match cmd.arg {
        Some("person") => here.members.iter().map(|(_, n)| n.as_str()).collect(),
        Some("channel") => channels.iter().map(String::as_str).collect(),
        Some("voice channel") => voice.iter().map(String::as_str).collect(),
        _ => Vec::new(),
    };
    let r = rest.to_lowercase();
    pool.into_iter()
        .filter(|s| s.to_lowercase().starts_with(&r) && *s != rest)
        .map(|s| (format!("/{} {s}", cmd.name), s.to_owned(), ""))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here(admin: bool) -> Here<'static> {
        static MEMBERS: std::sync::LazyLock<Vec<(MemberId, String)>> =
            std::sync::LazyLock::new(|| vec![(MemberId(1), "Ann".into()), (MemberId(2), "Bob".into())]);
        Here {
            am_admin: admin,
            room_has_admin: true,
            channel: Some("general"),
            members: &MEMBERS,
            babytalk: false,
            near: &[],
            room: None,
        }
    }

    #[test]
    fn commands_become_requests_or_words() {
        assert_eq!(run("/r/music", &here(true)), Outcome::Chat);
        assert_eq!(
            (run("//kick", &here(true)), literal("//kick")),
            (Outcome::Chat, "/kick")
        );
        assert_eq!(literal("/r/music // x"), "/r/music // x");
        assert_eq!(run("hello", &here(true)), Outcome::Chat);
        assert_eq!(run("/frob", &here(true)), Outcome::Say("Unknown command: /frob".into()));
        assert_eq!(
            run("/kick bob", &here(true)),
            Outcome::run(Command::Admin(AdminReq::Kick { id: MemberId(2) }))
        );
        assert_eq!(
            run("/kick zed", &here(true)),
            Outcome::Say("Nobody called \"zed\" is in the room.".into())
        );
        assert_eq!(run("/kick", &here(true)), Outcome::Say("Type /kick <person>".into()));
        assert!(matches!(run("/invite bob", &here(false)), Outcome::Say(s) if s.starts_with("Nobody")));
        assert_eq!(
            run("/topic Riffs only", &here(true)),
            Outcome::run(Command::Admin(AdminReq::Topic {
                name: "general".into(),
                text: "Riffs only".into()
            }))
        );
        assert_eq!(
            run("/topic", &here(true)),
            Outcome::run(Command::Admin(AdminReq::Topic {
                name: "general".into(),
                text: String::new()
            }))
        );
        assert_eq!(
            run("/nick Zed", &here(false)),
            Outcome::run(Command::Rename("Zed".into()))
        );
        assert_eq!(
            run("/babytalk", &here(true)),
            Outcome::run(Command::Admin(AdminReq::Babytalk { on: true }))
        );
    }

    #[test]
    fn polls_take_a_duration_and_two_to_ten_options() {
        let Outcome::Run(c) = run("/poll 2h Which? | A | B", &here(false)) else {
            panic!("a poll")
        };
        let Command::SendPoll {
            question,
            options,
            hours,
            ..
        } = *c
        else {
            panic!("a poll")
        };
        assert_eq!((question.as_str(), options.len(), hours), ("Which?", 2, Some(2.0)));
        let Outcome::Run(c) = run("/poll 3d Q | A | B", &here(false)) else {
            panic!("a poll")
        };
        let Command::SendPoll { hours, .. } = *c else {
            panic!("a poll")
        };
        assert_eq!(hours, Some(72.0));
        assert!(matches!(run("/poll Q | A", &here(false)), Outcome::Say(_)));
    }

    #[test]
    fn suggests_only_your_commands_then_names() {
        let s = suggestions("/k", &here(false), &[], &[]);
        assert!(s.is_empty(), "kick is for admins");
        let s = suggestions("/k", &here(true), &[], &[]);
        assert_eq!(s[0].0, "/kick ");
        assert_eq!(s[0].1, "/kick <person>");
        let s = suggestions("/kick b", &here(true), &[], &[]);
        assert_eq!(s[0].0, "/kick Bob");
        assert!(
            suggestions("/n", &here(false), &[], &[])
                .iter()
                .any(|s| s.0 == "/nick ")
        );
    }
}

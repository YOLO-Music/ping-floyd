//! `/invite <person> [room]` and Invite to… on the person card (#547): who can be invited where, from the rooms this device
//! is in now, and the two steps of it: the room gives them access, then a room you share tells them. Accounts only, as our
//! own room server says who they are: the app leaves out any other room, since a hosted one can say anyone is anyone.
use std::collections::BTreeMap;

use pf_proto::Presence;
use serde::{Deserialize, Serialize};

use crate::{Command, PeopleVm};

/// A room this device is in now, on our own room server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Near {
    /// Its name in its address.
    pub room: String,
    /// The name it shows.
    pub title: String,
    /// We may invite people to it (`RoomVm::may_invite`).
    pub may: bool,
    pub people: Vec<NearPerson>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NearPerson {
    pub name: String,
    pub who: Option<String>,
    /// Not online, as the room's list shows them: an invite waits for them (#548).
    #[serde(default)]
    pub away: bool,
}

/// Whom of a room's list you could invite elsewhere. Someone invisible is away like anyone offline, so nothing here gives
/// them away; a guest has no account an invite could wait on, so an invisible one isn't there.
#[must_use]
pub fn near_people(people: &PeopleVm) -> Vec<NearPerson> {
    (people.members.iter())
        .filter(|p| !p.is_me && !p.ghost)
        .map(|p| NearPerson {
            name: p.name.clone(),
            who: p.who.clone(),
            away: !p.lite && p.presence == Some(Presence::Invisible),
        })
        .chain(people.offline.iter().map(|o| NearPerson {
            name: o.name.clone(),
            who: Some(o.who.clone()),
            away: true,
        }))
        .filter(|p| !p.away || account(p.who.as_ref()).is_some())
        .collect()
}

/// An invite about to be made.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub who: String,
    pub name: String,
    /// The room they get into.
    pub room: String,
    pub title: String,
    /// The room we share, which tells them; `None`: they're away, so it waits for them.
    pub via: Option<String>,
}

/// Why there's no invite.
#[derive(Debug, Clone, PartialEq)]
pub enum No {
    Say(String),
    /// A guest has no account to give access to: offer a link to `room` instead.
    Link {
        text: String,
        room: String,
    },
}

impl From<String> for No {
    fn from(text: String) -> Self {
        Self::Say(text)
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn account(who: Option<&String>) -> Option<&String> {
    who.filter(|w| w.starts_with("a:"))
}

/// The accounts called `name`, and whether a guest is too.
fn called<'a>(name: &str, near: &'a [Near]) -> (BTreeMap<&'a String, &'a str>, bool) {
    let (mut found, mut guest) = (BTreeMap::new(), false);
    for p in near.iter().flat_map(|n| &n.people).filter(|p| same(&p.name, name)) {
        match account(p.who.as_ref()) {
            Some(who) => drop(found.insert(who, p.name.as_str())),
            None => guest = true,
        }
    }
    (found, guest)
}

/// What `/invite <arg>` asks for, or what to say instead. `here`: the room on screen, used when none is named.
pub fn parse(arg: &str, near: &[Near], here: Option<&str>) -> Result<Plan, No> {
    let arg = arg.trim();
    let known = |name: &str| {
        let (accounts, guest) = called(name, near);
        guest || !accounts.is_empty()
    };
    // a name may have spaces: the longest one that is somebody's, then the room
    let cuts = arg
        .char_indices()
        .rev()
        .filter(|(_, c)| c.is_whitespace())
        .map(|(i, _)| i);
    let Some(cut) = std::iter::once(arg.len()).chain(cuts).find(|i| known(arg[..*i].trim())) else {
        // the same words whether or not anyone has that name elsewhere, or is here unseen
        return Err(No::Say("Nobody by that name is in a room with you.".into()));
    };
    let (name, room) = (arg[..cut].trim(), arg[cut..].trim());
    let target = if room.is_empty() {
        here.and_then(|h| near.iter().find(|n| n.room == h))
            .ok_or_else(|| format!("Say which room: /invite {name} <room>"))?
    } else {
        let mut titled = near.iter().filter(|n| same(&n.title, room));
        let by_title = titled.next().filter(|_| titled.next().is_none());
        (near.iter().find(|n| same(&n.room, room)))
            .or(by_title)
            .ok_or_else(|| format!("You aren't in a room called {room}."))?
    };
    let (accounts, guest) = called(name, near);
    match (accounts.keys().next(), guest) {
        (Some(who), false) if accounts.len() == 1 => Ok(plan(who, &target.room, near, here)?),
        // never guess whom to let in
        (Some(_), _) => Err(No::Say(format!(
            "More than one person here is called {name}: use Invite to… on their card."
        ))),
        _ if !target.may => Err(only_admins(target).into()),
        _ => Err(No::Link {
            text: format!("{name} is a guest, so they need an invite link to {}.", target.title),
            room: target.room.clone(),
        }),
    }
}

fn only_admins(n: &Near) -> String {
    format!("Only room admins can invite to {}.", n.title)
}

/// Inviting the account `who` to `room`, or why not.
pub fn plan(who: &str, room: &str, near: &[Near], here: Option<&str>) -> Result<Plan, String> {
    let find = |n: &Near, away: bool| {
        let mut people = n.people.iter();
        people
            .find(|p| p.who.as_deref() == Some(who) && p.away == away)
            .map(|p| p.name.clone())
    };
    let person = |n: &Near| find(n, false);
    let Some(target) = near.iter().find(|n| n.room == room) else {
        return Err("You aren't in that room now.".into());
    };
    if let Some(name) = person(target) {
        return Err(format!("{name} is in {} already.", target.title));
    }
    if !target.may {
        return Err(only_admins(target));
    }
    // the room on screen first: it's where you see them
    let mut shared = near.iter().filter_map(|n| Some((n, person(n)?)));
    let on_screen = shared.clone().find(|(n, _)| here == Some(n.room.as_str()));
    let online = on_screen.or_else(|| shared.next());
    let away = || Some((None, near.iter().find_map(|n| find(n, true))?));
    let Some((via, name)) = online.map(|(n, name)| (Some(n.room.clone()), name)).or_else(away) else {
        return Err("They aren't in a room with you now.".into());
    };
    Ok(Plan {
        who: who.to_owned(),
        name,
        room: target.room.clone(),
        title: target.title.clone(),
        via,
    })
}

/// The rooms to offer on `who`'s card: (room, title) where you may invite and they aren't.
#[must_use]
pub fn rooms_for(who: Option<&str>, near: &[Near]) -> Vec<(String, String)> {
    let Some(who) = who.filter(|w| w.starts_with("a:")) else {
        return Vec::new();
    };
    (near.iter())
        .filter(|n| !n.people.iter().any(|p| p.who.as_deref() == Some(who)))
        .filter(|n| plan(who, &n.room, near, None).is_ok())
        .map(|n| (n.room.clone(), n.title.clone()))
        .collect()
}

/// What to suggest after `/invite `: people, then rooms you may invite to. Each is (the rest of the box, label).
#[must_use]
pub fn suggestions(rest: &str, near: &[Near]) -> Vec<(String, String)> {
    let mut names: Vec<&str> = (near.iter().flat_map(|n| &n.people))
        .filter(|p| account(p.who.as_ref()).is_some())
        .map(|p| p.name.as_str())
        .collect();
    names.sort_unstable_by_key(|n| n.to_lowercase());
    names.dedup();
    let typed = rest.to_lowercase();
    let mut out: Vec<(String, String)> = (names.iter())
        .filter(|n| n.to_lowercase().starts_with(&typed) && n.to_lowercase() != typed)
        .map(|n| (format!("{n} "), (*n).to_owned()))
        .collect();
    for n in names {
        let Some(room) = typed.strip_prefix(&format!("{} ", n.to_lowercase())) else {
            continue;
        };
        out.extend(
            (near
                .iter()
                .filter(|r| r.may && !r.people.iter().any(|p| same(&p.name, n))))
            .filter(|r| r.room.starts_with(room) || r.title.to_lowercase().starts_with(room))
            .map(|r| (format!("{n} {}", r.room), r.title.clone())),
        );
    }
    out.retain(|(text, _)| !same(text, rest)); // all typed: Enter sends it
    out
}

/// What to do next with an invite.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Send this to that room.
    Send(String, Box<Command>),
    /// Tell the user it's done.
    Done(String),
    /// Tell the user why not.
    Failed(String),
}

/// The invite being made: one at a time, a newer one takes its place.
#[derive(Debug, Default)]
pub struct Inviter {
    now: Option<(Plan, bool)>,
}

impl Inviter {
    /// Access first: an invite must never come before the room lets them in.
    pub fn start(&mut self, plan: Plan) -> Step {
        let ask = Box::new(Command::GiveAccess {
            who: plan.who.clone(),
            later: plan.via.is_none(),
        });
        let room = plan.room.clone();
        self.now = Some((plan, false));
        Step::Send(room, ask)
    }

    /// `room`'s answer about `who` (`Event::InviteAnswer`); `None` when it isn't to the step we're at.
    pub fn answer(&mut self, room: &str, who: &str, error: Option<&str>) -> Option<Step> {
        let (plan, given) = self.now.take_if(|(p, given)| {
            let asked = if *given {
                p.via.as_deref()
            } else {
                Some(p.room.as_str())
            };
            p.who == who && asked == Some(room)
        })?;
        Some(match (error, given) {
            (Some(why), false) => Step::Failed(why.to_owned()),
            (Some(why), true) => Step::Failed(format!(
                "{} can join {} now, but wasn't told: {why}",
                plan.name, plan.title
            )),
            (None, true) => Step::Done(format!("{} is invited to {}.", plan.name, plan.title)),
            // the same words whatever becomes of it
            (None, false) if plan.via.is_none() => Step::Done(format!(
                "{} is invited to {}. They'll see it when they're back.",
                plan.name, plan.title
            )),
            (None, false) => {
                let invite = Box::new(Command::Invite {
                    who: plan.who.clone(),
                    room: plan.room.clone(),
                });
                let via = plan.via.clone().unwrap_or_default();
                self.now = Some((plan, true));
                Step::Send(via, invite)
            }
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn room(room: &str, title: &str, may: bool, people: &[(&str, &str)]) -> Near {
        Near {
            room: room.into(),
            title: title.into(),
            may,
            people: (people.iter())
                .map(|(n, w)| NearPerson {
                    name: (*n).into(),
                    who: Some((*w).into()),
                    away: false,
                })
                .collect(),
        }
    }

    fn rooms() -> Vec<Near> {
        vec![
            room(
                "den",
                "The Den",
                true,
                &[("Bob", "a:bob"), ("Mary Ann", "a:mary"), ("gus", "g:1")],
            ),
            room("band", "Band", true, &[("bobby", "a:bob"), ("Cat", "a:cat")]),
            room("club", "Club", false, &[("Sam", "a:sam1")]),
            room("attic", "Attic", true, &[("Sam", "a:sam2"), ("Gus", "g:2")]),
        ]
    }

    fn got(arg: &str) -> Result<(String, String, String), No> {
        parse(arg, &rooms(), Some("den")).map(|p| (p.who, p.room, p.via.unwrap()))
    }

    #[test]
    fn a_name_then_a_room_by_address_or_title() {
        let ok = |w: &str, r: &str, v: &str| Ok((w.into(), r.into(), v.into()));
        assert_eq!(
            got("bob attic"),
            ok("a:bob", "attic", "den"),
            "through the room on screen"
        );
        assert_eq!(got("mary ann Band"), ok("a:mary", "band", "den"));
        assert_eq!(got("Cat"), ok("a:cat", "den", "band"), "no room: the one on screen");
        assert_eq!(got("cat the den"), ok("a:cat", "den", "band"));
    }

    #[test]
    fn it_says_why_not_and_never_guesses_a_person() {
        let no = |arg: &str| match got(arg).unwrap_err() {
            No::Say(s) => s,
            No::Link { .. } => panic!("{arg}: a link"),
        };
        // the same words for a name nobody has and one that isn't in a room with you
        assert_eq!(no("zed"), no("someone else"));
        assert!(!no("zed").contains("zed"));
        let link = |arg: &str| match got(arg).unwrap_err() {
            No::Link { text, room } => (text, room),
            No::Say(s) => panic!("{arg}: {s}"),
        };
        let to_band = "gus is a guest, so they need an invite link to Band.";
        assert_eq!(link("gus band"), (to_band.into(), "band".into()));
        assert_eq!(no("gus club"), "Only room admins can invite to Club.");
        assert!(no("sam band").starts_with("More than one person"));
        assert_eq!(no("bob nowhere"), "You aren't in a room called nowhere.");
        assert_eq!(no("bob club"), "Only room admins can invite to Club.");
        assert_eq!(no("bob"), "Bob is in The Den already.");
        assert_eq!(
            parse("cat", &rooms(), None).unwrap_err(),
            No::Say("Say which room: /invite cat <room>".into())
        );
        // a guest who takes an account's name can't be let in in their place, nor the other way round
        let mut near = rooms();
        near[1].people.push(NearPerson {
            name: "BOB".into(),
            who: Some("g:3".into()),
            away: false,
        });
        assert!(matches!(parse("bob attic", &near, None), Err(No::Say(s)) if s.starts_with("More than one")));
    }

    #[test]
    fn the_card_offers_rooms_you_may_invite_to_and_they_are_not_in() {
        let ids = |who| rooms_for(who, &rooms()).into_iter().map(|r| r.0).collect::<Vec<_>>();
        assert_eq!(ids(Some("a:cat")), ["den", "attic"]);
        assert_eq!(ids(Some("a:nobody")), [""; 0]);
        assert_eq!(ids(Some("g:1")), [""; 0]);
        assert_eq!(ids(None), [""; 0]);
    }

    #[test]
    fn suggests_accounts_then_rooms() {
        let of = |t: &str| suggestions(t, &rooms()).into_iter().map(|s| s.0).collect::<Vec<_>>();
        assert_eq!(of("b"), ["Bob ", "bobby "]);
        assert_eq!(of("bob"), ["bobby "], "typed whole: Enter sends it");
        assert_eq!(of("g"), [""; 0], "guests get a link");
        assert_eq!(of("Mary Ann a"), ["Mary Ann attic"]);
        assert_eq!(of("Cat the"), ["Cat den"], "by its title");
        assert_eq!(of("Mary Ann the"), [""; 0], "they're in it");
        assert_eq!(of("bob clu"), [""; 0], "only where you may");
    }

    #[test]
    fn access_first_then_the_invite_and_each_answer_only_from_its_room() {
        let p = parse("cat", &rooms(), Some("den")).unwrap();
        let mut i = Inviter::default();
        let give = Command::GiveAccess {
            who: "a:cat".into(),
            later: false,
        };
        assert_eq!(i.start(p.clone()), Step::Send("den".into(), Box::new(give)));
        assert_eq!(i.answer("band", "a:cat", None), None);
        assert_eq!(i.answer("den", "a:bob", None), None);
        let invite = Command::Invite {
            who: "a:cat".into(),
            room: "den".into(),
        };
        assert_eq!(
            i.answer("den", "a:cat", None),
            Some(Step::Send("band".into(), Box::new(invite)))
        );
        assert_eq!(i.answer("den", "a:cat", None), None);
        assert_eq!(
            i.answer("band", "a:cat", None),
            Some(Step::Done("Cat is invited to The Den.".into()))
        );
        assert_eq!(i.answer("band", "a:cat", None), None);
        // refused: nobody is told of a room they can't get into
        i.start(p);
        assert_eq!(i.answer("den", "a:cat", Some("No.")), Some(Step::Failed("No.".into())));
        assert_eq!(i.answer("den", "a:cat", None), None);
    }

    #[test]
    fn someone_away_gets_one_that_waits_and_invisible_looks_the_same() {
        let mut near = rooms();
        let mut add = |i: usize, name: &str, who: &str| {
            near[i].people.push(NearPerson {
                name: name.into(),
                who: Some(who.into()),
                away: true,
            });
        };
        add(0, "Dot", "a:dot");
        add(0, "Cat", "a:cat"); // here before, and online in band
        let p = parse("dot band", &near, Some("den")).unwrap();
        assert_eq!((p.who.as_str(), p.via.as_deref()), ("a:dot", None));
        let titles: Vec<String> = rooms_for(Some("a:dot"), &near).into_iter().map(|r| r.0).collect();
        assert_eq!(
            titles,
            ["band", "attic"],
            "not where they're listed, nor where you can't"
        );
        let live = parse("cat attic", &near, Some("den")).unwrap();
        assert_eq!(live.via.as_deref(), Some("band"), "told live wherever they're online");
        let mut i = Inviter::default();
        let ask = Command::GiveAccess {
            who: "a:dot".into(),
            later: true,
        };
        assert_eq!(i.start(p), Step::Send("band".into(), Box::new(ask)));
        let done = "Dot is invited to Band. They'll see it when they're back.";
        assert_eq!(i.answer("band", "a:dot", None), Some(Step::Done(done.into())));
        assert_eq!(i.answer("band", "a:dot", None), None);
    }
}

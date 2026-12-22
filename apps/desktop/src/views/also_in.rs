//! "Also in: ..." on the person card (#550): the other saved rooms where this account is right now, merged on this
//! device from the background rooms' rosters. Nothing is asked of any server, and no room learns of another.
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, rgb,
};
use pf_core::{PeopleVm, PersonVm, is_ours};
use pf_proto::{Presence, Voice};

use super::Shell;
use crate::palette::pal;
use crate::rooms::room_url;
use crate::widgets::button::quiet;

/// The sessions of `others` where the person of `here`'s card is too, and whether in voice there. Accounts only, and
/// only as our own room server says so (a hosted room can claim anyone is anyone; guests are never matched). A lite
/// connection (their app watching in the background) is not being there, and a room where they're invisible never shows.
fn also_in<'a>(
    person: &PersonVm,
    here: (&str, &PeopleVm),
    others: &'a [(String, PeopleVm)],
    server: &str,
) -> Vec<(&'a str, bool)> {
    // a roster that is this room's own, and ours to believe
    let trusted = |session: &str, people: &PeopleVm| {
        let url = room_url(server, session);
        people.room.as_ref() == Some(&url) && is_ours(&url.0, server)
    };
    let invisible = |p: &PersonVm| p.presence == Some(Presence::Invisible);
    let Some(who) = person.who.as_deref().filter(|w| w.starts_with("a:")) else {
        return Vec::new();
    };
    // a lite one here reads as invisible (we can't tell); where they are, their own status decides
    if person.is_me || !person.lite && invisible(person) || !trusted(here.0, here.1) {
        return Vec::new();
    }
    (others.iter())
        .filter(|(session, people)| session != here.0 && trusted(session, people))
        .filter_map(|(session, people)| {
            let p = (people.members.iter()).find(|p| p.who.as_deref() == Some(who))?;
            (!p.lite && !p.ghost && !invisible(p)).then(|| (session.as_str(), p.voice != Voice::Out))
        })
        .collect()
}

impl Shell {
    /// The card's line of rooms; a click opens one, as the rail does.
    pub(super) fn render_also_in(&self, person: &PersonVm, cx: &mut Context<Self>) -> Option<AnyElement> {
        let here = self.current.as_deref().map(crate::rooms::room_id)?;
        let others = self.lite_people();
        let rooms: Vec<AnyElement> = also_in(person, (&here, &self.people), &others, &self.server)
            .into_iter()
            .filter_map(|(session, voice)| Some((self.saved.find(session)?.address.clone(), voice)))
            .enumerate()
            .map(|(i, (address, voice))| {
                let title = self.saved.title_at(&address);
                let label = if voice { format!("{title} (in voice)") } else { title };
                quiet(("also-in", i), label)
                    .on_click(cx.listener(move |s, _, _, cx| s.switch_to(&address, cx)))
                    .into_any_element()
            })
            .collect();
        (!rooms.is_empty()).then(|| {
            div()
                .id("also-in")
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(div().text_color(rgb(pal().muted)).child("Also in:"))
                .children(rooms)
                .into_any_element()
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use pf_core::{PeopleVm, PersonVm};
    use pf_proto::{MemberId, Presence, Voice};

    use super::also_in;
    use crate::rooms::room_url;

    const OURS: &str = "wss://ping.example";

    fn person(who: &str) -> PersonVm {
        PersonVm {
            id: MemberId(2),
            name: "bob".into(),
            is_me: false,
            admin: false,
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
            ears: pf_core::Ears::default(),
            devices: Vec::new(),
            who: Some(who.into()),
            lite: false,
        }
    }

    fn roster(session: &str, p: PersonVm) -> PeopleVm {
        PeopleVm {
            room: Some(room_url(OURS, session)),
            members: vec![p],
            ..PeopleVm::default()
        }
    }

    fn names(card: &PersonVm, here: &str, others: &[(&str, PeopleVm)]) -> Vec<(String, bool)> {
        let others: Vec<_> = others.iter().map(|(s, p)| ((*s).to_owned(), p.clone())).collect();
        also_in(card, (here, &roster(here, card.clone())), &others, OURS)
            .into_iter()
            .map(|(s, v)| (s.to_owned(), v))
            .collect()
    }

    #[test]
    fn an_account_shows_where_it_is_now_and_goes_when_it_leaves() {
        let bob = person("a:bob");
        let in_voice = PersonVm {
            voice: Voice::In("general".into()),
            ..bob.clone()
        };
        let rooms = [
            ("band", roster("band", in_voice)),
            ("jams", roster("jams", bob.clone())),
            ("other", roster("other", person("a:cat"))),
        ];
        assert_eq!(
            names(&bob, "a", &rooms),
            [("band".into(), true), ("jams".into(), false)]
        );
        // they left band while the card is open: the next roster has it no more
        let left = [(
            "band",
            PeopleVm {
                members: Vec::new(),
                ..rooms[0].1.clone()
            },
        )];
        assert_eq!(names(&bob, "a", &left), []);
    }

    #[test]
    fn guests_hosts_lite_invisible_and_stale_rosters_give_nothing_away() {
        let bob = person("a:bob");
        let there = |p: PersonVm| [("band", roster("band", p))];
        assert_eq!(
            names(&person("g:1"), "a", &there(person("g:1"))),
            [],
            "guests are never matched"
        );
        assert_eq!(
            names(&bob, "10.0.0.9:7777", &there(bob.clone())),
            [],
            "a card in a hosted room"
        );
        let host = [("10.0.0.9:7777", roster("10.0.0.9:7777", bob.clone()))];
        assert_eq!(names(&bob, "a", &host), [], "a host claiming they're there");
        let hidden = PersonVm {
            presence: Some(Presence::Invisible),
            ..bob.clone()
        };
        assert_eq!(names(&bob, "a", &there(hidden.clone())), [], "invisible there");
        assert_eq!(names(&hidden, "a", &there(bob.clone())), [], "invisible here");
        // only their app is in this room (read as Offline): where they are still shows
        let away = PersonVm {
            lite: true,
            ..hidden.clone()
        };
        assert_eq!(names(&away, "a", &there(bob.clone())).len(), 1);
        let lite = PersonVm {
            lite: true,
            ..bob.clone()
        };
        assert_eq!(names(&bob, "a", &there(lite)), [], "only their app is there");
        let ghost = PersonVm {
            ghost: true,
            ..bob.clone()
        };
        assert_eq!(names(&bob, "a", &there(ghost)), []);
        let last = [("band", roster("jams", bob.clone()))];
        assert_eq!(names(&bob, "a", &last), [], "another room's roster");
        assert_eq!(
            names(
                &PersonVm {
                    is_me: true,
                    ..bob.clone()
                },
                "a",
                &there(bob)
            ),
            []
        );
    }
}

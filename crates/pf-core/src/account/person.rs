//! One account is one person (chat.md, #560): an account signed in on several devices is one row in the member list.

use pf_proto::{Member, Presence, Voice};

use crate::PersonVm;

/// The roster's rows, one per account (`who` starting `a:`; a guest stays a row per device), as today's `peopleOf`: the
/// device that's us, else the first to join; in voice, admin or active if any device is; Invisible if any is, and no
/// presence (active) if any has none. `devices` lists their labels ("Mac app", "Windows browser") for the hover.
pub(crate) fn one_per_person(rows: Vec<PersonVm>, raw: &[&Member]) -> Vec<PersonVm> {
    let account = |p: &PersonVm| {
        raw.iter()
            .find(|m| m.id == p.id)
            .and_then(|m| m.who.clone())
            .filter(|w| w.starts_with("a:"))
    };
    let device = |p: &PersonVm| raw.iter().find(|m| m.id == p.id).and_then(|m| m.device.clone());
    let mut groups: Vec<(Option<String>, Vec<PersonVm>)> = Vec::new();
    for p in rows {
        let who = account(&p);
        match groups.iter_mut().find(|(w, _)| who.is_some() && *w == who) {
            Some((_, g)) => g.push(p),
            None => groups.push((who, vec![p])),
        }
    }
    groups
        .into_iter()
        .filter_map(|(_, g)| {
            let mut m = g.iter().find(|p| p.is_me).or(g.first()).cloned()?;
            if let Some(p) = g.iter().find(|p| p.voice != Voice::Out) {
                m.voice = p.voice.clone();
            }
            m.admin = g.iter().any(|p| p.admin);
            m.lite = g.iter().all(|p| p.lite);
            if g.iter().any(|p| p.presence == Some(Presence::Invisible)) {
                m.presence = Some(Presence::Invisible);
            } else if g.iter().any(|p| !p.lite && p.presence.is_none()) {
                m.presence = None;
            }
            m.devices = g.iter().filter_map(device).filter(|d| !d.is_empty()).collect();
            // only watching in the background (#542): that connection carries no status, so someone invisible would look
            // online through it. Not here, then, and listed as anyone who isn't
            if m.lite {
                m.presence = Some(Presence::Invisible);
            }
            Some(m)
        })
        .collect()
}

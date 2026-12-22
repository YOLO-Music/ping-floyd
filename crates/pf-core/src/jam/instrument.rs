//! A track's VST3 instrument (#1387): what the song says of it, and which scanned plug-in that is. The song names it
//! for everyone; its state stays with the track's rack on each computer.

use serde_json::{Value, json};

use crate::Plugin;

/// What a scanned plug-in's uid has before its class id.
const UID: &str = "VST3-";
/// A VST3 class id's length in hex digits. Today's app wrote its own id there instead, up to 8 digits.
const CLASS: usize = 32;

/// `p` as a track's sound; `None` for an effect.
#[must_use]
pub fn sound_of(p: &Plugin) -> Option<Value> {
    let cid = p.uid.strip_prefix(UID).filter(|_| p.instrument)?;
    Some(json!({ "kind": "plugin", "name": p.name, "vendor": p.vendor, "cid": cid }))
}

/// The scanned instrument a track's `sound` names, by its class id as a PC or a Mac writes it. A sound with today's
/// app's id goes by name and maker, both said and only one plug-in's. `None`: it isn't here, and nothing is guessed.
#[must_use]
pub fn find<'a>(plugins: &'a [Plugin], sound: &Value) -> Option<&'a Plugin> {
    let text = |k: &str| sound.get(k).and_then(Value::as_str).unwrap_or("").trim();
    if text("kind") != "plugin" {
        return None;
    }
    let uid = format!("{UID}{}", text("cid"));
    let mut all = plugins.iter().filter(|p| p.instrument);
    let mut ids = all.clone();
    let by_id = ids.find(|p| {
        std::iter::once(&p.uid)
            .chain(&p.aliases)
            .any(|u| u.eq_ignore_ascii_case(&uid))
    });
    if by_id.is_some() || text("cid").len() == CLASS {
        return by_id;
    }
    let (name, vendor) = (text("name").to_lowercase(), text("vendor").to_lowercase());
    if name.is_empty() || vendor.is_empty() {
        return None;
    }
    let same = |p: &&Plugin| p.name.trim().to_lowercase() == name && p.vendor.trim().to_lowercase() == vendor;
    let one = all.find(same)?;
    (!all.any(|p| same(&p))).then_some(one)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PC: &str = "0123456789ABCDEF0123456789ABCDEF";
    const MAC: &str = "67452301AB89EFCD0123456789ABCDEF";

    fn plugin(id: &str, name: &str, vendor: &str, instrument: bool) -> Plugin {
        Plugin {
            uid: format!("VST3-{id}"),
            name: name.into(),
            vendor: vendor.into(),
            aliases: Vec::new(),
            instrument,
        }
    }

    #[test]
    fn a_new_tracks_sound_finds_its_plug_in_again_on_a_pc_and_a_mac() {
        let mut p = plugin(PC, "Glass", "Acme", true);
        p.aliases = vec![format!("VST3-{MAC}")];
        let sound = sound_of(&p).unwrap();
        assert_eq!(
            sound,
            json!({ "kind": "plugin", "name": "Glass", "vendor": "Acme", "cid": PC })
        );
        let all = [plugin("0A", "Fuzz", "Acme", false), p];
        assert_eq!(find(&all, &sound), Some(&all[1]));
        let from_a_mac = json!({ "kind": "plugin", "name": "Glass", "vendor": "Acme", "cid": MAC.to_lowercase() });
        assert_eq!(find(&all, &from_a_mac), Some(&all[1]));
        assert_eq!(sound_of(&all[0]), None, "an effect is no track's sound");
    }

    #[test]
    fn an_old_songs_instrument_goes_by_name_and_maker_and_is_never_guessed() {
        let old =
            |name: &str, vendor: &str| json!({ "kind": "plugin", "name": name, "vendor": vendor, "cid": "5a17c0de" });
        let all = [
            plugin(PC, "Glass", "Acme", true),
            plugin("0B", "Fuzz", "Acme", false),
            plugin("0C", "Twin", "Acme", true),
            plugin("0D", "Twin", "Acme", true),
        ];
        assert_eq!(find(&all, &old("glass ", "ACME")), Some(&all[0]));
        assert_eq!(find(&all, &old("Glass", "")), None, "no maker: it could be anyone's");
        assert_eq!(find(&all, &old("Glass", "Other")), None);
        assert_eq!(find(&all, &old("Fuzz", "Acme")), None, "an effect");
        assert_eq!(find(&all, &old("Twin", "Acme")), None, "two of them");
        let mut new = old("Glass", "Acme");
        new["cid"] = json!("F".repeat(32));
        assert_eq!(find(&all, &new), None, "a class id that isn't here is another plug-in");
        assert_eq!(find(&all, &json!({ "kind": "keys" })), None);
    }
}

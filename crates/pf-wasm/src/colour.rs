//! A person's colour for the page, by pf-core's rule (`band_of`): no copy of it in JavaScript.

use pf_core::people::band_of;
use pf_proto::Profile;

/// `#rrggbb`: the name colour they chose (its key), else their name's.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen(js_name = colorOf))]
pub fn color_of(name: &str, key: Option<String>) -> String {
    let profile = Profile {
        color: key,
        font: None,
        about: None,
    };
    format!("#{:06x}", band_of(name, Some(&profile)))
}

#[cfg(test)]
mod tests {
    use super::color_of;

    #[test]
    fn chosen_colour_else_the_names() {
        assert_eq!(color_of("bob", Some("red".into())), "#ff7b7b");
        assert_eq!(color_of("Robert Plant the long-named 🎸", None), "#ed4245");
        assert_eq!(color_of("bob", Some("nope".into())), color_of("bob", None));
    }
}

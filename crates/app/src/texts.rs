//! What the host itself says to the user, in the language of the platform. The strings are those of
//! the launcher: English built in from `crates/front/locales/en.toml`, another language read from
//! its file among the assets of the launcher, `<frontend_assets_root>/laplace/locales/<lang>.toml` —
//! so a language the launcher has is one the host has too. A text the language has not is English.

use std::fs;
use std::path::Path;

use laplace_domain::lapp::name::ReservedLappName;

use crate::lang::is_valid_lang;

const ENGLISH: &str = include_str!("../../front/locales/en.toml");

const FALLBACK_LANG: &str = "en";

/// The text `key` in `lang`, with every `%{name}` of `args` replaced by its value.
pub fn text(assets_root: &Path, lang: &str, key: &str, args: &[(&str, &str)]) -> String {
    let of_lang = (lang != FALLBACK_LANG && is_valid_lang(lang))
        .then(|| {
            let path = assets_root
                .join(ReservedLappName::LAUNCHER)
                .join("locales")
                .join(format!("{lang}.toml"));
            find(&fs::read_to_string(path).ok()?, key)
        })
        .flatten();
    let text = of_lang.or_else(|| find(ENGLISH, key)).unwrap_or_else(|| key.to_owned());

    args.iter()
        .fold(text, |text, (name, value)| text.replace(&format!("%{{{name}}}"), value))
}

fn find(locale: &str, key: &str) -> Option<String> {
    locale
        .parse::<toml::Table>()
        .ok()?
        .get(key)?
        .as_str()
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::{env, process};

    use super::*;

    #[test]
    fn text_is_of_the_language_or_english() {
        let root = env::temp_dir().join(format!("laplace-texts-{}", process::id()));
        let locales = root.join("laplace/locales");
        fs::create_dir_all(&locales).unwrap();
        fs::write(locales.join("xx.toml"), "\"links.confirm_message\" = \"%{name} ?\"\n").unwrap();

        let english = text(&root, "en", "links.confirm_message", &[("name", "Echo")]);
        assert!(english.contains("Echo") && !english.contains("%{"), "{english}");
        assert_eq!(
            text(&root, "xx", "links.confirm_message", &[("name", "Echo")]),
            "Echo ?"
        );
        // The language has no such text, or there is no such language: English.
        let open = text(&root, "en", "links.open", &[]);
        assert!(!open.is_empty() && open != "links.open");
        assert_eq!(text(&root, "xx", "links.open", &[]), open);
        assert_eq!(text(&root, "yy", "links.open", &[]), open);
        assert_eq!(text(&root, "../xx", "links.open", &[]), open);
        assert_eq!(text(&root, "en", "no.such.text", &[]), "no.such.text");

        fs::remove_dir_all(&root).ok();
    }
}

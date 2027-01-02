//! What the host itself says to the user, in the language of the platform. The strings are those of
//! the launcher, and `t!` gives them as it does there: English is built in from
//! `crates/front/locales/en.toml`, the other languages are read from the files of the launcher among
//! the frontend assets, `<frontend_assets_root>/laplace/locales/` — so a language the launcher has
//! is one the host has too, without a rebuild. They are loaded once, at the start: a language added
//! while the platform runs is there after a restart. A text a language lacks is English.
//!
//! The language is given to `t!` with every text (`locale = …`, [`crate::lang::Lang`]): the host
//! keeps no current one of `rust-i18n`.

use std::borrow::Cow;
use std::path::Path;
use std::sync::OnceLock;

use laplace_domain::lapp::name::ReservedLappName;
use laplace_settings::locale;
use rust_i18n::SimpleBackend;

use crate::lang::is_valid_lang;

/// Set once, at the start, and only read afterwards: a text is given without a lock.
static LOCALES: OnceLock<SimpleBackend> = OnceLock::new();

/// The loaded languages for `t!`, ahead of the built-in English.
#[derive(Default)]
pub struct LoadedLocales;

impl rust_i18n::Backend for LoadedLocales {
    fn available_locales(&self) -> Vec<Cow<'_, str>> {
        LOCALES.get().map(|it| it.available_locales()).unwrap_or_default()
    }

    fn translate(&self, locale: &str, key: &str) -> Option<Cow<'_, str>> {
        LOCALES.get()?.translate(locale, key)
    }

    fn messages_for_locale(&self, locale: &str) -> Option<Vec<(Cow<'_, str>, Cow<'_, str>)>> {
        LOCALES.get()?.messages_for_locale(locale)
    }
}

/// Loads the languages of the launcher in `assets_root`: once, at the start of the platform. A
/// language added or changed while the platform runs is there after a restart. A language that
/// fails is left out, with a warning.
pub fn load(assets_root: &Path) {
    let dir = assets_root.join(ReservedLappName::LAUNCHER).join("locales");
    let read = |name: &str| {
        let path = dir.join(name);
        std::fs::read_to_string(&path).map_err(|err| format!("'{}': {err}", path.display()))
    };

    let langs = match read(locale::INDEX_FILE).and_then(|index| locale::langs(&index)) {
        Ok(langs) => langs,
        Err(err) => {
            log::warn!("The host has no languages besides English: {err}");
            Vec::new()
        },
    };

    let mut backend = SimpleBackend::new();
    for lang in langs {
        if !is_valid_lang(&lang) {
            log::warn!("'{lang}' is not a language: left out");
            continue;
        }
        match read(&locale::file_name(&lang)).and_then(|content| locale::parse(&content)) {
            Ok(messages) => backend.add_translations(
                lang.into(),
                messages
                    .into_iter()
                    .map(|(key, text)| (key.into(), text.into()))
                    .collect(),
            ),
            Err(err) => log::warn!("The language '{lang}' is left out: {err}"),
        }
    }
    if LOCALES.set(backend).is_err() {
        log::warn!("The languages of the host are already loaded");
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use rust_i18n::t;

    use super::*;

    #[test]
    fn text_is_of_the_loaded_language_or_english() {
        let root = std::env::temp_dir().join(format!("laplace-i18n-{}", std::process::id()));
        let locales = root.join("laplace/locales");
        fs::create_dir_all(&locales).unwrap();
        fs::write(locales.join("index.toml"), "langs = [\"xx\", \"../yy\", \"zz\"]\n").unwrap();
        fs::write(
            locales.join("xx.toml"),
            "\"links.confirm_message\" = \"%{name} ?\"\n[links]\nopen = \"!\"\n",
        )
        .unwrap();

        // Before the languages are loaded, and for a language there is not: English.
        let english = t!("links.confirm_message", locale = "en", name = "Echo");
        assert!(english.contains("Echo") && !english.contains("%{"), "{english}");
        assert_eq!(t!("links.confirm_message", locale = "zz", name = "Echo"), english);

        load(&root);
        assert_eq!(t!("links.confirm_message", locale = "xx", name = "Echo"), "Echo ?");
        assert_eq!(t!("links.open", locale = "xx"), "!");
        // A text the language lacks, a language whose file is not there: English.
        let cancel = t!("links.cancel", locale = "en");
        assert!(!cancel.is_empty() && cancel != "links.cancel");
        assert_eq!(t!("links.cancel", locale = "xx"), cancel);
        assert_eq!(t!("links.cancel", locale = "zz"), cancel);
        assert_eq!(t!("links.confirm_message", locale = "en", name = "Echo"), english);

        // Loaded once: what the files say later is for the next start.
        fs::write(locales.join("xx.toml"), "\"links.open\" = \"!!\"\n").unwrap();
        load(&root);
        assert_eq!(t!("links.open", locale = "xx"), "!");

        fs::remove_dir_all(&root).ok();
    }

    /// The host has no file of its own: a key that is not in the English of the launcher would be
    /// shown as it is.
    #[test]
    fn every_key_of_the_code_is_in_english() {
        fn sources(dir: &Path, files: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sources(&path, files);
                } else {
                    files.push(path);
                }
            }
        }

        let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let english = fs::read_to_string(crate_dir.join("../front/locales/en.toml")).unwrap();
        let keys = locale::parse(&english).unwrap();
        let mut files = Vec::new();
        sources(&crate_dir.join("src"), &mut files);

        let mut used_keys = 0;
        for path in files {
            let code = fs::read_to_string(&path).unwrap();
            for (at, _) in code.match_indices(concat!("t!", "(\"")) {
                // `t!`, not the end of another macro such as `format!`.
                if code[..at].ends_with(|ch: char| ch.is_alphanumeric() || ch == '_') {
                    continue;
                }
                let used = &code[at + 4..];
                let key = &used[..used.find('"').unwrap()];
                assert!(keys.contains_key(key), "{}: '{key}' is not in English", path.display());
                used_keys += 1;
            }
        }
        assert!(used_keys > 0);
    }
}

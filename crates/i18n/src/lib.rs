//! The languages of the platform besides the English built into a binary: `<lang>.toml` with the
//! strings of a language, listed in `index.toml` next to them. They are loaded at run time, so a new
//! language needs no rebuild: its file and its line in the index are enough.
//!
//! The launcher and the host read them the same way and give them to `t!` of `rust-i18n` through
//! the same backend, [`LoadedLocales`]; each only gets the files its own way — the launcher fetches
//! them, the host reads them from the disk — and hands them to [`install`]. The languages are
//! installed once and only read afterwards, so a text is given without a lock; a language added
//! later is there after a restart. A key a language lacks falls back to English.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

use rust_i18n::SimpleBackend;
use thiserror::Error;

static LOCALES: OnceLock<SimpleBackend> = OnceLock::new();

/// The installed languages for `t!`, ahead of the built-in ones: the `backend` of `i18n!`.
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

/// The languages are installed already: they are installed once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("The languages are already installed")]
pub struct AlreadyInstalled;

/// Installs the languages of `files`, each a language and the content of its file, for
/// [`LoadedLocales`]. A language whose file is not one is left out, with a warning.
pub fn install(files: impl IntoIterator<Item = (String, String)>) -> Result<(), AlreadyInstalled> {
    let mut backend = SimpleBackend::new();
    for (lang, content) in files {
        match parse(&content) {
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
    LOCALES.set(backend).map_err(|_| AlreadyInstalled)
}

/// The name of the file that lists the languages.
pub const INDEX_FILE: &str = "index.toml";

/// The name of the file with the strings of `lang`.
pub fn file_name(lang: &str) -> String {
    format!("{lang}.toml")
}

/// The strings of a language file: nested tables give dotted keys, `a.b` for `[a] b = …`.
pub fn parse(content: &str) -> Result<HashMap<String, String>, String> {
    fn flatten(table: &toml::Table, prefix: &str, messages: &mut HashMap<String, String>) {
        for (key, value) in table {
            let key = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            match value {
                toml::Value::String(text) => {
                    messages.insert(key, text.clone());
                },
                toml::Value::Table(table) => flatten(table, &key, messages),
                _ => {},
            }
        }
    }

    let table: toml::Table = content.parse().map_err(|err| format!("{err}"))?;
    let mut messages = HashMap::new();
    flatten(&table, "", &mut messages);
    Ok(messages)
}

/// The languages the index `content` lists.
pub fn langs(content: &str) -> Result<Vec<String>, String> {
    content
        .parse::<toml::Table>()
        .map_err(|err| format!("Invalid index of the languages: {err}"))?
        .get("langs")
        .and_then(toml::Value::as_array)
        .map(|langs| {
            langs
                .iter()
                .filter_map(|lang| lang.as_str().map(str::to_owned))
                .collect()
        })
        .ok_or_else(|| "Empty language list".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_under_dotted_keys_flat_or_nested() {
        let messages = parse("\"a.b\" = \"flat\"\nnumber = 1\n[c]\nd = \"nested\"\n[c.e]\nf = \"deep\"\n").unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages["a.b"], "flat");
        assert_eq!(messages["c.d"], "nested");
        assert_eq!(messages["c.e.f"], "deep");
        assert!(parse("not toml").is_err());
    }

    #[test]
    fn index_lists_the_languages() {
        assert_eq!(langs("langs = [\"ru\", \"de\"]\n").unwrap(), ["ru", "de"]);
        assert!(langs("other = 1\n").is_err());
        assert!(langs("langs = [").is_err());
        assert_eq!(file_name("ru"), "ru.toml");
    }

    #[test]
    fn languages_are_installed_once_and_a_bad_file_is_left_out() {
        use rust_i18n::Backend as _;

        assert_eq!(LoadedLocales.translate("xx", "a.b"), None);
        assert!(LoadedLocales.available_locales().is_empty());

        let files = [
            ("xx".to_owned(), "[a]\nb = \"text\"\n".to_owned()),
            ("yy".to_owned(), "not toml".to_owned()),
        ];
        assert_eq!(install(files), Ok(()));
        assert_eq!(LoadedLocales.translate("xx", "a.b").as_deref(), Some("text"));
        assert_eq!(LoadedLocales.translate("xx", "a.c"), None);
        assert_eq!(LoadedLocales.translate("yy", "a.b"), None);
        assert_eq!(LoadedLocales.available_locales(), ["xx"]);

        // Once: what comes later is not taken.
        let later = [("xx".to_owned(), "[a]\nb = \"other\"\n".to_owned())];
        assert_eq!(install(later), Err(AlreadyInstalled));
        assert_eq!(LoadedLocales.translate("xx", "a.b").as_deref(), Some("text"));
    }
}

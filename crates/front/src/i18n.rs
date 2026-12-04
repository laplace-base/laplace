//! The languages of the launcher besides its built-in English: TOML files of its frontend assets,
//! `locales/<lang>.toml`, listed in `locales/index.toml`. They are loaded at run time, so a new
//! language needs no rebuild: its file and its line in the index are enough. A key a file lacks
//! falls back to English.

use std::borrow::Cow;
use std::collections::HashMap;

use const_format::concatcp;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

/// Where the files are, in the frontend assets of the launcher.
const LOCALES_URL: &str = "/laplace/locales";

type Messages = HashMap<String, String>;

/// The loaded languages for `t!`, ahead of the built-in ones. The strings are handed out as copies:
/// a reference cannot outlive the lock.
#[derive(Default)]
pub struct LoadedLocales(HashMap<String, Messages>);

impl rust_i18n::Backend for LoadedLocales {
    fn available_locales(&self) -> Vec<Cow<'_, str>> {
        self.0.keys().map(|key| Cow::Borrowed(key.as_str())).collect()
    }

    fn translate(&self, locale: &str, key: &str) -> Option<Cow<'_, str>> {
        self.0.get(locale)?.get(key).map(|val| Cow::Borrowed(val.as_str()))
    }

    fn messages_for_locale(&self, locale: &str) -> Option<Vec<(Cow<'_, str>, Cow<'_, str>)>> {
        let messages = self.0.get(locale)?;

        Some(
            messages
                .iter()
                .map(|(key, text)| (Cow::Borrowed(key.as_str()), Cow::Borrowed(text.as_str())))
                .collect(),
        )
    }
}

/// The strings of a language file: nested tables give dotted keys, `a.b` for `[a] b = …`.
pub fn parse(content: &str) -> Result<Messages, String> {
    fn flatten(table: &toml::Table, prefix: &str, messages: &mut Messages) {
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
    let mut messages = Messages::new();
    flatten(&table, "", &mut messages);
    Ok(messages)
}

/// Loads every language of the index; one that fails is left out, with a warning.
pub async fn load() -> Result<LoadedLocales, String> {
    let index = fetch_text(concatcp!(LOCALES_URL, "/index.toml"))
        .await
        .map_err(|err| format!("No languages besides English: {err}"))?;
    let langs: Vec<String> = index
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
        .ok_or_else(|| "Empty language list".to_string())?;

    let mut locales = LoadedLocales::default();
    for lang in langs {
        let messages = fetch_text(&format!("{LOCALES_URL}/{lang}.toml"))
            .await
            .and_then(|content| parse(&content))
            .map_err(|err| format!("The language '{lang}' is left out: {err}"))?;

        locales.0.insert(lang, messages);
    }

    Ok(locales)
}

async fn fetch_text(url: &str) -> Result<String, String> {
    let window = web_sys::window().ok_or("no window")?;
    let response: web_sys::Response = JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(|err| format!("{url}: {err:?}"))?
        .dyn_into()
        .map_err(|_| format!("{url}: not a response"))?;

    if !response.ok() {
        return Err(format!("{url}: {}", response.status()));
    }

    let text = JsFuture::from(response.text().map_err(|err| format!("{url}: {err:?}"))?)
        .await
        .map_err(|err| format!("{url}: {err:?}"))?;
    text.as_string().ok_or_else(|| format!("{url}: not text"))
}

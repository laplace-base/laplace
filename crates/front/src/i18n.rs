//! The languages of the launcher besides its built-in English: TOML files of its frontend assets,
//! `locales/<lang>.toml`, listed in `locales/index.toml`. They are loaded at run time, so a new
//! language needs no rebuild: its file and its line in the index are enough. A key a file lacks
//! falls back to English.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

use const_format::concatcp;
use rust_i18n::SimpleBackend;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

/// Where the files are, in the frontend assets of the launcher.
const LOCALES_URL: &str = "/locales";

type Messages = HashMap<Cow<'static, str>, Cow<'static, str>>;

static LOCALES: OnceLock<SimpleBackend> = OnceLock::new();

/// The loaded languages for `t!`, ahead of the built-in ones. The strings are handed out as copies:
/// a reference cannot outlive the lock.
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
                    messages.insert(key.into(), text.clone().into());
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
pub async fn load() -> Result<(), String> {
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

    let mut backend = SimpleBackend::new();
    for lang in langs {
        let messages = fetch_text(&format!("{LOCALES_URL}/{lang}.toml"))
            .await
            .and_then(|content| parse(&content))
            .map_err(|err| format!("The language '{lang}' is left out: {err}"))?;

        backend.add_translations(lang.into(), messages);
    }

    LOCALES
        .set(backend)
        .map_err(|_| "The locales backend already loaded".into())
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

//! The languages of the launcher besides its built-in English: TOML files of its frontend assets,
//! `locales/<lang>.toml`, listed in `locales/index.toml`. They are loaded at run time, so a new
//! language needs no rebuild: its file and its line in the index are enough. A key a file lacks
//! falls back to English. The files are read and given to `t!` by `laplace-i18n`, as in the host;
//! here they are only fetched.

use const_format::concatcp;
use laplace_i18n::{INDEX_FILE, file_name, install, langs};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

/// Where the files are, in the frontend assets of the launcher.
const LOCALES_URL: &str = "/locales";

/// Loads every language of the index; one that fails is left out, with a warning.
pub async fn load() -> Result<(), String> {
    let index = fetch_text(concatcp!(LOCALES_URL, "/", INDEX_FILE))
        .await
        .map_err(|err| format!("No languages besides English: {err}"))?;

    let mut files = Vec::new();
    for lang in langs(&index)? {
        match fetch_text(&format!("{LOCALES_URL}/{}", file_name(&lang))).await {
            Ok(content) => files.push((lang, content)),
            Err(err) => log::warn!("The language '{lang}' is left out: {err}"),
        }
    }
    install(files).map_err(|err| err.to_string())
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

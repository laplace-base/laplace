//! The links of the lapp to external sites. The window of a lapp goes nowhere out of its frontend;
//! an `http(s)` address is opened in the browser of the system instead, by the host, if the
//! frontend has the `open_links` permission and the user agrees.
//!
//! A plain link works too where the platform lets the host see it (`target="_blank"`,
//! `window.open`, a navigation to an external site); this command works everywhere.

use serde::Serialize;

use crate::http::Error;
use crate::try_invoke;

#[derive(Serialize)]
struct OpenLinkArgs<'a> {
    url: &'a str,
}

/// Asks the host to open `url` in the browser of the system. `false` is the user saying no; an
/// error is the host refusing: no permission, not an `http(s)` address, the user being asked about
/// another link of the lapp.
pub async fn open(url: &str) -> Result<bool, Error> {
    let args = serde_wasm_bindgen::to_value(&OpenLinkArgs { url })?;
    let opened = try_invoke("open_link", args).await?;

    Ok(opened.as_bool().unwrap_or_default())
}

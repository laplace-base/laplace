//! The links of a lapp to external sites: opened in the browser of the system, never in a window of
//! the platform. The window of a lapp still goes nowhere out of its frontend and opens no windows;
//! an address it asks for — with the `open_link` command, or by a link that the window is denied
//! to follow — is handed here.
//!
//! A lapp opens links only with the `open_links` permission of its frontend, and only `http` and
//! `https` addresses. Even then the user is asked about every link, by a dialog of the host that
//! names the lapp and shows the address — unless the user has unset `application.confirm_links` of
//! the lapp. One question of a lapp at a time: what it asks meanwhile is refused, not queued. Links
//! that are opened without a question are not opened more often than once in [`MIN_INTERVAL`].

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use laplace_domain::lapp::name::LappName;
use tauri::{AppHandle, Manager as _, Url};
use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons};
use tauri_plugin_opener::OpenerExt as _;

use crate::lapps::LappError;
use crate::{State, assets, texts};

/// The longest address a lapp may ask to open.
pub const MAX_URL_LEN: usize = 2048;

/// How much of an address the question shows: the site is always there, the rest as far as it fits.
const SHOWN_URL_LEN: usize = 300;

/// The least time between two links of a lapp opened without a question.
pub const MIN_INTERVAL: Duration = Duration::from_secs(2);

/// Why an address is not opened, whatever the decisions of the user are.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("it is not an address")]
    Invalid,

    #[error("only 'http' and 'https' addresses are opened, not '{0}'")]
    Scheme(String),

    #[error("the address is longer than {MAX_URL_LEN} bytes")]
    TooLong,

    #[error("the address has a user name or a password in it")]
    Credentials,

    #[error("the user is being asked about another link of the lapp")]
    Busy,

    #[error("the lapp has opened a link less than {} seconds ago", MIN_INTERVAL.as_secs())]
    TooOften,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Lapp(#[from] LappError),

    #[error("The link is not opened: {0}")]
    Refused(#[from] Refusal),

    #[error("The browser is not opened: {0}")]
    Browser(String),
}

/// The address `url` as the browser is given it: parsed here, not the string of the lapp.
pub fn parse(url: &str) -> Result<Url, Refusal> {
    if url.len() > MAX_URL_LEN {
        return Err(Refusal::TooLong);
    }
    let url = Url::parse(url).map_err(|_| Refusal::Invalid)?;

    if !matches!(url.scheme(), "http" | "https") {
        return Err(Refusal::Scheme(url.scheme().to_owned()));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(Refusal::Invalid);
    }
    // `https://bank.org@evil.org/` reads as another site than it is.
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Refusal::Credentials);
    }
    Ok(url)
}

/// Whether `url`, which the window of the lapp `lapp_name` is denied, is a link to an external
/// site: an `http(s)` address out of the origin of the lapp — which is an `http(s)` one itself on
/// Windows and Android.
pub fn is_external(lapp_name: &str, url: &Url) -> bool {
    let own_host = format!("{}.localhost", assets::lapp_scheme(lapp_name));
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|host| host != own_host)
}

/// The address as the question shows it: whole, or cut so that the site is still there.
pub fn shown(url: &Url) -> String {
    let whole = url.as_str();
    if whole.chars().count() <= SHOWN_URL_LEN {
        return whole.to_owned();
    }
    let origin = url.origin().ascii_serialization();
    let rest: String = whole[origin.len()..]
        .chars()
        .take(SHOWN_URL_LEN.saturating_sub(origin.chars().count()))
        .collect();
    format!("{origin}{rest}…")
}

/// What the lapps are doing with their links.
#[derive(Debug, Default)]
pub struct Links {
    lapps: Mutex<HashMap<LappName, Opening>>,
}

#[derive(Debug, Default)]
struct Opening {
    /// A link of the lapp is on its way: the user is asked, or the browser is being opened.
    in_progress: bool,
    /// When the last link of the lapp was opened.
    opened: Option<Instant>,
}

impl Links {
    /// Takes a link of the lapp `lapp_name` at the moment `now`: the only one until [`Self::end`].
    /// `confirm` is whether the user is asked about it.
    pub fn begin(&self, lapp_name: LappName, confirm: bool, now: Instant) -> Result<(), Refusal> {
        let mut lapps = self.lapps.lock().unwrap_or_else(PoisonError::into_inner);
        let opening = lapps.entry(lapp_name).or_default();

        if opening.in_progress {
            return Err(Refusal::Busy);
        }

        if !confirm
            && opening
                .opened
                .is_some_and(|opened| now.saturating_duration_since(opened) < MIN_INTERVAL)
        {
            return Err(Refusal::TooOften);
        }

        opening.in_progress = true;
        Ok(())
    }

    /// The link of the lapp `lapp_name` is over: opened at the moment `opened`, or not at all.
    pub fn end(&self, lapp_name: LappName, opened: Option<Instant>) {
        let mut lapps = self.lapps.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(opening) = lapps.get_mut(&lapp_name) {
            opening.in_progress = false;
            if opened.is_some() {
                opening.opened = opened;
            }
        }
    }
}

/// Opens `url` in the browser of the system for the lapp `lapp_name`, if the lapp may and the user
/// agrees. `false` is the user saying no.
pub async fn open(app: &AppHandle, lapp_name: &str, url: &str) -> Result<bool, Error> {
    let state = app.state::<State>();
    let entry = state
        .lapps
        .get_entry(lapp_name)
        .ok_or_else(|| LappError::NotFound(lapp_name.to_owned()))?;
    let lapp = entry.lapp();
    // The address is checked for any lapp; the permission is what the lapp is told first.
    let confirm = lapp.check_open_links()?;
    let url = parse(url)?;

    state.links.begin(lapp.name(), confirm, Instant::now())?;
    let opened = if !confirm || ask(app, lapp.name(), &lapp.title(), &url).await {
        app.opener()
            .open_url(url.as_str(), None::<&str>)
            .map(|()| true)
            .map_err(|err| Error::Browser(err.to_string()))
    } else {
        Ok(false)
    };
    state
        .links
        .end(lapp.name(), matches!(opened, Ok(true)).then(Instant::now));

    if let Ok(true) = opened {
        log::info!("Lapp '{lapp_name}' has opened '{}' in the browser", shown(&url));
    }
    opened
}

/// [`open`] for a link the window of the lapp is denied to follow: nobody waits for the answer.
pub fn open_denied(app: &AppHandle, lapp_name: &str, url: &Url) {
    let app = app.clone();
    let lapp_name = lapp_name.to_owned();
    let url = url.clone();

    tauri::async_runtime::spawn(async move {
        match open(&app, &lapp_name, url.as_str()).await {
            Ok(true) => {},
            Ok(false) => log::debug!("The user has not let lapp '{lapp_name}' open a link"),
            Err(err) => log::warn!("Lapp '{lapp_name}' does not open '{}': {err}", shown(&url)),
        }
    });
}

/// Asks the user whether the lapp titled `title` opens `url`: a dialog of the host, over the window
/// of the lapp, which the lapp neither draws nor answers.
async fn ask(app: &AppHandle, lapp_name: LappName, title: &str, url: &Url) -> bool {
    let state = app.state::<State>();
    let lang = state.lang.get();
    let text = |key: &str, args: &[(&str, &str)]| texts::text(state.assets.root(), &lang, key, args);

    let message = format!(
        "{}\n\n{}",
        text("links.confirm_message", &[("name", title)]),
        shown(url)
    );
    let dialog = app
        .dialog()
        .message(message)
        .title(title)
        .buttons(MessageDialogButtons::OkCancelCustom(
            text("links.open", &[]),
            text("links.cancel", &[]),
        ));

    #[cfg(not(target_os = "android"))]
    let dialog = match app.get_webview_window(lapp_name.as_str()) {
        Some(window) => dialog.parent(&window),
        None => dialog,
    };

    let (answer, answered) = tokio::sync::oneshot::channel();
    dialog.show(move |agreed| {
        answer.send(agreed).ok();
    });
    answered.await.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_addresses_are_opened() {
        assert_eq!(
            parse("https://github.com/laplace-base/laplace?tab=readme#about")
                .unwrap()
                .as_str(),
            "https://github.com/laplace-base/laplace?tab=readme#about"
        );
        assert_eq!(parse("HTTP://Example.org").unwrap().as_str(), "http://example.org/");
        // A name that only looks like another one is shown as it is.
        assert_eq!(
            parse("https://аpple.com/").unwrap().host_str(),
            Some("xn--pple-43d.com")
        );

        for (url, scheme) in [
            ("file:///etc/passwd", "file"),
            ("javascript:alert(1)", "javascript"),
            ("data:text/html,<b>x</b>", "data"),
            ("intent://x#Intent;scheme=http;end", "intent"),
            ("lapp-echo://localhost/index.html", "lapp-echo"),
            ("tauri://localhost/", "tauri"),
            ("mailto:a@b.org", "mailto"),
        ] {
            assert_eq!(parse(url), Err(Refusal::Scheme(scheme.into())), "{url}");
        }
        for url in ["", "github.com", "/index.html", "https://"] {
            assert_eq!(parse(url), Err(Refusal::Invalid), "{url}");
        }
        assert_eq!(parse("https://bank.org@evil.org/"), Err(Refusal::Credentials));
        assert_eq!(parse("https://user:secret@site.org/"), Err(Refusal::Credentials));

        let long = format!("https://site.org/{}", "a".repeat(MAX_URL_LEN));
        assert_eq!(parse(&long), Err(Refusal::TooLong));
        let fits = format!("https://site.org/{}", "a".repeat(MAX_URL_LEN - 17));
        assert!(parse(&fits).is_ok());
    }

    #[test]
    fn external_is_an_http_address_out_of_the_origin_of_the_lapp() {
        let external = |url: &str| is_external("echo", &Url::parse(url).unwrap());

        assert!(external("https://github.com/"));
        assert!(external("http://localhost:8080/"));
        assert!(external("https://lapp-todo.localhost/index.html"));
        // The own origin, in the form of Windows and Android, and what is no site at all.
        assert!(!external("http://lapp-echo.localhost/vendor/x.js"));
        assert!(!external("https://lapp-echo.localhost/"));
        assert!(!external("lapp-todo://localhost/index.html"));
        assert!(!external("about:blank"));
        assert!(!external("file:///etc/passwd"));
    }

    #[test]
    fn shown_address_always_has_its_site() {
        let short = parse("https://site.org/path?query=1").unwrap();
        assert_eq!(shown(&short), "https://site.org/path?query=1");

        let long = parse(&format!("https://site.org/{}", "я".repeat(1000))).unwrap();
        let shown = shown(&long);
        assert!(
            shown.starts_with("https://site.org/") && shown.ends_with('…'),
            "{shown}"
        );
        assert_eq!(shown.chars().count(), SHOWN_URL_LEN + 1);
    }

    #[test]
    fn one_link_of_a_lapp_at_a_time_and_not_too_often_without_a_question() {
        let links = Links::default();
        let start = Instant::now();
        let echo_name = LappName::new("echo").unwrap();
        let todo_name = LappName::new("todo").unwrap();

        // The user is being asked: the lapp waits, another one does not.
        links.begin(echo_name, true, start).unwrap();
        assert_eq!(links.begin(echo_name, true, start), Err(Refusal::Busy));
        assert_eq!(links.begin(echo_name, false, start), Err(Refusal::Busy));
        links.begin(todo_name, true, start).unwrap();

        // Not opened: the next one is taken at once, with a question or without.
        links.end(echo_name, None);
        links.begin(echo_name, false, start).unwrap();
        links.end(echo_name, Some(start));

        // Opened: without a question not before the interval is over; a question is asked at once.
        let soon = start + MIN_INTERVAL / 2;
        assert_eq!(links.begin(echo_name, false, soon), Err(Refusal::TooOften));
        links.begin(echo_name, true, soon).unwrap();
        links.end(echo_name, None);
        assert_eq!(links.begin(echo_name, false, soon), Err(Refusal::TooOften));
        links.begin(echo_name, false, start + MIN_INTERVAL).unwrap();
    }
}

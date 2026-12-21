//! The notifications: whatever the launcher tells the user — the failures of the commands, the
//! results of the installations and removals, the questions about a busy backend. A notification
//! is a closable message at the top of the current page and an entry of the log, which the page
//! `/notifications` shows by days.
//!
//! The log is in the web storage of the launcher window ([`log`]): only what was shown here gets
//! into it. A failure of the storage never hides the message itself.

use std::collections::HashMap;

use const_format::concatcp;
use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use iconic::fontawesome;
use rust_i18n::t;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::class::{CLUSTER, GAP_S, GAP_XS, HEADING_M, HEADING_S, ICON, SIZE_SMALL, SPLIT, STACK, START};
use wingy_hypertext::component::badge::Badge;
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::callout::Callout;
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::variant::Variant;

pub use self::log::Kind;
use self::log::{Entry, Log, Storage};
use crate::nav::{self, Page};
use crate::reply::Reply;

pub mod log;

/// The messages at the top of every page: a new one is put in front of those not closed yet.
pub const NOTICES_ID: &str = "notices";

const CLEAR_PATH: &str = "/notifications/clear";

/// The web storage of the launcher window.
struct WebStorage(web_sys::Storage);

impl WebStorage {
    fn open() -> Option<Self> {
        web_sys::window()?.local_storage().ok()?.map(Self)
    }
}

impl Storage for WebStorage {
    fn keys(&self) -> Vec<String> {
        let length = self.0.length().unwrap_or_default();
        (0..length).filter_map(|index| self.0.key(index).ok()?).collect()
    }

    fn get(&self, key: &str) -> Option<String> {
        self.0.get_item(key).ok()?
    }

    fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        self.0.set_item(key, value).map_err(|err| format!("{err:?}"))
    }

    fn remove(&mut self, key: &str) {
        self.0.remove_item(key).ok();
    }
}

fn web_log() -> Option<Log<WebStorage>> {
    let log = WebStorage::open().map(Log::new);
    if log.is_none() {
        ::log::warn!("The log of the notifications has no storage");
    }
    log
}

/// Keeps a notification in the log, under the local day of now.
pub fn record(kind: Kind, text: &str, lapp: Option<&str>) {
    let now = js_sys::Date::new_0();
    let day = format!(
        "{:04}-{:02}-{:02}",
        now.get_full_year(),
        now.get_month() + 1,
        now.get_date()
    );

    if let Some(mut log) = web_log()
        && let Err(err) = log.add(&day, Entry::new(kind, text, now.get_time(), lapp))
    {
        ::log::warn!("The notification is not kept in the log: {err}");
    }
}

fn variant(kind: Kind) -> Variant {
    match kind {
        Kind::Error => Variant::Danger,
        Kind::Warning => Variant::Warning,
        Kind::Success => Variant::Success,
        Kind::Info => Variant::Neutral,
    }
}

/// The button that closes the message it is in: the page removes a message on its `wg-close`.
pub fn close_button(variant: Variant) -> impl Renderable {
    rsx! {
        <Button class=(concatcp!(SIZE_SMALL, " ", "close")) appearance=Plain variant=(variant) pill=true>
            <span class=ICON>(fontawesome::solid::Xmark)</span>
        </Button>
    }
}

/// A closable message.
pub fn callout(kind: Kind, text: &str) -> impl Renderable + '_ {
    let variant = variant(kind);
    rsx! {
        <Callout variant=(variant)>
            <div class=(SPLIT, " ", GAP_S)>
                <span class="notice-text">(text)</span>
                (close_button(variant))
            </div>
        </Callout>
    }
}

/// Tells the user: the notification is kept in the log, and its message is what the caller shows.
pub fn notify<'a>(kind: Kind, text: &'a str, lapp: Option<&str>) -> impl Renderable + 'a {
    record(kind, text, lapp);
    callout(kind, text)
}

/// Handles the action `path`, if it is one of the log.
pub fn route(path: &str, _params: &HashMap<String, String>, reply: &mut Reply) -> bool {
    if path != CLEAR_PATH {
        return false;
    }

    if let Some(mut log) = web_log() {
        log.clear();
    }
    reply.push(page());
    true
}

fn kind_label(kind: Kind) -> impl Renderable {
    let variant = variant(kind);
    let label = match kind {
        Kind::Error => t!("notifications.error"),
        Kind::Warning => t!("notifications.warning"),
        Kind::Success => t!("notifications.success"),
        Kind::Info => t!("notifications.info"),
    };
    rsx! {
        <Badge variant=(variant) appearance=Outlined>(label)</Badge>
    }
}

/// The log by days, the newest first.
pub fn page() -> impl Renderable {
    let lang = rust_i18n::locale().to_string();
    let date = |at: f64| js_sys::Date::new(&at.into());
    // Every day with its date as the language writes it, every entry with its time and the page
    // of its lapp.
    let days: Vec<_> = web_log()
        .map(|log| log.days())
        .unwrap_or_default()
        .into_iter()
        .map(|(day, entries)| {
            let title = entries
                .first()
                .and_then(|entry| {
                    date(entry.at)
                        .to_locale_date_string(&lang, &wasm_bindgen::JsValue::UNDEFINED)
                        .as_string()
                })
                .unwrap_or(day);
            let entries: Vec<_> = entries
                .into_iter()
                .map(|entry| {
                    let time = date(entry.at).to_locale_time_string(&lang).as_string();
                    let lapp_path = entry.lapp.as_deref().map(|name| Page::lapp(name).path().into_owned());
                    (time.unwrap_or_default(), lapp_path, entry)
                })
                .collect();
            (title, entries)
        })
        .collect();

    rsx! {
        <div class=SPLIT>
            <h2 class=HEADING_M>(t!("notifications.title"))</h2>
            <Button
                class=SIZE_SMALL
                appearance=Outlined
                disabled=(days.is_empty())
                hx_post=CLEAR_PATH
                hx_target=(nav::PAGE_SELECTOR)
                hx_swap="innerHTML"
                hx_confirm=(t!("notifications.clear_confirm"))
            >
                <span class=(START, " ", ICON)>(fontawesome::solid::Trash)</span>
                (t!("notifications.clear"))
            </Button>
        </div>
        @if days.is_empty() {
            <p>(t!("notifications.none"))</p>
        }
        @for (title, entries) in &days {
            <section class=(STACK, " ", GAP_XS)>
                <h3 class=HEADING_S>(title)</h3>
                @for (time, lapp_path, entry) in entries {
                    <div class=(STACK, " ", GAP_XS, " notice-entry")>
                        <div class=(CLUSTER, " ", GAP_XS)>
                            <span class="notice-time">(time)</span>
                            (kind_label(entry.kind))
                            @if let (Some(name), Some(path)) = (&entry.lapp, lapp_path) {
                                <a
                                    href=(path)
                                    hx-get=(path)
                                    hx-target=(nav::PAGE_SELECTOR)
                                    hx-swap="innerHTML"
                                    data-nav=""
                                >
                                    (name)
                                </a>
                            }
                        </div>
                        <span class="notice-text">
                            (&entry.text)
                            @if entry.truncated { " " (t!("notifications.truncated")) }
                        </span>
                    </div>
                }
            </section>
        }
    }
}

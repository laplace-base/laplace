//! The list of the lapps: what `get_lapps` tells, with opening and stopping.
//!
//! Every action is an htmx request to a client path that the `client-router` extension hands to
//! [`route`](crate::route): `/lapps` renders the list, `/lapps/<name>/open` and `/lapps/<name>/stop`
//! act and render it anew.
//!
//! A backend that is busy with a call does not stop at once. Whatever has asked for it — the Stop
//! button, a change of the settings, an update or a removal of the lapp — then shows
//! [`stopping_prompt`]: to wait more, which is the action once again, or to terminate the backend.

use std::collections::HashMap;

use const_format::concatcp;
use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, RenderableExt, rsx};
use iconic::fontawesome;
use laplace_settings::lapp::{BackState, LappInfo};
use rust_i18n::t;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{CLUSTER, GAP_S, GAP_XS, HEADING_L, HEADING_M, ICON, SIZE_SMALL, SPLIT, STACK, START};
use wingy_hypertext::component::badge::Badge;
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::callout::Callout;
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::variant::Variant::*;

use crate::{api, settings};

/// The element the list is rendered into; it reloads on the `refresh-lapps` event of the body.
pub const LIST_ID: &str = "lapps";
pub const LIST_SELECTOR: &str = "#lapps";

/// The errors of the launcher that belong to no row.
pub const ERRORS_ID: &str = "launcher-errors";

/// A badge or an action of a row that does not apply to the lapp: it keeps its place, but is not
/// seen.
const HIDDEN_ACTION: &str = "lapp-action-hidden";

/// The list container: loads the list at once and on every `refresh-lapps`.
pub fn container() -> impl Renderable {
    rsx! {
        <div id=LIST_ID class=STACK hx-get="/lapps" hx-trigger="load, refresh-lapps from:body" hx-swap="innerHTML"></div>
    }
}

/// Handles the action `path`, if it is one of the list: `/lapps` renders the list, an action on a
/// lapp renders its row, or nothing for opening it.
pub async fn route(path: &str, params: &HashMap<String, String>) -> Option<String> {
    let action = path.strip_prefix("/lapps")?;
    let error = match action.trim_start_matches('/').split_once('/') {
        None => None,
        // The list anew: the cleaned name is gone from the leftovers, a failure is shown above.
        Some((name, "clean")) => api::clean_web_data(name)
            .await
            .err()
            .map(|err| t!("lapps.clean_failed", name = name, error = err).into_owned()),
        Some((name, "update")) => return Some(update(name, params).await),
        Some((name, "stop")) => return Some(stop(name, params.contains_key(TERMINATE)).await),
        // The row does not change: the backend starts on the first request of the window, and the
        // list catches up when the launcher has the focus again.
        // A failure goes to the errors of the launcher, out of band.
        Some((name, "open")) => {
            let Err(err) = api::open_lapp(name).await else {
                return Some(String::new());
            };

            let error = t!("lapps.open_failed", name = name, error = err);
            log::error!("{error}");

            return Some(
                rsx! {
                    <div id=ERRORS_ID class=STACK hx-swap-oob="true">(error_callout(&error))</div>
                }
                .render()
                .into_inner(),
            );
        },
        Some(_) => Some(t!("lapps.unknown_action", path = path).into_owned()),
    };

    if let Some(error) = &error {
        log::error!("{error}");
    }

    let leftovers = api::web_data_leftovers().await.unwrap_or_else(|err| {
        log::error!("Failed to get the window data leftovers: {err}");
        Vec::new()
    });
    let html = match api::get_lapps().await {
        Ok(lapps) => list(&lapps, &leftovers, error.as_deref()).render().into_inner(),
        Err(err) => {
            let error = t!("lapps.list_failed", error = err).into_owned();
            log::error!("{error}");
            list(&[], &leftovers, Some(&error)).render().into_inner()
        },
    };
    Some(html)
}

pub fn row_id(name: &str) -> String {
    format!("lapp-{name}")
}

pub fn row_selector(name: &str) -> String {
    format!("#lapp-{}", name)
}

/// Changes a setting of the lapp `name` and renders its row from the answer, with the settings
/// open; on a failure, the row as it is, with the error.
async fn update(name: &str, params: &HashMap<String, String>) -> String {
    let updated = match settings::query(name, params) {
        Ok(query) => api::update_lapp(&query).await.map_err(|err| err.to_string()),
        Err(err) => Err(err),
    };
    row(name, updated, true, |err| {
        t!("lapps.change_failed", name = name, error = err).into_owned()
    })
    .await
}

/// A closable error message.
pub fn error_callout(error: &str) -> impl Renderable + '_ {
    rsx! {
        <Callout variant=Danger>
            <div class=(SPLIT, " ", GAP_S)>
                <span>(error)</span>
                <Button class=(concatcp!(SIZE_SMALL, " ", "close")) appearance=Plain variant=Danger pill=true>
                    <span class=ICON>(fontawesome::solid::Xmark)</span>
                </Button>
            </div>
        </Callout>
    }
}

/// The parameter of an action that waits for a backend to stop: terminate it first.
pub const TERMINATE: &str = "terminate";

/// Whether the backend of the lapp `name` is still busy though it has been asked to stop.
pub async fn is_stopping(name: &str) -> bool {
    api::get_lapps()
        .await
        .is_ok_and(|lapps| lapps.iter().any(|lapp| lapp.name.as_str() == name && lapp.is_stopping))
}

/// Terminates the backend of the lapp `name` if `params` of an action say so.
pub async fn terminate_if_asked(name: &str, params: &HashMap<String, String>) {
    if params.contains_key(TERMINATE)
        && let Err(err) = api::terminate_lapp(name).await
    {
        log::error!("{}", t!("lapps.terminate_failed", name = name, error = err));
    }
}

/// Asks what to do about the backend of the lapp `name` that is still busy with a call while an
/// action waits for it to stop: to wait more or to terminate it. Either way the action `path` is
/// asked again with `vals`, its parameters, and its answer goes to `target` as `swap` says.
pub fn stopping_prompt<'a>(
    name: &'a str,
    path: &'a str,
    vals: &serde_json::Map<String, serde_json::Value>,
    target: &'a str,
    swap: &'a str,
) -> impl Renderable + 'a {
    let wait_vals = serde_json::Value::Object(vals.clone()).to_string();
    let mut terminate_vals = vals.clone();
    terminate_vals.insert(TERMINATE.into(), "true".into());
    let terminate_vals = serde_json::Value::Object(terminate_vals).to_string();
    let hint = t!("lapps.terminate_hint").into_owned();

    rsx! {
        <Callout variant=Warning>
            <div class=(STACK, " ", GAP_XS)>
                <span>(t!("lapps.stopping_prompt", name = name))</span>
                <div class=(CLUSTER, " ", GAP_XS)>
                    <Button
                        class=SIZE_SMALL
                        appearance=Outlined
                        hx_post=(path)
                        hx_vals=(wait_vals.as_str())
                        hx_target=(target)
                        hx_swap=(swap)
                    >
                        (t!("lapps.wait_more"))
                    </Button>
                    <Button
                        class=SIZE_SMALL
                        variant=Danger
                        appearance=Outlined
                        attrs=(attrs!("title" = &hint))
                        hx_post=(path)
                        hx_vals=(terminate_vals.as_str())
                        hx_target=(target)
                        hx_swap=(swap)
                    >
                        (t!("lapps.terminate"))
                    </Button>
                </div>
            </div>
        </Callout>
    }
}

/// Stops the backend of the lapp `name`, or terminates it. Only the status and the buttons of its
/// row change, so only they are sent, out of band, with the errors of the row: its open settings
/// stay open.
async fn stop(name: &str, terminate: bool) -> String {
    let stopped = if terminate {
        api::terminate_lapp(name)
            .await
            .map_err(|err| t!("lapps.terminate_failed", name = name, error = err))
    } else {
        api::stop_lapp(name)
            .await
            .map_err(|err| t!("lapps.stop_failed", name = name, error = err))
    };
    let (lapp, error) = match stopped {
        Ok(lapp) => (Some(lapp), None),
        Err(error) => {
            log::error!("{error}");
            let current = api::get_lapps()
                .await
                .ok()
                .and_then(|lapps| lapps.into_iter().find(|lapp| lapp.name.as_str() == name));
            (current, Some(error))
        },
    };

    rsx! {
        @if let Some(lapp) = &lapp {
            (status(lapp, true))
            (stop_button(lapp, true))
            (stopping(lapp, true))
        }
        (errors(name, error.as_deref(), true))
    }
    .render()
    .into_inner()
}

/// The status badge of the row. A badge is always there, hidden without a status, so that the row
/// keeps its height: a badge is taller than the line of the title.
fn status(lapp: &LappInfo, oob: bool) -> impl Renderable + '_ {
    let id = format!("{}-status", row_id(&lapp.name));
    let busy = t!("lapps.busy", seconds = lapp.busy_ms.unwrap_or_default() / 1000);
    rsx! {
        <span id=(id) hx-swap-oob=[oob.then_some("true")]>
            @if !lapp.user_settings.enabled() {
                <Badge variant=Neutral appearance=Outlined>(t!("lapps.disabled"))</Badge>
            } @else if lapp.is_stopping {
                <Badge variant=Warning>(t!("lapps.stopping"))</Badge>
            } @else {
                @match lapp.back_state {
                    BackState::Busy => { <Badge variant=Warning appearance=Outlined>(busy)</Badge> }
                    BackState::Starting => { <Badge variant=Neutral>(t!("lapps.starting"))</Badge> }
                    BackState::Running => { <Badge variant=Success>(t!("lapps.running"))</Badge> }
                    BackState::Stopped => { <Badge variant=Success class=HIDDEN_ACTION>(t!("lapps.running"))</Badge> }
                }
            }
        </span>
    }
}

/// The Stop button of the row, and the Terminate one next to it while the backend is in a call.
/// Stop is always there, hidden when there is nothing to stop, so that the row keeps its width.
fn stop_button(lapp: &LappInfo, oob: bool) -> impl Renderable + '_ {
    let id = format!("{}-stop", row_id(&lapp.name));
    let path = format!("/lapps/{}/stop", lapp.name);
    let stoppable = lapp.has_backend && lapp.is_running;
    let terminable = stoppable && (lapp.back_state == BackState::Busy || lapp.is_stopping);
    let hint = t!("lapps.stop_hint");
    let terminate_hint = t!("lapps.terminate_hint");
    let terminate_vals = format!(r#"{{"{TERMINATE}":"true"}}"#);
    let class = if stoppable {
        SIZE_SMALL.to_owned()
    } else {
        format!("{SIZE_SMALL} {HIDDEN_ACTION}")
    };

    rsx! {
        <span id=(id) class=(CLUSTER, " ", GAP_XS) hx-swap-oob=[oob.then_some("true")]>
            @if terminable {
                <Button
                    class=SIZE_SMALL
                    variant=Danger
                    appearance=Outlined
                    attrs=(attrs!("title" = &terminate_hint))
                    hx_post=(path.as_str())
                    hx_vals=(terminate_vals.as_str())
                    hx_swap="none"
                >
                    (t!("lapps.terminate"))
                </Button>
            }
            <Button
                class=(class.as_str())
                appearance=Outlined
                disabled=(!stoppable)
                attrs=(attrs!("title" = &hint))
                hx_post=(path.as_str())
                hx_swap="none"
            >
                (t!("lapps.stop"))
            </Button>
        </span>
    }
}

/// The question of the row about its backend that is asked to stop and is still busy.
fn stopping(lapp: &LappInfo, oob: bool) -> impl Renderable + '_ {
    let id = format!("{}-stopping", row_id(&lapp.name));
    let path = format!("/lapps/{}/stop", lapp.name);
    rsx! {
        <div id=(id) hx-swap-oob=[oob.then_some("true")]>
            @if lapp.is_stopping {
                (stopping_prompt(&lapp.name, &path, &Default::default(), "this", "none"))
            }
        </div>
    }
}

/// The errors of the actions on the row.
fn errors<'a>(name: &str, error: Option<&'a str>, oob: bool) -> impl Renderable + 'a {
    let id = format!("{}-errors", row_id(name));
    rsx! {
        <div id=(id) hx-swap-oob=[oob.then_some("true")]>
            @if let Some(error) = error {
                (error_callout(error))
            }
        </div>
    }
}

/// The row of the lapp `name` by the answer of an action on it; on a failure, the row as it is, with
/// the error that `failed` tells.
async fn row(
    name: &str,
    answer: Result<LappInfo, String>,
    expanded: bool,
    failed: impl FnOnce(String) -> String,
) -> String {
    let error = match answer {
        Ok(lapp) => return item(&lapp, expanded, None).render().into_inner(),
        Err(err) => failed(err),
    };
    log::error!("{error}");

    let current = api::get_lapps()
        .await
        .ok()
        .and_then(|lapps| lapps.into_iter().find(|lapp| lapp.name.as_str() == name));
    match current {
        Some(lapp) => item(&lapp, expanded, Some(&error)).render().into_inner(),
        None => rsx! {
            <div id=(row_id(name)) class="lapp">
                (error_callout(&error))
            </div>
        }
        .render()
        .into_inner(),
    }
}

/// The names of the lapps that are gone but whose windows may have left data, each with a button
/// that cleans it.
fn leftovers(names: &[String]) -> impl Renderable + '_ {
    rsx! {
        @if !names.is_empty() {
            <div class=(STACK, " ", GAP_XS, " lapp")>
                <strong>(t!("lapps.leftovers"))</strong>
                <span class="lapp-identity">(t!("lapps.leftovers_note"))</span>
                @for name in names {
                    <div class=(SPLIT, " ", GAP_S)>
                        <span>(name)</span>
                        <Button
                            class=SIZE_SMALL
                            appearance=Outlined
                            hx_post=(format!("/lapps/{name}/clean"))
                            hx_target=LIST_SELECTOR
                            hx_swap="innerHTML"
                        >
                            (t!("lapps.clean"))
                        </Button>
                    </div>
                }
            </div>
        }
    }
}

fn list<'a>(lapps: &'a [LappInfo], leftover_names: &'a [String], error: Option<&'a str>) -> impl Renderable + 'a {
    rsx! {
        <div class=SPLIT>
            <h2 class=HEADING_M>(t!("lapps.title"))</h2>
            <Button class=SIZE_SMALL appearance=Plain hx_get="/lapps" hx_target=LIST_SELECTOR hx_swap="innerHTML">
                <span class=(START, " ", ICON)>(fontawesome::solid::ArrowsRotate)</span>
                (t!("lapps.refresh"))
            </Button>
        </div>
        @if let Some(error) = error {
            (error_callout(error))
        }
        @if lapps.is_empty() && error.is_none() {
            <p>(t!("lapps.none"))</p>
        }
        @for lapp in lapps {
            (item(lapp, false, None))
        }
        (leftovers(leftover_names))
    }
}

fn item<'a>(lapp: &'a LappInfo, expanded: bool, error: Option<&'a str>) -> impl Renderable + 'a {
    let manifest = &lapp.manifest_settings;
    let enabled = lapp.user_settings.enabled();
    let open = format!("/lapps/{}/open", lapp.name);
    let tags = manifest.application.tags.as_deref().unwrap_or_default();
    let open_title = if enabled {
        t!("lapps.open_hint")
    } else {
        t!("lapps.disabled_hint")
    };

    rsx! {
        <div id=(row_id(&lapp.name)) class=(STACK, " ", GAP_XS, " lapp")>
        (errors(&lapp.name, error, false))
        (stopping(lapp, false))
        <div class=(SPLIT, " ", GAP_S)>
            <div class=(STACK, " ", GAP_XS)>
                <div class=(CLUSTER, " ", GAP_XS)>
                    <span class=HEADING_L>(lapp.title())</span>
                    @if !manifest.application.version.is_empty() {
                        <span class="lapp-version">(&manifest.application.version)</span>
                    }
                    (status(lapp, false))
                </div>
                @if let Some(description) = &manifest.application.description {
                    <span class="lapp-description">(description)</span>
                }
                (identity(lapp))
                @if !tags.is_empty() {
                    <div class=(CLUSTER, " ", GAP_XS)>
                        @for tag in tags {
                            <Badge variant=Neutral appearance=Plain pill=true>(tag)</Badge>
                        }
                    </div>
                }
            </div>
            <div class=(CLUSTER, " ", GAP_XS)>
                (stop_button(lapp, false))
                <Button
                    class=SIZE_SMALL
                    variant=Brand
                    disabled=(!enabled)
                    attrs=(attrs!("title" = &open_title))
                    hx_post=(open.as_str())
                    hx_swap="none"
                >
                    (t!("lapps.open"))
                </Button>
            </div>
        </div>
        (settings::details(lapp, expanded))
        </div>
    }
}

/// What application the lapp is: its id, and its publisher — the name of the manifest with the
/// fingerprint of the key that proves it, or a mark that nothing does.
fn identity(lapp: &LappInfo) -> impl Renderable + '_ {
    let installed = lapp.installed();
    let publisher = lapp.manifest_settings.application.publisher.as_deref();

    rsx! {
        <div class=(CLUSTER, " ", GAP_XS, " lapp-identity")>
            @if let Some(id) = installed.id() {
                <span class="lapp-id">(id)</span>
            }
            @match &lapp.publisher_fingerprint {
                Some(fingerprint) => {
                    <span>
                        (t!("lapps.publisher"))
                        @if let Some(publisher) = publisher { " " (publisher) }
                        " " (&fingerprint[..fingerprint.len().min(8)])
                    </span>
                }
                None => {
                    @if let Some(publisher) = publisher {
                        <span>(t!("lapps.publisher_unverified", name = publisher))</span>
                    }
                    <Badge variant=Warning appearance=Outlined>(t!("lapps.unsigned"))</Badge>
                }
            }
            @if installed.is_id_changed() {
                <Badge variant=Danger appearance=Outlined>(t!("lapps.id_changed"))</Badge>
            }
        </div>
    }
}

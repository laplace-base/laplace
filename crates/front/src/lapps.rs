//! The list of the lapps: what `get_lapps` tells, with opening and stopping.
//!
//! Every action is an htmx request to a client path that the `client-router` extension hands to
//! [`route`](crate::route): `/lapps` renders the list, `/lapps/<name>/open` and `/lapps/<name>/stop`
//! act and render it anew.

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, RenderableExt, rsx};
use iconic::fontawesome;
use laplace_settings::lapp::LappInfo;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{CLUSTER, GAP_S, GAP_XS, HEADING_M, HEADING_S, ICON, SIZE_SMALL, SPLIT, STACK, START};
use wingy_hypertext::component::badge::Badge;
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::callout::Callout;
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::variant::Variant::*;

use crate::api;

/// The element the list is rendered into; it reloads on the `refresh-lapps` event of the body.
pub const LIST_ID: &str = "lapps";
const LIST_SELECTOR: &str = "#lapps";

/// A badge or an action of a row that does not apply to the lapp: it keeps its place, but is not
/// seen.
const HIDDEN_ACTION: &str = "lapp-action-hidden";

/// The list container: loads the list at once and on every `refresh-lapps`.
pub fn container() -> impl Renderable {
    rsx! {
        <div id=LIST_ID class=STACK hx-get="/lapps" hx-trigger="load, refresh-lapps from:body" hx-swap="innerHTML"></div>
    }
}

/// Handles the action `path`, if it is one of the list, and renders the list.
pub async fn route(path: &str) -> Option<String> {
    let action = path.strip_prefix("/lapps")?;
    let error = match action.trim_start_matches('/').split_once('/') {
        None => None,
        Some((name, "open")) => api::open_lapp(name)
            .await
            .err()
            .map(|err| format!("Failed to open '{name}': {err}")),
        Some((name, "stop")) => api::stop_lapp(name)
            .await
            .err()
            .map(|err| format!("Failed to stop '{name}': {err}")),
        Some(_) => Some(format!("Unknown action '{path}'")),
    };

    if let Some(error) = &error {
        log::error!("{error}");
    }

    let html = match api::get_lapps().await {
        Ok(lapps) => list(&lapps, error.as_deref()).render().into_inner(),
        Err(err) => {
            log::error!("Failed to get the lapps: {err}");
            list(&[], Some(&format!("Failed to get the lapps: {err}")))
                .render()
                .into_inner()
        },
    };
    Some(html)
}

fn list<'a>(lapps: &'a [LappInfo], error: Option<&'a str>) -> impl Renderable + 'a {
    rsx! {
        <div class=SPLIT>
            <h2 class=HEADING_M>"Applications"</h2>
            <Button class=SIZE_SMALL appearance=Plain hx_get="/lapps" hx_target=LIST_SELECTOR hx_swap="innerHTML">
                <span class=(START, " ", ICON)>(fontawesome::solid::ArrowsRotate)</span>
                "Refresh"
            </Button>
        </div>
        @if let Some(error) = error {
            <Callout variant=Danger>(error)</Callout>
        }
        @if lapps.is_empty() && error.is_none() {
            <p>"No lapps are installed."</p>
        }
        @for lapp in lapps {
            (item(lapp))
        }
    }
}

fn item(lapp: &LappInfo) -> impl Renderable + '_ {
    let manifest = &lapp.manifest_settings;
    let enabled = lapp.user_settings.enabled();
    let open = format!("/lapps/{}/open", lapp.name);
    let stop = format!("/lapps/{}/stop", lapp.name);
    let tags = manifest.application.tags.as_deref().unwrap_or_default();
    // Stop is always there, hidden when there is nothing to stop, so that the row keeps its width.
    let stoppable = lapp.has_backend && lapp.is_running;
    let stop_class = if stoppable {
        SIZE_SMALL.to_owned()
    } else {
        format!("{SIZE_SMALL} {HIDDEN_ACTION}")
    };
    let open_title = if enabled {
        "Opens the lapp window"
    } else {
        "The lapp is disabled"
    };

    rsx! {
        <div class=(SPLIT, " ", GAP_S, " lapp")>
            <div class=(STACK, " ", GAP_XS)>
                <div class=(CLUSTER, " ", GAP_XS)>
                    <span class=HEADING_S>(lapp.title())</span>
                    @if !manifest.application.version.is_empty() {
                        <span class="lapp-version">(&manifest.application.version)</span>
                    }
                    // A badge is always there, hidden without a status, so that the row keeps its
                    // height: a badge is taller than the line of the title.
                    @if !enabled {
                        <Badge variant=Neutral appearance=Outlined>"disabled"</Badge>
                    } @else {
                        <Badge variant=Success class=(if !lapp.is_running { HIDDEN_ACTION } else { "" } )>"running"</Badge>
                    }
                </div>
                @if let Some(description) = &manifest.application.description {
                    <span class="lapp-description">(description)</span>
                }
                @if !tags.is_empty() {
                    <div class=(CLUSTER, " ", GAP_XS)>
                        @for tag in tags {
                            <Badge variant=Neutral appearance=Plain pill=true>(tag)</Badge>
                        }
                    </div>
                }
            </div>
            <div class=(CLUSTER, " ", GAP_XS)>
                <Button
                    class=(stop_class.as_str())
                    appearance=Outlined
                    disabled=(!stoppable)
                    attrs=(attrs!("title" = &"Stops the backend; the next request of the lapp starts it again"))
                    hx_post=(stop.as_str())
                    hx_target=LIST_SELECTOR
                    hx_swap="innerHTML"
                >
                    "Stop"
                </Button>
                <Button
                    class=SIZE_SMALL
                    variant=Brand
                    disabled=(!enabled)
                    attrs=(attrs!("title" = &open_title))
                    hx_post=(open.as_str())
                    hx_target=LIST_SELECTOR
                    hx_swap="innerHTML"
                >
                    "Open"
                </Button>
            </div>
        </div>
    }
}

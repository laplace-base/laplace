//! The lapps as `get_lapps` tells them: the page of their list, what every page shows of a lapp —
//! its status, its actions, its menu — and the actions themselves.
//!
//! An action is an htmx request to `/lapps/<name>/<action>` that the `client-router` extension
//! hands to [`route`](crate::route). Its answer goes nowhere by itself (`hx-swap="none"`): what has
//! changed on the current page comes out of band ([`refresh`]), and what there is to tell — as a
//! notification.
//!
//! A backend that is busy with a call does not stop at once. Whatever has asked for it — a stop, a
//! change of the settings, an update or a removal of the lapp — then shows [`stopping_prompt`]: to
//! wait more, which is the action once again, or to terminate the backend.

use std::collections::HashMap;

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use iconic::fontawesome;
use laplace_settings::lapp::{BackState, LappInfo};
use rust_i18n::t;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{GAP_S, HEADING_M, ICON, SIZE_SMALL, SPLIT, STACK, START};
use wingy_hypertext::component::badge::Badge;
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::callout::Callout;
use wingy_hypertext::component::dropdown::{Dropdown, DropdownItem, DropdownItemIcon, DropdownItemLabel, DropdownMenu};
use wingy_hypertext::component::switch::Switch;
use wingy_hypertext::helper::popup::PopupPlacement::BottomEnd;
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::layout::divider::Divider;
use wingy_hypertext::variant::Variant::*;

use crate::nav::{self, Page};
use crate::notifications::{self, Kind};
use crate::reply::Reply;
use crate::settings::control;
use crate::{CLUSTER_GAP_S, CLUSTER_GAP_XS, STACK_GAP_XS, add, api, dashboard, lapp, remove, settings};

/// The list of the lapps on its page.
const LIST_ID: &str = "lapps-list";

/// The action that stops a backend.
pub const STOP: &str = "stop";

/// The parameter of an action that waits for a backend to stop: terminate it first.
pub const TERMINATE: &str = "terminate";

pub fn action_path(name: &str, action: &str) -> String {
    format!("/lapps/{name}/{action}")
}

/// The registered lapps; a failure is told to the user if there is `reply` to tell it with.
pub async fn fetch(reply: Option<&mut Reply>) -> Vec<LappInfo> {
    api::get_lapps().await.unwrap_or_else(|err| {
        let error = t!("lapps.list_failed", error = err);
        match reply {
            Some(reply) => reply.error(error, None),
            None => log::error!("{error}"),
        }
        Vec::new()
    })
}

/// The lapp `name` as it is now.
pub async fn find(name: &str) -> Option<LappInfo> {
    fetch(None).await.into_iter().find(|lapp| lapp.name.as_str() == name)
}

/// Whether the backend of the lapp `name` is still busy though it has been asked to stop.
pub async fn is_stopping(name: &str) -> bool {
    find(name).await.is_some_and(|lapp| lapp.is_stopping)
}

/// Terminates the backend of the lapp `name` if `params` of an action say so.
pub async fn terminate_if_asked(name: &str, params: &HashMap<String, String>) {
    if params.contains_key(TERMINATE)
        && let Err(err) = api::terminate_lapp(name).await
    {
        log::error!("{}", t!("lapps.terminate_failed", name = name, error = err));
    }
}

/// Handles the action `path`, if it is one on a lapp.
pub async fn route(path: &str, params: &HashMap<String, String>, current: &Page<'_>, reply: &mut Reply) -> bool {
    let Some((name, action)) = path.strip_prefix("/lapps/").and_then(|rest| rest.split_once('/')) else {
        return false;
    };

    match action {
        // Nothing changes on the page: the backend starts on the first request of the window, and
        // the page catches up when the launcher has the focus again.
        "open" => {
            if let Err(err) = api::open_lapp(name).await {
                reply.error(t!("lapps.open_failed", name = name, error = err), Some(name));
            }
            return true;
        },
        "start" => {
            if let Err(err) = api::start_lapp(name).await {
                reply.error(t!("lapps.start_failed", name = name, error = err), Some(name));
            }
        },
        STOP => stop(name, params.contains_key(TERMINATE), reply).await,
        "update" => update(name, params, current, reply).await,
        "clean" => match api::clean_web_data(name).await {
            Ok(()) => reply.notify(Kind::Success, t!("lapps.cleaned", name = name), None),
            Err(err) => reply.error(t!("lapps.clean_failed", name = name, error = err), None),
        },
        _ => reply.error(t!("lapps.unknown_action", path = path), None),
    }

    refresh(current, reply).await;
    true
}

/// Stops the backend of the lapp `name`, or terminates it.
async fn stop(name: &str, terminate: bool, reply: &mut Reply) {
    let stopped = if terminate {
        api::terminate_lapp(name)
            .await
            .map_err(|err| t!("lapps.terminate_failed", name = name, error = err))
    } else {
        api::stop_lapp(name)
            .await
            .map_err(|err| t!("lapps.stop_failed", name = name, error = err))
    };

    reply.forget_stopping(name);
    match stopped {
        Ok(lapp) if lapp.is_stopping => reply.ask_stopping(name),
        Ok(_) => {},
        Err(error) => reply.error(error, Some(name)),
    }
}

/// Changes a setting of the lapp `name`. On the page of the lapp only the parts of the settings
/// the change is seen in are rendered anew: from the answer, or — on a failure — as they are.
async fn update(name: &str, params: &HashMap<String, String>, current: &Page<'_>, reply: &mut Reply) {
    let updated = match settings::query(name, params) {
        Ok(query) => api::update_lapp(&query).await.map_err(|err| err.to_string()),
        Err(err) => Err(err),
    };

    reply.forget_stopping(name);
    let failed = updated.is_err();
    let lapp = match updated {
        Ok(lapp) => {
            // The change needs the backend stopped, and it is busy with a call.
            if lapp.is_stopping {
                reply.ask_stopping(name);
            }
            Some(lapp)
        },
        Err(err) => {
            reply.error(t!("lapps.change_failed", name = name, error = err), Some(name));
            find(name).await
        },
    };

    if let Some(lapp) = &lapp
        && *current == Page::lapp(name)
    {
        let sections = if failed {
            settings::Section::of_failed(params)
        } else {
            settings::Section::of(params)
        };
        // What is said about the other lapps needs them.
        let lapps = if sections.iter().any(|section| section.needs_lapps()) {
            fetch(None).await
        } else {
            Vec::new()
        };
        for section in sections {
            reply.push(settings::section(lapp, &lapps, section, true));
        }
        if settings::Section::changes_about(params) {
            reply.push(lapp::about(lapp, true));
        }
    }
}

/// What the current page shows of the lapps, as it is now, out of band: after an action, and
/// when the launcher window has the focus again — the lapps change while it is away.
pub async fn refresh(current: &Page<'_>, reply: &mut Reply) {
    match current {
        Page::Dashboard => reply.push(dashboard::grid(&fetch(None).await, true)),
        Page::Lapps => {
            let lapps = fetch(None).await;
            reply.push(list(&lapps, &leftover_names().await, true));
        },
        Page::Lapp(name) => {
            if let Some(lapp) = find(name).await {
                reply.push(lapp::status(&lapp, true));
            }
        },
        Page::Notifications | Page::Settings | Page::NotFound => {},
    }
}

pub fn stopping_id(name: &str) -> String {
    format!("stopping-{name}")
}

/// Asks what to do about the backend of the lapp `name` that is still busy with a call while an
/// action waits for it to stop: to wait more or to terminate it. Either way the action `path` is
/// asked again with `vals`, its parameters, and its answer goes to `target` as `swap` says. The
/// question is a notification, and is kept in the log.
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
    let question = t!("lapps.stopping_prompt", name = name).into_owned();
    notifications::record(Kind::Warning, &question, Some(name));

    rsx! {
        <Callout variant=Warning id=(stopping_id(name))>
            <div class=(SPLIT, " ", GAP_S)>
                <div class=STACK_GAP_XS>
                    <span>(question)</span>
                    <div class=CLUSTER_GAP_XS>
                        <Button
                            class=SIZE_SMALL
                            appearance=Outlined
                            hx_post=(path)
                            hx_vals=(wait_vals.clone())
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
                            hx_vals=(terminate_vals.clone())
                            hx_target=(target)
                            hx_swap=(swap)
                        >
                            (t!("lapps.terminate"))
                        </Button>
                    </div>
                </div>
                (notifications::close_button(Warning))
            </div>
        </Callout>
    }
}

/// What is to be said of the lapp and its backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Disabled,
    Stopping,
    /// In a call for this many seconds.
    Busy(u64),
    Starting,
    Running,
}

impl Status {
    /// The status of the lapp; none of an enabled one whose backend is not running.
    pub fn of(lapp: &LappInfo) -> Option<Self> {
        if !lapp.user_settings.enabled() {
            Some(Self::Disabled)
        } else if lapp.is_stopping {
            Some(Self::Stopping)
        } else {
            match lapp.back_state {
                BackState::Busy => Some(Self::Busy(lapp.busy_ms.unwrap_or_default() / 1000)),
                BackState::Starting => Some(Self::Starting),
                BackState::Running => Some(Self::Running),
                BackState::Stopped => None,
            }
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Disabled => t!("lapps.disabled"),
            Self::Stopping => t!("lapps.stopping"),
            Self::Busy(seconds) => t!("lapps.busy", seconds = seconds),
            Self::Starting => t!("lapps.starting"),
            Self::Running => t!("lapps.running"),
        }
        .into_owned()
    }

    /// The name of the status in the classes of the elements that show it by their look.
    pub fn name(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Stopping => "stopping",
            Self::Busy(_) => "busy",
            Self::Starting => "starting",
            Self::Running => "running",
        }
    }
}

/// The status of the lapp in a word, if anything is to be said of it.
pub fn status(lapp: &LappInfo) -> impl Renderable + '_ {
    let status = Status::of(lapp);
    let label = status.map(Status::label).unwrap_or_default();
    rsx! {
        @match status {
            Some(Status::Disabled) => { <Badge variant=Neutral appearance=Outlined>(label)</Badge> }
            Some(Status::Stopping) => { <Badge variant=Warning>(label)</Badge> }
            Some(Status::Busy(_)) => { <Badge variant=Warning appearance=Outlined>(label)</Badge> }
            Some(Status::Starting) => { <Badge variant=Neutral>(label)</Badge> }
            Some(Status::Running) => { <Badge variant=Success>(label)</Badge> }
            None => {}
        }
    }
}

/// What can be done with the lapp as it is now.
pub struct Actions {
    /// Its window can be opened.
    pub open: bool,
    /// Its backend can be started without a window: it has no frontend to start it.
    pub start: bool,
    pub stop: bool,
    /// Its backend is in a call, or waits for one to end: it can only be interrupted.
    pub terminate: bool,
}

impl Actions {
    pub fn of(lapp: &LappInfo) -> Self {
        let enabled = lapp.user_settings.enabled();
        let stop = lapp.has_backend && lapp.is_running;

        Self {
            open: enabled && lapp.has_frontend,
            start: enabled && lapp.has_backend && !lapp.has_frontend && !lapp.is_running,
            stop,
            terminate: stop && (lapp.back_state == BackState::Busy || lapp.is_stopping),
        }
    }
}

fn terminate_vals() -> String {
    format!(r#"{{"{TERMINATE}":"true"}}"#)
}

/// The buttons of the actions on the lapp.
pub fn action_buttons(lapp: &LappInfo) -> impl Renderable + '_ {
    let actions = Actions::of(lapp);
    let stop_path = action_path(&lapp.name, STOP);
    let stop_hint = t!("lapps.stop_hint");
    let terminate_hint = t!("lapps.terminate_hint");
    let open_hint = t!("lapps.open_hint");

    rsx! {
        @if actions.terminate {
            <Button
                class=SIZE_SMALL
                variant=Danger
                appearance=Outlined
                attrs=(attrs!("title" = &terminate_hint))
                hx_post=(stop_path.clone())
                hx_vals=(terminate_vals())
                hx_swap="none"
            >
                (t!("lapps.terminate"))
            </Button>
        }
        @if actions.stop {
            <Button
                class=SIZE_SMALL
                appearance=Outlined
                attrs=(attrs!("title" = &stop_hint))
                hx_post=(stop_path.clone())
                hx_swap="none"
            >
                (t!("lapps.stop"))
            </Button>
        }
        @if actions.start {
            <Button class=SIZE_SMALL variant=Brand hx_post=(action_path(&lapp.name, "start")) hx_swap="none">
                (t!("lapps.start"))
            </Button>
        }
        @if actions.open {
            <Button
                class=SIZE_SMALL
                variant=Brand
                attrs=(attrs!("title" = &open_hint))
                hx_post=(action_path(&lapp.name, "open"))
                hx_swap="none"
            >
                (t!("lapps.open"))
            </Button>
        }
    }
}

/// The menu of the lapp, with the button that opens it. An element that carries
/// `data-context-menu` with the same `id` opens it as a context menu too.
pub fn menu(lapp: &LappInfo, id: String) -> impl Renderable + '_ {
    let actions = Actions::of(lapp);
    let page = Page::lapp(&lapp.name).path();
    let open = action_path(&lapp.name, "open");
    let start = action_path(&lapp.name, "start");
    let stop = action_path(&lapp.name, STOP);
    let removal = remove::info_path(&lapp.name);
    let terminate_vals = terminate_vals();

    rsx! {
        <Dropdown id=(id.clone()) placement=BottomEnd>
            <DropdownMenu>
                <DropdownItem attrs=(attrs!(
                    "hx-get" = &page,
                    "hx-target" = &nav::PAGE_SELECTOR,
                    "hx-swap" = &"innerHTML",
                    "data-nav" = &""
                ))>
                    <DropdownItemIcon>(fontawesome::solid::Gear)</DropdownItemIcon>
                    <DropdownItemLabel>(t!("settings.title"))</DropdownItemLabel>
                </DropdownItem>
                @if actions.open {
                    <DropdownItem attrs=(attrs!("hx-post" = &open, "hx-swap" = &"none"))>
                        <DropdownItemLabel>(t!("lapps.open"))</DropdownItemLabel>
                    </DropdownItem>
                }
                @if actions.start {
                    <DropdownItem attrs=(attrs!("hx-post" = &start, "hx-swap" = &"none"))>
                        <DropdownItemLabel>(t!("lapps.start"))</DropdownItemLabel>
                    </DropdownItem>
                }
                @if actions.stop {
                    <DropdownItem attrs=(attrs!("hx-post" = &stop, "hx-swap" = &"none"))>
                        <DropdownItemLabel>(t!("lapps.stop"))</DropdownItemLabel>
                    </DropdownItem>
                }
                @if actions.terminate {
                    <DropdownItem
                        variant=Danger
                        attrs=(attrs!("hx-post" = &stop, "hx-vals" = &terminate_vals, "hx-swap" = &"none"))
                    >
                        <DropdownItemLabel>(t!("lapps.terminate"))</DropdownItemLabel>
                    </DropdownItem>
                }
                <Divider/>
                // The dialog asks before anything is removed.
                <DropdownItem
                    variant=Danger
                    attrs=(attrs!(
                        "hx-post" = &removal,
                        "hx-target" = &remove::BODY_SELECTOR,
                        "hx-swap" = &"innerHTML"
                    ))
                >
                    <DropdownItemIcon>(fontawesome::solid::Trash)</DropdownItemIcon>
                    <DropdownItemLabel>(t!("remove.button"))</DropdownItemLabel>
                </DropdownItem>
            </DropdownMenu>
        </Dropdown>
    }
}

/// The icon of the lapp: its own, which only ever goes into an `<img>`, or the one of a lapp
/// without any.
pub fn icon(lapp: &LappInfo) -> impl Renderable + '_ {
    let src = format!("/.laplace/icons/{}.png", lapp.name);
    rsx! {
        @if lapp.has_icon {
            <img class="lapp-icon" src=(src) alt="" draggable="false">
        } @else {
            <span class=(ICON, " lapp-icon lapp-icon-none")>(fontawesome::solid::PuzzlePiece)</span>
        }
    }
}

/// The page of the list of the lapps.
pub async fn page(reply: &mut Reply) {
    let lapps = fetch(Some(reply)).await;
    let leftover_names = leftover_names().await;
    let add_dialog = format!("open {}", add::DIALOG_ID);

    reply.push(rsx! {
        <div class=SPLIT>
            <h2 class=HEADING_M>(t!("lapps.title"))</h2>
            <div class=CLUSTER_GAP_XS>
                <Button class=SIZE_SMALL appearance=Plain hx_post=(crate::REFRESH_PATH) hx_swap="none">
                    <span class=(START, " ", ICON)>(fontawesome::solid::ArrowsRotate)</span>
                    (t!("lapps.refresh"))
                </Button>
                <Button class=SIZE_SMALL variant=Brand attrs=(attrs!("data-dialog" = &add_dialog))>
                    <span class=(START, " ", ICON)>(fontawesome::solid::Plus)</span>
                    (t!("nav.add_lapp"))
                </Button>
            </div>
        </div>
        (list(&lapps, &leftover_names, false))
    });
}

async fn leftover_names() -> Vec<String> {
    api::web_data_leftovers().await.unwrap_or_else(|err| {
        log::error!("Failed to get the window data leftovers: {err}");
        Vec::new()
    })
}

fn list<'a>(lapps: &'a [LappInfo], leftover_names: &'a [String], oob: bool) -> impl Renderable + 'a {
    rsx! {
        <div id=LIST_ID class=STACK hx-swap-oob=[oob.then_some("true")]>
            @if lapps.is_empty() {
                <p>(t!("lapps.none"))</p>
            }
            @for lapp in lapps {
                (row(lapp))
            }
            (leftovers(leftover_names))
        </div>
    }
}

pub(crate) fn row(lapp: &LappInfo) -> impl Renderable + '_ {
    let manifest = &lapp.manifest_settings;
    let lapp_page = Page::lapp(&lapp.name).path();
    let menu_id = format!("row-menu-{}", lapp.name);
    let update = action_path(&lapp.name, "update");
    let settings_hint = t!("lapps.settings_hint");
    let remove_title = t!("remove.button");

    rsx! {
        <div class=(SPLIT, " ", GAP_S, " lapp-row") data-context-menu=(menu_id.clone())>
            <div class=CLUSTER_GAP_S>
                (icon(lapp))
                <a
                    class=HEADING_M
                    href=(&lapp_page)
                    hx-get=(&lapp_page)
                    hx-target=(nav::PAGE_SELECTOR)
                    hx-swap="innerHTML"
                    data-nav=""
                >
                    (lapp.title())
                </a>
                @if !manifest.application.version.is_empty() {
                    <span class="lapp-version">(&manifest.application.version)</span>
                }
                (status(lapp))
            </div>
            <div class=CLUSTER_GAP_XS>
                <Switch
                    name="value"
                    value="true"
                    checked=(lapp.user_settings.enabled())
                    attrs=(control!(update, r#"{"field":"enabled"}"#))
                >
                    (t!("settings.enabled"))
                </Switch>
                (action_buttons(lapp))
                <Button
                    class=SIZE_SMALL
                    variant=Neutral
                    appearance=Plain
                    attrs=(attrs!("title" = &settings_hint, "data-nav" = &""))
                    hx_get = (Page::lapp(&lapp.name).path())
                    hx_target = (nav::PAGE_SELECTOR)
                    hx_swap = "innerHTML"
                >
                    <span class=ICON>(fontawesome::solid::Gear)</span>
                </Button>
                <Button
                    class=SIZE_SMALL
                    variant=Danger
                    appearance=Plain
                    attrs=(attrs!("title" = &remove_title, "aria-label" = &remove_title))
                    hx_post=(remove::info_path(&lapp.name))
                    hx_target=(remove::BODY_SELECTOR)
                    hx_swap="innerHTML"
                >
                    <span class=ICON>(fontawesome::solid::Trash)</span>
                </Button>
                (menu(lapp, menu_id.clone()))
            </div>
        </div>
    }
}

/// The names of the lapps that are gone but whose windows may have left data, each with a button
/// that cleans it.
fn leftovers(names: &[String]) -> impl Renderable + '_ {
    rsx! {
        @if !names.is_empty() {
            <div class=(STACK_GAP_XS, " lapp-row")>
                <strong>(t!("lapps.leftovers"))</strong>
                <span class="lapp-identity">(t!("lapps.leftovers_note"))</span>
                @for name in names {
                    <div class=(SPLIT, " ", GAP_S)>
                        <span>(name)</span>
                        <Button class=SIZE_SMALL appearance=Outlined hx_post=(action_path(name, "clean")) hx_swap="none">
                            (t!("lapps.clean"))
                        </Button>
                    </div>
                }
            </div>
        }
    }
}

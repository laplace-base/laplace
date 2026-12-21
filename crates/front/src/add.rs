//! Adding a lapp: the dialog where the user chooses a `.lar` archive, sees what it is and what it
//! asks for, and decides to update a lapp it is a version of or to install it as a new one.
//!
//! The file never leaves the launcher window but to the host: the form of the dialog asks
//! `/lar/inspect` when a file is chosen, [`route`] reads the file of the input and hands it to
//! `inspect_lar`; the buttons of the answer ask `/lar/install`.
//!
//! What goes wrong is told in the dialog, which covers the page; an installed lapp closes the
//! dialog and is told on the page. Both are notifications.

use std::collections::HashMap;

use const_format::concatcp;
use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use laplace_settings::lapp::access::Permission;
use laplace_settings::lapp::install::{InstallAction, InstallWarning, LarInspection};
use laplace_settings::lapp::{HttpHosts, LappSide};
use rust_i18n::t;
use wasm_bindgen_futures::JsFuture;
use wasm_dom as dom;
use web_sys::HtmlInputElement;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::class::{CLUSTER, GAP_S, GAP_XS, HEADING_S, SIZE_SMALL, SPLIT, STACK};
use wingy_hypertext::component::badge::Badge;
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::callout::Callout;
use wingy_hypertext::component::checkbox::Checkbox;
use wingy_hypertext::component::file_input::FileInput;
use wingy_hypertext::component::input::Input;
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::layout::dialog::{Dialog, DialogBody, DialogHeader};
use wingy_hypertext::variant::Variant::*;
use wingy_hypertext_web::layout::dialog::close_dialog;

use crate::nav::Page;
use crate::notifications::{self, Kind};
use crate::reply::Reply;
use crate::{api, lapps, settings};

/// The dialog; `data-dialog="open add-lapp"` on an element opens it.
pub const DIALOG_ID: &str = "add-lapp";

const FORM_ID: &str = "add-lapp-form";
const RESULT_ID: &str = "add-lapp-result";
const RESULT_SELECTOR: &str = concatcp!("#", RESULT_ID);

pub fn dialog() -> impl Renderable {
    rsx! {
        <Dialog id=DIALOG_ID>
            <DialogHeader>(t!("add.title"))</DialogHeader>
            <DialogBody>
                <div class=(STACK, " ", GAP_S)>
                    (file_form(false))
                    <div id=RESULT_ID class=(STACK, " ", GAP_S)></div>
                </div>
            </DialogBody>
        </Dialog>
    }
}

/// The form with the file input. Sent out of band after an installation, it takes the place of the
/// one with the installed file: the archive is spent, and the input is empty for the next one.
fn file_form(oob: bool) -> impl Renderable {
    rsx! {
        <form
            id=FORM_ID
            hx-post="/lar/inspect"
            hx-trigger="change"
            hx-target=RESULT_SELECTOR
            hx-swap="innerHTML"
            hx-swap-oob=[oob.then_some("true")]
        >
            <FileInput name="lar" accept=".lar" label=(t!("add.file")) />
        </form>
    }
}

/// Handles the action `path`, if it is one of the dialog.
pub async fn route(path: &str, params: &HashMap<String, String>, current: &Page<'_>, reply: &mut Reply) -> bool {
    match path {
        "/lar/inspect" => match chosen_file().await {
            Ok(Some((name, content))) => match api::inspect_lar(&name, &content).await {
                Ok(inspection) => reply.push(inspection_view(&inspection)),
                Err(err) => reply.push(failure(&t!("add.inspect_failed", error = err))),
            },
            // The file is taken back: nothing to show.
            Ok(None) => {},
            Err(err) => reply.push(failure(&t!("add.inspect_failed", error = err))),
        },
        "/lar/install" => {
            let param = |key: &str| params.get(key).cloned().unwrap_or_default();
            let name = param("name").trim().to_owned();
            let action = match param("action").as_str() {
                "update" => InstallAction::Update(name.clone()),
                _ => InstallAction::New(name.clone()),
            };

            if let InstallAction::Update(name) = &action {
                lapps::terminate_if_asked(name, params).await;
            }
            let installed = api::install_lar(&param("digest"), &action, params.contains_key("clean_web_data")).await;

            match installed {
                // Nothing is updated while the backend is busy with a call: the host keeps the
                // archive, and the dialog asks what to do and installs again.
                Err(_) if matches!(&action, InstallAction::Update(name) if lapps::is_stopping(name).await) => {
                    let vals = ["digest", "action", "name", "clean_web_data"]
                        .into_iter()
                        .filter_map(|key| Some((key.to_owned(), params.get(key)?.as_str().into())))
                        .collect();
                    reply.push(lapps::stopping_prompt(&name, path, &vals, RESULT_SELECTOR, "innerHTML"));
                },
                // The dialog is done with: the archive is spent, and the result is told on the page.
                Ok(lapp) => {
                    let message = match action {
                        InstallAction::Update(_) => t!("add.updated", name = lapp.name),
                        InstallAction::New(_) => t!("add.installed", name = lapp.name),
                    };
                    reply.notify(Kind::Success, message, Some(lapp.name.as_str()));
                    reply.push(file_form(true));
                    if let Some(dialog) = dom::existing::document().get_element_by_id(DIALOG_ID) {
                        close_dialog(dialog.clone(), dialog);
                    }
                    lapps::refresh(current, reply).await;
                },
                Err(err) => {
                    reply.push(failure(&t!("add.install_failed", error = err)));
                    reply.push(file_form(true));
                },
            }
        },
        _ => return false,
    }

    true
}

/// A failure, told in the dialog.
fn failure(error: &str) -> impl Renderable + '_ {
    log::error!("{error}");
    notifications::notify(Kind::Error, error, None)
}

/// The name and the content of the file chosen in the dialog, if one is.
async fn chosen_file() -> Result<Option<(String, Vec<u8>)>, String> {
    let js_error = |err| format!("{err:?}");
    let input: HtmlInputElement =
        dom::select_element_cast(concatcp!("#", FORM_ID, " input[type=file]")).map_err(|err| err.to_string())?;

    let Some(file) = input.files().and_then(|files| files.get(0)) else {
        return Ok(None);
    };

    let buffer = JsFuture::from(file.array_buffer()).await.map_err(js_error)?;
    Ok(Some((file.name(), js_sys::Uint8Array::new(&buffer).to_vec())))
}

fn warnings(warnings: &[InstallWarning]) -> impl Renderable + '_ {
    rsx! {
        @for &warning in warnings {
            @let name: &'static str = warning.into();
            <Callout variant=Warning class=SIZE_SMALL>(t!(format!("add.warning.{name}")))</Callout>
        }
    }
}

fn install_vals(digest: &str, action: &str, name: &str) -> String {
    serde_json::json!({ "digest": digest, "action": action, "name": name }).to_string()
}

/// What the archive is, what it asks for and what can be done with it.
fn inspection_view(inspection: &LarInspection) -> impl Renderable + '_ {
    let required = &inspection.required;
    let permissions = required
        .permissions
        .front
        .iter()
        .map(|&permission| Permission::Front(permission))
        .chain(
            required
                .permissions
                .back
                .iter()
                .map(|&permission| Permission::Back(permission)),
        );
    let permissions = permissions
        .map(|permission| match permission {
            Permission::Front(permission) => t!(format!("permissions.front.{}", permission.as_str())),
            Permission::Back(permission) => t!(format!("permissions.back.{}", permission.as_str())),
        })
        .collect::<Vec<_>>();
    let hosts: Vec<String> = [LappSide::Front, LappSide::Back]
        .into_iter()
        .flat_map(|side| match required.network.http.hosts(side).0 {
            HttpHosts::All => vec![t!("settings.any_host").into_owned()],
            HttpHosts::List(entries) => entries
                .iter()
                .map(|entry| settings::host_target_label(&entry.target))
                .collect(),
        })
        .collect();
    let lapp_requests: Vec<String> = required
        .lapp_requests
        .iter()
        .flat_map(|requests| {
            requests
                .outgoing
                .iter()
                .flatten()
                .map(move |rule| format!("{}: {}", requests.lapp_name, rule.request))
        })
        .collect();
    let new_vals = serde_json::json!({ "digest": inspection.digest, "action": "new" }).to_string();

    rsx! {
        <div class=(STACK, " ", GAP_XS)>
            <div class=(CLUSTER, " ", GAP_XS)>
                <span class=HEADING_S>(&inspection.title)</span>
                <span class="lapp-version">(&inspection.version)</span>
            </div>
            <div class=(CLUSTER, " ", GAP_XS, " lapp-identity")>
                @if let Some(id) = &inspection.id {
                    <span class="lapp-id">(id)</span>
                }
                @match &inspection.publisher_fingerprint {
                    Some(fingerprint) => {
                        <span>
                            (t!("lapps.publisher"))
                            @if let Some(publisher) = &inspection.publisher_name { " " (publisher) }
                            " " (&fingerprint[..fingerprint.len().min(8)])
                        </span>
                    }
                    None => {
                        @if let Some(publisher) = &inspection.publisher_name {
                            <span>(t!("lapps.publisher_unverified", name = publisher))</span>
                        }
                        <Badge variant=Warning appearance=Outlined>(t!("lapps.unsigned"))</Badge>
                    }
                }
            </div>
        </div>

        <div class=(STACK, " ", GAP_XS)>
            <strong>(t!("add.asks_for"))</strong>
            @if permissions.is_empty() && hosts.is_empty() && lapp_requests.is_empty() {
                <span>(t!("add.asks_for_nothing"))</span>
            }
            @if !permissions.is_empty() {
                <ul class="add-lapp-list">
                    @for permission in &permissions { <li>(permission)</li> }
                </ul>
            }
            @if !hosts.is_empty() {
                <span>(t!("add.hosts")) " " (hosts.join(", "))</span>
            }
            @if !lapp_requests.is_empty() {
                <span>(t!("add.lapp_requests")) " " (lapp_requests.join(", "))</span>
            }
            <span class="lapp-identity">(t!("add.nothing_granted"))</span>
        </div>

        @for candidate in &inspection.options.candidates {
            <div class=(STACK, " ", GAP_XS)>
                <div class=(SPLIT, " ", GAP_S)>
                    <span>(t!("add.installed_lapp", name = candidate.name))</span>
                    @if candidate.can_update {
                        <Button
                            class=SIZE_SMALL
                            variant=Brand
                            hx_post="/lar/install"
                            hx_vals=(install_vals(&inspection.digest, "update", &candidate.name))
                            hx_target=RESULT_SELECTOR
                            hx_swap="innerHTML"
                        >
                            (t!("add.update"))
                        </Button>
                    } @else {
                        <Badge variant=Danger appearance=Outlined>(t!("add.other_publisher"))</Badge>
                    }
                </div>
                (warnings(&candidate.warnings))
            </div>
        }

        <form class=(STACK, " ", GAP_XS) hx-post="/lar/install" hx-vals=(new_vals) hx-target=RESULT_SELECTOR hx-swap="innerHTML">
            (warnings(&inspection.options.new_lapp_warnings))
            // The button is at the right edge, as the update ones. The input has its label above it,
            // so the button is aligned with the bottom of the row — with the field itself.
            <div class=(SPLIT, " ", GAP_S, " wa-align-items-end")>
                @let name = inspection.new_name.as_ref().map(|name| name.as_str()).unwrap_or("");
                <Input name="name" value=name label=(t!("add.name")) required=true />
                <Button appearance=Outlined>(t!("add.install_new"))</Button>
            </div>
            // What a window has left at the origin of the name goes to the new lapp, unless it is
            // cleaned first. Always offered: the list of the leftovers can be wrong. Marked when it
            // names any.
            <div class=(STACK, " ", GAP_XS)>
                <Checkbox name="clean_web_data" value="true" checked=(!inspection.web_data_leftovers.is_empty())>
                    (t!("add.clean_web_data"))
                </Checkbox>
                <span class="lapp-identity">
                    @if inspection.web_data_leftovers.is_empty() {
                        (t!("add.clean_web_data_note"))
                    } @else {
                        (t!("add.clean_web_data_leftovers", names = inspection.web_data_leftovers.join(", ")))
                    }
                </span>
            </div>
        </form>
    }
}

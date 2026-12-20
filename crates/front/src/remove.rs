//! Removing a lapp: the button of its settings asks the host what the removal is about, and the
//! dialog asks the user — with a mark for the data of the default data directory, if there is any,
//! and a note about the data outside of it, which is never removed.

use std::collections::HashMap;
use std::fmt;

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, RenderableExt, rsx};
use laplace_settings::lapp::install::{RemovalInfo, RemovedData, WebDataCleaning};
use rust_i18n::t;
use wasm_dom as dom;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{CLUSTER, GAP_S, GAP_XS, STACK};
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::callout::Callout;
use wingy_hypertext::component::checkbox::Checkbox;
use wingy_hypertext::layout::dialog::{Dialog, DialogBody, DialogHeader};
use wingy_hypertext::variant::Variant::*;
use wingy_hypertext_web::layout::dialog::{close_dialog, open_dialog};

use crate::add::refresh_lapps;
use crate::api;
use crate::lapps::{ERRORS_ID, error_callout, is_stopping, stopping_prompt, terminate_if_asked};

const DIALOG_ID: &str = "remove-lapp";
const BODY_ID: &str = "remove-lapp-body";
pub const BODY_SELECTOR: &str = "#remove-lapp-body";

/// The path the button of the settings of the lapp `name` asks: [`route`] fills and opens the dialog.
pub fn info_path(name: &str) -> String {
    format!("/removal/{name}")
}

/// The dialog, empty until a removal is asked for.
pub fn dialog() -> impl Renderable {
    rsx! {
        <Dialog id=DIALOG_ID>
            <DialogHeader>(t!("remove.title"))</DialogHeader>
            <DialogBody>
                <div id=BODY_ID class=(STACK, " ", GAP_S)></div>
            </DialogBody>
        </Dialog>
    }
}

/// A message for the errors area of the launcher, out of band.
fn launcher_message(message: impl Renderable) -> String {
    rsx! {
        <div id=ERRORS_ID class=STACK hx-swap-oob="true">(message)</div>
    }
    .render()
    .into_inner()
}

fn failure(name: &str, error: impl fmt::Display) -> String {
    let error = t!("remove.failed", name = name, error = error);
    log::error!("{error}");
    launcher_message(error_callout(&error))
}

/// Handles the action `path`, if it is one of the removal.
pub async fn route(path: &str, params: &HashMap<String, String>) -> Option<String> {
    let dialog = || dom::existing::document().get_element_by_id(DIALOG_ID);

    if let Some(name) = path.strip_prefix("/removal/") {
        return Some(match api::removal_info(name).await {
            Ok(info) => {
                if let Some(dialog) = dialog() {
                    open_dialog(dialog);
                }
                confirmation(&info).render().into_inner()
            },
            Err(err) => failure(name, err),
        });
    }

    let name = path.strip_prefix("/remove/")?;
    terminate_if_asked(name, params).await;
    let result = api::remove_lapp(
        name,
        params.contains_key("remove_data"),
        params.contains_key("clean_web_data"),
    )
    .await;

    // Nothing is removed while the backend is busy with a call: the dialog asks what to do, and
    // removes again with the same marks.
    if result.is_err() && is_stopping(name).await {
        let vals = ["remove_data", "clean_web_data"]
            .into_iter()
            .filter(|mark| params.contains_key(*mark))
            .map(|mark| (mark.to_owned(), "true".into()))
            .collect();
        return Some(
            stopping_prompt(name, path, &vals, BODY_SELECTOR, "innerHTML")
                .render()
                .into_inner(),
        );
    }

    if let Some(dialog) = dialog() {
        close_dialog(dialog.clone(), dialog);
    }
    // The lapp is out of the registry even if something of it is left.
    refresh_lapps();

    Some(match result {
        Ok(removed) => {
            let message = match removed.data {
                RemovedData::None => t!("remove.done", name = name),
                RemovedData::Removed => t!("remove.done_with_data", name = name),
                RemovedData::Kept(path) => t!("remove.done_data_kept", name = name, path = path.display()),
            };
            // The window data that stays is listed under the lapps, to be cleaned later.
            let web_data = match removed.web_data {
                WebDataCleaning::Cleaned => None,
                WebDataCleaning::Skipped => Some((Neutral, t!("remove.web_data_kept", name = name))),
                WebDataCleaning::Failed(error) => {
                    Some((Warning, t!("remove.web_data_failed", name = name, error = error)))
                },
            };
            launcher_message(rsx! {
                <Callout variant=Success>(message)</Callout>
                @if let Some((variant, text)) = &web_data {
                    <Callout variant=(*variant)>(text)</Callout>
                }
            })
        },
        Err(err) => failure(name, err),
    })
}

/// What is asked of the user: the lapp, its data in the default directory — removed only with the
/// mark — and its data outside of it, which stays.
fn confirmation(info: &RemovalInfo) -> impl Renderable + '_ {
    let path = format!("/remove/{}", info.name);
    let external = info
        .external_data_dir
        .as_ref()
        .filter(|_| info.has_external_data)
        .map(|dir| dir.display().to_string());

    rsx! {
        <form class=(STACK, " ", GAP_S) hx-post=(path) hx-target=BODY_SELECTOR hx-swap="innerHTML">
            <div class=(STACK, " ", GAP_XS)>
                <strong>(t!("remove.question", title = info.title, name = info.name))</strong>
                @if let Some(id) = &info.id {
                    <span class="lapp-identity">(id)</span>
                }
            </div>
            @if info.has_default_data {
                <div class=(STACK, " ", GAP_XS)>
                    <span>(t!("remove.data", path = info.default_data_dir.display()))</span>
                    <Checkbox name="remove_data" value="true">(t!("remove.with_data"))</Checkbox>
                    <span class="lapp-identity">(t!("remove.data_kept_note"))</span>
                </div>
            }
            @if let Some(external) = &external {
                <Callout variant=Neutral>(t!("remove.external_data", path = external))</Callout>
            }
            // What the window of the lapp kept in the web storage: cleaned unless the user says no.
            <div class=(STACK, " ", GAP_XS)>
                <Checkbox name="clean_web_data" value="true" checked=true>(t!("remove.clean_web_data"))</Checkbox>
                <span class="lapp-identity">(t!("remove.clean_web_data_note"))</span>
            </div>
            <div class=(CLUSTER, " ", GAP_XS)>
                <Button variant=Danger>(t!("remove.confirm"))</Button>
                <Button appearance=Plain attrs=(attrs!("type" = &"button", "data-dialog" = &"close"))>
                    (t!("remove.cancel"))
                </Button>
            </div>
        </form>
    }
}

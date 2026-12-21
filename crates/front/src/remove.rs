//! Removing a lapp: the button of its page or the item of its menu asks the host what the removal
//! is about, and the dialog asks the user — with a mark for the data of the default data
//! directory, if there is any, and a note about the data outside of it, which is never removed.

use std::collections::HashMap;

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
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

use crate::lapps::{is_stopping, stopping_prompt, terminate_if_asked};
use crate::nav::{self, Page};
use crate::notifications::Kind;
use crate::reply::Reply;
use crate::{api, lapps};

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

/// Handles the action `path`, if it is one of the removal.
pub async fn route(path: &str, params: &HashMap<String, String>, current: &Page<'_>, reply: &mut Reply) -> bool {
    let dialog = || dom::existing::document().get_element_by_id(DIALOG_ID);

    if let Some(name) = path.strip_prefix("/removal/") {
        match api::removal_info(name).await {
            Ok(info) => {
                if let Some(dialog) = dialog() {
                    open_dialog(dialog);
                }
                reply.push(confirmation(&info));
            },
            Err(err) => reply.error(t!("remove.failed", name = name, error = err), Some(name)),
        }
        return true;
    }

    let Some(name) = path.strip_prefix("/remove/") else {
        return false;
    };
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
        reply.push(stopping_prompt(name, path, &vals, BODY_SELECTOR, "innerHTML"));
        return true;
    }

    if let Some(dialog) = dialog() {
        close_dialog(dialog.clone(), dialog);
    }

    match result {
        Ok(removed) => {
            // The window data that stays is listed under the lapps, to be cleaned later.
            match removed.web_data {
                WebDataCleaning::Cleaned => {},
                WebDataCleaning::Skipped => reply.notify(Kind::Info, t!("remove.web_data_kept", name = name), None),
                WebDataCleaning::Failed(error) => reply.notify(
                    Kind::Warning,
                    t!("remove.web_data_failed", name = name, error = error),
                    None,
                ),
            }
            let message = match removed.data {
                RemovedData::None => t!("remove.done", name = name),
                RemovedData::Removed => t!("remove.done_with_data", name = name),
                RemovedData::Kept(path) => t!("remove.done_data_kept", name = name, path = path.display()),
            };
            reply.notify(Kind::Success, message, None);
        },
        Err(err) => reply.error(t!("remove.failed", name = name, error = err), None),
    }

    // The lapp is out of the registry even if something of it is left: its page is no more, and
    // the list takes its place.
    if *current == Page::lapp(name) {
        let list = Page::Lapps;
        let mut page = Reply::default();
        lapps::page(&mut page).await;
        reply.push_into(nav::PAGE_ID, page);
        reply.push(nav::nav(&list, true));
        nav::replace_location(&list);
    } else {
        lapps::refresh(current, reply).await;
    }

    true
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

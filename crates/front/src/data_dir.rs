//! Changing the data directory of a lapp: its page asks the host what the change is about — where
//! the path leads and what is there, nothing being changed yet — and the dialog asks the user,
//! with a mark that forgets the version the lapp last ran with: it is of the data that stays in the
//! directory before. The data is never moved.

use std::collections::HashMap;

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use laplace_settings::lapp::update::{DataDirInfo, UpdateQuery};
use rust_i18n::t;
use wasm_dom as dom;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{GAP_S, STACK};
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::callout::Callout;
use wingy_hypertext::component::checkbox::Checkbox;
use wingy_hypertext::layout::dialog::{Dialog, DialogBody, DialogHeader};
use wingy_hypertext::variant::Variant::*;
use wingy_hypertext_web::layout::dialog::{close_dialog, open_dialog};

use crate::nav::Page;
use crate::notifications::Kind;
use crate::reply::Reply;
use crate::settings::{self, Section};
use crate::{CLUSTER_GAP_XS, STACK_GAP_S, STACK_GAP_XS, api, lapps};

const DIALOG_ID: &str = "data-dir";
const BODY_ID: &str = "data-dir-body";
pub const BODY_SELECTOR: &str = "#data-dir-body";

/// The values of the button that asks for the default directory.
pub const DEFAULT_VALS: &str = r#"{"default":"true"}"#;

/// The mark of the confirmation that forgets the version of the last run.
const RESET_VERSION: &str = "reset_version";

/// The path the settings of the lapp `name` ask with a new directory: [`route`] fills and opens
/// the dialog.
pub fn check_path(name: &str) -> String {
    format!("/data-dir/{name}")
}

fn set_path(name: &str) -> String {
    format!("/data-dir/{name}/set")
}

/// The dialog, empty until a change is asked for.
pub fn dialog() -> impl Renderable {
    rsx! {
        <Dialog id=DIALOG_ID>
            <DialogHeader>(t!("data_dir.title"))</DialogHeader>
            <DialogBody>
                <div id=BODY_ID class=(STACK, " ", GAP_S)></div>
            </DialogBody>
        </Dialog>
    }
}

/// The directory `params` ask for: none is the default one.
fn asked_dir(params: &HashMap<String, String>) -> Result<Option<String>, String> {
    if params.contains_key("default") {
        return Ok(None);
    }
    match params.get("path").map(|path| path.trim()) {
        Some(path) if !path.is_empty() => Ok(Some(path.to_owned())),
        _ => Err(t!("data_dir.no_path").into_owned()),
    }
}

/// Handles the action `path`, if it is one of the data directory.
pub async fn route(path: &str, params: &HashMap<String, String>, current: &Page<'_>, reply: &mut Reply) -> bool {
    let Some(rest) = path.strip_prefix("/data-dir/") else {
        return false;
    };
    let dialog = || dom::existing::document().get_element_by_id(DIALOG_ID);

    let Some(name) = rest.strip_suffix("/set") else {
        let name = rest;
        let info = match asked_dir(params) {
            Ok(dir) => api::data_dir_info(name, dir.as_deref())
                .await
                .map_err(|err| err.to_string()),
            Err(err) => Err(err),
        };
        match info {
            Ok(info) => {
                if let Some(dialog) = dialog() {
                    open_dialog(dialog);
                }
                reply.push(confirmation(&info));
            },
            Err(err) => reply.error(t!("data_dir.failed", name = name, error = err), Some(name)),
        }
        return true;
    };

    if let Some(dialog) = dialog() {
        close_dialog(dialog.clone(), dialog);
    }
    let updated = match asked_dir(params) {
        Ok(dir) => {
            let query = UpdateQuery::new(name)
                .data_dir(dir.map(Into::into))
                .reset_last_run_version(params.contains_key(RESET_VERSION));
            api::update_lapp(&query).await.map_err(|err| err.to_string())
        },
        Err(err) => Err(err),
    };

    reply.forget_stopping(name);
    match updated {
        Ok(lapp) => {
            reply.notify(
                Kind::Success,
                t!("data_dir.changed", name = name, path = lapp.data_dir.display()),
                Some(name),
            );
            // The directory is the one of the next instance: the backend stops first, and it is
            // busy with a call.
            if lapp.is_stopping {
                reply.ask_stopping(name);
            }
            if *current == Page::lapp(name) {
                reply.push(settings::section(&lapp, &[], Section::DataDir, true));
            }
        },
        Err(err) => reply.error(t!("data_dir.failed", name = name, error = err), Some(name)),
    }
    lapps::refresh(current, reply).await;

    true
}

/// What is asked of the user: the new directory and what is there, the data that stays where it
/// is, and whether the version of the last run is forgotten — marked from the start for a
/// directory without data, which is of no version yet.
fn confirmation(info: &DataDirInfo) -> impl Renderable + '_ {
    let path = set_path(&info.name);
    // The directory goes on as the user has given it; none is the default one.
    let vals = match &info.data_dir {
        Some(dir) => serde_json::json!({ "path": dir.display().to_string() }).to_string(),
        None => DEFAULT_VALS.to_owned(),
    };
    let state = if !info.exists {
        t!("data_dir.will_be_created")
    } else if info.has_data {
        t!("data_dir.has_data")
    } else {
        t!("data_dir.is_empty")
    };
    let shared = info
        .shared_with
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");

    rsx! {
        <form class=STACK_GAP_S hx-post=(path) hx-vals=(vals) hx-swap="none">
            <div class=STACK_GAP_XS>
                <strong>(t!("data_dir.question", name = info.name))</strong>
                <code class="lapp-data-dir">(info.path.display().to_string())</code>
                <span>(state)</span>
            </div>
            <span>(t!("data_dir.not_moved", path = info.current.display()))</span>
            @if info.is_external {
                <Callout variant=Neutral>(t!("data_dir.external"))</Callout>
            }
            @if !shared.is_empty() {
                <Callout variant=Warning>(t!("data_dir.shared", paths = shared))</Callout>
            }
            @if let Some(version) = &info.last_run_version {
                <div class=STACK_GAP_XS>
                    <Checkbox name=RESET_VERSION value="true" checked=(!info.has_data)>
                        (t!("data_dir.reset_version", version = version))
                    </Checkbox>
                    <span class="lapp-identity">(t!("data_dir.reset_version_note"))</span>
                </div>
            }
            <div class=CLUSTER_GAP_XS>
                <Button variant=Brand>(t!("data_dir.confirm"))</Button>
                <Button appearance=Plain attrs=(attrs!("type" = &"button", "data-dialog" = &"close"))>
                    (t!("remove.cancel"))
                </Button>
            </div>
        </form>
    }
}

#[cfg(test)]
pub(crate) fn confirmation_html(info: &DataDirInfo) -> String {
    use hypertext::RenderableExt;

    confirmation(info).render().into_inner()
}

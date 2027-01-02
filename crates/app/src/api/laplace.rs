use std::fmt::Display;

use laplace_domain::lapp::name::{LappName, ReservedLappName};
use laplace_settings::lapp::access::{FrontPermission, Permission};
use laplace_settings::lapp::install::{Removed, WebDataCleaning};
use laplace_settings::lapp::update::UpdateQuery;
use laplace_settings::lapp::{LappInfo, LappSide};
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager as _, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

#[cfg(target_os = "android")]
use crate::android;
use crate::assets::{is_navigation_allowed, lapp_url};
use crate::lapps::data_dir::DataDirInfo;
use crate::lapps::install::{InstallAction, LarInspection, RemovalInfo};
use crate::lapps::{LappError, LappResult, webdata};
use crate::{PendingLar, State, links};

#[tauri::command]
pub fn get_lang(state: tauri::State<State>) -> String {
    state.lang.get()
}

/// Chooses the language of the platform and keeps it.
#[tauri::command]
pub fn set_lang(webview_window: WebviewWindow, state: tauri::State<State>, lang: &str) -> Result<(), String> {
    require_launcher(webview_window.label(), "set_lang").map_err(reject)?;
    state.lang.set(lang).map_err(reject)
}

/// Lets a command of platform management through only from the launcher window.
///
/// Every such command lives in this module and calls it first.
pub fn require_launcher(window_label: &str, command: &'static str) -> LappResult<()> {
    if ReservedLappName::check_launcher(window_label) {
        Ok(())
    } else {
        Err(LappError::LauncherOnly {
            command,
            window: window_label.into(),
        })
    }
}

fn reject(err: impl Display) -> String {
    let message = err.to_string();
    log::error!("{message}");
    message
}

#[tauri::command]
pub fn get_lapps(webview_window: WebviewWindow, state: tauri::State<State>) -> Result<Vec<LappInfo>, String> {
    require_launcher(webview_window.label(), "get_lapps").map_err(reject)?;
    Ok(state.lapps_info())
}

/// Writes the user settings file and stops the backend if the change needs it. The lapp whose
/// backend is still busy is told as stopping: the launcher asks whether to wait or to terminate it.
#[tauri::command]
pub async fn update_lapp(
    app: AppHandle,
    webview_window: WebviewWindow,
    query: UpdateQuery,
) -> Result<LappInfo, String> {
    require_launcher(webview_window.label(), "update_lapp").map_err(reject)?;
    let state = app.state::<State>();
    let (lapp, updated) = state.lapps.update_lapp(query).await.map_err(reject)?;
    let lapp_info = state.lapp_info(&lapp);

    // The policy of a page is fixed when it loads, so an open window takes the new one on reload.
    let changes_csp = updated.changes_hosts_of(LappSide::Front)
        || [updated.allow_permission, updated.deny_permission]
            .into_iter()
            .flatten()
            .any(|permission| {
                matches!(
                    permission,
                    Permission::Front(FrontPermission::Http | FrontPermission::Websocket)
                )
            });
    if changes_csp && let Some(window) = app.get_webview_window(&updated.lapp_name) {
        window
            .reload()
            .unwrap_or_else(|err| log::warn!("Failed to reload the window of lapp '{}': {err}", updated.lapp_name));
    }

    // The title is of the window too.
    if updated.title.is_some()
        && let Some(window) = app.get_webview_window(&updated.lapp_name)
    {
        window
            .set_title(&lapp.lapp().title())
            .unwrap_or_else(|err| log::warn!("Failed to rename the window of lapp '{}': {err}", updated.lapp_name));
    }

    Ok(lapp_info)
}

/// What making `data_dir` the data directory of the lapp `name` is about — the default one, if
/// none — for the launcher to ask the user: where it leads and what is there. Nothing is changed.
#[tauri::command]
pub fn data_dir_info(
    webview_window: WebviewWindow,
    state: tauri::State<State>,
    name: &str,
    data_dir: Option<std::path::PathBuf>,
) -> Result<DataDirInfo, String> {
    require_launcher(webview_window.label(), "data_dir_info").map_err(reject)?;

    state
        .lapps
        .data_dir_info(name, data_dir, state.assets.root())
        .map_err(reject)
}

/// The header of `inspect_lar` with the percent-encoded name of the archive file.
pub const FILE_NAME_HEADER: &str = "x-file-name";

/// The key of the JSON body of a command with its bytes in base64.
pub const BASE64_BODY_KEY: &str = "base64";

/// The bytes of the body of a command. Not every IPC carries a raw body — on Android none does —
/// and the message of the webview is then JSON: the bytes of the launcher turn into
/// `{"base64": "…"}` in it. An array of numbers, which is what a `Uint8Array` becomes in that JSON
/// by itself, is taken too.
fn body_bytes(body: &tauri::ipc::InvokeBody) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    use serde::Deserialize as _;

    const NOT_BYTES_MESSAGE: &str = "The body of the command is not bytes";

    match body {
        tauri::ipc::InvokeBody::Raw(bytes) => Ok(bytes.clone()),
        tauri::ipc::InvokeBody::Json(value) => match value.get(BASE64_BODY_KEY) {
            Some(encoded) => base64::engine::general_purpose::STANDARD
                .decode(
                    encoded
                        .as_str()
                        .ok_or_else(|| format!("{NOT_BYTES_MESSAGE}: base64 is not a string"))?,
                )
                .map_err(|err| format!("{NOT_BYTES_MESSAGE}: {err}")),
            None => Vec::<u8>::deserialize(value).map_err(|err| format!("{NOT_BYTES_MESSAGE}: {err}")),
        },
    }
}

/// Reads and checks a lapp archive — the raw body of the command, the file the user has chosen in
/// the launcher — tells what it is and what can be done with it, and keeps it for `install_lar`.
#[tauri::command]
pub async fn inspect_lar(
    app: AppHandle,
    webview_window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<LarInspection, String> {
    require_launcher(webview_window.label(), "inspect_lar").map_err(reject)?;
    let content = body_bytes(request.body()).map_err(reject)?;
    let file_name = request
        .headers()
        .get(FILE_NAME_HEADER)
        .and_then(|name| name.to_str().ok())
        .map(|name| {
            percent_encoding::percent_decode_str(name)
                .decode_utf8_lossy()
                .into_owned()
        })
        .unwrap_or_default();

    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<State>();
        let inspection = state.lapps.inspect_lar(&content, &file_name)?;
        *state.pending_lar.lock().unwrap_or_else(|err| err.into_inner()) = Some(PendingLar { file_name, content });
        Ok(inspection)
    })
    .await
    .map_err(|err| reject(format!("The archive inspection task has failed: {err}")))?
    .map_err(|err: LappError| reject(err))
}

/// Installs the archive `inspect_lar` has kept, if it is the one with `digest`, as `action` says. A
/// new lapp gets its scheme at once; an open window of an updated one is reloaded.
#[tauri::command]
pub async fn install_lar(
    app: AppHandle,
    webview_window: WebviewWindow,
    digest: String,
    action: InstallAction,
    clean_web_data: bool,
) -> Result<LappInfo, String> {
    require_launcher(webview_window.label(), "install_lar").map_err(reject)?;

    // A new lapp gets what a window has left at the origin of its name. With `clean_web_data` the
    // origin is cleaned first, whether the name is a known leftover or not — the list of those can
    // be wrong — and the lapp is not installed if it cannot be. A name that is taken or cannot name
    // a lapp is left to the installation to refuse.
    if let InstallAction::New(name) = &action
        && clean_web_data
        && LappName::validate(name).is_ok()
        && app.state::<State>().lapps.get_entry(name).is_none()
    {
        clean_origin(&app, name).await.map_err(|err| {
            reject(format!(
                "The window data at the origin of '{name}' is not cleaned: {err}"
            ))
        })?;
    }
    let state = app.state::<State>();
    let pending = state.pending_lar.lock().unwrap_or_else(|err| err.into_inner()).take();
    let pending = pending
        .ok_or_else(|| LappError::Install("no archive has been inspected".into()))
        .map_err(reject)?;
    let installed = state
        .lapps
        .install_lar(
            &pending.content,
            &pending.file_name,
            &digest,
            &action,
            clean_web_data,
            state.assets.root(),
        )
        .await;
    // The archive is kept for the next try: the user waits for the backend or terminates it.
    if matches!(installed, Err(LappError::Stopping(_))) {
        *state.pending_lar.lock().unwrap_or_else(|err| err.into_inner()) = Some(pending);
    }
    let info = state.with_files(installed.map_err(reject)?);

    match action {
        InstallAction::New(name) => crate::register_lapp_scheme(&app, &name).map_err(reject)?,
        InstallAction::Update(name) => {
            if let Some(window) = app.get_webview_window(&name) {
                window
                    .reload()
                    .unwrap_or_else(|err| log::warn!("Failed to reload the window of lapp '{name}': {err}"));
            }
        },
    }
    Ok(info)
}

/// What removing the lapp `name` is about, for the launcher to ask the user: the lapp and its data.
#[tauri::command]
pub fn removal_info(
    webview_window: WebviewWindow,
    state: tauri::State<State>,
    name: &str,
) -> Result<RemovalInfo, String> {
    require_launcher(webview_window.label(), "removal_info").map_err(reject)?;

    state.lapps.removal_info(name, state.assets.root()).map_err(reject)
}

/// Removes the lapp `name`, closing its window; its data only with `remove_data`, and only that of
/// its default data directory; what its window kept at its origin only with `clean_web_data`.
/// Nothing is removed while the backend is still busy: the launcher asks whether to wait or to
/// terminate it, and removes again.
#[tauri::command]
pub async fn remove_lapp(
    app: AppHandle,
    webview_window: WebviewWindow,
    name: String,
    remove_data: bool,
    clean_web_data: bool,
) -> Result<Removed, String> {
    require_launcher(webview_window.label(), "remove_lapp").map_err(reject)?;

    if let Some(window) = app.get_webview_window(&name) {
        window
            .destroy()
            .unwrap_or_else(|err| log::warn!("Failed to close the window of lapp '{name}': {err}"));
    }

    let state = app.state::<State>();
    let data = state
        .lapps
        .remove_lapp(&name, remove_data, state.assets.root())
        .await
        .map_err(reject)?;

    // The window of a lapp installed later under this name is not the one of this lapp.
    #[cfg(not(target_os = "android"))]
    state
        .forgotten_windows
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .insert(name.clone());

    let web_data = if clean_web_data {
        match clean_origin(&app, &name).await {
            Ok(()) => WebDataCleaning::Cleaned,
            Err(err) => {
                log::error!("The window data of lapp '{name}' is not cleaned: {err}");
                WebDataCleaning::Failed(err)
            },
        }
    } else {
        WebDataCleaning::Skipped
    };
    Ok(Removed { data, web_data })
}

/// How long the cleaning page has to clear the storages of its origin.
const CLEAN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Cleans what the window of the removed lapp `name` kept at its origin: a hidden window at that
/// origin gets the cleaning page from the host, which clears the storages and reports with
/// `web_data_cleaned`. The name is forgotten as a leftover only if everything is cleared.
async fn clean_origin(app: &AppHandle, name: &str) -> Result<(), String> {
    let state = app.state::<State>();
    if LappName::validate(name).is_err() || state.lapps.get_entry(name).is_some() {
        return Err(format!("'{name}' is not a removed lapp"));
    }
    // The scheme of a lapp removed by hand while the platform ran is not there yet.
    crate::register_lapp_scheme(app, name).map_err(|err| err.to_string())?;

    let (sender, receiver) = std::sync::mpsc::channel();
    state
        .cleanings
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .insert(name.to_owned(), sender);

    let label = webdata::clean_label(name);
    if let Some(window) = app.get_webview_window(&label) {
        window.destroy().ok();
    }
    let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::CustomProtocol(lapp_url(name))).title("Laplace");
    #[cfg(not(target_os = "android"))]
    let builder = builder.visible(false);
    #[cfg(target_os = "android")]
    let builder = builder.activity_name(android::LAPP_ACTIVITY);
    let window = builder.build().map_err(|err| err.to_string())?;

    let reported = tauri::async_runtime::spawn_blocking(move || receiver.recv_timeout(CLEAN_TIMEOUT))
        .await
        .map_err(|err| err.to_string())?;
    window.destroy().ok();
    state
        .cleanings
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .remove(name);

    match reported {
        Ok(errors) if errors.is_empty() => {
            state.lapps.forget_web_data(name);
            Ok(())
        },
        Ok(errors) => Err(errors.join("; ")),
        Err(_) => Err("the cleaning page has not reported".into()),
    }
}

/// The report of the cleaning page of the calling window: what it has failed to clear. Of a
/// cleaning window it goes to the cleaning that waits for it; of the window of a lapp, which starts
/// with the page once, it is only logged — the page goes on to the lapp either way.
#[tauri::command]
pub fn web_data_cleaned(webview_window: WebviewWindow, state: tauri::State<State>, errors: Vec<String>) {
    let label = webview_window.label();
    let Some(name) = webdata::cleaned_name(label) else {
        if errors.is_empty() {
            log::info!("The window of lapp '{label}' has cleared the data of its origin");
        } else {
            log::error!(
                "The window of lapp '{label}' has not cleared the data of its origin: {}",
                errors.join("; ")
            );
        }
        return;
    };

    let sender = state
        .cleanings
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .remove(name);
    match sender {
        Some(sender) => drop(sender.send(errors)),
        None => log::warn!("Window '{label}' reports a cleaning nobody has asked for"),
    }
}

/// The names of the lapps that are gone but whose windows may have left data at their origins.
#[tauri::command]
pub fn web_data_leftovers(webview_window: WebviewWindow, state: tauri::State<State>) -> Result<Vec<String>, String> {
    require_launcher(webview_window.label(), "web_data_leftovers").map_err(reject)?;
    Ok(state.lapps.web_data_leftovers())
}

/// Cleans what the window of the removed lapp `name` kept at its origin.
#[tauri::command]
pub async fn clean_web_data(app: AppHandle, webview_window: WebviewWindow, name: String) -> Result<(), String> {
    require_launcher(webview_window.label(), "clean_web_data").map_err(reject)?;
    clean_origin(&app, &name).await.map_err(reject)
}

/// Stops the backend of the lapp `name` after the calls in its queue. The lapp whose backend is
/// still busy is told as stopping: asked again, the command waits for the same stop.
#[tauri::command]
pub async fn stop_lapp(app: AppHandle, webview_window: WebviewWindow, name: String) -> Result<LappInfo, String> {
    require_launcher(webview_window.label(), "stop_lapp").map_err(reject)?;
    let state = app.state::<State>();
    let lapp = state.lapps.stop_lapp(&name).await.map_err(reject)?;
    Ok(state.lapp_info(&lapp))
}

/// Starts the backend of the lapp `name`, if it is not running: a lapp without a frontend has no
/// window whose requests would start it.
#[tauri::command]
pub async fn start_lapp(app: AppHandle, webview_window: WebviewWindow, name: String) -> Result<LappInfo, String> {
    require_launcher(webview_window.label(), "start_lapp").map_err(reject)?;
    let state = app.state::<State>();
    let lapp = state.lapps.start_lapp(&name).await.map_err(reject)?;
    Ok(state.lapp_info(&lapp))
}

/// Stops the backend of the lapp `name` at once, interrupting its call in progress.
#[tauri::command]
pub async fn terminate_lapp(app: AppHandle, webview_window: WebviewWindow, name: String) -> Result<LappInfo, String> {
    require_launcher(webview_window.label(), "terminate_lapp").map_err(reject)?;
    let state = app.state::<State>();
    let lapp = state.lapps.terminate_lapp(&name).await.map_err(reject)?;
    Ok(state.lapp_info(&lapp))
}

/// Opens `url` in the browser of the system for the lapp of the calling window, which needs the
/// `open_links` permission; the user is asked first, unless the decisions about the lapp say not
/// to. `false` is the user saying no.
#[tauri::command]
pub async fn open_link(app: AppHandle, webview_window: WebviewWindow, url: String) -> Result<bool, String> {
    links::open(&app, webview_window.label(), &url).await.map_err(reject)
}

/// Async, since building a window in a synchronous command deadlocks on Windows.
#[tauri::command]
pub async fn open_lapp(
    handle: AppHandle,
    webview_window: WebviewWindow,
    state: tauri::State<'_, State>,
    name: &str,
) -> Result<(), String> {
    require_launcher(webview_window.label(), "open_lapp").map_err(reject)?;
    log::debug!("Open lapp: {name}");

    let lapp = state.lapps.check_open(name).map_err(reject)?;
    let title = lapp.title();

    // The window label is the lapp name — that is what `handle_http` routes by — so a lapp has a
    // single window, and opening it again raises the one that is there instead of failing on the
    // label that is taken.
    if let Some(window) = handle.get_webview_window(name) {
        log::debug!("Lapp '{name}' is already open");
        raise(&window, name);
        return Ok(());
    }

    let builder = WebviewWindowBuilder::new(&handle, name, WebviewUrl::CustomProtocol(lapp_url(name)))
        .title(title)
        .on_download(|_view, event| {
            match event {
                DownloadEvent::Requested { url, destination } => {
                    log::debug!("Download: Requested {url:?}, {destination:?}")
                },
                DownloadEvent::Finished { url, path, success: _ } => {
                    log::debug!("Download: Finished {url:?}, {path:?}")
                },
                _ => log::debug!("Download: other event"),
            }
            true
        })
        .on_page_load(|_window, payload| match payload.event() {
            PageLoadEvent::Started => {
                log::debug!("{} starting loading", payload.url());
            },
            PageLoadEvent::Finished => {
                log::debug!("{} finished loading", payload.url());
            },
        })
        // Not out of its own frontend: neither to another lapp nor to an external site. A link to
        // a site is for the browser of the system, if the lapp may open links.
        .on_navigation({
            let lapp_name = name.to_owned();
            let app = handle.clone();
            move |url| {
                let allowed = is_navigation_allowed(&lapp_name, url);
                if allowed {
                    log::debug!("Navigation: {url}");
                } else if links::is_external(&lapp_name, url) {
                    links::open_denied(&app, &lapp_name, url);
                } else {
                    log::warn!("Lapp '{lapp_name}' is denied the navigation to '{url}'");
                }
                allowed
            }
        })
        // A window opened by the lapp would be neither filtered nor routed to it: a link to a site
        // is for the browser of the system too.
        .on_new_window({
            let lapp_name = name.to_owned();
            let app = handle.clone();

            move |url, _features| {
                if links::is_external(&lapp_name, &url) {
                    links::open_denied(&app, &lapp_name, &url);
                } else {
                    log::warn!("Lapp '{lapp_name}' is denied opening a new window for '{url}'");
                }
                NewWindowResponse::Deny
            }
        });

    let builder = cfg_select! {
        target_os = "android" => builder.activity_name(android::LAPP_ACTIVITY),
        // Shown as it was closed, not on its way there: the window is restored when it is built.
        _ => builder.visible(false),
    };

    let window = builder
        .build()
        .map_err(|err| reject(format!("Failed to open the window of lapp '{name}': {err}")))?;

    #[cfg(target_os = "linux")]
    enable_media_stream(&window, name);

    cfg_select! {
        target_os = "android" => drop(window),
        _ => {
            let is_forgotten = state
                .forgotten_windows
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .remove(name);
            // After the plugin, which restores the window on the main thread once it is built.
            let shown = window.clone();
            let lapp_name = name.to_owned();
            window
                .run_on_main_thread(move || {
                    if is_forgotten {
                        crate::windows::reset(&shown);
                    }
                    shown
                        .show()
                        .and_then(|()| shown.set_focus())
                        .unwrap_or_else(|err| log::warn!("Failed to show the window of lapp '{lapp_name}': {err}"));
                })
                .unwrap_or_else(|err| log::warn!("Failed to show the window of lapp '{name}': {err}"));
        },
    }

    Ok(())
}

/// WebKitGTK has no `navigator.mediaDevices` until it is told to; what the window gets through it
/// is decided on every request (`devices`).
#[cfg(target_os = "linux")]
fn enable_media_stream(window: &WebviewWindow, name: &str) {
    use webkit2gtk::{SettingsExt as _, WebViewExt as _};

    window
        .with_webview(|webview| {
            if let Some(settings) = webview.inner().settings() {
                settings.set_enable_media_stream(true);
            }
        })
        .unwrap_or_else(|err| log::warn!("The window of lapp '{name}' has no media devices: {err}"));
}

/// Brings the window that is already open back in front of the user.
#[cfg(not(target_os = "android"))]
fn raise(window: &tauri::WebviewWindow, name: &str) {
    if let Err(err) = window.set_focus() {
        log::warn!("Failed to focus the window of lapp '{name}': {err:#}");
    }
}

/// The window is an activity in a task of its own, which `set_focus` does not raise — it is a no-op
/// on Android — so the task is moved to the front through the activity instead.
#[cfg(target_os = "android")]
fn raise(_window: &tauri::WebviewWindow, name: &str) {
    match android::move_lapp_window_to_front(name) {
        Ok(true) => {},
        Ok(false) => log::warn!("No window of lapp '{name}' to bring to the front"),
        Err(err) => log::warn!("Failed to bring the window of lapp '{name}' to the front: {err:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_is_bytes_raw_or_as_json_numbers() {
        use tauri::ipc::InvokeBody;

        assert_eq!(body_bytes(&InvokeBody::Raw(vec![1, 2, 255])), Ok(vec![1, 2, 255]));
        assert_eq!(
            body_bytes(&InvokeBody::Json(serde_json::json!([1, 2, 255]))),
            Ok(vec![1, 2, 255])
        );
        assert_eq!(body_bytes(&InvokeBody::Json(serde_json::json!([]))), Ok(Vec::new()));
        assert_eq!(
            body_bytes(&InvokeBody::Json(serde_json::json!({ "base64": "AQL/" }))),
            Ok(vec![1, 2, 255])
        );
        assert_eq!(
            body_bytes(&InvokeBody::Json(serde_json::json!({ "base64": "" }))),
            Ok(Vec::new())
        );

        for not_bytes in [
            serde_json::json!({ "a": 1 }),
            serde_json::json!([1, 256]),
            serde_json::json!("lar"),
            serde_json::json!({ "base64": "not base64!" }),
            serde_json::json!({ "base64": 1 }),
        ] {
            assert!(body_bytes(&InvokeBody::Json(not_bytes.clone())).is_err(), "{not_bytes}");
        }
    }

    #[test]
    fn only_the_launcher_window_passes() {
        assert!(require_launcher(ReservedLappName::LAUNCHER, "get_lapps").is_ok());

        assert!(require_launcher("echo", "stop_lapp").is_err());
        assert!(require_launcher("echo", "start_lapp").is_err());
        assert!(require_launcher("echo", "terminate_lapp").is_err());
        assert!(require_launcher("echo", "set_lang").is_err());
        assert!(require_launcher("echo", "inspect_lar").is_err());
        assert!(require_launcher("echo", "install_lar").is_err());
        assert!(require_launcher("echo", "removal_info").is_err());
        assert!(require_launcher("echo", "remove_lapp").is_err());
        assert!(require_launcher("echo", "web_data_leftovers").is_err());
        assert!(require_launcher("echo", "clean_web_data").is_err());
        assert!(require_launcher("clean:echo", "clean_web_data").is_err());
        let err = require_launcher("echo", "update_lapp").unwrap_err();
        assert!(matches!(
            &err,
            LappError::LauncherOnly { command: "update_lapp", window } if window == "echo"
        ));
        assert_eq!(
            err.to_string(),
            "Command 'update_lapp' is only available to the launcher, not to the window 'echo'"
        );
    }
}

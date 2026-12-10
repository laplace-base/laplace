use std::fmt::Display;

use laplace_settings::lapp::access::{FrontPermission, Permission};
use laplace_settings::lapp::update::UpdateQuery;
use laplace_settings::lapp::{self, LappInfo, LappSide};
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager as _, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

#[cfg(target_os = "android")]
use crate::android;
use crate::assets::{is_navigation_allowed, lapp_url};
use crate::lapps::install::{InstallAction, LarInspection, RemovalInfo, RemovedData};
use crate::lapps::{LappError, LappResult};
use crate::{PendingLar, State};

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
    if lapp::is_main(window_label) {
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
    Ok(state.lapps.lapps())
}

/// Runs off the main thread: it writes the user settings file and waits for a call in progress
/// to stop the backend.
#[tauri::command]
pub async fn update_lapp(
    app: AppHandle,
    webview_window: WebviewWindow,
    query: UpdateQuery,
) -> Result<LappInfo, String> {
    require_launcher(webview_window.label(), "update_lapp").map_err(reject)?;
    let handle = app.clone();
    let (lapp_info, updated) = tauri::async_runtime::spawn_blocking(move || {
        handle
            .state::<State>()
            .lapps()
            .update_lapp(query)
            .map(|(lapp, updated)| (lapp.info(&updated.lapp_name), updated))
    })
    .await
    .map_err(|err| reject(format!("The lapp update task has failed: {err}")))?
    .map_err(reject)?;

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

    Ok(lapp_info)
}

/// The header of `inspect_lar` with the percent-encoded name of the archive file.
pub const FILE_NAME_HEADER: &str = "x-file-name";

/// Reads and checks a lapp archive — the raw body of the command, the file the user has chosen in
/// the launcher — tells what it is and what can be done with it, and keeps it for `install_lar`.
#[tauri::command]
pub async fn inspect_lar(
    app: AppHandle,
    webview_window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<LarInspection, String> {
    require_launcher(webview_window.label(), "inspect_lar").map_err(reject)?;
    let tauri::ipc::InvokeBody::Raw(content) = request.body() else {
        return Err(reject("The archive is not sent as the raw body"));
    };
    let content = content.clone();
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
) -> Result<LappInfo, String> {
    require_launcher(webview_window.label(), "install_lar").map_err(reject)?;
    let handle = app.clone();
    let install_action = action.clone();
    let info = tauri::async_runtime::spawn_blocking(move || {
        let state = handle.state::<State>();
        let pending = state.pending_lar.lock().unwrap_or_else(|err| err.into_inner()).take();
        let pending = pending.ok_or_else(|| LappError::Install("no archive has been inspected".into()))?;
        state.lapps.install_lar(
            &pending.content,
            &pending.file_name,
            &digest,
            &install_action,
            state.assets.root(),
        )
    })
    .await
    .map_err(|err| reject(format!("The lapp installation task has failed: {err}")))?
    .map_err(reject)?;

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
/// its default data directory. Runs off the main thread: it waits for a call in progress to stop
/// the backend.
#[tauri::command]
pub async fn remove_lapp(
    app: AppHandle,
    webview_window: WebviewWindow,
    name: String,
    remove_data: bool,
) -> Result<RemovedData, String> {
    require_launcher(webview_window.label(), "remove_lapp").map_err(reject)?;

    if let Some(window) = app.get_webview_window(&name) {
        window
            .destroy()
            .unwrap_or_else(|err| log::warn!("Failed to close the window of lapp '{name}': {err}"));
    }

    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<State>();
        state.lapps.remove_lapp(&name, remove_data, state.assets.root())
    })
    .await
    .map_err(|err| reject(format!("The lapp removal task has failed: {err}")))?
    .map_err(reject)
}

/// Runs off the main thread: it waits for a call in progress to stop the backend.
#[tauri::command]
pub async fn stop_lapp(app: AppHandle, webview_window: WebviewWindow, name: String) -> Result<LappInfo, String> {
    require_launcher(webview_window.label(), "stop_lapp").map_err(reject)?;
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<State>()
            .lapps()
            .stop_lapp(&name)
            .map(|lapp| lapp.info(&name))
    })
    .await
    .map_err(|err| reject(format!("The lapp stop task has failed: {err}")))?
    .map_err(reject)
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
    let title = state.lapps().check_open(name).map_err(reject)?.title(name);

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
        // Not out of its own frontend: neither to another lapp nor to an external site.
        .on_navigation({
            let lapp_name = name.to_owned();
            move |url| {
                let allowed = is_navigation_allowed(&lapp_name, url);
                if allowed {
                    log::debug!("Navigation: {url}");
                } else {
                    log::warn!("Lapp '{lapp_name}' is denied the navigation to '{url}'");
                }
                allowed
            }
        })
        // A window opened by the lapp would be neither filtered nor routed to it.
        .on_new_window({
            let lapp_name = name.to_owned();

            move |url, _features| {
                log::warn!("Lapp '{lapp_name}' is denied opening a new window for '{url}'");
                NewWindowResponse::Deny
            }
        });

    #[cfg(target_os = "android")]
    let builder = builder.activity_name(android::LAPP_ACTIVITY);

    builder
        .build()
        .map(drop)
        .map_err(|err| reject(format!("Failed to open the window of lapp '{name}': {err}")))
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
    fn only_the_launcher_window_passes() {
        assert!(require_launcher(lapp::MAIN_NAME, "get_lapps").is_ok());

        assert!(require_launcher("echo", "stop_lapp").is_err());
        assert!(require_launcher("echo", "set_lang").is_err());
        assert!(require_launcher("echo", "inspect_lar").is_err());
        assert!(require_launcher("echo", "install_lar").is_err());
        assert!(require_launcher("echo", "removal_info").is_err());
        assert!(require_launcher("echo", "remove_lapp").is_err());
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

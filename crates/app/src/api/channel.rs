//! The commands of the channel between the frontend and the backend of a lapp; the lapp is the one
//! named by the label of the calling window, as for `handle_http`.

use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager as _, WebviewWindow};

use crate::State;

/// Subscribes the calling window to the messages of its backend; a reloaded window subscribes anew.
#[tauri::command]
pub fn subscribe(app: AppHandle, webview_window: WebviewWindow, channel: Channel) -> Result<(), String> {
    let lapp_name = webview_window.label();
    app.state::<State>()
        .lapps
        .subscribe(
            lapp_name,
            Box::new(move |message| {
                channel
                    .send(InvokeResponseBody::Raw(message))
                    .map_err(|err| err.to_string())
            }),
        )
        .map_err(Into::into)
        .inspect_err(|err| log::error!("{err}"))
}

/// Hands a message of the calling window to its backend.
#[tauri::command]
pub async fn send_to_back(app: AppHandle, webview_window: WebviewWindow, message: Vec<u8>) -> Result<(), String> {
    let lapp_name = webview_window.label().to_owned();

    tauri::async_runtime::spawn_blocking(move || app.state::<State>().lapps.send_to_back(&lapp_name, &message))
        .await
        .map_err(|err| format!("The message handling task has failed: {err}"))
        .and_then(|result| result.map_err(Into::into))
        .inspect_err(|err| log::error!("{err}"))
}

use laplace_common_api::{frame, http};
use tauri::ipc::{InvokeBody, InvokeResponseBody};
use tauri::{AppHandle, Manager as _};
use thiserror::Error;
use wasmtime::component::bindgen;

pub use self::exports::laplace::lapp::types::{Header, Method, Request, Response, Uri};
use crate::State;
use crate::api::body::{self, Carrier};
use crate::lapps::LappError;

bindgen!({
    path: "../../wit",
    world: "back",
    exports: { default: async },
});

pub mod convert {
    use super::http::StatusCode;
    use super::*;

    pub fn to_method_name(method: &Method) -> &'static str {
        match method {
            Method::Get => "GET",
            Method::Head => "HEAD",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
            Method::Connect => "CONNECT",
            Method::Options => "OPTIONS",
            Method::Trace => "TRACE",
            Method::Patch => "PATCH",
        }
    }

    pub fn into_wit_http_method(method: http::Method) -> Method {
        match method {
            method if method == http::Method::GET => Method::Get,
            method if method == http::Method::POST => Method::Post,
            method if method == http::Method::PUT => Method::Put,
            method if method == http::Method::DELETE => Method::Delete,
            method if method == http::Method::HEAD => Method::Head,
            method if method == http::Method::OPTIONS => Method::Options,
            method if method == http::Method::CONNECT => Method::Connect,
            method if method == http::Method::PATCH => Method::Patch,
            method if method == http::Method::TRACE => Method::Trace,
            _ => Method::Get,
        }
    }

    pub fn into_wit_http_uri(uri: http::Uri) -> Uri {
        Uri {
            scheme: uri.scheme_str().unwrap_or_default().into(),
            authority: uri
                .authority()
                .map(|authority| authority.to_string())
                .unwrap_or_default(),
            path_and_query: uri
                .path_and_query()
                .map(|path_and_query| path_and_query.to_string())
                .unwrap_or_default(),
        }
    }

    pub fn into_wit_http_header(header: http::Header) -> Header {
        Header {
            name: header.name,
            value: header.value,
        }
    }

    pub fn into_wit_http_request(request: http::Request) -> Request {
        let http::Request {
            method,
            uri,
            version,
            headers,
            body,
        } = request;

        Request {
            method: into_wit_http_method(method),
            uri: into_wit_http_uri(uri),
            version: format!("{version:?}"),
            headers: headers.into_iter().map(into_wit_http_header).collect(),
            body,
        }
    }

    pub fn from_wit_http_version(version: &str) -> http::Version {
        match version {
            "HTTP/0.9" => http::Version::HTTP_09,
            "HTTP/1.0" => http::Version::HTTP_10,
            "HTTP/1.1" => http::Version::HTTP_11,
            "HTTP/2.0" => http::Version::HTTP_2,
            "HTTP/3.0" => http::Version::HTTP_3,
            _ => http::Version::HTTP_11,
        }
    }

    pub fn from_wit_http_response(response: Response) -> Result<http::Response, http::status::InvalidStatusCode> {
        Ok(http::Response {
            status: StatusCode::from_u16(response.status)?,
            version: from_wit_http_version(&response.version),
            headers: response
                .headers
                .into_iter()
                .map(|header| http::Header {
                    name: header.name,
                    value: header.value,
                })
                .collect(),
            body: response.body,
        })
    }
}

#[derive(Debug, Error)]
pub enum HttpError {
    #[error(transparent)]
    Lapp(#[from] LappError),

    #[error("Lapp '{name}' returned an invalid response: {error}")]
    InvalidResponse {
        name: String,
        error: http::status::InvalidStatusCode,
    },
}

/// The header of `request_lapp` with the percent-encoded name of the lapp the request is for.
pub const LAPP_HEADER: &str = "x-lapp-name";

/// The request of a command: a frame of bytes (`laplace_common_api::frame`) that is its body, raw
/// or in base64, and the way the answer goes back. A body of the request over `max_body_len` is
/// refused before it is copied.
pub fn read_request(body: &InvokeBody, max_body_len: usize) -> Result<(http::Request, Carrier), String> {
    let frame = body::bytes_within(body, max_body_len.saturating_add(frame::MAX_OVERHEAD))?;
    let request = frame::decode_request(frame).map_err(|err| format!("The request is not read: {err}"))?;
    Ok((request, Carrier::of(body)))
}

/// The answer of a command with `response`: its frame, the way the request has come.
pub fn write_response(response: &http::Response, carrier: Carrier) -> Result<InvokeResponseBody, String> {
    let frame = frame::encode_response(response).map_err(|err| format!("The response is not sent: {err}"))?;
    Ok(carrier.answer(frame))
}

fn reject(err: impl ToString) -> String {
    let message = err.to_string();
    log::error!("{message}");
    message
}

/// Hands the request of a lapp frontend to the backend of the same lapp — the one named by the
/// label of the calling window. The request is the body of the command and the response is its
/// answer, both as frames of bytes: no body goes as JSON.
///
/// A lapp that is not registered, may not be called or fails to handle the request is reported by
/// an error, which rejects the `invoke` promise of the frontend.
#[tauri::command]
pub async fn handle_http(
    app: AppHandle,
    webview_window: tauri::WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<tauri::ipc::Response, String> {
    let state = app.state::<State>();
    let (request, carrier) = read_request(request.body(), state.lapps.max_body_len()).map_err(reject)?;
    let response = process_http(&state, webview_window.label(), request)
        .await
        .map_err(reject)?;

    write_response(&response, carrier)
        .map(tauri::ipc::Response::new)
        .map_err(reject)
}

/// Hands a request of the calling window to the backend of the lapp of its manifest that the
/// [`LAPP_HEADER`] of the command names — the one the user has bound it to, or the one of that
/// name — if both lapps agree. The request and the response go as in [`handle_http`].
#[tauri::command]
pub async fn request_lapp(
    app: AppHandle,
    webview_window: tauri::WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<tauri::ipc::Response, String> {
    let state = app.state::<State>();
    let lapp = request
        .headers()
        .get(LAPP_HEADER)
        .and_then(|name| name.to_str().ok())
        .map(|name| {
            percent_encoding::percent_decode_str(name)
                .decode_utf8_lossy()
                .into_owned()
        })
        .ok_or_else(|| {
            reject(format!(
                "The command has no '{LAPP_HEADER}' header: the lapp is not named"
            ))
        })?;
    let (request, carrier) = read_request(request.body(), state.lapps.max_body_len()).map_err(reject)?;
    let response = process_lapp_request(&state, webview_window.label(), &lapp, request)
        .await
        .map_err(reject)?;

    write_response(&response, carrier)
        .map(tauri::ipc::Response::new)
        .map_err(reject)
}

pub async fn process_http(state: &State, lapp_name: &str, request: http::Request) -> Result<http::Response, HttpError> {
    let response = state
        .lapps
        .handle_http(lapp_name, convert::into_wit_http_request(request))
        .await?;

    convert::from_wit_http_response(response).map_err(|error| HttpError::InvalidResponse {
        name: lapp_name.into(),
        error,
    })
}

/// The request of `caller` to the lapp `target`: [`request_lapp`] without Tauri.
pub async fn process_lapp_request(
    state: &State,
    caller: &str,
    requested: &str,
    request: http::Request,
) -> Result<http::Response, HttpError> {
    let response = state
        .lapps
        .request_lapp(caller, requested, convert::into_wit_http_request(request))
        .await?;

    convert::from_wit_http_response(response).map_err(|error| HttpError::InvalidResponse {
        name: requested.into(),
        error,
    })
}

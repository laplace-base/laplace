use std::future::Future;

use js_sys::{Object, Reflect};
use laplace_common_api::frame::{self, FrameError};
pub use laplace_common_api::http::*;
use wasm_bindgen::JsValue;

use crate::body::{answer_bytes, binary_body};
use crate::{try_invoke, try_invoke_with_options};

/// The header of `request_lapp` with the percent-encoded name of the lapp the request is for.
const LAPP_HEADER: &str = "x-lapp-name";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The request or the response could not be converted to or from a JS value.
    #[error("Value conversion error: {0}")]
    Serde(#[from] serde_wasm_bindgen::Error),

    /// The request could not be put into the bytes of a command, or the response read from them.
    #[error("Frame error: {0}")]
    Frame(#[from] FrameError),

    /// The host has answered with something else than bytes.
    #[error("The answer of the host is not read: {0}")]
    Answer(String),

    /// The host has failed to handle the request, e.g. the lapp is not loaded or its backend has
    /// failed.
    #[error("Invoke handling error: {0}")]
    Invoke(String),
}

impl From<JsValue> for Error {
    fn from(rejection: JsValue) -> Self {
        Self::Invoke(rejection.as_string().unwrap_or_else(|| format!("{rejection:?}")))
    }
}

/// Sends `request` to the backend of the lapp. The request and the response go as bytes
/// (`laplace_common_api::frame`): a body is not turned into JSON on the way.
pub fn handle_http(request: &Request) -> Result<impl Future<Output = Result<Response, Error>> + 'static, Error> {
    let body = binary_body(&frame::encode_request(request)?)?;

    Ok(async move {
        let answer = try_invoke("handle_http", body).await?;
        Ok(frame::decode_response(answer_bytes(answer)?)?)
    })
}

/// Sends `request` to the backend of the lapp `lapp` of the manifest — the one the user has bound
/// the name to, or the one of that name. Both lapps have to agree: this one by its manifest
/// (`[[required.lapp_requests]]`) and its user, that one by its user.
pub fn request_lapp(
    lapp: &str,
    request: &Request,
) -> Result<impl Future<Output = Result<Response, Error>> + 'static, Error> {
    let body = binary_body(&frame::encode_request(request)?)?;
    let headers = Object::new();
    Reflect::set(
        &headers,
        &LAPP_HEADER.into(),
        &js_sys::encode_uri_component(lapp).into(),
    )?;
    let options = Object::new();
    Reflect::set(&options, &"headers".into(), &headers)?;

    Ok(async move {
        let answer = try_invoke_with_options("request_lapp", body, options.into()).await?;
        Ok(frame::decode_response(answer_bytes(answer)?)?)
    })
}

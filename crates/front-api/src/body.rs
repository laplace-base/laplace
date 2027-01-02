//! The bytes a command of the host is given as its body, and the bytes it answers with. Where the
//! IPC of the webview carries raw bodies they go as they are; where it does not — on Android — the
//! message is JSON, and the bytes are `{"base64": "…"}` in it, both ways.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use js_sys::{Array, ArrayBuffer, Function, Object, Reflect, Uint8Array};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

use crate::http::Error;

/// The key of the JSON body of a command with its bytes in base64.
const BASE64_BODY_KEY: &str = "base64";

/// `bytes` as the JSON body of a command: `{"base64": "…"}`.
fn base64_body(bytes: Uint8Array) -> JsValue {
    let encoded = STANDARD.encode(bytes.to_vec());
    let body = Object::new();
    Reflect::set(&body, &BASE64_BODY_KEY.into(), &encoded.into()).ok();
    body.into()
}

/// `content` as the body of a command: raw bytes that turn into base64 by themselves if the
/// message of the command is sent as JSON — on Android always, elsewhere when the raw way has
/// failed. `JSON.stringify` asks a value for its `toJSON` first, so the bytes are given one;
/// without it they would go as an array of numbers. Sent raw, the bytes are not encoded at all.
pub fn binary_body(content: &[u8]) -> Result<JsValue, Error> {
    thread_local! {
        static ENCODE: Function = Closure::<dyn Fn(Uint8Array) -> JsValue>::new(base64_body)
            .into_js_value()
            .unchecked_into();
    }

    let body = Uint8Array::from(content);
    // Bound in JavaScript, so that the bytes and their `toJSON` are collected together.
    let to_json = ENCODE.with(|encode| encode.bind1(&JsValue::NULL, &body));
    Reflect::set(&body, &"toJSON".into(), &to_json)?;
    Ok(body.into())
}

/// The bytes a command has answered with: an `ArrayBuffer` of a raw answer, `{"base64": "…"}` of a
/// JSON one, or an array of numbers — what raw bytes become in JSON by themselves.
pub fn answer_bytes(answer: JsValue) -> Result<Vec<u8>, Error> {
    if answer.is_instance_of::<ArrayBuffer>() || answer.is_instance_of::<Uint8Array>() || Array::is_array(&answer) {
        return Ok(Uint8Array::new(&answer).to_vec());
    }

    let encoded = Reflect::get(&answer, &BASE64_BODY_KEY.into())
        .ok()
        .and_then(|encoded| encoded.as_string())
        .ok_or_else(|| Error::Answer("it is not bytes".into()))?;
    STANDARD
        .decode(encoded)
        .map_err(|err| Error::Answer(format!("its base64 is not read: {err}")))
}

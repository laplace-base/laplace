use laplace_front_api::http::Error;
use laplace_front_api::{invoke_without_args, try_invoke, try_invoke_with_options};
use laplace_settings::lapp::LappInfo;
use laplace_settings::lapp::install::{InstallAction, LarInspection, RemovalInfo, Removed};
use laplace_settings::lapp::update::{DataDirInfo, UpdateQuery};
use serde::Serialize;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

pub async fn get_lang() -> JsValue {
    invoke_without_args("get_lang").await
}

#[derive(Serialize)]
struct LangArgs<'a> {
    lang: &'a str,
}

/// Keeps `lang` as the language of the platform.
pub async fn set_lang(lang: &str) -> Result<(), Error> {
    try_invoke("set_lang", serde_wasm_bindgen::to_value(&LangArgs { lang })?).await?;
    Ok(())
}

/// `bytes` as the JSON body of a command: `{"base64": "…"}`.
fn base64_body(bytes: js_sys::Uint8Array) -> JsValue {
    use base64::Engine as _;

    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes.to_vec());
    let body = js_sys::Object::new();
    js_sys::Reflect::set(&body, &"base64".into(), &encoded.into()).ok();
    body.into()
}

/// `content` as the body of a command: raw bytes that turn into base64 by themselves if the
/// message of the command is sent as JSON — on Android always, elsewhere when the raw way has
/// failed. `JSON.stringify` asks a value for its `toJSON` first, so the bytes are given one;
/// without it they would go as an array of numbers. Sent raw, the bytes are not encoded at all.
fn binary_body(content: &[u8]) -> Result<JsValue, Error> {
    thread_local! {
        static ENCODE: js_sys::Function = Closure::<dyn Fn(js_sys::Uint8Array) -> JsValue>::new(base64_body)
            .into_js_value()
            .unchecked_into();
    }

    let body = js_sys::Uint8Array::from(content);
    // Bound in JavaScript, so that the bytes and their `toJSON` are collected together.
    let to_json = ENCODE.with(|encode| encode.bind1(&JsValue::NULL, &body));
    js_sys::Reflect::set(&body, &"toJSON".into(), &to_json)?;
    Ok(body.into())
}

/// Hands the archive `content` of the file `file_name` to the host as the raw body of the command;
/// what the archive is and what can be done with it.
pub async fn inspect_lar(file_name: &str, content: &[u8]) -> Result<LarInspection, Error> {
    let headers = js_sys::Object::new();
    let name = js_sys::encode_uri_component(file_name);
    js_sys::Reflect::set(&headers, &"x-file-name".into(), &name.into())?;
    let options = js_sys::Object::new();
    js_sys::Reflect::set(&options, &"headers".into(), &headers)?;

    let inspection = try_invoke_with_options("inspect_lar", binary_body(content)?, options.into()).await?;

    Ok(serde_wasm_bindgen::from_value(inspection)?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallArgs<'a> {
    digest: &'a str,
    action: &'a InstallAction,
    clean_web_data: bool,
}

/// Installs the archive inspected last, if it is the one with `digest`; the lapp as it is after.
/// With `clean_web_data`, what the window of a removed lapp of the new name has left is cleaned
/// first.
pub async fn install_lar(digest: &str, action: &InstallAction, clean_web_data: bool) -> Result<LappInfo, Error> {
    let args = serde_wasm_bindgen::to_value(&InstallArgs {
        digest,
        action,
        clean_web_data,
    })?;
    Ok(serde_wasm_bindgen::from_value(try_invoke("install_lar", args).await?)?)
}

#[derive(Serialize)]
struct NameArgs<'a> {
    name: &'a str,
}

/// What removing the lapp `name` is about: the lapp and its data.
pub async fn removal_info(name: &str) -> Result<RemovalInfo, Error> {
    let info = try_invoke("removal_info", serde_wasm_bindgen::to_value(&NameArgs { name })?).await?;
    Ok(serde_wasm_bindgen::from_value(info)?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoveArgs<'a> {
    name: &'a str,
    remove_data: bool,
    clean_web_data: bool,
}

/// Removes the lapp `name`: the data of its default data directory with `remove_data`, what its
/// window kept at its origin with `clean_web_data`; what has become of both.
pub async fn remove_lapp(name: &str, remove_data: bool, clean_web_data: bool) -> Result<Removed, Error> {
    let args = serde_wasm_bindgen::to_value(&RemoveArgs {
        name,
        remove_data,
        clean_web_data,
    })?;
    Ok(serde_wasm_bindgen::from_value(try_invoke("remove_lapp", args).await?)?)
}

/// The names of the lapps that are gone but whose windows may have left data at their origins.
pub async fn web_data_leftovers() -> Result<Vec<String>, Error> {
    let names = try_invoke("web_data_leftovers", JsValue::UNDEFINED).await?;
    Ok(serde_wasm_bindgen::from_value(names)?)
}

/// Cleans what the window of the removed lapp `name` kept at its origin.
pub async fn clean_web_data(name: &str) -> Result<(), Error> {
    try_invoke("clean_web_data", serde_wasm_bindgen::to_value(&NameArgs { name })?).await?;
    Ok(())
}

/// The registered lapps, without the launcher, by name.
pub async fn get_lapps() -> Result<Vec<LappInfo>, Error> {
    let lapps = try_invoke("get_lapps", JsValue::UNDEFINED).await?;
    Ok(serde_wasm_bindgen::from_value(lapps)?)
}

/// Opens the window of the lapp `name`, or raises it if it is open.
pub async fn open_lapp(name: &str) -> Result<(), Error> {
    try_invoke("open_lapp", serde_wasm_bindgen::to_value(&NameArgs { name })?).await?;
    Ok(())
}

#[derive(Serialize)]
struct UpdateArgs<'a> {
    query: &'a UpdateQuery,
}

/// Changes the user decisions about a lapp; the lapp as it is after.
pub async fn update_lapp(query: &UpdateQuery) -> Result<LappInfo, Error> {
    let info = try_invoke("update_lapp", serde_wasm_bindgen::to_value(&UpdateArgs { query })?).await?;
    Ok(serde_wasm_bindgen::from_value(info)?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DataDirArgs<'a> {
    name: &'a str,
    data_dir: Option<&'a str>,
}

/// What making `data_dir` the data directory of the lapp `name` is about; none is the default one.
/// Nothing is changed.
pub async fn data_dir_info(name: &str, data_dir: Option<&str>) -> Result<DataDirInfo, Error> {
    let args = serde_wasm_bindgen::to_value(&DataDirArgs { name, data_dir })?;
    Ok(serde_wasm_bindgen::from_value(
        try_invoke("data_dir_info", args).await?,
    )?)
}

/// Starts the backend of the lapp `name`, if it is not running: for a lapp without a window.
pub async fn start_lapp(name: &str) -> Result<LappInfo, Error> {
    let info = try_invoke("start_lapp", serde_wasm_bindgen::to_value(&NameArgs { name })?).await?;
    Ok(serde_wasm_bindgen::from_value(info)?)
}

/// Stops the backend of the lapp `name`; its window, if open, stays. A backend that is still busy
/// with a call is told as stopping: asked again, the stop is waited for more.
pub async fn stop_lapp(name: &str) -> Result<LappInfo, Error> {
    let info = try_invoke("stop_lapp", serde_wasm_bindgen::to_value(&NameArgs { name })?).await?;
    Ok(serde_wasm_bindgen::from_value(info)?)
}

/// Stops the backend of the lapp `name` at once, interrupting its call in progress.
pub async fn terminate_lapp(name: &str) -> Result<LappInfo, Error> {
    let info = try_invoke("terminate_lapp", serde_wasm_bindgen::to_value(&NameArgs { name })?).await?;
    Ok(serde_wasm_bindgen::from_value(info)?)
}

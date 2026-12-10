use laplace_front_api::http::Error;
use laplace_front_api::{invoke_without_args, try_invoke, try_invoke_with_options};
use laplace_settings::lapp::LappInfo;
use laplace_settings::lapp::install::{InstallAction, LarInspection, RemovalInfo, RemovedData};
use laplace_settings::lapp::update::UpdateQuery;
use serde::Serialize;
use wasm_bindgen::JsValue;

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

/// Hands the archive `content` of the file `file_name` to the host as the raw body of the command;
/// what the archive is and what can be done with it.
pub async fn inspect_lar(file_name: &str, content: &[u8]) -> Result<LarInspection, Error> {
    let headers = js_sys::Object::new();
    let name = js_sys::encode_uri_component(file_name);
    js_sys::Reflect::set(&headers, &"x-file-name".into(), &name.into())?;
    let options = js_sys::Object::new();
    js_sys::Reflect::set(&options, &"headers".into(), &headers)?;

    let body = js_sys::Uint8Array::from(content);
    let inspection = try_invoke_with_options("inspect_lar", body.into(), options.into()).await?;

    Ok(serde_wasm_bindgen::from_value(inspection)?)
}

#[derive(Serialize)]
struct InstallArgs<'a> {
    digest: &'a str,
    action: &'a InstallAction,
}

/// Installs the archive inspected last, if it is the one with `digest`; the lapp as it is after.
pub async fn install_lar(digest: &str, action: &InstallAction) -> Result<LappInfo, Error> {
    let args = serde_wasm_bindgen::to_value(&InstallArgs { digest, action })?;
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
}

/// Removes the lapp `name`, and the data of its default data directory with `remove_data`; what has
/// become of that data.
pub async fn remove_lapp(name: &str, remove_data: bool) -> Result<RemovedData, Error> {
    let args = serde_wasm_bindgen::to_value(&RemoveArgs { name, remove_data })?;
    Ok(serde_wasm_bindgen::from_value(try_invoke("remove_lapp", args).await?)?)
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

/// Stops the backend of the lapp `name`; its window, if open, stays.
pub async fn stop_lapp(name: &str) -> Result<LappInfo, Error> {
    let info = try_invoke("stop_lapp", serde_wasm_bindgen::to_value(&NameArgs { name })?).await?;
    Ok(serde_wasm_bindgen::from_value(info)?)
}

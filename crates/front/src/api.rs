use laplace_front_api::http::Error;
use laplace_front_api::{invoke_without_args, try_invoke};
use laplace_settings::lapp::LappInfo;
use serde::Serialize;
use wasm_bindgen::JsValue;

pub async fn get_lang() -> JsValue {
    invoke_without_args("get_lang").await
}

#[derive(Serialize)]
struct NameArgs<'a> {
    name: &'a str,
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

/// Stops the backend of the lapp `name`; its window, if open, stays.
pub async fn stop_lapp(name: &str) -> Result<LappInfo, Error> {
    let info = try_invoke("stop_lapp", serde_wasm_bindgen::to_value(&NameArgs { name })?).await?;
    Ok(serde_wasm_bindgen::from_value(info)?)
}

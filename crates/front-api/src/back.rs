//! The channel to the backend of the lapp: the window subscribes to the messages its backend sends,
//! and sends its own to the backend (`Lapp::on_message` of the back SDK).

use js_sys::{Function, Object, Reflect, Uint8Array};
use serde::Serialize;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::{Closure, wasm_bindgen};

use crate::http::Error;
use crate::try_invoke;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"])]
    type Channel;

    #[wasm_bindgen(constructor, js_namespace = ["window", "__TAURI__", "core"])]
    fn new() -> Channel;

    #[wasm_bindgen(method, setter)]
    fn set_onmessage(this: &Channel, handler: &Function);
}

/// Subscribes the window to the messages of its backend; `on_message` gets every one as it comes,
/// for as long as the window lives. A new subscription replaces the one before.
pub async fn subscribe(mut on_message: impl FnMut(Uint8Array) + 'static) -> Result<(), Error> {
    let channel = Channel::new();

    // The host sends raw bytes, which come as an `ArrayBuffer`.
    let handler = Closure::<dyn FnMut(wasm_bindgen::JsValue)>::new(move |data| {
        on_message(Uint8Array::new(&data));
    });
    channel.set_onmessage(handler.as_ref().unchecked_ref());
    // The channel calls it until the window is gone.
    handler.forget();

    let args = Object::new();
    Reflect::set(&args, &"channel".into(), &channel)?;
    try_invoke("subscribe", args.into()).await?;

    Ok(())
}

#[derive(Serialize)]
struct SendArgs<'a> {
    message: &'a [u8],
}

/// Sends `message` to the backend of the lapp.
pub async fn send(message: &[u8]) -> Result<(), Error> {
    let args = serde_wasm_bindgen::to_value(&SendArgs { message })?;
    try_invoke("send_to_back", args).await?;
    
    Ok(())
}

/// Sends `text` to the backend of the lapp.
pub async fn send_text(text: &str) -> Result<(), Error> {
    send(text.as_bytes()).await
}

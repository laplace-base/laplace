use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::wasm_bindgen;

pub mod back;
pub mod body;
pub mod http;
pub mod link;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke)]
    pub async fn invoke_without_args(cmd: &str) -> JsValue;

    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"])]
    pub async fn invoke(cmd: &str, args: JsValue) -> JsValue;

    /// The same as [`invoke`], but a command that fails rejects the promise with its error, which
    /// comes back as `Err` instead of an exception thrown into the wasm.
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke, catch)]
    pub async fn try_invoke(cmd: &str, args: JsValue) -> Result<JsValue, JsValue>;

    /// [`try_invoke`] with the options of the call: `args` may be a `Uint8Array`, the raw body of
    /// the command, and `options.headers` its headers.
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke, catch)]
    pub async fn try_invoke_with_options(cmd: &str, args: JsValue, options: JsValue) -> Result<JsValue, JsValue>;
}

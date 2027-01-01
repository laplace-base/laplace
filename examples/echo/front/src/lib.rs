use hypertext::prelude::{GlobalAttributes, hypertext_elements};
use hypertext::{Renderable, RenderableExt, rsx};
use iconic::fontawesome;
use laplace_front_api::http::{Request, handle_http};
use laplace_front_api::{back, link};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_dom::{self as dom, UnwrapThrowExt};
use web_sys::HtmlInputElement;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{CLUSTER, GAP_XS, HEADING_M, ICON, SIZE_SMALL, SPLIT, STACK, START};
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::input::Input;
use wingy_hypertext::layout::page::{Page, PageBody};
use wingy_hypertext::link::LinkSetters;
use wingy_hypertext::link::Target::*;
use wingy_hypertext::variant::Variant::*;
use wingy_hypertext_web::init_page_element;

const GITHUB_URL: &str = "https://github.com/laplace-base/laplace";

#[wasm_bindgen]
pub fn init() {
    console_log::init_with_level(log::Level::Debug).expect_throw("could not initialize logger");
    init_page_element();
}

/// Subscribes the window to the messages of the back; `on_message` gets every one as an `Uint8Array`.
#[wasm_bindgen]
pub async fn subscribe(on_message: js_sys::Function) -> Result<(), String> {
    back::subscribe(move |message| {
        if let Err(err) = on_message.call1(&wasm_bindgen::JsValue::NULL, &message) {
            log::error!("Failed to take a pushed message: {err:?}");
        }
    })
    .await
    .map_err(|err| err.to_string())
}

/// Sends `message` to the back; its answer comes pushed, not as a response.
#[wasm_bindgen]
pub async fn send(message: Vec<u8>) -> Result<(), String> {
    back::send(&message).await.map_err(|err| err.to_string())
}

/// Asks the host to open `url` in the browser of the system: the way that works on every platform.
#[wasm_bindgen]
pub async fn open_link(url: String) {
    match link::open(&url).await {
        Ok(true) => log::debug!("'{url}' is opened in the browser"),
        Ok(false) => log::debug!("The user has not let '{url}' be opened"),
        Err(err) => log::error!("'{url}' is not opened: {err}"),
    }
}

#[wasm_bindgen]
pub async fn router(path: &str) -> String {
    let path = if path == "/api/" {
        let value = dom::existing::select_element_cast::<HtmlInputElement>("#uri-path input").value();
        format!("/api/{}", String::from(js_sys::encode_uri_component(&value)))
    } else {
        path.into()
    };

    log::debug!("req: {path}");

    let request = match Request::get(path.as_str()).build() {
        Ok(request) => request,
        Err(err) => {
            log::error!("'{path}' is not a request: {err}");
            return rsx! { <div>"Error: '" (path) "' is not a request: " (err.to_string())</div> }
                .render()
                .into_inner();
        },
    };
    let response = match request_back(&request).await {
        Ok(response) => {
            log::debug!("resp: {response}");
            response
        },
        Err(err) => {
            log::error!("{err}");
            format!("Error: {err}")
        },
    };

    rsx! { <div>(response)</div> }.render().into_inner()
}

async fn request_back(request: &Request) -> Result<String, String> {
    let response = handle_http(request)
        .map_err(|err| err.to_string())?
        .await
        .map_err(|err| err.to_string())?;
    String::from_utf8(response.body).map_err(|err| format!("Error decoding response body: {err}"))
}

fn main_section() -> impl Renderable {
    rsx! {
        <div class = STACK>
            <div class=CLUSTER>
                <Input id="uri-path" placeholder="URI path" required=true />
                <Button
                    attrs=(attrs!(
                        "hx-get" = &"/api/",
                        "hx-target" = &"#responses-list",
                        "hx-swap" = &"afterbegin"
                    ))
                >
                    "Submit"
                </Button>
            </div>
            <div id = "responses-list" class = STACK>
            </div>
            // The `back-channel` extension sends the form to the back and swaps in what it pushes.
            <form class=CLUSTER data-back-channel-send>
                <Input name="message" placeholder="Message to the back" />
                <Button>"Send to back"</Button>
            </form>
            <div id = "pushes" class = STACK data-back-channel-connect>
            </div>
        </div>
    }
}

#[wasm_bindgen]
pub fn render_root() -> String {
    rsx! {
        <Page>
            <header class=SPLIT>
                <div class=CLUSTER>
                    <span class=ICON style="color: var(--wa-color-brand-fill-loud); font-size: 1.5em; --rotate-angle: 0deg;">
                        (fontawesome::solid::House)
                    </span>
                    <span id="brand-name" class=(HEADING_M, " ", "wa-desktop-only")>"Echo example"</span>
                </div>
                <div class=(CLUSTER, " ", GAP_XS)>
                    // A plain link: the window is denied to follow it, and the host opens it in the
                    // browser where the platform lets it see the link.
                    <Button variant=Brand appearance=Accent class=SIZE_SMALL href=GITHUB_URL target=Blank>
                        <span class=(START, " ", ICON)>
                            (fontawesome::brand::Github)
                        </span>
                        "GitHub"
                    </Button>
                    // The same by the `open_link` command (`main.js`), which works everywhere.
                    <Button
                        appearance=Outlined
                        class=SIZE_SMALL
                        attrs=(attrs!("type" = &"button", "data-open-link" = &GITHUB_URL))
                    >
                        "GitHub (open_link)"
                    </Button>
                </div>
            </header>
            <PageBody>
                <div></div>
                <main class="main-content">
                    (main_section())
                </main>
                <aside></aside>
            </PageBody>
        </Page>
    }
    .render()
    .into_inner()
}

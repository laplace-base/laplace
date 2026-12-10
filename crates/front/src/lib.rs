#![allow(dead_code)]

use hypertext::prelude::{GlobalAttributes, hypertext_elements};
use hypertext::{Renderable, RenderableExt, rsx};
use iconic::fontawesome;
use rust_i18n::t;
use wasm_bindgen::prelude::*;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{CLUSTER, GAP_XL, GAP_XS, GRID, HEADING_M, ICON, SIZE_SMALL, SPLIT, STACK, START};
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::dropdown::{Dropdown, DropdownItem, DropdownItemLabel, DropdownMenu};
use wingy_hypertext::layout::page::{Page, PageBody};
use wingy_hypertext::link::LinkSetters;
use wingy_hypertext::link::Target::*;
use wingy_hypertext::variant::Variant::*;
use wingy_hypertext_web::component::callout::listen_close_callout;
use wingy_hypertext_web::component::checkbox::init_checkboxes;
use wingy_hypertext_web::component::dropdown::{init_dropdowns, listen_dropdowns};
use wingy_hypertext_web::component::file_input::{init_file_inputs, listen_file_inputs};
use wingy_hypertext_web::layout::details::{init_details, listen_details};
use wingy_hypertext_web::layout::dialog::{init_dialogs, listen_dialogs};
use wingy_hypertext_web::{init_page_element, listen_click_actions};

mod add;
mod api;
mod i18n;
mod lapps;
mod remove;
mod settings;

// The strings of the launcher: English built in, `crates/front/locales/en.toml`, and the other
// languages loaded at run time (`i18n`).
rust_i18n::i18n!("locales", fallback = "en");

/// Loads the languages of the launcher and takes that of the platform, if the launcher has it: before
/// the first render, which is otherwise in the fallback English.
#[wasm_bindgen]
pub async fn load_lang() {
    if let Ok(locales) = i18n::load().await.inspect_err(|err| log::warn!("{err}")) {
        rust_i18n::set_backend!(locales)
            .inspect_err(|_| log::warn!("Failed to set locales backend."))
            .ok();
    }
    if let Some(lang) = api::get_lang().await.as_string() {
        use_lang(&lang);
    }
}

/// Renders in `lang` from now on, if the launcher has it.
fn use_lang(lang: &str) -> bool {
    let known = rust_i18n::available_locales!().iter().any(|known| *known == lang);
    if known {
        rust_i18n::set_locale(lang);
    } else {
        log::warn!("The launcher has no language '{lang}'");
    }
    known
}

#[wasm_bindgen]
pub fn init() {
    console_log::init_with_level(log::Level::Debug).expect("could not initialize logger");

    init_page_element();
    listen_click_actions();
    listen_close_callout();
    listen_details();
    listen_dropdowns();
    listen_dialogs();
    listen_file_inputs();
    reinit();
}

/// Initializes the components of the content htmx has swapped in: run after every settle.
#[wasm_bindgen]
pub fn reinit() {
    init_checkboxes();
    init_details();
    init_dropdowns();
    init_dialogs();
    init_file_inputs();
}

/// Answers an htmx request of the launcher page.
#[wasm_bindgen]
pub async fn route(path: &str, params: &str) -> String {
    let params: std::collections::HashMap<String, String> = serde_json::from_str(params).unwrap_or_default();
    if path == "/lang" {
        change_lang(params.get("lang").map(String::as_str).unwrap_or_default()).await
    } else if let Some(html) = add::route(path, &params).await {
        html
    } else if let Some(html) = remove::route(path, &params).await {
        html
    } else {
        lapps::route(path, &params).await.unwrap_or_else(|| {
            log::error!("Unknown route '{path}'");
            Default::default()
        })
    }
}

/// Chooses `lang`, keeps it on the host and renders the whole page anew in it.
async fn change_lang(lang: &str) -> String {
    let error = if use_lang(lang) {
        api::set_lang(lang)
            .await
            .err()
            .map(|err| t!("menu.lang_failed", error = err).into_owned())
    } else {
        None
    };

    if let Some(error) = &error {
        log::error!("{error}");
    }
    page(error.as_deref()).render().into_inner()
}

fn main_section(_route_path: &str) -> impl Renderable {
    lapps::container()
}

/// The menu of the header: the languages, and adding a lapp, which comes with the installation.
fn menu() -> impl Renderable {
    let current = rust_i18n::locale();
    // Every language with its own name, whether it is the current one and the values of its request.
    let langs: Vec<_> = rust_i18n::available_locales!()
        .iter()
        .map(|lang| {
            let name = t!("lang_name", locale = lang).into_owned();
            let vals = format!(r#"{{"lang":"{lang}"}}"#);
            (lang == &*current, name, vals)
        })
        .collect();
    let title = t!("menu.title");
    let add_dialog = format!("open {}", add::DIALOG_ID);

    rsx! {
        <Dropdown>
            <Button class=SIZE_SMALL appearance=Outlined attrs=(attrs!("title" = &title))>
                <span class=(START, " ", ICON)>(fontawesome::solid::Bars)</span>
                (t!("lang_code"))
            </Button>
            <DropdownMenu>
                @for (checked, name, vals) in &langs {
                    <DropdownItem
                        checkbox=true
                        checked=(*checked)
                        attrs=(attrs!(
                            "hx-post" = &"/lang",
                            "hx-vals" = vals,
                            "hx-target" = &"#root",
                            "hx-swap" = &"innerHTML"
                        ))
                    >
                        <DropdownItemLabel>(name)</DropdownItemLabel>
                    </DropdownItem>
                }
                <DropdownItem attrs=(attrs!("data-dialog" = &add_dialog))>
                    <DropdownItemLabel>(t!("menu.add_lapp"))</DropdownItemLabel>
                </DropdownItem>
            </DropdownMenu>
        </Dropdown>
    }
}

fn page(error: Option<&str>) -> impl Renderable + '_ {
    rsx! {
        <Page>
            <header class=SPLIT>
                <div class=CLUSTER>
                    <span class=ICON style="color: var(--wa-color-brand-fill-loud); font-size: 1.5em; --rotate-angle: 0deg;">
                        (fontawesome::solid::PuzzlePiece)
                    </span>
                    <span id="brand-name" class=(HEADING_M, " ", "wa-desktop-only")>"Laplace"</span>
                </div>
                <div class=(CLUSTER, " ", GAP_XS)>
                    (menu())
                    <Button variant=Brand appearance=Accent class=SIZE_SMALL href="https://github.com/laplace-base/laplace" target=Blank>
                        <span class=(START, " ", ICON)>
                            (fontawesome::brand::Github)
                        </span>
                        "GitHub"
                    </Button>
                </div>
            </header>
            <PageBody>
                <div></div>
                <main class="main-content">
                    // The errors of the launcher that belong to no row: opening a lapp, the language.
                    <div id=(lapps::ERRORS_ID) class=STACK>
                        @if let Some(error) = error {
                            (lapps::error_callout(error))
                        }
                    </div>
                    (main_section(""))
                    (add::dialog())
                    (remove::dialog())
                </main>
                <aside>
                </aside>
            </PageBody>
            <footer class=(GRID, " ", GAP_XL)>
                <div class=CLUSTER style="flex-wrap: nowrap">
                    <span class=ICON>
                        (fontawesome::solid::PuzzlePiece)
                    </span>
                    <span id="brand-name" class=HEADING_M>"Laplace"</span>
                </div>
            </footer>
        </Page>
    }
}

#[wasm_bindgen]
pub fn render_root(_url_path: &str) -> String {
    page(None).render().into_inner()
}

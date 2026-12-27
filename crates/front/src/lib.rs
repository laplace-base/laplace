//! The launcher: the pages of the platform in its window.
//!
//! Everything is an htmx request to a client path that the `client-router` extension hands to
//! [`route`]. A page (`nav::Page`) is rendered into the main area; an action answers with what has
//! changed, out of band, and with the notifications it has for the user (`reply::Reply`).

use std::borrow::Cow;
use std::collections::HashMap;

use const_format::concatcp;
use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, RenderableExt, rsx};
use iconic::fontawesome;
use rust_i18n::t;
use wasm_bindgen::prelude::*;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{CLUSTER, GAP_L, GAP_M, GAP_S, GAP_XL, GAP_XS, ICON, SIZE_SMALL, SPLIT, STACK};
use wingy_hypertext::component::button::Button;
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::layout::drawer::{Drawer, DrawerBody, DrawerHeader};
use wingy_hypertext::layout::page::{Page as PageLayout, PageBody};
use wingy_hypertext::variant::Variant::Brand;
use wingy_hypertext_web::component::callout::listen_close_callout;
use wingy_hypertext_web::component::checkbox::init_checkboxes;
use wingy_hypertext_web::component::color_scheme_selector::{
    init_color_scheme_selectors, listen_color_scheme_selector,
};
use wingy_hypertext_web::component::dropdown::{init_dropdowns, listen_dropdowns};
use wingy_hypertext_web::component::file_input::{init_file_inputs, listen_file_inputs};
use wingy_hypertext_web::component::select::{init_selects, listen_selects};
use wingy_hypertext_web::component::tag::listen_remove_tags;
use wingy_hypertext_web::component::textarea::{init_textareas, listen_textareas};
use wingy_hypertext_web::helper::popup::{init_popups, listen_popups};
use wingy_hypertext_web::layout::details::{init_details, listen_details};
use wingy_hypertext_web::layout::dialog::{init_dialogs, listen_dialogs};
use wingy_hypertext_web::layout::drawer::{init_drawers, listen_drawers};
use wingy_hypertext_web::{init_page_element, listen_click_actions};

use crate::nav::{PAGE_SELECTOR, Page};
use crate::notifications::Kind;
use crate::reply::Reply;

mod add;
mod api;
mod dashboard;
mod data_dir;
mod i18n;
mod lapp;
mod lapps;
mod launcher;
mod nav;
mod notifications;
mod remove;
mod reply;
mod settings;
#[cfg(test)]
mod tests;

pub const CLUSTER_GAP_XS: &str = concatcp!(CLUSTER, " ", GAP_XS);
pub const CLUSTER_GAP_S: &str = concatcp!(CLUSTER, " ", GAP_S);
pub const CLUSTER_GAP_M: &str = concatcp!(CLUSTER, " ", GAP_M);
pub const CLUSTER_GAP_L: &str = concatcp!(CLUSTER, " ", GAP_L);
pub const CLUSTER_GAP_XL: &str = concatcp!(CLUSTER, " ", GAP_XL);
pub const STACK_GAP_XS: &str = concatcp!(STACK, " ", GAP_XS);
pub const STACK_GAP_S: &str = concatcp!(STACK, " ", GAP_S);
pub const STACK_GAP_M: &str = concatcp!(STACK, " ", GAP_M);
pub const STACK_GAP_L: &str = concatcp!(STACK, " ", GAP_L);
pub const STACK_GAP_XL: &str = concatcp!(STACK, " ", GAP_XL);

/// The element the whole launcher is rendered into.
pub const ROOT_SELECTOR: &str = "#root";

/// The action that brings what the current page shows of the lapps, as it is now.
pub const REFRESH_PATH: &str = "/refresh";

/// The parameter of every request with the path of the window: the page the request comes from.
const LOCATION: &str = "_location";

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
    listen_color_scheme_selector();
    listen_click_actions();
    listen_close_callout();
    listen_popups();
    listen_dropdowns();
    listen_dialogs();
    listen_details();
    listen_drawers();
    listen_file_inputs();
    listen_selects();
    listen_textareas();
    listen_remove_tags();
    reinit();
}

/// Initializes the components of the content htmx has swapped in: run after every settle.
#[wasm_bindgen]
pub fn reinit() {
    init_checkboxes();
    init_popups();
    init_dropdowns();
    init_dialogs();
    init_details();
    init_drawers();
    init_file_inputs();
    init_selects();
    init_textareas();
    init_color_scheme_selectors();
}

/// Answers an htmx request of the launcher: a page, or an action on what a page shows.
#[wasm_bindgen]
pub async fn route(path: &str, params: &str) -> String {
    let params: HashMap<String, String> = serde_json::from_str(params).unwrap_or_default();
    let current = Page::of(params.get(LOCATION).map(String::as_str).unwrap_or_default());

    if path == launcher::LANG_PATH {
        return change_lang(params.get("lang").map(String::as_str).unwrap_or_default(), &current).await;
    }

    let mut reply = Reply::default();
    let is_action = if path == REFRESH_PATH {
        lapps::refresh(&current, &mut reply).await;
        true
    } else {
        add::route(path, &params, &current, &mut reply).await
            || remove::route(path, &params, &current, &mut reply).await
            || data_dir::route(path, &params, &current, &mut reply).await
            || notifications::route(path, &params, &mut reply)
            || lapps::route(path, &params, &current, &mut reply).await
    };

    if !is_action {
        let page = Page::of(path);
        render_page(&page, &mut reply).await;
        reply.push(nav::nav(&page, true));
    }

    reply.into_html()
}

/// The content of `page`, for the main area.
async fn render_page(page: &Page<'_>, reply: &mut Reply) {
    match page {
        Page::Dashboard => dashboard::page(reply).await,
        Page::Lapps => lapps::page(reply).await,
        Page::Lapp(name) => lapp::page(name, reply).await,
        Page::Notifications => reply.push(notifications::page()),
        Page::Settings => reply.push(launcher::page()),
        Page::NotFound => reply.push(nav::not_found()),
    }
}

/// Chooses `lang`, keeps it on the host and renders the whole launcher anew in it, on the page it
/// is on.
async fn change_lang(lang: &str, current: &Page<'_>) -> String {
    let error = if use_lang(lang) {
        api::set_lang(lang)
            .await
            .err()
            .map(|err| t!("menu.lang_failed", error = err).into_owned())
    } else {
        None
    };

    let notice = error.as_deref().map(|error| {
        log::error!("{error}");
        notifications::notify(Kind::Error, error, None)
    });
    shell(current, notice).render().into_inner()
}

/// The launcher around its pages: the header with the button of the drawer, the place of the
/// notifications, the main area — which asks for the content of `current` at once — and the
/// dialogs. `notice` is what there is to tell from the start.
fn shell(current: &Page<'_>, notice: Option<impl Renderable>) -> impl Renderable {
    let menu_title = t!("menu.title");
    let open_drawer = format!("open {}", nav::DRAWER_ID);
    // The path of a page that is not there stays what the window says, so that the page is told
    // as not found.
    let path = match current {
        Page::NotFound => Cow::Borrowed("/not-found"),
        page => page.path(),
    };

    rsx! {
        <PageLayout>
            <header class=SPLIT>
                <div class=CLUSTER_GAP_XS>
                    <Button
                        class="menu-button"
                        appearance=Plain
                        attrs=(attrs!("data-drawer" = &open_drawer, "title" = &menu_title, "aria-label" = &menu_title))
                    >
                        <span class=ICON>(fontawesome::solid::Bars)</span>
                    </Button>
                    @let dashboard_title = t!("nav.dashboard");
                    <Button
                        class=SIZE_SMALL
                        appearance=Plain
                        variant=Brand
                        hx_get=(Page::Dashboard.path())
                        hx_target=PAGE_SELECTOR
                        hx_swap="innerHTML"
                        attrs=(attrs![
                            "title" = &dashboard_title,
                            "aria-label" = &dashboard_title,
                            "data-nav" = &""
                        ])
                    >
                        "Laplace"
                    </Button>
                </div>
                <div class=CLUSTER_GAP_XS>
                    @let lapps_title = t!("nav.lapps");
                    <Button
                        class=SIZE_SMALL
                        appearance=Plain
                        pill=true
                        hx_get=(Page::Lapps.path())
                        hx_target=PAGE_SELECTOR
                        hx_swap="innerHTML"
                        attrs=(attrs![
                            "title" = &lapps_title,
                            "aria-label" = &lapps_title,
                            "data-nav" = &""
                        ])
                    >
                        <span class=ICON>
                            (fontawesome::solid::List)
                        </span>
                    </Button>
                    @let notifications_title = t!("nav.notifications");
                    <Button
                        class=SIZE_SMALL
                        appearance=Plain
                        pill=true
                        hx_get=(Page::Notifications.path())
                        hx_target=PAGE_SELECTOR
                        hx_swap="innerHTML"
                        attrs=(attrs![
                            "title" = &notifications_title,
                            "aria-label" = &notifications_title,
                            "data-nav" = &""
                        ])
                    >
                        <span class=ICON>
                            (fontawesome::solid::Bell)
                        </span>
                    </Button>
                    @let settings_title = t!("nav.settings");
                    <Button
                        class=SIZE_SMALL
                        appearance=Plain
                        pill=true
                        hx_get=(Page::Settings.path())
                        hx_target=PAGE_SELECTOR
                        hx_swap="innerHTML"
                        attrs=(attrs![
                            "title" = &settings_title,
                            "aria-label" = &settings_title,
                            "data-nav" = &""
                        ])
                    >
                        <span class=ICON>
                            (fontawesome::solid::Gear)
                        </span>
                    </Button>
                </div>
            </header>

            <PageBody>
                <div></div>
                <main class="main-content">
                    <div id=(notifications::NOTICES_ID) class=STACK>(notice)</div>
                    // Asks for what the current page shows of the lapps, when `main.js` says so.
                    <div hidden hx-post=REFRESH_PATH hx-trigger="refresh-lapps from:body" hx-swap="none"></div>
                    <div id=(nav::PAGE_ID) class=STACK hx-get=(path) hx-trigger="load" hx-swap="innerHTML"></div>
                    (add::dialog())
                    (remove::dialog())
                    (data_dir::dialog())
                </main>
                <aside>
                </aside>
            </PageBody>
            <Drawer id=(nav::DRAWER_ID) light_dismiss=true>
                <DrawerHeader>"Laplace"</DrawerHeader>
                <DrawerBody>(nav::nav(current, false))</DrawerBody>
            </Drawer>
        </PageLayout>
    }
}

/// The launcher for the path `url_path` of its window.
#[wasm_bindgen]
pub fn render_root(url_path: &str) -> String {
    shell(&Page::of(url_path), None::<&str>).render().into_inner()
}

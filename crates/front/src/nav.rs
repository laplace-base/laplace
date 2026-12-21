//! The pages of the launcher and the way between them: the drawer with their list.
//!
//! A page is a client path. Going to one is an htmx request for it that puts its content into
//! [`PAGE_ID`]; an element that asks for it carries `data-nav`, by which `main.js` writes the path
//! into the history of the window. The host answers every such path with the start page, so a
//! reload renders the same page anew.

use std::borrow::Cow;

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use iconic::fontawesome;
use rust_i18n::t;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{GAP_XS, HEADING_M, ICON, STACK, START};
use wingy_hypertext::component::button::Button;
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::layout::divider::Divider;

use crate::add;

/// The element a page is rendered into.
pub const PAGE_ID: &str = "page";
pub const PAGE_SELECTOR: &str = "#page";

/// The drawer with the list of the pages; `data-drawer="open nav-drawer"` opens it.
pub const DRAWER_ID: &str = "nav-drawer";

const NAV_ID: &str = "nav";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page<'a> {
    Dashboard,
    Lapps,
    /// The page of the lapp of this name.
    Lapp(Cow<'a, str>),
    Notifications,
    Settings,
    NotFound,
}

impl<'a> Page<'a> {
    pub fn lapp(name: &'a str) -> Self {
        Self::Lapp(Cow::Borrowed(name))
    }

    /// The page of the path `path` of the window.
    pub fn of(path: &'a str) -> Self {
        match path.trim_end_matches('/') {
            // The window starts at the start page of the frontend.
            "" | "/index.html" => Self::Dashboard,
            "/lapps" => Self::Lapps,
            "/notifications" => Self::Notifications,
            "/settings" => Self::Settings,
            path => path
                .strip_prefix("/lapps/")
                .filter(|name| !name.is_empty() && !name.contains('/'))
                .map_or(Self::NotFound, |name| Self::Lapp(Cow::Borrowed(name))),
        }
    }

    pub fn path(&self) -> Cow<'static, str> {
        match self {
            Self::Dashboard | Self::NotFound => Cow::Borrowed("/"),
            Self::Lapps => Cow::Borrowed("/lapps"),
            Self::Lapp(name) => Cow::Owned(format!("/lapps/{name}")),
            Self::Notifications => Cow::Borrowed("/notifications"),
            Self::Settings => Cow::Borrowed("/settings"),
        }
    }

    /// The page of the drawer this one is marked by: the page of a lapp is among the lapps.
    fn section(&self) -> Self {
        match self {
            Self::Lapp(_) => Self::Lapps,
            page => page.clone(),
        }
    }
}

fn item<'a>(
    page: &'a Page<'a>,
    current: &'a Page<'a>,
    icon: impl Renderable + 'a,
    label: impl Renderable + 'a,
) -> impl Renderable + 'a {
    let is_current = *page == current.section();
    let path = page.path();
    let appearance = if is_current { Filled } else { Plain };
    let class = if is_current { "nav-item current" } else { "nav-item" };

    rsx! {
        <Button
            class=class
            appearance=appearance
            hx_get=(&*path)
            hx_target=PAGE_SELECTOR
            hx_swap="innerHTML"
            attrs=(attrs!("data-nav" = &"", "data-drawer" = &"close"))
        >
            <span class=(START, " ", ICON)>(icon)</span>
            (label)
        </Button>
    }
}

/// The list of the pages with the current one marked. Out of band, it follows the page that an
/// answer brings.
pub fn nav<'a>(current: &'a Page<'a>, oob: bool) -> impl Renderable + 'a {
    let add_dialog = format!("open {}", add::DIALOG_ID);

    rsx! {
        <nav id=NAV_ID class=(STACK, " ", GAP_XS) hx-swap-oob=[oob.then_some("true")]>
            (item(&Page::Dashboard, current, fontawesome::solid::TableCellsLarge, t!("nav.dashboard")))
            (item(&Page::Lapps, current, fontawesome::solid::List, t!("nav.lapps")))
            (item(&Page::Notifications, current, fontawesome::solid::Bell, t!("nav.notifications")))
            (item(&Page::Settings, current, fontawesome::solid::Gear, t!("nav.settings")))
            <Divider/>
            // Not a page: the dialog opens over the current one.
            <Button
                class="nav-item"
                appearance=Plain
                attrs=(attrs!("data-drawer" = &"close", "data-dialog" = &add_dialog))
            >
                <span class=(START, " ", ICON)>(fontawesome::solid::Plus)</span>
                (t!("nav.add_lapp"))
            </Button>
        </nav>
    }
}

/// Makes the path of `page` the one of the window without a new entry of its history: the page
/// the window was on is gone.
pub fn replace_location(page: &Page) {
    let replaced = web_sys::window()
        .and_then(|window| window.history().ok())
        .map(|history| history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&page.path())));
    if !matches!(replaced, Some(Ok(()))) {
        log::warn!("The path of the window is not changed to '{}'", page.path());
    }
}

/// A path that is no page.
pub fn not_found() -> impl Renderable {
    rsx! {
        <h2 class=HEADING_M>(t!("nav.not_found"))</h2>
        <p>
            <a href="/" hx-get="/" hx-target=PAGE_SELECTOR hx-swap="innerHTML" data-nav="">
                (t!("nav.to_dashboard"))
            </a>
        </p>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_told_by_their_paths() {
        for (path, page) in [
            ("/", Page::Dashboard),
            ("", Page::Dashboard),
            ("/index.html", Page::Dashboard),
            ("/lapps", Page::Lapps),
            ("/lapps/", Page::Lapps),
            ("/lapps/echo", Page::Lapp("echo".into())),
            ("/notifications", Page::Notifications),
            ("/settings", Page::Settings),
            ("/lapps/echo/open", Page::NotFound),
            ("/other", Page::NotFound),
        ] {
            assert_eq!(Page::of(path), page, "{path}");
        }

        for page in [
            Page::Dashboard,
            Page::Lapps,
            Page::Lapp("echo".into()),
            Page::Notifications,
            Page::Settings,
        ] {
            assert_eq!(Page::of(&page.path()), page);
        }
    }
}

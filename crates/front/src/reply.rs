//! The answer to an htmx request of the launcher: the content for the target of the request, and
//! whatever goes elsewhere on the page out of band — the notifications above all.

use std::fmt::Display;

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Raw, Renderable, RenderableExt, rsx};

use crate::lapps;
use crate::notifications::{self, Kind, NOTICES_ID};

#[derive(Default)]
pub struct Reply {
    html: String,
    notices: String,
}

impl Reply {
    /// Adds `part` to the content of the answer; a part with `hx-swap-oob` goes where it says.
    pub fn push(&mut self, part: impl Renderable) {
        self.html.push_str(part.render().as_inner());
    }

    /// Tells the user at the top of the page, and keeps it in the log.
    pub fn notify(&mut self, kind: Kind, text: impl Display, lapp: Option<&str>) {
        let text = text.to_string();
        self.notices
            .push_str(notifications::notify(kind, &text, lapp).render().as_inner());
    }

    /// Tells the user of a failure.
    pub fn error(&mut self, text: impl Display, lapp: Option<&str>) {
        let text = text.to_string();
        log::error!("{text}");
        self.notify(Kind::Error, text, lapp);
    }

    /// Asks at the top of the page what to do about the backend of the lapp `name`, which is still
    /// busy after it was asked to stop: the buttons ask the stop again.
    pub fn ask_stopping(&mut self, name: &str) {
        let path = lapps::action_path(name, lapps::STOP);
        self.notices.push_str(
            lapps::stopping_prompt(name, &path, &Default::default(), "this", "none")
                .render()
                .as_inner(),
        );
    }

    /// Takes the question about the backend of the lapp `name` away: it is answered.
    pub fn forget_stopping(&mut self, name: &str) {
        let id = lapps::stopping_id(name);
        // Only a question that is on the page: htmx reports what comes out of band to nowhere.
        if wasm_dom::existing::document().get_element_by_id(&id).is_some() {
            self.push(rsx! { <div id=(id) hx-swap-oob="delete"></div> });
        }
    }

    /// Puts the content of `inner` into the element `id` of the page, out of band, and takes over
    /// what `inner` tells the user.
    pub fn push_into(&mut self, id: &str, inner: Reply) {
        // XSS SAFETY: the content is rendered markup.
        let content = Raw::dangerously_create(&inner.html);
        self.push(rsx! { <div id=(id) hx-swap-oob="innerHTML">(content)</div> });
        self.notices.push_str(&inner.notices);
    }

    pub fn into_html(mut self) -> String {
        if !self.notices.is_empty() {
            // XSS SAFETY: the notices are rendered markup, their texts escaped by the rendering.
            let notices = Raw::dangerously_create(&self.notices);
            let wrapped = rsx! { <div id=NOTICES_ID hx-swap-oob="afterbegin">(notices)</div> };
            self.html.push_str(wrapped.render().as_inner());
        }
        self.html
    }
}

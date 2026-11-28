//! The Notes lapp frontend: the list of notes with their previews, a note shown as markdown, the
//! editor of a new or an existing note (its name included, so that saving renames it), and removal.
//!
//! Every action is an htmx request to `/notes/api/<action>` that the `client-router` extension hands
//! to [`router`] with the values of the form; the router calls the back through `handle_http` and
//! renders the whole `#notes` section anew.

use std::collections::HashMap;

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Raw, Renderable, RenderableExt, rsx};
use iconic::fontawesome;
use laplace_front_api::http::{Request, handle_http};
use notes_common::{Note, NoteRequest, RenameRequest, Response, SaveRequest, is_valid_name};
use pulldown_cmark::{Event, Parser, html};
use serde::Serialize;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_dom::UnwrapThrowExt;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::class::{CLUSTER, GAP_S, GAP_XS, HEADING_M, HEADING_S, ICON, SIZE_SMALL, SPLIT, STACK, START};
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::callout::Callout;
use wingy_hypertext::component::input::Input;
use wingy_hypertext::component::textarea::{Textarea, TextareaParamBuilder};
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::layout::card::Card;
use wingy_hypertext::layout::page::{Page, PageBody};
use wingy_hypertext::variant::Variant::*;
use wingy_hypertext_web::init_page_element;

const API: &str = "/notes/api";

/// Every request of the section replaces it with the answer.
const NOTES: &str = "notes";
const TARGET: &str = "#notes";
const SWAP: &str = "outerHTML";

/// What the section shows.
enum View {
    List(Vec<Note>),
    Note(Note),
    /// The editor: of the note `original`, or of a new one.
    Edit {
        original: Option<String>,
        name: String,
        content: String,
    },
}

#[wasm_bindgen]
pub fn init() {
    console_log::init_with_level(log::Level::Debug).expect_throw("could not initialize logger");
    init_page_element();
}

/// Handles the htmx request `path` with the form values `params` (a JSON object) and renders the
/// `#notes` section; an error of the action is shown above the list as it is after it.
#[wasm_bindgen]
pub async fn router(path: &str, params: &str) -> String {
    let params: HashMap<String, String> = serde_json::from_str(params).unwrap_or_default();
    let action = path.strip_prefix(API).unwrap_or(path);
    log::debug!("action {action}");

    let (view, error) = match act(action, &params).await {
        Ok(view) => (view, None),
        Err(err) => {
            log::error!("{action}: {err}");
            // The editor keeps what is typed, anything else falls back to the list.
            let view = match action {
                "/save" => editor(&params),
                _ => View::List(list().await.unwrap_or_default()),
            };
            (view, Some(err))
        },
    };

    section(&view, error.as_deref()).render().into_inner()
}

fn editor(params: &HashMap<String, String>) -> View {
    let param = |name: &str| params.get(name).cloned().unwrap_or_default();
    View::Edit {
        original: Some(param("original")).filter(|original| !original.is_empty()),
        name: param("name"),
        content: param("content"),
    }
}

async fn act(action: &str, params: &HashMap<String, String>) -> Result<View, String> {
    let param = |name: &str| params.get(name).map(String::as_str).unwrap_or_default();

    match action {
        "/view" | "/close" => list().await.map(View::List),
        "/open" => note(param("name")).await.map(View::Note),
        "/new" => Ok(View::Edit {
            original: None,
            name: String::new(),
            content: String::new(),
        }),
        "/edit" => {
            let note = note(param("name")).await?;
            Ok(View::Edit {
                original: Some(note.name.clone()),
                name: note.name,
                content: note.content.text().into(),
            })
        },
        // A changed name renames the note first, so that saving does not leave the old file.
        "/save" => {
            let (original, name) = (param("original"), param("name").trim());
            if !is_valid_name(name) {
                return Err(format!("'{name}' is not a note name: no '/', '\\' or leading '.'"));
            }
            if !original.is_empty() && original != name {
                call::<Vec<Note>>("/rename", &RenameRequest {
                    name: original.into(),
                    new_name: name.into(),
                })
                .await?;
            }
            call("/save", &SaveRequest {
                name: name.into(),
                content: param("content").into(),
            })
            .await
            .map(View::Note)
        },
        "/delete" => call("/delete", &NoteRequest {
            name: param("name").into(),
        })
        .await
        .map(View::List),
        action => Err(format!("Unknown action '{action}'")),
    }
}

async fn list() -> Result<Vec<Note>, String> {
    request("GET", "/list", String::new())
        .await
        .and_then(Notes::from_response)
}

async fn note(name: &str) -> Result<Note, String> {
    call("/note", &NoteRequest { name: name.into() }).await
}

/// What an answer of the back gives.
trait FromResponse: Sized {
    fn from_response(response: Response) -> Result<Self, String>;
}

type Notes = Vec<Note>;

impl FromResponse for Notes {
    fn from_response(response: Response) -> Result<Self, String> {
        match response {
            Response::Notes(notes) => Ok(notes),
            Response::Error(err) => Err(err),
            Response::Note(_) => Err("The back has answered with a note, not the notes".into()),
        }
    }
}

impl FromResponse for Note {
    fn from_response(response: Response) -> Result<Self, String> {
        match response {
            Response::Note(note) => Ok(note),
            Response::Error(err) => Err(err),
            Response::Notes(_) => Err("The back has answered with the notes, not a note".into()),
        }
    }
}

async fn call<T: FromResponse>(path: &str, body: &impl Serialize) -> Result<T, String> {
    let body = serde_json::to_string(body).map_err(|err| err.to_string())?;
    request("POST", path, body).await.and_then(T::from_response)
}

/// Calls the back: every action of it answers with [`Response`].
async fn request(method: &str, path: &str, body: String) -> Result<Response, String> {
    let request = Request::builder()
        .method(method)
        .uri(format!("{API}{path}"))
        .body(body.into_bytes())
        .build()
        .map_err(|err| err.to_string())?;
    let response = handle_http(&request)
        .map_err(|err| err.to_string())?
        .await
        .map_err(|err| err.to_string())?;

    serde_json::from_slice(&response.body)
        .map_err(|err| format!("Invalid response of the back ({}): {err}", response.status))
}

/// The markdown `text` as HTML. The HTML written in it is shown as text, not rendered: a note is not
/// a page of its own.
fn markdown(text: &str) -> String {
    let events = Parser::new(text).map(|event| match event {
        Event::Html(html) | Event::InlineHtml(html) => Event::Text(html),
        event => event,
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

/// The values of a request about the note `name`.
fn vals(name: &str) -> String {
    serde_json::json!({ "name": name }).to_string()
}

fn section<'a>(view: &'a View, error: Option<&'a str>) -> impl Renderable + 'a {
    rsx! {
        <section id=NOTES class=(STACK, " ", GAP_S)>
            @if let Some(error) = error {
                <Callout variant=Danger>(error)</Callout>
            }
            @match view {
                View::List(notes) => (notes_list(notes)),
                View::Note(note) => (note_view(note)),
                View::Edit { original, name, content } => (note_editor(original.as_deref(), name, content)),
            }
        </section>
    }
}

fn notes_list(notes: &[Note]) -> impl Renderable + '_ {
    rsx! {
        <div class=SPLIT>
            <h2 class=HEADING_M>"Notes"</h2>
            <Button variant=Brand hx_post=(format!("{API}/new")) hx_target=TARGET hx_swap=SWAP>
                <span class=(START, " ", ICON)>(fontawesome::solid::Plus)</span>
                "New note"
            </Button>
        </div>
        @if notes.is_empty() {
            <p>"No notes yet."</p>
        }
        @for note in notes {
            <Card>
                <div class=(STACK, " ", GAP_XS)>
                    <div class=SPLIT>
                        <span class=HEADING_S>(&note.name)</span>
                        <div class=(CLUSTER, " ", GAP_XS)>
                            <Button class=SIZE_SMALL appearance=Outlined hx_post=(format!("{API}/open")) hx_vals=(vals(&note.name)) hx_target=TARGET hx_swap=SWAP>
                                "Open"
                            </Button>
                            <Button class=SIZE_SMALL appearance=Outlined hx_post=(format!("{API}/edit")) hx_vals=(vals(&note.name)) hx_target=TARGET hx_swap=SWAP>
                                "Edit"
                            </Button>
                            <Button
                                class=SIZE_SMALL
                                appearance=Plain
                                variant=Danger
                                hx_post=(format!("{API}/delete"))
                                hx_vals=(vals(&note.name))
                                hx_confirm=(format!("Delete the note '{}'?", note.name))
                                hx_target=TARGET
                                hx_swap=SWAP
                            >
                                <span class=ICON>(fontawesome::solid::Trash)</span>
                            </Button>
                        </div>
                    </div>
                    <div class="note-preview">(Raw::dangerously_create(markdown(note.content.text())))</div>
                </div>
            </Card>
        }
    }
}

fn note_view(note: &Note) -> impl Renderable + '_ {
    rsx! {
        <div class=SPLIT>
            <h2 class=HEADING_M>(&note.name)</h2>
            <div class=(CLUSTER, " ", GAP_XS)>
                <Button appearance=Outlined hx_post=(format!("{API}/edit")) hx_vals=(vals(&note.name)) hx_target=TARGET hx_swap=SWAP>
                    "Edit"
                </Button>
                <Button appearance=Plain hx_post=(format!("{API}/close")) hx_target=TARGET hx_swap=SWAP>
                    "Close"
                </Button>
            </div>
        </div>
        <div class="note-body">(Raw::dangerously_create(markdown(note.content.text())))</div>
    }
}

fn note_editor<'a>(original: Option<&'a str>, name: &'a str, content: &'a str) -> impl Renderable + 'a {
    // Back to the note that is edited, or to the list for a new one.
    let (cancel, cancel_vals) = match original {
        Some(original) => (format!("{API}/open"), vals(original)),
        None => (format!("{API}/close"), "{}".to_owned()),
    };

    rsx! {
        <form class=(STACK, " ", GAP_S) hx-post=(format!("{API}/save")) hx-target=TARGET hx-swap=SWAP>
            <input type="hidden" name="original" value=(original.unwrap_or_default()) />
            <Input name="name" value=(name) placeholder="Note name" required=true />
            <Textarea name="content" value=(content) rows=16 placeholder="Markdown" />
            <div class=(CLUSTER, " ", GAP_XS)>
                <Button variant=Brand>"Save"</Button>
                <Button appearance=Plain attrs=(wingy_hypertext::attrs!("type" = &"button")) hx_post=(cancel.as_str()) hx_vals=(cancel_vals.as_str()) hx_target=TARGET hx_swap=SWAP>
                    "Cancel"
                </Button>
            </div>
        </form>
    }
}

#[wasm_bindgen]
pub fn render_root() -> String {
    rsx! {
        <Page>
            <header class=SPLIT>
                <div class=CLUSTER>
                    <span class=ICON style="color: var(--wa-color-brand-fill-loud); font-size: 1.5em; --rotate-angle: 0deg;">
                        (fontawesome::solid::NoteSticky)
                    </span>
                    <span id="brand-name" class=(HEADING_M, " ", "wa-desktop-only")>"Notes example"</span>
                </div>
            </header>
            <PageBody>
                <div></div>
                <main class="main-content">
                    <div id=NOTES hx-post=(format!("{API}/view")) hx-trigger="load" hx-target="this" hx-swap=SWAP></div>
                </main>
                <aside>
                </aside>
            </PageBody>
        </Page>
    }
    .render()
    .into_inner()
}

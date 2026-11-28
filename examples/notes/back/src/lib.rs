//! The notes of the Notes lapp: markdown files `<name>.md` in its data directory, which is `/` of
//! the backend. Relative to `/notes/api`:
//! - `GET /list` — all notes, with previews, by name;
//! - `POST /note` — a [`NoteRequest`]: the note with its whole body;
//! - `POST /save` — a [`SaveRequest`]: writes a note, new or not, and answers with it;
//! - `POST /rename` — a [`RenameRequest`]: the notes after it;
//! - `POST /delete` — a [`NoteRequest`]: the notes after it.
//!
//! Every one answers with [`Response`] as JSON.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader};
use std::path::PathBuf;

use laplace_back_api::http::{Request, Response as HttpResponse, StatusCode};
use laplace_back_api::{Lapp, Router};
use notes_common::{Note, NoteContent, NoteRequest, RenameRequest, Response, SaveRequest, is_valid_name, make_preview};

const EXTENSION: &str = "md";

struct Notes;

impl Lapp for Notes {
    fn handle(request: Request<Vec<u8>>) -> HttpResponse<Vec<u8>> {
        Router::new()
            .get("/list", |_| answer(list().map(Response::Notes)))
            .post("/note", |request| {
                answer(parse::<NoteRequest>(request.body()).and_then(|query| note(&query.name).map(Response::Note)))
            })
            .post("/save", |request| {
                answer(parse::<SaveRequest>(request.body()).and_then(|query| save(query).map(Response::Note)))
            })
            .post("/rename", |request| {
                answer(parse::<RenameRequest>(request.body()).and_then(|query| rename(query).map(Response::Notes)))
            })
            .post("/delete", |request| {
                answer(parse::<NoteRequest>(request.body()).and_then(|query| delete(&query.name).map(Response::Notes)))
            })
            .handle(request)
    }
}

/// The file of the note `name`, if the name is one.
fn path(name: &str) -> Result<PathBuf, String> {
    if is_valid_name(name) {
        Ok(PathBuf::from("/").join(format!("{name}.{EXTENSION}")))
    } else {
        Err(format!("'{name}' is not a note name"))
    }
}

fn list() -> Result<Vec<Note>, String> {
    let mut notes = Vec::new();

    for entry in fs::read_dir("/").map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let file_name = entry.file_name();
        let Some(name) = file_name
            .to_str()
            .and_then(|file_name| file_name.strip_suffix(&format!(".{EXTENSION}")))
            .filter(|name| is_valid_name(name))
        else {
            continue;
        };
        if !entry.file_type().map_err(io_error)?.is_file() {
            continue;
        }

        let reader = BufReader::new(File::open(entry.path()).map_err(io_error)?);
        notes.push(Note {
            name: name.to_owned(),
            content: NoteContent::Preview(make_preview(reader.lines()).map_err(io_error)?),
        });
    }

    notes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(notes)
}

fn note(name: &str) -> Result<Note, String> {
    let content = fs::read_to_string(path(name)?).map_err(io_error)?;
    Ok(Note {
        name: name.to_owned(),
        content: NoteContent::FullBody(content),
    })
}

fn save(SaveRequest { name, content }: SaveRequest) -> Result<Note, String> {
    fs::write(path(&name)?, content).map_err(io_error)?;
    note(&name)
}

/// `fs::rename` replaces the file it renames to, so a taken name is refused first.
fn rename(RenameRequest { name, new_name }: RenameRequest) -> Result<Vec<Note>, String> {
    let (from, to) = (path(&name)?, path(&new_name)?);
    if to.exists() {
        return Err(format!("A note '{new_name}' exists already"));
    }
    fs::rename(from, to).map_err(io_error)?;
    list()
}

fn delete(name: &str) -> Result<Vec<Note>, String> {
    fs::remove_file(path(name)?).map_err(io_error)?;
    list()
}

fn io_error(err: io::Error) -> String {
    err.to_string()
}

fn parse<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    serde_json::from_slice(body).map_err(|err| format!("Invalid request: {err}"))
}

fn answer(result: Result<Response, String>) -> HttpResponse<Vec<u8>> {
    let (status, response) = match result {
        Ok(response) => (StatusCode::OK, response),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, Response::Error(err)),
    };
    let body = serde_json::to_vec(&response).expect("the response serializes");

    let mut response = HttpResponse::new(body);
    *response.status_mut() = status;
    response
}

laplace_back_api::export!(Notes);

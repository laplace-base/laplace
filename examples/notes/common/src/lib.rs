//! What the front and the back of the Notes lapp exchange: notes are markdown files `<name>.md` in
//! the data directory of the lapp.

use std::{io, iter};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Note {
    pub name: String,
    pub content: NoteContent,
}

/// A note in the list has its preview, an open note its whole body.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub enum NoteContent {
    Preview(String),
    FullBody(String),
}

impl NoteContent {
    pub const PREVIEW_LIMIT: usize = 300;

    pub fn text(&self) -> &str {
        match self {
            Self::Preview(text) | Self::FullBody(text) => text,
        }
    }
}

/// The beginning of a note: up to [`NoteContent::PREVIEW_LIMIT`] characters, and only up to a `---`
/// line after an empty one, if there is such a line.
pub fn make_preview(lines: impl Iterator<Item = io::Result<String>>) -> io::Result<String> {
    let mut preview = String::new();
    let mut preview_chars = 0;

    let mut prev_line = String::new();
    'lines: for line in lines {
        let line = line?;
        if line.starts_with("---") && prev_line.is_empty() {
            break 'lines;
        }

        for ch in line.chars().chain(iter::once('\n')) {
            preview.push(ch);
            preview_chars += 1;
            if preview_chars >= NoteContent::PREVIEW_LIMIT {
                break 'lines;
            }
        }
        prev_line = line;
    }

    if preview.ends_with("\n\n") {
        preview.pop();
    }

    Ok(preview)
}

/// Whether `name` can name a note: its file is `<name>.md` right in the data directory.
pub fn is_valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.trim() == name
        && name.chars().count() <= 200
        && !name.starts_with('.')
        && !name.chars().any(|ch| matches!(ch, '/' | '\\') || ch.is_control())
}

/// The answer of the back, as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub enum Response {
    Notes(Vec<Note>),
    Note(Note),
    Error(String),
}

/// `POST /note`, `POST /delete`: the note `name`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct NoteRequest {
    pub name: String,
}

/// `POST /save`: writes the note `name`, a new one or not.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SaveRequest {
    pub name: String,
    pub content: String,
}

/// `POST /rename`: gives the note `name` the name `new_name`, which no note has.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RenameRequest {
    pub name: String,
    pub new_name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(text: &str) -> String {
        make_preview(text.lines().map(|line| Ok(line.to_owned()))).unwrap()
    }

    #[test]
    fn preview_stops_at_a_separator_or_the_limit() {
        assert_eq!(preview("# Title\n\nBody"), "# Title\n\nBody\n");
        assert_eq!(preview("Intro\n\n---\nRest"), "Intro\n");
        assert_eq!(preview("a\n---\nb"), "a\n---\nb\n");
        assert_eq!(preview(&"x".repeat(1000)).chars().count(), NoteContent::PREVIEW_LIMIT);
    }

    #[test]
    fn note_names() {
        for valid in ["todo", "Заметка 1", "a.b"] {
            assert!(is_valid_name(valid), "{valid}");
        }
        for invalid in ["", " ", " a", "a/b", "..", ".hidden", "a\\b", "a\nb"] {
            assert!(!is_valid_name(invalid), "{invalid:?}");
        }
    }
}

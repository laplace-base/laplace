//! The channel to the frontend of the lapp: messages the backend sends to its window while one of its
//! calls runs (`handle`, `init`, `on_message`); the window takes them as they come.
//!
//! ```ignore
//! front::send_text(r#"<div id="pushes" hx-swap-oob="afterbegin">New</div>"#)?;
//! ```

use crate::bindings::laplace::lapp::front as wit;

/// An error of sending: no subscribed window, or no permission.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Error(String);

impl Error {
    /// Whether no window of the lapp has subscribed to the messages, or it is gone.
    pub fn is_no_client(&self) -> bool {
        self.0 == "no client" || self.0.starts_with("the client is gone")
    }

    /// Whether the frontend of the lapp may not talk to its backend (`invoke_back`).
    pub fn is_permission_denied(&self) -> bool {
        self.0.starts_with("permission denied")
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

/// Sends `message` to the frontend; nothing is buffered without a subscribed window.
pub fn send(message: &[u8]) -> Result<(), Error> {
    wit::send(message).map_err(Error)
}

/// Sends `text`, an HTML fragment for instance, to the frontend.
pub fn send_text(text: &str) -> Result<(), Error> {
    send(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_told_apart() {
        assert!(Error("no client".into()).is_no_client());
        assert!(Error("the client is gone: closed".into()).is_no_client());
        assert!(Error("permission denied: invoke_back".into()).is_permission_denied());
        assert!(!Error("permission denied: invoke_back".into()).is_no_client());
    }
}

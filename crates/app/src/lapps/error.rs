use std::path::PathBuf;

use laplace_domain::lapp::name::LappName;
use laplace_settings::lapp::access::Permission;
use laplace_settings::lapp::file::LappSettingsError;
use thiserror::Error;

/// The causes go into the messages, as that is all the frontend gets of an error.
#[derive(Debug, Error)]
pub enum LappError {
    #[error("Command '{command}' is only available to the launcher, not to the window '{window}'")]
    LauncherOnly { command: &'static str, window: String },

    #[error("Lapp '{0}' is not found")]
    NotFound(String),

    #[error("Lapp '{0}' is not enabled")]
    NotEnabled(LappName),

    #[error("Lapp '{0}' has no backend")]
    NoBackend(LappName),

    #[error("Lapp '{name}' is denied the permission '{}'", permission.as_str())]
    PermissionDenied { name: LappName, permission: Permission },

    #[error("Failed to read the manifest '{}': {error}", path.display())]
    Manifest { path: PathBuf, error: LappSettingsError },

    #[error("Failed to read the user settings '{}': {error}", path.display())]
    UserSettings { path: PathBuf, error: LappSettingsError },

    #[error("Failed to save the user settings '{}': {error}", path.display())]
    SaveUserSettings { path: PathBuf, error: LappSettingsError },

    #[error("The change of lapp '{name}' is refused: {reason}")]
    Refused { name: LappName, reason: String },

    #[error("The data directory '{}' of lapp '{name}' is not accepted: {reason}", path.display())]
    DataDir {
        name: LappName,
        path: PathBuf,
        reason: String,
    },

    #[error("Failed to start lapp '{name}': {error:#}")]
    Start { name: LappName, error: anyhow::Error },

    #[error("Lapp '{name}' failed to initialize: {message}")]
    Init { name: LappName, message: String },

    #[error("The lapp is not installed: {0}")]
    Install(String),

    #[error("The lapp is not removed: {0}")]
    Remove(String),

    // Boxed: the archive error is large, and this one is returned by every request.
    #[error("The lapp archive is not accepted: {0}")]
    Lar(Box<laplace_lar::LarError>),

    #[error("Lapp installation file operation error: {0}")]
    InstallIo(#[from] std::io::Error),

    #[error("Lapp '{0}' takes no messages of its frontend")]
    NoMessageHandler(LappName),

    #[error("Lapp '{caller}' is denied the request to lapp '{target}': {reason}")]
    LappRequestDenied {
        caller: LappName,
        target: LappName,
        reason: String,
    },

    #[error(
        "The {what} of lapp '{name}' is {len} bytes long: the most is {max} bytes (`lapps.max_body_mb` of the \
         platform settings)"
    )]
    BodyTooLarge {
        name: String,
        /// What is too large: the body of a request, of a response, a message.
        what: &'static str,
        len: usize,
        max: usize,
    },

    #[error("Lapp '{name}' did not handle the request in {timeout_ms} ms")]
    Timeout { name: LappName, timeout_ms: u64 },

    #[error("Lapp '{0}' is busy")]
    Busy(LappName),

    #[error("Lapp '{0}' is terminated")]
    Terminated(LappName),

    #[error("Lapp '{0}' is still stopping")]
    Stopping(LappName),

    #[error("Lapp '{name}' failed to handle the request: {error:#}")]
    Handle { name: LappName, error: wasmtime::Error },
}

impl From<LappError> for String {
    fn from(value: LappError) -> Self {
        value.to_string()
    }
}

pub type LappResult<T> = Result<T, LappError>;

impl From<laplace_lar::LarError> for LappError {
    fn from(err: laplace_lar::LarError) -> Self {
        Self::Lar(Box::new(err))
    }
}

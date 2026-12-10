use std::path::PathBuf;

use laplace_settings::lapp::access::Permission;
use laplace_settings::lapp::file::LappSettingsError;
use thiserror::Error;
use wasmtime::Trap;

/// The causes go into the messages, as that is all the frontend gets of an error.
#[derive(Debug, Error)]
pub enum LappError {
    #[error("Command '{command}' is only available to the launcher, not to the window '{window}'")]
    LauncherOnly { command: &'static str, window: String },

    #[error("Lapp '{0}' is not found")]
    NotFound(String),

    #[error("Lapp '{0}' is not enabled")]
    NotEnabled(String),

    #[error("Lapp '{0}' has no backend")]
    NoBackend(String),

    #[error("Lapp '{name}' is denied the permission '{}'", permission.as_str())]
    PermissionDenied { name: String, permission: Permission },

    #[error("Failed to read the manifest '{}': {error}", path.display())]
    Manifest { path: PathBuf, error: LappSettingsError },

    #[error("Failed to read the user settings '{}': {error}", path.display())]
    UserSettings { path: PathBuf, error: LappSettingsError },

    #[error("Failed to save the user settings '{}': {error}", path.display())]
    SaveUserSettings { path: PathBuf, error: LappSettingsError },

    #[error("Failed to start lapp '{name}': {error:#}")]
    Start { name: String, error: anyhow::Error },

    #[error("Lapp '{name}' failed to initialize: {message}")]
    Init { name: String, message: String },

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
    NoMessageHandler(String),

    #[error("Lapp '{caller}' is denied the request to lapp '{target}': {reason}")]
    LappRequestDenied {
        caller: String,
        target: String,
        reason: String,
    },

    #[error("Lapp '{name}' did not handle the request in {timeout_ms} ms")]
    Timeout { name: String, timeout_ms: u64 },

    #[error("Lapp '{name}' failed to handle the request: {error:#}")]
    Handle { name: String, error: wasmtime::Error },
}

impl LappError {
    pub fn wasm_call(name: impl Into<String>, timeout_ms: u64, error: wasmtime::Error) -> Self {
        if error.downcast_ref::<Trap>() == Some(&Trap::Interrupt) {
            LappError::Timeout {
                name: name.into(),
                timeout_ms,
            }
        } else {
            LappError::Handle {
                name: name.into(),
                error,
            }
        }
    }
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

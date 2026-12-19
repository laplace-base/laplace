use std::borrow::Borrow;

use derive_more::{AsRef, Deref, Display};
use serde::Serialize;

pub use self::error::{LappNameError, LappNameResult};
pub use self::registry::GlobalLappNames;
use crate::lapp::name::error::InvalidCharactersError;
use crate::validation::{validate_length, validate_trimmed};

pub mod error;
pub mod owned;
pub mod registry;

#[derive(AsRef, Clone, Copy, Debug, Deref, Display, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[as_ref(str)]
pub struct ReservedLappName(&'static str);

impl ReservedLappName {
    /// Name of the launcher, the lapp of the platform itself.
    pub const LAUNCHER: &str = "laplace";

    /// Name of the frontend assets shared by every window, `<frontend_assets_root>/vendor/`.
    pub const VENDOR: &str = "vendor";

    pub fn check_launcher(name: &str) -> bool {
        name == Self::LAUNCHER
    }

    /// Whether `name` belongs to the platform and cannot name a lapp.
    pub fn check(name: &str) -> Option<Self> {
        if name == Self::LAUNCHER {
            Some(Self(Self::LAUNCHER))
        } else if name == Self::VENDOR {
            Some(Self(Self::VENDOR))
        } else {
            None
        }
    }
}

pub fn validate_name_chars(input: &str) -> bool {
    !input.starts_with('-') && !input.ends_with('-') && input.bytes().all(is_name_safe_char)
}

fn is_name_safe_char(ch: u8) -> bool {
    ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-'
}

#[derive(AsRef, Clone, Copy, Debug, Display, Deref, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[as_ref(str)]
pub struct LappName(&'static str);

impl LappName {
    pub const MIN_LENGTH: usize = 2;

    /// The longest lapp name: the longest DNS label.
    pub const MAX_LENGTH: usize = 63;

    /// Whether `name` can name a lapp: it is a directory and file name, a window label and a host name,
    /// so it is a DNS label of `a-z`, `0-9` and `-`, at most [`Self::MAX_LENGTH`] long, with no `-` at either
    /// end.
    pub fn validate(name: &str) -> LappNameResult<()> {
        if !validate_trimmed(name) {
            return Err(LappNameError::Untrimmed);
        }

        validate_length(name.len(), Self::MIN_LENGTH, Self::MAX_LENGTH)?;

        if let Some(reserved) = ReservedLappName::check(name) {
            return Err(LappNameError::ReservedName(reserved));
        }

        if !validate_name_chars(name) {
            return Err(LappNameError::InvalidCharacters(InvalidCharactersError));
        }

        Ok(())
    }

    pub fn new(name: &'static str) -> LappNameResult<Self> {
        Self::validate(name).map(|_| Self(name))
    }

    pub fn as_str(&self) -> &'static str {
        self.0
    }
}

/// This implementation allows you to use `&str` to get the value from a Map with `LappName` keys.
impl Borrow<str> for LappName {
    fn borrow(&self) -> &str {
        self.0
    }
}

impl From<LappName> for String {
    fn from(name: LappName) -> Self {
        name.as_str().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validation::InvalidLengthError;

    #[test]
    fn lapp_names_are_dns_labels() {
        for valid in ["echo", "todo-list", "aa", "x1-2", &"a".repeat(LappName::MAX_LENGTH)] {
            assert!(LappName::validate(valid).is_ok(), "{valid}");
        }

        for (invalid, err) in [
            (" ", LappNameError::Untrimmed),
            (
                "",
                LappNameError::InvalidLength(InvalidLengthError {
                    min: LappName::MIN_LENGTH,
                    max: LappName::MAX_LENGTH,
                    actual: 0,
                }),
            ),
            (
                "a",
                LappNameError::InvalidLength(InvalidLengthError {
                    min: LappName::MIN_LENGTH,
                    max: LappName::MAX_LENGTH,
                    actual: 1,
                }),
            ),
            ("-todo", LappNameError::InvalidCharacters(InvalidCharactersError)),
            ("todo-", LappNameError::InvalidCharacters(InvalidCharactersError)),
            ("--", LappNameError::InvalidCharacters(InvalidCharactersError)),
            ("Todo", LappNameError::InvalidCharacters(InvalidCharactersError)),
            ("to_do", LappNameError::InvalidCharacters(InvalidCharactersError)),
            ("to.do", LappNameError::InvalidCharacters(InvalidCharactersError)),
            ("тудý", LappNameError::InvalidCharacters(InvalidCharactersError)),
            (
                &"a".repeat(LappName::MAX_LENGTH + 1),
                LappNameError::InvalidLength(InvalidLengthError {
                    min: LappName::MIN_LENGTH,
                    max: LappName::MAX_LENGTH,
                    actual: LappName::MAX_LENGTH + 1,
                }),
            ),
        ] {
            assert_eq!(LappName::validate(invalid).unwrap_err(), err);
        }
    }
}

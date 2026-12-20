use thiserror::Error;

use crate::lapp::name::ReservedLappName;
use crate::validation::InvalidLengthError;

#[derive(Debug, Error, PartialEq)]
pub enum LappNameError {
    #[error("has leading or trailing whitespaces")]
    Untrimmed,

    #[error("{0}")]
    InvalidLength(#[from] InvalidLengthError),

    #[error("{0}")]
    InvalidCharacters(#[from] InvalidCharactersError),

    #[error("reserved name '{0}'")]
    ReservedName(ReservedLappName),
}

#[derive(Error, Debug, Clone, PartialEq)]
#[error("invalid characters: expected only a-z, 0-9 and '-', not at either end")]
pub struct InvalidCharactersError;

pub type LappNameResult<T> = Result<T, LappNameError>;

use std::borrow::Borrow;

use derive_more::{AsRef, Deref, Display};
use serde::{Deserialize, Serialize};

use crate::lapp::name::{LappName, LappNameError, LappNameResult};

#[derive(AsRef, Clone, Debug, Display, Deref, Hash, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[as_ref(str)]
#[serde(try_from = "String")]
pub struct LappNameOwned(String);

impl LappNameOwned {
    pub fn new(name: impl AsRef<str> + Into<String>) -> LappNameResult<Self> {
        LappName::validate(name.as_ref()).map(|_| Self(name.into()))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// This implementation allows you to use `&str` to get the value from a Map with `LappName` keys.
impl Borrow<str> for LappNameOwned {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl From<LappName> for LappNameOwned {
    fn from(name: LappName) -> Self {
        Self(name.into())
    }
}

impl From<LappNameOwned> for String {
    fn from(name: LappNameOwned) -> Self {
        name.0
    }
}

impl TryFrom<String> for LappNameOwned {
    type Error = LappNameError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

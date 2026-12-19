use std::borrow::Cow;

use papaya::HashSet;

use crate::lapp::name::{LappName, LappNameResult};

#[derive(Debug, Default)]
pub struct GlobalLappNames {
    registry: HashSet<LappName>,
}

impl GlobalLappNames {
    pub fn contains(&self, name: &str) -> bool {
        self.registry.pin().contains(name)
    }

    pub fn get(&self, name: &str) -> Option<LappName> {
        self.registry.pin().get(name).cloned()
    }

    pub fn insert(&mut self, name: Cow<'static, str>) -> LappNameResult<LappName> {
        let name = match name {
            Cow::Borrowed(name) => name,
            Cow::Owned(name) => name.leak(),
        };
        let lapp_name = LappName::new(name)?;

        self.registry.pin().insert(lapp_name);
        Ok(lapp_name)
    }

    pub fn get_or_insert(&self, name: impl AsRef<str> + Into<String>) -> LappNameResult<LappName> {
        let registry = self.registry.pin();
        match registry.get(name.as_ref()).copied() {
            Some(lapp_name) => Ok(lapp_name),
            None => {
                let lapp_name = LappName::new(name.into().leak())?;
                registry.insert(lapp_name);
                Ok(lapp_name)
            },
        }
    }

    pub fn get_or_insert_static(&self, name: &'static str) -> LappNameResult<LappName> {
        let registry = self.registry.pin();
        match registry.get(name).copied() {
            Some(lapp_name) => Ok(lapp_name),
            None => {
                let lapp_name = LappName::new(name)?;
                registry.insert(lapp_name);
                Ok(lapp_name)
            },
        }
    }
}

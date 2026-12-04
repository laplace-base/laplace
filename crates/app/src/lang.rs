//! The language of the platform: `platform.lang` of `Laplace.toml`, unless the user has chosen
//! another one in the launcher. The choice is a decision of the user about the launcher, so it is
//! kept where those about the lapps are: in `<config_root>/laplace.toml`, whose other entries are
//! left as they are.

use std::fs;
use std::path::PathBuf;
use std::sync::{PoisonError, RwLock};

const KEY: &str = "lang";

#[derive(Debug)]
pub struct Lang {
    current: RwLock<String>,
    /// The decisions file of the launcher; without one the choice lasts until the exit.
    path: Option<PathBuf>,
}

/// Whether `lang` looks like a language tag: `en`, `ru`, `pt-BR`.
pub fn is_valid_lang(lang: &str) -> bool {
    (1..=16).contains(&lang.len()) && lang.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
}

impl Lang {
    /// `default` unless the file at `path` has a valid choice.
    pub fn new(default: String, path: Option<PathBuf>) -> Self {
        let saved = path.as_ref().and_then(|path| {
            let content = fs::read_to_string(path).ok()?;
            let table = content
                .parse::<toml::Table>()
                .inspect_err(|err| log::warn!("Failed to read the language from '{}': {err}", path.display()))
                .ok()?;

            table
                .get(KEY)?
                .as_str()
                .filter(|lang| is_valid_lang(lang))
                .map(str::to_owned)
        });

        Self {
            current: RwLock::new(saved.unwrap_or(default)),
            path,
        }
    }

    pub fn get(&self) -> String {
        self.current.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Chooses `lang` and keeps it in the decisions file of the launcher.
    pub fn set(&self, lang: &str) -> Result<(), String> {
        if !is_valid_lang(lang) {
            return Err(format!("'{lang}' is not a language"));
        }

        if let Some(path) = &self.path {
            let mut table = match fs::read_to_string(path) {
                Ok(content) => content
                    .parse::<toml::Table>()
                    .map_err(|err| format!("Failed to read '{}': {err}", path.display()))?,
                Err(_) => toml::Table::new(),
            };
            table.insert(KEY.into(), lang.into());

            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir).map_err(|err| err.to_string())?;
            }
            let tmp_path = path.with_extension("toml.tmp");
            let content = toml::to_string(&table).map_err(|err| err.to_string())?;
            fs::write(&tmp_path, content)
                .and_then(|()| fs::rename(&tmp_path, path))
                .map_err(|err| format!("Failed to save the language to '{}': {err}", path.display()))?;
        }

        *self.current.write().unwrap_or_else(PoisonError::into_inner) = lang.into();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chosen_language_is_kept_with_the_other_entries() {
        let tmp_dir = std::env::temp_dir().join(format!("laplace-lang-{}", std::process::id()));
        let path = tmp_dir.join("laplace.toml");
        fs::create_dir_all(&tmp_dir).unwrap();
        fs::write(&path, "other = 1\n").unwrap();

        let lang = Lang::new("en".into(), Some(path.clone()));
        assert_eq!(lang.get(), "en");
        lang.set("ru").unwrap();
        assert_eq!(lang.get(), "ru");
        assert!(lang.set("../x").is_err());
        assert!(lang.set("").is_err());
        assert_eq!(lang.get(), "ru");

        let content = fs::read_to_string(&path).unwrap();
        assert!(
            content.contains("other = 1") && content.contains("lang = \"ru\""),
            "{content}"
        );
        assert_eq!(Lang::new("en".into(), Some(path)).get(), "ru");
        fs::remove_dir_all(tmp_dir).ok();
    }
}

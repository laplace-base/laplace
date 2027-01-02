//! The language files of the platform: `<lang>.toml` with the strings of a language, listed in
//! `index.toml` next to them. The launcher and the host read them the same way.

use std::collections::HashMap;

/// The name of the file that lists the languages.
pub const INDEX_FILE: &str = "index.toml";

/// The name of the file with the strings of `lang`.
pub fn file_name(lang: &str) -> String {
    format!("{lang}.toml")
}

/// The strings of a language file: nested tables give dotted keys, `a.b` for `[a] b = …`.
pub fn parse(content: &str) -> Result<HashMap<String, String>, String> {
    fn flatten(table: &toml::Table, prefix: &str, messages: &mut HashMap<String, String>) {
        for (key, value) in table {
            let key = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            match value {
                toml::Value::String(text) => {
                    messages.insert(key, text.clone());
                },
                toml::Value::Table(table) => flatten(table, &key, messages),
                _ => {},
            }
        }
    }

    let table: toml::Table = content.parse().map_err(|err| format!("{err}"))?;
    let mut messages = HashMap::new();
    flatten(&table, "", &mut messages);
    Ok(messages)
}

/// The languages the index `content` lists.
pub fn langs(content: &str) -> Result<Vec<String>, String> {
    content
        .parse::<toml::Table>()
        .map_err(|err| format!("Invalid index of the languages: {err}"))?
        .get("langs")
        .and_then(toml::Value::as_array)
        .map(|langs| {
            langs
                .iter()
                .filter_map(|lang| lang.as_str().map(str::to_owned))
                .collect()
        })
        .ok_or_else(|| "Empty language list".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_under_dotted_keys_flat_or_nested() {
        let messages = parse("\"a.b\" = \"flat\"\nnumber = 1\n[c]\nd = \"nested\"\n[c.e]\nf = \"deep\"\n").unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages["a.b"], "flat");
        assert_eq!(messages["c.d"], "nested");
        assert_eq!(messages["c.e.f"], "deep");
        assert!(parse("not toml").is_err());
    }

    #[test]
    fn index_lists_the_languages() {
        assert_eq!(langs("langs = [\"ru\", \"de\"]\n").unwrap(), ["ru", "de"]);
        assert!(langs("other = 1\n").is_err());
        assert!(langs("langs = [").is_err());
        assert_eq!(file_name("ru"), "ru.toml");
    }
}

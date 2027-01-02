//! The built-in English has every key the code uses, every loaded language has the keys of English
//! and no others, and the index lists every language file.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use laplace_settings::lapp::access::{BackPermission, FrontPermission};

fn crate_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn loaded_dir() -> PathBuf {
    crate_dir().join("webassets/locales")
}

/// The strings of a language file: nested tables give dotted keys, as the launcher reads them.
fn messages(path: &Path) -> BTreeMap<String, String> {
    fn flatten(table: &toml::Table, prefix: &str, messages: &mut BTreeMap<String, String>) {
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
                value => panic!("'{key}' is {value}, not a string"),
            }
        }
    }

    let table: toml::Table = fs::read_to_string(path).unwrap().parse().unwrap();
    let mut messages = BTreeMap::new();
    flatten(&table, "", &mut messages);
    messages
}

fn english() -> BTreeMap<String, String> {
    messages(&crate_dir().join("locales/en.toml"))
}

#[test]
fn every_language_has_the_keys_of_english() {
    let english: BTreeSet<String> = english().into_keys().collect();
    let index: toml::Table = fs::read_to_string(loaded_dir().join("index.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let listed: BTreeSet<&str> = index["langs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|lang| lang.as_str().unwrap())
        .collect();

    let mut files = BTreeSet::new();
    for entry in fs::read_dir(loaded_dir()).unwrap() {
        let path = entry.unwrap().path();
        let Some(lang) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|&stem| stem != "index")
        else {
            continue;
        };
        files.insert(lang.to_owned());

        let messages = messages(&path);
        let keys: BTreeSet<String> = messages.keys().cloned().collect();
        assert_eq!(
            english.difference(&keys).collect::<Vec<_>>(),
            Vec::<&String>::new(),
            "{lang}: untranslated"
        );
        assert_eq!(
            keys.difference(&english).collect::<Vec<_>>(),
            Vec::<&String>::new(),
            "{lang}: not in English"
        );
        for (key, text) in &messages {
            assert!(!text.trim().is_empty(), "{lang}: '{key}' is empty");
        }
    }
    assert_eq!(files.iter().map(String::as_str).collect::<BTreeSet<_>>(), listed);
}

#[test]
fn every_key_of_the_code_is_in_english() {
    fn sources(dir: &Path, files: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, files);
            } else {
                files.push(path);
            }
        }
    }

    let keys = english();
    let mut files = Vec::new();
    sources(&crate_dir().join("src"), &mut files);

    for path in files {
        let code = fs::read_to_string(&path).unwrap();
        for (at, _) in code.match_indices("t!(\"") {
            // `t!`, not the end of another macro such as `format!`.
            if code[..at].ends_with(|ch: char| ch.is_alphanumeric() || ch == '_') {
                continue;
            }
            let used = &code[at + 4..];
            let key = &used[..used.find('"').unwrap()];
            assert!(keys.contains_key(key), "{}: '{key}' is not in English", path.display());
        }
    }
}

/// The labels of the permissions are looked up by their names.
#[test]
fn every_permission_has_a_label() {
    use BackPermission as B;
    use FrontPermission as F;

    let keys = english();
    let front = [
        F::InvokeBack,
        F::Http,
        F::Websocket,
        F::LappsOutgoing,
        F::OpenLinks,
        F::Microphone,
        F::Camera,
    ]
    .map(|p| format!("permissions.front.{}", p.as_str()));
    let back = [
        B::FileRead,
        B::FileWrite,
        B::Http,
        B::Websocket,
        B::Tcp,
        B::Database,
        B::LappsIncoming,
        B::LappsOutgoing,
    ]
    .map(|p| format!("permissions.back.{}", p.as_str()));
    for key in front.iter().chain(&back) {
        assert!(keys.contains_key(key), "{key}");
    }
}

/// The texts of the installation warnings are looked up by their names.
#[test]
fn every_install_warning_has_a_text() {
    use laplace_settings::lapp::install::InstallWarning as W;

    let keys = english();
    for warning in [
        W::Unsigned,
        W::UnknownPublisher,
        W::Downgrade,
        W::SameVersion,
        W::VersionsNotComparable,
        W::PublisherConflict,
    ] {
        let name: &'static str = warning.into();
        assert!(keys.contains_key(&format!("add.warning.{name}")), "{name}");
    }
}

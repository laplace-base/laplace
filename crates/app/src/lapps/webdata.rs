//! What the windows of the lapps keep at their origins — local storage, IndexedDB, caches — and what
//! is left of it when a lapp is gone.
//!
//! The data is in the profile of the webview, by the origin of the lapp, `lapp-<name>://localhost`,
//! and the platform cannot remove it from outside of a page. So it remembers the names of the lapps
//! whose windows may have left data — every lapp it has seen in the registry — in the decisions
//! file of the launcher. A name it remembers that is not in the registry is a leftover: of a lapp
//! removed in the launcher or by hand while the platform was closed, alike.
//!
//! A leftover is cleaned by a window at the origin of the name, where the host serves [`asset`]
//! instead of a frontend: a page that clears the storages and tells the host, which then forgets
//! the name.

use std::path::{Path, PathBuf};
use std::{fs, io};

use laplace_settings::lapp;
use tauri::http::{Response, header};

use crate::lapps::LappsManager;

/// The key of the decisions file of the launcher with the remembered names.
const KEY: &str = "web_data";

const CLEAN_LABEL_PREFIX: &str = "clean:";

/// The `Clear-Site-Data` header that asks the webview to drop the storage and the HTTP cache of the
/// origin of the page, where it honours the header.
pub const CLEAR_SITE_DATA: tauri::http::HeaderValue = tauri::http::HeaderValue::from_static("\"cache\", \"storage\"");

/// The label of the window that cleans the origin of `lapp_name`. It is no lapp name, so the window
/// is never taken for the one of a lapp.
pub fn clean_label(lapp_name: &str) -> String {
    format!("{CLEAN_LABEL_PREFIX}{lapp_name}")
}

/// The name whose origin the window `label` cleans, if it is a cleaning window.
pub fn cleaned_name(label: &str) -> Option<&str> {
    label
        .strip_prefix(CLEAN_LABEL_PREFIX)
        .filter(|name| lapp::is_valid_name(name))
}

/// The path of the cleaning script in the origin of every lapp: reserved by the platform.
pub const SCRIPT_PATH: &str = "/.laplace/clean.js";

fn response(content_type: &str, content: String, csp: &str) -> Response<Vec<u8>> {
    Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_SECURITY_POLICY, csp)
        .header(header::CACHE_CONTROL, "no-store")
        // Where the webview honours it, the HTTP cache of the origin goes too; WebKitGTK does not
        // for a custom scheme, so the script does the cleaning.
        .header("clear-site-data", CLEAR_SITE_DATA)
        .body(content.into_bytes())
        .expect("the response is valid")
}

/// The cleaning page, with the `Content-Security-Policy` `csp`: its script clears what a window has
/// kept at the origin and reports to the host. With `then_start` it then loads the start page of
/// the lapp — the page is the first one of the window of a lapp, not of a cleaning window.
pub fn page(csp: &str, then_start: bool) -> Response<Vec<u8>> {
    let script = if then_start {
        format!("{SCRIPT_PATH}?then=start")
    } else {
        SCRIPT_PATH.to_owned()
    };
    let content = include_str!("./clean/index.html").replace("{script}", &script);
    response("text/html", content, csp)
}

pub fn script(csp: &str) -> Response<Vec<u8>> {
    response(
        "text/javascript",
        include_str!("./clean/clean.js").to_owned(),
        csp,
    )
}

fn read_names(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .ok()
        .and_then(|content| content.parse::<toml::Table>().ok())
        .and_then(|table| {
            let names = table.get(KEY)?.as_array()?;
            Some(
                names
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect(),
            )
        })
        .unwrap_or_default()
}

/// Writes the names, leaving the other entries of the file as they are.
fn write_names(path: &Path, names: &[String]) -> io::Result<()> {
    let mut table = fs::read_to_string(path)
        .ok()
        .and_then(|content| content.parse::<toml::Table>().ok())
        .unwrap_or_default();
    table.insert(KEY.into(), names.to_vec().into());

    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp_path = path.with_extension("toml.tmp");
    fs::write(&tmp_path, toml::to_string(&table).map_err(io::Error::other)?)?;
    fs::rename(tmp_path, path)
}

impl LappsManager {
    fn web_data_config_path(&self) -> PathBuf {
        self.settings().user_config_path(lapp::MAIN_NAME)
    }

    /// Remembers that the windows of the lapps of the registry may keep data: at startup, and when
    /// a lapp is installed.
    pub fn remember_web_data(&self) {
        let config_path = self.web_data_config_path();
        let mut names = read_names(&config_path);
        let known = names.len();

        for name in self.guard().names() {
            if !names.iter().any(|known| known == name) {
                names.push(name.to_owned());
            }
        }

        if names.len() != known {
            names.sort();
            write_names(&config_path, &names)
                .unwrap_or_else(|err| log::warn!("Failed to remember the lapps with window data: {err}"));
        }
    }

    /// The names whose windows may have left data though there is no such lapp any more, sorted.
    pub fn web_data_leftovers(&self) -> Vec<String> {
        let lapps = self.guard();
        let mut names: Vec<_> = read_names(&self.web_data_config_path())
            .into_iter()
            .filter(|name| lapp::is_valid_name(name) && !lapp::is_reserved(name) && lapps.lapp(name).is_none())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Forgets the leftover `name`: its origin is cleaned. A lapp of the registry is not forgotten.
    pub fn forget_web_data(&self, name: &str) {
        if self.guard().lapp(name).is_some() {
            return;
        }

        let path = self.web_data_config_path();
        let mut names = read_names(&path);
        let known = names.len();
        names.retain(|known| known != name);

        if names.len() != known {
            write_names(&path, &names)
                .unwrap_or_else(|err| log::warn!("Failed to forget the window data of lapp '{name}': {err}"));
        }
    }
}

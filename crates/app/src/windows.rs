//! The windows as the user has left them: the size, the position, whether the window is maximized
//! or takes the whole screen. The window of the launcher and that of every lapp are remembered by
//! their labels — a lapp by its name — and are opened the next time as they were closed.
//!
//! `tauri-plugin-window-state` does it: it restores a window when it is created, follows it while it
//! is open and writes the file at the exit. What it does not do is done here: the file is with the
//! decisions of the user, not in the directory of the application, so that another `Laplace.toml`
//! has windows of its own; it is written when a window is closed too, so that a crash does not lose
//! it; and the window of a lapp that is gone is forgotten — the plugin gives no way to take a window
//! out of what it remembers, so the file is cleaned before the plugin reads it ([`forget_absent`]),
//! and a lapp removed in this run gets its window anew when one of its name is opened ([`reset`]).
//!
//! Desktop only: a window on Android is an activity that takes the screen.

use std::path::{Path, PathBuf};
use std::{fs, io, path};

use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, LogicalSize, WebviewWindow};
use tauri_plugin_window_state::{AppHandleExt as _, StateFlags};

use crate::lapps::webdata;

/// The file of the windows, next to the decisions of the user about the launcher.
const FILE_NAME: &str = "laplace.windows.json";

/// What is remembered of a window. Not whether it is visible: a window remembered as hidden would
/// never be seen again.
const FLAGS: StateFlags = StateFlags::SIZE
    .union(StateFlags::POSITION)
    .union(StateFlags::MAXIMIZED)
    .union(StateFlags::FULLSCREEN);

/// The size of a window nothing is remembered of, as Tauri opens one.
const DEFAULT_SIZE: LogicalSize<f64> = LogicalSize::new(1024.0, 768.0);

/// The file of the windows for the decisions in `config_root`. Absolute: the plugin takes a relative
/// one as being in the directory of the application.
pub fn state_path(config_root: &Path) -> PathBuf {
    let path = config_root.join(FILE_NAME);
    path::absolute(&path).unwrap_or(path)
}

/// Whether the window `label` is remembered: not the hidden one that cleans the origin of a removed
/// lapp.
pub fn is_remembered(label: &str) -> bool {
    webdata::cleaned_name(label).is_none()
}

/// Takes out of the file `path` the windows `is_known` does not tell as those of the launcher or of
/// a lapp that is there, and returns how many they were: a lapp installed later under the name of a
/// removed one does not get its window. The directory of the file is made, for the plugin to write
/// into.
pub fn forget_absent(path: &Path, is_known: impl Fn(&str) -> bool) -> io::Result<usize> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let content = match fs::read(path) {
        Ok(content) => content,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };

    let mut windows: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(&content)?;
    let before = windows.len();
    windows.retain(|label, _| is_known(label));
    let forgotten = before - windows.len();
    if forgotten > 0 {
        fs::write(path, serde_json::to_vec_pretty(&windows)?)?;
    }
    Ok(forgotten)
}

/// The plugin that remembers the windows in the file `path`.
pub fn plugin(path: &Path) -> TauriPlugin<tauri::Wry> {
    let mut builder = tauri_plugin_window_state::Builder::new()
        .with_state_flags(FLAGS)
        .with_filter(is_remembered);

    if let Some(path) = path.to_str() {
        builder = builder.with_filename(path);
    } else {
        log::warn!(
            "The path '{}' is not UTF-8: the windows are remembered in the directory of the application",
            path.display()
        );
    }
    builder.build()
}

/// Writes the windows as they are now: when one is closed, not only at the exit.
pub fn save(app: &AppHandle) {
    if let Err(err) = app.save_window_state(FLAGS) {
        log::warn!("The windows are not remembered: {err}");
    }
}

/// Makes `window`, restored as the window of a lapp that is gone, the one nothing is remembered of.
pub fn reset(window: &WebviewWindow) {
    if let Err(err) = reset_inner(window) {
        log::warn!("The window '{}' is not reset: {err}", window.label());
    }
}

fn reset_inner(window: &WebviewWindow) -> tauri::Result<()> {
    window.set_fullscreen(false)?;
    window.unmaximize()?;
    window.set_size(DEFAULT_SIZE)?;
    window.center()
}

#[cfg(test)]
mod tests {
    use std::{env, process};

    use super::*;

    #[test]
    fn cleaning_window_is_not_remembered() {
        assert!(is_remembered("laplace"));
        assert!(is_remembered("echo"));
        assert!(!is_remembered(&webdata::clean_label("echo")));
    }

    #[test]
    fn windows_of_absent_lapps_are_forgotten() {
        let dir = env::temp_dir().join(format!("laplace-windows-{}", process::id()));
        fs::remove_dir_all(&dir).ok();
        let path = state_path(&dir.join("config"));
        assert!(path.is_absolute() && path.ends_with("config/laplace.windows.json"));
        let is_known = |label: &str| ["laplace", "echo"].contains(&label);

        // No file yet: nothing to forget, and the directory is there for the plugin.
        assert_eq!(forget_absent(&path, is_known).unwrap(), 0);
        assert!(path.parent().unwrap().is_dir() && !path.exists());

        let window = |width: u32| serde_json::json!({ "width": width, "height": 600, "maximized": true });
        let saved = serde_json::json!({ "laplace": window(1200), "echo": window(900), "gone": window(700) });
        fs::write(&path, saved.to_string()).unwrap();
        assert_eq!(forget_absent(&path, is_known).unwrap(), 1);
        let left: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            left,
            serde_json::json!({ "laplace": window(1200), "echo": window(900) })
        );

        // Nothing to forget: the file is not written anew.
        let written = fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(forget_absent(&path, is_known).unwrap(), 0);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), written);

        // What is not the file of the windows is left as it is.
        fs::write(&path, "not json").unwrap();
        assert!(forget_absent(&path, is_known).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"not json");

        fs::remove_dir_all(&dir).ok();
    }
}

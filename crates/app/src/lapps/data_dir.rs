//! The data directory of a lapp as the user chooses it: what the choice is about, told before
//! anything changes, and the directory made ready for the change. The data is never moved.

use std::path::{Path, PathBuf};
use std::{fs, process};

use laplace_domain::lapp::name::LappName;
pub use laplace_settings::lapp::update::DataDirInfo;

use crate::lapps::install::{has_entries, resolved};
use crate::lapps::{LappError, LappResult, LappsManager};

impl LappsManager {
    /// Where the data directory `data_dir` of the lapp `name` is: absolute, or relative to the
    /// default one, which is none.
    fn data_dir_path(&self, name: &str, data_dir: Option<&Path>) -> PathBuf {
        let default = self.settings().data_root.join(name);
        match data_dir {
            Some(data_dir) if data_dir.is_absolute() => data_dir.to_owned(),
            Some(data_dir) => default.join(data_dir),
            None => default,
        }
    }

    /// What making `data_dir` the data directory of the lapp `name` is about — the default one, if
    /// none — for the launcher to ask the user. Nothing is changed or created.
    pub fn data_dir_info(&self, name: &str, data_dir: Option<PathBuf>, front_root: &Path) -> LappResult<DataDirInfo> {
        let entry = self.get_entry(name).ok_or_else(|| LappError::NotFound(name.into()))?;
        let lapp = entry.lapp();
        let name = lapp.name();

        let path = self.data_dir_path(name.as_str(), data_dir.as_deref());
        let refuse = |reason: &str| LappError::DataDir {
            name,
            path: path.clone(),
            reason: reason.into(),
        };
        if data_dir.as_ref().is_some_and(|dir| dir.as_os_str().is_empty()) {
            return Err(refuse("the path is empty"));
        }
        if path.exists() && !path.is_dir() {
            return Err(refuse("it is not a directory"));
        }

        let (current, last_run_version) = {
            let user_settings = lapp.user_settings_read();
            if user_settings.application.data_dir == data_dir {
                return Err(refuse("it is the data directory of the lapp already"));
            }
            (
                user_settings.data_dir(&self.settings().data_root, name),
                user_settings.state.last_run_version.clone(),
            )
        };

        // By where the paths lead, not by how they are written.
        let target = resolved(&path);
        let shares = |other: &Path| {
            let other = resolved(other);
            target.starts_with(&other) || other.starts_with(&target)
        };
        let settings = self.settings();
        let mut shared_with: Vec<PathBuf> = [settings.back_root.as_path(), settings.config_root.as_path(), front_root]
            .into_iter()
            .filter(|root| shares(root))
            .map(Path::to_owned)
            .collect();
        shared_with.extend(
            self.lapps()
                .into_iter()
                .filter(|other| other.name.as_str() != name.as_str() && shares(&other.data_dir))
                .map(|other| other.data_dir),
        );

        Ok(DataDirInfo {
            name: name.to_string(),
            data_dir,
            exists: path.is_dir(),
            has_data: has_entries(&path),
            is_external: !target.starts_with(resolved(&settings.data_root.join(name.as_str()))),
            path: target,
            current,
            shared_with,
            last_run_version,
        })
    }

    /// Makes the directory `data_dir` of the lapp `name` if it is not there, and checks that it can
    /// be written to: before the decisions name it.
    pub(crate) fn prepare_data_dir(&self, name: LappName, data_dir: &Path) -> LappResult<()> {
        let path = self.data_dir_path(name.as_str(), Some(data_dir));
        let refuse = |reason: String| LappError::DataDir {
            name,
            path: path.clone(),
            reason,
        };
        if data_dir.as_os_str().is_empty() {
            return Err(refuse("the path is empty".into()));
        }

        fs::create_dir_all(&path).map_err(|err| refuse(format!("it cannot be created: {err}")))?;
        let probe = path.join(format!(".laplace-{}.tmp", process::id()));
        fs::write(&probe, b"")
            .and_then(|()| fs::remove_file(&probe))
            .map_err(|err| refuse(format!("it cannot be written to: {err}")))
    }
}

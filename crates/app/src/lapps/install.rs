//! Installing a lapp from a `.lar` archive: as a new lapp under a free name, or over a lapp the
//! archive is a version of (`laplace_settings::lapp::install`).
//!
//! The directories of a lapp are replaced by renaming, the same way in both roots:
//! 1. the archive is unpacked into `.<name>.tmp`, which is renamed to `.<name>.new` when complete;
//! 2. `<name>` is renamed to `.<name>.prev` and `.<name>.new` to `<name>`.
//!
//! [`recover`] finishes or undoes at startup what a failure has left: with a `.tmp` nothing has
//! been switched yet, so the leftovers are removed; without one, every `.new` is switched. `.prev`,
//! the version before, stays until the next update of the lapp; the data is not rolled back.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use laplace_lar::{Lar, Limits, fingerprint, hex};
use laplace_settings::lapp::install::{ArchiveIdentity, InstallOptions, InstallSettings, install_options};
pub use laplace_settings::lapp::install::{InstallAction, LarInspection};
use laplace_settings::lapp::{self, LappInfo, LappManifestSettings, LappUserSettings};

use crate::lapps::{LappError, LappResult, LappsManager};

struct Checked {
    lar: Lar,
    manifest: LappManifestSettings,
    publisher: Option<String>,
    proposed_name: String,
    options: InstallOptions,
}

fn install_error(reason: impl Into<String>) -> LappError {
    LappError::Install(reason.into())
}

fn dir(root: &Path, name: &str, suffix: &str) -> PathBuf {
    root.join(format!(".{name}.{suffix}"))
}

impl LappsManager {
    fn check_lar(&self, content: &[u8], file_name: &str) -> LappResult<Checked> {
        let lar = Lar::read(std::io::Cursor::new(content), Limits::default())?;
        let publisher = lar.verify()?.map(|key| hex(key.as_bytes()));
        let manifest = std::str::from_utf8(lar.manifest())
            .map_err(|_| install_error("the manifest is not UTF-8"))
            .and_then(|content| {
                LappManifestSettings::parse("", content).map_err(|err| install_error(format!("the manifest: {err}")))
            })?;

        // The file name, else the last label of the id, else nothing: the user names the lapp.
        let by_file = laplace_lar::proposed_name(file_name, &manifest.application.version);
        let by_id = manifest.application.id.as_deref().and_then(|id| id.rsplit('.').next());
        let proposed_name = [Some(by_file), by_id]
            .into_iter()
            .flatten()
            .find(|name| lapp::is_valid_name(name) && !lapp::is_reserved(name))
            .unwrap_or_default()
            .to_owned();

        let lapps = self.lapps();
        let installed: Vec<_> = lapps.iter().map(LappInfo::installed).collect();
        let options = install_options(
            &ArchiveIdentity {
                id: manifest.application.id.as_deref(),
                publisher: publisher.as_deref(),
                version: &manifest.application.version,
                proposed_name: &proposed_name,
            },
            &installed,
        );

        Ok(Checked {
            lar,
            manifest,
            publisher,
            proposed_name,
            options,
        })
    }

    /// A free name by `proposed`: itself, or with `-2`, `-3`, …
    fn free_name(&self, proposed: &str) -> String {
        if proposed.is_empty() {
            return String::new();
        }

        let lapps = self.guard();
        let taken = lapps.names().collect::<Vec<_>>();
        (1..)
            .map(|n| {
                if n == 1 {
                    proposed.to_owned()
                } else {
                    format!("{proposed}-{n}")
                }
            })
            .find(|name| !taken.contains(&name.as_str()))
            .expect("a free name")
    }

    /// Reads and checks the archive `content` of the file `file_name`, and tells what can be done
    /// with it.
    pub fn inspect_lar(&self, content: &[u8], file_name: &str) -> LappResult<LarInspection> {
        let checked = self.check_lar(content, file_name)?;
        let application = &checked.manifest.application;
        Ok(LarInspection {
            id: application.id.clone(),
            version: application.version.clone(),
            title: application.title.clone(),
            publisher_name: application.publisher.clone(),
            publisher_fingerprint: checked.lar.verify()?.map(fingerprint),
            required: checked.manifest.required.clone(),
            new_name: self.free_name(&checked.proposed_name),
            digest: hex(&checked.lar.digest()),
            options: checked.options,
        })
    }

    /// Installs the archive `content` — the one inspected, by `digest` — as `action` says, into the
    /// lapp roots and `front_root`, and registers the lapp. The rules are checked anew.
    pub fn install_lar(
        &self,
        content: &[u8],
        file_name: &str,
        digest: &str,
        action: &InstallAction,
        front_root: &Path,
    ) -> LappResult<LappInfo> {
        let checked = self.check_lar(content, file_name)?;
        if hex(&checked.lar.digest()) != digest {
            return Err(install_error("the archive is not the one that was inspected"));
        }

        let lapps = self.guard();
        let (name, is_update) = match action {
            InstallAction::Update(name) => {
                let candidate = checked
                    .options
                    .candidates
                    .iter()
                    .find(|candidate| candidate.name == *name);
                match candidate {
                    Some(candidate) if candidate.can_update => (name, true),
                    Some(_) => return Err(install_error(format!("lapp '{name}' is of another publisher"))),
                    None => return Err(install_error(format!("the archive is not a version of lapp '{name}'"))),
                }
            },
            InstallAction::New(name) => {
                if !lapp::is_valid_name(name) || lapp::is_reserved(name) {
                    return Err(install_error(format!("'{name}' cannot name a lapp")));
                }
                if lapps.lapp(name).is_some() || self.settings().back_root.join(name).exists() {
                    return Err(install_error(format!("the name '{name}' is taken")));
                }
                (name, false)
            },
        };

        let back_root = self.settings().back_root.clone();
        let roots = [back_root.as_path(), front_root];
        let [back_tmp, front_tmp] = roots.map(|root| dir(root, name, "tmp"));
        for root in roots {
            for suffix in ["tmp", "new"] {
                remove_dir(&dir(root, name, suffix))?;
            }
        }
        checked.lar.unpack(&back_tmp, &front_tmp)?;
        for root in roots {
            fs::rename(dir(root, name, "tmp"), dir(root, name, "new"))?;
        }

        // The decisions of the user: kept by an update, initial for a new lapp — whatever a removed
        // lapp of the name has left.
        let config_path = self.settings().user_config_path(name);
        let mut user_settings = match lapps.lapp(name) {
            Some(lapp) if is_update => lapp.user_settings_read().clone(),
            _ => LappUserSettings::new(&checked.manifest),
        };
        user_settings.install = Some(InstallSettings {
            id: checked.manifest.application.id.clone(),
            publisher: checked.publisher.clone(),
            version: checked.manifest.application.version.clone(),
            digest: digest.to_owned(),
            installed_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_secs()),
        });

        // The backend stops before its files go: a running one would keep the old component.
        lapps.unregister(name);
        for root in roots {
            switch(root, name)?;
        }
        user_settings
            .save(&config_path)
            .map_err(|error| LappError::SaveUserSettings {
                path: config_path,
                error,
            })?;

        Ok(lapps.register(name)?.info(name))
    }
}

/// The back and front directories of the lapps installed from archives — those with `[install]` in
/// their user decisions in `config_root`. They belong to the user: the unpacking of the package
/// data leaves them alone, else a package update would roll such a lapp back to the packaged one.
pub fn installed_lapp_dirs(config_root: &Path, back_root: &Path, front_root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(config_root).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(name) = path
            .file_name()
            .and_then(|file_name| file_name.to_str()?.strip_suffix(".toml"))
        else {
            continue;
        };
        let is_installed = fs::read_to_string(&path)
            .ok()
            .and_then(|content| content.parse::<toml::Table>().ok())
            .is_some_and(|decisions| decisions.contains_key("install"));
        if is_installed {
            dirs.extend([back_root.join(name), front_root.join(name)]);
        }
    }
    dirs
}

fn remove_dir(path: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Puts `.<name>.new` of `root` in the place of `<name>`, which becomes `.<name>.prev`.
fn switch(root: &Path, name: &str) -> std::io::Result<()> {
    let (current, new, prev) = (root.join(name), dir(root, name, "new"), dir(root, name, "prev"));
    if !new.exists() {
        return Ok(());
    }
    if current.exists() {
        remove_dir(&prev)?;
        fs::rename(&current, &prev)?;
    }
    fs::rename(new, current)
}

/// Finishes or undoes the replacements a failure has left in `roots` (see the module): to be run
/// before the lapps are registered.
pub fn recover(roots: &[&Path]) {
    let mut names = Vec::new();
    for root in roots {
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name
                .to_str()
                .and_then(|file_name| file_name.strip_prefix('.'))
                .and_then(|rest| rest.strip_suffix(".tmp").or_else(|| rest.strip_suffix(".new")))
            else {
                continue;
            };
            if !names.iter().any(|known| known == name) {
                names.push(name.to_owned());
            }
        }
    }

    for name in names {
        let unpacking = roots.iter().any(|root| dir(root, &name, "tmp").exists());
        for root in roots {
            let result = if unpacking {
                remove_dir(&dir(root, &name, "tmp")).and_then(|()| remove_dir(&dir(root, &name, "new")))
            } else {
                switch(root, &name)
            };
            match result {
                Ok(()) if unpacking => log::warn!("The unfinished installation of lapp '{name}' is undone"),
                Ok(()) => log::warn!("The unfinished installation of lapp '{name}' is finished"),
                Err(err) => log::error!("Failed to recover the installation of lapp '{name}': {err}"),
            }
        }
    }
}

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

use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io, path};

use laplace_domain::lapp::name::LappName;
use laplace_domain::lapp::name::owned::LappNameOwned;
use laplace_lar::{Lar, Limits, fingerprint, hex};
use laplace_settings::lapp::install::{ArchiveIdentity, InstallOptions, InstallSettings, install_options};
pub use laplace_settings::lapp::install::{InstallAction, LarInspection, RemovalInfo, RemovedData};
use laplace_settings::lapp::{LappInfo, LappManifestSettings, LappUserSettings};

use crate::lapps::{LappError, LappResult, LappsManager};

struct Checked {
    lar: Lar,
    manifest: LappManifestSettings,
    publisher: Option<String>,
    proposed_name: Option<LappNameOwned>,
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
        let lar = Lar::read(io::Cursor::new(content), Limits::default())?;
        let publisher = lar.verify()?.map(|key| hex(key.as_bytes()));
        let manifest = str::from_utf8(lar.manifest())
            .map_err(|_| install_error("the manifest is not UTF-8"))
            .and_then(|content| {
                LappManifestSettings::parse(content).map_err(|err| install_error(format!("the manifest: {err}")))
            })?;

        // The file name, else the last label of the id, else nothing: the user names the lapp.
        let by_file = laplace_lar::proposed_name(file_name, &manifest.application.version);
        let by_id = manifest.application.id.as_deref().and_then(|id| id.rsplit('.').next());
        let proposed_name = [Some(by_file), by_id]
            .into_iter()
            .flatten()
            .find_map(|name| LappNameOwned::new(name).ok());

        let lapps = self.lapps();
        let installed: Vec<_> = lapps.iter().map(LappInfo::installed).collect();
        let options = install_options(
            &ArchiveIdentity {
                id: manifest.application.id.as_deref(),
                publisher: publisher.as_deref(),
                version: &manifest.application.version,
                proposed_name: proposed_name.as_ref(),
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
    fn free_name(&self, proposed: LappNameOwned) -> LappNameOwned {
        let taken = self.registred_lapp_names();
        let is_not_taken = |proposed: &LappNameOwned| !taken.iter().any(|name| name.as_str() == proposed.as_str());

        if is_not_taken(&proposed) {
            proposed
        } else {
            (1..)
                .map(|n| LappNameOwned::new(format!("{proposed}-{n}")).expect("Lapp name must be correct"))
                .find(is_not_taken)
                .expect("a free name")
        }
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
            new_name: checked.proposed_name.map(|proposed_name| self.free_name(proposed_name)),
            web_data_leftovers: self.web_data_leftovers(),
            digest: hex(&checked.lar.digest()),
            options: checked.options,
        })
    }

    /// Installs the archive `content` — the one inspected, by `digest` — as `action` says, into the
    /// lapp roots and `front_root`, and registers the lapp. The rules are checked anew. With
    /// `clean_web_data`, the first page of the window of a new lapp clears the data of its origin.
    pub async fn install_lar(
        &self,
        content: &[u8],
        file_name: &str,
        digest: &str,
        action: &InstallAction,
        clean_web_data: bool,
        front_root: &Path,
    ) -> LappResult<LappInfo> {
        let checked = self.check_lar(content, file_name)?;
        if hex(&checked.lar.digest()) != digest {
            return Err(install_error("the archive is not the one that was inspected"));
        }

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
                if LappName::validate(name).is_err() {
                    return Err(install_error(format!("'{name}' cannot name a lapp")));
                }
                if self.get_entry(name).is_some() || self.settings().back_root.join(name).exists() {
                    return Err(install_error(format!("the name '{name}' is taken")));
                }
                (name, false)
            },
        };

        // The backend of an updated lapp stops before anything changes on the disk, and stays
        // stopped until the new one is registered: a running one would keep the old component.
        let installed = self.get_entry(name).filter(|_| is_update);
        let _closing = match &installed {
            Some(lapp) => self.close(lapp).await?,
            None => None,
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
        let mut user_settings = match &installed {
            Some(lapp) => lapp.lapp().user_settings_read().clone(),
            _ => {
                // The window of a new lapp clears the data of its origin on its first page only if
                // the user has said so.
                let mut user_settings = LappUserSettings::new(&checked.manifest);
                user_settings.application.clean_web_data = clean_web_data;
                user_settings
            },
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

        let lapp_name = self
            .names()
            .get_or_insert(name)
            .map_err(|err| LappError::Install(err.to_string()))?;

        self.unregister(lapp_name).await;
        for root in roots {
            switch(root, lapp_name.as_str())?;
        }
        user_settings
            .save(&config_path)
            .map_err(|error| LappError::SaveUserSettings {
                path: config_path,
                error,
            })?;

        let info = self.info(self.register(lapp_name)?.as_ref());
        self.remember_web_data();
        Ok(info)
    }
}

/// Where `path` leads: resolved by the file system — symlinks and all — as far as the path exists,
/// and by its text from there on, where nothing can be a symlink. `canonicalize` alone would not do:
/// a data directory need not exist before the backend of its lapp has run.
pub(crate) fn resolved(path: &Path) -> PathBuf {
    let path = path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut resolved = PathBuf::new();
    let mut exists = true;

    for component in path.components() {
        match component {
            Component::CurDir => {},
            // What is resolved so far has no symlinks left in it, so its parent is the parent.
            Component::ParentDir => {
                resolved.pop();
            },
            component => {
                resolved.push(component);
                if exists {
                    match fs::canonicalize(&resolved) {
                        Ok(canonical) => resolved = canonical,
                        Err(_) => exists = false,
                    }
                }
            },
        }
    }
    resolved
}

pub(crate) fn has_entries(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some())
}

impl LappsManager {
    fn check_removable(name: &str) -> LappResult<()> {
        if LappName::validate(name).is_ok() {
            Ok(())
        } else {
            Err(LappError::Remove(format!("'{name}' is not a lapp that can be removed")))
        }
    }

    /// The directories and the file of the lapp `name` in the roots of its author and in the
    /// decisions of the user: what a removal removes whatever the data.
    fn lapp_paths(&self, name: &str, front_root: &Path) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for root in [self.settings().back_root.as_path(), front_root] {
            paths.push(root.join(name));
            paths.extend(["tmp", "new", "prev"].map(|suffix| dir(root, name, suffix)));
        }
        paths.push(self.settings().user_config_path(name));
        paths
    }

    /// What removing the lapp `name` is about: the lapp of the registry, or what a failed removal
    /// has left of one.
    pub fn removal_info(&self, name: &str, front_root: &Path) -> LappResult<RemovalInfo> {
        Self::check_removable(name)?;
        let default_data_dir = self.settings().data_root.join(name);
        let has_default_data = has_entries(&default_data_dir);

        let Some(lapp) = self.get_entry(name) else {
            return if self.lapp_paths(name, front_root).iter().any(|path| path.exists()) {
                Ok(RemovalInfo {
                    name: name.into(),
                    title: name.into(),
                    id: None,
                    default_data_dir,
                    has_default_data,
                    external_data_dir: None,
                    has_external_data: false,
                })
            } else {
                Err(LappError::NotFound(name.into()))
            };
        };

        let info = self.info(&lapp);
        // Outside of the default directory: absolute, or relative through `..` — by where the paths
        // lead, not by how they are written.
        let data_dir = resolved(&info.user_settings.data_dir(&self.settings().data_root, name));
        let external_data_dir = (!data_dir.starts_with(resolved(&default_data_dir))).then_some(data_dir);

        Ok(RemovalInfo {
            title: info.title().to_owned(),
            id: info.installed().id().map(Into::into),
            name: name.into(),
            default_data_dir,
            has_default_data,
            has_external_data: external_data_dir.as_deref().is_some_and(has_entries),
            external_data_dir,
        })
    }

    /// Removes the lapp `name`: its backend stops — nothing is removed until it has — then the lapp
    /// goes out of the registry, then its back and front directories with the leftovers of its installations, then
    /// the decisions of the user about it, so that the next lapp of the name inherits nothing.
    ///
    /// The data in its default data directory is removed only with `remove_data`; a data directory
    /// outside of the default one is never touched. A name that is not in the registry is removed
    /// too, if a failed removal has left something of it.
    pub async fn remove_lapp(&self, name: &str, remove_data: bool, front_root: &Path) -> LappResult<RemovedData> {
        let info = self.removal_info(name, front_root)?;
        if let Some(lapp_entry) = self.get_entry(name) {
            let lapp_name = lapp_entry.lapp.name;
            let _closing = self.close(&lapp_entry).await?;
            self.unregister(lapp_name).await;
        }

        for path in self.lapp_paths(name, front_root) {
            let removed = if path.is_dir() {
                remove_dir(&path)
            } else {
                fs::remove_file(&path)
            };

            if let Err(err) = removed
                && err.kind() != io::ErrorKind::NotFound
            {
                return Err(LappError::Remove(format!("'{}' is left: {err}", path.display())));
            }
        }

        let data_dir = info.default_data_dir;
        let data_error = |err| LappError::Remove(format!("the data in '{}' is left: {err}", data_dir.display()));

        Ok(match (info.has_default_data, remove_data) {
            (true, true) => {
                remove_dir(&data_dir).map_err(data_error)?;
                RemovedData::Removed
            },
            (true, false) => RemovedData::Kept(data_dir),
            // An empty directory is not data.
            (false, _) => {
                if data_dir.is_dir() {
                    fs::remove_dir(&data_dir).map_err(data_error)?;
                }
                RemovedData::None
            },
        })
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

fn remove_dir(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Puts `.<name>.new` of `root` in the place of `<name>`, which becomes `.<name>.prev`.
fn switch(root: &Path, name: &str) -> io::Result<()> {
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

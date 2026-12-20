//! The identity of a lapp — what application it is, whatever it is named on this device — and what
//! an archive may do to the lapps installed: update one of them or be installed as a new one.
//!
//! The identity is the `application.id` of the manifest and the publisher: the public key the
//! signature of the archive is verified with, never anything the manifest says. Without an id, a
//! lapp is told by its local name.

use std::path::PathBuf;

use laplace_domain::lapp::name::owned::LappNameOwned;
use laplace_domain::lapp::name::{LappName, LappNameError};
use serde::{Deserialize, Serialize};
use strum::IntoStaticStr;

use crate::lapp::LappSettings;

/// Whether `id` is an application id: reverse domain notation, `org.laplace.todo` — at least two
/// labels of `a-z`, `0-9` and `-`, not at the ends of a label, at most 255 characters.
pub fn is_valid_id(id: &str) -> bool {
    id.len() <= 255
        && id.split('.').count() >= 2
        && id
            .split('.')
            .all(|chunk| matches!(LappName::validate(chunk), Ok(_) | Err(LappNameError::ReservedName(_))))
}

/// What a lapp was installed from, in the user decisions (`[install]`): the truth about the lapp
/// installed, since its manifest on the disk can be edited. A lapp deployed by a build or unpacked
/// from the package has none, and is taken as unsigned.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct InstallSettings {
    /// The id of the manifest of the archive, if it had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The hex of the public key the signature of the archive was verified with; none if it was
    /// not signed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// The version of the archive. `application.version` of the user decisions is another thing:
    /// the version the lapp last ran with, for the data migration.
    pub version: String,
    /// The hex of the digest of the archive, which does not depend on its compression.
    pub digest: String,
    /// Seconds of the Unix time.
    pub installed_at: u64,
}

/// An archive to install, as far as its identity goes.
#[derive(Debug, Clone, Copy)]
pub struct ArchiveIdentity<'a> {
    pub id: Option<&'a str>,
    /// The hex of the public key its signature is verified with.
    pub publisher: Option<&'a str>,
    pub version: &'a str,
    /// The local name the archive proposes.
    pub proposed_name: Option<&'a LappNameOwned>,
}

/// A lapp on this device, as far as its identity goes.
#[derive(Debug, Clone, Copy)]
pub struct InstalledLapp<'a> {
    pub name: &'a str,
    pub install: Option<&'a InstallSettings>,
    /// The id and the version of its manifest on the disk: what is known without `install`.
    pub manifest_id: Option<&'a str>,
    pub manifest_version: &'a str,
}

impl<'a> InstalledLapp<'a> {
    pub fn id(&self) -> Option<&'a str> {
        match self.install {
            Some(install) => install.id.as_deref(),
            None => self.manifest_id,
        }
    }

    pub fn publisher(&self) -> Option<&'a str> {
        self.install?.publisher.as_deref()
    }

    pub fn version(&self) -> &'a str {
        self.install.map_or(self.manifest_version, |install| &install.version)
    }

    /// Whether the manifest on the disk names another application than the one installed.
    pub fn is_id_changed(&self) -> bool {
        self.install
            .is_some_and(|install| install.id.as_deref() != self.manifest_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, IntoStaticStr)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum InstallWarning {
    /// Both are unsigned: anyone can replace an unsigned lapp.
    Unsigned,
    /// The lapp has no installation record: the publisher of the installed version is unknown.
    UnknownPublisher,
    /// The archive is older than the lapp: its data may be in a newer format already.
    Downgrade,
    /// The same version: a reinstallation.
    SameVersion,
    /// A version is not a semantic one, so they are not compared.
    VersionsNotComparable,
    /// For a new lapp: an installed lapp of the same id is of another publisher, so this is
    /// another application with that id.
    PublisherConflict,
}

/// A lapp the archive is a version of, by its id or, without ids, by its name.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct UpdateCandidate {
    pub name: String,
    /// Whether the archive may update it: not if the publishers differ, or only one is signed.
    pub can_update: bool,
    pub warnings: Vec<InstallWarning>,
}

/// What can be done with an archive: update one of `candidates` — the user chooses which — or,
/// always, install it as a new lapp under a free name.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct InstallOptions {
    pub candidates: Vec<UpdateCandidate>,
    pub new_lapp_warnings: Vec<InstallWarning>,
    /// Whether the name the archive proposes is free for a new lapp.
    pub is_proposed_name_free: bool,
}

/// What an archive is and what can be done with it, for the user to decide.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LarInspection {
    pub id: Option<String>,
    pub version: String,
    pub title: String,
    /// The name the manifest gives its publisher: it proves nothing.
    pub publisher_name: Option<String>,
    /// The fingerprint of the key the signature is verified with; none if the archive is unsigned.
    pub publisher_fingerprint: Option<String>,
    pub required: LappSettings,
    pub options: InstallOptions,
    /// A free name for a new lapp, by the name the archive proposes; None if it proposes none.
    pub new_name: Option<LappNameOwned>,
    /// The names of the lapps that are gone but whose windows may have left data at their origins:
    /// a new lapp of such a name would get it, unless it is cleaned first.
    #[serde(default)]
    pub web_data_leftovers: Vec<String>,
    /// The digest of the archive.
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallAction {
    /// Update the lapp of this name.
    Update(String),
    /// Install a new lapp under this name.
    New(String),
}

/// What removing a lapp is about, for the user to confirm: the lapp and its data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovalInfo {
    pub name: String,
    pub title: String,
    pub id: Option<String>,
    /// The default data directory of the lapp, `<data_root>/<name>/`: removed only if the user
    /// says so.
    pub default_data_dir: PathBuf,
    /// Whether there is anything in it.
    pub has_default_data: bool,
    /// The data directory of the lapp, if the user has put it outside of the default one: it is
    /// never removed.
    pub external_data_dir: Option<PathBuf>,
    pub has_external_data: bool,
}

/// What has become of the data in the default data directory of a removed lapp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovedData {
    /// There was none.
    None,
    /// It is kept there.
    Kept(PathBuf),
    Removed,
}

/// What has become of a removed lapp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    pub data: RemovedData,
    /// Whether what the window of the lapp kept at its origin was to be cleaned, and was.
    pub web_data: WebDataCleaning,
}

/// What has become of the data the window of a lapp kept at its origin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebDataCleaning {
    /// The user has not asked for it: the data stays, and the name is listed as a leftover.
    Skipped,
    Cleaned,
    /// It was asked for and has failed: the data stays, and the name is listed as a leftover.
    Failed(String),
}

pub fn install_options(archive: &ArchiveIdentity, installed: &[InstalledLapp]) -> InstallOptions {
    let candidates: Vec<_> = installed
        .iter()
        .filter(|lapp| match (archive.id, lapp.id()) {
            (Some(id), Some(lapp_id)) => id == lapp_id,
            (None, None) => lapp.name == archive.proposed_name.map(|name| name.as_str()).unwrap_or(""),
            _ => false,
        })
        .map(|lapp| {
            let can_update = archive.publisher == lapp.publisher();
            let mut warnings = Vec::new();
            if can_update {
                if lapp.install.is_none() {
                    warnings.push(InstallWarning::UnknownPublisher);
                }
                if archive.publisher.is_none() {
                    warnings.push(InstallWarning::Unsigned);
                }
                warnings.extend(version_warning(archive.version, lapp.version()));
            }
            UpdateCandidate {
                name: lapp.name.into(),
                can_update,
                warnings,
            }
        })
        .collect();

    let new_lapp_warnings = candidates
        .iter()
        .any(|candidate| !candidate.can_update)
        .then_some(InstallWarning::PublisherConflict)
        .into_iter()
        .collect();

    InstallOptions {
        candidates,
        new_lapp_warnings,
        is_proposed_name_free: !installed
            .iter()
            .any(|lapp| lapp.name == archive.proposed_name.map(|name| name.as_str()).unwrap_or("")),
    }
}

fn version_warning(new: &str, installed: &str) -> Option<InstallWarning> {
    use std::cmp::Ordering;

    match (semver::Version::parse(new), semver::Version::parse(installed)) {
        (Ok(new), Ok(installed)) => match new.cmp(&installed) {
            Ordering::Less => Some(InstallWarning::Downgrade),
            Ordering::Equal => Some(InstallWarning::SameVersion),
            Ordering::Greater => None,
        },
        _ => Some(InstallWarning::VersionsNotComparable),
    }
}

#[cfg(test)]
mod tests {
    use super::InstallWarning::*;
    use super::*;

    const ID: &str = "org.laplace.todo";

    fn install(id: Option<&str>, publisher: Option<&str>, version: &str) -> InstallSettings {
        InstallSettings {
            id: id.map(Into::into),
            publisher: publisher.map(Into::into),
            version: version.into(),
            digest: "00".into(),
            installed_at: 1,
        }
    }

    fn lapp<'a>(
        name: &'a str,
        install: Option<&'a InstallSettings>,
        manifest_id: Option<&'a str>,
    ) -> InstalledLapp<'a> {
        InstalledLapp {
            name,
            install,
            manifest_id,
            manifest_version: "0.1.0",
        }
    }

    fn candidate(name: &str, can_update: bool, warnings: &[InstallWarning]) -> UpdateCandidate {
        UpdateCandidate {
            name: name.into(),
            can_update,
            warnings: warnings.to_vec(),
        }
    }

    #[test]
    fn application_ids() {
        for valid in ["org.laplace.todo", "aa.bb", "com.my-site.app2"] {
            assert!(is_valid_id(valid), "{valid}");
        }
        let long = format!("aa.{}", "b".repeat(254));
        for invalid in [
            "",
            "todo",
            "a.b",
            "org..todo",
            ".org.todo",
            "Org.Todo",
            "org.-todo",
            "org.to_do",
            &long,
        ] {
            assert!(!is_valid_id(invalid), "{invalid}");
        }
    }

    #[test]
    fn new_lapp_when_nothing_matches() {
        let other = install(Some("org.laplace.notes"), None, "0.1.0");
        let options = install_options(
            &ArchiveIdentity {
                id: Some(ID),
                publisher: Some("k1"),
                version: "0.1.0",
                proposed_name: Some(&LappNameOwned::new("todo").unwrap()),
            },
            &[lapp("notes", Some(&other), None)],
        );
        assert_eq!(options, InstallOptions {
            candidates: vec![],
            new_lapp_warnings: vec![],
            is_proposed_name_free: true,
        });
    }

    #[test]
    fn same_publisher_updates() {
        let installed = install(Some(ID), Some("k1"), "0.1.0");
        let lapps = [lapp("todo", Some(&installed), Some(ID))];

        let mut archive = ArchiveIdentity {
            id: Some(ID),
            publisher: Some("k1"),
            version: "0.2.0",
            proposed_name: Some(&LappNameOwned::new("todo").unwrap()),
        };
        let options = install_options(&archive, &lapps);
        assert_eq!(options.candidates, [candidate("todo", true, &[])]);
        // A new lapp is always possible, under another name here.
        assert!(options.new_lapp_warnings.is_empty() && !options.is_proposed_name_free);

        archive.version = "0.0.9";
        let older = install_options(&archive, &lapps);
        assert_eq!(older.candidates, [candidate("todo", true, &[Downgrade])]);

        archive.version = "0.1.0";
        let same = install_options(&archive, &lapps);
        assert_eq!(same.candidates, [candidate("todo", true, &[SameVersion])]);

        archive.version = "next";
        let odd = install_options(&archive, &lapps);
        assert_eq!(odd.candidates, [candidate("todo", true, &[VersionsNotComparable])]);
    }

    #[test]
    fn unsigned_updates_unsigned_with_a_warning() {
        let installed = install(Some(ID), None, "0.1.0");
        let archive = ArchiveIdentity {
            id: Some(ID),
            publisher: None,
            version: "0.2.0",
            proposed_name: Some(&LappNameOwned::new("todo").unwrap()),
        };
        let options = install_options(&archive, &[lapp("todo", Some(&installed), Some(ID))]);
        assert_eq!(options.candidates, [candidate("todo", true, &[Unsigned])]);

        // No installation record: deployed by a build, with the id of its manifest.
        let options = install_options(&archive, &[lapp("todo", None, Some(ID))]);
        assert_eq!(options.candidates, [candidate("todo", true, &[
            UnknownPublisher,
            Unsigned
        ])]);
    }

    #[test]
    fn another_publisher_does_not_update() {
        let signed = install(Some(ID), Some("k1"), "0.1.0");
        let unsigned = install(Some(ID), None, "0.1.0");

        for (archive_publisher, installed) in [(Some("k2"), &signed), (None, &signed), (Some("k1"), &unsigned)] {
            let archive = ArchiveIdentity {
                id: Some(ID),
                publisher: archive_publisher,
                version: "0.2.0",
                proposed_name: Some(&LappNameOwned::new("todo").unwrap()),
            };
            let options = install_options(&archive, &[lapp("todo", Some(installed), None)]);
            assert_eq!(options.candidates, [candidate("todo", false, &[])]);
            assert_eq!(options.new_lapp_warnings, [PublisherConflict]);
        }

        // A signed archive does not update a lapp without a record either.
        let archive = ArchiveIdentity {
            id: Some(ID),
            publisher: Some("k1"),
            version: "0.2.0",
            proposed_name: Some(&LappNameOwned::new("todo").unwrap()),
        };
        let options = install_options(&archive, &[lapp("todo", None, Some(ID))]);
        assert_eq!(options.candidates, [candidate("todo", false, &[])]);
    }

    #[test]
    fn several_instances_are_all_candidates() {
        let (first, second, foreign) = (
            install(Some(ID), Some("k1"), "0.1.0"),
            install(Some(ID), Some("k1"), "0.3.0"),
            install(Some(ID), Some("k2"), "0.1.0"),
        );

        let lapps = [
            lapp("todo", Some(&first), None),
            lapp("todo-next", Some(&second), None),
            lapp("todo-fork", Some(&foreign), None),
        ];

        let archive = ArchiveIdentity {
            id: Some(ID),
            publisher: Some("k1"),
            version: "0.2.0",
            proposed_name: Some(&LappNameOwned::new("todo").unwrap()),
        };
        let options = install_options(&archive, &lapps);

        assert_eq!(options.candidates, [
            candidate("todo", true, &[]),
            candidate("todo-next", true, &[Downgrade]),
            candidate("todo-fork", false, &[]),
        ]);
        assert_eq!(options.new_lapp_warnings, [PublisherConflict]);
    }

    #[test]
    fn without_ids_lapps_are_told_by_name() {
        let named = install(None, None, "0.1.0");
        let with_id = install(Some(ID), None, "0.1.0");

        let mut archive = ArchiveIdentity {
            id: None,
            publisher: None,
            version: "0.2.0",
            proposed_name: Some(&LappNameOwned::new("todo").unwrap()),
        };
        let options = install_options(&archive, &[
            lapp("todo", Some(&named), None),
            lapp("other", Some(&named), None),
        ]);
        assert_eq!(options.candidates, [candidate("todo", true, &[Unsigned])]);

        // An archive without an id is not a version of a lapp with one, nor the other way round.
        let options = install_options(&archive, &[lapp("todo", Some(&with_id), None)]);
        assert!(options.candidates.is_empty() && !options.is_proposed_name_free);

        archive.id = Some(ID);
        let options = install_options(&archive, &[lapp("todo", Some(&named), None)]);
        assert!(options.candidates.is_empty());
    }

    #[test]
    fn record_is_the_truth_about_the_installed_lapp() {
        let installed = install(Some(ID), None, "0.1.0");
        assert!(!lapp("todo", Some(&installed), Some(ID)).is_id_changed());
        assert!(lapp("todo", Some(&installed), Some("org.other.app")).is_id_changed());
        assert!(!lapp("todo", None, Some(ID)).is_id_changed());
        assert_eq!(lapp("todo", Some(&installed), Some("org.other.app")).id(), Some(ID));
    }
}

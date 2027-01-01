use std::path::Path;
use std::{fs, io};

use thiserror::Error;

use crate::lapp::update::UpdateQuery;
use crate::lapp::{self, LappManifestSettings, LappUserSettings};

#[derive(Debug, Error)]
pub enum LappSettingsError {
    #[error("Settings file operation error: {0}")]
    Io(#[from] io::Error),

    #[error("Settings deserialization error: {0}")]
    Deserialize(#[from] toml::de::Error),

    #[error("Settings serialization error: {0}")]
    Serialize(#[from] toml::ser::Error),

    #[error("Invalid settings: {0}")]
    Invalid(String),

    #[error("The change is refused: {0}")]
    Refused(String),
}

pub type LappSettingsResult<T> = Result<T, LappSettingsError>;

impl LappManifestSettings {
    /// Reads the manifest of the lapp; the host never writes it.
    pub fn load(path: impl AsRef<Path>) -> LappSettingsResult<Self> {
        Self::parse(&fs::read_to_string(path)?)
    }

    /// The manifest of the lapp from its text, checked: of a file or of an archive.
    pub fn parse(content: &str) -> LappSettingsResult<Self> {
        let settings: Self = toml::from_str(content)?;
        settings
            .required
            .validate_required()
            .map_err(LappSettingsError::Invalid)?;

        if let Some(id) = &settings.application.id
            && !lapp::install::is_valid_id(id)
        {
            return Err(LappSettingsError::Invalid(format!(
                "the application id '{id}' is not a reverse domain name"
            )));
        }

        Ok(settings)
    }
}

impl LappUserSettings {
    /// Reads the user decisions about the lapp of `manifest`, or makes the initial ones if there
    /// is no file yet.
    pub fn load(path: impl AsRef<Path>, manifest: &LappManifestSettings) -> LappSettingsResult<Self> {
        match fs::read_to_string(path) {
            Ok(content) => {
                let settings: Self = toml::from_str(&content)?;
                settings.allowed.validate().map_err(LappSettingsError::Invalid)?;
                Ok(settings)
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::new(manifest)),
            Err(err) => Err(err.into()),
        }
    }

    /// Writes the settings atomically: to a temporary file next to `path`, then renames it.
    pub fn save(&self, path: impl AsRef<Path>) -> LappSettingsResult<()> {
        let path = path.as_ref();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }

        let file_name = path.file_name().unwrap_or_default().to_string_lossy();
        let tmp_path = path.with_file_name(format!(".{file_name}.tmp"));
        fs::write(&tmp_path, toml::to_string(self)?)?;
        fs::rename(&tmp_path, path).inspect_err(|_| {
            fs::remove_file(&tmp_path).ok();
        })?;

        Ok(())
    }

    /// Applies `query` and saves the settings if it has changed anything. A change that cannot be
    /// made is refused, and nothing is changed or saved.
    pub fn update(
        &mut self,
        query: UpdateQuery,
        manifest: &LappManifestSettings,
        path: impl AsRef<Path>,
    ) -> LappSettingsResult<UpdateQuery> {
        let updated = self.apply(query, manifest).map_err(LappSettingsError::Refused)?;
        if updated.is_applied() {
            self.save(path)?;
        }
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::lapp::HttpHosts;
    use crate::lapp::access::{BackPermission, FrontPermission};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("laplace-settings-{}-{name}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        dir
    }

    const MANIFEST: &str = r#"
        [application]
        version = "1.2.0"
        title = "Notes"
        description = "Notes in markdown"
        tags = ["notes"]

        [required.permissions]
        front = ["invoke_back"]
        back = ["file_read", "file_write"]

        [required.network.http.front]
        hosts = ["cdn.example.org"]

        [required.network.http.back]
        hosts = "all"
        methods = ["get"]
        timeout_ms = 500
    "#;

    fn write_manifest(dir: &Path) -> PathBuf {
        let path = dir.join("manifest.toml");
        fs::create_dir_all(dir).unwrap();
        fs::write(&path, MANIFEST).unwrap();
        path
    }

    #[test]
    fn load_manifest() {
        let dir = temp_dir("manifest");
        let manifest = LappManifestSettings::load(write_manifest(&dir)).unwrap();

        assert_eq!(manifest.application.version, "1.2.0");
        assert_eq!(manifest.title(), "Notes");
        assert_eq!(manifest.required.permissions.front, [FrontPermission::InvokeBack]);
        assert_eq!(manifest.required.permissions.back, [
            BackPermission::FileRead,
            BackPermission::FileWrite
        ]);
        let http = manifest.required.network.http;
        assert_eq!(http.front.hosts, HttpHosts::List(vec!["cdn.example.org".into()]));
        assert_eq!(http.back.hosts, HttpHosts::All);
        assert_eq!(http.back.timeout_ms, 500);

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_echo_manifest() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/echo/manifest.toml");
        let manifest = LappManifestSettings::load(path).unwrap();

        assert_eq!(manifest.title(), "Echo");
        assert_eq!(manifest.required.permissions.front, [
            FrontPermission::InvokeBack,
            FrontPermission::OpenLinks
        ]);
    }

    #[test]
    fn load_missing_manifest_fails() {
        let dir = temp_dir("missing-manifest");

        assert!(matches!(
            LappManifestSettings::load(dir.join("manifest.toml")),
            Err(LappSettingsError::Io(_))
        ));
    }

    #[test]
    fn user_settings_round_trip() {
        let dir = temp_dir("user");
        let config_dir = dir.join("config");
        let manifest = LappManifestSettings::load(write_manifest(&dir)).unwrap();
        let config_path = config_dir.join("notes.toml");

        let mut user = LappUserSettings::load(&config_path, &manifest).unwrap();
        assert!(user.enabled());
        assert!(!user.autoload());
        assert_eq!(user.title(), "");
        assert_eq!(user.allowed.permissions.front, [FrontPermission::InvokeBack]);
        assert!(!config_path.exists(), "loading must not create the file");

        user.application.data_dir = Some("/home/user/Notes".into());
        // What the manifest does not ask for is refused, and nothing is written.
        let refused = user.update(
            UpdateQuery::new("notes")
                .autoload(true)
                .allow_permission(BackPermission::Database),
            &manifest,
            &config_path,
        );
        assert!(matches!(refused, Err(LappSettingsError::Refused(_))), "{refused:?}");
        assert!(!user.autoload() && !config_path.exists());

        let updated = user
            .update(UpdateQuery::new("notes").autoload(true), &manifest, &config_path)
            .unwrap();
        assert_eq!(updated, UpdateQuery::new("notes").autoload(true));
        assert!(config_path.exists());
        // Nothing but what is decided is written: no methods of the manifest, no title of it.
        let content = fs::read_to_string(&config_path).unwrap();
        assert!(!content.contains("methods") && !content.contains("title"), "{content}");
        assert!(!config_dir.join(".notes.toml.tmp").exists());

        let loaded = LappUserSettings::load(&config_path, &manifest).unwrap();
        assert!(loaded.autoload());
        assert_eq!(loaded.allowed.permissions.front, [FrontPermission::InvokeBack]);
        assert_eq!(
            loaded.application.data_dir.as_deref(),
            Some(Path::new("/home/user/Notes"))
        );

        let mut loaded = loaded;
        let updated = loaded
            .update(
                UpdateQuery::new("notes").allow_permission(BackPermission::FileRead),
                &manifest,
                &config_path,
            )
            .unwrap();
        assert_eq!(
            updated,
            UpdateQuery::new("notes").allow_permission(BackPermission::FileRead)
        );
        let loaded = LappUserSettings::load(&config_path, &manifest).unwrap();
        assert_eq!(loaded.allowed.permissions.back, [BackPermission::FileRead]);

        fs::remove_dir_all(dir).unwrap();
    }

    /// Whatever is applied is saved as a file that is read back as the same decisions.
    #[test]
    fn applied_decisions_are_read_back() {
        use crate::lapp::update::RequestDirection::{Incoming, Outgoing};
        use crate::lapp::{HttpHostEntry, HttpMethod, HttpMethods, LappRequestRule, LappSide};

        let dir = temp_dir("read-back");
        let manifest = LappManifestSettings::parse(
            r#"
            [application]
            title = "Caller"

            [required.permissions]
            front = ["lapps_outgoing"]
            back = ["http"]

            [required.network.http.back]
            hosts = [{ network = "lan", ports = [80, 8080] }]

            [[required.lapp_requests]]
            lapp_name = "todo"
            outgoing = [{ methods = ["get"], request = "/api/*" }]
            "#,
        )
        .unwrap();
        let config_path = dir.join("caller.toml");
        let rule = |request: &str| LappRequestRule {
            methods: HttpMethods::List(vec![HttpMethod::Get]),
            request: request.into(),
        };
        let subnet: HttpHostEntry =
            toml::from_str::<toml::Table>(r#"entry = { network = "192.168.1.0/24", ports = [80], methods = ["get"] }"#)
                .unwrap()["entry"]
                .clone()
                .try_into()
                .unwrap();

        let mut user = LappUserSettings::load(&config_path, &manifest).unwrap();
        for query in [
            UpdateQuery::new("caller").title("Mine").tags(Some(vec![])),
            UpdateQuery::new("caller").data_dir(Some("../shared".into())),
            UpdateQuery::new("caller").allow_http_host(LappSide::Back, Some(subnet)),
            UpdateQuery::new("caller").allow_lapp_request(Incoming, "todo", rule("/hook")),
            UpdateQuery::new("caller").lapp_request_target("todo", Some("todo-2".into())),
            UpdateQuery::new("caller").allow_lapp_request(Outgoing, "todo", rule("/api/*")),
        ] {
            let updated = user.update(query.clone(), &manifest, &config_path).unwrap();
            assert_eq!(updated, query);

            let read = LappUserSettings::load(&config_path, &manifest).unwrap();
            assert_eq!(toml::to_string(&read).unwrap(), toml::to_string(&user).unwrap());
        }

        let content = fs::read_to_string(&config_path).unwrap();
        assert!(
            content.contains("target = \"todo-2\"") && content.contains("192.168.1.0/24"),
            "{content}"
        );
        assert!(!content.contains("methods = \"all\""), "{content}");
        fs::remove_dir_all(dir).unwrap();
    }

    /// The files written before had the default methods of the backend in them.
    #[test]
    fn older_file_with_the_default_methods_is_read() {
        let user: LappUserSettings = toml::from_str("[allowed.network.http.back]\nmethods = \"all\"\n").unwrap();
        assert!(user.allowed.network.http.back.is_empty());
        assert!(!toml::to_string(&user).unwrap().contains("network"));
    }

    #[test]
    fn update_without_changes_does_not_write() {
        let dir = temp_dir("no-write");
        let manifest = LappManifestSettings::load(write_manifest(&dir)).unwrap();
        let config_path = dir.join("config").join("notes.toml");

        let mut user = LappUserSettings::load(&config_path, &manifest).unwrap();
        let updated = user
            .update(UpdateQuery::new("notes").enabled(true), &manifest, &config_path)
            .unwrap();
        assert!(!updated.is_applied());
        assert!(!config_path.exists());

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broken_user_settings_fail() {
        let dir = temp_dir("broken");
        let manifest = LappManifestSettings::load(write_manifest(&dir)).unwrap();
        let config_path = dir.join("notes.toml");

        fs::write(&config_path, "enabled = ").unwrap();

        assert!(matches!(
            LappUserSettings::load(&config_path, &manifest),
            Err(LappSettingsError::Deserialize(_))
        ));

        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn older_user_settings_are_read_and_saved_in_the_new_format() {
        let dir = temp_dir("older");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.toml");
        let manifest = LappManifestSettings::default();

        fs::write(
            &path,
            r#"
            [application]
            id = "org.laplace.notes"
            publisher = "Laplace Team"
            version = "0.1.0"
            title = "My notes"
            tags = ["mine"]
            autoload = true
            "#,
        )
        .unwrap();
        let user = LappUserSettings::load(&path, &manifest).unwrap();
        // The version of the older `[application]` is not carried over.
        assert_eq!(user.state.last_run_version, None);
        user.save(&path).unwrap();

        let content = fs::read_to_string(&path).unwrap();
        let table: toml::Table = toml::from_str(&content).unwrap();
        let application = table["application"].as_table().unwrap();
        for key in ["id", "publisher", "version"] {
            assert!(!application.contains_key(key), "{content}");
        }
        assert!(!table.contains_key("state"), "{content}");

        let read = LappUserSettings::load(&path, &manifest).unwrap();
        assert_eq!(read.state, user.state);
        assert_eq!(read.title(), "My notes");
        assert_eq!(read.application.tags, Some(vec!["mine".into()]));
        assert!(read.autoload());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn last_run_version_is_of_the_state_first() {
        let dir = temp_dir("last-run-version");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notes.toml");

        for (content, version) in [
            ("", None),
            ("[application]\nversion = \"\"\n", None),
            ("[state]\nlast_run_version = \"\"\n", None),
            (
                "[application]\nversion = \"0.1.0\"\n[state]\nlast_run_version = \"0.2.0\"\n",
                Some("0.2.0"),
            ),
        ] {
            fs::write(&path, content).unwrap();
            let user = LappUserSettings::load(&path, &LappManifestSettings::default()).unwrap();
            assert_eq!(user.state.last_run_version.as_deref(), version, "{content}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn user_metadata_is_set_unset_or_empty() {
        let read = |content: &str| toml::from_str::<LappUserSettings>(content).unwrap().application;

        let set = read("[application]\ntitle = \"T\"\ndescription = \"D\"\ntags = [\"a\"]\n");
        assert_eq!(
            (set.title.as_deref(), set.description.as_deref()),
            (Some("T"), Some("D"))
        );
        assert_eq!(set.tags, Some(vec!["a".into()]));

        let unset = read("");
        assert_eq!((unset.title, unset.description, unset.tags), (None, None, None));

        // No tags is a decision, an empty string is not.
        let empty = read("[application]\ntitle = \"\"\ndescription = \"\"\ntags = []\n");
        assert_eq!((&empty.title, &empty.description), (&None, &None));
        assert_eq!(empty.tags, Some(Vec::new()));
        assert!(toml::to_string(&empty).unwrap().contains("tags = []"));
    }

    #[test]
    fn manifest_id_is_optional_and_checked() {
        let dir = temp_dir("manifest-id");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("manifest.toml");

        fs::write(&path, "[application]\ntitle = \"T\"\n").unwrap();
        assert_eq!(LappManifestSettings::load(&path).unwrap().application.id, None);

        fs::write(
            &path,
            "[application]\nid = \"org.laplace.todo\"\npublisher = \"Laplace Team\"\n",
        )
        .unwrap();
        let manifest = LappManifestSettings::load(&path).unwrap();
        assert_eq!(manifest.application.id.as_deref(), Some("org.laplace.todo"));
        assert_eq!(manifest.application.publisher.as_deref(), Some("Laplace Team"));

        fs::write(&path, "[application]\nid = \"todo\"\n").unwrap();
        assert!(matches!(
            LappManifestSettings::load(&path),
            Err(LappSettingsError::Invalid(_))
        ));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn install_record_is_kept_apart_from_the_last_run_version() {
        use crate::lapp::install::InstallSettings;

        let dir = temp_dir("install");
        let path = dir.join("todo.toml");
        let manifest = LappManifestSettings::default();

        let mut user = LappUserSettings::new(&manifest);
        user.state.last_run_version = Some("0.1.0".into());
        user.install = Some(InstallSettings {
            id: Some("org.laplace.todo".into()),
            publisher: None,
            version: "0.2.0".into(),
            digest: "ab".into(),
            installed_at: 1765000000,
        });
        user.save(&path).unwrap();

        let read = LappUserSettings::load(&path, &manifest).unwrap();
        assert_eq!(read.install, user.install);
        // The version the lapp last ran with is not the installed one: `init` migrates by it.
        assert_eq!(read.state.last_run_version.as_deref(), Some("0.1.0"));
        let content = fs::read_to_string(&path).unwrap();
        assert!(
            content.contains("[install]") && !content.contains("publisher"),
            "{content}"
        );

        // Without a record there is no section.
        user.install = None;
        user.save(&path).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("[install]"));
        fs::remove_dir_all(dir).unwrap();
    }
}

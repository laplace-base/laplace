use std::collections::HashSet;
#[cfg(feature = "io")]
use std::path::Path;
use std::path::PathBuf;

#[cfg(feature = "io")]
pub use config::ConfigError;
#[cfg(feature = "io")]
use config::{Config, Environment, File};
use serde::{Deserialize, Serialize};

use crate::lapp::MANIFEST_FILE_NAME;

#[derive(Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct PlatformSettings {
    pub lang: String,
    #[serde(default = "default_frontend_assets_root")]
    pub frontend_assets_root: PathBuf,
    pub mobile: MobileSettings,
}

impl Default for PlatformSettings {
    fn default() -> Self {
        Self {
            lang: "en".into(),
            frontend_assets_root: default_frontend_assets_root(),
            mobile: MobileSettings::default(),
        }
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct MobileSettings {
    /// Whether the first start of a newly installed or updated package replaces the files of the
    /// data directory with the packaged ones.
    ///
    /// It only ever applies to that first start — every later one unpacks nothing at all — and
    /// only to the files that are there: the missing ones are written in any case. Turned off, the
    /// packaged files never replace anything, so a data directory that has once been filled stays
    /// as the user left it across updates. The settings file is never replaced either way.
    #[serde(default)]
    pub overwrite_existing_assets: bool,
}

fn default_frontend_assets_root() -> PathBuf {
    PathBuf::from("lapps").join("front")
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct P2pSettings {
    pub mdns_discovery_enabled: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct LoggerSettings {
    #[serde(default = "default_spec")]
    pub spec: String,

    pub path: Option<PathBuf>,

    pub duplicate_to_stdout: bool,

    #[serde(default = "default_keep_log_for_days")]
    pub keep_log_for_days: usize,
}

impl Default for LoggerSettings {
    fn default() -> Self {
        Self {
            spec: default_spec(),
            path: None,
            duplicate_to_stdout: false,
            keep_log_for_days: default_keep_log_for_days(),
        }
    }
}

fn default_spec() -> String {
    "info".into()
}

const fn default_keep_log_for_days() -> usize {
    7
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct LappsSettings {
    /// Root of the lapp directories with the manifests and, optionally, the backends.
    pub back_root: PathBuf,
    /// Root of the user decisions about the lapps, one `<name>.toml` per lapp.
    pub config_root: PathBuf,
    /// Root of the default lapp data directories.
    pub data_root: PathBuf,
    pub allowed: Option<HashSet<String>>,
    /// How much linear memory an instance of a lapp backend may take.
    pub memory_limit_mb: u64,
    /// The worker threads of the runtime the lapp backends run on; the number of cores if not set.
    pub runtime_threads: Option<usize>,
    /// How often the running code of a lapp backend gives way to the others and to its interruption.
    pub yield_interval_ms: u64,
    /// How long a request waits for the backend of its lapp to get to it.
    pub queue_timeout_ms: u64,
}

/// The default of `lapps.yield_interval_ms`. Rarer on a mobile device: every tick wakes a core up.
pub const EPOCH_TICK_MS: u64 = if cfg!(target_os = "android") { 100 } else { 10 };

/// The worker threads of the runtime of the lapps when `lapps.runtime_threads` is not set, by the
/// number of cores: all of them, but on a mobile device a half and four at most, for the battery.
pub const fn default_runtime_threads(cores: usize, mobile: bool) -> usize {
    let threads = if mobile {
        let half = cores.div_ceil(2);
        if half < 4 { half } else { 4 }
    } else {
        cores
    };
    if threads == 0 { 1 } else { threads }
}

impl LappsSettings {
    pub fn manifest_path(&self, lapp_name: &str) -> PathBuf {
        self.back_root.join(lapp_name).join(MANIFEST_FILE_NAME)
    }

    pub fn user_config_path(&self, lapp_name: &str) -> PathBuf {
        self.config_root.join(format!("{lapp_name}.toml"))
    }

    /// Tells the setting that cannot be zero, if one is.
    pub fn validate(&self) -> Result<(), String> {
        let positive = [
            (
                "runtime_threads",
                self.runtime_threads.is_none_or(|threads| threads > 0),
            ),
            ("yield_interval_ms", self.yield_interval_ms > 0),
            ("queue_timeout_ms", self.queue_timeout_ms > 0),
        ];

        match positive.into_iter().find(|(_, positive)| !positive) {
            Some((name, _)) => Err(format!("lapps.{name} must be greater than zero")),
            None => Ok(()),
        }
    }
}

impl Default for LappsSettings {
    fn default() -> Self {
        let lapps = PathBuf::from("lapps");
        Self {
            back_root: lapps.join("back"),
            config_root: lapps.join("config"),
            data_root: lapps.join("data"),
            allowed: None,
            memory_limit_mb: 256,
            runtime_threads: None,
            yield_interval_ms: EPOCH_TICK_MS,
            queue_timeout_ms: 10_000,
        }
    }
}

#[derive(Default, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct LaplaceSettings {
    pub platform: PlatformSettings,
    pub p2p: P2pSettings,
    pub log: LoggerSettings,
    pub lapps: LappsSettings,
}

#[cfg(feature = "io")]
impl LaplaceSettings {
    pub fn new(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let config = Config::builder()
            .add_source(File::from(path.as_ref()))
            // Add in settings from the environment (with a prefix of LAPLACE)
            // Eg.. `LAPLACE__PLATFORM__LANG=ru laplace-app` would set the `platform.lang` key
            .add_source(
                Environment::with_prefix("LAPLACE")
                    .separator("__")
                    .with_list_parse_key("lapps.allowed")
                    .list_separator(",")
                    .try_parsing(true),
            )
            .build()?;
        let settings: Self = config.try_deserialize()?;
        settings.lapps.validate().map_err(ConfigError::Message)?;
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lapps_runtime_defaults() {
        let settings = LappsSettings::default();
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn runtime_threads_by_the_cores() {
        assert_eq!(default_runtime_threads(8, false), 8);
        assert_eq!(default_runtime_threads(0, false), 1);
        for (cores, threads) in [(1, 1), (2, 1), (4, 2), (6, 3), (8, 4), (12, 4), (0, 1)] {
            assert_eq!(default_runtime_threads(cores, true), threads, "{cores} cores");
        }
    }

    #[test]
    fn lapps_runtime_settings_are_not_zero() {
        for zero in [
            LappsSettings {
                runtime_threads: Some(0),
                ..Default::default()
            },
            LappsSettings {
                yield_interval_ms: 0,
                ..Default::default()
            },
            LappsSettings {
                queue_timeout_ms: 0,
                ..Default::default()
            },
        ] {
            assert!(zero.validate().is_err(), "{zero:?}");
        }
    }

    #[cfg(feature = "io")]
    #[test]
    fn lapps_runtime_settings_are_read_from_the_config() {
        use std::{env, fs, process};

        let dir = env::temp_dir().join(format!("laplace-settings-{}-runtime", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Laplace.toml");

        fs::write(
            &path,
            "[lapps]\nruntime_threads = 3\nyield_interval_ms = 100\nqueue_timeout_ms = 2500\n",
        )
        .unwrap();
        let lapps = LaplaceSettings::new(&path).unwrap().lapps;
        assert_eq!(
            (lapps.runtime_threads, lapps.yield_interval_ms, lapps.queue_timeout_ms),
            (Some(3), 100, 2500)
        );

        fs::write(&path, "[lapps]\nyield_interval_ms = 0\n").unwrap();
        assert!(LaplaceSettings::new(&path).is_err());

        fs::remove_dir_all(&dir).ok();
    }
}

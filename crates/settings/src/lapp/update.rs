use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use crate::lapp::access::Permission;
use crate::lapp::{HttpHostEntry, LappRequestRule, LappSide};

#[cfg(test)]
mod tests;

/// A host entry of a side that the user allows or denies; no entry is `"all"`.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct HttpHostUpdate {
    pub side: LappSide,
    #[serde(default)]
    pub entry: Option<HttpHostEntry>,
    /// Allowing: the allowed entry that `entry` takes the place of — the same choice with other
    /// ports or another network. If `entry` is refused, that one stays.
    #[serde(default)]
    pub replaces: Option<HttpHostEntry>,
}

/// A decision that has a value without the user: that one, or the one the user sets.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice<T> {
    Default,
    Set(T),
}

impl<T> Choice<T> {
    pub fn into_option(self) -> Option<T> {
        match self {
            Self::Default => None,
            Self::Set(value) => Some(value),
        }
    }
}

impl<T> From<Option<T>> for Choice<T> {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Default, Self::Set)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestDirection {
    /// The requests the lapp `lapp_name` of this device sends to this one.
    Incoming,
    /// The requests this lapp sends to the lapp `lapp_name` of its manifest.
    Outgoing,
}

/// A rule of the requests between this lapp and the lapp `lapp_name` that the user allows or
/// denies. An outgoing rule is allowed as the manifest asks for it; denying one denies every
/// allowed rule that lets its requests through.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct LappRequestUpdate {
    pub direction: RequestDirection,
    pub lapp_name: String,
    pub rule: LappRequestRule,
}

/// The lapp of this device that the lapp `lapp_name` of the manifest is; none is the lapp of the
/// same name.
#[skip_serializing_none]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct LappTargetUpdate {
    pub lapp_name: String,
    #[serde(default)]
    pub target: Option<String>,
}

/// What a change of the data directory of a lapp is about, for the user to confirm; nothing is
/// changed by asking.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct DataDirInfo {
    pub name: String,
    /// The directory as the user gives it: absolute, or relative to the default one; none is the
    /// default one.
    pub data_dir: Option<PathBuf>,
    /// Where it leads.
    pub path: PathBuf,
    /// The data directory in effect, where the data stays.
    pub current: PathBuf,
    /// Whether the directory is there; if not, the change creates it.
    pub exists: bool,
    /// Whether there is anything in it: the lapp takes it as its data.
    pub has_data: bool,
    /// Whether it is outside of the default data directory of the lapp: such a directory is never
    /// removed with the lapp.
    pub is_external: bool,
    /// The directories of the platform and the data directories of other lapps that it is, is in or
    /// has in it.
    pub shared_with: Vec<PathBuf>,
    /// The version the lapp last ran with: it is of the data of the directory in effect.
    pub last_run_version: Option<String>,
}

/// A change of the user decisions about a lapp; as a response, the part of it that was applied.
#[skip_serializing_none]
#[derive(Debug, Default, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct UpdateQuery {
    pub lapp_name: String,

    #[serde(default)]
    pub enabled: Option<bool>,

    #[serde(default)]
    pub autoload: Option<bool>,

    /// The title instead of the one of the manifest; an empty one is that of the manifest.
    #[serde(default)]
    pub title: Option<String>,

    /// The description instead of the one of the manifest; an empty one is that of the manifest.
    #[serde(default)]
    pub description: Option<String>,

    /// The tags instead of those of the manifest — an empty list is no tags — or those of it.
    #[serde(default)]
    pub tags: Option<Choice<Vec<String>>>,

    /// The data directory, absolute or relative to the default one, or the default one. The data
    /// is not moved.
    #[serde(default)]
    pub data_dir: Option<Choice<PathBuf>>,

    /// With a change of the data directory: forgets the version the lapp last ran with, which is
    /// of the data of the directory before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset_last_run_version: bool,

    /// Whether the window of the lapp clears what is kept at its origin when it starts next.
    #[serde(default)]
    pub clean_web_data: Option<bool>,

    /// The deadline of a call of the backend; zero is none.
    #[serde(default)]
    pub call_timeout_ms: Option<u64>,

    /// Whether the user is asked before a link of the lapp is opened in the browser.
    #[serde(default)]
    pub confirm_links: Option<bool>,

    #[serde(default)]
    pub allow_permission: Option<Permission>,

    #[serde(default)]
    pub deny_permission: Option<Permission>,

    /// Allows a host entry, or replaces the one of the same host or network: with other methods
    /// or ports.
    #[serde(default)]
    pub allow_http_host: Option<HttpHostUpdate>,

    #[serde(default)]
    pub deny_http_host: Option<HttpHostUpdate>,

    #[serde(default)]
    pub allow_lapp_request: Option<LappRequestUpdate>,

    #[serde(default)]
    pub deny_lapp_request: Option<LappRequestUpdate>,

    #[serde(default)]
    pub lapp_request_target: Option<LappTargetUpdate>,
}

impl UpdateQuery {
    pub fn new(lapp_name: impl Into<String>) -> Self {
        Self {
            lapp_name: lapp_name.into(),
            ..Default::default()
        }
    }

    pub fn is_applied(&self) -> bool {
        let Self {
            lapp_name: _,
            enabled,
            autoload,
            title,
            description,
            tags,
            data_dir,
            reset_last_run_version,
            clean_web_data,
            call_timeout_ms,
            confirm_links,
            allow_permission,
            deny_permission,
            allow_http_host,
            deny_http_host,
            allow_lapp_request,
            deny_lapp_request,
            lapp_request_target,
        } = self;

        enabled.is_some()
            || autoload.is_some()
            || title.is_some()
            || description.is_some()
            || tags.is_some()
            || data_dir.is_some()
            || *reset_last_run_version
            || clean_web_data.is_some()
            || call_timeout_ms.is_some()
            || confirm_links.is_some()
            || allow_permission.is_some()
            || deny_permission.is_some()
            || allow_http_host.is_some()
            || deny_http_host.is_some()
            || allow_lapp_request.is_some()
            || deny_lapp_request.is_some()
            || lapp_request_target.is_some()
    }

    /// Whether the query changes the hosts of `side`.
    pub fn changes_hosts_of(&self, side: LappSide) -> bool {
        [&self.allow_http_host, &self.deny_http_host]
            .into_iter()
            .flatten()
            .any(|update| update.side == side)
    }

    pub fn allow_http_host(mut self, side: LappSide, entry: impl Into<Option<HttpHostEntry>>) -> Self {
        self.allow_http_host = Some(HttpHostUpdate {
            side,
            entry: entry.into(),
            replaces: None,
        });
        self
    }

    /// Allows `entry` in the place of the allowed entry `replaces`.
    pub fn replace_http_host(mut self, side: LappSide, replaces: HttpHostEntry, entry: HttpHostEntry) -> Self {
        self.allow_http_host = Some(HttpHostUpdate {
            side,
            entry: Some(entry),
            replaces: Some(replaces),
        });
        self
    }

    pub fn deny_http_host(mut self, side: LappSide, entry: impl Into<Option<HttpHostEntry>>) -> Self {
        self.deny_http_host = Some(HttpHostUpdate {
            side,
            entry: entry.into(),
            replaces: None,
        });
        self
    }

    pub fn enabled(mut self, enabled: impl Into<Option<bool>>) -> Self {
        self.enabled = enabled.into();
        self
    }

    pub fn autoload(mut self, autoload: impl Into<Option<bool>>) -> Self {
        self.autoload = autoload.into();
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// The tags of the user, or those of the manifest with `None`.
    pub fn tags(mut self, tags: Option<Vec<String>>) -> Self {
        self.tags = Some(tags.into());
        self
    }

    /// The data directory of the user, or the default one with `None`.
    pub fn data_dir(mut self, data_dir: Option<PathBuf>) -> Self {
        self.data_dir = Some(data_dir.into());
        self
    }

    pub fn reset_last_run_version(mut self, reset: bool) -> Self {
        self.reset_last_run_version = reset;
        self
    }

    pub fn clean_web_data(mut self, clean_web_data: impl Into<Option<bool>>) -> Self {
        self.clean_web_data = clean_web_data.into();
        self
    }

    pub fn call_timeout_ms(mut self, call_timeout_ms: impl Into<Option<u64>>) -> Self {
        self.call_timeout_ms = call_timeout_ms.into();
        self
    }

    pub fn confirm_links(mut self, confirm_links: impl Into<Option<bool>>) -> Self {
        self.confirm_links = confirm_links.into();
        self
    }

    pub fn allow_permission(mut self, permission: impl Into<Permission>) -> Self {
        self.allow_permission = Some(permission.into());
        self
    }

    pub fn deny_permission(mut self, permission: impl Into<Permission>) -> Self {
        self.deny_permission = Some(permission.into());
        self
    }

    pub fn update_permission(self, permission: impl Into<Permission>, allow: bool) -> Self {
        if allow {
            self.allow_permission(permission)
        } else {
            self.deny_permission(permission)
        }
    }

    pub fn allow_lapp_request(
        mut self,
        direction: RequestDirection,
        lapp_name: impl Into<String>,
        rule: LappRequestRule,
    ) -> Self {
        self.allow_lapp_request = Some(LappRequestUpdate {
            direction,
            lapp_name: lapp_name.into(),
            rule,
        });
        self
    }

    pub fn deny_lapp_request(
        mut self,
        direction: RequestDirection,
        lapp_name: impl Into<String>,
        rule: LappRequestRule,
    ) -> Self {
        self.deny_lapp_request = Some(LappRequestUpdate {
            direction,
            lapp_name: lapp_name.into(),
            rule,
        });
        self
    }

    /// Binds the lapp `lapp_name` of the manifest to the lapp `target` of this device, or to the
    /// one of the same name with `None`.
    pub fn lapp_request_target(mut self, lapp_name: impl Into<String>, target: Option<String>) -> Self {
        self.lapp_request_target = Some(LappTargetUpdate {
            lapp_name: lapp_name.into(),
            target,
        });
        self
    }
}

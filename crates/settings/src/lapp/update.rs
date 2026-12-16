use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use crate::lapp::access::Permission;
use crate::lapp::{HttpHostEntry, LappSide};

/// A host entry of a side that the user allows or denies; no entry is `"all"`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct HttpHostUpdate {
    pub side: LappSide,
    #[serde(default)]
    pub entry: Option<HttpHostEntry>,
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
    /// Whether the window of the lapp clears what is kept at its origin when it starts next.
    #[serde(default)]
    pub clean_web_data: Option<bool>,
    /// The deadline of a call of the backend; zero is none.
    #[serde(default)]
    pub call_timeout_ms: Option<u64>,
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
            clean_web_data,
            call_timeout_ms,
            allow_permission,
            deny_permission,
            allow_http_host,
            deny_http_host,
        } = self;

        enabled.is_some()
            || autoload.is_some()
            || clean_web_data.is_some()
            || call_timeout_ms.is_some()
            || allow_permission.is_some()
            || deny_permission.is_some()
            || allow_http_host.is_some()
            || deny_http_host.is_some()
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
        });
        self
    }

    pub fn deny_http_host(mut self, side: LappSide, entry: impl Into<Option<HttpHostEntry>>) -> Self {
        self.deny_http_host = Some(HttpHostUpdate {
            side,
            entry: entry.into(),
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

    pub fn clean_web_data(mut self, clean_web_data: impl Into<Option<bool>>) -> Self {
        self.clean_web_data = clean_web_data.into();
        self
    }

    pub fn call_timeout_ms(mut self, call_timeout_ms: impl Into<Option<u64>>) -> Self {
        self.call_timeout_ms = call_timeout_ms.into();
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lapp::access::{BackPermission, FrontPermission};

    #[test]
    fn serialize_query() {
        let json = serde_json::to_string(&UpdateQuery::new("test")).unwrap();
        assert_eq!(json, r#"{"lapp_name":"test"}"#);

        let json = serde_json::to_string(&UpdateQuery::new("test").enabled(true)).unwrap();
        assert_eq!(json, r#"{"lapp_name":"test","enabled":true}"#);

        let query = UpdateQuery::new("test")
            .enabled(true)
            .autoload(true)
            .allow_permission(FrontPermission::InvokeBack)
            .deny_permission(BackPermission::Tcp);
        let json = serde_json::to_string(&query).unwrap();
        assert_eq!(
            json,
            r#"{"lapp_name":"test","enabled":true,"autoload":true,"allow_permission":{"front":"invoke_back"},"deny_permission":{"back":"tcp"}}"#
        );
    }

    #[test]
    fn deserialize_query() {
        let query: UpdateQuery = serde_json::from_str(r#"{"lapp_name":"test"}"#).unwrap();
        assert_eq!(query, UpdateQuery::new("test"));
        assert!(!query.is_applied());

        let query: UpdateQuery =
            serde_json::from_str(r#"{"lapp_name":"test","autoload":false,"allow_permission":{"back":"http"}}"#)
                .unwrap();
        assert_eq!(
            query,
            UpdateQuery::new("test")
                .autoload(false)
                .allow_permission(BackPermission::Http)
        );
        assert!(query.is_applied());
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use crate::lapp::access::{BackPermission, FrontPermission};
    use crate::lapp::{
        BackHttpSettings, FrontHttpSettings, HostTarget, HttpHosts, HttpMethod, HttpMethods, LappManifestSettings,
        LappUserSettings,
    };

    fn manifest(back: HttpHosts, user_hosts: bool, front: HttpHosts) -> LappManifestSettings {
        let mut manifest = LappManifestSettings::default();
        manifest.required.permissions.front = vec![FrontPermission::Http];
        manifest.required.permissions.back = vec![BackPermission::Http];
        manifest.required.network.http.back = BackHttpSettings {
            hosts: back,
            user_hosts,
            ..BackHttpSettings::new()
        };
        manifest.required.network.http.front = FrontHttpSettings {
            hosts: front,
            ..FrontHttpSettings::new()
        };
        manifest
    }

    fn list(hosts: &[&str]) -> HttpHosts {
        HttpHosts::List(hosts.iter().map(|&host| host.into()).collect())
    }

    fn net(network: &str) -> HttpHostEntry {
        HttpHostEntry {
            target: HostTarget::Network {
                network: network.parse().unwrap(),
                ports: None,
            },
            methods: None,
        }
    }

    fn apply(user: &mut LappUserSettings, manifest: &LappManifestSettings, query: UpdateQuery) -> UpdateQuery {
        user.apply(query, manifest)
    }

    #[test]
    fn hosts_of_the_manifest_are_allowed_and_denied() {
        let manifest = manifest(list(&["api.org"]), false, list(&["cdn.org"]));
        let mut user = LappUserSettings::new(&manifest);

        let query = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some("API.org".into()));
        assert_eq!(apply(&mut user, &manifest, query.clone()), query);
        assert_eq!(user.allowed.network.http.back.hosts, list(&["API.org"]));
        // The same once more changes nothing.
        assert!(!apply(&mut user, &manifest, query).is_applied());

        // Not in the manifest, and no `user_hosts`.
        let other = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some("other.org".into()));
        assert!(!apply(&mut user, &manifest, other).is_applied());
        // "all" is not asked for.
        let all = UpdateQuery::new("t").allow_http_host(LappSide::Back, None);
        assert!(!apply(&mut user, &manifest, all).is_applied());

        let deny = UpdateQuery::new("t").deny_http_host(LappSide::Back, Some("api.org".into()));
        assert!(apply(&mut user, &manifest, deny.clone()).is_applied());
        assert!(user.allowed.network.http.back.hosts.is_empty());
        assert!(!apply(&mut user, &manifest, deny).is_applied());
    }

    #[test]
    fn methods_are_narrowed_by_replacing_the_entry() {
        let manifest = manifest(list(&["api.org"]), false, HttpHosts::new());
        let mut user = LappUserSettings::new(&manifest);
        let narrowed = HttpHostEntry {
            methods: Some(HttpMethods::List(vec![HttpMethod::Get])),
            ..HttpHostEntry::from("api.org")
        };

        for entry in [HttpHostEntry::from("api.org"), narrowed.clone()] {
            let query = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some(entry));
            assert!(apply(&mut user, &manifest, query).is_applied());
        }
        assert_eq!(user.allowed.network.http.back.hosts, HttpHosts::List(vec![narrowed]));
    }

    #[test]
    fn user_hosts_and_networks() {
        let manifest = manifest(HttpHosts::List(vec![net("lan")]), false, HttpHosts::new());
        let mut user = LappUserSettings::new(&manifest);

        let inside = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some(net("192.168.1.0/24")));
        assert!(apply(&mut user, &manifest, inside).is_applied());
        let outside = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some(net("127.0.0.0/8")));
        assert!(!apply(&mut user, &manifest, outside.clone()).is_applied());

        let open = self::manifest(HttpHosts::List(vec![net("lan")]), true, HttpHosts::new());
        assert!(apply(&mut user, &open, outside).is_applied());
    }

    #[test]
    fn all_of_the_manifest() {
        let manifest = manifest(HttpHosts::All, false, HttpHosts::new());
        let mut user = LappUserSettings::new(&manifest);

        let any = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some("any.org".into()));
        assert!(apply(&mut user, &manifest, any).is_applied());
        let all = UpdateQuery::new("t").allow_http_host(LappSide::Back, None);
        assert!(apply(&mut user, &manifest, all).is_applied());
        assert_eq!(user.allowed.network.http.back.hosts, HttpHosts::All);

        let deny_all = UpdateQuery::new("t").deny_http_host(LappSide::Back, None);
        assert!(apply(&mut user, &manifest, deny_all).is_applied());
        assert!(user.allowed.network.http.back.hosts.is_empty());
    }

    #[test]
    fn front_entries_are_hosts_without_methods() {
        let manifest = manifest(HttpHosts::new(), false, HttpHosts::All);
        let mut user = LappUserSettings::new(&manifest);
        let with_methods = HttpHostEntry {
            methods: Some(HttpMethods::All),
            ..HttpHostEntry::from("cdn.org")
        };

        for entry in [with_methods, net("lan")] {
            let query = UpdateQuery::new("t").allow_http_host(LappSide::Front, Some(entry));
            assert!(!apply(&mut user, &manifest, query).is_applied());
        }
        let host = UpdateQuery::new("t").allow_http_host(LappSide::Front, Some("cdn.org".into()));
        assert!(apply(&mut user, &manifest, host.clone()).is_applied());
        assert!(host.changes_hosts_of(LappSide::Front) && !host.changes_hosts_of(LappSide::Back));
    }

    #[test]
    fn all_with_user_hosts_is_any_host() {
        let manifest = manifest(list(&["api.org"]), true, HttpHosts::new());
        let mut user = LappUserSettings::new(&manifest);

        let all = UpdateQuery::new("t").allow_http_host(LappSide::Back, None);
        assert!(apply(&mut user, &manifest, all).is_applied());
        assert_eq!(user.allowed.network.http.back.hosts, HttpHosts::All);

        // Any host has every entry, and one of them is not denied of it.
        let one = UpdateQuery::new("t").allow_http_host(LappSide::Back, Some("other.org".into()));
        assert!(!apply(&mut user, &manifest, one).is_applied());
        let deny = UpdateQuery::new("t").deny_http_host(LappSide::Back, Some("api.org".into()));
        assert!(!apply(&mut user, &manifest, deny).is_applied());
        assert_eq!(user.allowed.network.http.back.hosts, HttpHosts::All);
    }

    #[test]
    fn unchanged_all_of_the_manifest_entries_stays_all() {
        let manifest = manifest(list(&["api.org", "cdn.org"]), false, HttpHosts::new());
        let mut user = LappUserSettings::new(&manifest);
        user.allowed.network.http.back.hosts = HttpHosts::All;

        for query in [
            UpdateQuery::new("t").allow_http_host(LappSide::Back, Some("api.org".into())),
            UpdateQuery::new("t").deny_http_host(LappSide::Back, Some("other.org".into())),
        ] {
            assert!(!apply(&mut user, &manifest, query).is_applied());
            assert_eq!(user.allowed.network.http.back.hosts, HttpHosts::All);
        }

        let deny = UpdateQuery::new("t").deny_http_host(LappSide::Back, Some("api.org".into()));
        assert!(apply(&mut user, &manifest, deny).is_applied());
        assert_eq!(user.allowed.network.http.back.hosts, list(&["cdn.org"]));
    }
}

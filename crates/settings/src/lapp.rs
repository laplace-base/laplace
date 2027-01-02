use std::path::{Path, PathBuf};

use laplace_domain::lapp::name::LappName;
use laplace_domain::lapp::name::owned::LappNameOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_with::skip_serializing_none;
use strum::FromRepr;

use crate::lapp::access::{BackPermission, FrontPermission, Permission};
use crate::lapp::network::Network;
use crate::lapp::update::{HttpHostUpdate, LappRequestUpdate, LappTargetUpdate, RequestDirection, UpdateQuery};

pub mod access;
#[cfg(feature = "io")]
pub mod file;
pub mod install;
pub mod network;
pub mod update;

/// File name of the lapp manifest in the lapp directory.
pub const MANIFEST_FILE_NAME: &str = "manifest.toml";

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ApplicationSettings {
    /// The application id, reverse domain notation: what application the lapp is, whatever its
    /// local name ([`install::is_valid_id`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The name of the publisher, for show only: it proves nothing, the signature of the archive
    /// does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(default)]
    pub version: String,
    pub title: String,
    pub description: Option<String>,
    pub tags: Option<Vec<String>>,
}

#[skip_serializing_none]
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ApplicationUserSettings {
    /// The title instead of the one of the manifest.
    #[serde(deserialize_with = "non_empty")]
    pub title: Option<String>,

    /// The description instead of the one of the manifest.
    #[serde(deserialize_with = "non_empty")]
    pub description: Option<String>,

    /// The tags instead of those of the manifest; an empty list is no tags.
    pub tags: Option<Vec<String>>,

    pub enabled: bool,

    pub autoload: bool,

    pub access_token: Option<String>,

    /// Data directory of the lapp: absolute, or relative to its default `<data_root>/<name>/`.
    pub data_dir: Option<PathBuf>,

    /// Whether the first page the window of the lapp loads next clears what a window has kept at
    /// its origin ; the host unsets it once it has. Set for a lapp without decisions, and by
    /// the installation if the user says so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub clean_web_data: bool,

    /// How long a call of the backend may run before it is interrupted; no limit if not set.
    pub call_timeout_ms: Option<u64>,

    /// Whether the user is asked before a link of the lapp is opened in the browser, with the
    /// `open_links` permission given; asked unless unset.
    #[serde(skip_serializing_if = "bool::clone")]
    pub confirm_links: bool,
}

impl Default for ApplicationUserSettings {
    fn default() -> Self {
        Self {
            title: None,
            description: None,
            tags: None,
            enabled: true,
            autoload: false,
            access_token: None,
            data_dir: None,
            clean_web_data: false,
            call_timeout_ms: None,
            confirm_links: true,
        }
    }
}

/// An empty string is an unset one.
fn non_empty<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.filter(|value| !value.is_empty()))
}

/// What the host keeps about a lapp next to the user decisions; not a decision itself.
#[skip_serializing_none]
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct StateSettings {
    /// The version of the manifest the lapp last ran with, for `init` to migrate the data by.
    #[serde(deserialize_with = "non_empty")]
    pub last_run_version: Option<String>,
}

impl StateSettings {
    pub const fn is_empty(&self) -> bool {
        let Self { last_run_version } = self;
        last_run_version.is_none()
    }
}

#[derive(Debug, Default, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct PermissionsSettings {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub front: Vec<FrontPermission>,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub back: Vec<BackPermission>,
}

impl PermissionsSettings {
    pub fn contains(&self, permission: Permission) -> bool {
        match permission {
            Permission::Front(permission) => self.front.contains(&permission),
            Permission::Back(permission) => self.back.contains(&permission),
        }
    }

    pub const fn is_empty(&self) -> bool {
        let Self { front, back } = self;
        front.is_empty() && back.is_empty()
    }

    pub fn front_iter(&self) -> impl Iterator<Item = FrontPermission> + '_ {
        self.front.iter().copied()
    }

    pub fn back_iter(&self) -> impl Iterator<Item = BackPermission> + '_ {
        self.back.iter().copied()
    }
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct DatabaseSettings {
    pub path: Option<PathBuf>,
}

impl DatabaseSettings {
    pub const fn new() -> Self {
        Self { path: None }
    }

    pub fn path(&self) -> &Path {
        self.path.as_deref().unwrap_or_else(|| Path::new(""))
    }

    pub fn into_path(self) -> PathBuf {
        self.path.unwrap_or_default()
    }
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub struct NetworkSettings {
    #[serde(default, skip_serializing_if = "HttpSettings::is_empty")]
    pub http: HttpSettings,

    #[serde(default, skip_serializing_if = "GossipsubSettings::is_empty")]
    pub gossipsub: GossipsubSettings,
}

impl NetworkSettings {
    pub const fn new() -> Self {
        Self {
            http: HttpSettings::new(),
            gossipsub: GossipsubSettings::new(),
        }
    }

    pub const fn is_empty(&self) -> bool {
        let Self { http, gossipsub } = self;
        http.is_empty() && gossipsub.is_empty()
    }
}

/// The external HTTP access the manifest asks for, separately for either half of the lapp. It only
/// comes into effect with the `http` permission of that half and for the hosts the user allows.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub struct HttpSettings {
    #[serde(default, skip_serializing_if = "FrontHttpSettings::is_empty")]
    pub front: FrontHttpSettings,

    #[serde(default, skip_serializing_if = "BackHttpSettings::is_empty")]
    pub back: BackHttpSettings,
}

impl HttpSettings {
    /// The hosts that `side` asks for, and whether the user may name others.
    pub fn hosts(&self, side: LappSide) -> (&HttpHosts, bool) {
        match side {
            LappSide::Front => (&self.front.hosts, self.front.user_hosts),
            LappSide::Back => (&self.back.hosts, self.back.user_hosts),
        }
    }

    pub const fn new() -> Self {
        Self {
            front: FrontHttpSettings::new(),
            back: BackHttpSettings::new(),
        }
    }

    pub const fn is_empty(&self) -> bool {
        let Self { front, back } = self;
        front.is_empty() && back.is_empty()
    }
}

/// The frontend can be limited by hosts only: its requests are filtered by the CSP of its window.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub struct FrontHttpSettings {
    #[serde(default, skip_serializing_if = "HttpHosts::is_empty")]
    pub hosts: HttpHosts,

    /// In a manifest: the user may allow hosts it does not list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub user_hosts: bool,
}

impl FrontHttpSettings {
    pub const fn new() -> Self {
        Self {
            hosts: HttpHosts::new(),
            user_hosts: false,
        }
    }

    pub const fn is_empty(&self) -> bool {
        let Self { hosts, user_hosts } = self;
        hosts.is_empty() && !*user_hosts
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BackHttpSettings {
    #[serde(default, skip_serializing_if = "HttpHosts::is_empty")]
    pub hosts: HttpHosts,

    /// The methods of the hosts without methods of their own.
    #[serde(default, skip_serializing_if = "HttpMethods::is_all")]
    pub methods: HttpMethods,

    /// In a manifest: the user may allow hosts it does not list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub user_hosts: bool,

    #[serde(
        default = "BackHttpSettings::default_timeout_ms",
        skip_serializing_if = "BackHttpSettings::is_timeout_default"
    )]
    pub timeout_ms: u64,
}

impl Default for BackHttpSettings {
    fn default() -> Self {
        Self::new()
    }
}

impl BackHttpSettings {
    pub const fn new() -> Self {
        Self {
            hosts: HttpHosts::new(),
            methods: HttpMethods::new(),
            user_hosts: false,
            timeout_ms: Self::default_timeout_ms(),
        }
    }

    pub const fn is_empty(&self) -> bool {
        let Self {
            hosts,
            methods,
            user_hosts,
            timeout_ms,
        } = self;
        hosts.is_empty() && methods.is_all() && !*user_hosts && Self::is_timeout_default(timeout_ms)
    }

    const fn is_timeout_default(timeout_ms: &u64) -> bool {
        *timeout_ms == Self::default_timeout_ms()
    }

    const fn default_timeout_ms() -> u64 {
        1000 * 10
    }
}

/// The hosts either half of the lapp actually reaches.
#[derive(Debug, Default, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct HttpHostsSettings {
    pub front: EffectiveHosts,
    pub back: EffectiveHosts,
}

/// The hosts a half of the lapp actually reaches, every one with its methods: those the manifest
/// asks for and the user allows, narrowed by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EffectiveHosts {
    /// Any host, with `methods`; the `entries` of the manifest keep their own methods, as the closer
    /// entries of a host.
    All {
        methods: HttpMethods,
        entries: Vec<EffectiveHost>,
    },
    List(Vec<EffectiveHost>),
}

impl Default for EffectiveHosts {
    fn default() -> Self {
        Self::List(Vec::new())
    }
}

impl EffectiveHosts {
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::List(hosts) if hosts.is_empty())
    }

    /// The hosts of the manifest that the user allows.
    ///
    /// The methods of a host are its own of the manifest, or `default`, narrowed by those of the
    /// user; a network of the user is of the manifest if it lies inside one of it, with its ports. A
    /// host the manifest does not list is allowed only with `user_hosts`, which `"all"` of the
    /// manifest implies. `"all"` of the user is any host if the manifest asks for `"all"` or has
    /// `user_hosts`, and every entry of the manifest otherwise.
    pub fn resolve(requested: &HttpHosts, user_hosts: bool, default: &HttpMethods, allowed: &HttpHosts) -> Self {
        let narrowed = |methods: &HttpMethods, entry: &HttpHostEntry| match &entry.methods {
            Some(narrowing) => methods.intersect(narrowing),
            None => methods.clone(),
        };

        let requested_entries = |requested: &[HttpHostEntry]| {
            requested
                .iter()
                .map(|entry| EffectiveHost {
                    target: entry.target.clone(),
                    methods: entry.methods.clone().unwrap_or_else(|| default.clone()),
                })
                .collect()
        };

        match (requested, allowed) {
            (HttpHosts::All, HttpHosts::All) => Self::All {
                methods: default.clone(),
                entries: Vec::new(),
            },
            (HttpHosts::List(requested), HttpHosts::All) if user_hosts => Self::All {
                methods: default.clone(),
                entries: requested_entries(requested),
            },
            (HttpHosts::List(requested), HttpHosts::All) => Self::List(requested_entries(requested)),
            (requested, HttpHosts::List(allowed)) => Self::List(
                allowed
                    .iter()
                    .filter_map(|entry| {
                        let (target, methods) = match requested {
                            HttpHosts::All => (entry.target.clone(), default),
                            HttpHosts::List(requested) => {
                                match requested.iter().find(|asked| entry.target.is_within(&asked.target)) {
                                    Some(asked) => (
                                        entry.target.narrowing(&asked.target),
                                        asked.methods.as_ref().unwrap_or(default),
                                    ),
                                    None if user_hosts => (entry.target.clone(), default),
                                    None => return None,
                                }
                            },
                        };
                        Some(EffectiveHost {
                            target,
                            methods: narrowed(methods, entry),
                        })
                    })
                    .collect(),
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HttpMethod {
    Get,
    Head,
    Post,
    Put,
    Delete,
    Patch,
    Options,
}

impl HttpMethod {
    pub const ALL: [Self; 7] = [
        Self::Get,
        Self::Head,
        Self::Post,
        Self::Put,
        Self::Delete,
        Self::Patch,
        Self::Options,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Patch => "PATCH",
            Self::Options => "OPTIONS",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum HttpMethods {
    #[serde(with = "all_str")]
    All,

    List(Vec<HttpMethod>),
}

impl Default for HttpMethods {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpMethods {
    pub const fn new() -> Self {
        Self::All
    }

    pub const fn is_empty(&self) -> bool {
        matches!(self, Self::List(methods) if methods.is_empty())
    }

    /// Whether these are any methods, which is what they are when not written.
    pub const fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }

    /// Whether every method of `other` is among these.
    pub fn covers(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::All, _) => true,
            (Self::List(_), Self::All) => false,
            (Self::List(these), Self::List(those)) => those.iter().all(|method| these.contains(method)),
        }
    }

    /// The methods among both.
    pub fn intersect(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::All, other) => other.clone(),
            (this, Self::All) => this.clone(),
            (Self::List(these), Self::List(those)) => {
                Self::List(these.iter().copied().filter(|method| those.contains(method)).collect())
            },
        }
    }

    /// Whether the HTTP method `method` (`GET`, `post`, …) is among these.
    pub fn allows(&self, method: &str) -> bool {
        match self {
            Self::All => true,
            Self::List(methods) => methods
                .iter()
                .any(|allowed| allowed.as_str().eq_ignore_ascii_case(method)),
        }
    }
}

/// Hosts of external HTTP access: `"all"` or a list; empty by default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HttpHosts {
    #[serde(with = "all_str")]
    All,

    List(Vec<HttpHostEntry>),
}

/// An entry of the outgoing HTTP — a host or, for a backend, a network — with its methods: as they
/// are written ([`HttpHostEntry`]) or as they come into effect ([`EffectiveHost`]).
///
/// In TOML a host without methods of its own is a string, `"api.example.org"`, and any other entry
/// a table: `{ host = "api.example.org", methods = ["get"] }`,
/// `{ network = "lan", ports = [80, 8080], methods = ["get"] }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostEntry<M> {
    pub target: HostTarget,
    pub methods: M,
}

/// An entry of a manifest or of the user decisions; `None` is no methods of its own: the default ones
/// of the manifest, or no narrowing by the user.
pub type HttpHostEntry = HostEntry<Option<HttpMethods>>;

/// An effective entry: its methods are those that come into effect.
pub type EffectiveHost = HostEntry<HttpMethods>;

/// What an entry lets through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostTarget {
    /// `host`, `host:port` or `*.domain`.
    Host(String),
    /// The IP addresses of `network`, on `ports` or on any port; the backend only.
    Network { network: Network, ports: Option<Vec<u16>> },
}

impl HostTarget {
    /// Whether `host` reads as a host of an entry: `host`, `host:port`, `*.domain`, an address.
    pub fn is_host(host: &str) -> bool {
        !host.is_empty()
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'*' | b':' | b'[' | b']'))
    }

    /// Whether the entry of the user `self` is a choice of the entry of the manifest `asked`: the same
    /// host, or a network and ports inside its own.
    pub fn is_within(&self, asked: &Self) -> bool {
        match (self, asked) {
            (Self::Host(host), Self::Host(asked)) => host.eq_ignore_ascii_case(asked),
            (
                Self::Network { network, ports },
                Self::Network {
                    network: asked,
                    ports: asked_ports,
                },
            ) => {
                asked.contains(network)
                    && match (ports, asked_ports) {
                        (Some(ports), Some(asked_ports)) => ports.iter().all(|port| asked_ports.contains(port)),
                        _ => true,
                    }
            },
            _ => false,
        }
    }

    /// Whether both are the entry of the same host, or of the same network and ports.
    pub fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Host(host), Self::Host(other)) => host.eq_ignore_ascii_case(other),
            (this, other) => this == other,
        }
    }

    /// The choice `self` of `asked`, with the ports of `asked` if it names none of its own.
    fn narrowing(&self, asked: &Self) -> Self {
        match (self, asked) {
            (Self::Network { network, ports: None }, Self::Network { ports, .. }) => Self::Network {
                network: *network,
                ports: ports.clone(),
            },
            _ => self.clone(),
        }
    }
}

impl<M> HostEntry<M> {
    /// The host of a host entry.
    pub fn host(&self) -> Option<&str> {
        match &self.target {
            HostTarget::Host(host) => Some(host),
            HostTarget::Network { .. } => None,
        }
    }
}

impl HttpHostEntry {
    /// Whether the user may have the entry among the hosts of `side`, whatever the manifest asks
    /// for: a frontend entry is a host without methods, and an entry that lets nothing through — no
    /// methods or no ports — is not one.
    pub fn check(&self, side: LappSide) -> Result<(), String> {
        match &self.target {
            HostTarget::Host(host) if !HostTarget::is_host(host) => return Err(format!("'{host}' is not a host")),
            HostTarget::Host(_) => {},
            HostTarget::Network { .. } if side == LappSide::Front => {
                return Err("a frontend entry is a host, not a network".into());
            },
            HostTarget::Network { ports, .. } => {
                if ports.as_ref().is_some_and(Vec::is_empty) {
                    return Err("the entry has no ports: it is to be denied instead".into());
                }
            },
        }

        match &self.methods {
            Some(_) if side == LappSide::Front => Err("a frontend entry has no methods".into()),
            Some(methods) if methods.is_empty() => Err("the entry has no methods: it is to be denied instead".into()),
            _ => Ok(()),
        }
    }
}

impl From<&str> for HttpHostEntry {
    fn from(host: &str) -> Self {
        host.to_owned().into()
    }
}

impl From<String> for HttpHostEntry {
    fn from(host: String) -> Self {
        Self {
            target: HostTarget::Host(host),
            methods: None,
        }
    }
}

/// The methods of a [`HostEntry`]; unset ones of a host are written as a bare host string.
pub trait EntryMethods: Default {
    fn is_unset(&self) -> bool;
}

impl EntryMethods for Option<HttpMethods> {
    fn is_unset(&self) -> bool {
        self.is_none()
    }
}

impl EntryMethods for HttpMethods {
    fn is_unset(&self) -> bool {
        false
    }
}

#[derive(Deserialize)]
#[serde(untagged, bound = "M: Deserialize<'de> + Default")]
enum HostEntryRepr<M> {
    Host(String),
    Table {
        #[serde(default)]
        host: Option<String>,
        #[serde(default)]
        network: Option<Network>,
        #[serde(default)]
        ports: Option<Vec<u16>>,
        #[serde(default)]
        methods: M,
    },
}

impl<'de, M: EntryMethods + Deserialize<'de>> Deserialize<'de> for HostEntry<M> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;

        let (target, methods) = match HostEntryRepr::<M>::deserialize(deserializer)? {
            HostEntryRepr::Host(host) => (HostTarget::Host(host), M::default()),
            HostEntryRepr::Table {
                host,
                network,
                ports,
                methods,
            } => match (host, network) {
                (Some(_), _) if ports.is_some() => {
                    return Err(D::Error::custom(
                        "the ports of a host are in its `host`, not in `ports`",
                    ));
                },
                (Some(host), None) => (HostTarget::Host(host), methods),
                (None, Some(network)) => (HostTarget::Network { network, ports }, methods),
                _ => return Err(D::Error::custom("an entry is either a `host` or a `network`")),
            },
        };
        Ok(Self { target, methods })
    }
}

impl<M: EntryMethods + Serialize> Serialize for HostEntry<M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        fn unset<M: EntryMethods>(methods: &&M) -> bool {
            methods.is_unset()
        }

        #[derive(Serialize)]
        struct Table<'a, M: EntryMethods> {
            #[serde(skip_serializing_if = "Option::is_none")]
            host: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            network: Option<&'a Network>,
            #[serde(skip_serializing_if = "Option::is_none")]
            ports: Option<&'a Vec<u16>>,
            #[serde(skip_serializing_if = "unset")]
            methods: &'a M,
        }

        let table = match &self.target {
            HostTarget::Host(host) if self.methods.is_unset() => return serializer.serialize_str(host),
            HostTarget::Host(host) => Table {
                host: Some(host),
                network: None,
                ports: None,
                methods: &self.methods,
            },
            HostTarget::Network { network, ports } => Table {
                host: None,
                network: Some(network),
                ports: ports.as_ref(),
                methods: &self.methods,
            },
        };
        table.serialize(serializer)
    }
}

impl Default for HttpHosts {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpHosts {
    pub const fn new() -> Self {
        Self::List(Vec::new())
    }

    pub const fn is_empty(&self) -> bool {
        matches!(self, Self::List(hosts) if hosts.is_empty())
    }

    fn has_methods(&self) -> bool {
        matches!(self, Self::List(hosts) if hosts.iter().any(|entry| entry.methods.is_some()))
    }

    fn has_networks(&self) -> bool {
        matches!(self, Self::List(hosts) if hosts.iter().any(|entry| entry.host().is_none()))
    }
}

mod all_str {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str("all")
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<(), D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        if value.to_lowercase().as_str() == "all" {
            Ok(())
        } else {
            Err(D::Error::custom(format!("Unknown string value: {value}")))
        }
    }
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct GossipsubSettings {
    pub addr: String,
    pub dial_ports: Vec<u16>,
}

impl GossipsubSettings {
    pub const fn new() -> Self {
        Self {
            addr: String::new(),
            dial_ports: Vec::new(),
        }
    }

    pub const fn is_empty(&self) -> bool {
        let Self { addr, dial_ports } = self;
        addr.is_empty() && dial_ports.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LappSide {
    Front,
    Back,
}

/// A rule of the requests between lapps: the methods, and the path of the request — as it is, or a
/// prefix ending in `*`: `/api/*`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct LappRequestRule {
    pub methods: HttpMethods,
    pub request: String,
}

impl LappRequestRule {
    /// Whether the request `method path` is one of the rule.
    pub fn matches(&self, method: &str, path: &str) -> bool {
        self.methods.allows(method)
            && match self.request.strip_suffix('*') {
                Some(prefix) => path.starts_with(prefix),
                None => path == self.request,
            }
    }

    /// Whether every request of `other` is one of this rule.
    pub fn covers(&self, other: &Self) -> bool {
        self.methods.covers(&other.methods)
            && match self.request.strip_suffix('*') {
                Some(prefix) => other.request.starts_with(prefix),
                None => self.request == other.request,
            }
    }

    pub fn validate(&self) -> Result<(), String> {
        let path = self.request.strip_suffix('*').unwrap_or(&self.request);

        if !path.starts_with('/') {
            return Err(format!("the lapp request '{}' does not start with '/'", self.request));
        }

        if path.contains('*') {
            return Err(format!("the lapp request '{}' has '*' not at its end", self.request));
        }

        Ok(())
    }
}

/// The outgoing or the incoming rules about the lapp `lapp_name` among `requests`.
pub fn lapp_request_rules<'a>(
    requests: &'a [LappRequestsSettings],
    lapp_name: &'a str,
    outgoing: bool,
) -> impl Iterator<Item = &'a LappRequestRule> + 'a {
    requests
        .iter()
        .filter(move |requests| requests.lapp_name == lapp_name)
        .flat_map(move |requests| {
            if outgoing {
                &requests.outgoing
            } else {
                &requests.incoming
            }
        })
        .flatten()
}

/// The requests between a lapp and the lapp `lapp_name`: in a manifest, the outgoing ones it asks
/// for; in the user decisions, the outgoing ones of those that are allowed and the incoming ones the
/// user lets `lapp_name` send.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct LappRequestsSettings {
    pub lapp_name: String,
    /// In the user decisions: the lapp on this device that `lapp_name` of the manifest is, if it is
    /// installed under another name. Without it, the lapp of the same name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub incoming: Option<Vec<LappRequestRule>>,
    pub outgoing: Option<Vec<LappRequestRule>>,
}

impl LappRequestsSettings {
    /// The local name of the lapp the requests are about.
    pub fn target(&self) -> &str {
        self.target.as_deref().unwrap_or(&self.lapp_name)
    }

    /// Whether the entry is about the requests to the lapp `lapp_name` of the manifest. One of
    /// incoming rules alone is not: its `lapp_name` is the local name of the lapp that sends them.
    pub fn is_outgoing(&self) -> bool {
        self.outgoing.is_some() || self.target.is_some()
    }

    fn rules_mut(&mut self, direction: RequestDirection) -> &mut Option<Vec<LappRequestRule>> {
        match direction {
            RequestDirection::Incoming => &mut self.incoming,
            RequestDirection::Outgoing => &mut self.outgoing,
        }
    }

    /// Whether the entry says nothing.
    fn is_vain(&self) -> bool {
        let Self {
            lapp_name: _,
            target,
            incoming,
            outgoing,
        } = self;
        target.is_none() && incoming.is_none() && outgoing.is_none()
    }
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub struct LappSettings {
    #[serde(default, skip_serializing_if = "PermissionsSettings::is_empty")]
    pub permissions: PermissionsSettings,

    #[serde(default, skip_serializing_if = "NetworkSettings::is_empty")]
    pub network: NetworkSettings,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lapp_requests: Vec<LappRequestsSettings>,
}

impl LappSettings {
    /// The requirements of a manifest: [`Self::validate`], and no `target`, which is a decision of
    /// the user.
    pub fn validate_required(&self) -> Result<(), String> {
        self.validate()?;
        match self.lapp_requests.iter().find(|requests| requests.target.is_some()) {
            Some(requests) => Err(format!(
                "the manifest cannot choose the target of the requests to '{}': the user does",
                requests.lapp_name
            )),
            None => Ok(()),
        }
    }

    /// What the format allows but the platform cannot do.
    pub fn validate(&self) -> Result<(), String> {
        let front = &self.network.http.front.hosts;
        if front.has_methods() {
            return Err("the front hosts cannot have methods: the CSP of the lapp window does not limit them".into());
        }
        for requests in &self.lapp_requests {
            for rule in requests.incoming.iter().chain(&requests.outgoing).flatten() {
                rule.validate()?;
            }

            if let Some(target) = &requests.target
                && let Err(err) = LappName::validate(target)
            {
                return Err(format!(
                    "the lapp request target '{target}' is not a valid lapp name: {err}"
                ));
            }

            // One lapp of the manifest is one lapp on this device. The incoming rules do not count:
            // they are about the lapp of this device that has the name.
            if requests.is_outgoing()
                && let Some(other) = self.lapp_requests.iter().find(|other| {
                    other.is_outgoing() && other.lapp_name == requests.lapp_name && other.target() != requests.target()
                })
            {
                return Err(format!(
                    "the requests to '{}' have two targets: '{}' and '{}'",
                    requests.lapp_name,
                    requests.target(),
                    other.target()
                ));
            }
        }

        if front.has_networks() {
            return Err("the front hosts cannot be networks: the CSP of the lapp window cannot name them".into());
        }

        Ok(())
    }
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct LappManifestSettings {
    pub application: ApplicationSettings,
    pub required: LappSettings,
    pub database: Option<DatabaseSettings>,
}

impl LappManifestSettings {
    #[inline]
    pub fn title(&self) -> &str {
        &self.application.title
    }

    /// The version of the lapp, if the manifest has one.
    pub fn version(&self) -> Option<&str> {
        Some(self.application.version.as_str()).filter(|version| !version.is_empty())
    }

    pub fn database(&self) -> &DatabaseSettings {
        static DEFAULT: DatabaseSettings = DatabaseSettings::new();

        self.database.as_ref().unwrap_or(&DEFAULT)
    }

    pub fn into_database(self) -> DatabaseSettings {
        self.database.unwrap_or_default()
    }
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct LappUserSettings {
    pub application: ApplicationUserSettings,

    pub allowed: LappSettings,

    /// What the lapp was installed from; none for a lapp deployed by a build or unpacked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install: Option<install::InstallSettings>,

    #[serde(skip_serializing_if = "StateSettings::is_empty")]
    pub state: StateSettings,
}

impl LappUserSettings {
    /// The decisions about a lapp the user has not decided anything about yet: it is enabled and,
    /// if it requires to, may call its own backend, but has no other permission.
    pub fn new(manifest: &LappManifestSettings) -> Self {
        let mut settings = Self::default();
        // Nothing is known of a lapp without decisions — it may be a copy put under a name that was
        // used before — so its window starts on a clean origin.
        settings.application.clean_web_data = true;
        if manifest
            .required
            .permissions
            .front
            .contains(&FrontPermission::InvokeBack)
        {
            settings.allow_front(FrontPermission::InvokeBack);
        }
        settings
    }

    pub fn data_dir(&self, data_root: impl AsRef<Path>, lapp_name: impl AsRef<str>) -> PathBuf {
        let Some(data_dir) = &self.application.data_dir else {
            return data_root.as_ref().join(lapp_name.as_ref());
        };

        if data_dir.is_absolute() {
            data_dir.clone()
        } else {
            data_root.as_ref().join(lapp_name.as_ref()).join(data_dir)
        }
    }

    /// The permissions the lapp actually has: the required ones that are allowed or implicit.
    pub fn effective_permissions(&self, manifest: &LappManifestSettings) -> PermissionsSettings {
        let required = &manifest.required.permissions;
        PermissionsSettings {
            front: self
                .allowed
                .permissions
                .front_iter()
                .filter(|permission| permission.is_implicit() || required.front.contains(permission))
                .collect(),
            back: self
                .allowed
                .permissions
                .back_iter()
                .filter(|permission| permission.is_implicit() || required.back.contains(permission))
                .collect(),
        }
    }

    /// The hosts the lapp actually reaches over HTTP: those of the manifest that the user allows, for
    /// a half of the lapp that has the effective `http` permission.
    pub fn effective_http_hosts(&self, manifest: &LappManifestSettings) -> HttpHostsSettings {
        let permissions = self.effective_permissions(manifest);
        let requested = &manifest.required.network.http;
        let allowed = &self.allowed.network.http;

        HttpHostsSettings {
            front: if permissions.front.contains(&FrontPermission::Http) {
                EffectiveHosts::resolve(
                    &requested.front.hosts,
                    requested.front.user_hosts,
                    &HttpMethods::All,
                    &allowed.front.hosts,
                )
            } else {
                EffectiveHosts::default()
            },
            back: if permissions.back.contains(&BackPermission::Http) {
                EffectiveHosts::resolve(
                    &requested.back.hosts,
                    requested.back.user_hosts,
                    &requested.back.methods,
                    &allowed.back.hosts,
                )
            } else {
                EffectiveHosts::default()
            },
        }
    }

    /// Applies `query` and returns the part of it that has changed something.
    ///
    /// A change that cannot be made is refused as a whole, with the reason, and the decisions stay
    /// as they are: a permission, a host or an outgoing rule the manifest does not ask for, an entry
    /// or a rule that is not one. What is applied passes [`LappSettings::validate`], so the file it
    /// is saved to is read back.
    pub fn apply(&mut self, query: UpdateQuery, manifest: &LappManifestSettings) -> Result<UpdateQuery, String> {
        let mut changed = self.clone();
        let updated = changed.apply_parts(query, manifest)?;
        changed.allowed.validate()?;

        if updated.is_applied() {
            *self = changed;
        }
        Ok(updated)
    }

    fn apply_parts(&mut self, mut query: UpdateQuery, manifest: &LappManifestSettings) -> Result<UpdateQuery, String> {
        if let Some(enabled) = query.enabled {
            if self.enabled() != enabled {
                self.set_enabled(enabled);
            } else {
                query.enabled = None;
            }
        }

        if let Some(autoload) = query.autoload {
            if self.autoload() != autoload {
                self.set_autoload(autoload);
            } else {
                query.autoload = None;
            }
        }

        // An empty text is the one of the manifest.
        let text = |text: String| Some(text.trim().to_owned()).filter(|text| !text.is_empty());

        if let Some(title) = query.title.take().map(text)
            && self.application.title != title
        {
            query.title = Some(title.clone().unwrap_or_default());
            self.application.title = title;
        }

        if let Some(description) = query.description.take().map(text)
            && self.application.description != description
        {
            query.description = Some(description.clone().unwrap_or_default());
            self.application.description = description;
        }

        if let Some(tags) = query.tags.take() {
            let tags = tags.into_option().map(|tags| {
                let mut unique: Vec<String> = Vec::new();
                for tag in tags.iter().map(|tag| tag.trim()).filter(|tag| !tag.is_empty()) {
                    if !unique.iter().any(|known| known == tag) {
                        unique.push(tag.to_owned());
                    }
                }
                unique
            });

            if self.application.tags != tags {
                query.tags = Some(tags.clone().into());
                self.application.tags = tags;
            }
        }

        let asks_data_dir = query.data_dir.is_some();
        if let Some(data_dir) = query.data_dir.take() {
            let data_dir = data_dir.into_option();
            if data_dir.as_ref().is_some_and(|dir| dir.as_os_str().is_empty()) {
                return Err("the data directory is an empty path".into());
            }

            if self.application.data_dir != data_dir {
                query.data_dir = Some(data_dir.clone().into());
                self.application.data_dir = data_dir;
            }
        }

        // The version is of the data, so it is forgotten only when the data becomes another one.
        if query.reset_last_run_version {
            if !asks_data_dir {
                return Err("the version of the last run is reset only with a change of the data directory".into());
            }
            query.reset_last_run_version = query.data_dir.is_some() && self.state.last_run_version.take().is_some();
        }

        if let Some(clean_web_data) = query.clean_web_data {
            if self.application.clean_web_data != clean_web_data {
                self.application.clean_web_data = clean_web_data;
            } else {
                query.clean_web_data = None;
            }
        }

        // Zero is no limit.
        if let Some(call_timeout_ms) = query.call_timeout_ms {
            let call_timeout_ms = Some(call_timeout_ms).filter(|timeout| *timeout > 0);
            if self.application.call_timeout_ms != call_timeout_ms {
                self.application.call_timeout_ms = call_timeout_ms;
            } else {
                query.call_timeout_ms = None;
            }
        }

        if let Some(confirm_links) = query.confirm_links {
            if self.application.confirm_links != confirm_links {
                self.application.confirm_links = confirm_links;
            } else {
                query.confirm_links = None;
            }
        }

        if let Some(permission) = query.allow_permission {
            if !(permission.is_implicit() || manifest.required.permissions.contains(permission)) {
                return Err(format!(
                    "the manifest does not ask for the permission '{}'",
                    permission.as_str()
                ));
            }
            if !self.allow(permission) {
                query.allow_permission = None;
            }
        }

        if let Some(permission) = query.deny_permission
            && !self.deny(permission)
        {
            query.deny_permission = None;
        }

        if let Some(update) = &query.allow_http_host
            && !self.allow_http_host(update, manifest)?
        {
            query.allow_http_host = None;
        }

        if let Some(update) = &query.deny_http_host
            && !self.deny_http_host(update, manifest)?
        {
            query.deny_http_host = None;
        }

        if let Some(update) = &query.allow_lapp_request
            && !self.allow_lapp_request(update, manifest)?
        {
            query.allow_lapp_request = None;
        }

        if let Some(update) = &query.deny_lapp_request
            && !self.deny_lapp_request(update)
        {
            query.deny_lapp_request = None;
        }

        if let Some(update) = &query.lapp_request_target
            && !self.set_lapp_request_target(update, manifest)?
        {
            query.lapp_request_target = None;
        }

        Ok(query)
    }

    fn allowed_hosts_mut(&mut self, side: LappSide) -> &mut HttpHosts {
        match side {
            LappSide::Front => &mut self.allowed.network.http.front.hosts,
            LappSide::Back => &mut self.allowed.network.http.back.hosts,
        }
    }

    /// Allows the host entry of `update`, or replaces the one of the same host or network — or the
    /// one `update` names; `"all"` only if the manifest asks for any host. An entry outside of the
    /// manifest needs its `user_hosts`, and a front entry is a host without methods. Whether anything
    /// has changed; what cannot be allowed is refused, and nothing changes then.
    pub fn allow_http_host(
        &mut self,
        update: &HttpHostUpdate,
        manifest: &LappManifestSettings,
    ) -> Result<bool, String> {
        let (required_hosts, required_user_hosts) = manifest.required.network.http.hosts(update.side);
        let allowed_hosts = self.allowed_hosts_mut(update.side);

        // "all" of the user is any host with "all" or `user_hosts` of the manifest.
        let any_host = required_user_hosts || matches!(required_hosts, HttpHosts::All);

        let Some(entry) = &update.entry else {
            if !any_host {
                return Err("the manifest does not ask for any host".into());
            }
            if *allowed_hosts == HttpHosts::All {
                return Ok(false);
            }
            *allowed_hosts = HttpHosts::All;
            return Ok(true);
        };

        entry.check(update.side)?;
        let permitted = match required_hosts {
            HttpHosts::All => true,
            HttpHosts::List(asked) => {
                required_user_hosts || asked.iter().any(|asked| entry.target.is_within(&asked.target))
            },
        };
        if !permitted {
            return Err("the manifest does not ask for this host".into());
        }

        if *allowed_hosts == HttpHosts::All {
            // Any host has every entry already.
            if any_host {
                return Ok(false);
            }
            // "all" is every entry of the manifest: it turns into them only if one of them changes,
            // so that an unchanged "all" still takes the entries of a newer manifest.
            let HttpHosts::List(asked) = required_hosts else {
                return Ok(false);
            };
            if asked
                .iter()
                .any(|asked| asked.target.is_same(&entry.target) && asked == entry)
            {
                return Ok(false);
            }
            *allowed_hosts = required_hosts.clone();
        }
        let HttpHosts::List(entries) = allowed_hosts else {
            return Ok(false);
        };

        // The entry takes the place of another one, and of the one of its own host or network.
        if let Some(replaced) = &update.replaces
            && !replaced.target.is_same(&entry.target)
            && let Some(at) = entries
                .iter()
                .position(|allowed| allowed.target.is_same(&replaced.target))
        {
            entries[at] = entry.clone();
            let mut index = 0;
            entries.retain(|allowed| {
                index += 1;
                index - 1 == at || !allowed.target.is_same(&entry.target)
            });
            return Ok(true);
        }

        Ok(
            match entries.iter_mut().find(|allowed| allowed.target.is_same(&entry.target)) {
                Some(existing) if existing == entry => false,
                Some(existing) => {
                    *existing = entry.clone();
                    true
                },
                None => {
                    entries.push(entry.clone());
                    true
                },
            },
        )
    }

    /// Denies the host entry of `update` — the one of the same host or network — or `"all"`.
    /// Whether anything has changed. One host is not denied of any host, which is refused.
    pub fn deny_http_host(&mut self, update: &HttpHostUpdate, manifest: &LappManifestSettings) -> Result<bool, String> {
        let (requested, user_hosts) = manifest.required.network.http.hosts(update.side);
        let allowed = self.allowed_hosts_mut(update.side);

        let Some(entry) = &update.entry else {
            if *allowed != HttpHosts::All {
                return Ok(false);
            }
            *allowed = HttpHosts::new();
            return Ok(true);
        };

        if *allowed == HttpHosts::All {
            // One host is not denied of any host: "all" is to be denied as a whole then.
            let HttpHosts::List(asked) = requested else {
                return Err("any host is allowed: it is to be denied as a whole".into());
            };
            if user_hosts {
                return Err("any host is allowed: it is to be denied as a whole".into());
            }
            // "all" turns into the entries of the manifest only if one of them goes.
            if !asked.iter().any(|asked| asked.target.is_same(&entry.target)) {
                return Ok(false);
            }
            *allowed = requested.clone();
        }
        let HttpHosts::List(entries) = allowed else {
            return Ok(false);
        };

        let before = entries.len();
        entries.retain(|allowed| !allowed.target.is_same(&entry.target));
        Ok(entries.len() != before)
    }

    /// The rules of `direction` about the lapp `lapp_name`, in the entry that has such rules already,
    /// or in the first one about the lapp, or in a new one.
    fn lapp_request_rules_mut(&mut self, lapp_name: &str, direction: RequestDirection) -> &mut Vec<LappRequestRule> {
        let entries = &mut self.allowed.lapp_requests;
        let about = |entry: &LappRequestsSettings| entry.lapp_name == lapp_name;
        let has_rules = |entry: &LappRequestsSettings| match direction {
            RequestDirection::Incoming => entry.incoming.is_some(),
            RequestDirection::Outgoing => entry.is_outgoing(),
        };

        let at = entries
            .iter()
            .position(|entry| about(entry) && has_rules(entry))
            .or_else(|| entries.iter().position(about))
            .unwrap_or_else(|| {
                entries.push(LappRequestsSettings {
                    lapp_name: lapp_name.into(),
                    ..Default::default()
                });
                entries.len() - 1
            });
        entries[at].rules_mut(direction).get_or_insert_default()
    }

    /// Takes away the lists without rules and the entries that say nothing.
    fn tidy_lapp_requests(&mut self) {
        for entry in &mut self.allowed.lapp_requests {
            for rules in [&mut entry.incoming, &mut entry.outgoing] {
                if rules.as_ref().is_some_and(Vec::is_empty) {
                    *rules = None;
                }
            }
        }
        self.allowed.lapp_requests.retain(|entry| !entry.is_vain());
    }

    /// Allows the rule of `update`: an outgoing one as the manifest asks for it, an incoming one for a
    /// lapp of this device. Whether anything has changed.
    pub fn allow_lapp_request(
        &mut self,
        update: &LappRequestUpdate,
        manifest: &LappManifestSettings,
    ) -> Result<bool, String> {
        let LappRequestUpdate {
            direction,
            lapp_name,
            rule,
        } = update;
        let outgoing = *direction == RequestDirection::Outgoing;

        rule.validate()?;
        if rule.methods.is_empty() {
            return Err(format!("the lapp request '{}' has no methods", rule.request));
        }
        if outgoing {
            if !lapp_request_rules(&manifest.required.lapp_requests, lapp_name, true).any(|asked| asked == rule) {
                return Err(format!(
                    "the manifest does not ask for the request '{}' to '{lapp_name}'",
                    rule.request
                ));
            }
        } else if let Err(err) = LappName::validate(lapp_name) {
            return Err(format!("the caller '{lapp_name}' is not a valid lapp name: {err}"));
        }

        if lapp_request_rules(&self.allowed.lapp_requests, lapp_name, outgoing).any(|allowed| allowed == rule) {
            return Ok(false);
        }
        self.lapp_request_rules_mut(lapp_name, *direction).push(rule.clone());
        Ok(true)
    }

    /// Denies the rule of `update`; an outgoing one with every allowed rule that lets its requests
    /// through. Whether anything has changed.
    pub fn deny_lapp_request(&mut self, update: &LappRequestUpdate) -> bool {
        let LappRequestUpdate {
            direction,
            lapp_name,
            rule,
        } = update;
        let outgoing = *direction == RequestDirection::Outgoing;
        let mut changed = false;

        for entry in &mut self.allowed.lapp_requests {
            if entry.lapp_name == *lapp_name
                && let Some(rules) = entry.rules_mut(*direction)
            {
                let before = rules.len();
                rules.retain(|allowed| !(allowed == rule || outgoing && allowed.covers(rule)));
                changed |= rules.len() != before;
            }
        }

        if changed {
            self.tidy_lapp_requests();
        }
        changed
    }

    /// Binds the lapp `lapp_name` of the manifest to a lapp of this device, in every entry about the
    /// requests to it. Whether anything has changed.
    pub fn set_lapp_request_target(
        &mut self,
        update: &LappTargetUpdate,
        manifest: &LappManifestSettings,
    ) -> Result<bool, String> {
        let lapp_name = update.lapp_name.as_str();
        let target = update.target.as_deref().filter(|target| *target != lapp_name);

        if let Some(target) = target
            && let Err(err) = LappName::validate(target)
        {
            return Err(format!(
                "the lapp request target '{target}' is not a valid lapp name: {err}"
            ));
        }

        let mut bound = false;
        let mut changed = false;
        for entry in &mut self.allowed.lapp_requests {
            if entry.lapp_name == lapp_name && entry.is_outgoing() {
                bound = true;
                if entry.target.as_deref() != target {
                    entry.target = target.map(Into::into);
                    changed = true;
                }
            }
        }

        if !bound {
            let asked = manifest
                .required
                .lapp_requests
                .iter()
                .any(|asked| asked.lapp_name == lapp_name);
            if !asked {
                return Err(format!("the manifest does not ask for requests to '{lapp_name}'"));
            }
            if let Some(target) = target {
                self.allowed.lapp_requests.push(LappRequestsSettings {
                    lapp_name: lapp_name.into(),
                    target: Some(target.into()),
                    ..Default::default()
                });
                changed = true;
            }
        }

        if changed {
            self.tidy_lapp_requests();
        }
        Ok(changed)
    }

    /// The local name of the lapp the frontend of this lapp, of `manifest`, sends `method path` to,
    /// when it asks for the lapp `lapp_name` of its manifest: if it has `lapps_outgoing`, and both the
    /// manifest and the user have a rule of it. The lapp is the `target` the user has chosen, or the
    /// one of the same name.
    pub fn outgoing_target(
        &self,
        manifest: &LappManifestSettings,
        lapp_name: &str,
        method: &str,
        path: &str,
    ) -> Option<&str> {
        let permitted = self
            .effective_permissions(manifest)
            .front
            .contains(&FrontPermission::LappsOutgoing)
            && lapp_request_rules(&manifest.required.lapp_requests, lapp_name, true)
                .any(|rule| rule.matches(method, path));

        if !permitted {
            return None;
        }

        self.allowed
            .lapp_requests
            .iter()
            .filter(|requests| requests.lapp_name == lapp_name)
            .find(|requests| {
                requests
                    .outgoing
                    .iter()
                    .flatten()
                    .any(|rule| rule.matches(method, path))
            })
            .map(LappRequestsSettings::target)
    }

    /// Whether this lapp, of `manifest`, takes `method path` from the lapp `caller`: its backend has
    /// `lapps_incoming`, which the user gives without the manifest, and the user has a rule of it.
    pub fn allows_incoming(&self, manifest: &LappManifestSettings, caller: &str, method: &str, path: &str) -> bool {
        self.effective_permissions(manifest)
            .back
            .contains(&BackPermission::LappsIncoming)
            && lapp_request_rules(&self.allowed.lapp_requests, caller, false).any(|rule| rule.matches(method, path))
    }

    pub fn is_allowed(&self, permission: Permission) -> bool {
        self.allowed.permissions.contains(permission)
    }

    pub fn allow(&mut self, permission: Permission) -> bool {
        match permission {
            Permission::Front(permission) => self.allow_front(permission),
            Permission::Back(permission) => self.allow_back(permission),
        }
    }

    pub fn deny(&mut self, permission: Permission) -> bool {
        match permission {
            Permission::Front(permission) => self.deny_front(permission),
            Permission::Back(permission) => self.deny_back(permission),
        }
    }

    #[inline]
    pub fn title(&self) -> &str {
        self.application.title.as_deref().unwrap_or_default()
    }

    #[inline]
    pub fn enabled(&self) -> bool {
        self.application.enabled
    }

    #[inline]
    pub fn set_enabled(&mut self, enabled: bool) {
        self.application.enabled = enabled;
    }

    #[inline]
    pub fn switch_enabled(&mut self) {
        self.set_enabled(!self.enabled());
    }

    #[inline]
    pub fn autoload(&self) -> bool {
        self.application.autoload
    }

    #[inline]
    pub fn set_autoload(&mut self, autoload: bool) {
        self.application.autoload = autoload;
    }

    #[inline]
    pub fn switch_autoload(&mut self) {
        self.set_autoload(!self.autoload());
    }

    pub fn is_front_allowed(&self, permission: FrontPermission) -> bool {
        self.allowed.permissions.front.contains(&permission)
    }

    pub fn is_back_allowed(&self, permission: BackPermission) -> bool {
        self.allowed.permissions.back.contains(&permission)
    }

    pub fn allow_front(&mut self, permission: FrontPermission) -> bool {
        if !self.is_front_allowed(permission) {
            self.allowed.permissions.front.push(permission);
            true
        } else {
            false
        }
    }

    pub fn allow_back(&mut self, permission: BackPermission) -> bool {
        if !self.is_back_allowed(permission) {
            self.allowed.permissions.back.push(permission);
            true
        } else {
            false
        }
    }

    pub fn deny_front(&mut self, permission: FrontPermission) -> bool {
        let index = self
            .allowed
            .permissions
            .front
            .iter()
            .position(|allowed| *allowed == permission);
        if let Some(index) = index {
            self.allowed.permissions.front.remove(index);
            true
        } else {
            false
        }
    }

    pub fn deny_back(&mut self, permission: BackPermission) -> bool {
        let index = self
            .allowed
            .permissions
            .back
            .iter()
            .position(|allowed| *allowed == permission);
        if let Some(index) = index {
            self.allowed.permissions.back.remove(index);
            true
        } else {
            false
        }
    }
}

/// What the backend of a lapp is doing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, FromRepr)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum BackState {
    #[default]
    Stopped,

    Starting,

    /// Started and waiting for a request.
    Running,

    /// In a call.
    Busy,
}

/// What the launcher shows of a registered lapp.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LappInfo {
    pub name: LappNameOwned,

    pub manifest_settings: LappManifestSettings,

    pub user_settings: LappUserSettings,

    /// Whether the lapp has a backend: without one it is a frontend only, never running.
    #[serde(default)]
    pub has_backend: bool,

    pub is_running: bool,

    #[serde(default)]
    pub back_state: BackState,

    /// How long the call in progress has been running.
    #[serde(default)]
    pub busy_ms: Option<u64>,

    /// Whether a stop of the backend waits for the calls before it.
    #[serde(default)]
    pub is_stopping: bool,

    /// The fingerprint of the key of the publisher, for show; none for an unsigned lapp.
    #[serde(default)]
    pub publisher_fingerprint: Option<String>,

    /// Whether the lapp has a frontend: a window can be opened for it.
    #[serde(default)]
    pub has_frontend: bool,

    /// Whether the lapp has an icon, `icon.png` next to its manifest.
    #[serde(default)]
    pub has_icon: bool,

    /// The data directory of the lapp as it is in effect: the one of the user, or the default one.
    #[serde(default)]
    pub data_dir: PathBuf,
}

impl LappInfo {
    /// The lapp as far as its identity goes.
    pub fn installed(&self) -> install::InstalledLapp<'_> {
        install::InstalledLapp {
            name: &self.name,
            install: self.user_settings.install.as_ref(),
            manifest_id: self.manifest_settings.application.id.as_deref(),
            manifest_version: &self.manifest_settings.application.version,
        }
    }

    /// The title of the lapp: the user's one, else the manifest one, else the lapp name.
    pub fn title(&self) -> &str {
        [self.user_settings.title(), self.manifest_settings.title()]
            .into_iter()
            .find(|title| !title.is_empty())
            .unwrap_or(&self.name)
    }

    /// The description of the lapp: the user's one, else the manifest one.
    pub fn description(&self) -> Option<&str> {
        [
            &self.user_settings.application.description,
            &self.manifest_settings.application.description,
        ]
        .into_iter()
        .find_map(|description| description.as_deref().filter(|description| !description.is_empty()))
    }

    /// The tags of the lapp: those of the user — no tags, if the user says so — else the manifest ones.
    pub fn tags(&self) -> &[String] {
        self.user_settings
            .application
            .tags
            .as_deref()
            .or(self.manifest_settings.application.tags.as_deref())
            .unwrap_or_default()
    }

    pub fn effective_permissions(&self) -> PermissionsSettings {
        self.user_settings.effective_permissions(&self.manifest_settings)
    }

    pub fn effective_http_hosts(&self) -> HttpHostsSettings {
        self.user_settings.effective_http_hosts(&self.manifest_settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lapp_settings(front: &[FrontPermission], back: &[BackPermission]) -> LappManifestSettings {
        LappManifestSettings {
            application: ApplicationSettings {
                title: "Test".into(),
                description: Some("A test lapp".into()),
                ..Default::default()
            },
            required: LappSettings {
                permissions: PermissionsSettings {
                    front: front.to_vec(),
                    back: back.to_vec(),
                },
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn hosts(hosts: &[&str]) -> HttpHosts {
        HttpHosts::List(hosts.iter().map(|&host| host.into()).collect())
    }

    #[cfg(feature = "io")]
    #[test]
    fn http_methods_parse_and_allow() {
        #[derive(Deserialize)]
        struct Methods {
            methods: HttpMethods,
        }

        let listed: Methods =
            toml::from_str(r#"methods = ["get", "put", "delete", "patch", "head", "options"]"#).unwrap();
        assert!(listed.methods.allows("GET"));
        assert!(listed.methods.allows("patch"));
        assert!(!listed.methods.allows("POST"));

        let all: Methods = toml::from_str(r#"methods = "all""#).unwrap();
        assert!(all.methods.allows("TRACE"));
        assert!(!HttpMethods::List(Vec::new()).allows("GET"));
    }

    fn effective(entries: &[(&str, HttpMethods)]) -> EffectiveHosts {
        EffectiveHosts::List(
            entries
                .iter()
                .map(|(host, methods)| EffectiveHost {
                    target: HostTarget::Host((*host).into()),
                    methods: methods.clone(),
                })
                .collect(),
        )
    }

    fn methods(methods: &[HttpMethod]) -> HttpMethods {
        HttpMethods::List(methods.to_vec())
    }

    fn entry(host: &str, entry_methods: &[HttpMethod]) -> HttpHostEntry {
        HttpHostEntry {
            target: HostTarget::Host(host.into()),
            methods: Some(methods(entry_methods)),
        }
    }

    #[cfg(feature = "io")]
    #[test]
    fn host_entries_parse_as_strings_tables_and_all() {
        #[derive(Deserialize, Serialize)]
        struct Hosts {
            hosts: HttpHosts,
        }

        let mixed: Hosts =
            toml::from_str(r#"hosts = ["api.org", { host = "up.org", methods = ["post"] }, { host = "x.org" }]"#)
                .unwrap();
        assert_eq!(
            mixed.hosts,
            HttpHosts::List(vec![
                "api.org".into(),
                entry("up.org", &[HttpMethod::Post]),
                "x.org".into()
            ])
        );
        assert_eq!(
            toml::to_string(&mixed).unwrap(),
            "hosts = [\"api.org\", { host = \"up.org\", methods = [\"post\"] }, \"x.org\"]\n"
        );

        let all: Hosts = toml::from_str(r#"hosts = "all""#).unwrap();
        assert_eq!(all.hosts, HttpHosts::All);
    }

    #[cfg(feature = "io")]
    #[test]
    fn effective_host_is_always_a_table() {
        #[derive(Deserialize, Serialize)]
        struct Hosts {
            hosts: Vec<EffectiveHost>,
        }

        let hosts = Hosts {
            hosts: vec![EffectiveHost {
                target: HostTarget::Host("api.org".into()),
                methods: HttpMethods::All,
            }],
        };
        let written = toml::to_string(&hosts).unwrap();
        assert_eq!(written, "[[hosts]]\nhost = \"api.org\"\nmethods = \"all\"\n");
        assert_eq!(toml::from_str::<Hosts>(&written).unwrap().hosts, hosts.hosts);
    }

    fn net(network: &str, ports: Option<&[u16]>, entry_methods: Option<&[HttpMethod]>) -> HttpHostEntry {
        HttpHostEntry {
            target: HostTarget::Network {
                network: network.parse().unwrap(),
                ports: ports.map(<[u16]>::to_vec),
            },
            methods: entry_methods.map(methods),
        }
    }

    fn effective_net(network: &str, ports: Option<&[u16]>, effective_methods: HttpMethods) -> EffectiveHost {
        EffectiveHost {
            target: HostTarget::Network {
                network: network.parse().unwrap(),
                ports: ports.map(<[u16]>::to_vec),
            },
            methods: effective_methods,
        }
    }

    #[cfg(feature = "io")]
    #[test]
    fn network_entries_parse() {
        #[derive(Deserialize, Serialize)]
        struct Hosts {
            hosts: HttpHosts,
        }

        let parsed: Hosts = toml::from_str(
            r#"hosts = [{ network = "lan", ports = [80, 8080], methods = ["get"] }, { network = "fd00::/8" }, { network = "loopback" }]"#,
        )
        .unwrap();
        assert_eq!(
            parsed.hosts,
            HttpHosts::List(vec![
                net("lan", Some(&[80, 8080]), Some(&[HttpMethod::Get])),
                net("fd00::/8", None, None),
                net("loopback", None, None),
            ])
        );
        let written = toml::to_string(&parsed).unwrap();
        assert_eq!(toml::from_str::<Hosts>(&written).unwrap().hosts, parsed.hosts);

        for invalid in [
            r#"hosts = [{ network = "192.168.1.0/33" }]"#,
            r#"hosts = [{ network = "lan", host = "a.org" }]"#,
            r#"hosts = [{ host = "a.org", ports = [80] }]"#,
            r#"hosts = [{ ports = [80] }]"#,
        ] {
            assert!(toml::from_str::<Hosts>(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn front_hosts_are_not_networks() {
        let mut settings = LappSettings::default();
        settings.network.http.front.hosts = HttpHosts::List(vec![net("lan", None, None)]);
        assert!(settings.validate().unwrap_err().contains("networks"));

        settings.network.http.front.hosts = HttpHosts::new();
        settings.network.http.back.hosts = HttpHosts::List(vec![net("lan", None, None)]);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn user_networks_lie_inside_those_of_the_manifest() {
        use HttpMethod::*;

        let requested = HttpHosts::List(vec![net("lan", Some(&[80, 8080]), Some(&[Get, Post]))]);
        let default = methods(&[Get]);
        let resolve = |user_hosts, allowed: Vec<HttpHostEntry>| {
            EffectiveHosts::resolve(&requested, user_hosts, &default, &HttpHosts::List(allowed))
        };

        // A subnet of the manifest network takes its ports and narrows its methods.
        assert_eq!(
            resolve(false, vec![net("192.168.1.0/24", None, Some(&[Get, Delete]))]),
            EffectiveHosts::List(vec![effective_net(
                "192.168.1.0/24",
                Some(&[80, 8080]),
                methods(&[Get])
            )])
        );
        assert_eq!(
            resolve(false, vec![net("192.168.1.0/24", Some(&[8080]), None)]),
            EffectiveHosts::List(vec![effective_net(
                "192.168.1.0/24",
                Some(&[8080]),
                methods(&[Get, Post])
            )])
        );

        // Outside of the manifest network or its ports: only with `user_hosts`, with the default
        // methods.
        for outside in [net("127.0.0.0/8", None, None), net("10.0.0.0/8", Some(&[22]), None)] {
            assert!(resolve(false, vec![outside.clone()]).is_empty(), "{outside:?}");
            let EffectiveHosts::List(hosts) = resolve(true, vec![outside.clone()]) else {
                panic!("not a list");
            };
            assert_eq!(hosts[0].methods, default, "{outside:?}");
        }

        // "all" of the user is the network of the manifest as it is.
        assert_eq!(
            EffectiveHosts::resolve(&requested, false, &default, &HttpHosts::All),
            EffectiveHosts::List(vec![effective_net("lan", Some(&[80, 8080]), methods(&[Get, Post]))])
        );
    }

    #[test]
    fn front_hosts_have_no_methods() {
        let mut settings = LappSettings::default();
        settings.network.http.front.hosts = HttpHosts::List(vec!["api.org".into()]);
        assert!(settings.validate().is_ok());

        settings.network.http.front.hosts = HttpHosts::List(vec![entry("api.org", &[HttpMethod::Get])]);
        assert!(settings.validate().unwrap_err().contains("CSP"));
    }

    #[test]
    fn effective_hosts_are_the_allowed_of_the_requested_with_narrowed_methods() {
        use HttpMethod::*;

        let requested = HttpHosts::List(vec!["a.org".into(), entry("b.org", &[Get, Post])]);
        let default = methods(&[Get]);
        let resolve =
            |user_hosts, allowed: &HttpHosts| EffectiveHosts::resolve(&requested, user_hosts, &default, allowed);

        // "all" of the user is every host of the manifest, and any host with `user_hosts`, the entries
        // of the manifest keeping their methods.
        let all = effective(&[("a.org", methods(&[Get])), ("b.org", methods(&[Get, Post]))]);
        assert_eq!(resolve(false, &HttpHosts::All), all);
        let EffectiveHosts::List(entries) = all else {
            panic!("not a list");
        };
        assert_eq!(resolve(true, &HttpHosts::All), EffectiveHosts::All {
            methods: methods(&[Get]),
            entries,
        });

        let allowed = HttpHosts::List(vec!["B.org".into(), entry("a.org", &[Post]), "c.org".into()]);
        assert_eq!(
            resolve(false, &allowed),
            effective(&[("B.org", methods(&[Get, Post])), ("a.org", methods(&[]))])
        );
        assert_eq!(
            resolve(true, &allowed),
            effective(&[
                ("B.org", methods(&[Get, Post])),
                ("a.org", methods(&[])),
                ("c.org", methods(&[Get]))
            ])
        );

        let narrowed = HttpHosts::List(vec![entry("b.org", &[Post, Delete])]);
        assert_eq!(resolve(false, &narrowed), effective(&[("b.org", methods(&[Post]))]));
        assert!(resolve(false, &HttpHosts::new()).is_empty());

        // "all" of the manifest lets the user name any host, and "all" itself.
        let any = |allowed: &HttpHosts| EffectiveHosts::resolve(&HttpHosts::All, false, &default, allowed);
        assert_eq!(any(&HttpHosts::All), EffectiveHosts::All {
            methods: methods(&[Get]),
            entries: Vec::new(),
        });
        assert_eq!(
            any(&HttpHosts::List(vec!["z.org".into()])),
            effective(&[("z.org", methods(&[Get]))])
        );
    }

    #[test]
    fn effective_http_hosts_need_the_permission_and_the_user_choice() {
        let mut manifest = lapp_settings(&[FrontPermission::Http], &[BackPermission::Http]);
        manifest.required.network = NetworkSettings {
            http: HttpSettings {
                front: FrontHttpSettings {
                    hosts: hosts(&["cdn.org", "api.org"]),
                    ..FrontHttpSettings::new()
                },
                back: BackHttpSettings {
                    hosts: HttpHosts::All,
                    ..BackHttpSettings::new()
                },
            },
            ..NetworkSettings::new()
        };

        let mut user = LappUserSettings::new(&manifest);
        assert_eq!(user.effective_http_hosts(&manifest), HttpHostsSettings::default());

        user.allow_front(FrontPermission::Http);
        user.allowed.network.http = HttpSettings {
            front: FrontHttpSettings {
                hosts: hosts(&["api.org", "other.org"]),
                ..FrontHttpSettings::new()
            },
            back: BackHttpSettings {
                hosts: hosts(&["any.org"]),
                ..BackHttpSettings::new()
            },
        };
        assert_eq!(user.effective_http_hosts(&manifest), HttpHostsSettings {
            front: effective(&[("api.org", HttpMethods::All)]),
            back: EffectiveHosts::default(),
        });

        user.allow_back(BackPermission::Http);
        assert_eq!(
            user.effective_http_hosts(&manifest).back,
            effective(&[("any.org", HttpMethods::All)])
        );

        // The front hosts the user adds go only with `user_hosts` of the manifest.
        manifest.required.network.http.front.user_hosts = true;
        assert_eq!(
            user.effective_http_hosts(&manifest).front,
            effective(&[("api.org", HttpMethods::All), ("other.org", HttpMethods::All)])
        );
    }

    #[test]
    fn initial_user_settings() {
        let user = LappUserSettings::new(&lapp_settings(&[FrontPermission::InvokeBack], &[
            BackPermission::Database,
        ]));
        assert!(user.enabled());
        assert!(!user.autoload());
        // The title and the description stay those of the manifest, whatever it becomes.
        assert_eq!(user.application.title, None);
        assert_eq!(user.application.description, None);
        assert_eq!(user.allowed.permissions, PermissionsSettings {
            front: vec![FrontPermission::InvokeBack],
            back: vec![],
        });

        let user = LappUserSettings::new(&lapp_settings(&[], &[]));
        assert_eq!(user.allowed.permissions, PermissionsSettings::default());
    }

    #[cfg(feature = "io")]
    #[test]
    fn lapp_requests_need_the_caller_manifest_and_both_users() {
        let caller: LappManifestSettings = toml::from_str(
            r#"
            [required.permissions]
            front = ["lapps_outgoing"]

            [[required.lapp_requests]]
            lapp_name = "todo"
            outgoing = [{ methods = ["get", "post"], request = "/api/*" }]
            "#,
        )
        .unwrap();
        let mut caller_user: LappUserSettings = toml::from_str(
            r#"
            [allowed.permissions]
            front = ["lapps_outgoing"]

            [[allowed.lapp_requests]]
            lapp_name = "todo"
            outgoing = [{ request = "/api/*" }]
            "#,
        )
        .unwrap();
        assert!(caller_user.outgoing_target(&caller, "todo", "POST", "/api/add") == Some("todo"));
        // Not in the manifest: another method, path or lapp.
        assert!(
            caller_user
                .outgoing_target(&caller, "todo", "DELETE", "/api/add")
                .is_none()
        );
        assert!(caller_user.outgoing_target(&caller, "todo", "GET", "/other").is_none());
        assert!(
            caller_user
                .outgoing_target(&caller, "echo", "GET", "/api/list")
                .is_none()
        );

        // Without the user rule, or without `lapps_outgoing`.
        let rules = std::mem::take(&mut caller_user.allowed.lapp_requests);
        assert!(
            caller_user
                .outgoing_target(&caller, "todo", "GET", "/api/list")
                .is_none()
        );
        caller_user.allowed.lapp_requests = rules;
        caller_user.deny_front(FrontPermission::LappsOutgoing);
        assert!(
            caller_user
                .outgoing_target(&caller, "todo", "GET", "/api/list")
                .is_none()
        );

        // The called one: nothing in its manifest, the user decides.
        let called = LappManifestSettings::default();
        let mut called_user: LappUserSettings = toml::from_str(
            r#"
            [allowed.permissions]
            back = ["lapps_incoming"]

            [[allowed.lapp_requests]]
            lapp_name = "todomvc"
            incoming = [{ methods = ["get"], request = "/api/list" }]
            "#,
        )
        .unwrap();
        assert!(called_user.allows_incoming(&called, "todomvc", "GET", "/api/list"));
        assert!(!called_user.allows_incoming(&called, "todomvc", "POST", "/api/list"));
        assert!(!called_user.allows_incoming(&called, "todomvc", "GET", "/api/list/x"));
        assert!(!called_user.allows_incoming(&called, "other", "GET", "/api/list"));
        called_user.deny_back(BackPermission::LappsIncoming);
        assert!(!called_user.allows_incoming(&called, "todomvc", "GET", "/api/list"));
    }

    #[cfg(feature = "io")]
    #[test]
    fn lapp_request_target_is_a_decision_of_the_user() {
        let caller: LappManifestSettings = toml::from_str(
            r#"
            [required.permissions]
            front = ["lapps_outgoing"]

            [[required.lapp_requests]]
            lapp_name = "todo"
            outgoing = [{ request = "/api/*" }]
            "#,
        )
        .unwrap();
        let caller_user = |target: &str| -> LappUserSettings {
            toml::from_str(&format!(
                r#"
                [allowed.permissions]
                front = ["lapps_outgoing"]

                [[allowed.lapp_requests]]
                lapp_name = "todo"
                {target}
                outgoing = [{{ request = "/api/*" }}]
                "#
            ))
            .unwrap()
        };

        assert_eq!(
            caller_user("").outgoing_target(&caller, "todo", "GET", "/api/list"),
            Some("todo")
        );
        let bound = caller_user(r#"target = "todo-2""#);
        assert_eq!(
            bound.outgoing_target(&caller, "todo", "GET", "/api/list"),
            Some("todo-2")
        );
        // The local name is not what the manifest asks for.
        assert_eq!(bound.outgoing_target(&caller, "todo-2", "GET", "/api/list"), None);
        assert!(bound.allowed.validate().is_ok());

        // Not a lapp name, two targets of one lapp, a target in the manifest.
        assert!(caller_user(r#"target = "Todo 2""#).allowed.validate().is_err());
        let mut two = bound.allowed.clone();
        two.lapp_requests.push(LappRequestsSettings {
            lapp_name: "todo".into(),
            target: Some("todo-3".into()),
            incoming: None,
            outgoing: None,
        });
        assert!(two.validate().unwrap_err().contains("two targets"));
        assert!(caller.required.validate_required().is_ok());
        assert!(bound.allowed.validate_required().unwrap_err().contains("the user does"));
    }

    #[test]
    fn lapp_request_paths_are_checked() {
        let mut settings = LappSettings::default();
        for (request, valid) in [
            ("/api/*", true),
            ("/api/list", true),
            ("todo/*", false),
            ("/to*do/*", false),
            ("/todo/**", false),
        ] {
            settings.lapp_requests = vec![LappRequestsSettings {
                lapp_name: "todo".into(),
                target: None,
                incoming: None,
                outgoing: Some(vec![LappRequestRule {
                    methods: HttpMethods::All,
                    request: request.into(),
                }]),
            }];
            assert_eq!(settings.validate().is_ok(), valid, "{request}");
        }
    }

    #[test]
    fn effective_permissions() {
        let manifest = lapp_settings(&[FrontPermission::InvokeBack], &[
            BackPermission::Database,
            BackPermission::Http,
        ]);
        let mut user = LappUserSettings::default();
        // Not asked for: `lapps_outgoing` needs the manifest, `lapps_incoming` is implicit.
        user.allow_front(FrontPermission::LappsOutgoing);
        user.allow_front(FrontPermission::Http);
        user.allow_back(BackPermission::Database);
        user.allow_back(BackPermission::Tcp);
        user.allow_back(BackPermission::LappsIncoming);

        assert_eq!(user.effective_permissions(&manifest), PermissionsSettings {
            front: vec![],
            back: vec![BackPermission::Database, BackPermission::LappsIncoming],
        });
    }

    #[test]
    fn call_timeout_is_set_and_unset_by_zero() {
        let manifest = lapp_settings(&[], &[]);
        let mut user = LappUserSettings::new(&manifest);

        let set = UpdateQuery::new("test").call_timeout_ms(500);
        assert_eq!(user.apply(set.clone(), &manifest).unwrap(), set);
        assert_eq!(user.application.call_timeout_ms, Some(500));
        assert!(!user.apply(set, &manifest).unwrap().is_applied());

        let unset = UpdateQuery::new("test").call_timeout_ms(0);
        assert!(user.apply(unset.clone(), &manifest).unwrap().is_applied());
        assert_eq!(user.application.call_timeout_ms, None);
        assert!(!user.apply(unset, &manifest).unwrap().is_applied());
    }

    #[test]
    fn links_are_confirmed_unless_the_user_says_otherwise() {
        let manifest = lapp_settings(&[FrontPermission::OpenLinks], &[]);
        let mut user = LappUserSettings::new(&manifest);

        // Asked from the start, which the file does not say; the permission is not given by itself.
        assert!(user.application.confirm_links);
        assert!(!user.is_front_allowed(FrontPermission::OpenLinks));
        assert!(!toml::to_string(&user).unwrap().contains("confirm_links"));
        let read: LappUserSettings = toml::from_str("[application]\nenabled = true\n").unwrap();
        assert!(read.application.confirm_links);

        let unset = UpdateQuery::new("test").confirm_links(false);
        assert_eq!(user.apply(unset.clone(), &manifest).unwrap(), unset);
        assert!(!user.application.confirm_links);
        assert!(!user.apply(unset, &manifest).unwrap().is_applied());

        // The file says it, and is read back.
        let saved = toml::to_string(&user).unwrap();
        assert!(saved.contains("confirm_links = false"), "{saved}");
        let read: LappUserSettings = toml::from_str(&saved).unwrap();
        assert!(!read.application.confirm_links);

        let set = UpdateQuery::new("test").confirm_links(true);
        assert!(user.apply(set.clone(), &manifest).unwrap().is_applied());
        assert!(user.application.confirm_links);
        assert!(!user.apply(set, &manifest).unwrap().is_applied());

        // The permission is given as the manifest asks for it, and only then.
        let allow = UpdateQuery::new("test").allow_permission(FrontPermission::OpenLinks);
        assert!(user.apply(allow.clone(), &manifest).unwrap().is_applied());
        assert!(
            user.effective_permissions(&manifest)
                .front
                .contains(&FrontPermission::OpenLinks)
        );
        let mut other = LappUserSettings::new(&lapp_settings(&[], &[]));
        assert!(other.apply(allow, &lapp_settings(&[], &[])).is_err());
    }

    #[test]
    fn microphone_and_camera_are_given_only_as_the_manifest_asks_for_them() {
        for (permission, name, other) in [
            (FrontPermission::Microphone, "microphone", FrontPermission::Camera),
            (FrontPermission::Camera, "camera", FrontPermission::Microphone),
        ] {
            assert_eq!(permission.as_str(), name);
            assert!(!permission.is_implicit());

            let manifest: LappManifestSettings = toml::from_str(&format!(
                "[application]\n[required.permissions]\nfront = [\"{name}\"]\n"
            ))
            .unwrap();
            assert_eq!(manifest.required.permissions.front, [permission]);
            let mut user = LappUserSettings::new(&manifest);
            let effective = |user: &LappUserSettings, manifest: &LappManifestSettings| {
                user.effective_permissions(manifest).front.contains(&permission)
            };

            // Not given by the manifest alone.
            assert!(!user.is_front_allowed(permission) && !effective(&user, &manifest));

            // Applied, and unchanged when asked again; the file says it.
            let allow = UpdateQuery::new("test").allow_permission(permission);
            assert_eq!(user.apply(allow.clone(), &manifest).unwrap(), allow);
            assert!(effective(&user, &manifest));
            assert!(!user.apply(allow.clone(), &manifest).unwrap().is_applied());
            let saved = toml::to_string(&user).unwrap();
            assert!(saved.contains(&format!("\"{name}\"")), "{saved}");
            let read: LappUserSettings = toml::from_str(&saved).unwrap();
            assert!(read.is_front_allowed(permission));

            // One device is not the other: that one is refused, the manifest does not ask for it.
            assert!(
                user.clone()
                    .apply(UpdateQuery::new("test").allow_permission(other), &manifest)
                    .is_err()
            );
            assert!(!user.effective_permissions(&manifest).front.contains(&other));

            // Given, but the manifest asks for it no more: not in effect.
            assert!(!effective(&user, &lapp_settings(&[], &[])));

            let deny = UpdateQuery::new("test").deny_permission(permission);
            assert_eq!(user.apply(deny.clone(), &manifest).unwrap(), deny);
            assert!(!effective(&user, &manifest));
            assert!(!user.apply(deny, &manifest).unwrap().is_applied());

            // Refused to a lapp whose manifest does not ask for it.
            let manifest = lapp_settings(&[], &[]);
            let mut other = LappUserSettings::new(&manifest);
            assert!(other.apply(allow, &manifest).is_err());
            assert!(!other.is_front_allowed(permission));
        }
    }

    #[test]
    fn apply_update() {
        let manifest = lapp_settings(&[FrontPermission::InvokeBack], &[BackPermission::Database]);
        let mut user = LappUserSettings::new(&manifest);

        let query = UpdateQuery::new("test")
            .enabled(true)
            .autoload(true)
            .allow_permission(BackPermission::Database)
            .deny_permission(FrontPermission::InvokeBack);
        assert_eq!(
            user.apply(query, &manifest).unwrap(),
            UpdateQuery::new("test")
                .autoload(true)
                .allow_permission(BackPermission::Database)
                .deny_permission(FrontPermission::InvokeBack)
        );
        assert!(user.autoload());
        assert!(user.is_back_allowed(BackPermission::Database));
        assert!(!user.is_front_allowed(FrontPermission::InvokeBack));

        let query = UpdateQuery::new("test")
            .allow_permission(BackPermission::Database)
            .deny_permission(BackPermission::Tcp);
        assert!(!user.apply(query, &manifest).unwrap().is_applied());
    }

    #[test]
    fn allow_only_required_or_implicit() {
        let manifest = lapp_settings(&[], &[]);
        let mut user = LappUserSettings::new(&manifest);

        // Refused as a whole: what goes with it is not applied either.
        let refused = user.apply(
            UpdateQuery::new("test")
                .autoload(true)
                .allow_permission(BackPermission::Http),
            &manifest,
        );
        assert!(refused.unwrap_err().contains("'http'"));
        assert!(!user.is_back_allowed(BackPermission::Http) && !user.autoload());

        // What is not asked for any more can still be taken back.
        user.allow_back(BackPermission::Http);
        let denied = user.apply(
            UpdateQuery::new("test").deny_permission(BackPermission::Http),
            &manifest,
        );
        assert!(denied.unwrap().is_applied() && !user.is_back_allowed(BackPermission::Http));

        let updated = user
            .apply(
                UpdateQuery::new("test").allow_permission(BackPermission::LappsIncoming),
                &manifest,
            )
            .unwrap();
        assert_eq!(updated.allow_permission, Some(BackPermission::LappsIncoming.into()));
        assert!(user.is_back_allowed(BackPermission::LappsIncoming));
    }

    #[test]
    fn data_dir() {
        let data_root = Path::new("/lapps/data");
        let mut user = LappUserSettings::default();
        assert_eq!(user.data_dir(data_root, "notes"), Path::new("/lapps/data/notes"));

        user.application.data_dir = Some("/home/user/Notes".into());
        assert_eq!(user.data_dir(data_root, "notes"), Path::new("/home/user/Notes"));

        user.application.data_dir = Some("archive".into());
        assert_eq!(
            user.data_dir(data_root, "notes"),
            Path::new("/lapps/data/notes/archive")
        );
    }
}

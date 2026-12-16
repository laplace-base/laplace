use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_with::skip_serializing_none;
use strum::FromRepr;

use crate::lapp::access::{BackPermission, FrontPermission, Permission};
use crate::lapp::network::Network;
use crate::lapp::update::{HttpHostUpdate, UpdateQuery};

pub mod access;
#[cfg(feature = "io")]
pub mod file;
pub mod install;
pub mod network;
pub mod update;

/// File name of the lapp manifest in the lapp directory.
pub const MANIFEST_FILE_NAME: &str = "manifest.toml";

/// Name of the launcher, the lapp of the platform itself.
pub const MAIN_NAME: &str = "laplace";

pub fn is_main(name: &str) -> bool {
    name == MAIN_NAME
}

/// Name of the frontend assets shared by every window, `<frontend_assets_root>/vendor/`.
pub const VENDOR_NAME: &str = "vendor";

/// Whether `name` belongs to the platform and cannot name a lapp.
pub fn is_reserved(name: &str) -> bool {
    is_main(name) || name == VENDOR_NAME
}

/// The longest lapp name: the longest DNS label.
pub const MAX_NAME_LEN: usize = 63;

/// Whether `name` can name a lapp: it is a directory and file name, a window label and a host name,
/// so it is a DNS label of `a-z`, `0-9` and `-`, at most [`MAX_NAME_LEN`] long, with no `-` at either
/// end.
pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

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
    #[serde(flatten)]
    pub app: ApplicationSettings,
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
}

impl Default for ApplicationUserSettings {
    fn default() -> Self {
        Self {
            app: ApplicationSettings::default(),
            enabled: true,
            autoload: false,
            access_token: None,
            data_dir: None,
            clean_web_data: false,
            call_timeout_ms: None,
        }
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
    #[serde(default, skip_serializing_if = "HttpMethods::is_empty")]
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
        hosts.is_empty() && methods.is_empty() && !*user_hosts && Self::is_timeout_default(timeout_ms)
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
    /// Whether the entry of the user `self` is a choice of the entry of the manifest `asked`: the same
    /// host, or a network and ports inside its own.
    fn is_within(&self, asked: &Self) -> bool {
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

    fn validate(&self) -> Result<(), String> {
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

/// The rules of `direction` about the lapp `lapp_name` among `requests`.
fn lapp_request_rules<'a>(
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
                && !is_valid_name(target)
            {
                return Err(format!("the lapp request target '{target}' is not a lapp name"));
            }

            // One lapp of the manifest is one lapp on this device.
            if let Some(other) = self
                .lapp_requests
                .iter()
                .find(|other| other.lapp_name == requests.lapp_name && other.target() != requests.target())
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
    #[serde(default)]
    pub lapp_name: String,
    pub application: ApplicationSettings,
    pub required: LappSettings,
    pub database: Option<DatabaseSettings>,
}

impl LappManifestSettings {
    #[inline]
    pub fn name(&self) -> &str {
        &self.lapp_name
    }

    #[inline]
    pub fn title(&self) -> &str {
        &self.application.title
    }

    pub fn is_lapp_startup_active(&self, user: &LappUserSettings) -> bool {
        !is_main(self.name()) && user.autoload() && user.enabled()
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
}

impl LappUserSettings {
    /// The decisions about a lapp the user has not decided anything about yet: it is enabled and,
    /// if it requires to, may call its own backend, but has no other permission.
    pub fn new(manifest: &LappManifestSettings) -> Self {
        let mut settings = Self::default();
        // Nothing is known of a lapp without decisions — it may be a copy put under a name that was
        // used before — so its window starts on a clean origin.
        settings.application.clean_web_data = true;
        settings.application.app.title = manifest.application.title.clone();
        settings.application.app.description = manifest.application.description.clone();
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

    pub fn data_dir(&self, data_root: impl AsRef<Path>, lapp_name: &str) -> PathBuf {
        let Some(data_dir) = &self.application.data_dir else {
            return data_root.as_ref().join(lapp_name);
        };

        if data_dir.is_absolute() {
            data_dir.clone()
        } else {
            data_root.as_ref().join(lapp_name).join(data_dir)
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
    /// A permission the manifest does not require is not allowed, unless it is implicit.
    pub fn apply(&mut self, mut query: UpdateQuery, manifest: &LappManifestSettings) -> UpdateQuery {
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

        if let Some(permission) = query.allow_permission
            && !((permission.is_implicit() || manifest.required.permissions.contains(permission))
                && self.allow(permission))
        {
            query.allow_permission = None;
        }

        if let Some(permission) = query.deny_permission
            && !self.deny(permission)
        {
            query.deny_permission = None;
        }

        if let Some(update) = &query.allow_http_host
            && !self.allow_http_host(update, manifest)
        {
            query.allow_http_host = None;
        }

        if let Some(update) = &query.deny_http_host
            && !self.deny_http_host(update, manifest)
        {
            query.deny_http_host = None;
        }

        query
    }

    fn allowed_hosts_mut(&mut self, side: LappSide) -> &mut HttpHosts {
        match side {
            LappSide::Front => &mut self.allowed.network.http.front.hosts,
            LappSide::Back => &mut self.allowed.network.http.back.hosts,
        }
    }

    /// Allows the host entry of `update`, or replaces the one of the same host or network; `"all"`
    /// only if the manifest asks for it. An entry outside of the manifest needs its `user_hosts`, and
    /// a front entry is a host without methods. Whether anything has changed.
    pub fn allow_http_host(&mut self, update: &HttpHostUpdate, manifest: &LappManifestSettings) -> bool {
        let (required_hosts, required_user_hosts) = manifest.required.network.http.hosts(update.side);
        let allowed_hosts = self.allowed_hosts_mut(update.side);

        // "all" of the user is any host with "all" or `user_hosts` of the manifest.
        let any_host = required_user_hosts || matches!(required_hosts, HttpHosts::All);

        let Some(entry) = &update.entry else {
            if !any_host || *allowed_hosts == HttpHosts::All {
                return false;
            }
            *allowed_hosts = HttpHosts::All;
            return true;
        };

        if update.side == LappSide::Front && (entry.methods.is_some() || entry.host().is_none()) {
            return false;
        }
        let permitted = match required_hosts {
            HttpHosts::All => true,
            HttpHosts::List(asked) => {
                required_user_hosts || asked.iter().any(|asked| entry.target.is_within(&asked.target))
            },
        };
        if !permitted {
            return false;
        }

        if *allowed_hosts == HttpHosts::All {
            // Any host has every entry already.
            if any_host {
                return false;
            }
            // "all" is every entry of the manifest: it turns into them only if one of them changes,
            // so that an unchanged "all" still takes the entries of a newer manifest.
            let HttpHosts::List(asked) = required_hosts else {
                return false;
            };
            if asked
                .iter()
                .any(|asked| asked.target.is_same(&entry.target) && asked == entry)
            {
                return false;
            }
            *allowed_hosts = required_hosts.clone();
        }
        let HttpHosts::List(entries) = allowed_hosts else {
            return false;
        };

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
        }
    }

    /// Denies the host entry of `update` — the one of the same host or network — or `"all"`.
    /// Whether anything has changed.
    pub fn deny_http_host(&mut self, update: &HttpHostUpdate, manifest: &LappManifestSettings) -> bool {
        let (requested, user_hosts) = manifest.required.network.http.hosts(update.side);
        let allowed = self.allowed_hosts_mut(update.side);

        let Some(entry) = &update.entry else {
            if *allowed != HttpHosts::All {
                return false;
            }
            *allowed = HttpHosts::new();
            return true;
        };

        if *allowed == HttpHosts::All {
            // One host is not denied of any host: "all" is to be denied as a whole then.
            if user_hosts {
                return false;
            }
            let HttpHosts::List(asked) = requested else {
                return false;
            };
            // "all" turns into the entries of the manifest only if one of them goes.
            if !asked.iter().any(|asked| asked.target.is_same(&entry.target)) {
                return false;
            }
            *allowed = requested.clone();
        }
        let HttpHosts::List(entries) = allowed else {
            return false;
        };

        let before = entries.len();
        entries.retain(|allowed| !allowed.target.is_same(&entry.target));
        entries.len() != before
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
        &self.application.app.title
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
    pub name: String,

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
            lapp_name: "test".into(),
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
    fn lapp_names_are_dns_labels() {
        for valid in ["echo", "todo-list", "a", "x1-2", &"a".repeat(MAX_NAME_LEN)] {
            assert!(is_valid_name(valid), "{valid}");
        }
        for invalid in [
            "",
            "-todo",
            "todo-",
            "-",
            "Todo",
            "to_do",
            "to.do",
            "тудý",
            &"a".repeat(MAX_NAME_LEN + 1),
        ] {
            assert!(!is_valid_name(invalid), "{invalid}");
        }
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
        assert_eq!(user.title(), "Test");
        assert_eq!(user.application.app.description.as_deref(), Some("A test lapp"));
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
        assert_eq!(user.apply(set.clone(), &manifest), set);
        assert_eq!(user.application.call_timeout_ms, Some(500));
        assert!(!user.apply(set, &manifest).is_applied());

        let unset = UpdateQuery::new("test").call_timeout_ms(0);
        assert!(user.apply(unset.clone(), &manifest).is_applied());
        assert_eq!(user.application.call_timeout_ms, None);
        assert!(!user.apply(unset, &manifest).is_applied());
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
            user.apply(query, &manifest),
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
        assert!(!user.apply(query, &manifest).is_applied());
    }

    #[test]
    fn allow_only_required_or_implicit() {
        let manifest = lapp_settings(&[], &[]);
        let mut user = LappUserSettings::new(&manifest);

        let updated = user.apply(
            UpdateQuery::new("test").allow_permission(BackPermission::Http),
            &manifest,
        );
        assert_eq!(updated.allow_permission, None);
        assert!(!user.is_back_allowed(BackPermission::Http));

        let updated = user.apply(
            UpdateQuery::new("test").allow_permission(BackPermission::LappsIncoming),
            &manifest,
        );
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

    #[test]
    fn startup_active() {
        let mut user = LappUserSettings::default();
        user.set_autoload(true);
        assert!(lapp_settings(&[], &[]).is_lapp_startup_active(&user));

        let mut launcher = lapp_settings(&[], &[]);
        launcher.lapp_name = MAIN_NAME.into();
        assert!(!launcher.is_lapp_startup_active(&user));

        user.set_enabled(false);
        assert!(!lapp_settings(&[], &[]).is_lapp_startup_active(&user));
    }
}

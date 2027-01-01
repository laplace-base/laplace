//! The user decisions about a lapp, on its page: everything the decisions file of the lapp can
//! say. The settings are in groups — general, description and tags, permissions, network,
//! requests between lapps, data, execution — each a `Details` block of [`Section`]s; the general
//! ones and the permissions are open from the start.
//!
//! Every control posts to `/lapps/<name>/update`: a switch or a checkbox on `change`, a text field
//! by the button of its form, the field of the tags when a tag is added or removed. The `hx-vals` of the control say
//! what changes and carry what the change is made of — the entry, the rule, the list as it is — and the `value` of a
//! switch or a checkbox is in the request only when it is checked. The answer renders anew only the sections
//! the change is seen in ([`Section::of`]), so the page does not move under the user and a text
//! that is not saved yet stays in its field.
//!
//! What a lapp is shown is what its manifest asks for, with or without a backend. A decision that
//! is not in effect stays where it is, with a note why: a host without the permission, a
//! permission of a backend the lapp has not, anything the manifest does not ask for any more —
//! which can only be taken back.

use std::collections::HashMap;

use const_format::concatcp;
use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Raw, Renderable, RenderableExt, rsx};
use laplace_settings::lapp::access::{BackPermission, FrontPermission, Permission};
use laplace_settings::lapp::network::Network;
use laplace_settings::lapp::update::{RequestDirection, UpdateQuery};
use laplace_settings::lapp::{
    HostTarget, HttpHostEntry, HttpHosts, HttpMethod, HttpMethods, LappInfo, LappRequestRule, LappSide,
    lapp_request_rules,
};
use rust_i18n::t;
use serde::de::DeserializeOwned;
use serde_json::json;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{CHECKBOX_GROUP_ITEMS, HINT, LABEL, SIZE_SMALL, TAG_INPUT_VALUES};
use wingy_hypertext::component::badge::Badge;
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::checkbox::Checkbox;
use wingy_hypertext::component::checkbox_group::CheckboxGroup;
use wingy_hypertext::component::input::{Input, InputType};
use wingy_hypertext::component::select::{Select, SelectOption};
use wingy_hypertext::component::switch::Switch;
use wingy_hypertext::component::tag_input::TagInput;
use wingy_hypertext::component::textarea::{Textarea, TextareaParamBuilder};
use wingy_hypertext::htmx::HtmxSetters;
use wingy_hypertext::layout::details::{Details, DetailsBody, DetailsHeader};
use wingy_hypertext::variant::Variant::*;
use wingy_hypertext_web::util::event;

use crate::{CLUSTER_GAP_S, CLUSTER_GAP_XS, STACK_GAP_M, STACK_GAP_S, STACK_GAP_XS, data_dir, lapps};

/// The htmx attributes of a control: posted to `$path` on `change`, with `$vals` and its own input;
/// what has changed comes out of band.
macro_rules! control {
    ($path:expr, $vals:expr $(, $name:tt = $value:expr)*) => {
        wingy_hypertext::attrs!(
            "hx-post" = &$path,
            "hx-trigger" = &"change",
            "hx-vals" = &$vals,
            "hx-include" = &"find input",
            "hx-swap" = &"none"
            $(, $name = $value)*
        )
    };
}
pub(crate) use control;

/// The name the field of the tags submits each of them under. A name that ends with `[]` is a
/// list: `main.js` hands all its values over as one, a JSON array.
const TAGS_PARAM: &str = "tags[]";

/// What the request of the field of the tags includes: the element with the hidden inputs of the
/// tags, that is all of them.
const TAGS_INCLUDE: &str = concatcp!("find .", TAG_INPUT_VALUES);

/// A part of the settings that is rendered anew as a whole when a setting it shows changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    /// Enabled, autoload.
    General,
    /// Apart from the switches, whose change must not take away a text that is not saved yet.
    Title,
    Description,
    Tags,
    /// What is said under the field of the tags, apart from the field: a change of the tags must
    /// not take the field away from under the user who goes on typing.
    TagsNote,
    Permissions(LappSide),
    Hosts(LappSide),
    /// The rules of the requests between lapps, outgoing and incoming.
    Requests,
    DataDir,
    /// Cleaning the window data.
    WebData,
    CallTimeout,
}

/// A group of the settings: a block of the page that opens and closes.
struct GroupOf {
    name: &'static str,
    /// Whether the block is open when the page is rendered.
    open: bool,
    sections: &'static [Section],
}

/// The groups in the order of the page.
const GROUPS: [GroupOf; 7] = [
    GroupOf {
        name: "general",
        open: true,
        sections: &[Section::General, Section::Title],
    },
    GroupOf {
        name: "about",
        open: false,
        sections: &[Section::Description, Section::Tags],
    },
    GroupOf {
        name: "permissions",
        open: true,
        sections: &[
            Section::Permissions(LappSide::Front),
            Section::Permissions(LappSide::Back),
        ],
    },
    GroupOf {
        name: "network",
        open: false,
        sections: &[Section::Hosts(LappSide::Front), Section::Hosts(LappSide::Back)],
    },
    GroupOf {
        name: "requests",
        open: false,
        sections: &[Section::Requests],
    },
    GroupOf {
        name: "data",
        open: false,
        sections: &[Section::DataDir, Section::WebData],
    },
    GroupOf {
        name: "execution",
        open: false,
        sections: &[Section::CallTimeout],
    },
];

impl Section {
    /// The sections the change `params` of a control is seen in: its own and, for a permission,
    /// those with the decisions that are in effect only with it.
    pub fn of(params: &HashMap<String, String>) -> Vec<Self> {
        let side = || match params.get("side").map(String::as_str) {
            Some("front") => Some(LappSide::Front),
            Some("back") => Some(LappSide::Back),
            _ => None,
        };

        match params.get("field").map(String::as_str).unwrap_or_default() {
            "enabled" | "autoload" => vec![Self::General],
            "title" => vec![Self::Title],
            "description" => vec![Self::Description],
            "tags" => vec![Self::TagsNote],
            "tags_default" => vec![Self::Tags],
            "clean_web_data" => vec![Self::WebData],
            // With the permission it is in effect with.
            "confirm_links" => vec![Self::Permissions(LappSide::Front)],
            "permission" => side()
                .map(|side| vec![Self::Permissions(side), Self::Hosts(side), Self::Requests])
                .unwrap_or_default(),
            "host" | "host_add" | "host_all" | "host_methods" | "host_all_methods" | "host_ports" | "host_edit" => {
                side().map(|side| vec![Self::Hosts(side)]).unwrap_or_default()
            },
            "request" | "request_add" | "request_target" => vec![Self::Requests],
            "call_timeout" => vec![Self::CallTimeout],
            _ => Vec::new(),
        }
    }

    /// The sections that show the change `params` after it has failed, as they are: the field of
    /// the tags too, which has the tags that are not saved.
    pub fn of_failed(params: &HashMap<String, String>) -> Vec<Self> {
        match params.get("field").map(String::as_str) {
            Some("tags") => vec![Self::Tags],
            _ => Self::of(params),
        }
    }

    /// Whether the change `params` is seen in the head of the page too: what the lapp is called
    /// and described as.
    pub fn changes_about(params: &HashMap<String, String>) -> bool {
        matches!(
            params.get("field").map(String::as_str),
            Some("title" | "description" | "tags" | "tags_default")
        )
    }

    /// Whether the section shows other lapps, so that it needs them all to be rendered.
    pub fn needs_lapps(self) -> bool {
        self == Self::Requests
    }

    fn id(self) -> &'static str {
        match self {
            Self::General => "lapp-general",
            Self::Title => "lapp-title",
            Self::Description => "lapp-description",
            Self::Tags => "lapp-tags",
            Self::TagsNote => "lapp-tags-note",
            Self::Permissions(LappSide::Front) => "lapp-front-permissions",
            Self::Permissions(LappSide::Back) => "lapp-back-permissions",
            Self::Hosts(LappSide::Front) => "lapp-front-hosts",
            Self::Hosts(LappSide::Back) => "lapp-back-hosts",
            Self::Requests => "lapp-requests",
            Self::DataDir => "lapp-data-dir",
            Self::WebData => "lapp-web-data",
            Self::CallTimeout => "lapp-call-timeout",
        }
    }
}

fn side_name(side: LappSide) -> &'static str {
    match side {
        LappSide::Front => "front",
        LappSide::Back => "back",
    }
}

/// The value `key` of `params`, which a control carries as JSON.
fn parsed<T: DeserializeOwned>(params: &HashMap<String, String>, key: &str) -> Result<T, String> {
    let value = params.get(key).map(String::as_str).unwrap_or_default();
    serde_json::from_str(value).map_err(|err| format!("{key}: {err}"))
}

fn as_json<T: serde::Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// The change of `params`, the values of a control of a [`section`].
pub fn query(name: &str, params: &HashMap<String, String>) -> Result<UpdateQuery, String> {
    let param = |key: &str| params.get(key).map(String::as_str).unwrap_or_default();
    let checked = params.contains_key("value");
    let side = || match param("side") {
        "front" => Ok(LappSide::Front),
        "back" => Ok(LappSide::Back),
        side => Err(t!("settings.unknown_side", side = side).into_owned()),
    };
    let query = UpdateQuery::new(name);

    Ok(match param("field") {
        "enabled" => query.enabled(checked),
        "autoload" => query.autoload(checked),
        "clean_web_data" => query.clean_web_data(checked),
        "confirm_links" => query.confirm_links(checked),
        // An empty text is the one of the manifest.
        "title" => query.title(param("text")),
        "description" => query.description(param("text")),
        // The tags of the field, all of them; none of them is the empty list.
        "tags" => query.tags(Some(if params.contains_key(TAGS_PARAM) {
            parsed(params, TAGS_PARAM)?
        } else {
            Vec::new()
        })),
        "tags_default" => query.tags(None),
        // Empty is no deadline, as zero is.
        "call_timeout" => match param("timeout").trim() {
            "" => query.call_timeout_ms(0),
            timeout => query.call_timeout_ms(
                timeout
                    .parse::<u64>()
                    .map_err(|_| t!("settings.not_a_timeout", value = timeout).into_owned())?,
            ),
        },
        "permission" => {
            let permission: Permission = match side()? {
                LappSide::Front => param("name")
                    .parse::<FrontPermission>()
                    .map_err(|err| err.to_string())?
                    .into(),
                LappSide::Back => param("name")
                    .parse::<BackPermission>()
                    .map_err(|err| err.to_string())?
                    .into(),
            };
            query.update_permission(permission, checked)
        },
        "host" => {
            let entry: HttpHostEntry = parsed(params, "entry")?;
            if checked {
                query.allow_http_host(side()?, Some(entry))
            } else {
                query.deny_http_host(side()?, Some(entry))
            }
        },
        "host_add" => query.allow_http_host(side()?, Some(new_entry(side()?, param("host"))?)),
        "host_all" if checked => query.allow_http_host(side()?, None),
        "host_all" => query.deny_http_host(side()?, None),
        // The methods of the entry with one of them marked or not; none left is the entry denied.
        "host_methods" => {
            let entry: HttpHostEntry = parsed(params, "entry")?;
            let available: Vec<HttpMethod> = parsed(params, "available")?;
            let method: HttpMethod = parsed(params, "method")?;
            let current = match &entry.methods {
                Some(HttpMethods::List(methods)) => methods.clone(),
                _ => available.clone(),
            };
            let chosen: Vec<HttpMethod> = available
                .into_iter()
                .filter(|known| {
                    if *known == method {
                        checked
                    } else {
                        current.contains(known)
                    }
                })
                .collect();

            if chosen.is_empty() {
                query.deny_http_host(side()?, Some(entry))
            } else {
                let methods = Some(HttpMethods::List(chosen));
                query.allow_http_host(side()?, Some(HttpHostEntry { methods, ..entry }))
            }
        },
        // Every method the manifest gives, now and later, or those it gives now, to choose from.
        "host_all_methods" => {
            let entry: HttpHostEntry = parsed(params, "entry")?;
            let methods = if checked {
                None
            } else {
                Some(HttpMethods::List(parsed(params, "available")?))
            };
            query.allow_http_host(side()?, Some(HttpHostEntry { methods, ..entry }))
        },
        // The ports of the entry with one of them marked or not: another entry in its place.
        "host_ports" => {
            let entry: HttpHostEntry = parsed(params, "entry")?;
            let available: Vec<u16> = parsed(params, "available")?;
            let port: u16 = parsed(params, "port")?;
            let HostTarget::Network { network, ports } = &entry.target else {
                return Err(t!("settings.not_a_network", network = param("entry")).into_owned());
            };
            let chosen: Vec<u16> = available
                .iter()
                .copied()
                .filter(|known| {
                    if *known == port {
                        checked
                    } else {
                        ports.as_ref().is_none_or(|ports| ports.contains(known))
                    }
                })
                .collect();

            if chosen.is_empty() {
                query.deny_http_host(side()?, Some(entry))
            } else {
                let target = HostTarget::Network {
                    network: *network,
                    ports: Some(chosen),
                };
                let narrowed = HttpHostEntry {
                    target,
                    methods: entry.methods.clone(),
                };
                query.replace_http_host(side()?, entry, narrowed)
            }
        },
        // Another network or other ports: another entry in the place of this one.
        "host_edit" => {
            let entry: HttpHostEntry = parsed(params, "entry")?;
            let HostTarget::Network { ports, .. } = &entry.target else {
                return Err(t!("settings.not_a_network", network = param("entry")).into_owned());
            };
            let network = param("network").trim();
            let network: Network = network
                .parse()
                .map_err(|_| t!("settings.not_a_network", network = network).into_owned())?;
            // The ports are typed only where the manifest names none.
            let ports = if params.contains_key("ports") {
                typed_ports(param("ports"))?
            } else {
                ports.clone()
            };
            let edited = HttpHostEntry {
                target: HostTarget::Network { network, ports },
                methods: entry.methods.clone(),
            };
            query.replace_http_host(side()?, entry, edited)
        },
        "request" => {
            let direction = match param("direction") {
                "incoming" => RequestDirection::Incoming,
                "outgoing" => RequestDirection::Outgoing,
                direction => return Err(t!("settings.unknown_setting", field = direction).into_owned()),
            };
            let rule: LappRequestRule = parsed(params, "rule")?;
            if checked {
                query.allow_lapp_request(direction, param("lapp"), rule)
            } else {
                query.deny_lapp_request(direction, param("lapp"), rule)
            }
        },
        "request_add" => {
            let caller = param("caller").trim();
            if caller.is_empty() {
                return Err(t!("settings.no_caller").into_owned());
            }
            // No method marked is any method.
            let methods: Vec<HttpMethod> = HttpMethod::ALL
                .into_iter()
                .filter(|method| params.contains_key(&method_param(*method)))
                .collect();
            let rule = LappRequestRule {
                methods: if methods.is_empty() {
                    HttpMethods::All
                } else {
                    HttpMethods::List(methods)
                },
                request: param("path").trim().to_owned(),
            };
            query.allow_lapp_request(RequestDirection::Incoming, caller, rule)
        },
        "request_target" => {
            let target = Some(param("target").trim().to_owned()).filter(|target| !target.is_empty());
            query.lapp_request_target(param("lapp"), target)
        },
        field => return Err(t!("settings.unknown_setting", field = field).into_owned()),
    })
}

/// The name of the mark of `method` in the form of a new rule.
fn method_param(method: HttpMethod) -> String {
    format!("m_{}", method.as_str().to_ascii_lowercase())
}

/// The ports the user types, separated by commas or spaces; none typed is any port.
fn typed_ports(text: &str) -> Result<Option<Vec<u16>>, String> {
    let ports = text
        .split([',', ' '])
        .filter(|port| !port.is_empty())
        .map(|port| {
            port.parse::<u16>()
                .map_err(|_| t!("settings.not_a_port", port = port).into_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(ports).filter(|ports| !ports.is_empty()))
}

/// A host the user types: for the back a network (`lan`, `loopback`, a CIDR) too. The host checks
/// it once more, with everything else about the entry.
fn new_entry(side: LappSide, text: &str) -> Result<HttpHostEntry, String> {
    let text = text.trim();
    if side == LappSide::Back
        && let Ok(network) = text.parse::<Network>()
    {
        return Ok(HttpHostEntry {
            target: HostTarget::Network { network, ports: None },
            methods: None,
        });
    }
    if HostTarget::is_host(text) {
        Ok(text.into())
    } else {
        Err(t!("settings.not_a_host", host = text).into_owned())
    }
}

/// How an entry reads: a network in words, a host as it is.
pub fn host_target_label(target: &HostTarget) -> String {
    match target {
        HostTarget::Host(host) => host.clone(),
        HostTarget::Network { network, ports } => {
            let network = match network {
                Network::Lan => t!("settings.local_network").into_owned(),
                Network::Loopback => t!("settings.this_device").into_owned(),
                net => net.to_string(),
            };

            match ports {
                Some(ports) => {
                    let ports = ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
                    t!("settings.ports", network = network, ports = ports).into_owned()
                },
                None => network,
            }
        },
    }
}

/// How a rule of the requests between lapps reads: `GET, POST /api/*`.
fn rule_label(rule: &LappRequestRule) -> String {
    let methods = match &rule.methods {
        HttpMethods::All => t!("settings.any_method").into_owned(),
        HttpMethods::List(methods) => methods
            .iter()
            .map(|method| method.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    };
    format!("{methods} {}", rule.request)
}

/// Every section of the settings of the lapp, in its groups; `lapps` are all the lapps, for what is
/// said about the others. A group with nothing to decide has no heading.
pub fn sections<'a>(lapp: &'a LappInfo, lapps: &'a [LappInfo]) -> impl Renderable + 'a {
    let groups: Vec<Group> = GROUPS
        .iter()
        .map(|group| Group {
            id: format!("lapp-group-{}", group.name),
            title: t!(format!("settings.group.{}", group.name)).into_owned(),
            open: group.open,
            parts: group
                .sections
                .iter()
                .map(|section| (*section, content(lapp, lapps, *section)))
                .collect(),
        })
        .collect();

    rsx! {
        <div class=STACK_GAP_S>
            @for group in &groups {
                @if group.parts.iter().any(|(_, content)| !content.is_empty()) {
                    <Details
                        id=(group.id.as_str())
                        class="lapp-settings-group"
                        open=(group.open)
                    >
                        <DetailsHeader>
                            <strong>(group.title.as_str())</strong>
                        </DetailsHeader>
                        <DetailsBody>
                            <div class=STACK_GAP_M>
                                @for (section, content) in &group.parts {
                                    (wrapped(*section, content.as_str(), false))
                                }
                            </div>
                        </DetailsBody>
                    </Details>
                } @else {
                    // Nothing to decide: no block, only the places of its sections.
                    @for (section, content) in &group.parts {
                        (wrapped(*section, content.as_str(), false))
                    }
                }
            }
        </div>
    }
}

/// A group of the settings, rendered.
struct Group {
    id: String,
    title: String,
    open: bool,
    parts: Vec<(Section, String)>,
}

/// A section of the settings of the lapp; an empty one is there too, so that it has where to come
/// out of band.
pub fn section<'a>(lapp: &'a LappInfo, lapps: &'a [LappInfo], section: Section, oob: bool) -> impl Renderable + 'a {
    let content = content(lapp, lapps, section);
    rsx! { (wrapped(section, content.as_str(), oob)) }
}

fn wrapped(section: Section, content: &str, oob: bool) -> impl Renderable + '_ {
    // XSS SAFETY: the content is rendered markup, its texts escaped by the rendering.
    let content = Raw::dangerously_create(content);
    rsx! {
        <div id=(section.id()) class="lapp-settings-section" hx-swap-oob=[oob.then_some("true")]>(content)</div>
    }
}

/// What the section shows, rendered; nothing if the lapp has nothing to decide there.
fn content(lapp: &LappInfo, lapps: &[LappInfo], section: Section) -> String {
    match section {
        Section::General => general(lapp).render(),
        Section::Title => text_field(lapp, TextField::Title).render(),
        Section::Description => text_field(lapp, TextField::Description).render(),
        Section::Tags => tags(lapp).render(),
        Section::TagsNote => tags_note(lapp).render(),
        Section::Permissions(side) => permissions(lapp, side).render(),
        Section::Hosts(side) => hosts(lapp, side).render(),
        Section::Requests => requests(lapp, lapps).render(),
        Section::DataDir => data_dir(lapp).render(),
        Section::WebData => web_data(lapp).render(),
        Section::CallTimeout => call_timeout(lapp).render(),
    }
    .into_inner()
}

fn update_path(lapp: &LappInfo) -> String {
    lapps::action_path(&lapp.name, "update")
}

/// A note under a setting: why it is not in effect, or what it does.
fn note(text: impl Into<String>) -> impl Renderable {
    let text = text.into();
    rsx! { <small class=(HINT, " lapp-settings-note")>(text)</small> }
}

/// The mark of a decision the manifest does not ask for.
fn not_in_effect() -> impl Renderable {
    rsx! { <Badge variant=Warning appearance=Outlined>(t!("settings.not_in_effect"))</Badge> }
}

fn not_installed() -> impl Renderable {
    rsx! { <Badge variant=Danger appearance=Outlined>(t!("settings.not_installed"))</Badge> }
}

/// A button that posts `vals` to the settings of the lapp.
fn action<'a>(path: &'a str, vals: &'a str, label: String, danger: bool) -> impl Renderable + 'a {
    rsx! {
        <Button
            class=SIZE_SMALL
            variant=(if danger { Danger } else { Neutral })
            appearance=Outlined
            attrs=(attrs!("type" = &"button"))
            hx_post=(path)
            hx_vals=(vals)
            hx_swap="none"
        >
            (label)
        </Button>
    }
}

fn general(lapp: &LappInfo) -> impl Renderable + '_ {
    let user = &lapp.user_settings;
    let path = update_path(lapp);

    rsx! {
        <div class=CLUSTER_GAP_S>
            <Switch name="value" value="true" checked=(user.enabled()) attrs=(control!(path, r#"{"field":"enabled"}"#))>
                (t!("settings.enabled"))
            </Switch>
            <Checkbox
                name="value"
                value="true"
                checked=(user.autoload())
                disabled=(!user.enabled())
                attrs=(control!(path, r#"{"field":"autoload"}"#))
            >
                (t!("settings.autoload"))
            </Checkbox>
        </div>
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextField {
    Title,
    Description,
}

/// The title or the description: a field of its own, saved by its button. The value of the
/// manifest is the placeholder of an empty field and is told under a filled one, with the button
/// that gives the text back to the manifest.
fn text_field(lapp: &LappInfo, field: TextField) -> impl Renderable + '_ {
    let path = update_path(lapp);
    let manifest = &lapp.manifest_settings.application;
    let user = &lapp.user_settings.application;
    let (name, label, own, of_manifest) = match field {
        // What is in effect without a title of the user: the title of the manifest, else the name.
        TextField::Title => (
            "title",
            t!("settings.lapp_title"),
            user.title.as_deref(),
            Some(manifest.title.as_str())
                .filter(|title| !title.is_empty())
                .unwrap_or(lapp.name.as_str()),
        ),
        TextField::Description => (
            "description",
            t!("settings.lapp_description"),
            user.description.as_deref(),
            manifest.description.as_deref().unwrap_or_default(),
        ),
    };
    let hint = match own {
        None => t!("settings.from_manifest"),
        Some(_) if of_manifest.is_empty() => t!("settings.manifest_has_none"),
        Some(_) => t!("settings.in_manifest", value = of_manifest),
    };
    let vals = format!(r#"{{"field":"{name}"}}"#);
    let reset_vals = format!(r#"{{"field":"{name}","text":""}}"#);

    rsx! {
        <form class=STACK_GAP_XS hx-post=(path.as_str()) hx-vals=(vals.as_str()) hx-swap="none">
            @if field == TextField::Description {
                <Textarea
                    class=SIZE_SMALL
                    name="text"
                    rows=2
                    value=(own.unwrap_or_default())
                    placeholder=(of_manifest)
                    label=(label.as_ref())
                    hint=(hint.as_ref())
                />
            } @else {
                <Input
                    class=SIZE_SMALL
                    name="text"
                    value=(own.unwrap_or_default())
                    placeholder=(of_manifest)
                    label=(label.as_ref())
                    hint=(hint.as_ref())
                />
            }
            <div class=CLUSTER_GAP_XS>
                <Button class=SIZE_SMALL appearance=Filled>(t!("settings.save"))</Button>
                // Its own values go over those of the form: the text it sends is the empty one.
                @if own.is_some() {
                    (action(path.as_str(), reset_vals.as_str(), t!("settings.to_manifest").into_owned(), false))
                }
            </div>
        </form>
    }
}

/// The tags in effect in a field that adds and removes them, and the way back to the tags of the
/// manifest. Any change makes the list the one of the user.
fn tags(lapp: &LappInfo) -> impl Renderable + '_ {
    let path = update_path(lapp);
    let tags = lapp.tags();
    // A tag with a comma in it would be split by the comma.
    let delimiter = if tags.iter().any(|tag| tag.contains(',')) {
        "\n"
    } else {
        ","
    };
    let value = tags.join(delimiter);

    rsx! {
        <div class=STACK_GAP_XS>
            <TagInput
                class=SIZE_SMALL
                pill=true
                name=TAGS_PARAM
                value=(value.as_str())
                delimiter=(delimiter)
                label=(t!("settings.tags"))
                placeholder=(t!("settings.tag_placeholder"))
                remove_label=(t!("settings.tag_remove"))
                tag_help=(t!("settings.tag_help"))
                attrs=(attrs!(
                    "hx-post" = &path,
                    // After the field has changed its tags, and only then: a `change` comes from
                    // its text box too.
                    "hx-trigger" = &concatcp!(event::ADD_TAGS, ", ", event::REMOVE_TAG),
                    "hx-vals" = &r#"{"field":"tags"}"#,
                    // Every hidden input of the tags: `find input` would be the first input only.
                    "hx-include" = &TAGS_INCLUDE,
                    "hx-swap" = &"none"
                ))
            />
            (section(lapp, &[], Section::TagsNote, false))
        </div>
    }
}

/// Whose the tags are, and the way back to those of the manifest.
fn tags_note(lapp: &LappInfo) -> impl Renderable + '_ {
    let path = update_path(lapp);
    let own = lapp.user_settings.application.tags.is_some();
    let hint = if own {
        t!("settings.tags_own")
    } else {
        t!("settings.from_manifest")
    };

    rsx! {
        <div class=STACK_GAP_XS>
            (note(hint.as_ref()))
            @if own {
                <div class=CLUSTER_GAP_XS>
                    (action(path.as_str(), r#"{"field":"tags_default"}"#, t!("settings.to_manifest").into_owned(), false))
                </div>
            }
        </div>
    }
}

fn permissions(lapp: &LappInfo, side: LappSide) -> impl Renderable + '_ {
    let required = &lapp.manifest_settings.required.permissions;
    let allowed = &lapp.user_settings.allowed.permissions;
    let (asked, beyond, title): (Vec<Permission>, Vec<Permission>, _) = match side {
        LappSide::Front => (
            required.front.iter().copied().map(Permission::Front).collect(),
            allowed
                .front_iter()
                .filter(|permission| !required.front.contains(permission))
                .map(Permission::Front)
                .collect(),
            t!("settings.front_permissions"),
        ),
        LappSide::Back => {
            // The implicit one is given by the user without the manifest asking for it, to a
            // backend that is there to take the requests.
            let mut back = required.back.clone();
            if lapp.has_backend && !back.contains(&BackPermission::LappsIncoming) {
                back.push(BackPermission::LappsIncoming);
            }
            let beyond = allowed
                .back_iter()
                .filter(|permission| !back.contains(permission))
                .map(Permission::Back)
                .collect();
            (
                back.into_iter().map(Permission::Back).collect(),
                beyond,
                t!("settings.back_permissions"),
            )
        },
    };
    let no_backend = side == LappSide::Back && !lapp.has_backend;

    rsx! {
        @if !asked.is_empty() || !beyond.is_empty() {
            <CheckboxGroup bare=true>
                <legend class=LABEL><strong>(title)</strong></legend>
                <div class=CHECKBOX_GROUP_ITEMS>
                    @for &permission in &asked {
                        (permission_switch(lapp, permission, false))
                    }
                    @for &permission in &beyond {
                        (permission_switch(lapp, permission, true))
                    }
                    @if no_backend {
                        (note(t!("settings.no_backend")))
                    }
                    @if side == LappSide::Front {
                        (confirm_links(lapp))
                    }
                </div>
            </CheckboxGroup>
        }
    }
}

/// Whether the user is asked before a link of the lapp is opened in the browser: with the
/// permission to open links, where the lapp has to do with it.
fn confirm_links(lapp: &LappInfo) -> impl Renderable + '_ {
    let permission = FrontPermission::OpenLinks;
    let shown = lapp.manifest_settings.required.permissions.front.contains(&permission)
        || lapp.user_settings.is_front_allowed(permission);
    let in_effect = lapp.effective_permissions().front.contains(&permission);
    let path = update_path(lapp);

    rsx! {
        @if shown {
            <Checkbox
                name="value"
                value="true"
                checked=(lapp.user_settings.application.confirm_links)
                hint=(t!("settings.confirm_links_hint"))
                attrs=(control!(path, r#"{"field":"confirm_links"}"#))
            >
                (t!("settings.confirm_links"))
            </Checkbox>
            @if !in_effect {
                (note(t!("settings.links_need_permission")))
            }
        }
    }
}

/// The switch of a permission; one the manifest does not ask for is `beyond` it: not in effect,
/// and only to be taken back.
fn permission_switch(lapp: &LappInfo, permission: Permission, beyond: bool) -> impl Renderable + '_ {
    let (side, name) = match permission {
        Permission::Front(permission) => ("front", permission.as_str()),
        Permission::Back(permission) => ("back", permission.as_str()),
    };
    let allowed = lapp.user_settings.is_allowed(permission);
    // What the permission gives, with its name in the settings files as the hint.
    let label = t!(format!("permissions.{side}.{name}")).into_owned();
    let hint = if beyond {
        t!("settings.permission_not_asked", name = name).into_owned()
    } else {
        name.to_owned()
    };
    let vals = format!(r#"{{"field":"permission","side":"{side}","name":"{name}"}}"#);
    let path = update_path(lapp);

    rsx! {
        <Switch name="value" value="true" checked=(allowed) hint=(hint.as_str()) attrs=(control!(path, vals))>
            (label)
            @if beyond {
                " " (not_in_effect())
            }
        </Switch>
    }
}

/// A host entry on the page: an entry of the manifest that is not allowed, a choice of the user
/// from one, or an entry the user has added.
struct HostRow {
    label: String,
    allowed: bool,
    /// Whether its switch is to be left alone: every host is allowed as a whole.
    fixed: bool,
    vals: String,
    narrowing: Option<Narrowing>,
}

/// How an allowed entry of the backend is narrowed.
struct Narrowing {
    /// Whether the entry has every method the manifest gives, with the values of that mark.
    all_methods: (bool, String),
    /// The methods the manifest gives: whether each is chosen, and the values of its mark.
    methods: Vec<(&'static str, bool, String)>,
    /// The ports the manifest names for a network, the same way.
    ports: Vec<(String, bool, String)>,
    edit: Option<NetworkEdit>,
}

/// The form of a network entry: another network inside the one of the manifest, and other ports
/// where the manifest names none.
struct NetworkEdit {
    vals: String,
    network: String,
    ports: Option<String>,
}

struct Hosts {
    rows: Vec<HostRow>,
    /// The entries that are allowed but that the manifest does not ask for: label and values.
    beyond: Vec<(String, String)>,
    /// Whether the manifest lets the user name any host.
    open: bool,
    /// Whether a network of the manifest can be narrowed to one inside it.
    networks: bool,
    allowed_all: bool,
}

fn host_rows(lapp: &LappInfo, side: LappSide) -> Hosts {
    let http = &lapp.manifest_settings.required.network.http;
    let (requested, user_hosts) = http.hosts(side);
    let allowed = match side {
        LappSide::Front => &lapp.user_settings.allowed.network.http.front.hosts,
        LappSide::Back => &lapp.user_settings.allowed.network.http.back.hosts,
    };
    let open = user_hosts || matches!(requested, HttpHosts::All);
    let allowed_all = matches!(allowed, HttpHosts::All);
    let asked: &[HttpHostEntry] = match requested {
        HttpHosts::List(entries) => entries,
        HttpHosts::All => &[],
    };
    let granted: &[HttpHostEntry] = match allowed {
        HttpHosts::List(entries) => entries,
        HttpHosts::All => &[],
    };
    // Any host is allowed or denied as a whole: its entries are not changed one by one.
    let fixed = allowed_all && open;

    let vals = |field: &str, entry: &HttpHostEntry, extra: serde_json::Value| {
        let mut vals = json!({ "field": field, "side": side_name(side), "entry": as_json(entry) });
        if let (Some(vals), serde_json::Value::Object(extra)) = (vals.as_object_mut(), extra) {
            vals.extend(extra);
        }
        vals.to_string()
    };

    let narrowing = |entry: &HttpHostEntry, asked: Option<&HttpHostEntry>| {
        let given = asked
            .and_then(|asked| asked.methods.as_ref())
            .unwrap_or(&http.back.methods);
        let available = match given {
            HttpMethods::All => HttpMethod::ALL.to_vec(),
            HttpMethods::List(methods) => methods.clone(),
        };
        let listed = as_json(&available);
        let chosen = |method: &HttpMethod| match &entry.methods {
            Some(HttpMethods::List(methods)) => methods.contains(method),
            _ => true,
        };
        let methods = available
            .iter()
            .map(|method| {
                let extra = json!({ "available": listed, "method": as_json(method) });
                (method.as_str(), chosen(method), vals("host_methods", entry, extra))
            })
            .collect();

        let mut ports = Vec::new();
        let mut edit = None;
        if let HostTarget::Network {
            network,
            ports: entry_ports,
        } = &entry.target
        {
            let asked_ports = asked.and_then(|asked| match &asked.target {
                HostTarget::Network { ports, .. } => ports.as_ref(),
                HostTarget::Host(_) => None,
            });
            if let Some(asked_ports) = asked_ports {
                let listed = as_json(asked_ports);
                ports = asked_ports
                    .iter()
                    .map(|port| {
                        let chosen = entry_ports.as_ref().is_none_or(|ports| ports.contains(port));
                        let extra = json!({ "available": listed, "port": port.to_string() });
                        (port.to_string(), chosen, vals("host_ports", entry, extra))
                    })
                    .collect();
            }
            edit = Some(NetworkEdit {
                vals: vals("host_edit", entry, json!({})),
                network: network.to_string(),
                ports: asked_ports.is_none().then(|| {
                    entry_ports
                        .iter()
                        .flatten()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                }),
            });
        }

        Narrowing {
            all_methods: (
                entry.methods.is_none(),
                vals("host_all_methods", entry, json!({ "available": listed })),
            ),
            methods,
            ports,
            edit,
        }
    };

    let row = |entry: &HttpHostEntry, asked: Option<&HttpHostEntry>, allowed: bool| HostRow {
        label: host_target_label(&entry.target),
        allowed,
        fixed,
        vals: vals("host", entry, json!({})),
        // The frontend is limited by hosts only.
        narrowing: (allowed && !fixed && side == LappSide::Back).then(|| narrowing(entry, asked)),
    };

    let mut rows = Vec::new();
    for asked in asked {
        // The entry as the user has it without narrowing: the methods are those of the manifest.
        let whole = HttpHostEntry {
            target: asked.target.clone(),
            methods: None,
        };
        // A choice of the user is shown with the first entry of the manifest it is chosen from.
        let chosen: Vec<&HttpHostEntry> = granted
            .iter()
            .filter(|entry| self::asked_for(entry, requested).is_some_and(|first| std::ptr::eq(first, asked)))
            .collect();

        if allowed_all {
            rows.push(row(&whole, Some(asked), true));
        } else if chosen.is_empty() {
            rows.push(row(&whole, Some(asked), false));
        } else {
            rows.extend(chosen.into_iter().map(|entry| row(entry, Some(asked), true)));
        }
    }

    let mut beyond = Vec::new();
    for entry in granted.iter().filter(|entry| asked_for(entry, requested).is_none()) {
        if open {
            rows.push(row(entry, None, true));
        } else {
            beyond.push((host_target_label(&entry.target), vals("host", entry, json!({}))));
        }
    }

    Hosts {
        rows,
        beyond,
        open,
        networks: !allowed_all && asked.iter().any(|asked| asked.host().is_none()),
        allowed_all,
    }
}

/// The entry of the manifest that the entry of the user is a choice of.
fn asked_for<'a>(entry: &HttpHostEntry, requested: &'a HttpHosts) -> Option<&'a HttpHostEntry> {
    match requested {
        HttpHosts::List(asked) => asked.iter().find(|asked| entry.target.is_within(&asked.target)),
        HttpHosts::All => None,
    }
}

fn hosts(lapp: &LappInfo, side: LappSide) -> impl Renderable + '_ {
    let Hosts {
        rows,
        beyond,
        open,
        networks,
        allowed_all,
    } = host_rows(lapp, side);
    let side_name = side_name(side);
    let label_text = match side {
        LappSide::Front => t!("settings.front_hosts").into_owned(),
        LappSide::Back => t!("settings.back_hosts").into_owned(),
    };

    let permissions = lapp.effective_permissions();
    let unused = match side {
        LappSide::Front if !permissions.front.contains(&FrontPermission::Http) => {
            Some(t!("settings.hosts_need_permission").into_owned())
        },
        LappSide::Back if !lapp.has_backend => Some(t!("settings.no_backend").into_owned()),
        LappSide::Back if !permissions.back.contains(&BackPermission::Http) => {
            Some(t!("settings.hosts_need_permission").into_owned())
        },
        _ => None,
    };

    let path = update_path(lapp);
    let add_vals = format!(r#"{{"field":"host_add","side":"{side_name}"}}"#);
    let all_vals = format!(r#"{{"field":"host_all","side":"{side_name}"}}"#);
    let placeholder = if open {
        t!("settings.host_placeholder").into_owned()
    } else {
        t!("settings.network_placeholder").into_owned()
    };
    let all_confirm = if allowed_all {
        t!("settings.confirm_listed_hosts").into_owned()
    } else {
        t!("settings.confirm_any_host").into_owned()
    };

    rsx! {
        @if !rows.is_empty() || !beyond.is_empty() || open {
            <CheckboxGroup label=(label_text.as_str())>
                @if let Some(unused) = &unused {
                    (note(unused.as_str()))
                }
                @for row in &rows {
                    <div class=(STACK_GAP_XS, " lapp-host")>
                        <Switch
                            name="value"
                            value="true"
                            checked=(row.allowed)
                            disabled=(row.fixed)
                            attrs=(control!(path, row.vals))
                        >
                            (row.label.as_str())
                        </Switch>
                        @if let Some(narrowing) = &row.narrowing {
                            (narrowing_controls(path.as_str(), narrowing))
                        }
                    </div>
                }
                @for (label, vals) in &beyond {
                    <div class=CLUSTER_GAP_XS>
                        <span>(label)</span>
                        (not_in_effect())
                        (action(path.as_str(), vals.as_str(), t!("settings.revoke").into_owned(), true))
                    </div>
                }
                @if open {
                    <Switch
                        name="value"
                        value="true"
                        checked=(allowed_all)
                        attrs=(control!(path, all_vals, "hx-confirm" = &all_confirm))
                    >
                        (t!("settings.any_host"))
                    </Switch>
                }
                // Any host, or a network inside one the manifest asks for.
                @if open || networks {
                    <form class=STACK_GAP_XS hx-post=(path.as_str()) hx-vals=(add_vals.as_str()) hx-swap="none">
                        <Input class=SIZE_SMALL name="host" placeholder=(placeholder.as_str()) />
                        <div>
                            <Button class=SIZE_SMALL appearance=Filled>(t!("settings.allow"))</Button>
                        </div>
                    </form>
                }
            </CheckboxGroup>
        }
    }
}

/// The narrowing of an allowed entry of the backend: its methods, the ports the manifest names,
/// and — for a network — another network inside it and other ports.
fn narrowing_controls<'a>(path: &'a str, narrowing: &'a Narrowing) -> impl Renderable + 'a {
    let (all_methods, all_vals) = &narrowing.all_methods;

    rsx! {
        <div class=(STACK_GAP_XS, " lapp-host-narrowing")>
            <div class=CLUSTER_GAP_XS>
                <span class="lapp-settings-label">(t!("settings.methods"))</span>
                <Checkbox name="value" value="true" checked=(*all_methods) attrs=(control!(path, all_vals))>
                    (t!("settings.all_methods"))
                </Checkbox>
                @for (method, chosen, vals) in &narrowing.methods {
                    <Checkbox name="value" value="true" checked=(*chosen) attrs=(control!(path, vals))>
                        (*method)
                    </Checkbox>
                }
            </div>
            @if !narrowing.ports.is_empty() {
                <div class=CLUSTER_GAP_XS>
                    <span class="lapp-settings-label">(t!("settings.ports_label"))</span>
                    @for (port, chosen, vals) in &narrowing.ports {
                        <Checkbox name="value" value="true" checked=(*chosen) attrs=(control!(path, vals))>
                            (port)
                        </Checkbox>
                    }
                </div>
            }
            @if let Some(edit) = &narrowing.edit {
                <form class=STACK_GAP_XS hx-post=(path) hx-vals=(edit.vals.as_str()) hx-swap="none">
                    <div class=CLUSTER_GAP_XS>
                        <Input
                            class=SIZE_SMALL
                            name="network"
                            value=(edit.network.as_str())
                            label=(t!("settings.network"))
                        />
                        @if let Some(ports) = &edit.ports {
                            <Input
                                class=SIZE_SMALL
                                name="ports"
                                value=(ports.as_str())
                                label=(t!("settings.ports_label"))
                                placeholder=(t!("settings.any_port"))
                            />
                        }
                    </div>
                    <div>
                        <Button class=SIZE_SMALL appearance=Outlined>(t!("settings.set"))</Button>
                    </div>
                </form>
            }
        </div>
    }
}

/// The requests to a lapp of the manifest: which lapp of this device it is, and the rules.
struct Outgoing {
    name: String,
    /// Whether the lapp it is bound to is not on this device.
    missing: bool,
    target_vals: String,
    /// The lapps to bind it to: name, how it reads, whether it is the one.
    targets: Vec<(String, String, bool)>,
    /// The rules the manifest asks for: whether each is allowed, and the values of its switch.
    rules: Vec<(String, bool, String)>,
    /// The allowed rules the manifest does not ask for.
    beyond: Vec<(String, String)>,
}

/// The requests of a lapp of this device to this one.
struct Incoming {
    name: String,
    missing: bool,
    rules: Vec<(String, String)>,
}

fn request_vals(direction: &str, lapp_name: &str, rule: &LappRequestRule, allow: bool) -> String {
    let mut vals = json!({ "field": "request", "direction": direction, "lapp": lapp_name, "rule": as_json(rule) });
    if allow {
        vals["value"] = "true".into();
    }
    vals.to_string()
}

fn outgoing_requests(lapp: &LappInfo, lapps: &[LappInfo]) -> Vec<Outgoing> {
    let asked = &lapp.manifest_settings.required.lapp_requests;
    let allowed = &lapp.user_settings.allowed.lapp_requests;

    let mut names: Vec<&str> = Vec::new();
    let of_manifest = asked.iter().filter(|requests| requests.outgoing.is_some());
    let of_user = allowed.iter().filter(|requests| requests.is_outgoing());
    for requests in of_manifest.chain(of_user) {
        if !names.contains(&requests.lapp_name.as_str()) {
            names.push(&requests.lapp_name);
        }
    }

    names
        .into_iter()
        .map(|name| {
            let asked_rules: Vec<&LappRequestRule> = lapp_request_rules(asked, name, true).collect();
            let allowed_rules: Vec<&LappRequestRule> = lapp_request_rules(allowed, name, true).collect();
            let target = allowed
                .iter()
                .find(|requests| requests.lapp_name == name && requests.is_outgoing())
                .map_or(name, |requests| requests.target());

            let mut targets: Vec<(String, String, bool)> = lapps
                .iter()
                .filter(|other| other.name != lapp.name)
                .map(|other| {
                    let label = format!("{} ({})", other.title(), other.name);
                    (other.name.to_string(), label, other.name.as_str() == target)
                })
                .collect();
            let missing = !targets.iter().any(|(_, _, is_target)| *is_target);
            // The lapp it is bound to stays the choice even when it is not there.
            if missing {
                targets.insert(0, (target.to_owned(), target.to_owned(), true));
            }

            Outgoing {
                name: name.to_owned(),
                // Not known without the list of the lapps.
                missing: missing && !lapps.is_empty(),
                target_vals: json!({ "field": "request_target", "lapp": name }).to_string(),
                targets,
                rules: asked_rules
                    .iter()
                    .map(|rule| {
                        let is_allowed = allowed_rules.iter().any(|allowed| allowed.covers(rule));
                        (
                            rule_label(rule),
                            is_allowed,
                            request_vals("outgoing", name, rule, false),
                        )
                    })
                    .collect(),
                beyond: allowed_rules
                    .iter()
                    .filter(|allowed| !asked_rules.iter().any(|rule| allowed.covers(rule)))
                    .map(|rule| (rule_label(rule), request_vals("outgoing", name, rule, false)))
                    .collect(),
            }
        })
        .collect()
}

fn incoming_requests(lapp: &LappInfo, lapps: &[LappInfo]) -> Vec<Incoming> {
    let allowed = &lapp.user_settings.allowed.lapp_requests;
    let mut callers: Vec<&str> = Vec::new();
    for requests in allowed.iter().filter(|requests| requests.incoming.is_some()) {
        if !callers.contains(&requests.lapp_name.as_str()) {
            callers.push(&requests.lapp_name);
        }
    }

    callers
        .into_iter()
        .map(|caller| Incoming {
            name: caller.to_owned(),
            missing: !lapps.is_empty() && !lapps.iter().any(|other| other.name.as_str() == caller),
            rules: lapp_request_rules(allowed, caller, false)
                .map(|rule| (rule_label(rule), request_vals("incoming", caller, rule, false)))
                .collect(),
        })
        .collect()
}

/// The rules the installed lapps need of this one: what their manifests ask for of a lapp that is
/// this one — by its name, or as their users have bound it — and that this lapp does not take
/// yet. They are only offered: how the rule reads, and the values of the button that allows it.
fn suggested_requests(lapp: &LappInfo, lapps: &[LappInfo]) -> Vec<(String, String)> {
    let taken = &lapp.user_settings.allowed.lapp_requests;
    let mut suggested = Vec::new();

    for other in lapps.iter().filter(|other| other.name != lapp.name) {
        let caller = other.name.as_str();
        for asked in &other.manifest_settings.required.lapp_requests {
            let target = other
                .user_settings
                .allowed
                .lapp_requests
                .iter()
                .find(|requests| requests.lapp_name == asked.lapp_name && requests.is_outgoing())
                .map_or(asked.lapp_name.as_str(), |requests| requests.target());
            if target != lapp.name.as_str() {
                continue;
            }

            for rule in asked.outgoing.iter().flatten() {
                if !lapp_request_rules(taken, caller, false).any(|taken| taken.covers(rule)) {
                    let label = format!("{} ({caller}): {}", other.title(), rule_label(rule));
                    suggested.push((label, request_vals("incoming", caller, rule, true)));
                }
            }
        }
    }
    suggested
}

fn requests<'a>(lapp: &'a LappInfo, lapps: &'a [LappInfo]) -> impl Renderable + 'a {
    let path = update_path(lapp);
    let outgoing = outgoing_requests(lapp, lapps);
    let permissions = lapp.effective_permissions();
    let outgoing_unused =
        (!permissions.front.contains(&FrontPermission::LappsOutgoing)).then(|| t!("settings.outgoing_need_permission"));

    // Only a backend takes requests.
    let incoming = lapp.has_backend.then(|| incoming_requests(lapp, lapps));
    let suggested = if lapp.has_backend {
        suggested_requests(lapp, lapps)
    } else {
        Vec::new()
    };
    let incoming_unused =
        (!permissions.back.contains(&BackPermission::LappsIncoming)).then(|| t!("settings.incoming_need_permission"));
    let callers: Vec<(String, String)> = lapps
        .iter()
        .filter(|other| other.name != lapp.name)
        .map(|other| (other.name.to_string(), format!("{} ({})", other.title(), other.name)))
        .collect();
    let methods: Vec<(String, &str)> = HttpMethod::ALL
        .into_iter()
        .map(|method| (method_param(method), method.as_str()))
        .collect();

    rsx! {
        @if !outgoing.is_empty() {
            <div class=(STACK_GAP_S, " lapp-requests")>
                <strong class=LABEL>(t!("settings.outgoing_requests"))</strong>
                @if let Some(unused) = &outgoing_unused {
                    (note(unused.as_ref()))
                }
                @for requests in &outgoing {
                    <div class=(STACK_GAP_XS, " lapp-request-group")>
                        <div class=CLUSTER_GAP_XS>
                            <span>(t!("settings.requests_to", name = requests.name))</span>
                            @if requests.missing {
                                (not_installed())
                            }
                        </div>
                        <form
                            class=STACK_GAP_XS
                            hx-post=(path.as_str())
                            hx-vals=(requests.target_vals.as_str())
                            hx-swap="none"
                        >
                            <Select class=SIZE_SMALL name="target" label=(t!("settings.target"))>
                                @for (name, label, is_target) in &requests.targets {
                                    <SelectOption value=(name.as_str()) selected=(*is_target)>(label)</SelectOption>
                                }
                            </Select>
                            <div>
                                <Button class=SIZE_SMALL appearance=Filled>(t!("settings.set"))</Button>
                            </div>
                        </form>
                        @for (label, allowed, vals) in &requests.rules {
                            <Switch name="value" value="true" checked=(*allowed) attrs=(control!(path, vals))>
                                (label)
                            </Switch>
                        }
                        @for (label, vals) in &requests.beyond {
                            <div class=CLUSTER_GAP_XS>
                                <span>(label)</span>
                                (not_in_effect())
                                (action(path.as_str(), vals.as_str(), t!("settings.revoke").into_owned(), true))
                            </div>
                        }
                    </div>
                }
            </div>
        }
        @if let Some(incoming) = &incoming {
            <div class=(STACK_GAP_S, " lapp-requests")>
                <strong class=LABEL>(t!("settings.incoming_requests"))</strong>
                @if let Some(unused) = &incoming_unused {
                    (note(unused.as_ref()))
                }
                @for requests in incoming {
                    <div class=(STACK_GAP_XS, " lapp-request-group")>
                        <div class=CLUSTER_GAP_XS>
                            <span>(t!("settings.requests_from", name = requests.name))</span>
                            @if requests.missing {
                                (not_installed())
                            }
                        </div>
                        @for (label, vals) in &requests.rules {
                            <div class=CLUSTER_GAP_XS>
                                <span>(label)</span>
                                (action(path.as_str(), vals.as_str(), t!("settings.revoke").into_owned(), true))
                            </div>
                        }
                    </div>
                }
                @if !suggested.is_empty() {
                    <div class=(STACK_GAP_XS, " lapp-request-group")>
                        <span class="lapp-settings-label">(t!("settings.asked_requests"))</span>
                        @for (label, vals) in &suggested {
                            <div class=CLUSTER_GAP_XS>
                                <span>(label)</span>
                                (action(path.as_str(), vals.as_str(), t!("settings.allow").into_owned(), false))
                            </div>
                        }
                    </div>
                }
                <form
                    class=(STACK_GAP_XS, " lapp-request-group")
                    hx-post=(path.as_str())
                    hx-vals=r#"{"field":"request_add"}"#
                    hx-swap="none"
                >
                    <span class="lapp-settings-label">(t!("settings.new_request"))</span>
                    <div class=CLUSTER_GAP_XS>
                        <Select
                            class=SIZE_SMALL
                            name="caller"
                            label=(t!("settings.caller"))
                            placeholder=(t!("settings.caller_placeholder"))
                        >
                            @for (name, label) in &callers {
                                <SelectOption value=(name.as_str())>(label)</SelectOption>
                            }
                        </Select>
                        <Input
                            class=SIZE_SMALL
                            name="path"
                            label=(t!("settings.request_path"))
                            placeholder="/api/*"
                        />
                    </div>
                    <div class=CLUSTER_GAP_XS>
                        <span class="lapp-settings-label">(t!("settings.methods"))</span>
                        @for (name, method) in &methods {
                            <Checkbox name=(name.as_str()) value="true">(*method)</Checkbox>
                        }
                    </div>
                    (note(t!("settings.new_request_hint")))
                    <div>
                        <Button class=SIZE_SMALL appearance=Filled>(t!("settings.allow"))</Button>
                    </div>
                </form>
            </div>
        }
    }
}

/// The data directory in effect and the ways to another one and back to the default one. Either
/// asks the host what the change is about first, and the dialog asks the user ([`data_dir`]).
fn data_dir(lapp: &LappInfo) -> impl Renderable + '_ {
    let check = data_dir::check_path(&lapp.name);
    let own = lapp.user_settings.application.data_dir.is_some();
    let dir = lapp.data_dir.display().to_string();
    let source = if own {
        t!("settings.data_dir_own")
    } else {
        t!("settings.data_dir_default")
    };

    rsx! {
        @if lapp.has_backend {
            <div class=STACK_GAP_XS>
                <span class=LABEL>(t!("settings.data_dir"))</span>
                <div class=CLUSTER_GAP_XS>
                    <code class="lapp-data-dir">(dir)</code>
                    <span class="lapp-settings-label">(source)</span>
                </div>
                <form
                    class=STACK_GAP_XS
                    hx-post=(check.as_str())
                    hx-target=(data_dir::BODY_SELECTOR)
                    hx-swap="innerHTML"
                >
                    <Input
                        class=SIZE_SMALL
                        name="path"
                        placeholder=(t!("settings.data_dir_placeholder"))
                        hint=(t!("settings.data_dir_hint"))
                    />
                    <div class=CLUSTER_GAP_XS>
                        <Button class=SIZE_SMALL appearance=Filled>(t!("settings.data_dir_change"))</Button>
                        // Its own values go over those of the form: the default one is asked for.
                        @if own {
                            <Button
                                class=SIZE_SMALL
                                appearance=Outlined
                                attrs=(attrs!("type" = &"button"))
                                hx_post=(check.clone())
                                hx_vals=(data_dir::DEFAULT_VALS)
                                hx_target=(data_dir::BODY_SELECTOR)
                                hx_swap="innerHTML"
                            >
                                (t!("settings.data_dir_to_default"))
                            </Button>
                        }
                    </div>
                </form>
            </div>
        }
    }
}

fn web_data(lapp: &LappInfo) -> impl Renderable + '_ {
    let path = update_path(lapp);

    rsx! {
        // What a window keeps; unset by the host once the window has started with the cleaning.
        @if lapp.has_frontend {
            <Checkbox
                name="value"
                value="true"
                checked=(lapp.user_settings.application.clean_web_data)
                hint=(t!("settings.clean_web_data_hint"))
                attrs=(control!(path, r#"{"field":"clean_web_data"}"#))
            >
                (t!("settings.clean_web_data"))
            </Checkbox>
        }
    }
}

fn call_timeout(lapp: &LappInfo) -> impl Renderable + '_ {
    let path = update_path(lapp);
    let call_timeout = lapp
        .user_settings
        .application
        .call_timeout_ms
        .map(|timeout| timeout.to_string())
        .unwrap_or_default();

    rsx! {
        @if lapp.has_backend {
            <form class=STACK_GAP_XS hx-post=(path.as_str()) hx-vals=r#"{"field":"call_timeout"}"# hx-swap="none">
                <Input
                    class=SIZE_SMALL
                    input_type=(InputType::Number)
                    name="timeout"
                    value=(call_timeout.as_str())
                    label=(t!("settings.call_timeout"))
                    hint=(t!("settings.call_timeout_hint"))
                />
                <div>
                    <Button class=SIZE_SMALL appearance=Filled>(t!("settings.set"))</Button>
                </div>
            </form>
        }
    }
}

//! The user decisions about a lapp, on its page: enabled, autoload, the permissions and the HTTP
//! hosts its manifest asks for, the deadline of a call.
//!
//! Every control posts on `change` to `/lapps/<name>/update`: its `hx-vals` say what changes, and
//! the `value` of its switch or checkbox is in the request only when it is checked. The settings
//! are in [`Section`]s, and the answer renders anew only the one the change is in, so the page
//! does not move under the user.

use std::collections::HashMap;

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use laplace_settings::lapp::access::{BackPermission, FrontPermission, Permission};
use laplace_settings::lapp::network::Network;
use laplace_settings::lapp::update::UpdateQuery;
use laplace_settings::lapp::{HostTarget, HttpHostEntry, HttpHosts, LappInfo, LappSide};
use rust_i18n::t;
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::class::{CHECKBOX_GROUP_ITEMS, CLUSTER, GAP_S, GAP_XS, LABEL, SIZE_SMALL, STACK};
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::checkbox::Checkbox;
use wingy_hypertext::component::checkbox_group::CheckboxGroup;
use wingy_hypertext::component::input::{Input, InputType};
use wingy_hypertext::component::switch::Switch;

use crate::lapps;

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

/// A part of the settings that is rendered anew as a whole when a setting of it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    /// Enabled, autoload, cleaning the window data.
    General,
    Permissions(LappSide),
    Hosts(LappSide),
    CallTimeout,
}

impl Section {
    /// The section the change `params` of a control is in.
    pub fn of(params: &HashMap<String, String>) -> Option<Self> {
        let side = || match params.get("side").map(String::as_str) {
            Some("front") => Some(LappSide::Front),
            Some("back") => Some(LappSide::Back),
            _ => None,
        };

        match params.get("field")?.as_str() {
            "enabled" | "autoload" | "clean_web_data" => Some(Self::General),
            "permission" => side().map(Self::Permissions),
            "host" | "host_add" | "host_all" => side().map(Self::Hosts),
            "call_timeout" => Some(Self::CallTimeout),
            _ => None,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::General => "lapp-general",
            Self::Permissions(LappSide::Front) => "lapp-front-permissions",
            Self::Permissions(LappSide::Back) => "lapp-back-permissions",
            Self::Hosts(LappSide::Front) => "lapp-front-hosts",
            Self::Hosts(LappSide::Back) => "lapp-back-hosts",
            Self::CallTimeout => "lapp-call-timeout",
        }
    }
}

/// The change of `params`, the values of a form of [`section`].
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
            let entry: HttpHostEntry = serde_json::from_str(param("entry")).map_err(|err| err.to_string())?;
            if checked {
                query.allow_http_host(side()?, Some(entry))
            } else {
                query.deny_http_host(side()?, Some(entry))
            }
        },
        "host_add" => query.allow_http_host(side()?, Some(new_entry(side()?, param("host"))?)),
        "host_all" if checked => query.allow_http_host(side()?, None),
        "host_all" => query.deny_http_host(side()?, None),
        field => return Err(t!("settings.unknown_setting", field = field).into_owned()),
    })
}

/// A host the user types: for the back a network (`lan`, `loopback`, a CIDR) too.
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
    let valid = !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'*' | b':' | b'[' | b']'));
    if valid {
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

/// Every section of the settings of the lapp.
pub fn sections(lapp: &LappInfo) -> impl Renderable + '_ {
    rsx! {
        (section(lapp, Section::General, false))
        (section(lapp, Section::Permissions(LappSide::Front), false))
        (section(lapp, Section::Permissions(LappSide::Back), false))
        (section(lapp, Section::Hosts(LappSide::Front), false))
        (section(lapp, Section::Hosts(LappSide::Back), false))
        (section(lapp, Section::CallTimeout, false))
    }
}

/// A section of the settings of the lapp; an empty one is there too, so that it has where to come
/// out of band.
pub fn section(lapp: &LappInfo, section: Section, oob: bool) -> impl Renderable + '_ {
    rsx! {
        <div id=(section.id()) class="lapp-settings-section" hx-swap-oob=[oob.then_some("true")]>
            @match section {
                Section::General => { (general(lapp)) }
                Section::Permissions(side) => { (permissions(lapp, side)) }
                Section::Hosts(side) => { (hosts(lapp, side)) }
                Section::CallTimeout => { (call_timeout(lapp)) }
            }
        </div>
    }
}

fn general(lapp: &LappInfo) -> impl Renderable + '_ {
    let user = &lapp.user_settings;
    let path = update_path(lapp);

    rsx! {
        <div class=(STACK, " ", GAP_S)>
            <div class=(CLUSTER, " ", GAP_S)>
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
            // Unset by the host once the window has started with the cleaning.
            <Checkbox
                name="value"
                value="true"
                checked=(user.application.clean_web_data)
                hint=(t!("settings.clean_web_data_hint"))
                attrs=(control!(path, r#"{"field":"clean_web_data"}"#))
            >
                (t!("settings.clean_web_data"))
            </Checkbox>
        </div>
    }
}

fn permissions(lapp: &LappInfo, side: LappSide) -> impl Renderable + '_ {
    let required = &lapp.manifest_settings.required.permissions;
    let (permissions, title): (Vec<Permission>, _) = match side {
        LappSide::Front => (
            required.front.iter().copied().map(Permission::Front).collect(),
            t!("settings.front_permissions"),
        ),
        LappSide::Back => {
            // The implicit ones are given by the user without the manifest asking for them.
            let mut back = required.back.clone();
            if !back.contains(&BackPermission::LappsIncoming) {
                back.push(BackPermission::LappsIncoming);
            }
            (
                back.into_iter().map(Permission::Back).collect(),
                t!("settings.back_permissions"),
            )
        },
    };

    rsx! {
        @if !permissions.is_empty() {
            <CheckboxGroup bare=true>
                <legend class=LABEL><strong>(title)</strong></legend>
                <div class=CHECKBOX_GROUP_ITEMS>
                    @for &permission in &permissions {
                        (permission_switch(lapp, permission))
                    }
                </div>
            </CheckboxGroup>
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
            <form
                class=(CLUSTER, " ", GAP_XS, " wa-align-items-end")
                hx-post=(path.as_str())
                hx-vals=r#"{"field":"call_timeout"}"#
                hx-swap="none"
            >
                <Input
                    class=SIZE_SMALL
                    input_type=(InputType::Number)
                    name="timeout"
                    value=(call_timeout.as_str())
                    label=(t!("settings.call_timeout"))
                    hint=(t!("settings.call_timeout_hint"))
                />
                <Button class=SIZE_SMALL appearance=Outlined>(t!("settings.set"))</Button>
            </form>
        }
    }
}

fn update_path(lapp: &LappInfo) -> String {
    lapps::action_path(&lapp.name, "update")
}

fn permission_switch(lapp: &LappInfo, permission: Permission) -> impl Renderable + '_ {
    let (side, name) = match permission {
        Permission::Front(permission) => ("front", permission.as_str()),
        Permission::Back(permission) => ("back", permission.as_str()),
    };
    let allowed = lapp.user_settings.is_allowed(permission);
    // What the permission gives, with its name in the settings files as the hint.
    let label = t!(format!("permissions.{side}.{name}")).into_owned();
    let vals = format!(r#"{{"field":"permission","side":"{side}","name":"{name}"}}"#);
    let path = update_path(lapp);

    rsx! {
        <Switch name="value" value="true" checked=(allowed) hint=(name) attrs=(control!(path, vals))>
            (label)
        </Switch>
    }
}

fn hosts(lapp: &LappInfo, side: LappSide) -> impl Renderable + '_ {
    let (requested, user_hosts) = lapp.manifest_settings.required.network.http.hosts(side);
    let allowed = match side {
        LappSide::Front => &lapp.user_settings.allowed.network.http.front.hosts,
        LappSide::Back => &lapp.user_settings.allowed.network.http.back.hosts,
    };
    let (side_name, label_text) = match side {
        LappSide::Front => ("front", t!("settings.front_hosts").into_owned()),
        LappSide::Back => ("back", t!("settings.back_hosts").into_owned()),
    };
    let asks_all = matches!(requested, HttpHosts::All);
    let allowed_all = matches!(allowed, HttpHosts::All);

    // The entries of the manifest, and those the user has added.
    let mut entries: Vec<HttpHostEntry> = match requested {
        HttpHosts::List(entries) => entries.clone(),
        HttpHosts::All => Vec::new(),
    };

    if let HttpHosts::List(allowed) = allowed {
        for entry in allowed {
            if !entries.iter().any(|known| known.target.is_same(&entry.target)) {
                entries.push(entry.clone());
            }
        }
    }

    let is_allowed = move |entry: &HttpHostEntry| match allowed {
        HttpHosts::All => true,
        HttpHosts::List(allowed) => allowed.iter().any(|allowed| allowed.target.is_same(&entry.target)),
    };
    let entry_vals = move |entry: &HttpHostEntry| {
        serde_json::json!({ "field": "host", "side": side_name, "entry": serde_json::to_string(entry).unwrap_or_default() })
            .to_string()
    };

    // Every entry with whether it is allowed and the values of its switch.
    let entries: Vec<_> = entries
        .into_iter()
        .map(|entry| {
            let vals = entry_vals(&entry);
            (is_allowed(&entry), host_target_label(&entry.target), vals)
        })
        .collect();

    let open = asks_all || user_hosts;
    let path = update_path(lapp);
    let add_vals = format!(r#"{{"field":"host_add","side":"{side_name}"}}"#);
    let all_vals = format!(r#"{{"field":"host_all","side":"{side_name}"}}"#);
    let placeholder = t!("settings.host_placeholder").into_owned();
    let all_confirm = if allowed_all {
        t!("settings.confirm_listed_hosts").into_owned()
    } else {
        t!("settings.confirm_any_host").into_owned()
    };

    rsx! {
        @if !entries.is_empty() || open {
            <CheckboxGroup label=(label_text.as_str())>
                @for (allowed, label, vals) in &entries {
                    <Switch name="value" value="true" checked=(*allowed) attrs=(control!(path, vals))>
                        (label)
                    </Switch>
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
                @if open {
                    <form class=(CLUSTER, " ", GAP_XS) hx-post=(path.as_str()) hx-vals=(add_vals.as_str()) hx-swap="none">
                        <Input class=SIZE_SMALL name="host" placeholder=(placeholder.as_str()) />
                        <Button class=SIZE_SMALL appearance=Outlined>(t!("settings.allow"))</Button>
                    </form>
                }
            </CheckboxGroup>
        }
    }
}

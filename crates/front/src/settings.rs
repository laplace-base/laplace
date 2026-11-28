//! The user decisions about a lapp, in the expandable part of its row: enabled, autoload, the
//! permissions and the HTTP hosts its manifest asks for.
//!
//! Every control posts on `change` to `/lapps/<name>/update`: its `hx-vals` say what changes, and
//! the `value` of its switch or checkbox is in the request only when it is checked.

use std::collections::HashMap;

use hypertext::prelude::{GlobalAttributes, HtmxAttributes, hypertext_elements};
use hypertext::{Renderable, rsx};
use iconic::fontawesome;
use laplace_settings::lapp::access::{BackPermission, FrontPermission, Permission};
use laplace_settings::lapp::network::Network;
use laplace_settings::lapp::update::UpdateQuery;
use laplace_settings::lapp::{HostTarget, HttpHostEntry, HttpHosts, LappInfo, LappSide};
use wingy_hypertext::appearance::Appearance::*;
use wingy_hypertext::attributes::CommonAttributeSetters;
use wingy_hypertext::attrs;
use wingy_hypertext::class::{CHECKBOX_GROUP_ITEMS, CLUSTER, GAP_L, GAP_S, GAP_XS, ICON, LABEL, SIZE_SMALL, STACK};
use wingy_hypertext::component::button::Button;
use wingy_hypertext::component::checkbox::Checkbox;
use wingy_hypertext::component::checkbox_group::CheckboxGroup;
use wingy_hypertext::component::input::Input;
use wingy_hypertext::component::switch::Switch;
use wingy_hypertext::layout::details::{Details, DetailsBody, DetailsHeader};

use crate::lapps::row_selector;

/// The htmx attributes of a control: posted to `$path` on `change`, with `$vals` and its own input;
/// the answer replaces `$target`, the row of the lapp.
macro_rules! control {
    ($path:expr, $target:expr, $vals:expr $(, $name:tt = $value:expr)*) => {
        attrs!(
            "hx-post" = &$path,
            "hx-trigger" = &"change",
            "hx-vals" = &$vals,
            "hx-include" = &"find input",
            "hx-target" = &$target,
            "hx-swap" = &"outerHTML"
            $(, $name = $value)*
        )
    };
}

/// The change of `params`, the values of a form of [`section`].
pub fn query(name: &str, params: &HashMap<String, String>) -> Result<UpdateQuery, String> {
    let param = |key: &str| params.get(key).map(String::as_str).unwrap_or_default();
    let checked = params.contains_key("value");
    let side = || match param("side") {
        "front" => Ok(LappSide::Front),
        "back" => Ok(LappSide::Back),
        side => Err(format!("Unknown side '{side}'")),
    };
    let query = UpdateQuery::new(name);

    Ok(match param("field") {
        "enabled" => query.enabled(checked),
        "autoload" => query.autoload(checked),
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
        field => return Err(format!("Unknown setting '{field}'")),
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
        Err(format!("'{text}' is not a host"))
    }
}

/// How an entry reads: a network in words, a host as it is.
fn label(target: &HostTarget) -> String {
    match target {
        HostTarget::Host(host) => host.clone(),
        HostTarget::Network { network, ports } => {
            let network = match network {
                Network::Lan => "the local network".to_owned(),
                Network::Loopback => "this device".to_owned(),
                net => net.to_string(),
            };
            match ports {
                Some(ports) => format!(
                    "{network}, ports {}",
                    ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")
                ),
                None => network,
            }
        },
    }
}

/// The settings of the lapp, collapsed unless `open`.
pub fn details(lapp: &LappInfo, open: bool) -> impl Renderable + '_ {
    rsx! {
        <Details open=(open)>
            <DetailsHeader open=(open)>
                <div class=(CLUSTER, " ", GAP_S)>
                    <span class=ICON>(fontawesome::solid::Gear)</span>
                    <span>"Settings"</span>
                </div>
            </DetailsHeader>
            <DetailsBody>(section(lapp))</DetailsBody>
        </Details>
    }
}

fn section(lapp: &LappInfo) -> impl Renderable + '_ {
    let user = &lapp.user_settings;
    let required = &lapp.manifest_settings.required;
    let data_dir = user
        .application
        .data_dir
        .as_ref()
        .map_or_else(|| "the default one".to_owned(), |dir| dir.display().to_string());

    let path = update_path(lapp);
    let target = row_selector(&lapp.name);

    rsx! {
        <div class=(STACK, " ", GAP_L, " lapp-settings")>
            <div class=(CLUSTER, " ", GAP_S)>
                <Switch name="value" value="true" checked=(user.enabled()) attrs=(control!(path, target, r#"{"field":"enabled"}"#))>
                    "Enabled"
                </Switch>
                <Checkbox
                    name="value"
                    value="true"
                    checked=(user.autoload())
                    disabled=(!user.enabled())
                    attrs=(control!(path, target, r#"{"field":"autoload"}"#))
                >
                    "Autoload"
                </Checkbox>
            </div>
            @if !required.permissions.front.is_empty() {
                <CheckboxGroup bare=true>
                    <legend class=LABEL><strong>"Frontend permissions"</strong></legend>
                    <div class=CHECKBOX_GROUP_ITEMS>
                        @for &permission in &required.permissions.front {
                            (permission_switch(lapp, Permission::Front(permission)))
                        }
                    </div>
                </CheckboxGroup>
            }
            @if !required.permissions.back.is_empty() {
                <CheckboxGroup bare=true>
                    <legend class=LABEL><strong>"Backend permissions"</strong></legend>
                    <div class=CHECKBOX_GROUP_ITEMS>
                        @for &permission in &required.permissions.back {
                            (permission_switch(lapp, Permission::Back(permission)))
                        }
                    </div>
                </CheckboxGroup>
            }
            (hosts(lapp, LappSide::Front))
            (hosts(lapp, LappSide::Back))
            <span class="lapp-settings-label">"Data directory: " (data_dir)</span>
        </div>
    }
}

fn update_path(lapp: &LappInfo) -> String {
    format!("/lapps/{}/update", lapp.name)
}

fn permission_switch(lapp: &LappInfo, permission: Permission) -> impl Renderable + '_ {
    let (side, name) = match permission {
        Permission::Front(permission) => ("front", permission.as_str()),
        Permission::Back(permission) => ("back", permission.as_str()),
    };
    // The implicit ones are always given.
    let implicit = permission.is_implicit();
    let allowed = implicit || lapp.user_settings.is_allowed(permission);
    let hint = match permission {
        Permission::Front(FrontPermission::InvokeBack) => "The frontend talks to its backend",
        _ => "",
    };
    let vals = format!(r#"{{"field":"permission","side":"{side}","name":"{name}"}}"#);
    let path = update_path(lapp);
    let target = row_selector(&lapp.name);

    rsx! {
        // A switch without a hint renders no hint element.
        @if hint.is_empty() {
            <Switch name="value" value="true" checked=(allowed) disabled=(implicit) attrs=(control!(path, target, vals))>
                (name)
            </Switch>
        } @else {
            <Switch name="value" value="true" checked=(allowed) disabled=(implicit) hint=(hint) attrs=(control!(path, target, vals))>
                (name)
            </Switch>
        }
    }
}

fn hosts(lapp: &LappInfo, side: LappSide) -> impl Renderable + '_ {
    let (requested, user_hosts) = lapp.manifest_settings.required.network.http.hosts(side);
    let allowed = match side {
        LappSide::Front => &lapp.user_settings.allowed.network.http.front.hosts,
        LappSide::Back => &lapp.user_settings.allowed.network.http.back.hosts,
    };
    let (side_name, label_text) = match side {
        LappSide::Front => ("front", "Frontend hosts"),
        LappSide::Back => ("back", "Backend hosts"),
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
            (is_allowed(&entry), label(&entry.target), vals)
        })
        .collect();
    let open = asks_all || user_hosts;
    let path = update_path(lapp);
    let target = row_selector(&lapp.name);
    let add_vals = format!(r#"{{"field":"host_add","side":"{side_name}"}}"#);
    let all_vals = format!(r#"{{"field":"host_all","side":"{side_name}"}}"#);
    let all_confirm = if allowed_all {
        "Allow only the hosts listed?"
    } else {
        "Allow the lapp any host?"
    };

    rsx! {
        @if !entries.is_empty() || open {
            <CheckboxGroup label=(label_text)>
                @for (allowed, label, vals) in &entries {
                    <Switch name="value" value="true" checked=(*allowed) attrs=(control!(path, target, vals))>
                        (label)
                    </Switch>
                }
                @if open {
                    <Switch
                        name="value"
                        value="true"
                        checked=(allowed_all)
                        attrs=(control!(path, target, all_vals, "hx-confirm" = &all_confirm))
                    >
                        "Any host"
                    </Switch>
                }
                @if open {
                    <form class=(CLUSTER, " ", GAP_XS) hx-post=(path.as_str()) hx-vals=(add_vals.as_str()) hx-target=(target.as_str()) hx-swap="outerHTML">
                        <Input class=SIZE_SMALL name="host" placeholder="host, host:port, *.domain" />
                        <Button class=SIZE_SMALL appearance=Outlined>"Allow"</Button>
                    </form>
                }
            </CheckboxGroup>
        }
    }
}

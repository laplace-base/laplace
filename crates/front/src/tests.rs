//! What the pages render of the lapps: the markup is all the launcher is, outside of a webview.

use std::collections::HashMap;

use hypertext::RenderableExt;
use laplace_settings::lapp::access::{BackPermission, FrontPermission};
use laplace_settings::lapp::update::{DataDirInfo, RequestDirection, UpdateQuery};
use laplace_settings::lapp::{
    BackState, HostTarget, HttpHostEntry, HttpHosts, HttpMethod, HttpMethods, LappInfo, LappManifestSettings,
    LappRequestRule, LappRequestsSettings, LappSide, LappUserSettings,
};

use crate::settings::Section;
use crate::{dashboard, data_dir, lapp, lapps, nav, render_root, settings};

const MANIFEST: &str = r#"
[application]
title = "Echo <b>"
version = "0.1.0"

[required.permissions]
front = ["invoke_back", "http"]
back = ["http"]

[required.network.http.front]
hosts = ["api.org"]
"#;

/// An enabled lapp with a frontend, an icon and a backend that is not running.
fn lapp(name: &str) -> LappInfo {
    lapp_of(name, MANIFEST)
}

/// The same with the manifest `manifest`.
fn lapp_of(name: &str, manifest: &str) -> LappInfo {
    let manifest_settings: LappManifestSettings = toml::from_str(manifest).unwrap();
    let user_settings = LappUserSettings::new(&manifest_settings);

    LappInfo {
        name: serde_json::from_value(name.into()).unwrap(),
        manifest_settings,
        user_settings,
        has_backend: true,
        is_running: false,
        back_state: BackState::Stopped,
        busy_ms: None,
        is_stopping: false,
        publisher_fingerprint: None,
        has_frontend: true,
        has_icon: true,
        data_dir: format!("/lapps/data/{name}").into(),
    }
}

fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

/// The values of every control of `html`, as the request of the control carries them.
fn controls(html: &str) -> Vec<HashMap<String, String>> {
    html.split("hx-vals=\"")
        .skip(1)
        .map(|rest| {
            let vals = rest[..rest.find('"').unwrap()]
                .replace("&quot;", "\"")
                .replace("&amp;", "&");
            let vals: HashMap<String, serde_json::Value> = serde_json::from_str(&vals).unwrap();
            vals.into_iter()
                .map(|(key, value)| (key, value.as_str().unwrap().to_owned()))
                .collect()
        })
        .collect()
}

/// The values of the control of `field` that has `text` among its values.
fn control(html: &str, field: &str, text: &str) -> HashMap<String, String> {
    controls(html)
        .into_iter()
        .find(|vals| {
            vals.get("field").is_some_and(|name| name == field) && vals.values().any(|value| value.contains(text))
        })
        .unwrap_or_else(|| panic!("no control '{field}' with '{text}': {html}"))
}

fn checked(mut vals: HashMap<String, String>) -> HashMap<String, String> {
    vals.insert("value".into(), "true".into());
    vals
}

fn running(mut lapp: LappInfo, state: BackState) -> LappInfo {
    lapp.is_running = true;
    lapp.back_state = state;
    lapp
}

fn disabled(mut lapp: LappInfo) -> LappInfo {
    lapp.user_settings.set_enabled(false);
    lapp
}

fn html(part: impl hypertext::Renderable) -> String {
    part.render().into_inner()
}

#[test]
fn shell_asks_for_the_page_of_the_path_and_marks_it_in_the_drawer() {
    let shell = render_root("/lapps/echo");
    assert!(
        shell.contains(r#"id="page""#) && shell.contains(r#"hx-get="/lapps/echo""#),
        "{shell}"
    );
    assert!(shell.contains(r#"data-drawer="open nav-drawer""#), "{shell}");
    // What asks for a refresh says itself that its answer goes nowhere: the router reads the swap
    // of the element, not of the request.
    assert!(
        shell.contains(r#"hx-post="/refresh" hx-trigger="refresh-lapps from:body" hx-swap="none""#),
        "{shell}"
    );
    assert!(
        shell.contains(r#"id="notices""#) && shell.contains(r#"id="add-lapp""#),
        "{shell}"
    );
    assert_eq!(shell.matches("nav-item current").count(), 1, "{shell}");

    // The start page of the window is the dashboard, a path that is no page is told so.
    assert!(render_root("/index.html").contains(r#"hx-get="/""#));
    assert!(render_root("/no/such").contains(r#"hx-get="/not-found""#));

    let nav = html(nav::nav(&nav::Page::Notifications, true));
    assert!(nav.contains(r#"hx-swap-oob="true""#), "{nav}");
    assert!(nav.contains(r#"data-dialog="open add-lapp""#), "{nav}");
    assert_eq!(nav.matches(r#"data-nav="""#).count(), 4, "{nav}");
}

#[test]
fn tile_opens_starts_or_does_nothing() {
    let tile = |lapp: &LappInfo| html(dashboard::grid(std::slice::from_ref(lapp), false));

    let open = tile(&lapp("echo"));
    assert!(
        open.contains(r#"<button type="button" class="tile-open" hx-post="/lapps/echo/open""#),
        "{open}"
    );
    assert!(open.contains(r#"data-context-menu="tile-menu-echo""#), "{open}");
    assert!(open.contains(r#"id="tile-menu-echo""#), "{open}");
    assert!(open.contains(r#"src="/.laplace/icons/echo.png""#), "{open}");
    // The title of the manifest is text, never markup.
    assert!(open.contains("Echo &lt;b&gt;") && !open.contains("<b>"), "{open}");

    let mut back_only = lapp("echo");
    back_only.has_frontend = false;
    back_only.has_icon = false;
    let start = tile(&back_only);
    assert!(
        start.contains(r#"hx-post="/lapps/echo/start""#) && !start.contains("<img"),
        "{start}"
    );

    // The status is the look of the tile and its hint, never a badge.
    let idle = tile(&running(lapp("echo"), BackState::Running));
    assert!(
        idle.contains(r#"class="tile tile-running" title="running""#) && !idle.contains("badge"),
        "{idle}"
    );
    assert!(open.contains(r#"<div class="tile" data-context-menu"#), "{open}");
    let mut stopping = running(lapp("echo"), BackState::Busy);
    stopping.is_stopping = true;
    assert!(tile(&stopping).contains(r#"class="tile tile-stopping" title="stopping""#));

    // Running already: the tile asks nothing, the menu stops.
    let run = tile(&running(back_only, BackState::Busy));
    assert!(
        run.contains(r#"class="tile tile-busy" title="busy 0 s""#) && !run.contains("badge"),
        "{run}"
    );
    assert!(!run.contains("<button type=\"button\" class=\"tile-open\""), "{run}");
    assert!(
        run.contains(r#"hx-post="/lapps/echo/stop""#) && run.contains("terminate"),
        "{run}"
    );

    let off = tile(&disabled(lapp("echo")));
    assert!(
        off.contains("tile tile-disabled") && !off.contains("/lapps/echo/open"),
        "{off}"
    );
    // The menu of a disabled lapp still leads to its page.
    assert!(
        off.contains(r#"hx-get="/lapps/echo""#) && off.contains(r#"hx-post="/removal/echo""#),
        "{off}"
    );

    let refreshed = html(dashboard::grid(&[], true));
    assert!(refreshed.contains(r#"id="dashboard""#) && refreshed.contains(r#"hx-swap-oob="true""#));
}

#[test]
fn actions_follow_the_state_of_the_backend() {
    let actions = |lapp: &LappInfo| {
        let actions = lapps::Actions::of(lapp);
        (actions.open, actions.start, actions.stop, actions.terminate)
    };

    assert_eq!(actions(&lapp("echo")), (true, false, false, false));
    assert_eq!(
        actions(&running(lapp("echo"), BackState::Running)),
        (true, false, true, false)
    );
    assert_eq!(
        actions(&running(lapp("echo"), BackState::Busy)),
        (true, false, true, true)
    );
    assert_eq!(actions(&disabled(lapp("echo"))), (false, false, false, false));

    let mut stopping = running(lapp("echo"), BackState::Running);
    stopping.is_stopping = true;
    assert_eq!(actions(&stopping), (true, false, true, true));

    let mut back_only = lapp("echo");
    back_only.has_frontend = false;
    assert_eq!(actions(&back_only), (false, true, false, false));
    assert_eq!(
        actions(&running(back_only, BackState::Starting)),
        (false, false, true, false)
    );

    let mut front_only = lapp("echo");
    front_only.has_backend = false;
    assert_eq!(actions(&front_only), (true, false, false, false));
}

#[test]
fn settings_change_renders_its_section_only() {
    for (pairs, sections) in [
        (&[("field", "enabled")][..], vec![Section::General]),
        (&[("field", "autoload")], vec![Section::General]),
        (&[("field", "title")], vec![Section::Title]),
        (&[("field", "description")], vec![Section::Description]),
        // The field of the tags stays under the user; only what is said under it comes anew.
        (&[("field", "tags")], vec![Section::TagsNote]),
        (&[("field", "tags_default")], vec![Section::Tags]),
        (&[("field", "clean_web_data")], vec![Section::WebData]),
        // A permission is seen where it is given and where the decisions it puts into effect are.
        (&[("field", "permission"), ("side", "back")], vec![
            Section::Permissions(LappSide::Back),
            Section::Hosts(LappSide::Back),
            Section::Requests,
        ]),
        (&[("field", "host_add"), ("side", "front")], vec![Section::Hosts(
            LappSide::Front,
        )]),
        (&[("field", "host_ports"), ("side", "back")], vec![Section::Hosts(
            LappSide::Back,
        )]),
        (&[("field", "request_target")], vec![Section::Requests]),
        (&[("field", "call_timeout")], vec![Section::CallTimeout]),
        (&[("field", "permission")], vec![]),
        (&[("field", "other")], vec![]),
        (&[], vec![]),
    ] {
        assert_eq!(Section::of(&params(pairs)), sections, "{pairs:?}");
    }
    // A change of the tags that has failed: the field, with the tags as they are.
    assert_eq!(Section::of_failed(&params(&[("field", "tags")])), vec![Section::Tags]);
    assert_eq!(Section::of_failed(&params(&[("field", "title")])), vec![Section::Title]);
    // The title, the description and the tags are in the head of the page too.
    assert!(Section::changes_about(&params(&[("field", "tags")])));
    assert!(Section::changes_about(&params(&[("field", "description")])));
    assert!(!Section::changes_about(&params(&[("field", "enabled")])));

    let lapp = lapp("echo");
    let all = html(settings::sections(&lapp, &[]));
    for id in [
        "lapp-general",
        "lapp-title",
        "lapp-description",
        "lapp-tags",
        "lapp-tags-note",
        "lapp-front-permissions",
        "lapp-back-permissions",
        "lapp-front-hosts",
        "lapp-back-hosts",
        "lapp-requests",
        "lapp-data-dir",
        "lapp-web-data",
        "lapp-call-timeout",
    ] {
        assert_eq!(all.matches(&format!(r#"id="{id}""#)).count(), 1, "{id}: {all}");
    }
    assert!(!all.contains("hx-swap-oob") && !all.contains("outerHTML"), "{all}");
    assert!(
        all.contains(r#"hx-post="/lapps/echo/update""#) && all.contains("api.org"),
        "{all}"
    );

    let one = html(settings::section(
        &lapp,
        &[],
        Section::Permissions(LappSide::Front),
        true,
    ));
    assert!(one.starts_with(r#"<div id="lapp-front-permissions""#), "{one}");
    assert!(
        one.contains(r#"hx-swap-oob="true""#) && one.contains("invoke_back"),
        "{one}"
    );
    assert!(!one.contains("lapp-general"), "{one}");

    let status = html(lapp::status(&running(lapp, BackState::Running), true));
    assert!(
        status.starts_with(r#"<div id="lapp-status""#) && status.contains("/lapps/echo/stop"),
        "{status}"
    );
}

/// A lapp that asks for everything there is to decide.
const FULL_MANIFEST: &str = r#"
[application]
title = "Full"
description = "Asks for everything"
tags = ["a", "b"]

[required.permissions]
front = ["invoke_back", "http", "lapps_outgoing"]
back = ["http", "database"]

[required.network.http.front]
hosts = ["cdn.org"]

[required.network.http.back]
hosts = ["api.org", { network = "lan", ports = [80, 8080] }, { network = "loopback" }]
methods = ["get", "post"]

[[required.lapp_requests]]
lapp_name = "todo"
outgoing = [{ methods = ["get"], request = "/api/*" }]
"#;

/// The groups of the settings `html` shows, each with whether it is open from the start.
fn groups(html: &str) -> Vec<(&str, bool)> {
    html.split("<details ")
        .skip(1)
        .map(|rest| {
            let attributes = &rest[..rest.find('>').unwrap()];
            let summary = &rest[rest.find("details-summary\">").unwrap() + "details-summary\">".len()..];
            let summary = summary.strip_prefix("<strong>").unwrap_or(summary);
            (&summary[..summary.find('<').unwrap()], attributes.contains(" open"))
        })
        .collect()
}

fn headings(html: &str) -> Vec<&str> {
    groups(html).into_iter().map(|(title, _)| title).collect()
}

#[test]
fn groups_are_those_the_lapp_has_something_to_decide_in() {
    let full = lapp_of("full", FULL_MANIFEST);
    let all = html(settings::sections(&full, &[]));
    // Every group is a block that opens; the general settings and the permissions are open.
    assert_eq!(groups(&all), [
        ("General", true),
        ("Description and tags", false),
        ("Permissions", true),
        ("Network", false),
        ("Requests between lapps", false),
        ("Data", false),
        ("Execution", false)
    ]);
    // The title is with the general settings, the description with the tags.
    let about =
        &all[all.find(r#"id="lapp-group-about""#).unwrap()..all.find(r#"id="lapp-group-permissions""#).unwrap()];
    assert!(
        about.contains(r#"id="lapp-description""#) && about.contains(r#"id="lapp-tags""#),
        "{about}"
    );
    assert!(
        !about.contains(r#"id="lapp-title""#) && !about.contains(r#"id="lapp-general""#),
        "{about}"
    );

    // Without a backend what the manifest asks for is still there, told as not in effect; what
    // only a backend has — the requests it takes, its data directory, its deadline — is not.
    let mut front_only = full.clone();
    front_only.has_backend = false;
    let all = html(settings::sections(&front_only, &[]));
    assert_eq!(headings(&all), [
        "General",
        "Description and tags",
        "Permissions",
        "Network",
        "Requests between lapps",
        "Data"
    ]);
    assert!(all.contains("Its database") && all.contains("api.org"), "{all}");
    assert_eq!(all.matches("The lapp has no backend").count(), 2, "{all}");
    assert!(
        !all.contains("lapps_incoming") && !all.contains("Requests of other lapps to this one"),
        "{all}"
    );
    assert!(all.contains("Requests of this lapp to other lapps"), "{all}");
    assert!(
        !all.contains("/data-dir/full") && !all.contains("call_timeout"),
        "{all}"
    );
    // An empty section is there to come out of band into, without content.
    assert!(
        all.contains(r#"<div id="lapp-call-timeout" class="lapp-settings-section"></div>"#),
        "{all}"
    );
    assert!(all.contains("clean_web_data"), "{all}");

    // A lapp that asks for nothing and has nothing but a page: no permissions, network or requests.
    let mut plain = lapp_of("plain", "[application]\ntitle = \"Plain\"\n");
    plain.has_backend = false;
    assert_eq!(headings(&html(settings::sections(&plain, &[]))), [
        "General",
        "Description and tags",
        "Data"
    ]);
    plain.has_frontend = false;
    assert_eq!(headings(&html(settings::sections(&plain, &[]))), [
        "General",
        "Description and tags"
    ]);
}

#[test]
fn title_and_description_are_fields_that_tell_the_manifest_from_the_user() {
    let mut lapp = lapp_of("full", FULL_MANIFEST);
    let texts = |lapp: &LappInfo| {
        [Section::Title, Section::Description]
            .map(|section| html(settings::section(lapp, &[], section, false)))
            .concat()
    };

    // Not set: empty fields with the values of the manifest as placeholders, nothing to give back.
    let unset = texts(&lapp);
    assert!(
        unset.contains(r#"name="text" value="" placeholder="Full""#)
            && unset.contains(r#"placeholder="Asks for everything""#),
        "{unset}"
    );
    assert_eq!(unset.matches("From the manifest").count(), 2, "{unset}");
    assert!(
        !unset.contains("Back to the manifest") && unset.contains("<textarea"),
        "{unset}"
    );
    assert_eq!(
        settings::query("full", &checked(params(&[("field", "title"), ("text", "Mine")]))).unwrap(),
        UpdateQuery::new("full").title("Mine")
    );

    // Set: the own value in the field, the one of the manifest under it and the way back.
    lapp.user_settings.application.title = Some("Mine <i>".into());
    lapp.user_settings.application.description = Some("My own".into());
    let set = texts(&lapp);
    assert!(set.contains(r#"value="Mine &lt;i&gt;" placeholder="Full""#), "{set}");
    assert!(
        set.contains("In the manifest: Full") && set.contains("In the manifest: Asks for everything"),
        "{set}"
    );
    assert!(set.contains("My own</textarea>"), "{set}");
    let back = controls(&set)
        .into_iter()
        .find(|vals| vals["field"] == "title" && vals.contains_key("text"))
        .unwrap();
    assert_eq!(back.get("text").map(String::as_str), Some(""), "{set}");
    assert_eq!(
        settings::query("full", &back).unwrap(),
        UpdateQuery::new("full").title("")
    );
    assert_eq!(set.matches("Back to the manifest").count(), 2, "{set}");

    // The head of the page shows what is in effect, and comes out of band after a change.
    assert!(html(lapp::status(&lapp, true)).contains("Mine &lt;i&gt;"));
    let about = html(lapp::about(&lapp, true));
    assert!(
        about.starts_with(r#"<div id="lapp-about""#) && about.contains("hx-swap-oob"),
        "{about}"
    );
    assert!(
        about.contains("My own") && !about.contains("Asks for everything"),
        "{about}"
    );

    // A manifest without a title: the name is what is in effect.
    let untitled = lapp_of("plain", "[application]\n");
    assert!(texts(&untitled).contains(r#"placeholder="plain""#));
}

#[test]
fn tags_are_those_in_effect_and_any_change_makes_them_the_own_ones() {
    let mut lapp = lapp_of("full", FULL_MANIFEST);
    let tags = |lapp: &LappInfo| html(settings::section(lapp, &[], Section::Tags, false));
    let own = |tags: &[&str]| Some(tags.iter().map(|tag| tag.to_string()).collect::<Vec<_>>());

    // The field has the tags in effect, each submitted under the name of the list, and asks for
    // the change after a tag is added or removed.
    let of_manifest = tags(&lapp);
    assert!(of_manifest.contains("From the manifest") && !of_manifest.contains("Back to the manifest"));
    assert!(
        of_manifest.contains("tag-input")
            && of_manifest.contains(r#"name="tags[]" value="a""#)
            && of_manifest.contains(r#"name="tags[]" value="b""#)
            && of_manifest.contains(r#"hx-trigger="wg-add-tags, wg-remove-tag""#)
            // All the hidden inputs of the tags are in the request, not the first input of the field.
            && of_manifest.contains(r#"hx-include="find .tag-input-values""#)
            && of_manifest.contains(r#"<div class="tag-input-values""#),
        "{of_manifest}"
    );
    // What comes after a change is inside of the section, apart from the field.
    let note = html(settings::section(&lapp, &[], Section::TagsNote, true));
    assert!(
        note.starts_with(r#"<div id="lapp-tags-note""#)
            && !note.contains("tag-input")
            && of_manifest.contains(&note.replace(r#" hx-swap-oob="true""#, "")),
        "{note}"
    );

    // The request carries all the tags of the field, as `main.js` hands a list over.
    let mut change = control(&of_manifest, "tags", "");
    change.insert("tags[]".into(), r#"["a","b","c"]"#.into());
    assert_eq!(
        settings::query("full", &change).unwrap(),
        UpdateQuery::new("full").tags(own(&["a", "b", "c"]))
    );
    // No tag left in the field: the own empty list.
    change.remove("tags[]");
    assert_eq!(
        settings::query("full", &change).unwrap(),
        UpdateQuery::new("full").tags(own(&[]))
    );
    change.insert("tags[]".into(), "a".into());
    assert!(settings::query("full", &change).is_err());

    // A tag with a comma is not split by it.
    lapp.user_settings.application.tags = own(&["a, b", "c"]);
    let with_comma = tags(&lapp);
    assert!(
        with_comma.contains(r#"name="tags[]" value="a, b""#) && with_comma.contains(r#"name="tags[]" value="c""#),
        "{with_comma}"
    );

    lapp.user_settings.application.tags = own(&[]);
    let none = tags(&lapp);
    assert!(
        !none.contains(r#"type="hidden""#) && none.contains("Your own list"),
        "{none}"
    );
    assert_eq!(
        settings::query("full", &control(&none, "tags_default", "")).unwrap(),
        UpdateQuery::new("full").tags(None)
    );
    assert!(html(lapp::about(&lapp_of("full", FULL_MANIFEST), false)).contains("pill"));
    assert!(!html(lapp::about(&lapp, false)).contains("pill"));
}

fn network(network: &str, ports: Option<&[u16]>, methods: Option<&[HttpMethod]>) -> HttpHostEntry {
    HttpHostEntry {
        target: HostTarget::Network {
            network: network.parse().unwrap(),
            ports: ports.map(<[u16]>::to_vec),
        },
        methods: methods.map(|methods| HttpMethods::List(methods.to_vec())),
    }
}

#[test]
fn narrowed_host_entry_is_shown_as_a_choice_of_the_manifest_one_and_keeps_its_narrowing() {
    let mut lapp = lapp_of("full", FULL_MANIFEST);
    lapp.user_settings.allow_back(BackPermission::Http);
    let hosts = |lapp: &LappInfo| html(settings::section(lapp, &[], Section::Hosts(LappSide::Back), false));
    let allowed = |lapp: &mut LappInfo, entries: Vec<HttpHostEntry>| {
        lapp.user_settings.allowed.network.http.back.hosts = HttpHosts::List(entries);
    };
    let back = LappSide::Back;

    // Nothing is allowed: the entries of the manifest, to be allowed as they are, and nothing to
    // narrow yet. A network inside one of them can be named.
    let none = hosts(&lapp);
    assert_eq!(none.matches("class=\"switch\"").count(), 3, "{none}");
    assert!(!none.contains("host_methods") && !none.contains(" checked"), "{none}");
    assert_eq!(
        settings::query("full", &checked(control(&none, "host", "lan"))).unwrap(),
        UpdateQuery::new("full").allow_http_host(back, Some(network("lan", Some(&[80, 8080]), None)))
    );
    let mut add = control(&none, "host_add", "");
    add.insert("host".into(), "192.168.1.0/24".into());
    assert_eq!(
        settings::query("full", &add).unwrap(),
        UpdateQuery::new("full").allow_http_host(back, Some(network("192.168.1.0/24", None, None)))
    );

    // A network of the user inside the one of the manifest, with one of its ports and one method.
    let narrowed = network("192.168.1.0/24", Some(&[80]), Some(&[HttpMethod::Get]));
    allowed(&mut lapp, vec![narrowed.clone(), "api.org".into()]);
    let some = hosts(&lapp);
    // It stands in the place of the entry it is chosen from, not next to it.
    assert_eq!(some.matches("class=\"switch\"").count(), 3, "{some}");
    assert!(
        some.contains("192.168.1.0/24, ports 80") && !some.contains("the local network"),
        "{some}"
    );

    // Taking it back takes this very entry.
    assert_eq!(
        settings::query("full", &control(&some, "host", "192.168.1.0/24")).unwrap(),
        UpdateQuery::new("full").deny_http_host(back, Some(narrowed.clone()))
    );
    // Another method keeps the network and the port, another port keeps the method: the entry
    // with the new port takes the place of this one.
    let post = controls(&some)
        .into_iter()
        .find(|vals| {
            vals.get("field").is_some_and(|field| field == "host_methods")
                && vals["entry"].contains("192.168.1.0/24")
                && vals["method"] == "\"post\""
        })
        .unwrap();
    assert_eq!(
        settings::query("full", &checked(post.clone())).unwrap(),
        UpdateQuery::new("full").allow_http_host(
            back,
            Some(network(
                "192.168.1.0/24",
                Some(&[80]),
                Some(&[HttpMethod::Get, HttpMethod::Post])
            ))
        )
    );
    let port = controls(&some)
        .into_iter()
        .find(|vals| vals.get("port").is_some_and(|port| port == "8080"))
        .unwrap();
    assert_eq!(
        settings::query("full", &checked(port.clone())).unwrap(),
        UpdateQuery::new("full").replace_http_host(
            back,
            narrowed.clone(),
            network("192.168.1.0/24", Some(&[80, 8080]), Some(&[HttpMethod::Get]))
        )
    );
    // The last method or port unmarked is the entry taken back, not an entry that lets nothing in.
    let get = controls(&some)
        .into_iter()
        .find(|vals| vals.get("method").is_some_and(|method| method == "\"get\"") && vals["entry"].contains("192.168"))
        .unwrap();
    assert_eq!(
        settings::query("full", &get).unwrap(),
        UpdateQuery::new("full").deny_http_host(back, Some(narrowed.clone()))
    );
    let last_port = controls(&some)
        .into_iter()
        .find(|vals| vals.get("port").is_some_and(|port| port == "80"))
        .unwrap();
    assert_eq!(
        settings::query("full", &last_port).unwrap(),
        UpdateQuery::new("full").deny_http_host(back, Some(narrowed.clone()))
    );
    // Every method the manifest gives is no narrowing at all.
    assert_eq!(
        settings::query("full", &checked(control(&some, "host_all_methods", "192.168"))).unwrap(),
        UpdateQuery::new("full").allow_http_host(back, Some(network("192.168.1.0/24", Some(&[80]), None)))
    );
    // Another network inside the one of the manifest, with the ports and the methods kept. The
    // ports are those of the manifest, so there is no field to type others.
    let mut edit = control(&some, "host_edit", "192.168");
    edit.insert("network".into(), "10.0.0.0/8".into());
    assert_eq!(
        settings::query("full", &edit).unwrap(),
        UpdateQuery::new("full").replace_http_host(
            back,
            narrowed.clone(),
            network("10.0.0.0/8", Some(&[80]), Some(&[HttpMethod::Get]))
        )
    );
    edit.insert("network".into(), "example.org".into());
    assert!(settings::query("full", &edit).is_err());

    // Where the manifest names no ports, they are typed.
    allowed(&mut lapp, vec![network("loopback", None, None)]);
    let loopback = hosts(&lapp);
    let mut edit = control(&loopback, "host_edit", "loopback");
    assert!(loopback.contains(r#"name="ports""#), "{loopback}");
    edit.insert("network".into(), "loopback".into());
    edit.insert("ports".into(), "8000, 8001".into());
    assert_eq!(
        settings::query("full", &edit).unwrap(),
        UpdateQuery::new("full").replace_http_host(
            back,
            network("loopback", None, None),
            network("loopback", Some(&[8000, 8001]), None)
        )
    );
    edit.insert("ports".into(), "http".into());
    assert!(settings::query("full", &edit).is_err());

    // Several choices of one entry of the manifest are rows of their own.
    allowed(&mut lapp, vec![
        network("192.168.1.0/24", None, None),
        network("10.0.0.0/8", None, None),
    ]);
    let two = hosts(&lapp);
    assert!(
        two.contains(">192.168.1.0/24<") && two.contains(">10.0.0.0/8<"),
        "{two}"
    );
    assert_eq!(two.matches("class=\"switch\"").count(), 4, "{two}");
}

#[test]
fn asking_before_a_link_is_decided_with_the_permission_to_open_links() {
    let front = |lapp: &LappInfo| {
        html(settings::section(
            lapp,
            &[],
            Section::Permissions(LappSide::Front),
            false,
        ))
    };

    // A lapp that has nothing to do with links is not asked about them.
    assert!(!front(&lapp_of("full", FULL_MANIFEST)).contains("Ask before opening a link"));

    // The manifest asks for the permission: the choice is there, told as not in effect until the
    // permission is given, and asking is what it starts with.
    let mut lapp = lapp_of(
        "links",
        "[application]\n[required.permissions]\nfront = [\"open_links\"]\n",
    );
    let asked = front(&lapp);
    assert!(
        asked.contains("Open links in the browser") && asked.contains("Ask before opening a link"),
        "{asked}"
    );
    assert!(
        asked.contains("Not in effect without the permission to open links."),
        "{asked}"
    );
    let change = control(&asked, "confirm_links", "");
    assert_eq!(
        settings::query("links", &change).unwrap(),
        UpdateQuery::new("links").confirm_links(false)
    );
    assert_eq!(
        settings::query("links", &checked(change.clone())).unwrap(),
        UpdateQuery::new("links").confirm_links(true)
    );
    assert_eq!(Section::of(&change), vec![Section::Permissions(LappSide::Front)]);
    let checkbox = |html: &str| {
        let at = html.find("Ask before opening a link").unwrap();
        html[..at]
            .rfind("<input")
            .map(|start| html[start..at].contains(" checked"))
    };
    assert_eq!(checkbox(&asked), Some(true), "{asked}");

    // Given, and not asked any more.
    lapp.user_settings.allow_front(FrontPermission::OpenLinks);
    lapp.user_settings.application.confirm_links = false;
    let given = front(&lapp);
    assert!(!given.contains("Not in effect without the permission"), "{given}");
    assert_eq!(checkbox(&given), Some(false), "{given}");

    // Given, but the manifest asks for it no more: still there to be seen, and not in effect.
    let mut beyond = lapp_of("links", "[application]\n");
    beyond.user_settings.allow_front(FrontPermission::OpenLinks);
    let beyond = front(&beyond);
    assert!(
        beyond.contains("Ask before opening a link") && beyond.contains("Not in effect without the permission"),
        "{beyond}"
    );
}

#[test]
fn microphone_and_camera_are_permissions_of_the_frontend() {
    let front = |lapp: &LappInfo| {
        html(settings::section(
            lapp,
            &[],
            Section::Permissions(LappSide::Front),
            false,
        ))
    };
    let switch = |html: &str, label: &str| {
        let at = html.find(label)?;
        let start = html[..at].rfind("<input")?;
        Some(html[start..at].contains(" checked"))
    };

    for (permission, label) in [
        (FrontPermission::Microphone, "Record from the microphone"),
        (FrontPermission::Camera, "Record from the camera"),
    ] {
        let name = permission.as_str();

        // A lapp that does not ask for it has no such switch.
        assert_eq!(switch(&front(&lapp_of("full", FULL_MANIFEST)), label), None);

        let mut lapp = lapp_of(
            "media",
            &format!("[application]\n[required.permissions]\nfront = [\"{name}\"]\n"),
        );
        let asked = front(&lapp);
        assert_eq!(switch(&asked, label), Some(false), "{asked}");
        let change = control(&asked, "permission", name);
        assert_eq!(
            settings::query("media", &checked(change.clone())).unwrap(),
            UpdateQuery::new("media").allow_permission(permission)
        );
        assert_eq!(
            settings::query("media", &change).unwrap(),
            UpdateQuery::new("media").deny_permission(permission)
        );

        lapp.user_settings.allow_front(permission);
        let given = front(&lapp);
        assert_eq!(switch(&given, label), Some(true), "{given}");
        assert!(!given.contains("not in effect"), "{given}");

        // Given, but the manifest asks for it no more: not in effect, to be taken back.
        let mut beyond = lapp_of("media", "[application]\n");
        beyond.user_settings.allow_front(permission);
        let beyond = front(&beyond);
        assert!(beyond.contains(label) && beyond.contains("not in effect"), "{beyond}");
    }

    // One permission does not show the switch of the other.
    let voice = front(&lapp_of(
        "voice",
        "[application]\n[required.permissions]\nfront = [\"microphone\"]\n",
    ));
    assert_eq!(switch(&voice, "Record from the camera"), None, "{voice}");
}

#[test]
fn decisions_beyond_the_manifest_are_told_as_not_in_effect_and_can_be_taken_back() {
    let mut lapp = lapp_of("full", FULL_MANIFEST);
    lapp.user_settings.allow_front(FrontPermission::Websocket);
    lapp.user_settings.allow_back(BackPermission::Tcp);
    lapp.user_settings.allowed.network.http.back.hosts = HttpHosts::List(vec!["gone.org".into()]);
    lapp.user_settings.allowed.lapp_requests = vec![LappRequestsSettings {
        lapp_name: "todo".into(),
        outgoing: Some(vec![LappRequestRule {
            methods: HttpMethods::All,
            request: "/old".into(),
        }]),
        ..Default::default()
    }];
    let section = |section| html(settings::section(&lapp, &[], section, false));

    for (side, name) in [(LappSide::Front, "websocket"), (LappSide::Back, "tcp")] {
        let permissions = section(Section::Permissions(side));
        assert!(permissions.contains("not in effect"), "{permissions}");
        assert!(
            permissions.contains(&format!("{name}: the manifest does not ask for it any more")),
            "{permissions}"
        );
        // Unmarked, it is denied — which needs no manifest.
        let vals = control(&permissions, "permission", name);
        assert!(settings::query("full", &vals).unwrap().deny_permission.is_some());
    }

    let hosts = section(Section::Hosts(LappSide::Back));
    assert!(hosts.contains("gone.org") && hosts.contains("not in effect"), "{hosts}");
    assert_eq!(
        settings::query("full", &control(&hosts, "host", "gone.org")).unwrap(),
        UpdateQuery::new("full").deny_http_host(LappSide::Back, Some("gone.org".into()))
    );
    // The hosts are allowed, but not the HTTP of the backend.
    assert!(hosts.contains("Not in effect without the HTTP permission"), "{hosts}");

    let requests = section(Section::Requests);
    assert!(
        requests.contains("any method /old") && requests.contains("not in effect"),
        "{requests}"
    );
    assert!(
        settings::query("full", &control(&requests, "request", "/old"))
            .unwrap()
            .deny_lapp_request
            .is_some()
    );
    assert!(
        requests.contains("Not in effect without the permission for requests to other lapps"),
        "{requests}"
    );
}

#[test]
fn requests_between_lapps_are_given_among_the_installed_lapps() {
    let rule = |methods: &[HttpMethod], request: &str| LappRequestRule {
        methods: if methods.is_empty() {
            HttpMethods::All
        } else {
            HttpMethods::List(methods.to_vec())
        },
        request: request.into(),
    };
    let caller = lapp_of("full", FULL_MANIFEST);
    let mut todo = lapp_of("todo-2", "[application]\ntitle = \"Todo\"\n");
    let others = [caller.clone(), todo.clone(), lapp("echo")];
    let requests = |lapp: &LappInfo, lapps: &[LappInfo]| html(settings::section(lapp, lapps, Section::Requests, false));

    // The caller: the rule of its manifest, and the lapp of this device that `todo` is. There is
    // no lapp of that name, which is told.
    let outgoing = requests(&caller, &others);
    assert!(
        outgoing.contains("GET /api/*") && outgoing.contains("the lapp is not installed"),
        "{outgoing}"
    );
    assert!(
        outgoing.contains(r#"data-value="todo-2""#) && outgoing.contains("Todo (todo-2)"),
        "{outgoing}"
    );
    assert!(
        !outgoing.contains(r#"data-value="full""#),
        "a lapp does not call itself: {outgoing}"
    );
    assert_eq!(
        settings::query("full", &checked(control(&outgoing, "request", "/api/*"))).unwrap(),
        UpdateQuery::new("full").allow_lapp_request(
            RequestDirection::Outgoing,
            "todo",
            rule(&[HttpMethod::Get], "/api/*")
        )
    );
    let mut bind = control(&outgoing, "request_target", "todo");
    bind.insert("target".into(), "todo-2".into());
    assert_eq!(
        settings::query("full", &bind).unwrap(),
        UpdateQuery::new("full").lapp_request_target("todo", Some("todo-2".into()))
    );
    bind.insert("target".into(), "".into());
    assert_eq!(
        settings::query("full", &bind).unwrap(),
        UpdateQuery::new("full").lapp_request_target("todo", None)
    );

    // Bound to the lapp that is there, nothing is missing.
    let mut bound = caller.clone();
    bound.user_settings.allowed.lapp_requests = vec![LappRequestsSettings {
        lapp_name: "todo".into(),
        target: Some("todo-2".into()),
        outgoing: Some(vec![rule(&[], "/api/*")]),
        ..Default::default()
    }];
    let outgoing = requests(&bound, &others);
    assert!(!outgoing.contains("the lapp is not installed"), "{outgoing}");
    // A wider rule written by hand lets the requests of the manifest rule through.
    assert!(outgoing.contains(" checked"), "{outgoing}");

    // The called lapp: nothing asks it by its manifest; the rule the caller needs is offered once
    // the caller is bound to it, and is not there after it is given.
    let others = [bound.clone(), todo.clone(), lapp("echo")];
    let incoming = requests(&todo, &others);
    assert!(incoming.contains("Full (full): GET /api/*"), "{incoming}");
    let offered = control(&incoming, "request", "/api/*");
    assert_eq!(
        settings::query("todo-2", &offered).unwrap(),
        UpdateQuery::new("todo-2").allow_lapp_request(
            RequestDirection::Incoming,
            "full",
            rule(&[HttpMethod::Get], "/api/*")
        )
    );
    assert!(!requests(&todo, &[caller.clone(), todo.clone()]).contains("Installed lapps ask for"));

    // A rule of its own: the caller among the lapps, the methods marked or none for any, the path.
    let add = params(&[
        ("field", "request_add"),
        ("caller", "echo"),
        ("path", " /hook "),
        ("m_post", "true"),
    ]);
    assert_eq!(
        settings::query("todo-2", &add).unwrap(),
        UpdateQuery::new("todo-2").allow_lapp_request(
            RequestDirection::Incoming,
            "echo",
            rule(&[HttpMethod::Post], "/hook")
        )
    );
    let any = params(&[("field", "request_add"), ("caller", "echo"), ("path", "/api/*")]);
    assert_eq!(
        settings::query("todo-2", &any).unwrap(),
        UpdateQuery::new("todo-2").allow_lapp_request(RequestDirection::Incoming, "echo", rule(&[], "/api/*"))
    );
    assert!(settings::query("todo-2", &params(&[("field", "request_add"), ("path", "/api")])).is_err());
    assert!(
        incoming.contains(r#"name="m_delete""#) && incoming.contains(r#"data-value="echo""#),
        "{incoming}"
    );

    // What is given is listed by the caller, each rule to be taken back; a caller that is gone
    // is told so.
    todo.user_settings.allowed.lapp_requests = vec![
        LappRequestsSettings {
            lapp_name: "full".into(),
            incoming: Some(vec![rule(&[HttpMethod::Get], "/api/*")]),
            ..Default::default()
        },
        LappRequestsSettings {
            lapp_name: "gone".into(),
            incoming: Some(vec![rule(&[], "/all")]),
            ..Default::default()
        },
    ];
    let given = requests(&todo, &others);
    assert!(!given.contains("Installed lapps ask for"), "{given}");
    assert_eq!(given.matches("the lapp is not installed").count(), 1, "{given}");
    assert_eq!(
        settings::query("todo-2", &control(&given, "request", "/all")).unwrap(),
        UpdateQuery::new("todo-2").deny_lapp_request(RequestDirection::Incoming, "gone", rule(&[], "/all"))
    );
    // The permission is not given yet.
    assert!(
        given.contains("Not in effect without the permission for requests of other lapps"),
        "{given}"
    );
}

#[test]
fn data_directory_change_is_asked_with_the_version_reset_offered() {
    let mut lapp = lapp_of("full", FULL_MANIFEST);
    let section = |lapp: &LappInfo| html(settings::section(lapp, &[], Section::DataDir, false));

    // The directory in effect is shown as it is; the change goes to the host to be told about.
    let default = section(&lapp);
    assert!(
        default.contains("/lapps/data/full") && default.contains("the default one"),
        "{default}"
    );
    assert!(
        default.contains(r##"hx-post="/data-dir/full" hx-target="#data-dir-body""##)
            && default.contains(r#"name="path""#),
        "{default}"
    );
    assert!(!default.contains("Back to the default one"), "{default}");

    lapp.user_settings.application.data_dir = Some("/home/user/data".into());
    lapp.data_dir = "/home/user/data".into();
    let own = section(&lapp);
    assert!(
        own.contains("chosen by you") && own.contains("Back to the default one"),
        "{own}"
    );
    assert!(
        own.contains(r#"hx-vals="{&quot;default&quot;:&quot;true&quot;}""#),
        "{own}"
    );

    let info = DataDirInfo {
        name: "full".into(),
        data_dir: Some("/mnt/new".into()),
        path: "/mnt/new".into(),
        current: "/home/user/data".into(),
        exists: false,
        has_data: false,
        is_external: true,
        shared_with: Vec::new(),
        last_run_version: Some("0.1.0".into()),
    };

    // No data there yet: the version is of no use to it, the reset is marked from the start.
    let new = data_dir::confirmation_html(&info);
    assert!(
        new.contains(r#"hx-post="/data-dir/full/set""#) && new.contains("/mnt/new"),
        "{new}"
    );
    assert!(
        new.contains("will be created") && new.contains("/home/user/data"),
        "{new}"
    );
    assert!(
        new.contains(r#"name="reset_version" value="true" checked"#) && new.contains("now 0.1.0"),
        "{new}"
    );
    assert!(
        new.contains("not removed with the lapp") && !new.contains("shared with"),
        "{new}"
    );
    assert_eq!(controls(&new)[0].get("path").map(String::as_str), Some("/mnt/new"));

    // Data is there: it may be the current one copied, so the version is kept unless marked.
    let filled = data_dir::confirmation_html(&DataDirInfo {
        exists: true,
        has_data: true,
        shared_with: vec!["/lapps/back".into()],
        ..info.clone()
    });
    assert!(filled.contains(r#"name="reset_version" value="true""#), "{filled}");
    assert!(
        !filled.contains(" checked") && filled.contains("shared with: /lapps/back"),
        "{filled}"
    );

    // No version is known: nothing to reset. The default directory is asked for as such.
    let back = data_dir::confirmation_html(&DataDirInfo {
        data_dir: None,
        is_external: false,
        last_run_version: None,
        ..info
    });
    assert!(
        !back.contains("reset_version") && !back.contains("not removed with the lapp"),
        "{back}"
    );
    assert_eq!(controls(&back)[0].get("default").map(String::as_str), Some("true"));
}

/// Whatever leads to a page tells the window its path: the actions of the page say where they come
/// from by it, and what they bring out of band is of that page.
#[test]
fn every_way_to_the_page_of_a_lapp_changes_the_path_of_the_window() {
    let row = html(lapps::row(&lapp("echo")));
    let ways: Vec<&str> = row
        .split('<')
        .filter(|tag| tag.contains(r#"hx-get="/lapps/echo""#))
        .collect();
    assert_eq!(ways.len(), 3, "{row}");
    for way in ways {
        assert!(way.contains("data-nav"), "{way}");
    }
}

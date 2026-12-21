//! What the pages render of the lapps: the markup is all the launcher is, outside of a webview.

use hypertext::RenderableExt;
use laplace_settings::lapp::{BackState, LappInfo, LappManifestSettings, LappSide, LappUserSettings};

use crate::settings::Section;
use crate::{dashboard, lapp, lapps, nav, render_root, settings};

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
    let manifest_settings: LappManifestSettings = toml::from_str(MANIFEST).unwrap();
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
    }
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
    let params = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    };
    for (pairs, section) in [
        (&[("field", "enabled")][..], Some(Section::General)),
        (&[("field", "autoload")], Some(Section::General)),
        (
            &[("field", "permission"), ("side", "back")],
            Some(Section::Permissions(LappSide::Back)),
        ),
        (
            &[("field", "host_add"), ("side", "front")],
            Some(Section::Hosts(LappSide::Front)),
        ),
        (&[("field", "call_timeout")], Some(Section::CallTimeout)),
        (&[("field", "permission")], None),
        (&[("field", "other")], None),
        (&[], None),
    ] {
        assert_eq!(Section::of(&params(pairs)), section, "{pairs:?}");
    }

    let lapp = lapp("echo");
    let all = html(settings::sections(&lapp));
    for id in [
        "lapp-general",
        "lapp-front-permissions",
        "lapp-back-permissions",
        "lapp-front-hosts",
        "lapp-back-hosts",
        "lapp-call-timeout",
    ] {
        assert_eq!(all.matches(&format!(r#"id="{id}""#)).count(), 1, "{id}: {all}");
    }
    assert!(!all.contains("hx-swap-oob") && !all.contains("outerHTML"), "{all}");
    assert!(
        all.contains(r#"hx-post="/lapps/echo/update""#) && all.contains("api.org"),
        "{all}"
    );

    let one = html(settings::section(&lapp, Section::Permissions(LappSide::Front), true));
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

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

use laplace_common_api::http::{Request, StatusCode};
use laplace_domain::lapp::name::ReservedLappName;
use laplace_lib::api::http::{HttpError, process_http};
use laplace_lib::{LappError, LappsManager, State};
use laplace_settings::laplace::LappsSettings;
use laplace_settings::lapp::access::{FrontPermission, Permission};
use laplace_settings::lapp::update::UpdateQuery;
use laplace_settings::lapp::{BackState, LappSide, LappUserSettings};

const MANIFEST: &str = r#"
[application]
title = "Test"

[required.permissions]
front = ["invoke_back"]
"#;

/// How long a command of the tests waits for a backend to stop.
const STOP_WAIT: Duration = Duration::from_millis(300);

/// Waits until `happened`: for what the actor of a lapp does without being waited for.
async fn wait_for(what: &str, happened: impl Fn() -> bool) {
    let started = Instant::now();
    while !happened() {
        assert!(started.elapsed() < Duration::from_secs(120), "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Temporary lapp roots; every lapp with a backend runs the built echo component.
struct Fixture {
    root: PathBuf,
    settings: LappsSettings,
}

impl Fixture {
    fn new(test: &str) -> Self {
        let root = env::temp_dir().join(format!("laplace-lapps-{}-{test}", process::id()));
        fs::remove_dir_all(&root).ok();

        let settings = LappsSettings {
            back_root: root.join("back"),
            config_root: root.join("config"),
            data_root: root.join("data"),
            runtime_threads: Some(2),
            memory_limit_mb: 64,
            ..Default::default()
        };

        Self { root, settings }
    }

    fn settings(&self) -> &LappsSettings {
        &self.settings
    }

    /// With the platform settings changed by `change`.
    fn with(mut self, change: impl FnOnce(&mut LappsSettings)) -> Self {
        change(&mut self.settings);
        self
    }

    fn lapp(self, name: &str, manifest: &str, back: bool, user_config: Option<&str>) -> Self {
        self.lapp_with_back(name, manifest, back.then_some("echo"), user_config)
    }

    /// A lapp whose backend is the built component of the example `back`.
    fn lapp_with_back(self, name: &str, manifest: &str, back_name: Option<&str>, user_config: Option<&str>) -> Self {
        let settings = self.settings();
        let lapp_back_dir = settings.back_root.join(name);

        fs::create_dir_all(&lapp_back_dir).unwrap();
        fs::write(lapp_back_dir.join("manifest.toml"), manifest).unwrap();

        if let Some(back_name) = back_name {
            let built =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../lapps/back/{back_name}/back.wasm"));
            fs::copy(&built, lapp_back_dir.join("back.wasm"))
                .unwrap_or_else(|err| panic!("'{back_name}' is not built, run `cargo make test`: {err}"));
        }

        if let Some(user_config) = user_config {
            fs::create_dir_all(&settings.config_root).unwrap();
            fs::write(settings.user_config_path(name), user_config).unwrap();
        }

        self
    }

    fn state(&self) -> State {
        State::new(
            laplace_lib::lang::Lang::new("en".into(), None),
            LappsManager::load(self.settings().clone()).with_stop_wait(STOP_WAIT),
            std::sync::Arc::new(laplace_lib::assets::FsStoredAssets::new(self.root.join("front"))),
        )
    }

    fn front_root(&self) -> PathBuf {
        self.root.join("front")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).ok();
    }
}

async fn get(state: &State, lapp_name: &str) -> Result<String, HttpError> {
    let request = Request::get("/api/hello").build().unwrap();
    let response = process_http(state, lapp_name, request).await?;

    assert_eq!(response.status, StatusCode::OK);

    Ok(String::from_utf8(response.body).unwrap())
}

#[tokio::test]
async fn echo_responds_to_get() {
    let fixture = Fixture::new("echo").lapp("echo", MANIFEST, true, None);
    let state = fixture.state();

    assert_eq!(get(&state, "echo").await.unwrap(), "Echo :////api/hello");
}

#[tokio::test]
async fn request_to_missing_lapp_fails() {
    let fixture = Fixture::new("missing");
    let state = fixture.state();

    assert!(matches!(
        get(&state, "missing").await,
        Err(HttpError::Lapp(LappError::NotFound(name))) if name == "missing"
    ));
}

#[tokio::test]
async fn lapp_without_user_settings_has_the_initial_ones() {
    let fixture = Fixture::new("initial").lapp("fresh", MANIFEST, true, None);
    let state = fixture.state();

    {
        let lapps = &state.lapps;
        let lapp = lapps.get_entry("fresh").unwrap();
        let user = lapp.lapp().user_settings_read();
        assert!(user.enabled());
        assert!(!user.autoload());
    }
    assert!(!state.lapps.is_running("fresh"));
    assert!(get(&state, "fresh").await.is_ok());
    assert!(!fixture.settings().user_config_path("fresh").exists());
}

#[tokio::test]
async fn disabled_lapp_fails() {
    let fixture = Fixture::new("disabled").lapp("off", MANIFEST, true, Some("[application]\nenabled = false\n"));
    let state = fixture.state();

    assert!(matches!(
        get(&state, "off").await,
        Err(HttpError::Lapp(LappError::NotEnabled(name))) if name.as_str() == "off"
    ));
    assert!(!state.lapps.is_running("off"));
}

#[tokio::test]
async fn autoload_starts_at_load_and_the_rest_on_first_request() {
    let user_config = |autoload| {
        format!("[application]\nautoload = {autoload}\n\n[allowed.permissions]\nfront = [\"invoke_back\"]\n")
    };
    let fixture = Fixture::new("autoload")
        .lapp("eager", MANIFEST, true, Some(&user_config(true)))
        .lapp("lazy", MANIFEST, true, Some(&user_config(false)));
    let state = fixture.state();

    wait_for("the autoloaded backend starts", || {
        state
            .lapps
            .lapps()
            .iter()
            .any(|lapp| lapp.name.as_str() == "eager" && lapp.back_state == BackState::Running)
    })
    .await;
    assert!(!state.lapps.is_running("lazy"));

    assert!(get(&state, "lazy").await.is_ok());
    assert!(state.lapps.is_running("lazy"));
}

#[tokio::test]
async fn lapp_without_back_fails() {
    let fixture = Fixture::new("no-back").lapp("front-only", MANIFEST, false, None);
    let state = fixture.state();

    assert!(matches!(
        get(&state, "front-only").await,
        Err(HttpError::Lapp(LappError::NoBackend(name))) if name.as_str() == "front-only"
    ));
}

#[tokio::test]
async fn launcher_is_not_a_registered_lapp() {
    let fixture = Fixture::new("launcher").lapp(ReservedLappName::LAUNCHER, MANIFEST, true, None);
    let state = fixture.state();

    assert!(state.lapps.get_entry(ReservedLappName::LAUNCHER).is_none());
    assert!(matches!(
        get(&state, ReservedLappName::LAUNCHER).await,
        Err(HttpError::Lapp(LappError::NotFound(name))) if name == ReservedLappName::LAUNCHER
    ));
}

#[tokio::test]
async fn lapp_without_invoke_back_is_denied() {
    let fixture = Fixture::new("denied")
        .lapp("revoked", MANIFEST, true, Some("[allowed.permissions]\nfront = []\n"))
        .lapp("unrequired", "[application]\ntitle = \"Test\"\n", true, None);
    let state = fixture.state();

    for lapp_name in ["revoked", "unrequired"] {
        let err = get(&state, lapp_name).await.unwrap_err();
        assert!(matches!(
            &err,
            HttpError::Lapp(LappError::PermissionDenied { name, permission: Permission::Front(FrontPermission::InvokeBack) })
                if name.as_str() == lapp_name
        ));
        assert_eq!(
            err.to_string(),
            format!("Lapp '{lapp_name}' is denied the permission 'invoke_back'")
        );
        assert!(!state.lapps.is_running(lapp_name));
    }
}

#[tokio::test]
async fn lapp_with_unreadable_settings_is_skipped() {
    let fixture = Fixture::new("unreadable")
        .lapp("bad-manifest", "[application\n", true, None)
        .lapp("bad-user-config", MANIFEST, true, Some("enabled = "))
        .lapp("good", MANIFEST, true, None);
    let state = fixture.state();

    assert!(state.lapps.get_entry("bad-manifest").is_none());
    assert!(state.lapps.get_entry("bad-user-config").is_none());
    assert!(get(&state, "good").await.is_ok());
}

#[tokio::test]
async fn get_lapps_lists_registered_lapps_by_name() {
    let fixture = Fixture::new("get-lapps")
        .lapp("second", MANIFEST, true, Some("[application]\nautoload = true\n"))
        .lapp("first", MANIFEST, true, None);
    let state = fixture.state();
    wait_for("the autoloaded backend starts", || state.lapps.is_running("second")).await;

    let lapps = state.lapps.lapps();
    let names: Vec<_> = lapps.iter().map(|lapp| lapp.name.as_str()).collect();
    assert_eq!(names, ["first", "second"]);

    let (first, second) = (&lapps[0], &lapps[1]);
    assert_eq!(first.manifest_settings.title(), "Test");
    assert!(first.user_settings.enabled());
    assert_eq!(first.effective_permissions().front, [FrontPermission::InvokeBack]);
    assert!(!first.is_running);

    assert!(second.user_settings.autoload());
    assert!(second.effective_permissions().front.is_empty());
    assert!(second.is_running);
}

#[tokio::test]
async fn disabling_stops_the_lapp() {
    let fixture = Fixture::new("disable").lapp("echo", MANIFEST, true, None);

    let state = fixture.state();
    let manifest_path = fixture.settings().manifest_path("echo");
    let config_path = fixture.settings().user_config_path("echo");

    assert!(get(&state, "echo").await.is_ok());
    assert!(state.lapps.is_running("echo"));

    let query = UpdateQuery::new("echo").enabled(false);
    assert_eq!(state.lapps.update_lapp(query.clone()).await.unwrap().1, query);

    assert!(!state.lapps.is_running("echo"));
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), MANIFEST);
    let manifest = state.lapps.lapps().remove(0).manifest_settings;
    assert!(!LappUserSettings::load(&config_path, &manifest).unwrap().enabled());
    assert!(matches!(
        get(&state, "echo").await,
        Err(HttpError::Lapp(LappError::NotEnabled(_)))
    ));
}

#[tokio::test]
async fn revoking_invoke_back_stops_the_lapp() {
    let fixture = Fixture::new("revoke").lapp("echo", MANIFEST, true, None);
    let state = fixture.state();

    assert!(get(&state, "echo").await.is_ok());

    let query = UpdateQuery::new("echo").deny_permission(FrontPermission::InvokeBack);
    assert_eq!(state.lapps.update_lapp(query.clone()).await.unwrap().1, query);

    assert!(!state.lapps.is_running("echo"));
    assert!(matches!(
        get(&state, "echo").await,
        Err(HttpError::Lapp(LappError::PermissionDenied { .. }))
    ));
}

#[tokio::test]
async fn links_are_opened_with_the_permission_and_asked_about_unless_told_not_to() {
    const LINKS_MANIFEST: &str = r#"
[application]
title = "Links"

[required.permissions]
front = ["invoke_back", "open_links"]
"#;
    let fixture = Fixture::new("links")
        .lapp("links", LINKS_MANIFEST, true, None)
        .lapp("echo", MANIFEST, true, None);
    let state = fixture.state();
    let lapp = |name: &str| state.lapps.get_entry(name).unwrap();
    let denied = |name: &str| {
        matches!(
            lapp(name).lapp().check_open_links(),
            Err(LappError::PermissionDenied { permission, .. })
                if permission == FrontPermission::OpenLinks.into()
        )
    };

    // Not given by the manifest alone.
    assert!(denied("links"));
    assert!(get(&state, "links").await.is_ok());

    // Given: the user is asked, and the running backend is not stopped for it.
    let allow = UpdateQuery::new("links").allow_permission(FrontPermission::OpenLinks);
    assert_eq!(state.lapps.update_lapp(allow.clone()).await.unwrap().1, allow);
    assert!(state.lapps.is_running("links"));
    assert!(lapp("links").lapp().check_open_links().unwrap());

    // Not asked any more; the decision is in the file and is read on every link.
    let unset = UpdateQuery::new("links").confirm_links(false);
    assert_eq!(state.lapps.update_lapp(unset.clone()).await.unwrap().1, unset);
    assert!(state.lapps.is_running("links"));
    assert!(!lapp("links").lapp().check_open_links().unwrap());
    let saved = std::fs::read_to_string(fixture.settings().user_config_path("links")).unwrap();
    assert!(
        saved.contains("confirm_links = false") && saved.contains("open_links"),
        "{saved}"
    );

    // A disabled lapp opens nothing, a lapp whose manifest does not ask is not given the permission.
    let disable = UpdateQuery::new("links").enabled(false);
    state.lapps.update_lapp(disable).await.unwrap();
    assert!(matches!(
        lapp("links").lapp().check_open_links(),
        Err(LappError::NotEnabled(_))
    ));
    let beyond = UpdateQuery::new("echo").allow_permission(FrontPermission::OpenLinks);
    assert!(matches!(
        state.lapps.update_lapp(beyond).await,
        Err(LappError::Refused { .. })
    ));
    assert!(denied("echo"));

    // Taken back: denied again, and the backend is still not stopped for it.
    let enable = UpdateQuery::new("links").enabled(true);
    state.lapps.update_lapp(enable).await.unwrap();
    assert!(get(&state, "links").await.is_ok());
    let deny = UpdateQuery::new("links").deny_permission(FrontPermission::OpenLinks);
    assert_eq!(state.lapps.update_lapp(deny.clone()).await.unwrap().1, deny);
    assert!(state.lapps.is_running("links") && denied("links"));
}

#[tokio::test]
async fn a_device_is_given_only_to_a_lapp_with_its_permission() {
    use laplace_lib::devices::{self, Refusal};
    use tauri::webview::{PermissionKind, PermissionResponse};

    const MEDIA_MANIFEST: &str = r#"
[application]
title = "Media"

[required.permissions]
front = ["invoke_back", "microphone", "camera"]
"#;
    const VOICE_MANIFEST: &str = r#"
[application]
title = "Voice"

[required.permissions]
front = ["invoke_back", "microphone"]
"#;
    let fixture = Fixture::new("devices")
        .lapp("media", MEDIA_MANIFEST, true, None)
        .lapp("voice", VOICE_MANIFEST, true, None)
        .lapp("echo", MANIFEST, true, None);
    let state = fixture.state();
    let decide = |label: &str, kind| devices::decide(&state.lapps, label, kind);
    let denied = |label: &str, kind, permission: FrontPermission| {
        matches!(
            decide(label, kind),
            Err(Refusal::Lapp(LappError::PermissionDenied { permission: lacked, .. }))
                if lacked == permission.into()
        )
    };
    let devices = [
        (PermissionKind::Microphone, FrontPermission::Microphone),
        (PermissionKind::Camera, FrontPermission::Camera),
    ];

    // Not given by the manifest alone.
    for (kind, permission) in devices {
        assert!(denied("media", kind, permission), "{kind:?}");
        assert_eq!(devices::respond(&state, "media", kind), PermissionResponse::Deny);
    }

    // The microphone is given: on the next request, the running backend is not stopped for it, and
    // the camera is still not given — each device by its own permission.
    assert!(get(&state, "media").await.is_ok());
    let allow = UpdateQuery::new("media").allow_permission(FrontPermission::Microphone);
    assert_eq!(state.lapps.update_lapp(allow.clone()).await.unwrap().1, allow);
    assert!(state.lapps.is_running("media"));
    assert_eq!(
        decide("media", PermissionKind::Microphone).unwrap(),
        FrontPermission::Microphone
    );
    assert_eq!(
        devices::respond(&state, "media", PermissionKind::Microphone),
        PermissionResponse::Allow
    );
    assert!(denied("media", PermissionKind::Camera, FrontPermission::Camera));
    assert_eq!(
        devices::respond(&state, "media", PermissionKind::Camera),
        PermissionResponse::Deny
    );

    // The camera is given too.
    let allow = UpdateQuery::new("media").allow_permission(FrontPermission::Camera);
    assert_eq!(state.lapps.update_lapp(allow.clone()).await.unwrap().1, allow);
    assert!(state.lapps.is_running("media"));
    for (kind, permission) in devices {
        assert_eq!(decide("media", kind).unwrap(), permission);
        assert_eq!(devices::respond(&state, "media", kind), PermissionResponse::Allow);
    }

    // Nothing but the microphone and the camera, with the permissions too.
    for kind in [
        PermissionKind::DisplayCapture,
        PermissionKind::Geolocation,
        PermissionKind::Notifications,
        PermissionKind::ClipboardRead,
        PermissionKind::Other,
    ] {
        assert!(matches!(decide("media", kind), Err(Refusal::Kind)), "{kind:?}");
        assert_eq!(
            devices::respond(&state, "media", kind),
            PermissionResponse::Deny,
            "{kind:?}"
        );
    }
    // Locking the pointer is left to the webview, as it was.
    assert_eq!(
        devices::respond(&state, "media", PermissionKind::PointerLock),
        PermissionResponse::Default
    );

    // The launcher and a window that is no lapp get nothing.
    for label in ["laplace", "clean:media", "gone"] {
        for (kind, _) in devices {
            assert!(matches!(decide(label, kind), Err(Refusal::NotLapp)), "{label}");
            assert_eq!(devices::respond(&state, label, kind), PermissionResponse::Deny);
        }
    }

    // A lapp is not given the permission its manifest does not ask for: the camera of a lapp that
    // asks for the microphone, either of a lapp that asks for none.
    for (name, permission) in [
        ("voice", FrontPermission::Camera),
        ("echo", FrontPermission::Microphone),
        ("echo", FrontPermission::Camera),
    ] {
        let beyond = UpdateQuery::new(name).allow_permission(permission);
        assert!(
            matches!(state.lapps.update_lapp(beyond).await, Err(LappError::Refused { .. })),
            "{name} {permission:?}"
        );
    }
    assert!(denied("voice", PermissionKind::Camera, FrontPermission::Camera));
    assert!(denied("echo", PermissionKind::Microphone, FrontPermission::Microphone));

    // A disabled lapp gets nothing.
    state
        .lapps
        .update_lapp(UpdateQuery::new("media").enabled(false))
        .await
        .unwrap();
    for (kind, _) in devices {
        assert!(matches!(
            decide("media", kind),
            Err(Refusal::Lapp(LappError::NotEnabled(_)))
        ));
    }
    state
        .lapps
        .update_lapp(UpdateQuery::new("media").enabled(true))
        .await
        .unwrap();

    // Taken back: denied on the next request, the backend still not stopped for it.
    assert!(get(&state, "media").await.is_ok());
    for (kind, permission) in devices {
        let deny = UpdateQuery::new("media").deny_permission(permission);
        assert_eq!(state.lapps.update_lapp(deny.clone()).await.unwrap().1, deny);
        assert!(state.lapps.is_running("media") && denied("media", kind, permission));
    }
}

/// A request as the body of a command, through the backend of `lapp_name`, and the response as the
/// answer of the command: what `handle_http` does, without Tauri.
async fn command(
    state: &State,
    lapp_name: &str,
    body: tauri::ipc::InvokeBody,
) -> Result<tauri::ipc::InvokeResponseBody, String> {
    use laplace_lib::api::http::{read_request, write_response};

    let (request, carrier) = read_request(&body, state.lapps.max_body_len())?;
    let response = process_http(state, lapp_name, request)
        .await
        .map_err(|err| err.to_string())?;
    write_response(&response, carrier)
}

#[tokio::test]
async fn bodies_go_to_the_backend_and_back_as_bytes() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use laplace_common_api::frame;
    use tauri::ipc::{InvokeBody, InvokeResponseBody};

    let fixture = Fixture::new("bodies").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();
    let request = |path: &str, body: &[u8]| {
        let request = Request::builder()
            .method("POST")
            .uri(format!("/api/{path}"))
            .body(body.to_vec())
            .build()
            .unwrap();
        frame::encode_request(&request).unwrap()
    };

    // Every value of a byte, twice over and not a multiple of three long; no body at all.
    let every_byte: Vec<u8> = (0..=u8::MAX).chain((0..=u8::MAX).rev()).chain([0, 255]).collect();
    for sent in [every_byte.as_slice(), &[]] {
        // The IPC carries raw bodies: the frame as it is, both ways.
        let answer = command(&state, "probe", InvokeBody::Raw(request("echo", sent))).await;
        let InvokeResponseBody::Raw(answer) = answer.unwrap() else {
            panic!("the answer to raw bytes is not raw");
        };
        let response = frame::decode_response(answer).unwrap();
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.body, sent);

        // The IPC is JSON: the frame in base64, both ways.
        let message = serde_json::json!({ "base64": STANDARD.encode(request("echo", sent)) });
        let answer = command(&state, "probe", InvokeBody::Json(message)).await;
        let InvokeResponseBody::Json(answer) = answer.unwrap() else {
            panic!("the answer to JSON is not JSON");
        };
        let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
        let answer = STANDARD.decode(answer["base64"].as_str().unwrap()).unwrap();
        assert_eq!(frame::decode_response(answer).unwrap().body, sent);
    }

    // A body the backend only takes, and one it only gives.
    let answer = command(&state, "probe", InvokeBody::Raw(request("size", &every_byte))).await;
    let InvokeResponseBody::Raw(answer) = answer.unwrap() else {
        panic!("not raw");
    };
    assert_eq!(
        frame::decode_response(answer).unwrap().body,
        every_byte.len().to_string().as_bytes()
    );
    let answer = command(&state, "probe", InvokeBody::Raw(request("bytes?n=1000", &[]))).await;
    let InvokeResponseBody::Raw(answer) = answer.unwrap() else {
        panic!("not raw");
    };
    let expected: Vec<u8> = (0..1000).map(|index| (index % 251) as u8).collect();
    assert_eq!(frame::decode_response(answer).unwrap().body, expected);

    // What is no frame is told, and the old JSON of a request is none.
    for not_a_frame in [
        InvokeBody::Raw(vec![1, 2, 3]),
        InvokeBody::Raw(b"\x05\x00\x00\x00hello".to_vec()),
        InvokeBody::Json(serde_json::json!({ "request": { "method": "GET", "uri": "/api/echo" } })),
    ] {
        let refused = command(&state, "probe", not_a_frame).await.unwrap_err();
        assert!(
            refused.contains("not read") || refused.contains("not bytes"),
            "{refused}"
        );
    }
}

#[tokio::test]
async fn body_over_the_limit_is_an_error_and_the_backend_lives() {
    use laplace_common_api::frame;
    use tauri::ipc::InvokeBody;

    const MB: usize = 1 << 20;

    let fixture = Fixture::new("body-limit")
        .with(|settings| settings.max_body_mb = 1)
        .lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();
    assert_eq!(state.lapps.max_body_len(), MB);
    let post = |path: &str, len: usize| {
        Request::builder()
            .method("POST")
            .uri(format!("/api/{path}"))
            .body(vec![7; len])
            .build()
            .unwrap()
    };
    let too_large = |result: Result<_, HttpError>, what: &str, len: usize| match result {
        Err(HttpError::Lapp(err @ LappError::BodyTooLarge { .. })) => {
            let message = err.to_string();
            assert!(
                message.contains(&format!("The {what} of lapp 'probe' is {len} bytes long"))
                    && message.contains(&format!("the most is {MB} bytes"))
                    && message.contains("lapps.max_body_mb"),
                "{message}"
            );
        },
        Ok(_) => panic!("the {what} of {len} bytes is let through"),
        Err(err) => panic!("{err}"),
    };

    // The count is of the instance: it goes on as long as the instance lives.
    assert_eq!(request(&state, "probe", "count").await.unwrap(), "1");

    // Just the most: through, both ways.
    let response = process_http(&state, "probe", post("echo", MB)).await.unwrap();
    assert_eq!(response.body.len(), MB);

    // A request over the most does not reach the backend.
    too_large(
        process_http(&state, "probe", post("echo", MB + 1)).await,
        "request body",
        MB + 1,
    );
    // A response over the most is not handed to the window.
    too_large(
        process_http(&state, "probe", post(&format!("bytes?n={}", MB + 1), 0)).await,
        "response body",
        MB + 1,
    );
    // A message of the window, too.
    assert!(matches!(
        state.lapps.send_to_back("probe", vec![7; MB + 1]).await,
        Err(LappError::BodyTooLarge { what: "message", .. })
    ));
    assert!(state.lapps.send_to_back("probe", vec![7; MB]).await.is_ok());

    // The command refuses a frame that cannot be a body within the most before it reads it.
    let frame = frame::encode_request(&post("echo", MB + frame::MAX_OVERHEAD + 1)).unwrap();
    let refused = command(&state, "probe", InvokeBody::Raw(frame)).await.unwrap_err();
    assert!(refused.contains("bytes long: the most is"), "{refused}");

    // The same instance through all of that.
    assert!(state.lapps.is_running("probe"));
    assert_eq!(request(&state, "probe", "count").await.unwrap(), "2");
}

#[tokio::test]
async fn update_without_changes_keeps_everything() {
    let fixture = Fixture::new("no-op").lapp("echo", MANIFEST, true, None);
    let state = fixture.state();

    assert!(get(&state, "echo").await.is_ok());

    let (_info, updated) = state
        .lapps
        .update_lapp(
            UpdateQuery::new("echo")
                .enabled(true)
                .allow_permission(FrontPermission::InvokeBack),
        )
        .await
        .unwrap();
    assert!(!updated.is_applied());
    assert!(state.lapps.is_running("echo"));
    assert!(!fixture.settings().user_config_path("echo").exists());

    assert!(matches!(
        state
            .lapps
            .update_lapp(UpdateQuery::new("missing").enabled(false))
            .await,
        Err(LappError::NotFound(_))
    ));
}

#[tokio::test]
async fn window_title_falls_back_to_the_manifest_and_the_name() {
    let fixture = Fixture::new("title")
        .lapp("renamed", MANIFEST, true, Some("[application]\ntitle = \"Mine\"\n"))
        .lapp(
            "untitled-user",
            MANIFEST,
            true,
            Some("[application]\nautoload = false\n"),
        )
        .lapp("untitled", "[application]\n", true, None);
    let state = fixture.state();

    let title = |name| state.lapps.check_open(name).unwrap().title().into_owned();
    assert_eq!(title("renamed"), "Mine");
    assert_eq!(title("untitled-user"), "Test");
    assert_eq!(title("untitled"), "untitled");
}

#[tokio::test]
async fn vendor_is_not_a_registered_lapp() {
    let fixture = Fixture::new("vendor").lapp(ReservedLappName::VENDOR, MANIFEST, true, None);
    let state = fixture.state();

    assert!(state.lapps.get_entry(ReservedLappName::VENDOR).is_none());
}

#[tokio::test]
async fn restarted_backend_is_not_compiled_again() {
    let fixture = Fixture::new("compiled-once").lapp("echo", MANIFEST, true, None);
    let state = fixture.state();

    assert!(get(&state, "echo").await.is_ok());

    // Without the component file only the compiled backend can answer.
    fs::remove_file(fixture.settings().back_root.join("echo/back.wasm")).unwrap();
    for enabled in [false, true] {
        state
            .lapps
            .update_lapp(UpdateQuery::new("echo").enabled(enabled))
            .await
            .unwrap();
    }
    assert!(!state.lapps.is_running("echo"));

    assert_eq!(get(&state, "echo").await.unwrap(), "Echo :////api/hello");
    assert!(state.lapps.is_running("echo"));
}

async fn request(state: &State, lapp_name: &str, path: &str) -> Result<String, HttpError> {
    let request = Request::get(format!("/api/{path}")).build().unwrap();
    let response = process_http(state, lapp_name, request).await?;
    Ok(String::from_utf8(response.body).unwrap())
}

/// The decisions of a lapp whose calls have a deadline.
const DEADLINE_USER: &str =
    "[application]\ncall_timeout_ms = 500\n\n[allowed.permissions]\nfront = [\"invoke_back\"]\n";

#[tokio::test]
async fn endless_call_is_interrupted_at_the_deadline_of_the_lapp_and_the_lapp_recovers() {
    let fixture = Fixture::new("deadline")
        .lapp_with_back("probe", MANIFEST, Some("probe"), Some(DEADLINE_USER))
        .lapp("echo", MANIFEST, true, None);
    let state = fixture.state();

    // Compiled beforehand, so that only the calls themselves are timed.
    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");
    assert!(get(&state, "echo").await.is_ok());

    let started = Instant::now();
    let (result, echo) = tokio::join!(
        request(&state, "probe", "loop"),
        // Another lapp is not held up by the endless call.
        async {
            let echo = get(&state, "echo").await;
            (echo, started.elapsed())
        }
    );
    assert_eq!(echo.0.unwrap(), "Echo :////api/hello");
    assert!(echo.1 < Duration::from_millis(400), "{:?}", echo.1);

    assert!(
        matches!(result, Err(HttpError::Lapp(LappError::Timeout { name, timeout_ms: 500 })) if name.as_str() == "probe"),
        "{result:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert!(!state.lapps.is_running("probe"));

    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");
}

#[tokio::test]
async fn memory_beyond_the_limit_fails_the_call_only() {
    let fixture = Fixture::new("memory").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    assert!(matches!(
        request(&state, "probe", "alloc").await,
        Err(HttpError::Lapp(LappError::Handle { .. }))
    ));
    assert!(!state.lapps.is_running("probe"));

    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");
}

/// The decisions of a probe with every permission its manifest asks for.
const PROBE_USER: &str = "[allowed.permissions]\nfront = [\"invoke_back\"]\nback = [\"database\", \"http\"]\n";

/// A probe that may use its database and reach the local server at `port`.
fn busy_fixture(test: &str, port: u16) -> Fixture {
    let manifest = format!(
        "[application]\ntitle = \"Test\"\n\n[required.permissions]\nfront = [\"invoke_back\"]\nback = [\"database\", \
         \"http\"]\n\n[required.network.http.back]\nhosts = [\"127.0.0.1:{port}\"]\ntimeout_ms = 60000\n"
    );
    let user = format!("{PROBE_USER}\n[allowed.network.http.back]\nhosts = [\"127.0.0.1:{port}\"]\n");
    Fixture::new(test).lapp_with_back("probe", &manifest, Some("probe"), Some(&user))
}

fn is_error(result: &Result<String, HttpError>, expected: fn(&LappError) -> bool) -> bool {
    matches!(result, Err(HttpError::Lapp(err)) if expected(err))
}

fn is_terminated(result: &Result<String, HttpError>) -> bool {
    is_error(
        result,
        |err| matches!(err, LappError::Terminated(name) if name.as_str() == "probe"),
    )
}

fn is_busy(result: &Result<String, HttpError>) -> bool {
    is_error(
        result,
        |err| matches!(err, LappError::Busy(name) if name.as_str() == "probe"),
    )
}

async fn pause(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

#[tokio::test]
async fn calls_of_a_lapp_go_one_by_one_and_of_different_lapps_together() {
    for threads in [1, 2] {
        let fixture = Fixture::new(&format!("order-{threads}"))
            .lapp_with_back("probe", MANIFEST, Some("probe"), None)
            .lapp_with_back("other", MANIFEST, Some("probe"), None)
            .lapp("echo", MANIFEST, true, None)
            .with(|settings| settings.runtime_threads = Some(threads));
        let state = fixture.state();
        for lapp in ["probe", "other", "echo"] {
            assert!(request(&state, lapp, "ok").await.is_ok());
        }

        let started = Instant::now();
        let (first, second) = tokio::join!(
            request(&state, "probe", "sleep?ms=300"),
            request(&state, "probe", "sleep?ms=300")
        );
        assert_eq!((first.unwrap(), second.unwrap()), ("slept".into(), "slept".into()));
        assert!(
            started.elapsed() >= Duration::from_millis(600),
            "{:?}",
            started.elapsed()
        );

        let started = Instant::now();
        let (first, second) = tokio::join!(
            request(&state, "probe", "sleep?ms=300"),
            request(&state, "other", "sleep?ms=300")
        );
        assert_eq!((first.unwrap(), second.unwrap()), ("slept".into(), "slept".into()));
        assert!(
            started.elapsed() < Duration::from_millis(550),
            "{:?}",
            started.elapsed()
        );

        // A lapp that computes holds a thread of the runtime until it is done or terminated: with
        // a thread to spare another lapp answers meanwhile, on the only thread it waits.
        let started = Instant::now();
        let (looping, echo) = tokio::join!(request(&state, "probe", "loop"), async {
            pause(50).await;
            let echo = tokio::time::timeout(Duration::from_millis(500), get(&state, "echo")).await;
            let answered = started.elapsed();
            state.lapps.terminate_lapp("probe").await.unwrap();
            (echo, answered)
        });
        assert!(is_terminated(&looping), "{looping:?}");
        match (threads, echo.0) {
            (1, echo) => assert!(echo.is_err(), "{echo:?}"),
            (_, echo) => assert_eq!(echo.unwrap().unwrap(), "Echo :////api/hello"),
        }
        assert!(echo.1 < Duration::from_secs(1), "{threads} threads: {:?}", echo.1);
        // The thread is free again.
        assert_eq!(get(&state, "echo").await.unwrap(), "Echo :////api/hello");
    }
}

#[tokio::test]
async fn stop_waits_for_the_calls_before_it_and_the_next_request_starts_the_backend_anew() {
    let fixture = Fixture::new("stop-waits")
        .lapp_with_back("probe", MANIFEST, Some("probe"), None)
        .with(|settings| settings.queue_timeout_ms = 200);
    let state = fixture.state();
    assert_eq!(request(&state, "probe", "count").await.unwrap(), "1");

    let (sleeping, waits) = tokio::join!(request(&state, "probe", "sleep?ms=1000"), async {
        pause(50).await;
        // The stop is in the queue for longer than a request may be, and every asking waits for it.
        let mut waits = 0;
        loop {
            let lapp = state.lapps.stop_lapp("probe").await.unwrap();
            if !lapp.is_stopping() {
                assert!(!lapp.is_running());
                break waits;
            }
            assert!(lapp.is_running());
            waits += 1;
        }
    });
    assert_eq!(sleeping.unwrap(), "slept");
    assert!(waits >= 2, "{waits}");

    // The count is of a new instance.
    assert_eq!(request(&state, "probe", "count").await.unwrap(), "1");
    assert!(state.lapps.is_running("probe"));
}

#[tokio::test]
async fn stop_of_a_busy_backend_is_told_as_stopping_until_it_is_terminated() {
    let fixture = Fixture::new("stop-terminate").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();
    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");

    let (looping, ()) = tokio::join!(request(&state, "probe", "loop"), async {
        pause(50).await;
        let info = state.lapp_info(&state.lapps.stop_lapp("probe").await.unwrap());
        assert!(info.is_stopping && info.is_running);
        assert_eq!(info.back_state, BackState::Busy);
        assert!(
            info.busy_ms.is_some_and(|ms| ms >= STOP_WAIT.as_millis() as u64),
            "{:?}",
            info.busy_ms
        );

        let started = Instant::now();
        let info = state.lapp_info(&state.lapps.terminate_lapp("probe").await.unwrap());
        assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
        assert!(!info.is_stopping && !info.is_running);
        assert_eq!((info.back_state, info.busy_ms), (BackState::Stopped, None));
    });
    assert!(is_terminated(&looping), "{looping:?}");

    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");
}

#[tokio::test]
async fn terminate_interrupts_whatever_the_backend_does() {
    let port = http_server(false);
    let fixture = busy_fixture("terminate", port);
    let state = fixture.state();
    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");

    let fetch = format!("fetch?url=http://127.0.0.1:{port}/");
    for path in ["loop", "sleep?ms=60000", &fetch, "query"] {
        let (call, queued, ()) = tokio::join!(
            request(&state, "probe", path),
            // In the queue behind the call: refused with it.
            async {
                pause(50).await;
                request(&state, "probe", "ok").await
            },
            async {
                pause(200).await;
                let started = Instant::now();
                state.lapps.terminate_lapp("probe").await.unwrap();
                assert!(
                    started.elapsed() < Duration::from_secs(1),
                    "{path}: {:?}",
                    started.elapsed()
                );
            }
        );
        assert!(is_terminated(&call), "{path}: {call:?}");
        assert!(is_terminated(&queued), "{path}: {queued:?}");
        assert!(!state.lapps.is_running("probe"));

        assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok", "{path}");
    }

    // Nothing to interrupt: the backend stops all the same.
    state.lapps.terminate_lapp("probe").await.unwrap();
    assert!(!state.lapps.is_running("probe"));
    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");
}

#[tokio::test]
async fn call_without_a_deadline_runs_for_as_long_as_it_takes() {
    let fixture = Fixture::new("no-deadline").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    // Longer than the deadline every call used to have.
    let started = Instant::now();
    assert_eq!(request(&state, "probe", "sleep?ms=10500").await.unwrap(), "slept");
    assert!(started.elapsed() >= Duration::from_millis(10_500));
    assert!(state.lapps.is_running("probe"));
}

#[tokio::test]
async fn deadline_is_of_the_lapp_that_has_one() {
    let fixture = Fixture::new("deadline-lapp")
        .lapp_with_back("timed", MANIFEST, Some("probe"), Some(DEADLINE_USER))
        .lapp_with_back("free", MANIFEST, Some("probe"), None);
    let state = fixture.state();
    for lapp in ["timed", "free"] {
        assert!(request(&state, lapp, "ok").await.is_ok());
    }

    let started = Instant::now();
    let (timed, free) = tokio::join!(
        request(&state, "timed", "sleep?ms=60000"),
        request(&state, "free", "sleep?ms=900")
    );
    assert!(
        is_error(
            &timed,
            |err| matches!(err, LappError::Timeout { name, timeout_ms: 500 } if name.as_str() == "timed")
        ),
        "{timed:?}"
    );
    assert_eq!(free.unwrap(), "slept");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert!(!state.lapps.is_running("timed") && state.lapps.is_running("free"));
}

#[tokio::test]
async fn deadline_of_a_lapp_is_a_decision_of_the_user() {
    let fixture = Fixture::new("deadline-update").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();
    let config = fixture.settings().user_config_path("probe");
    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");

    let set = UpdateQuery::new("probe").call_timeout_ms(300);
    assert_eq!(state.lapps.update_lapp(set.clone()).await.unwrap().1, set);
    assert!(!state.lapps.is_running("probe"));
    assert!(fs::read_to_string(&config).unwrap().contains("call_timeout_ms = 300"));

    let result = request(&state, "probe", "loop").await;
    assert!(
        is_error(&result, |err| matches!(err, LappError::Timeout { timeout_ms: 300, .. })),
        "{result:?}"
    );

    // Read from the file by the next run, and unset by zero.
    drop(state);
    let state = fixture.state();
    let result = request(&state, "probe", "sleep?ms=60000").await;
    assert!(
        is_error(&result, |err| matches!(err, LappError::Timeout { .. })),
        "{result:?}"
    );

    let unset = UpdateQuery::new("probe").call_timeout_ms(0);
    assert!(state.lapps.update_lapp(unset).await.unwrap().1.is_applied());
    assert!(!fs::read_to_string(&config).unwrap().contains("call_timeout_ms"));
    assert_eq!(request(&state, "probe", "sleep?ms=600").await.unwrap(), "slept");
}

#[tokio::test]
async fn request_that_waits_too_long_in_the_queue_is_refused_and_not_run() {
    let fixture = Fixture::new("queue-timeout")
        .lapp_with_back("probe", MANIFEST, Some("probe"), None)
        .with(|settings| settings.queue_timeout_ms = 300);
    let state = fixture.state();
    assert_eq!(request(&state, "probe", "count").await.unwrap(), "1");

    let (sleeping, waiting) = tokio::join!(request(&state, "probe", "sleep?ms=1000"), async {
        pause(50).await;
        let started = Instant::now();
        (request(&state, "probe", "count").await, started.elapsed())
    });
    // The call in progress is not a request in the queue: it goes on to its end.
    assert_eq!(sleeping.unwrap(), "slept");
    assert!(is_busy(&waiting.0), "{:?}", waiting.0);
    assert!(waiting.1 < Duration::from_millis(600), "{:?}", waiting.1);

    assert_eq!(request(&state, "probe", "count").await.unwrap(), "2");
}

#[tokio::test]
async fn requests_wait_for_the_backend_to_start() {
    let fixture = Fixture::new("queue-start")
        .lapp_with_back("probe", MANIFEST, Some("probe"), None)
        .with(|settings| settings.queue_timeout_ms = 200);
    let state = fixture.state();

    // The first request compiles the backend, for longer than a request may wait in the queue.
    let started = Instant::now();
    let (first, second, third) = tokio::join!(
        request(&state, "probe", "count"),
        request(&state, "probe", "count"),
        request(&state, "probe", "count")
    );
    assert!(
        started.elapsed() > Duration::from_millis(200),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        (first.unwrap(), second.unwrap(), third.unwrap()),
        ("1".into(), "2".into(), "3".into())
    );
}

#[tokio::test]
async fn full_queue_refuses_at_once() {
    use laplace_lib::lapps::actor::QUEUE_CAPACITY;

    let fixture = Fixture::new("queue-full").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();
    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");

    let (sleeping, (queued, refused)) = tokio::join!(request(&state, "probe", "sleep?ms=500"), async {
        pause(50).await;
        let queued = futures::future::join_all((0..QUEUE_CAPACITY).map(|_| request(&state, "probe", "count")));
        tokio::join!(queued, async {
            pause(50).await;
            let started = Instant::now();
            (request(&state, "probe", "count").await, started.elapsed())
        })
    });
    assert_eq!(sleeping.unwrap(), "slept");
    assert!(is_busy(&refused.0), "{:?}", refused.0);
    assert!(refused.1 < Duration::from_millis(100), "{:?}", refused.1);

    // The queue is handled in its order.
    let counts: Vec<_> = queued.into_iter().map(Result::unwrap).collect();
    let expected: Vec<_> = (1..=QUEUE_CAPACITY).map(|count| count.to_string()).collect();
    assert_eq!(counts, expected);
}

#[tokio::test]
async fn failed_call_leaves_the_actor_with_its_compiled_backend() {
    let fixture = Fixture::new("actor-survives").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();
    assert_eq!(request(&state, "probe", "count").await.unwrap(), "1");

    // Without the component file only the actor that has compiled it can start the backend.
    fs::remove_file(fixture.settings().back_root.join("probe/back.wasm")).unwrap();
    for path in ["panic", "alloc"] {
        let result = request(&state, "probe", path).await;
        assert!(
            is_error(&result, |err| matches!(err, LappError::Handle { .. })),
            "{result:?}"
        );
        assert!(!state.lapps.is_running("probe"));
        assert_eq!(request(&state, "probe", "count").await.unwrap(), "1");
    }
}

const VERSIONED_MANIFEST: &str = r#"
[application]
title = "Test"
version = "0.2.0"

[required.permissions]
front = ["invoke_back"]
"#;

fn last_run_version(fixture: &Fixture, state: &State, name: &str) -> Option<String> {
    let manifest = state.lapps.lapps().remove(0).manifest_settings;
    LappUserSettings::load(fixture.settings().user_config_path(name), &manifest)
        .unwrap()
        .state
        .last_run_version
}

#[tokio::test]
async fn init_gets_the_versions_of_the_last_run_and_of_the_manifest() {
    let fixture = Fixture::new("init-upgrade").lapp_with_back(
        "probe",
        VERSIONED_MANIFEST,
        Some("probe"),
        Some("[allowed.permissions]\nfront = [\"invoke_back\"]\n\n[state]\nlast_run_version = \"0.1.0\"\n"),
    );
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "versions").await.unwrap(), "0.1.0 0.2.0");
    assert_eq!(last_run_version(&fixture, &state, "probe").as_deref(), Some("0.2.0"));

    state.lapps.restart_lapp("probe").await.unwrap();
    assert_eq!(request(&state, "probe", "versions").await.unwrap(), "0.2.0 0.2.0");
}

#[tokio::test]
async fn init_of_a_new_lapp_gets_no_last_run_version() {
    let fixture = Fixture::new("init-new").lapp_with_back("probe", VERSIONED_MANIFEST, Some("probe"), None);
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "versions").await.unwrap(), "none 0.2.0");
    assert_eq!(last_run_version(&fixture, &state, "probe").as_deref(), Some("0.2.0"));
}

#[tokio::test]
async fn manifest_without_a_version_unsets_the_last_run_version() {
    let fixture = Fixture::new("init-unversioned").lapp_with_back(
        "probe",
        MANIFEST,
        Some("probe"),
        Some("[state]\nlast_run_version = \"0.1.0\"\n\n[allowed.permissions]\nfront = [\"invoke_back\"]\n"),
    );
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "versions").await.unwrap(), "0.1.0 none");
    assert_eq!(last_run_version(&fixture, &state, "probe"), None);

    state.lapps.restart_lapp("probe").await.unwrap();
    assert_eq!(request(&state, "probe", "versions").await.unwrap(), "none none");
}

#[tokio::test]
async fn failed_init_keeps_the_lapp_stopped_and_the_version() {
    let fixture = Fixture::new("init-fail").lapp_with_back(
        "probe",
        VERSIONED_MANIFEST,
        Some("probe"),
        Some("[allowed.permissions]\nfront = [\"invoke_back\"]\n\n[state]\nlast_run_version = \"fail\"\n"),
    );
    let state = fixture.state();

    let result = request(&state, "probe", "versions").await;
    assert!(
        matches!(&result, Err(HttpError::Lapp(LappError::Init { name, message }))
            if name.as_str() == "probe" && message == "init is told to fail"),
        "{result:?}"
    );
    assert!(!state.lapps.is_running("probe"));
    assert_eq!(last_run_version(&fixture, &state, "probe").as_deref(), Some("fail"));
}

/// The log records of the test process, caught instead of being written.
fn logged() -> &'static Mutex<Vec<(String, log::Level, String)>> {
    struct Catcher;

    impl log::Log for Catcher {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.target().starts_with("lapp::")
        }

        fn log(&self, record: &log::Record) {
            if self.enabled(record.metadata()) {
                logged()
                    .lock()
                    .unwrap()
                    .push((record.target().to_owned(), record.level(), record.args().to_string()));
            }
        }

        fn flush(&self) {}
    }

    static LOGGED: OnceLock<Mutex<Vec<(String, log::Level, String)>>> = OnceLock::new();
    LOGGED.get_or_init(|| {
        log::set_boxed_logger(Box::new(Catcher)).unwrap();
        log::set_max_level(log::LevelFilter::Trace);
        Mutex::new(Vec::new())
    })
}

fn logged_by(target: &str, text: &str) -> Vec<(log::Level, String)> {
    logged()
        .lock()
        .unwrap()
        .iter()
        .filter(|(record_target, _, message)| record_target == target && message.contains(text))
        .map(|(_, level, message)| (*level, message.clone()))
        .collect()
}

#[tokio::test]
async fn backend_output_goes_to_the_log_line_by_line() {
    logged();
    let fixture = Fixture::new("output").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "print").await.unwrap(), "ok");

    assert_eq!(logged_by("lapp::probe", "probe std"), [
        (log::Level::Info, "probe stdout line".to_owned()),
        (log::Level::Warn, "probe stderr line".to_owned()),
        (log::Level::Warn, "probe stderr tail".to_owned()),
    ]);
}

#[tokio::test]
async fn backend_panic_message_goes_to_the_log() {
    logged();
    let fixture = Fixture::new("panic").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    assert!(request(&state, "probe", "panic").await.is_err());

    let records = logged_by("lapp::probe", "probe is told to panic");
    assert!(matches!(records.as_slice(), [(log::Level::Warn, _), ..]), "{records:?}");
}

#[tokio::test]
async fn backend_of_another_contract_is_not_started() {
    let fixture = Fixture::new("contract").lapp("old", MANIFEST, false, None);

    // A component with the old handler export only; the host reads the text format too.
    let old = r#"(component
        (core module $m (func (export "handle")))
        (core instance $i (instantiate $m))
        (func $handle (canon lift (core func $i "handle")))
        (instance $handler (export "handle" (func $handle)))
        (export "laplace:http/by-client-handler" (instance $handler))
    )"#;
    fs::write(fixture.settings().back_root.join("old/back.wasm"), old).unwrap();
    let state = fixture.state();

    let result = get(&state, "old").await;
    assert!(
        matches!(&result, Err(HttpError::Lapp(LappError::Start { name, error }))
            if name.as_str() == "old" && error.to_string().contains("'laplace:lapp/handler@0.1.0'")),
        "{result:?}"
    );
}

const FILES_MANIFEST: &str = r#"
[application]
title = "Test"

[required.permissions]
front = ["invoke_back"]
back = ["file_read", "file_write"]
"#;

fn files_user_config(back_permissions: &[&str], data_dir: Option<&str>) -> String {
    let data_dir_prop = data_dir.map(|dir| format!("data_dir = {dir:?}\n")).unwrap_or_default();
    format!(
        "[application]\n{data_dir_prop}\n[allowed.permissions]\nfront = [\"invoke_back\"]\nback = {back_permissions:?}\n"
    )
}

fn files_fixture(test: &str, back_permissions: &[&str], data_dir: Option<&str>) -> Fixture {
    Fixture::new(test).lapp_with_back(
        "probe",
        FILES_MANIFEST,
        Some("probe"),
        Some(&files_user_config(back_permissions, data_dir)),
    )
}

#[tokio::test]
async fn backend_without_file_permissions_has_no_files() {
    let fixture = files_fixture("files-none", &[], None);
    let state = fixture.state();

    assert!(
        request(&state, "probe", "write/note.txt")
            .await
            .unwrap()
            .starts_with("error")
    );
    assert!(
        request(&state, "probe", "read/note.txt")
            .await
            .unwrap()
            .starts_with("error")
    );
    assert!(!fixture.settings().data_root.join("probe").exists());
}

#[tokio::test]
async fn file_read_reads_but_does_not_write() {
    let fixture = files_fixture("files-read", &["file_read"], None);
    let state = fixture.state();
    let data_dir = fixture.settings().data_root.join("probe");

    fs::create_dir_all(&data_dir).unwrap();
    fs::write(data_dir.join("note.txt"), "prepared").unwrap();

    assert_eq!(request(&state, "probe", "read/note.txt").await.unwrap(), "prepared");
    assert!(
        request(&state, "probe", "write/new.txt")
            .await
            .unwrap()
            .starts_with("error")
    );
    assert!(
        request(&state, "probe", "write/note.txt")
            .await
            .unwrap()
            .starts_with("error")
    );
    assert!(!data_dir.join("new.txt").exists());
    assert_eq!(fs::read_to_string(data_dir.join("note.txt")).unwrap(), "prepared");
}

#[tokio::test]
async fn file_write_writes_into_the_data_directory() {
    let fixture = files_fixture("files-write", &["file_write"], None);
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "write/note.txt").await.unwrap(), "ok");
    assert_eq!(
        request(&state, "probe", "read/note.txt").await.unwrap(),
        "written by probe"
    );
    assert_eq!(
        fs::read_to_string(fixture.settings().data_root.join("probe/note.txt")).unwrap(),
        "written by probe"
    );
}

#[tokio::test]
async fn user_data_dir_moves_the_files() {
    let own = env::temp_dir().join(format!("laplace-lapps-{}-own-data", process::id()));
    fs::remove_dir_all(&own).ok();

    let fixture = files_fixture("files-own", &["file_write"], Some(own.to_str().unwrap()));
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "write/note.txt").await.unwrap(), "ok");
    assert_eq!(fs::read_to_string(own.join("note.txt")).unwrap(), "written by probe");
    assert!(!fixture.settings().data_root.join("probe").exists());

    fs::remove_dir_all(&own).ok();
}

#[tokio::test]
async fn backend_does_not_leave_its_data_directory() {
    let fixture = files_fixture("files-outside", &["file_read", "file_write"], None);
    let state = fixture.state();
    let data_root = &fixture.settings().data_root;

    fs::create_dir_all(data_root).unwrap();
    fs::write(data_root.join("outside.txt"), "outside").unwrap();

    assert!(
        request(&state, "probe", "read/../outside.txt")
            .await
            .unwrap()
            .starts_with("error")
    );
    assert!(
        request(&state, "probe", "write/../escaped.txt")
            .await
            .unwrap()
            .starts_with("error")
    );
    assert!(!data_root.join("escaped.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_out_of_the_data_directory_is_not_followed() {
    use std::os;

    let fixture = files_fixture("files-symlink", &["file_read"], None);
    let state = fixture.state();
    let data_root = &fixture.settings().data_root;

    fs::create_dir_all(data_root.join("probe")).unwrap();
    fs::write(data_root.join("outside.txt"), "outside").unwrap();
    os::unix::fs::symlink(data_root.join("outside.txt"), data_root.join("probe/link.txt")).unwrap();

    let read = request(&state, "probe", "read/link.txt").await.unwrap();
    assert!(read.starts_with("error"), "{read}");
}

const TODO_MANIFEST: &str = r#"
[application]
title = "Todo"

[required.permissions]
front = ["invoke_back"]
back = ["database"]

[database]
path = "todos.db"
"#;

const TODO_ALLOWED: &str = "[allowed.permissions]\nfront = [\"invoke_back\"]\nback = [\"database\"]\n";

async fn todo_call(state: &State, method: &str, path: &str, body: &str) -> (u16, String) {
    let request = Request::builder()
        .method(method)
        .uri(format!("/api/{path}"))
        .body(body.as_bytes().to_vec())
        .build()
        .unwrap();
    let response = process_http(state, "todo", request).await.unwrap();
    (response.status.as_u16(), String::from_utf8(response.body).unwrap())
}

#[tokio::test]
async fn todo_without_the_database_permission_tells_why() {
    let fixture = Fixture::new("todo-denied").lapp_with_back("todo", TODO_MANIFEST, Some("todo"), None);
    let state = fixture.state();

    let (status, body) = todo_call(&state, "GET", "list", "").await;
    assert_eq!(status, 500);
    assert_eq!(body, r#"{"Error":"permission denied: database"}"#);
    assert!(state.lapps.is_running("todo"));
    assert!(!fixture.settings().data_root.join("todo").exists());
}

#[tokio::test]
async fn todo_tasks_survive_a_restart() {
    let fixture = Fixture::new("todo-tasks").lapp_with_back("todo", TODO_MANIFEST, Some("todo"), Some(TODO_ALLOWED));
    let state = fixture.state();

    assert_eq!(
        todo_call(&state, "GET", "list", "").await,
        (200, r#"{"List":[]}"#.into())
    );
    assert_eq!(
        todo_call(
            &state,
            "POST",
            "add",
            r#"{"description":"Buy 'milk'; DROP TABLE tasks"}"#
        )
        .await,
        (
            200,
            r#"{"List":[{"id":1,"description":"Buy 'milk'; DROP TABLE tasks","completed":false}]}"#.into()
        )
    );
    assert!(fixture.settings().data_root.join("todo/todos.db").exists());

    state.lapps.restart_lapp("todo").await.unwrap();
    assert_eq!(
        todo_call(
            &state,
            "POST",
            "update",
            r#"{"id":1,"description":"Buy milk","completed":true}"#
        )
        .await,
        (
            200,
            r#"{"List":[{"id":1,"description":"Buy milk","completed":true}]}"#.into()
        )
    );
    assert_eq!(
        todo_call(&state, "POST", "add", r#"{"description":"Bake"}"#).await.0,
        200
    );
    assert_eq!(
        todo_call(&state, "POST", "clear_completed", "").await,
        (
            200,
            r#"{"List":[{"id":2,"description":"Bake","completed":false}]}"#.into()
        )
    );
    assert_eq!(
        todo_call(&state, "POST", "delete", "2").await,
        (200, r#"{"List":[]}"#.into())
    );
    assert_eq!(
        todo_call(&state, "POST", "update", r#"{"id":7,"description":"x"}"#)
            .await
            .0,
        500
    );
}

#[tokio::test]
async fn database_path_outside_the_data_directory_is_refused() {
    let manifest = TODO_MANIFEST.replace(r#"path = "todos.db""#, r#"path = "../todos.db""#);
    let fixture = Fixture::new("todo-path").lapp_with_back("todo", &manifest, Some("todo"), Some(TODO_ALLOWED));
    let state = fixture.state();

    let request = Request::get("/api/list").build().unwrap();
    let result = process_http(&state, "todo", request).await;
    assert!(
        matches!(&result, Err(HttpError::Lapp(LappError::Start { error, .. }))
            if error.to_string().contains("'../todos.db'")),
        "{result:?}"
    );
    assert!(!fixture.settings().data_root.join("todos.db").exists());
}

/// A local HTTP server for the outgoing requests: answers every one with `hello`, or never answers.
fn http_server(answers: bool) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            thread::spawn(move || {
                use std::io::{BufRead, BufReader, Write};

                // The whole request is read, its body too: a socket closed with unread data is reset,
                // and the client gets no answer.
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut content_length, mut chunked) = (0, false);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                    let header = line.to_ascii_lowercase();
                    if let Some(length) = header.strip_prefix("content-length:") {
                        content_length = length.trim().parse().unwrap_or(0);
                    }
                    chunked |= header.starts_with("transfer-encoding:") && header.contains("chunked");
                    line.clear();
                }
                if chunked {
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        let size = usize::from_str_radix(line.trim(), 16).unwrap_or(0);
                        let mut chunk = vec![0; size + 2];
                        if std::io::Read::read_exact(&mut reader, &mut chunk).is_err() || size == 0 {
                            break;
                        }
                    }
                } else {
                    std::io::Read::read_exact(&mut reader, &mut vec![0; content_length]).ok();
                }
                if answers {
                    stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello")
                        .ok();
                } else {
                    thread::sleep(Duration::from_secs(30));
                }
            });
        }
    });
    port
}

fn http_fixture(test: &str, required_hosts: &str, allowed_hosts: &str, permitted: bool) -> Fixture {
    let manifest = format!(
        "[application]\ntitle = \"Test\"\n\n[required.permissions]\nfront = [\"invoke_back\"]\nback = [\"http\"]\n\n\
         [required.network.http.back]\nhosts = {required_hosts}\nmethods = [\"get\"]\ntimeout_ms = 200\n"
    );
    let back = if permitted { "[\"http\"]" } else { "[]" };
    let user_config = format!(
        "[allowed.permissions]\nfront = [\"invoke_back\"]\nback = {back}\n\n[allowed.network.http.back]\nhosts = \
         {allowed_hosts}\n"
    );

    Fixture::new(test).lapp_with_back("probe", &manifest, Some("probe"), Some(&user_config))
}

async fn fetch(state: &State, query: &str) -> String {
    request(state, "probe", &format!("fetch?{query}")).await.unwrap()
}

#[tokio::test]
async fn outgoing_http_needs_the_permission() {
    let port = http_server(true);
    let host = format!("[\"127.0.0.1:{port}\"]");
    let fixture = http_fixture("http-denied", &host, &host, false);
    let state = fixture.state();

    let answer = fetch(&state, &format!("url=http://127.0.0.1:{port}/")).await;
    assert!(answer.starts_with("denied"), "{answer}");
}

#[tokio::test]
async fn outgoing_http_reaches_a_listed_host() {
    let port = http_server(true);
    let host = format!("[\"127.0.0.1:{port}\"]");
    let fixture = http_fixture("http-listed", &host, &host, true);
    let state = fixture.state();

    assert_eq!(
        fetch(&state, &format!("url=http://127.0.0.1:{port}/hi")).await,
        "200 hello"
    );

    let other = http_server(true);
    let answer = fetch(&state, &format!("url=http://127.0.0.1:{other}/")).await;
    assert!(answer.starts_with("denied"), "{answer}");

    let answer = fetch(&state, &format!("url=http://127.0.0.1:{port}/&method=POST")).await;
    assert!(answer.starts_with("denied"), "{answer}");
}

#[tokio::test]
async fn outgoing_http_to_all_hosts_is_not_local() {
    let port = http_server(true);
    let fixture = http_fixture("http-all", "\"all\"", "\"all\"", true);
    let state = fixture.state();

    for url in [
        format!("http://127.0.0.1:{port}/"),
        format!("https://127.0.0.1:{port}/"),
        format!("https://localhost:{port}/"),
    ] {
        let answer = fetch(&state, &format!("url={url}")).await;
        assert!(answer.starts_with("denied"), "{url}: {answer}");
    }
}

#[tokio::test]
async fn outgoing_http_times_out_and_the_back_goes_on() {
    let port = http_server(false);
    let host = format!("[\"127.0.0.1:{port}\"]");
    let fixture = http_fixture("http-timeout", &host, &host, true);
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");

    let started = Instant::now();
    let answer = fetch(&state, &format!("url=http://127.0.0.1:{port}/")).await;
    assert!(answer.starts_with("error"), "{answer}");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());

    assert_eq!(request(&state, "probe", "ok").await.unwrap(), "ok");
}

#[tokio::test]
async fn outgoing_http_methods_are_of_the_host_entry() {
    let port = http_server(true);
    let required = format!("[{{ host = \"127.0.0.1:{port}\", methods = [\"post\"] }}]");
    let allowed = format!("[\"127.0.0.1:{port}\"]");
    let fixture = http_fixture("http-entry-methods", &required, &allowed, true);
    let state = fixture.state();

    let url = format!("url=http://127.0.0.1:{port}/");
    assert_eq!(fetch(&state, &format!("{url}&method=POST")).await, "200 hello");
    let answer = fetch(&state, &url).await;
    assert!(answer.starts_with("denied"), "{answer}");
}

#[tokio::test]
async fn outgoing_http_methods_narrowed_by_the_user() {
    let port = http_server(true);
    let required = format!("[{{ host = \"127.0.0.1:{port}\", methods = [\"get\", \"post\"] }}]");
    let allowed = format!("[{{ host = \"127.0.0.1:{port}\", methods = [\"get\"] }}]");
    let fixture = http_fixture("http-user-methods", &required, &allowed, true);
    let state = fixture.state();

    let url = format!("url=http://127.0.0.1:{port}/");
    assert_eq!(fetch(&state, &url).await, "200 hello");
    let answer = fetch(&state, &format!("{url}&method=POST")).await;
    assert!(answer.starts_with("denied"), "{answer}");
}

#[tokio::test]
async fn outgoing_http_to_a_network() {
    let port = http_server(true);
    let url = format!("url=http://127.0.0.1:{port}/");

    let loopback = format!("[{{ network = \"loopback\", ports = [{port}] }}]");
    let fixture = http_fixture("http-net-loopback", &loopback, "\"all\"", true);
    let state = fixture.state();

    assert_eq!(fetch(&state, &url).await, "200 hello");

    let lan = "[{ network = \"lan\" }]";
    let fixture = http_fixture("http-net-lan", lan, "\"all\"", true);
    let state = fixture.state();

    let answer = fetch(&state, &url).await;
    assert!(answer.starts_with("denied"), "{answer}");
}

#[tokio::test]
async fn outgoing_http_user_network_stays_inside_the_manifest_one() {
    let port = http_server(true);
    let url = format!("url=http://127.0.0.1:{port}/");
    let user = "[{ network = \"127.0.0.0/8\" }]";

    let fixture = http_fixture("http-net-outside", "[{ network = \"lan\" }]", user, true);
    let state = fixture.state();

    let answer = fetch(&state, &url).await;
    assert!(answer.starts_with("denied"), "{answer}");

    let fixture = http_fixture("http-net-inside", "[{ network = \"loopback\" }]", user, true);
    let state = fixture.state();

    assert_eq!(fetch(&state, &url).await, "200 hello");
}

/// A subscriber that keeps the messages it gets, as text.
fn receiver() -> (Arc<Mutex<Vec<String>>>, laplace_lib::front::Subscriber) {
    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = received.clone();
    let subscriber = Box::new(move |message: Vec<u8>| {
        sink.lock().unwrap().push(String::from_utf8(message).unwrap());
        Ok(())
    });
    (received, subscriber)
}

#[tokio::test]
async fn backend_pushes_to_the_subscribed_window() {
    let fixture = Fixture::new("push").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "push").await.unwrap(), "error: no client");

    let (received, subscriber) = receiver();
    state.lapps.subscribe("probe", subscriber).unwrap();
    assert_eq!(request(&state, "probe", "push").await.unwrap(), "ok");
    assert_eq!(*received.lock().unwrap(), ["pushed"]);

    // A new instance pushes to the same window.
    state.lapps.restart_lapp("probe").await.unwrap();
    assert_eq!(request(&state, "probe", "push").await.unwrap(), "ok");
    assert_eq!(received.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn window_message_reaches_the_backend_and_its_answer_the_window() {
    let fixture = Fixture::new("push-message").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    let (received, subscriber) = receiver();
    state.lapps.subscribe("probe", subscriber).unwrap();
    state.lapps.send_to_back("probe", b"hi".to_vec()).await.unwrap();
    assert_eq!(*received.lock().unwrap(), ["echo: hi"]);
}

#[tokio::test]
async fn gone_window_is_unsubscribed() {
    let fixture = Fixture::new("push-gone").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    state
        .lapps
        .subscribe("probe", Box::new(|_| Err("closed".into())))
        .unwrap();
    let answer = request(&state, "probe", "push").await.unwrap();
    assert!(answer.contains("the client is gone: closed"), "{answer}");
    assert_eq!(request(&state, "probe", "push").await.unwrap(), "error: no client");
}

#[tokio::test]
async fn channel_needs_invoke_back() {
    let manifest = "[application]\ntitle = \"Test\"\n";
    let fixture = Fixture::new("push-denied").lapp_with_back("probe", manifest, Some("probe"), None);
    let state = fixture.state();

    let (_received, subscriber) = receiver();
    assert!(matches!(
        state.lapps.subscribe("probe", subscriber),
        Err(LappError::PermissionDenied { .. })
    ));
    assert!(matches!(
        state.lapps.send_to_back("probe", b"hi".to_vec()).await,
        Err(LappError::PermissionDenied { .. })
    ));
}

#[tokio::test]
async fn stop_lapp_stops_the_backend_and_keeps_the_decisions() {
    let fixture = Fixture::new("stop")
        .lapp("echo", MANIFEST, true, None)
        .lapp("front-only", MANIFEST, false, None);
    let state = fixture.state();

    assert!(get(&state, "echo").await.is_ok());
    let before = state
        .lapps
        .get_entry("echo")
        .unwrap()
        .lapp()
        .user_settings_read()
        .clone();

    let info = state.lapp_info(&state.lapps.stop_lapp("echo").await.unwrap());
    assert!(!info.is_running && info.has_backend);
    assert!(!state.lapps.is_running("echo"));
    assert_eq!(
        format!(
            "{:?}",
            state.lapps.get_entry("echo").unwrap().lapp().user_settings_read()
        ),
        format!("{before:?}")
    );
    assert!(!fixture.settings().user_config_path("echo").exists());

    // The next request starts it anew.
    assert!(get(&state, "echo").await.is_ok());

    let front_only = state.lapp_info(&state.lapps.stop_lapp("front-only").await.unwrap());
    assert!(!front_only.has_backend && !front_only.is_running);
    assert!(matches!(
        state.lapps.stop_lapp("missing").await,
        Err(LappError::NotFound(_))
    ));
}

#[tokio::test]
async fn launcher_is_told_of_the_frontend_and_the_icon_of_a_lapp() {
    let fixture = Fixture::new("files")
        .lapp("full", MANIFEST, true, None)
        .lapp("bare", MANIFEST, true, None);
    let front = fixture.front_root().join("full");
    fs::create_dir_all(&front).unwrap();
    fs::write(front.join("index.html"), "full").unwrap();
    fs::write(fixture.settings().back_root.join("full/icon.png"), "png").unwrap();
    // A frontend without a start page opens no window, and an icon is not a directory.
    fs::create_dir_all(fixture.front_root().join("bare")).unwrap();
    fs::create_dir_all(fixture.settings().back_root.join("bare/icon.png")).unwrap();
    let state = fixture.state();

    let lapps = state.lapps_info();
    let [bare, full] = lapps.as_slice() else {
        panic!("{lapps:?}");
    };
    assert!(full.has_frontend && full.has_icon);
    assert!(!bare.has_frontend && !bare.has_icon);

    let info = state.lapp_info(&state.lapps.get_entry("full").unwrap());
    assert!(info.has_frontend && info.has_icon && info.has_backend);
}

#[tokio::test]
async fn backend_is_started_without_a_window() {
    let fixture = Fixture::new("start")
        .lapp("echo", MANIFEST, true, None)
        .lapp("front-only", MANIFEST, false, None)
        .lapp("off", MANIFEST, true, Some("[application]\nenabled = false\n"));
    let state = fixture.state();
    assert!(!state.lapps.is_running("echo"));

    let started = state.lapps.start_lapp("echo").await.unwrap();
    assert!(started.is_running() && state.lapps.is_running("echo"));
    assert_eq!(state.lapp_info(&started).back_state, BackState::Running);
    // Started again, it is the same instance.
    assert!(state.lapps.start_lapp("echo").await.unwrap().is_running());

    assert!(matches!(
        state.lapps.start_lapp("front-only").await,
        Err(LappError::NoBackend(_))
    ));
    assert!(matches!(
        state.lapps.start_lapp("off").await,
        Err(LappError::NotEnabled(_))
    ));
    assert!(!state.lapps.is_running("off"));
    assert!(matches!(
        state.lapps.start_lapp("missing").await,
        Err(LappError::NotFound(_))
    ));
}

#[tokio::test]
async fn icons_of_the_lapps_are_served_to_the_launcher_window_only() {
    use tauri::http::{Request, StatusCode};

    let fixture = Fixture::new("icons")
        .lapp("echo", MANIFEST, true, None)
        .lapp("plain", MANIFEST, false, None);
    let back_root = &fixture.settings().back_root;
    fs::write(back_root.join("echo/icon.png"), "icon").unwrap();
    fs::write(back_root.join("secret.png"), "secret").unwrap();
    let launcher_front = fixture.front_root().join("laplace");
    fs::create_dir_all(&launcher_front).unwrap();
    fs::write(launcher_front.join("index.html"), "launcher").unwrap();
    let state = fixture.state();

    let get = |scheme: &str, window: &str, path: &str| {
        let request = Request::get(format!("lapp-{scheme}://localhost{path}"))
            .body(Vec::new())
            .unwrap();
        state.asset_response(scheme, window, &request)
    };

    let icon = get("laplace", "laplace", "/.laplace/icons/echo.png");
    assert_eq!(icon.status(), StatusCode::OK);
    assert_eq!(icon.body(), b"icon");
    assert_eq!(icon.headers()["Content-Type"], "image/png");
    assert_eq!(icon.headers()["X-Content-Type-Options"], "nosniff");

    // No icon, no such lapp, and no other file by the name of a lapp.
    for missing in [
        "/.laplace/icons/plain.png",
        "/.laplace/icons/missing.png",
        "/.laplace/icons/..%2Fsecret.png",
        "/.laplace/icons/../secret.png",
        "/.laplace/icons/echo/icon.png",
        "/.laplace/icons/.png",
    ] {
        assert_ne!(get("laplace", "laplace", missing).status(), StatusCode::OK, "{missing}");
    }

    // Neither to the window of a lapp, nor through the scheme of one.
    assert_eq!(
        get("laplace", "echo", "/.laplace/icons/echo.png").status(),
        StatusCode::FORBIDDEN
    );
    assert_ne!(get("echo", "echo", "/.laplace/icons/echo.png").status(), StatusCode::OK);
    assert_eq!(get("echo", "laplace", "/icon.png").status(), StatusCode::FORBIDDEN);
    assert_eq!(get("echo", "laplace", "/index.html").status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn back_hosts_change_stops_the_backend() {
    let manifest = "[application]\ntitle = \"Test\"\n\n[required.permissions]\nfront = [\"invoke_back\"]\nback = \
                    [\"http\"]\n\n[required.network.http.back]\nhosts = [\"api.org\"]\n";
    let fixture = Fixture::new("hosts-update").lapp("echo", manifest, true, None);
    let state = fixture.state();
    assert!(get(&state, "echo").await.is_ok());

    let query = UpdateQuery::new("echo").allow_http_host(LappSide::Back, Some("api.org".into()));
    assert!(state.lapps.update_lapp(query).await.unwrap().1.is_applied());
    assert!(!state.lapps.is_running("echo"));

    let config = fs::read_to_string(fixture.settings().user_config_path("echo")).unwrap();
    assert!(config.contains("api.org"), "{config}");
    assert_eq!(
        fs::read_to_string(fixture.settings().manifest_path("echo")).unwrap(),
        manifest
    );
}

/// A directory outside of the roots of a fixture, removed when dropped.
struct OwnDir(PathBuf);

impl OwnDir {
    fn new(test: &str) -> Self {
        let dir = env::temp_dir().join(format!("laplace-lapps-{}-{test}-own", process::id()));
        fs::remove_dir_all(&dir).ok();
        Self(dir)
    }
}

impl Drop for OwnDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

#[tokio::test]
async fn data_directory_change_stops_the_backend_and_the_next_instance_works_in_the_new_one() {
    let fixture = files_fixture("data-dir-change", &["file_write"], None);
    let state = fixture.state();
    let default = fixture.settings().data_root.join("probe");
    let own = OwnDir::new("data-dir-change");

    assert_eq!(request(&state, "probe", "write/note.txt").await.unwrap(), "ok");
    assert!(default.join("note.txt").exists());
    assert_eq!(state.lapps.lapps()[0].data_dir, default);

    // The directory is made by the change; the data is not moved.
    let query = UpdateQuery::new("probe").data_dir(Some(own.0.clone()));
    let (entry, updated) = state.lapps.update_lapp(query.clone()).await.unwrap();
    assert_eq!(updated, query);
    assert!(!state.lapps.is_running("probe") && own.0.is_dir());
    assert_eq!(state.lapp_info(&entry).data_dir, own.0);
    assert!(!own.0.join("note.txt").exists() && default.join("note.txt").exists());

    assert!(
        request(&state, "probe", "read/note.txt")
            .await
            .unwrap()
            .starts_with("error")
    );
    assert_eq!(request(&state, "probe", "write/new.txt").await.unwrap(), "ok");
    assert!(own.0.join("new.txt").exists() && !default.join("new.txt").exists());
    assert!(
        fs::read_dir(&own.0).unwrap().count() == 1,
        "the write check leaves nothing"
    );

    // The same once more changes nothing and stops nothing.
    assert!(!state.lapps.update_lapp(query).await.unwrap().1.is_applied());
    assert!(state.lapps.is_running("probe"));

    // Back to the default one, which is in the file as no directory at all.
    let back = UpdateQuery::new("probe").data_dir(None);
    assert!(state.lapps.update_lapp(back).await.unwrap().1.is_applied());
    assert!(!state.lapps.is_running("probe"));
    assert_eq!(
        request(&state, "probe", "read/note.txt").await.unwrap(),
        "written by probe"
    );
    let config = fs::read_to_string(fixture.settings().user_config_path("probe")).unwrap();
    assert!(!config.contains("data_dir"), "{config}");
}

#[tokio::test]
async fn unfit_data_directory_changes_nothing_and_asking_about_one_creates_nothing() {
    let fixture = files_fixture("data-dir-unfit", &["file_write"], None).lapp("other", MANIFEST, true, None);
    let state = fixture.state();
    let config_path = fixture.settings().user_config_path("probe");
    let config = fs::read_to_string(&config_path).unwrap();
    let own = OwnDir::new("data-dir-unfit");
    let info = |dir: Option<PathBuf>| state.lapps.data_dir_info("probe", dir, &fixture.front_root());

    assert_eq!(request(&state, "probe", "write/note.txt").await.unwrap(), "ok");

    // A file is no directory, nor is anything under it; an empty path is none.
    fs::create_dir_all(&own.0).unwrap();
    let file = own.0.join("file");
    fs::write(&file, "").unwrap();
    for unfit in [file.clone(), file.join("sub"), PathBuf::new()] {
        let result = state
            .lapps
            .update_lapp(UpdateQuery::new("probe").data_dir(Some(unfit.clone())))
            .await;
        assert!(
            matches!(&result, Err(LappError::DataDir { name, .. }) if name.as_str() == "probe"),
            "{unfit:?}: {:?}",
            result.map(|(_, updated)| updated)
        );
    }
    assert!(matches!(info(Some(file)), Err(LappError::DataDir { .. })));
    assert!(matches!(info(Some(PathBuf::new())), Err(LappError::DataDir { .. })));
    assert!(state.lapps.is_running("probe"));
    assert_eq!(fs::read_to_string(&config_path).unwrap(), config);
    assert_eq!(
        state.lapps.lapps()[1].data_dir,
        fixture.settings().data_root.join("probe")
    );

    // Asking tells where the path leads and what is there, and makes nothing.
    let new = own.0.join("new/data");
    let asked = info(Some(new.clone())).unwrap();
    assert!(!asked.exists && !asked.has_data && asked.is_external, "{asked:?}");
    assert_eq!(
        (asked.path.as_path(), asked.data_dir.as_deref()),
        (new.as_path(), Some(new.as_path()))
    );
    assert!(asked.shared_with.is_empty() && asked.last_run_version.is_none());
    assert!(!new.exists() && !own.0.join("new").exists());

    let inner = info(Some("archive".into())).unwrap();
    assert!(!inner.is_external && !inner.exists, "{inner:?}");
    assert!(!fixture.settings().data_root.join("probe/archive").exists());

    let filled = info(Some(own.0.clone())).unwrap();
    assert!(filled.exists && filled.has_data && filled.is_external, "{filled:?}");

    // The directory in effect is not a change.
    assert!(matches!(info(None), Err(LappError::DataDir { .. })));

    // What the platform and the other lapps keep is told.
    let settings = fixture.settings();
    let shared = info(Some(settings.back_root.join("probe"))).unwrap();
    assert_eq!(shared.shared_with, vec![settings.back_root.clone()]);
    let shared = info(Some(settings.data_root.clone())).unwrap();
    assert_eq!(shared.shared_with, [settings.data_root.join("other")]);
    let shared = info(Some("../other/sub".into())).unwrap();
    assert!(shared.is_external, "{shared:?}");
    assert_eq!(shared.shared_with, [settings.data_root.join("other")]);

    assert!(matches!(
        state.lapps.data_dir_info("missing", None, &fixture.front_root()),
        Err(LappError::NotFound(_))
    ));
}

fn versioned_fixture(test: &str, name: &str, last_run_version: &str) -> Fixture {
    Fixture::new(test).lapp_with_back(
        name,
        VERSIONED_MANIFEST,
        Some("probe"),
        Some(&format!(
            "[allowed.permissions]\nfront = [\"invoke_back\"]\n\n[state]\nlast_run_version = \"{last_run_version}\"\n"
        )),
    )
}

#[tokio::test]
async fn data_directory_changes_with_the_version_reset_or_kept() {
    let fixture = versioned_fixture("data-dir-version", "probe", "0.1.0");
    let state = fixture.state();
    let own = OwnDir::new("data-dir-version");

    assert_eq!(request(&state, "probe", "versions").await.unwrap(), "0.1.0 0.2.0");

    // Reset: the data of the new directory is of no known version.
    let reset = UpdateQuery::new("probe")
        .data_dir(Some(own.0.clone()))
        .reset_last_run_version(true);
    assert_eq!(state.lapps.update_lapp(reset.clone()).await.unwrap().1, reset);
    assert_eq!(last_run_version(&fixture, &state, "probe"), None);
    assert_eq!(request(&state, "probe", "versions").await.unwrap(), "none 0.2.0");
    assert_eq!(last_run_version(&fixture, &state, "probe").as_deref(), Some("0.2.0"));

    // Kept: the data is said to be the same.
    let kept = UpdateQuery::new("probe").data_dir(None);
    assert!(state.lapps.update_lapp(kept).await.unwrap().1.is_applied());
    assert_eq!(last_run_version(&fixture, &state, "probe").as_deref(), Some("0.2.0"));
    assert_eq!(request(&state, "probe", "versions").await.unwrap(), "0.2.0 0.2.0");

    // The version alone is not reset.
    assert!(matches!(
        state
            .lapps
            .update_lapp(UpdateQuery::new("probe").reset_last_run_version(true))
            .await,
        Err(LappError::Refused { .. })
    ));
    assert_eq!(last_run_version(&fixture, &state, "probe").as_deref(), Some("0.2.0"));
}

/// A start that is under way when the data directory changes is of the directory before: the
/// version it would remember is not the one of the data in the new directory.
#[tokio::test]
async fn start_under_way_does_not_tell_the_version_of_the_new_data_directory() {
    logged();

    for (name, reset) in [("slow-reset", true), ("slow-kept", false)] {
        let fixture = versioned_fixture(name, name, "sleep-700");
        let state = fixture.state();
        let own = OwnDir::new(name);

        let change = async {
            wait_for("init sleeps", || {
                !logged_by(&format!("lapp::{name}"), "init sleeps").is_empty()
            })
            .await;
            let query = UpdateQuery::new(name)
                .data_dir(Some(own.0.clone()))
                .reset_last_run_version(reset);
            state.lapps.update_lapp(query).await.unwrap().1
        };
        let (versions, updated) = tokio::join!(request(&state, name, "versions"), change);

        assert_eq!(versions.unwrap(), "sleep-700 0.2.0", "{name}");
        assert_eq!(updated.reset_last_run_version, reset);
        let expected = (!reset).then_some("sleep-700");
        assert_eq!(last_run_version(&fixture, &state, name).as_deref(), expected, "{name}");

        // The stop the change has asked for comes after the start; the next one is of the new
        // directory, with the version the change has left.
        wait_for("the backend stops", || !state.lapps.is_running(name)).await;
        assert_eq!(last_run_version(&fixture, &state, name).as_deref(), expected, "{name}");
        if reset {
            assert_eq!(request(&state, name, "versions").await.unwrap(), "none 0.2.0");
            assert_eq!(last_run_version(&fixture, &state, name).as_deref(), Some("0.2.0"));
        }
    }
}

#[tokio::test]
async fn title_and_tags_of_the_user_are_kept_and_stop_nothing() {
    let fixture = Fixture::new("texts").lapp("echo", MANIFEST, true, None);
    let state = fixture.state();
    assert!(get(&state, "echo").await.is_ok());

    let query = UpdateQuery::new("echo")
        .title("Mine")
        .description("My echo")
        .tags(Some(vec!["own".into()]));
    let (entry, updated) = state.lapps.update_lapp(query.clone()).await.unwrap();
    assert_eq!(updated, query);
    assert!(state.lapps.is_running("echo"));

    let info = state.lapp_info(&entry);
    assert_eq!(
        (info.title(), info.description(), info.tags()),
        ("Mine", Some("My echo"), &["own".to_owned()][..])
    );
    assert_eq!(state.lapps.check_open("echo").unwrap().title(), "Mine");

    // Read anew, as after a restart of the platform.
    let info = fixture.state().lapps.lapps().remove(0);
    assert_eq!((info.title(), info.tags()), ("Mine", &["own".to_owned()][..]));

    let unset = UpdateQuery::new("echo").title("").description("").tags(None);
    let (entry, _) = state.lapps.update_lapp(unset).await.unwrap();
    let info = state.lapp_info(&entry);
    assert_eq!((info.title(), info.description(), info.tags().len()), ("Test", None, 0));
    assert!(state.lapps.is_running("echo"));
}

#[tokio::test]
async fn lapp_request_rules_given_in_the_launcher_are_in_effect_at_once_and_stop_nothing() {
    use laplace_settings::lapp::update::RequestDirection::{Incoming, Outgoing};
    use laplace_settings::lapp::{HttpMethod, HttpMethods, LappRequestRule};

    // Nothing is decided yet about either lapp, and the called one is installed as `echo2`.
    let fixture = Fixture::new("lapp-request-update")
        .lapp("caller", CALLER_MANIFEST, false, None)
        .lapp("echo2", MANIFEST, true, None);
    let state = fixture.state();
    let call = || async { lapp_request(&state, "/api/hello", None).await };
    let denied =
        |result: Result<_, HttpError>| matches!(result, Err(HttpError::Lapp(LappError::LappRequestDenied { .. })));
    let lapps = &state.lapps;
    let update = |query: UpdateQuery| async move {
        let (_, updated) = lapps.update_lapp(query.clone()).await.unwrap();
        assert_eq!(updated, query);
    };
    let asked = LappRequestRule {
        methods: HttpMethods::List(vec![HttpMethod::Get]),
        request: "/api/*".into(),
    };
    let taken = LappRequestRule {
        methods: HttpMethods::All,
        request: "/api/*".into(),
    };

    assert!(get(&state, "echo2").await.is_ok());
    // There is no `echo` on this device, and nothing says which lapp it is.
    assert!(matches!(
        call().await,
        Err(HttpError::Lapp(LappError::NotFound(name))) if name == "echo"
    ));

    update(UpdateQuery::new("caller").allow_permission(FrontPermission::LappsOutgoing)).await;
    update(UpdateQuery::new("caller").lapp_request_target("echo", Some("echo2".into()))).await;
    update(UpdateQuery::new("caller").allow_lapp_request(Outgoing, "echo", asked.clone())).await;
    assert!(denied(call().await), "the called lapp has not agreed yet");

    update(UpdateQuery::new("echo2").allow_lapp_request(Incoming, "caller", taken.clone())).await;
    assert!(denied(call().await), "the called lapp takes no requests of lapps yet");
    assert!(state.lapps.is_running("echo2"), "a rule stops nothing");

    // The permission is one: it stops the backend, as any other does.
    update(UpdateQuery::new("echo2").allow_permission(laplace_settings::lapp::access::BackPermission::LappsIncoming))
        .await;
    assert_eq!(caller_headers(&call().await.unwrap()), ["caller"]);
    assert!(state.lapps.is_running("echo2"));

    // What the manifest does not ask for is refused.
    assert!(matches!(
        state
            .lapps
            .update_lapp(UpdateQuery::new("caller").allow_lapp_request(Outgoing, "echo", taken.clone()))
            .await,
        Err(LappError::Refused { .. })
    ));

    // Either side takes its rule back, and the request is denied again; the backend runs on.
    update(UpdateQuery::new("echo2").deny_lapp_request(Incoming, "caller", taken.clone())).await;
    assert!(denied(call().await));
    update(UpdateQuery::new("echo2").allow_lapp_request(Incoming, "caller", taken)).await;
    assert!(call().await.is_ok());
    update(UpdateQuery::new("caller").deny_lapp_request(Outgoing, "echo", asked)).await;
    assert!(call().await.is_err());
    assert!(state.lapps.is_running("echo2"));

    // The decisions are read back by a platform started anew.
    let restarted = fixture.state();
    assert!(restarted.lapps.get_entry("caller").is_some() && restarted.lapps.get_entry("echo2").is_some());
}

const CALLER_MANIFEST: &str = r#"
[application]
title = "Caller"

[required.permissions]
front = ["lapps_outgoing"]

[[required.lapp_requests]]
lapp_name = "echo"
outgoing = [{ methods = ["get"], request = "/api/*" }]
"#;

const CALLER_USER: &str = r#"
[allowed.permissions]
front = ["lapps_outgoing"]

[[allowed.lapp_requests]]
lapp_name = "echo"
outgoing = [{ request = "/api/*" }]
"#;

const CALLED_USER: &str = r#"
[allowed.permissions]
front = ["invoke_back"]
back = ["lapps_incoming"]

[[allowed.lapp_requests]]
lapp_name = "caller"
incoming = [{ request = "/api/*" }]
"#;

async fn lapp_request(
    state: &State,
    path: &str,
    forged: Option<&str>,
) -> Result<laplace_common_api::http::Response, HttpError> {
    let mut request = Request::get(path).build().unwrap();
    if let Some(forged) = forged {
        request.headers.push(laplace_common_api::http::Header {
            name: "X-Laplace-Lapp".into(),
            value: forged.as_bytes().to_vec(),
        });
    }
    laplace_lib::api::http::process_lapp_request(state, "caller", "echo", request).await
}

fn caller_headers(response: &laplace_common_api::http::Response) -> Vec<String> {
    response
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("x-laplace-lapp"))
        .map(|header| String::from_utf8_lossy(&header.value).into_owned())
        .collect()
}

#[tokio::test]
async fn lapp_request_reaches_the_called_back_with_the_caller() {
    let fixture = Fixture::new("lapp-request")
        .lapp("caller", CALLER_MANIFEST, false, Some(CALLER_USER))
        .lapp("echo", MANIFEST, true, Some(CALLED_USER));
    let state = fixture.state();

    let response = lapp_request(&state, "/api/hello", None).await.unwrap();
    assert_eq!(String::from_utf8(response.body.clone()).unwrap(), "Echo :////api/hello");
    assert_eq!(caller_headers(&response), ["caller"]);

    // A header the caller sets itself does not pass.
    let response = lapp_request(&state, "/api/hello", Some("echo")).await.unwrap();
    assert_eq!(caller_headers(&response), ["caller"]);
}

#[tokio::test]
async fn lapp_request_needs_every_agreement() {
    async fn denied(caller_manifest: &str, caller_user: &str, called_user: &str, path: &str) -> bool {
        let fixture = Fixture::new("lapp-request-denied")
            .lapp("caller", caller_manifest, false, Some(caller_user))
            .lapp("echo", MANIFEST, true, Some(called_user));
        let state = fixture.state();
        matches!(
            lapp_request(&state, path, None).await,
            Err(HttpError::Lapp(LappError::LappRequestDenied { .. }))
        )
    }

    let no_manifest_rule =
        "[application]\ntitle = \"Caller\"\n\n[required.permissions]\nfront = [\"lapps_outgoing\"]\n";
    let no_caller_rule = "[allowed.permissions]\nfront = [\"lapps_outgoing\"]\n";
    let no_called_rule = "[allowed.permissions]\nfront = [\"invoke_back\"]\nback = [\"lapps_incoming\"]\n";
    let no_incoming = CALLED_USER.replace("\"lapps_incoming\"", "");

    assert!(!denied(CALLER_MANIFEST, CALLER_USER, CALLED_USER, "/api/hello").await);
    assert!(denied(no_manifest_rule, CALLER_USER, CALLED_USER, "/api/hello").await);
    assert!(denied(CALLER_MANIFEST, no_caller_rule, CALLED_USER, "/api/hello").await);
    assert!(denied(CALLER_MANIFEST, CALLER_USER, no_called_rule, "/api/hello").await);
    assert!(denied(CALLER_MANIFEST, CALLER_USER, &no_incoming, "/api/hello").await);
    assert!(denied(CALLER_MANIFEST, CALLER_USER, CALLED_USER, "/other/hello").await);
}

#[tokio::test]
async fn lapp_request_needs_an_enabled_called_back() {
    let disabled = format!("[application]\nenabled = false\n{CALLED_USER}");
    let fixture = Fixture::new("lapp-request-disabled")
        .lapp("caller", CALLER_MANIFEST, false, Some(CALLER_USER))
        .lapp("echo", MANIFEST, true, Some(&disabled));
    let state = fixture.state();
    assert!(matches!(
        lapp_request(&state, "/api/hello", None).await,
        Err(HttpError::Lapp(LappError::NotEnabled(_)))
    ));

    let fixture = Fixture::new("lapp-request-no-back")
        .lapp("caller", CALLER_MANIFEST, false, Some(CALLER_USER))
        .lapp("echo", MANIFEST, false, Some(CALLED_USER));
    let state = fixture.state();
    assert!(matches!(
        lapp_request(&state, "/api/hello", None).await,
        Err(HttpError::Lapp(LappError::NoBackend(_)))
    ));
}

#[tokio::test]
async fn lapp_request_goes_to_the_target_the_user_has_bound() {
    let bound_user = CALLER_USER.replace("lapp_name = \"echo\"", "lapp_name = \"echo\"\ntarget = \"echo2\"");
    let request = || Request::get("/api/hello").build().unwrap();

    // `echo2` agrees: the request asked for as `echo` reaches it, with the caller named.
    let fixture = Fixture::new("lapp-request-target")
        .lapp("caller", CALLER_MANIFEST, false, Some(&bound_user))
        .lapp("echo", MANIFEST, true, None)
        .lapp("echo2", MANIFEST, true, Some(CALLED_USER));
    let state = fixture.state();
    let response = laplace_lib::api::http::process_lapp_request(&state, "caller", "echo", request())
        .await
        .unwrap();
    assert_eq!(caller_headers(&response), ["caller"]);
    assert!(state.lapps.is_running("echo2"));
    assert!(!state.lapps.is_running("echo"));

    // Only `echo` agrees: the bound lapp decides, so it is denied.
    let fixture = Fixture::new("lapp-request-target-denied")
        .lapp("caller", CALLER_MANIFEST, false, Some(&bound_user))
        .lapp("echo", MANIFEST, true, Some(CALLED_USER))
        .lapp("echo2", MANIFEST, true, None);
    let state = fixture.state();
    match laplace_lib::api::http::process_lapp_request(&state, "caller", "echo", request()).await {
        Err(HttpError::Lapp(LappError::LappRequestDenied { target, reason, .. })) => {
            assert_eq!(target.as_str(), "echo2");
            assert!(reason.contains("bound to 'echo'"), "{reason}");
        },
        other => panic!("not denied: {other:?}"),
    }
}

mod install {
    use laplace_domain::lapp::name::LappName;
    use laplace_lar::Lar;
    use laplace_lib::lapps::install::{InstallAction, recover};
    use laplace_settings::lapp::install::RemovedData;

    use super::*;

    const ECHO_MANIFEST: &str = "[application]\nid = \"org.test.echo\"\ntitle = \"Echo\"\nversion = \"0.1.0\"\n\n[required.permissions]\nfront = [\"invoke_back\"]\n";

    /// An archive of the lapp of `manifest` with the echo backend and a page, signed with `key`.
    fn lar(
        fixture: &Fixture,
        file: &str,
        manifest: &str,
        page: &str,
        key: Option<&ed25519_dalek::SigningKey>,
    ) -> PathBuf {
        lar_with_back(fixture, file, manifest, page, key, "echo")
    }

    /// As [`lar`], with the built backend of the example `back`.
    fn lar_with_back(
        fixture: &Fixture,
        file: &str,
        manifest: &str,
        page: &str,
        key: Option<&ed25519_dalek::SigningKey>,
        back: &str,
    ) -> PathBuf {
        let source = fixture.root.join(format!("source-{file}"));
        fs::create_dir_all(source.join("back")).unwrap();
        fs::create_dir_all(source.join("front")).unwrap();
        fs::write(source.join("back/manifest.toml"), manifest).unwrap();
        let built = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../lapps/back/{back}/back.wasm"));
        fs::copy(built, source.join("back/back.wasm")).unwrap();
        fs::write(source.join("front/index.html"), page).unwrap();

        let mut lar = Lar::from_dirs(&source.join("back"), Some(&source.join("front")), &mut |_| ()).unwrap();
        if let Some(key) = key {
            lar.sign(key);
        }
        let path = fixture.root.join(file);
        lar.write(fs::File::create(&path).unwrap()).unwrap();
        path
    }

    async fn install(fixture: &Fixture, state: &State, path: &PathBuf, action: InstallAction) -> Result<(), LappError> {
        let file_name = path.file_name().unwrap().to_str().unwrap();
        let content = fs::read(path).unwrap();
        let inspection = state.lapps.inspect_lar(&content, file_name)?;
        state
            .lapps
            .install_lar(
                &content,
                file_name,
                &inspection.digest,
                &action,
                false,
                &fixture.front_root(),
            )
            .await
            .map(drop)
    }

    #[tokio::test]
    async fn new_lapp_is_installed_and_answers_without_a_restart() {
        let fixture = Fixture::new("install-new");
        fs::create_dir_all(&fixture.settings().back_root).unwrap();
        let state = fixture.state();
        let path = lar(&fixture, "echo-0.1.0.lar", ECHO_MANIFEST, "one", None);

        let inspection = state
            .lapps
            .inspect_lar(&fs::read(&path).unwrap(), "echo-0.1.0.lar")
            .unwrap();
        assert_eq!(inspection.new_name.unwrap().as_str(), "echo");
        assert_eq!(inspection.id.as_deref(), Some("org.test.echo"));
        assert!(inspection.options.candidates.is_empty() && inspection.publisher_fingerprint.is_none());

        install(&fixture, &state, &path, InstallAction::New("echo".into()))
            .await
            .unwrap();
        assert_eq!(get(&state, "echo").await.unwrap(), "Echo :////api/hello");
        assert_eq!(
            fs::read_to_string(fixture.front_root().join("echo/index.html")).unwrap(),
            "one"
        );
        let record = state
            .lapps
            .get_entry("echo")
            .unwrap()
            .lapp()
            .user_settings_read()
            .install
            .clone()
            .unwrap();
        assert_eq!(
            (record.id.as_deref(), record.version.as_str()),
            (Some("org.test.echo"), "0.1.0")
        );
        assert_eq!(record.digest, inspection.digest);

        // The same archive once more, as another lapp next to the first.
        let again = state
            .lapps
            .inspect_lar(&fs::read(&path).unwrap(), "echo-0.1.0.lar")
            .unwrap();
        assert_eq!(again.new_name.unwrap().as_str(), "echo-1");
        assert_eq!(again.options.candidates.len(), 1);
        install(&fixture, &state, &path, InstallAction::New("echo-1".into()))
            .await
            .unwrap();
        assert!(get(&state, "echo-1").await.is_ok() && get(&state, "echo").await.is_ok());
    }

    #[tokio::test]
    async fn update_keeps_the_decisions_and_the_data_and_starts_the_new_backend() {
        let fixture = Fixture::new("install-update");
        fs::create_dir_all(&fixture.settings().back_root).unwrap();
        let state = fixture.state();
        let first = lar(&fixture, "echo-0.1.0.lar", ECHO_MANIFEST, "one", None);
        install(&fixture, &state, &first, InstallAction::New("echo".into()))
            .await
            .unwrap();

        assert!(get(&state, "echo").await.is_ok());
        state
            .lapps
            .update_lapp(UpdateQuery::new("echo").autoload(true))
            .await
            .unwrap();
        let data = fixture.settings().data_root.join("echo");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("kept.txt"), "data").unwrap();

        let second = lar(
            &fixture,
            "echo-0.2.0.lar",
            &ECHO_MANIFEST.replace("0.1.0", "0.2.0"),
            "two",
            None,
        );
        install(&fixture, &state, &second, InstallAction::Update("echo".into()))
            .await
            .unwrap();

        {
            let lapps = &state.lapps;
            let lapp = lapps.get_entry("echo").unwrap();
            let user = lapp.lapp().user_settings_read();
            assert!(user.autoload());
            assert_eq!(user.install.as_ref().unwrap().version, "0.2.0");
            // The version the lapp last ran with is for `init`, the installation does not touch it.
            assert_eq!(user.state.last_run_version.as_deref(), Some("0.1.0"));
        }
        assert!(!state.lapps.is_running("echo"));
        assert!(get(&state, "echo").await.is_ok());
        assert_eq!(
            fs::read_to_string(fixture.front_root().join("echo/index.html")).unwrap(),
            "two"
        );
        assert_eq!(
            fs::read_to_string(fixture.front_root().join(".echo.prev/index.html")).unwrap(),
            "one"
        );
        assert_eq!(fs::read_to_string(data.join("kept.txt")).unwrap(), "data");
    }

    #[tokio::test]
    async fn update_and_removal_change_nothing_until_the_backend_stops() {
        let fixture = Fixture::new("install-busy");
        fs::create_dir_all(&fixture.settings().back_root).unwrap();

        let probe_name = String::from("probe");
        let state = fixture.state();
        let (settings, front_root) = (fixture.settings().clone(), fixture.front_root());
        let manifest = ECHO_MANIFEST.replace("echo", &probe_name);
        let first = lar_with_back(&fixture, "probe-0.1.0.lar", &manifest, "one", None, &probe_name);
        let second = lar_with_back(
            &fixture,
            "probe-0.2.0.lar",
            &manifest.replace("0.1.0", "0.2.0"),
            "two",
            None,
            &probe_name,
        );
        install(&fixture, &state, &first, InstallAction::New(probe_name.clone()))
            .await
            .unwrap();
        assert_eq!(request(&state, &probe_name, "count").await.unwrap(), "1");

        let page = || fs::read_to_string(front_root.join("probe/index.html")).unwrap();
        let leftovers = || {
            let dirs = [&settings.back_root, &front_root];
            dirs.iter()
                .any(|root| root.join(".probe.tmp").exists() || root.join(".probe.new").exists())
        };
        let is_stopping = |err: &LappError| matches!(err, LappError::Stopping(name) if name.as_str() == "probe");

        let (looping, ()) = tokio::join!(request(&state, &probe_name, "loop"), async {
            pause(50).await;
            // While the update waits for the backend, the lapp takes no requests.
            let (updated, refused) = tokio::join!(
                install(&fixture, &state, &second, InstallAction::Update(probe_name.clone())),
                async {
                    pause(50).await;
                    request(&state, &probe_name, "count").await
                }
            );
            assert!(updated.as_ref().is_err_and(is_stopping), "{updated:?}");
            assert!(is_error(&refused, is_stopping), "{refused:?}");
            assert!(page() == "one" && !leftovers());

            let removed = state.lapps.remove_lapp(&probe_name, true, &front_root).await;
            assert!(removed.as_ref().is_err_and(is_stopping), "{removed:?}");
            assert!(page() == "one" && settings.user_config_path(&probe_name).exists());
            assert!(state.lapps.is_running(&probe_name));

            state.lapps.terminate_lapp(&probe_name).await.unwrap();
            install(&fixture, &state, &second, InstallAction::Update(probe_name.clone()))
                .await
                .unwrap();
        });
        assert!(is_terminated(&looping), "{looping:?}");
        assert_eq!(page(), "two");
        assert_eq!(state.lapps.lapps()[0].manifest_settings.application.version, "0.2.0");
        // The new backend, not the one that was running.
        assert_eq!(request(&state, &probe_name, "count").await.unwrap(), "1");

        let (looping, ()) = tokio::join!(request(&state, &probe_name, "loop"), async {
            pause(50).await;
            let removed = state.lapps.remove_lapp(&probe_name, true, &front_root).await;
            assert!(removed.as_ref().is_err_and(is_stopping), "{removed:?}");

            state.lapps.terminate_lapp(&probe_name).await.unwrap();
            state.lapps.remove_lapp(&probe_name, true, &front_root).await.unwrap();
        });
        assert!(is_terminated(&looping), "{looping:?}");
        assert!(state.lapps.get_entry(&probe_name).is_none());
        assert!(!settings.back_root.join(&probe_name).exists() && !front_root.join(&probe_name).exists());
        assert!(is_error(&request(&state, &probe_name, "ok").await, |err| matches!(
            err,
            LappError::NotFound(_)
        )));
    }

    #[tokio::test]
    async fn what_is_not_allowed_is_refused() {
        let fixture = Fixture::new("install-refused");
        fs::create_dir_all(&fixture.settings().back_root).unwrap();
        let state = fixture.state();
        let key = laplace_lar::generate_key();
        let signed = lar(&fixture, "echo-0.1.0.lar", ECHO_MANIFEST, "one", Some(&key));
        install(&fixture, &state, &signed, InstallAction::New("echo".into()))
            .await
            .unwrap();
        let refused = |result: Result<(), LappError>| matches!(result, Err(LappError::Install(_)));

        // Another publisher, and an unsigned archive, do not update a signed lapp.
        let stranger = laplace_lar::generate_key();
        let foreign = lar(&fixture, "echo-0.2.0.lar", ECHO_MANIFEST, "evil", Some(&stranger));
        assert!(refused(
            install(&fixture, &state, &foreign, InstallAction::Update("echo".into())).await
        ));
        let unsigned = lar(&fixture, "echo-0.3.0.lar", ECHO_MANIFEST, "evil", None);
        assert!(refused(
            install(&fixture, &state, &unsigned, InstallAction::Update("echo".into())).await
        ));
        assert_eq!(
            fs::read_to_string(fixture.front_root().join("echo/index.html")).unwrap(),
            "one"
        );

        // Names: taken, reserved, invalid, not a version of that lapp.
        for name in ["echo", "laplace", "vendor", "Bad Name", ""] {
            assert!(
                refused(install(&fixture, &state, &signed, InstallAction::New(name.into())).await),
                "{name}"
            );
        }
        assert!(refused(
            install(&fixture, &state, &signed, InstallAction::Update("other".into())).await
        ));

        // Not the archive that was inspected.
        let result = state
            .lapps
            .install_lar(
                &fs::read(&signed).unwrap(),
                "echo-0.1.0.lar",
                "00",
                &InstallAction::New("x".into()),
                false,
                &fixture.front_root(),
            )
            .await;
        assert!(matches!(result, Err(LappError::Install(_))));

        // A manifest that does not pass the checks. A signature that does not hold is refused by
        // `Lar::verify`, which the tests of `laplace-lar` cover.
        let bad = lar(&fixture, "bad.lar", "[application]\nid = \"nodots\"\n", "x", None);
        assert!(matches!(
            state.lapps.inspect_lar(&fs::read(&bad).unwrap(), "bad.lar"),
            Err(LappError::Install(_))
        ));
    }

    /// The `echo` lapp installed from an archive, with the settings `user` appended to its decisions.
    async fn installed_echo(test: &str, user: &str) -> (Fixture, State) {
        let fixture = Fixture::new(test);
        fs::create_dir_all(&fixture.settings().back_root).unwrap();
        let state = fixture.state();
        let path = lar(&fixture, "echo-0.1.0.lar", ECHO_MANIFEST, "one", None);
        let echo_name = LappName::new("echo").unwrap();

        install(&fixture, &state, &path, InstallAction::New(echo_name.into()))
            .await
            .unwrap();

        if !user.is_empty() {
            let config = fixture.settings().user_config_path(&echo_name);
            let decisions = fs::read_to_string(&config).unwrap();
            fs::write(
                &config,
                decisions.replacen("[application]", &format!("[application]\n{user}"), 1),
            )
            .unwrap();
            state.lapps.register_anew(echo_name).await.unwrap();
        }
        (fixture, state)
    }

    #[tokio::test]
    async fn removed_lapp_leaves_nothing_but_its_data() {
        let (fixture, state) = installed_echo("remove", "").await;
        let (settings, front_root) = (fixture.settings().clone(), &fixture.front_root());
        let echo_name = String::from("echo");
        assert!(get(&state, &echo_name).await.is_ok());

        state
            .lapps
            .update_lapp(UpdateQuery::new(&echo_name).autoload(true))
            .await
            .unwrap();
        let data = settings.data_root.join(&echo_name);
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("kept.txt"), "data").unwrap();
        // The leftovers of installations go with the lapp.
        for leftover in [".echo.prev", ".echo.new", ".echo.tmp"] {
            fs::create_dir_all(front_root.join(leftover)).unwrap();
            fs::create_dir_all(settings.back_root.join(leftover)).unwrap();
        }

        let info = state.lapps.removal_info(&echo_name, front_root).unwrap();
        assert_eq!(
            (info.title.as_str(), info.id.as_deref()),
            ("Echo", Some("org.test.echo"))
        );
        assert!(info.has_default_data && info.external_data_dir.is_none());

        assert_eq!(
            state.lapps.remove_lapp(&echo_name, false, front_root).await.unwrap(),
            RemovedData::Kept(data.clone())
        );
        assert!(state.lapps.get_entry(&echo_name).is_none());
        assert!(matches!(
            get(&state, &echo_name).await,
            Err(HttpError::Lapp(LappError::NotFound(_)))
        ));
        for root in [settings.back_root.as_path(), front_root] {
            let left: Vec<_> = fs::read_dir(root)
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name())
                .collect();
            assert!(left.is_empty(), "{left:?}");
        }
        assert!(!settings.user_config_path(&echo_name).exists());
        assert_eq!(fs::read_to_string(data.join("kept.txt")).unwrap(), "data");
        // Its scheme stays registered, and serves nothing.
        assert!(state.window_csp(&echo_name).is_none());
        assert!(state.window_csp("laplace").is_some());
        assert!(!state.claim_scheme("laplace"));

        // The next lapp of the name starts anew, without the decisions of the removed one.
        let path = fixture.root.join("echo-0.1.0.lar");
        install(&fixture, &state, &path, InstallAction::New(echo_name.clone()))
            .await
            .unwrap();
        assert!(
            !state
                .lapps
                .get_entry(&echo_name)
                .unwrap()
                .lapp()
                .user_settings_read()
                .autoload()
        );
        assert!(get(&state, &echo_name).await.is_ok());
        assert!(state.window_csp(&echo_name).is_some());

        // Now with the data.
        assert_eq!(
            state.lapps.remove_lapp(&echo_name, true, front_root).await.unwrap(),
            RemovedData::Removed
        );
        assert!(!data.exists());
        assert!(matches!(
            state.lapps.remove_lapp(&echo_name, true, front_root).await,
            Err(LappError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn data_outside_of_the_default_directory_is_never_removed() {
        let fixture_root = env::temp_dir().join(format!("laplace-lapps-{}-remove-outside-data", process::id()));
        fs::remove_dir_all(&fixture_root).ok();
        let outside = fixture_root.join("mine");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("note.md"), "mine").unwrap();
        let echo_name = String::from("echo");

        for data_dir in [outside.to_str().unwrap().to_owned(), "../../mine2".to_owned()] {
            let (fixture, state) = installed_echo("remove-outside", &format!("data_dir = \"{data_dir}\"\n")).await;
            let front_root = fixture.front_root();
            let relative = fixture.root.join("mine2");

            fs::create_dir_all(&relative).unwrap();
            fs::write(relative.join("note.md"), "mine").unwrap();

            let external = if data_dir.starts_with("..") {
                relative
            } else {
                outside.clone()
            };

            // An empty default directory is not data.
            fs::create_dir_all(fixture.settings().data_root.join(&echo_name)).unwrap();

            let info = state.lapps.removal_info(&echo_name, &front_root).unwrap();
            let external = fs::canonicalize(external).unwrap();
            assert_eq!(
                info.external_data_dir.as_deref(),
                Some(external.as_path()),
                "{data_dir}"
            );
            assert!(info.has_external_data && !info.has_default_data);

            assert_eq!(
                state.lapps.remove_lapp(&echo_name, true, &front_root).await.unwrap(),
                RemovedData::None
            );
            assert_eq!(fs::read_to_string(external.join("note.md")).unwrap(), "mine");
            assert!(!fixture.settings().data_root.join(&echo_name).exists());
        }
        fs::remove_dir_all(fixture_root).ok();
    }

    /// `..` is resolved as the system does it — through the symlink — not by the text of the path.
    #[cfg(unix)]
    #[tokio::test]
    async fn data_directory_is_told_by_where_it_leads() {
        let (fixture, state) = installed_echo("remove-symlink-data", "data_dir = \"../../mine\"\n").await;
        let front = fixture.front_root();
        let data_root = &fixture.settings().data_root;
        let echo_name = LappName::new("echo").unwrap();

        // `data/echo` is a link to `real/deep/echo`, so `data/echo/../../mine` is `real/mine`, while
        // the text of the path says `mine` next to `data`.
        let target = fixture.root.join("real/deep/echo");
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(data_root).unwrap();
        std::os::unix::fs::symlink(&target, data_root.join(echo_name.as_str())).unwrap();
        let real = fixture.root.join("real/mine");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("note.md"), "mine").unwrap();

        let info = state.lapps.removal_info(&echo_name, &front).unwrap();
        assert_eq!(info.external_data_dir, Some(fs::canonicalize(&real).unwrap()));
        assert!(info.has_external_data && !info.has_default_data);

        // A data directory within the linked default one is still within it.
        let config = fixture.settings().user_config_path(&echo_name);
        let decisions = fs::read_to_string(&config).unwrap();
        fs::write(&config, decisions.replace("../../mine", "notes")).unwrap();
        state.lapps.register_anew(echo_name).await.unwrap();
        fs::create_dir_all(target.join("notes")).unwrap();
        let info = state.lapps.removal_info(&echo_name, &front).unwrap();
        assert!(info.external_data_dir.is_none() && info.has_default_data);

        // The link goes with the lapp, what it leads to stays.
        assert_eq!(
            state.lapps.remove_lapp(&echo_name, true, &front).await.unwrap(),
            RemovedData::Removed
        );
        assert!(!data_root.join(echo_name.as_str()).exists() && target.join("notes").exists());
        assert_eq!(fs::read_to_string(real.join("note.md")).unwrap(), "mine");
    }

    #[tokio::test]
    async fn data_directory_within_the_default_one_goes_with_it() {
        let (fixture, state) = installed_echo("remove-inner-data", "data_dir = \"notes\"\n").await;
        let front = fixture.front_root();
        let echo_name = String::from("echo");
        let data = fixture.settings().data_root.join(&echo_name);

        // No directory at all, then one with the inner directory of the lapp.
        let info = state.lapps.removal_info(&echo_name, &front).unwrap();
        assert!(!info.has_default_data && info.external_data_dir.is_none());
        fs::create_dir_all(data.join("notes")).unwrap();
        fs::write(data.join("notes/a.md"), "a").unwrap();
        let info = state.lapps.removal_info(&echo_name, &front).unwrap();
        assert!(info.has_default_data && info.external_data_dir.is_none());

        assert_eq!(
            state.lapps.remove_lapp(&echo_name, true, &front).await.unwrap(),
            RemovedData::Removed
        );
        assert!(!data.exists());
    }

    #[tokio::test]
    async fn what_cannot_be_removed_and_what_is_left_of_a_failed_removal() {
        let (fixture, state) = installed_echo("remove-refused", "").await;
        let front = fixture.front_root();

        for name in [
            "laplace".to_owned(),
            "vendor".to_owned(),
            "../echo".to_owned(),
            "".to_owned(),
            "missing".to_owned(),
        ] {
            assert!(state.lapps.remove_lapp(&name, true, &front).await.is_err(), "{name}");
            assert!(state.lapps.removal_info(&name, &front).is_err(), "{name}");
        }
        let echo_name = LappName::new("echo").unwrap();
        assert!(get(&state, &echo_name).await.is_ok());

        // Out of the registry, but with files left: removed by the name all the same.
        state.lapps.unregister(echo_name).await;
        let info = state.lapps.removal_info(&echo_name, &front).unwrap();
        assert_eq!((info.title.as_str(), info.id), (echo_name.as_str(), None));
        assert_eq!(
            state.lapps.remove_lapp(&echo_name, false, &front).await.unwrap(),
            RemovedData::None
        );
        assert!(
            !fixture.settings().back_root.join(echo_name.as_str()).exists() && !front.join(echo_name.as_str()).exists()
        );
        assert!(!fixture.settings().user_config_path(&echo_name).exists());
    }

    #[tokio::test]
    async fn window_data_of_the_lapps_that_are_gone_is_a_leftover() {
        let (fixture, state) = installed_echo("webdata", "").await;
        let front = fixture.front_root();
        let launcher_config = fixture.settings().user_config_path("laplace");
        fs::write(
            &launcher_config,
            format!("lang = \"ru\"\n{}", fs::read_to_string(&launcher_config).unwrap()),
        )
        .unwrap();
        let echo_name = String::from("echo");

        // A lapp of the registry is remembered, and is no leftover.
        assert!(fs::read_to_string(&launcher_config).unwrap().contains(&echo_name));
        assert!(state.lapps.web_data_leftovers().is_empty());
        state.lapps.forget_web_data(&echo_name);
        assert!(fs::read_to_string(&launcher_config).unwrap().contains(&echo_name));

        // Removed in the launcher: a leftover until it is cleaned, offered by the next inspection.
        state.lapps.remove_lapp(&echo_name, false, &front).await.unwrap();
        assert_eq!(state.lapps.web_data_leftovers(), [echo_name.as_str()]);
        let path = fixture.root.join("echo-0.1.0.lar");
        let inspection = state
            .lapps
            .inspect_lar(&fs::read(&path).unwrap(), "echo-0.1.0.lar")
            .unwrap();
        assert_eq!(inspection.web_data_leftovers, [echo_name.as_str()]);

        // Installed again under the name without the cleaning: no leftover while it is there.
        install(&fixture, &state, &path, InstallAction::New(echo_name.clone()))
            .await
            .unwrap();
        assert!(state.lapps.web_data_leftovers().is_empty());

        // Removed by hand while the platform is closed: found at the next start.
        drop(state);
        fs::remove_dir_all(fixture.settings().back_root.join(&echo_name)).unwrap();
        let state = fixture.state();
        assert_eq!(state.lapps.web_data_leftovers(), [echo_name.as_str()]);
        // Its scheme is registered at startup, for the cleaning.
        assert!(!state.claim_scheme(&echo_name));

        state.lapps.forget_web_data(&echo_name);
        assert!(state.lapps.web_data_leftovers().is_empty());
        let config = fs::read_to_string(&launcher_config).unwrap();
        assert!(
            config.contains("lang = \"ru\"") && !config.contains(&echo_name),
            "{config}"
        );
    }

    #[tokio::test]
    async fn origin_of_a_lapp_that_is_gone_serves_the_cleaning_page_only() {
        use tauri::http::{Request, StatusCode};

        let (fixture, state) = installed_echo("webdata-page", "").await;
        let echo_name = String::from("echo");
        let get = |state: &State, window: &str, path: &str| {
            let request = Request::get(format!("lapp-echo://localhost{path}"))
                .body(Vec::new())
                .unwrap();
            state.asset_response(&echo_name, window, &request)
        };

        // While the lapp is there, its window gets its frontend, and a cleaning window nothing.
        assert_eq!(get(&state, &echo_name, "/index.html").body(), b"one");
        assert_eq!(get(&state, "clean:echo", "/index.html").status(), StatusCode::FORBIDDEN);

        state
            .lapps
            .remove_lapp(&echo_name, false, &fixture.front_root())
            .await
            .unwrap();
        let page = get(&state, "clean:echo", "/index.html");
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(page.headers()["Clear-Site-Data"], "\"cache\", \"storage\"");
        assert!(page.headers().contains_key("Content-Security-Policy"));
        assert!(String::from_utf8_lossy(page.body()).contains("\"/.laplace/clean.js\""));
        assert!(
            String::from_utf8_lossy(get(&state, "clean:echo", "/.laplace/clean.js").body())
                .contains("web_data_cleaned")
        );
        assert_eq!(get(&state, "clean:echo", "/other.js").status(), StatusCode::NOT_FOUND);

        // Neither the window of the lapp that is gone, nor the cleaning window of another name.
        for window in [&echo_name, "clean:other", "laplace"] {
            assert_eq!(
                get(&state, window, "/index.html").status(),
                StatusCode::FORBIDDEN,
                "{window}"
            );
        }
    }

    /// The response of the scheme of `lapp` to its window asking for its start page: the page, and
    /// whether it tells the window to clear the data of its origin.
    fn start_page(state: &State, lapp: &str) -> (String, bool) {
        let request = tauri::http::Request::get(format!("lapp-{lapp}://localhost/index.html"))
            .body(Vec::new())
            .unwrap();
        let response = state.asset_response(lapp, lapp, &request);
        let body = String::from_utf8_lossy(response.body()).into_owned();
        // The cleaning page takes the place of the start page: its script cleans and goes on to it.
        let clears = body.contains("/.laplace/clean.js?then=start");
        assert_eq!(clears, response.headers().contains_key("clear-site-data"));
        (if clears { String::new() } else { body }, clears)
    }

    #[tokio::test]
    async fn first_page_clears_the_origin_as_the_decisions_say() {
        const CLEAN: &str = "[application]\nenabled = true\nclean_web_data = true\n";
        const KEEP: &str = "[application]\nenabled = true\n";

        // Put in place without decisions, with decisions that say to clean, with ones that do not.
        let fixture = Fixture::new("first-page")
            .lapp("copied", MANIFEST, false, None)
            .lapp("clean", MANIFEST, false, Some(CLEAN))
            .lapp("keep", MANIFEST, false, Some(KEEP));
        for name in ["copied", "clean", "keep"] {
            let front = fixture.front_root().join(name);
            fs::create_dir_all(&front).unwrap();
            fs::write(front.join("index.html"), name).unwrap();
            fs::write(front.join("main.js"), "js").unwrap();
        }
        let state = fixture.state();

        for (name, clears) in [("copied", true), ("clean", true), ("keep", false)] {
            // Another file of the lapp does not use the decision up.
            let script = tauri::http::Request::get(format!("lapp-{name}://localhost/main.js"))
                .body(Vec::new())
                .unwrap();
            assert_eq!(state.asset_response(name, name, &script).body(), b"js");
            // The cleaning script is there for the window of the lapp, and for no other window.
            let clean_script = tauri::http::Request::get(format!("lapp-{name}://localhost/.laplace/clean.js"))
                .body(Vec::new())
                .unwrap();
            let served = state.asset_response(name, name, &clean_script);
            assert!(String::from_utf8_lossy(served.body()).contains("web_data_cleaned"));
            assert!(!state.asset_response(name, "other", &clean_script).status().is_success());

            let first = if clears { String::new() } else { name.to_owned() };
            assert_eq!(start_page(&state, name), (first, clears), "{name}");
            // Once: the decision is unset and saved.
            assert_eq!(start_page(&state, name), (name.to_owned(), false), "{name}");
            let decisions = fs::read_to_string(fixture.settings().user_config_path(name)).unwrap_or_default();
            assert!(!decisions.contains("clean_web_data"), "{name}: {decisions}");
        }
        // Set in the settings of the lapp: the next start cleans, once, and an open settings row
        // would show it unset after.
        let (_, applied) = state
            .lapps
            .update_lapp(UpdateQuery::new("keep").clean_web_data(true))
            .await
            .unwrap();
        assert_eq!(applied.clean_web_data, Some(true));
        let decisions = fs::read_to_string(fixture.settings().user_config_path("keep")).unwrap();
        assert!(decisions.contains("clean_web_data = true"), "{decisions}");
        assert_eq!(start_page(&state, "keep"), (String::new(), true));
        assert_eq!(start_page(&state, "keep"), ("keep".to_owned(), false));

        // The decisions of the copied lapp are there now, so the next start does not clean again.
        assert!(fixture.settings().user_config_path("copied").exists());
        drop(state);
        assert_eq!(start_page(&fixture.state(), "copied"), ("copied".to_owned(), false));
    }

    #[tokio::test]
    async fn installed_lapp_clears_the_origin_only_if_the_user_has_said_so() {
        for (clean, test) in [(true, "install-clean"), (false, "install-keep")] {
            let fixture = Fixture::new(test);
            fs::create_dir_all(&fixture.settings().back_root).unwrap();
            let state = fixture.state();
            let path = lar(&fixture, "echo-0.1.0.lar", ECHO_MANIFEST, "one", None);
            let content = fs::read(&path).unwrap();
            let inspection = state.lapps.inspect_lar(&content, "echo-0.1.0.lar").unwrap();
            let install = async |action: InstallAction, clean: bool| {
                state
                    .lapps
                    .install_lar(
                        &content,
                        "echo-0.1.0.lar",
                        &inspection.digest,
                        &action,
                        clean,
                        &fixture.front_root(),
                    )
                    .await
                    .unwrap()
            };

            install(InstallAction::New("echo".into()), clean).await;
            let decisions = fs::read_to_string(fixture.settings().user_config_path("echo")).unwrap();
            assert_eq!(decisions.contains("clean_web_data = true"), clean, "{decisions}");
            let first = if clean { String::new() } else { "one".to_owned() };
            assert_eq!(start_page(&state, "echo"), (first, clean));
            assert_eq!(start_page(&state, "echo"), ("one".to_owned(), false));

            // An update keeps the data of the window, whatever is asked.
            install(InstallAction::Update("echo".into()), true).await;
            assert_eq!(start_page(&state, "echo"), ("one".to_owned(), false));
        }
    }

    #[tokio::test]
    async fn installed_lapps_are_told_from_the_deployed_ones() {
        use laplace_lib::lapps::install::installed_lapp_dirs;

        let fixture = Fixture::new("install-dirs");
        let (config, back, front) = (
            fixture.root.join("config"),
            fixture.root.join("back"),
            fixture.front_root(),
        );
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("mine.toml"),
            "[application]\nenabled = true\n\n[install]\nversion = \"1\"\n",
        )
        .unwrap();
        fs::write(config.join("packaged.toml"), "[application]\nenabled = true\n").unwrap();
        fs::write(config.join("broken.toml"), "not toml =").unwrap();

        assert_eq!(installed_lapp_dirs(&config, &back, &front), [
            back.join("mine"),
            front.join("mine")
        ]);
        assert!(installed_lapp_dirs(&fixture.root.join("none"), &back, &front).is_empty());
    }

    #[tokio::test]
    async fn failed_replacement_is_finished_or_undone_at_startup() {
        let fixture = Fixture::new("install-recover");
        let (back, front) = (fixture.settings().back_root.clone(), fixture.front_root());
        let write = |root: &PathBuf, dir: &str, content: &str| {
            fs::create_dir_all(root.join(dir)).unwrap();
            fs::write(root.join(dir).join("f"), content).unwrap();
        };
        let read = |root: &PathBuf, dir: &str| fs::read_to_string(root.join(dir).join("f")).ok();

        // Still unpacking: nothing was switched, the leftovers go.
        write(&back, "a", "old");
        write(&front, "a", "old");
        write(&back, ".a.new", "new");
        write(&front, ".a.tmp", "part");
        // Unpacked, switched in one root only: the other one follows.
        write(&back, "b", "new");
        write(&back, ".b.prev", "old");
        write(&front, "b", "old");
        write(&front, ".b.new", "new");

        recover(&[&back, &front]);

        assert_eq!(
            (read(&back, "a"), read(&front, "a")),
            (Some("old".into()), Some("old".into()))
        );
        assert!(!back.join(".a.new").exists() && !front.join(".a.tmp").exists());
        assert_eq!(
            (read(&back, "b"), read(&front, "b")),
            (Some("new".into()), Some("new".into()))
        );
        assert_eq!(read(&front, ".b.prev"), Some("old".into()));
        assert!(!front.join(".b.new").exists());
    }
}

/// Not tests but measurements, for the release build: `cargo make measure`.
mod measure {
    use super::*;

    #[tokio::test]
    #[ignore]
    async fn measure_simple_request() {
        const REQUESTS: u32 = 20_000;

        let fixture = Fixture::new("measure-request").lapp("echo", MANIFEST, true, None);
        let state = fixture.state();
        assert!(get(&state, "echo").await.is_ok());

        let started = Instant::now();
        for _ in 0..REQUESTS {
            get(&state, "echo").await.unwrap();
        }
        println!("simple request: {:?}", started.elapsed() / REQUESTS);
    }

    #[tokio::test]
    #[ignore]
    async fn measure_compute() {
        const STEPS: u64 = 3_000_000_000;

        for _ in 0..2 {
            let fixture = Fixture::new("measure-compute").lapp_with_back("probe", MANIFEST, Some("probe"), None);
            let state = fixture.state();
            assert!(request(&state, "probe", "ok").await.is_ok());

            let started = Instant::now();
            request(&state, "probe", &format!("compute?n={STEPS}")).await.unwrap();
            println!("{STEPS} steps in {:?}", started.elapsed());
        }
    }

    /// The memory of the process, in megabytes: what it has now and the most it has had since
    /// [`reset_peak`]. Linux only; zeros elsewhere.
    fn memory_mb() -> (u64, u64) {
        let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
        let field = |name: &str| {
            status
                .lines()
                .find_map(|line| {
                    line.strip_prefix(name)?
                        .trim()
                        .strip_suffix("kB")?
                        .trim()
                        .parse::<u64>()
                        .ok()
                })
                .unwrap_or(0)
                / 1024
        };
        (field("VmRSS:"), field("VmHWM:"))
    }

    fn reset_peak() {
        fs::write("/proc/self/clear_refs", "5").ok();
    }

    /// Runs `step` and tells what it has taken: the time, and the memory over what the process had
    /// before it.
    fn measured<T>(what: &str, step: impl FnOnce() -> T) -> T {
        reset_peak();
        let (before, _) = memory_mb();
        let started = Instant::now();
        let result = step();
        let elapsed = started.elapsed();
        let (_, peak) = memory_mb();
        println!(
            "    {what:<44} {elapsed:>10.1?}  +{} MB at the peak",
            peak.saturating_sub(before)
        );
        result
    }

    fn bytes(len: usize) -> Vec<u8> {
        (0..len).map(|index| (index % 251) as u8).collect()
    }

    /// What a body of 1 to 100 MB costs the host between the window and the backend: as JSON, the
    /// way a command argument goes — Tauri reads the message into a `serde_json::Value` first —,
    /// as a frame of bytes and as a frame in base64, and through the backend itself.
    #[tokio::test]
    #[ignore]
    async fn measure_bodies() {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD;
        use laplace_common_api::frame;
        use laplace_common_api::http::{Response, Version};
        use serde::Deserialize as _;

        const MB: usize = 1 << 20;

        // A request without a body, which most are: one format for all must not cost them.
        {
            const REQUESTS: u32 = 200_000;

            let request = Request::get("/api/list").build().unwrap();
            let response = Response {
                status: StatusCode::OK,
                version: Version::HTTP_11,
                headers: Vec::new(),
                body: b"[]".to_vec(),
            };
            let message = serde_json::to_vec(&serde_json::json!({ "request": &request })).unwrap();
            let sent = frame::encode_request(&request).unwrap();

            println!("\nno body, {REQUESTS} requests and responses");
            let started = Instant::now();
            for _ in 0..REQUESTS {
                let value: serde_json::Value = serde_json::from_slice(&message).unwrap();
                std::hint::black_box(Request::deserialize(&value["request"]).unwrap());
                std::hint::black_box(serde_json::to_string(&response).unwrap());
            }
            println!("  JSON, a command argument: {:?} each", started.elapsed() / REQUESTS);
            let started = Instant::now();
            for _ in 0..REQUESTS {
                std::hint::black_box(frame::decode_request(sent.clone()).unwrap());
                std::hint::black_box(frame::encode_response(&response).unwrap());
            }
            println!("  frame of bytes:           {:?} each", started.elapsed() / REQUESTS);
        }

        for size in [1, 10, 32, 100] {
            println!("\nbody of {size} MB");
            let request = Request::builder()
                .method("POST")
                .uri("/api/echo")
                .body(bytes(size * MB))
                .build()
                .unwrap();
            let response = Response {
                status: StatusCode::OK,
                version: Version::HTTP_11,
                headers: Vec::new(),
                body: bytes(size * MB),
            };

            println!("  JSON, a command argument:");
            let message = serde_json::to_vec(&serde_json::json!({ "request": &request })).unwrap();
            println!("    the message is {} MB", message.len() / MB);
            let read = measured("request: message -> Value -> Request", || {
                let value: serde_json::Value = serde_json::from_slice(&message).unwrap();
                Request::deserialize(&value["request"]).unwrap()
            });
            assert_eq!(read.body.len(), size * MB);
            drop((read, message));
            let written = measured("response: Response -> JSON", || {
                serde_json::to_string(&response).unwrap()
            });
            println!("    the answer is {} MB", written.len() / MB);
            drop(written);

            println!("  frame of bytes:");
            let sent = frame::encode_request(&request).unwrap();
            let read = measured("request: copy of the body -> Request", || {
                frame::decode_request(sent.clone()).unwrap()
            });
            assert_eq!(read.body, request.body);
            drop(read);
            let written = measured("response: Response -> frame", || {
                frame::encode_response(&response).unwrap()
            });
            drop(written);

            println!("  frame in base64, where the IPC is JSON:");
            let message = serde_json::to_vec(&serde_json::json!({ "base64": STANDARD.encode(&sent) })).unwrap();
            println!("    the message is {} MB", message.len() / MB);
            let read = measured("request: message -> Value -> Request", || {
                let value: serde_json::Value = serde_json::from_slice(&message).unwrap();
                let frame = STANDARD.decode(value["base64"].as_str().unwrap()).unwrap();
                frame::decode_request(frame).unwrap()
            });
            assert_eq!(read.body, request.body);
            drop((read, message, sent));
            let written = measured("response: Response -> frame -> JSON", || {
                let frame = frame::encode_response(&response).unwrap();
                serde_json::json!({ "base64": STANDARD.encode(frame) }).to_string()
            });
            drop((written, response));

            // The backend: with the memory an instance has by default, and with four times that.
            for memory_limit_mb in [LappsSettings::default().memory_limit_mb, 1024] {
                println!("  backend, {memory_limit_mb} MB of memory:");
                let fixture = Fixture::new("measure-bodies")
                    .with(|settings| {
                        settings.memory_limit_mb = memory_limit_mb;
                        settings.max_body_mb = 128;
                    })
                    .lapp_with_back("probe", MANIFEST, Some("probe"), None);
                let state = fixture.state();
                assert!(self::request(&state, "probe", "ok").await.is_ok());

                for (what, path, body) in [
                    ("request body only (/size)", "size".to_owned(), request.body.clone()),
                    (
                        "response body only (/bytes)",
                        format!("bytes?n={}", size * MB),
                        Vec::new(),
                    ),
                    ("both (/echo)", "echo".to_owned(), request.body.clone()),
                ] {
                    let request = Request::builder()
                        .method("POST")
                        .uri(format!("/api/{path}"))
                        .body(body)
                        .build()
                        .unwrap();

                    reset_peak();
                    let (before, _) = memory_mb();
                    let started = Instant::now();
                    let answer = process_http(&state, "probe", request).await;
                    let elapsed = started.elapsed();
                    let (_, peak) = memory_mb();
                    let answer = match answer {
                        Ok(response) => format!("{} bytes", response.body.len()),
                        Err(err) => format!("FAILED: {err}"),
                    };
                    println!(
                        "    {what:<44} {elapsed:>10.1?}  +{} MB at the peak  {answer}",
                        peak.saturating_sub(before)
                    );
                }
            }
        }
    }
}

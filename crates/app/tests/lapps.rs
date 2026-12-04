use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

use laplace_app_lib::api::http::{HttpError, process_http};
use laplace_app_lib::{LappError, LappsManager, State};
use laplace_common_api::http::{Request, StatusCode};
use laplace_settings::laplace::LappsSettings;
use laplace_settings::lapp::access::{FrontPermission, Permission};
use laplace_settings::lapp::update::UpdateQuery;
use laplace_settings::lapp::{LappSide, LappUserSettings, MAIN_NAME, VENDOR_NAME};

const MANIFEST: &str = r#"
[application]
title = "Test"

[required.permissions]
front = ["invoke_back"]
"#;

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
            call_timeout_ms: 500,
            memory_limit_mb: 64,
            ..Default::default()
        };

        Self { root, settings }
    }

    fn settings(&self) -> &LappsSettings {
        &self.settings
    }

    fn lapp(self, name: &str, manifest: &str, back: bool, user_config: Option<&str>) -> Self {
        self.lapp_with_back(name, manifest, back.then_some("echo"), user_config)
    }

    /// A lapp whose backend is the built component of the example `back`.
    fn lapp_with_back(self, name: &str, manifest: &str, back: Option<&str>, user_config: Option<&str>) -> Self {
        let settings = self.settings();
        let lapp_back_dir = settings.back_root.join(name);

        fs::create_dir_all(&lapp_back_dir).unwrap();
        fs::write(lapp_back_dir.join("manifest.toml"), manifest).unwrap();

        if let Some(back) = back {
            let built =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../lapps/back/{back}/{back}-back.wasm"));
            fs::copy(&built, lapp_back_dir.join(format!("{name}-back.wasm")))
                .unwrap_or_else(|err| panic!("'{back}' is not built, run `cargo make test`: {err}"));
        }

        if let Some(user_config) = user_config {
            fs::create_dir_all(&settings.config_root).unwrap();
            fs::write(settings.user_config_path(name), user_config).unwrap();
        }

        self
    }

    fn state(&self) -> State {
        State {
            lang: laplace_app_lib::lang::Lang::new("en".into(), None),
            lapps: LappsManager::load(self.settings()),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).ok();
    }
}

fn get(state: &State, lapp_name: &str) -> Result<String, HttpError> {
    let request = Request::get("/api/hello").build().unwrap();
    let response = process_http(state, lapp_name, request)?;

    assert_eq!(response.status, StatusCode::OK);

    Ok(String::from_utf8(response.body).unwrap())
}

#[test]
fn echo_responds_to_get() {
    let fixture = Fixture::new("echo").lapp("echo", MANIFEST, true, None);
    let state = fixture.state();

    assert_eq!(get(&state, "echo").unwrap(), "Echo :////api/hello");
}

#[test]
fn request_to_missing_lapp_fails() {
    let fixture = Fixture::new("missing");
    let state = fixture.state();

    assert!(matches!(
        get(&state, "missing"),
        Err(HttpError::Lapp(LappError::NotFound(name))) if name == "missing"
    ));
}

#[test]
fn lapp_without_user_settings_has_the_initial_ones() {
    let fixture = Fixture::new("initial").lapp("fresh", MANIFEST, true, None);
    let state = fixture.state();

    let user = state.lapps.lapp("fresh").unwrap().user_settings_read();
    assert!(user.enabled());
    assert!(!user.autoload());
    assert!(!state.lapps.is_running("fresh"));
    assert!(get(&state, "fresh").is_ok());
    assert!(!fixture.settings().user_config_path("fresh").exists());
}

#[test]
fn disabled_lapp_fails() {
    let fixture = Fixture::new("disabled").lapp("off", MANIFEST, true, Some("[application]\nenabled = false\n"));
    let state = fixture.state();

    assert!(matches!(
        get(&state, "off"),
        Err(HttpError::Lapp(LappError::NotEnabled(name))) if name == "off"
    ));
    assert!(!state.lapps.is_running("off"));
}

#[test]
fn autoload_starts_at_load_and_the_rest_on_first_request() {
    let user_config = |autoload| {
        format!("[application]\nautoload = {autoload}\n\n[allowed.permissions]\nfront = [\"invoke_back\"]\n")
    };
    let fixture = Fixture::new("autoload")
        .lapp("eager", MANIFEST, true, Some(&user_config(true)))
        .lapp("lazy", MANIFEST, true, Some(&user_config(false)));
    let state = fixture.state();

    assert!(state.lapps.is_running("eager"));
    assert!(!state.lapps.is_running("lazy"));

    assert!(get(&state, "lazy").is_ok());
    assert!(state.lapps.is_running("lazy"));
}

#[test]
fn lapp_without_back_fails() {
    let fixture = Fixture::new("no-back").lapp("front-only", MANIFEST, false, None);
    let state = fixture.state();

    assert!(matches!(
        get(&state, "front-only"),
        Err(HttpError::Lapp(LappError::NoBackend(name))) if name == "front-only"
    ));
}

#[test]
fn launcher_is_not_a_registered_lapp() {
    let fixture = Fixture::new("launcher").lapp(MAIN_NAME, MANIFEST, true, None);
    let state = fixture.state();

    assert!(state.lapps.lapp(MAIN_NAME).is_none());
    assert!(matches!(
        get(&state, MAIN_NAME),
        Err(HttpError::Lapp(LappError::NotFound(name))) if name == MAIN_NAME
    ));
}

#[test]
fn lapp_without_invoke_back_is_denied() {
    let fixture = Fixture::new("denied")
        .lapp("revoked", MANIFEST, true, Some("[allowed.permissions]\nfront = []\n"))
        .lapp("unrequired", "[application]\ntitle = \"Test\"\n", true, None);
    let state = fixture.state();

    for lapp_name in ["revoked", "unrequired"] {
        let err = get(&state, lapp_name).unwrap_err();
        assert!(matches!(
            &err,
            HttpError::Lapp(LappError::PermissionDenied { name, permission: Permission::Front(FrontPermission::InvokeBack) })
                if name == lapp_name
        ));
        assert_eq!(
            err.to_string(),
            format!("Lapp '{lapp_name}' is denied the permission 'invoke_back'")
        );
        assert!(!state.lapps.is_running(lapp_name));
    }
}

#[test]
fn lapp_with_unreadable_settings_is_skipped() {
    let fixture = Fixture::new("unreadable")
        .lapp("bad-manifest", "[application\n", true, None)
        .lapp("bad-user-config", MANIFEST, true, Some("enabled = "))
        .lapp("good", MANIFEST, true, None);
    let state = fixture.state();

    assert!(state.lapps.lapp("bad-manifest").is_none());
    assert!(state.lapps.lapp("bad-user-config").is_none());
    assert!(get(&state, "good").is_ok());
}

#[test]
fn get_lapps_lists_registered_lapps_by_name() {
    let fixture = Fixture::new("get-lapps")
        .lapp("second", MANIFEST, true, Some("[application]\nautoload = true\n"))
        .lapp("first", MANIFEST, true, None);
    let state = fixture.state();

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

#[test]
fn disabling_stops_the_lapp() {
    let fixture = Fixture::new("disable").lapp("echo", MANIFEST, true, None);

    let state = fixture.state();
    let manifest_path = fixture.settings().manifest_path("echo");
    let config_path = fixture.settings().user_config_path("echo");

    assert!(get(&state, "echo").is_ok());
    assert!(state.lapps.is_running("echo"));

    let query = UpdateQuery::new("echo").enabled(false);
    assert_eq!(state.lapps.update_lapp(query.clone()).unwrap().1, query);

    assert!(!state.lapps.is_running("echo"));
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), MANIFEST);
    let manifest = state.lapps.lapps().remove(0).manifest_settings;
    assert!(!LappUserSettings::load(&config_path, &manifest).unwrap().enabled());
    assert!(matches!(
        get(&state, "echo"),
        Err(HttpError::Lapp(LappError::NotEnabled(_)))
    ));
}

#[test]
fn revoking_invoke_back_stops_the_lapp() {
    let fixture = Fixture::new("revoke").lapp("echo", MANIFEST, true, None);
    let state = fixture.state();

    assert!(get(&state, "echo").is_ok());

    let query = UpdateQuery::new("echo").deny_permission(FrontPermission::InvokeBack);
    assert_eq!(state.lapps.update_lapp(query.clone()).unwrap().1, query);

    assert!(!state.lapps.is_running("echo"));
    assert!(matches!(
        get(&state, "echo"),
        Err(HttpError::Lapp(LappError::PermissionDenied { .. }))
    ));
}

#[test]
fn update_without_changes_keeps_everything() {
    let fixture = Fixture::new("no-op").lapp("echo", MANIFEST, true, None);
    let state = fixture.state();

    assert!(get(&state, "echo").is_ok());

    let (_info, updated) = state
        .lapps
        .update_lapp(
            UpdateQuery::new("echo")
                .enabled(true)
                .allow_permission(FrontPermission::InvokeBack),
        )
        .unwrap();
    assert!(!updated.is_applied());
    assert!(state.lapps.is_running("echo"));
    assert!(!fixture.settings().user_config_path("echo").exists());

    assert!(matches!(
        state.lapps.update_lapp(UpdateQuery::new("missing").enabled(false)),
        Err(LappError::NotFound(_))
    ));
}

#[test]
fn window_title_falls_back_to_the_manifest_and_the_name() {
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

    let title = |name| state.lapps.check_open(name).unwrap().title(name);
    assert_eq!(title("renamed"), "Mine");
    assert_eq!(title("untitled-user"), "Test");
    assert_eq!(title("untitled"), "untitled");
}

#[test]
fn vendor_is_not_a_registered_lapp() {
    let fixture = Fixture::new("vendor").lapp(VENDOR_NAME, MANIFEST, true, None);
    let state = fixture.state();

    assert!(state.lapps.lapp(VENDOR_NAME).is_none());
}

#[test]
fn restarted_backend_is_not_compiled_again() {
    let fixture = Fixture::new("compiled-once").lapp("echo", MANIFEST, true, None);
    let state = fixture.state();

    assert!(get(&state, "echo").is_ok());

    // Without the component file only the compiled backend can answer.
    fs::remove_file(fixture.settings().back_root.join("echo/echo-back.wasm")).unwrap();
    for enabled in [false, true] {
        state
            .lapps
            .update_lapp(UpdateQuery::new("echo").enabled(enabled))
            .unwrap();
    }
    assert!(!state.lapps.is_running("echo"));

    assert_eq!(get(&state, "echo").unwrap(), "Echo :////api/hello");
    assert!(state.lapps.is_running("echo"));
}

fn request(state: &State, lapp_name: &str, path: &str) -> Result<String, HttpError> {
    let request = Request::get(format!("/api/{path}")).build().unwrap();
    let response = process_http(state, lapp_name, request)?;
    Ok(String::from_utf8(response.body).unwrap())
}

#[test]
fn endless_call_is_interrupted_and_the_lapp_recovers() {
    let fixture = Fixture::new("deadline")
        .lapp_with_back("probe", MANIFEST, Some("probe"), None)
        .lapp("echo", MANIFEST, true, None);
    let state = Arc::new(fixture.state());

    // Compiled beforehand, so that only the call itself is timed.
    assert_eq!(request(&state, "probe", "ok").unwrap(), "ok");

    let looping = {
        let state = state.clone();
        thread::spawn(move || {
            let started = Instant::now();
            (request(&state, "probe", "loop"), started.elapsed())
        })
    };

    // Another lapp is not held up by the endless call.
    assert_eq!(get(&state, "echo").unwrap(), "Echo :////api/hello");

    let (result, elapsed) = looping.join().unwrap();
    assert!(
        matches!(result, Err(HttpError::Lapp(LappError::Timeout { ref name, timeout_ms: 500 })) if name == "probe"),
        "{result:?}"
    );
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    assert!(!state.lapps.is_running("probe"));

    assert_eq!(request(&state, "probe", "ok").unwrap(), "ok");
}

#[test]
fn memory_beyond_the_limit_fails_the_call_only() {
    let fixture = Fixture::new("memory").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    assert!(matches!(
        request(&state, "probe", "alloc"),
        Err(HttpError::Lapp(LappError::Handle { .. }))
    ));
    assert!(!state.lapps.is_running("probe"));

    assert_eq!(request(&state, "probe", "ok").unwrap(), "ok");
}

const VERSIONED_MANIFEST: &str = r#"
[application]
title = "Test"
version = "0.2.0"

[required.permissions]
front = ["invoke_back"]
"#;

fn user_version(fixture: &Fixture, state: &State, name: &str) -> String {
    let manifest = state.lapps.lapps().remove(0).manifest_settings;
    LappUserSettings::load(fixture.settings().user_config_path(name), &manifest)
        .unwrap()
        .application
        .app
        .version
}

#[test]
fn init_gets_the_previous_version_once() {
    let fixture = Fixture::new("init-upgrade").lapp_with_back(
        "probe",
        VERSIONED_MANIFEST,
        Some("probe"),
        Some("[application]\nversion = \"0.1.0\"\n\n[allowed.permissions]\nfront = [\"invoke_back\"]\n"),
    );
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "previous").unwrap(), "0.1.0");
    assert_eq!(user_version(&fixture, &state, "probe"), "0.2.0");

    state.lapps.restart_lapp("probe").unwrap();
    assert_eq!(request(&state, "probe", "previous").unwrap(), "none");
}

#[test]
fn init_of_a_new_lapp_gets_no_version() {
    let fixture = Fixture::new("init-new").lapp_with_back("probe", VERSIONED_MANIFEST, Some("probe"), None);
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "previous").unwrap(), "none");
    assert_eq!(user_version(&fixture, &state, "probe"), "0.2.0");
}

#[test]
fn failed_init_keeps_the_lapp_stopped_and_the_version() {
    let fixture = Fixture::new("init-fail").lapp_with_back(
        "probe",
        VERSIONED_MANIFEST,
        Some("probe"),
        Some("[application]\nversion = \"fail\"\n\n[allowed.permissions]\nfront = [\"invoke_back\"]\n"),
    );
    let state = fixture.state();

    let result = request(&state, "probe", "previous");
    assert!(
        matches!(&result, Err(HttpError::Lapp(LappError::Init { name, message }))
            if name == "probe" && message == "init is told to fail"),
        "{result:?}"
    );
    assert!(!state.lapps.is_running("probe"));
    assert_eq!(user_version(&fixture, &state, "probe"), "fail");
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

#[test]
fn backend_output_goes_to_the_log_line_by_line() {
    logged();
    let fixture = Fixture::new("output").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "print").unwrap(), "ok");

    assert_eq!(logged_by("lapp::probe", "probe std"), [
        (log::Level::Info, "probe stdout line".to_owned()),
        (log::Level::Warn, "probe stderr line".to_owned()),
        (log::Level::Warn, "probe stderr tail".to_owned()),
    ]);
}

#[test]
fn backend_panic_message_goes_to_the_log() {
    logged();
    let fixture = Fixture::new("panic").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    assert!(request(&state, "probe", "panic").is_err());

    let records = logged_by("lapp::probe", "probe is told to panic");
    assert!(matches!(records.as_slice(), [(log::Level::Warn, _), ..]), "{records:?}");
}

#[test]
fn backend_of_another_contract_is_not_started() {
    let fixture = Fixture::new("contract").lapp("old", MANIFEST, false, None);

    // A component with the old handler export only; the host reads the text format too.
    let old = r#"(component
        (core module $m (func (export "handle")))
        (core instance $i (instantiate $m))
        (func $handle (canon lift (core func $i "handle")))
        (instance $handler (export "handle" (func $handle)))
        (export "laplace:http/by-client-handler" (instance $handler))
    )"#;
    fs::write(fixture.settings().back_root.join("old/old-back.wasm"), old).unwrap();
    let state = fixture.state();

    let result = get(&state, "old");
    assert!(
        matches!(&result, Err(HttpError::Lapp(LappError::Start { name, error }))
            if name == "old" && error.to_string().contains("'laplace:lapp/handler@0.1.0'")),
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

#[test]
fn backend_without_file_permissions_has_no_files() {
    let fixture = files_fixture("files-none", &[], None);
    let state = fixture.state();

    assert!(request(&state, "probe", "write/note.txt").unwrap().starts_with("error"));
    assert!(request(&state, "probe", "read/note.txt").unwrap().starts_with("error"));
    assert!(!fixture.settings().data_root.join("probe").exists());
}

#[test]
fn file_read_reads_but_does_not_write() {
    let fixture = files_fixture("files-read", &["file_read"], None);
    let state = fixture.state();
    let data_dir = fixture.settings().data_root.join("probe");

    fs::create_dir_all(&data_dir).unwrap();
    fs::write(data_dir.join("note.txt"), "prepared").unwrap();

    assert_eq!(request(&state, "probe", "read/note.txt").unwrap(), "prepared");
    assert!(request(&state, "probe", "write/new.txt").unwrap().starts_with("error"));
    assert!(request(&state, "probe", "write/note.txt").unwrap().starts_with("error"));
    assert!(!data_dir.join("new.txt").exists());
    assert_eq!(fs::read_to_string(data_dir.join("note.txt")).unwrap(), "prepared");
}

#[test]
fn file_write_writes_into_the_data_directory() {
    let fixture = files_fixture("files-write", &["file_write"], None);
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "write/note.txt").unwrap(), "ok");
    assert_eq!(request(&state, "probe", "read/note.txt").unwrap(), "written by probe");
    assert_eq!(
        fs::read_to_string(fixture.settings().data_root.join("probe/note.txt")).unwrap(),
        "written by probe"
    );
}

#[test]
fn user_data_dir_moves_the_files() {
    let own = env::temp_dir().join(format!("laplace-lapps-{}-own-data", process::id()));
    fs::remove_dir_all(&own).ok();

    let fixture = files_fixture("files-own", &["file_write"], Some(own.to_str().unwrap()));
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "write/note.txt").unwrap(), "ok");
    assert_eq!(fs::read_to_string(own.join("note.txt")).unwrap(), "written by probe");
    assert!(!fixture.settings().data_root.join("probe").exists());

    fs::remove_dir_all(&own).ok();
}

#[test]
fn backend_does_not_leave_its_data_directory() {
    let fixture = files_fixture("files-outside", &["file_read", "file_write"], None);
    let state = fixture.state();
    let data_root = &fixture.settings().data_root;

    fs::create_dir_all(data_root).unwrap();
    fs::write(data_root.join("outside.txt"), "outside").unwrap();

    assert!(
        request(&state, "probe", "read/../outside.txt")
            .unwrap()
            .starts_with("error")
    );
    assert!(
        request(&state, "probe", "write/../escaped.txt")
            .unwrap()
            .starts_with("error")
    );
    assert!(!data_root.join("escaped.txt").exists());
}

#[cfg(unix)]
#[test]
fn symlink_out_of_the_data_directory_is_not_followed() {
    use std::os;

    let fixture = files_fixture("files-symlink", &["file_read"], None);
    let state = fixture.state();
    let data_root = &fixture.settings().data_root;

    fs::create_dir_all(data_root.join("probe")).unwrap();
    fs::write(data_root.join("outside.txt"), "outside").unwrap();
    os::unix::fs::symlink(data_root.join("outside.txt"), data_root.join("probe/link.txt")).unwrap();

    let read = request(&state, "probe", "read/link.txt").unwrap();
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

fn todo_call(state: &State, method: &str, path: &str, body: &str) -> (u16, String) {
    let request = Request::builder()
        .method(method)
        .uri(format!("/api/{path}"))
        .body(body.as_bytes().to_vec())
        .build()
        .unwrap();
    let response = process_http(state, "todo", request).unwrap();
    (response.status.as_u16(), String::from_utf8(response.body).unwrap())
}

#[test]
fn todo_without_the_database_permission_tells_why() {
    let fixture = Fixture::new("todo-denied").lapp_with_back("todo", TODO_MANIFEST, Some("todo"), None);
    let state = fixture.state();

    let (status, body) = todo_call(&state, "GET", "list", "");
    assert_eq!(status, 500);
    assert_eq!(body, r#"{"Error":"permission denied: database"}"#);
    assert!(state.lapps.is_running("todo"));
    assert!(!fixture.settings().data_root.join("todo").exists());
}

#[test]
fn todo_tasks_survive_a_restart() {
    let fixture = Fixture::new("todo-tasks").lapp_with_back("todo", TODO_MANIFEST, Some("todo"), Some(TODO_ALLOWED));
    let state = fixture.state();

    assert_eq!(todo_call(&state, "GET", "list", ""), (200, r#"{"List":[]}"#.into()));
    assert_eq!(
        todo_call(
            &state,
            "POST",
            "add",
            r#"{"description":"Buy 'milk'; DROP TABLE tasks"}"#
        ),
        (
            200,
            r#"{"List":[{"id":1,"description":"Buy 'milk'; DROP TABLE tasks","completed":false}]}"#.into()
        )
    );
    assert!(fixture.settings().data_root.join("todo/todos.db").exists());

    state.lapps.restart_lapp("todo").unwrap();
    assert_eq!(
        todo_call(
            &state,
            "POST",
            "update",
            r#"{"id":1,"description":"Buy milk","completed":true}"#
        ),
        (
            200,
            r#"{"List":[{"id":1,"description":"Buy milk","completed":true}]}"#.into()
        )
    );
    assert_eq!(todo_call(&state, "POST", "add", r#"{"description":"Bake"}"#).0, 200);
    assert_eq!(
        todo_call(&state, "POST", "clear_completed", ""),
        (
            200,
            r#"{"List":[{"id":2,"description":"Bake","completed":false}]}"#.into()
        )
    );
    assert_eq!(todo_call(&state, "POST", "delete", "2"), (200, r#"{"List":[]}"#.into()));
    assert_eq!(
        todo_call(&state, "POST", "update", r#"{"id":7,"description":"x"}"#).0,
        500
    );
}

#[test]
fn database_path_outside_the_data_directory_is_refused() {
    let manifest = TODO_MANIFEST.replace(r#"path = "todos.db""#, r#"path = "../todos.db""#);
    let fixture = Fixture::new("todo-path").lapp_with_back("todo", &manifest, Some("todo"), Some(TODO_ALLOWED));
    let state = fixture.state();

    let request = Request::get("/api/list").build().unwrap();
    let result = process_http(&state, "todo", request);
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

fn fetch(state: &State, query: &str) -> String {
    request(state, "probe", &format!("fetch?{query}")).unwrap()
}

#[test]
fn outgoing_http_needs_the_permission() {
    let port = http_server(true);
    let host = format!("[\"127.0.0.1:{port}\"]");
    let fixture = http_fixture("http-denied", &host, &host, false);
    let state = fixture.state();

    let answer = fetch(&state, &format!("url=http://127.0.0.1:{port}/"));
    assert!(answer.starts_with("denied"), "{answer}");
}

#[test]
fn outgoing_http_reaches_a_listed_host() {
    let port = http_server(true);
    let host = format!("[\"127.0.0.1:{port}\"]");
    let fixture = http_fixture("http-listed", &host, &host, true);
    let state = fixture.state();

    assert_eq!(fetch(&state, &format!("url=http://127.0.0.1:{port}/hi")), "200 hello");

    let other = http_server(true);
    let answer = fetch(&state, &format!("url=http://127.0.0.1:{other}/"));
    assert!(answer.starts_with("denied"), "{answer}");

    let answer = fetch(&state, &format!("url=http://127.0.0.1:{port}/&method=POST"));
    assert!(answer.starts_with("denied"), "{answer}");
}

#[test]
fn outgoing_http_to_all_hosts_is_not_local() {
    let port = http_server(true);
    let fixture = http_fixture("http-all", "\"all\"", "\"all\"", true);
    let state = fixture.state();

    for url in [
        format!("http://127.0.0.1:{port}/"),
        format!("https://127.0.0.1:{port}/"),
        format!("https://localhost:{port}/"),
    ] {
        let answer = fetch(&state, &format!("url={url}"));
        assert!(answer.starts_with("denied"), "{url}: {answer}");
    }
}

#[test]
fn outgoing_http_times_out_and_the_back_goes_on() {
    let port = http_server(false);
    let host = format!("[\"127.0.0.1:{port}\"]");
    let fixture = http_fixture("http-timeout", &host, &host, true);
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "ok").unwrap(), "ok");

    let started = Instant::now();
    let answer = fetch(&state, &format!("url=http://127.0.0.1:{port}/"));
    assert!(answer.starts_with("error"), "{answer}");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());

    assert_eq!(request(&state, "probe", "ok").unwrap(), "ok");
}

#[test]
fn outgoing_http_methods_are_of_the_host_entry() {
    let port = http_server(true);
    let required = format!("[{{ host = \"127.0.0.1:{port}\", methods = [\"post\"] }}]");
    let allowed = format!("[\"127.0.0.1:{port}\"]");
    let fixture = http_fixture("http-entry-methods", &required, &allowed, true);
    let state = fixture.state();

    let url = format!("url=http://127.0.0.1:{port}/");
    assert_eq!(fetch(&state, &format!("{url}&method=POST")), "200 hello");
    let answer = fetch(&state, &url);
    assert!(answer.starts_with("denied"), "{answer}");
}

#[test]
fn outgoing_http_methods_narrowed_by_the_user() {
    let port = http_server(true);
    let required = format!("[{{ host = \"127.0.0.1:{port}\", methods = [\"get\", \"post\"] }}]");
    let allowed = format!("[{{ host = \"127.0.0.1:{port}\", methods = [\"get\"] }}]");
    let fixture = http_fixture("http-user-methods", &required, &allowed, true);
    let state = fixture.state();

    let url = format!("url=http://127.0.0.1:{port}/");
    assert_eq!(fetch(&state, &url), "200 hello");
    let answer = fetch(&state, &format!("{url}&method=POST"));
    assert!(answer.starts_with("denied"), "{answer}");
}

#[test]
fn outgoing_http_to_a_network() {
    let port = http_server(true);
    let url = format!("url=http://127.0.0.1:{port}/");

    let loopback = format!("[{{ network = \"loopback\", ports = [{port}] }}]");
    let fixture = http_fixture("http-net-loopback", &loopback, "\"all\"", true);
    let state = fixture.state();

    assert_eq!(fetch(&state, &url), "200 hello");

    let lan = "[{ network = \"lan\" }]";
    let fixture = http_fixture("http-net-lan", lan, "\"all\"", true);
    let state = fixture.state();

    let answer = fetch(&state, &url);
    assert!(answer.starts_with("denied"), "{answer}");
}

#[test]
fn outgoing_http_user_network_stays_inside_the_manifest_one() {
    let port = http_server(true);
    let url = format!("url=http://127.0.0.1:{port}/");
    let user = "[{ network = \"127.0.0.0/8\" }]";

    let fixture = http_fixture("http-net-outside", "[{ network = \"lan\" }]", user, true);
    let state = fixture.state();

    let answer = fetch(&state, &url);
    assert!(answer.starts_with("denied"), "{answer}");

    let fixture = http_fixture("http-net-inside", "[{ network = \"loopback\" }]", user, true);
    let state = fixture.state();

    assert_eq!(fetch(&state, &url), "200 hello");
}

/// A subscriber that keeps the messages it gets, as text.
fn receiver() -> (Arc<Mutex<Vec<String>>>, laplace_app_lib::front::Subscriber) {
    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = received.clone();
    let subscriber = Box::new(move |message: Vec<u8>| {
        sink.lock().unwrap().push(String::from_utf8(message).unwrap());
        Ok(())
    });
    (received, subscriber)
}

#[test]
fn backend_pushes_to_the_subscribed_window() {
    let fixture = Fixture::new("push").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    assert_eq!(request(&state, "probe", "push").unwrap(), "error: no client");

    let (received, subscriber) = receiver();
    state.lapps.subscribe("probe", subscriber).unwrap();
    assert_eq!(request(&state, "probe", "push").unwrap(), "ok");
    assert_eq!(*received.lock().unwrap(), ["pushed"]);

    // A new instance pushes to the same window.
    state.lapps.restart_lapp("probe").unwrap();
    assert_eq!(request(&state, "probe", "push").unwrap(), "ok");
    assert_eq!(received.lock().unwrap().len(), 2);
}

#[test]
fn window_message_reaches_the_backend_and_its_answer_the_window() {
    let fixture = Fixture::new("push-message").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    let (received, subscriber) = receiver();
    state.lapps.subscribe("probe", subscriber).unwrap();
    state.lapps.send_to_back("probe", b"hi").unwrap();
    assert_eq!(*received.lock().unwrap(), ["echo: hi"]);
}

#[test]
fn gone_window_is_unsubscribed() {
    let fixture = Fixture::new("push-gone").lapp_with_back("probe", MANIFEST, Some("probe"), None);
    let state = fixture.state();

    state
        .lapps
        .subscribe("probe", Box::new(|_| Err("closed".into())))
        .unwrap();
    let answer = request(&state, "probe", "push").unwrap();
    assert!(answer.contains("the client is gone: closed"), "{answer}");
    assert_eq!(request(&state, "probe", "push").unwrap(), "error: no client");
}

#[test]
fn channel_needs_invoke_back() {
    let manifest = "[application]\ntitle = \"Test\"\n";
    let fixture = Fixture::new("push-denied").lapp_with_back("probe", manifest, Some("probe"), None);
    let state = fixture.state();

    let (_received, subscriber) = receiver();
    assert!(matches!(
        state.lapps.subscribe("probe", subscriber),
        Err(LappError::PermissionDenied { .. })
    ));
    assert!(matches!(
        state.lapps.send_to_back("probe", b"hi"),
        Err(LappError::PermissionDenied { .. })
    ));
}

#[test]
fn stop_lapp_stops_the_backend_and_keeps_the_decisions() {
    let fixture = Fixture::new("stop")
        .lapp("echo", MANIFEST, true, None)
        .lapp("front-only", MANIFEST, false, None);
    let state = fixture.state();

    assert!(get(&state, "echo").is_ok());
    let before = state.lapps.lapp("echo").unwrap().user_settings_read().clone();

    let info = state.lapps.stop_lapp("echo").unwrap().info("echo");
    assert!(!info.is_running && info.has_backend);
    assert!(!state.lapps.is_running("echo"));
    assert_eq!(
        format!("{:?}", state.lapps.lapp("echo").unwrap().user_settings_read()),
        format!("{before:?}")
    );
    assert!(!fixture.settings().user_config_path("echo").exists());

    // The next request starts it anew.
    assert!(get(&state, "echo").is_ok());

    let front_only = state.lapps.stop_lapp("front-only").unwrap().info("front-only");
    assert!(!front_only.has_backend && !front_only.is_running);
    assert!(matches!(state.lapps.stop_lapp("missing"), Err(LappError::NotFound(_))));
}

#[test]
fn back_hosts_change_stops_the_backend() {
    let manifest = "[application]\ntitle = \"Test\"\n\n[required.permissions]\nfront = [\"invoke_back\"]\nback = \
                    [\"http\"]\n\n[required.network.http.back]\nhosts = [\"api.org\"]\n";
    let fixture = Fixture::new("hosts-update").lapp("echo", manifest, true, None);
    let state = fixture.state();
    assert!(get(&state, "echo").is_ok());

    let query = UpdateQuery::new("echo").allow_http_host(LappSide::Back, Some("api.org".into()));
    assert!(state.lapps.update_lapp(query).unwrap().1.is_applied());
    assert!(!state.lapps.is_running("echo"));

    let config = fs::read_to_string(fixture.settings().user_config_path("echo")).unwrap();
    assert!(config.contains("api.org"), "{config}");
    assert_eq!(
        fs::read_to_string(fixture.settings().manifest_path("echo")).unwrap(),
        manifest
    );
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

fn lapp_request(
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
    laplace_app_lib::api::http::process_lapp_request(state, "caller", "echo", request)
}

fn caller_headers(response: &laplace_common_api::http::Response) -> Vec<String> {
    response
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("x-laplace-lapp"))
        .map(|header| String::from_utf8_lossy(&header.value).into_owned())
        .collect()
}

#[test]
fn lapp_request_reaches_the_called_back_with_the_caller() {
    let fixture = Fixture::new("lapp-request")
        .lapp("caller", CALLER_MANIFEST, false, Some(CALLER_USER))
        .lapp("echo", MANIFEST, true, Some(CALLED_USER));
    let state = fixture.state();

    let response = lapp_request(&state, "/api/hello", None).unwrap();
    assert_eq!(String::from_utf8(response.body.clone()).unwrap(), "Echo :////api/hello");
    assert_eq!(caller_headers(&response), ["caller"]);

    // A header the caller sets itself does not pass.
    let response = lapp_request(&state, "/api/hello", Some("echo")).unwrap();
    assert_eq!(caller_headers(&response), ["caller"]);
}

#[test]
fn lapp_request_needs_every_agreement() {
    let denied = |caller_manifest: &str, caller_user: &str, called_user: &str, path: &str| {
        let fixture = Fixture::new("lapp-request-denied")
            .lapp("caller", caller_manifest, false, Some(caller_user))
            .lapp("echo", MANIFEST, true, Some(called_user));
        let state = fixture.state();
        matches!(
            lapp_request(&state, path, None),
            Err(HttpError::Lapp(LappError::LappRequestDenied { .. }))
        )
    };

    let no_manifest_rule =
        "[application]\ntitle = \"Caller\"\n\n[required.permissions]\nfront = [\"lapps_outgoing\"]\n";
    let no_caller_rule = "[allowed.permissions]\nfront = [\"lapps_outgoing\"]\n";
    let no_called_rule = "[allowed.permissions]\nfront = [\"invoke_back\"]\nback = [\"lapps_incoming\"]\n";
    let no_incoming = CALLED_USER.replace("\"lapps_incoming\"", "");

    assert!(!denied(CALLER_MANIFEST, CALLER_USER, CALLED_USER, "/api/hello"));
    assert!(denied(no_manifest_rule, CALLER_USER, CALLED_USER, "/api/hello"));
    assert!(denied(CALLER_MANIFEST, no_caller_rule, CALLED_USER, "/api/hello"));
    assert!(denied(CALLER_MANIFEST, CALLER_USER, no_called_rule, "/api/hello"));
    assert!(denied(CALLER_MANIFEST, CALLER_USER, &no_incoming, "/api/hello"));
    assert!(denied(CALLER_MANIFEST, CALLER_USER, CALLED_USER, "/other/hello"));
}

#[test]
fn lapp_request_needs_an_enabled_called_back() {
    let disabled = format!("[application]\nenabled = false\n{CALLED_USER}");
    let fixture = Fixture::new("lapp-request-disabled")
        .lapp("caller", CALLER_MANIFEST, false, Some(CALLER_USER))
        .lapp("echo", MANIFEST, true, Some(&disabled));
    let state = fixture.state();
    assert!(matches!(
        lapp_request(&state, "/api/hello", None),
        Err(HttpError::Lapp(LappError::NotEnabled(_)))
    ));

    let fixture = Fixture::new("lapp-request-no-back")
        .lapp("caller", CALLER_MANIFEST, false, Some(CALLER_USER))
        .lapp("echo", MANIFEST, false, Some(CALLED_USER));
    let state = fixture.state();
    assert!(matches!(
        lapp_request(&state, "/api/hello", None),
        Err(HttpError::Lapp(LappError::NoBackend(_)))
    ));
}

#[test]
fn lapp_request_goes_to_the_target_the_user_has_bound() {
    let bound_user = CALLER_USER.replace("lapp_name = \"echo\"", "lapp_name = \"echo\"\ntarget = \"echo2\"");
    let request = || Request::get("/api/hello").build().unwrap();

    // `echo2` agrees: the request asked for as `echo` reaches it, with the caller named.
    let fixture = Fixture::new("lapp-request-target")
        .lapp("caller", CALLER_MANIFEST, false, Some(&bound_user))
        .lapp("echo", MANIFEST, true, None)
        .lapp("echo2", MANIFEST, true, Some(CALLED_USER));
    let state = fixture.state();
    let response = laplace_app_lib::api::http::process_lapp_request(&state, "caller", "echo", request()).unwrap();
    assert_eq!(caller_headers(&response), ["caller"]);
    assert!(state.lapps.is_running("echo2"));
    assert!(!state.lapps.is_running("echo"));

    // Only `echo` agrees: the bound lapp decides, so it is denied.
    let fixture = Fixture::new("lapp-request-target-denied")
        .lapp("caller", CALLER_MANIFEST, false, Some(&bound_user))
        .lapp("echo", MANIFEST, true, Some(CALLED_USER))
        .lapp("echo2", MANIFEST, true, None);
    let state = fixture.state();
    match laplace_app_lib::api::http::process_lapp_request(&state, "caller", "echo", request()) {
        Err(HttpError::Lapp(LappError::LappRequestDenied { target, reason, .. })) => {
            assert_eq!(target, "echo2");
            assert!(reason.contains("bound to 'echo'"), "{reason}");
        },
        other => panic!("not denied: {other:?}"),
    }
}

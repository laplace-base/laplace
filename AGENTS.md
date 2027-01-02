# AGENTS.md

Guidance for AI agents when working in this repository.

## What this is

Laplace — a local-first web-application platform. A Tauri 2 desktop shell (`laplace`)
hosts sandboxed applications called **lapps**. Each lapp has two halves:

- **back** — a WASI component (a `cdylib` built for `wasm32-wasip2` by plain `cargo build`) run by
  `wasmtime` inside the host process. It is built for the world `back` of the WIT package `laplace:lapp@0.1.0`
  (`wit/`), or `back-full`, which adds the optional exports — `lifecycle.init`, which the host runs on
  every new instance, and `front-handler.on-message`; the SDK always builds on `back-full`. The version is in the export names: a back built for another one is refused.
- **front** — a `wasm32-unknown-unknown` `wasm-bindgen` module rendering HTML with
  `hypertext` + `wingy-hypertext`, driven client-side by htmx.

The frontend never talks HTTP over a socket. It builds a `laplace_common_api::http::Request`,
calls the Tauri command `handle_http` — the request is the body of the command and the response its
answer, both as frames of bytes (`laplace_common_api::frame`: head length, JSON head, body), never
JSON around a body — and the host converts it to WIT types and invokes the
lapp's `handler.handle`. The Tauri window *label* is the lapp name — that is how
`handle_http` (`crates/app/src/api/http.rs`) picks which lapp receives the request.

## Workspace layout

| Path | Crate | Role |
| --- | --- | --- |
| `crates/app` | `laplace` | Tauri host: CLI, settings load, wasmtime lapp manager, Tauri commands, asset provider |
| `crates/front` | `laplace-front` | The Laplace launcher UI, compiled to wasm (`laplace-settings` without `io`). Pages are client paths (`nav.rs`, `Page`): `/` dashboard of lapp tiles (`dashboard.rs`), `/lapps` list (`lapps.rs`), `/lapps/<name>` lapp page with the user decisions (`lapp.rs`, `settings.rs`), `/notifications` (`notifications.rs`), `/settings` (`launcher.rs`), reached through a wingy `Drawer`; the path is in the window history (`data-nav` → `history.pushState` in `main.js`, not htmx history) and the host answers any launcher page path with `index.html`. Everything is an htmx request the async `route` answers with a `Reply` (`reply.rs`): actions use `hx-swap="none"` and bring what changed out of band (`lapps::refresh`, the `settings::Section`s a change is seen in on the lapp page). The lapp page sets everything the decisions file can say, in groups — wingy `Details` blocks, the general one and the permissions open from the start — of sections (`settings.rs`: general with the title, description and tags, permissions, hosts with their narrowing, requests between lapps, data, execution); a control carries what its change is made of in `hx-vals`, and `settings::query` turns the values into an `UpdateQuery`; the tags are a wingy `TagInput` that submits each under `tags[]` — `main.js` hands the values of a name ending with `[]` to `route` as one JSON array — and is not rendered anew after its own change (`Section::TagsNote`); the data directory is changed through a dialog (`data_dir.rs`: `data_dir_info`, then `update_lapp`). A decision the manifest does not ask for is shown as not in effect and can only be revoked. Whatever is told to the user goes through `Reply::notify` / `notifications::notify` — a closable Callout in `#notices` plus an entry of the log in `localStorage` (`notifications/log.rs`, pure logic over a `Storage` trait, tested on the host); do not render messages any other way. The lapp menu (`lapps::menu`) is a wingy `Dropdown` that is also the context menu of its tile or row (`data-context-menu`). Unit tests (`src/tests.rs`, `nav.rs`, `notifications/log.rs`) render markup on the host — there is no browser in CI. Strings: English built in (`crates/front/locales/en.toml`, `rust-i18n`), other languages loaded at run time from `crates/front/webassets/locales/<lang>.toml` listed in its `index.toml` — a new language needs no rebuild; `tests/locales.rs` checks every language has exactly the keys of English, the index lists every file and every `t!("…")` key exists |
| `crates/settings` | `laplace-settings` | `Laplace.toml` (platform), lapp `manifest.toml` and user decision schemas, shared by host and front; file IO behind the `io` feature |
| `crates/lar` | `laplace-lar` | The lapp archive `.lar` (`docs/lar.md`): reading with checks and limits, ed25519 signing and verifying, unpacking; the `lar` binary (feature `cli`, which alone needs `clap`) makes a key, packs a deployed lapp (`cargo make -e APP_NAME=<name> lar`, key from `LAR_KEY`) and verifies an archive |

Installing lapps: `crates/app/src/lapps/install.rs` (`inspect_lar`/`install_lar`, directory replacement through `.<name>.tmp` → `.new` → `<name>` with `.prev`, `recover` at startup), launcher dialog in `crates/front/src/add.rs`; removal (`removal_info`/`remove_lapp` in the same host module, dialog in `crates/front/src/remove.rs`) deletes the default data directory only on the user's explicit mark and never a data directory outside of it; what the window of a removed lapp left in the webview profile is cleaned by a host-served page at its origin (`crates/app/src/lapps/webdata.rs`, `crates/app/assets/clean/`), on the user's choice; the registry is `papaya::HashMap<String, Arc<LappEntry>>`, read through `LappsManager::entry`, which clones the `Arc<LappEntry>` out — no guard of the map is handed out. The vendored wingy styles in `webassets/vendor/wingy/style` are a copy of `webassets/style` of the wingy revision in `Cargo.lock` — update them together.
| `crates/i18n` | `laplace-i18n` | The languages loaded at run time, shared by the launcher and the host: parsing of `<lang>.toml` and `index.toml`, the `rust-i18n` backend `LoadedLocales` over a `OnceLock` and `install`, which sets the languages once |
| `crates/common-api` | `laplace-common-api` | `http::{Request,Response,Header}` shared by host and front, and `frame`: a request or a response as bytes, the way it goes between a window and the host |
| `crates/front-api` | `laplace-front-api` | wasm-side bindings to `window.__TAURI__.core.invoke`: `http::handle_http`, `http::request_lapp`, `back::{subscribe, send}`, `link::open`; `body::binary_body` gives bytes to a command raw, or as `{"base64"}` where the IPC is JSON |
| `crates/back-api` | `laplace-back-api` | SDK of lapp backs: `wit_bindgen::generate!` bindings, trait `Lapp` + `export!`, WIT ↔ `http` conversion, `Router` |
| `examples/echo/{back,front}` | `echo-back`, `echo-front` | Reference lapp |
| `examples/probe/{back,front}` | `probe-back` | Test-only back the host tests drive (loop, sleep, endless query, computing, out of memory, `init` — failing or slow by the last run version —, output, panic, files, outgoing HTTP via `/fetch?url=…`, push via `/push` and `on_message`); its window of buttons also asks the webview for the microphone and the camera |
| `examples/todo/{back,front,common}` | `todo-back`, `todo-front`, `todo-common` | Todo lapp (TodoMVC): tasks in the lapp database (`laplace_back_api::database`); the front hands every htmx action to its wasm `router`, which calls the back and renders `#todo` anew; the host tests run the back |
| `examples/notes/{back,front,common}` | `notes-back`, `notes-front`, `notes-common` | Notes lapp: markdown files `<name>.md` in the lapp data directory (`file_read`/`file_write`, `std::fs` on `/`); the front renders markdown with `pulldown-cmark`, HTML in notes shown as text; the host tests run the back |
| `examples/todomvc/front` | — | TodoMVC in vanilla JS (`tastejs/todomvc` `javascript-es6`), a frontend only: `store.js` reaches the todo back through `request_lapp`; deployed by `cargo make todomvc` (`static-front`: web assets and manifest, no Rust); see its README for the user decisions both lapps need |
| `wit/` | — | The WIT package `laplace:lapp` every lapp back is built for; the bindings are generated at compile time (`laplace-back-api`), nothing is committed |
| `webassets/vendor` | — | Vendored htmx + wingy CSS and `laplace/front-api.js` — `handle_http`, `request_lapp`, `send_to_back` for a frontend in JavaScript, the same frames as `laplace-front-api` —, deployed as the `vendor` "app" |
| `crates/app/gen/android` | — | Generated-but-committed Android Studio project (`cargo tauri android init`); `app/src/main/assets/data/` is what the app unpacks at startup |
| `lapps/` | — | Gitignored. **Build output**: `lapps/back/<name>/{manifest.toml,back.wasm}`, `lapps/front/<name>/`. **Runtime, user-owned, never touched by `cargo make`**: `lapps/config/<name>.toml`, `lapps/data/<name>/` (see Configuration) |
| `docs/` | — | Architecture, domain glossary and requirements (Russian); read before design work |
| `issues/` | — | Task files (Russian): open ones at the top level, `in_progress/`, `done/`, `deferred/`, `rejected/`. A task file is named `YY-MM-N <title>.md`, where `N` is the ordinal number of the task in that month, two digits, **not** the day of the month: the next task takes the highest `N` of the month across all the directories plus one; `26-10-01 migration plan.md` is the roadmap of porting the old Laplace (`../old/laplace`) features |

`crates/app` builds both a lib (`laplace_lib`) and a bin; `main.rs` only parses CLI args,
loads settings and logging, then calls `laplace_lib::run_desktop`.

## Building and running

Everything goes through **`cargo-make`**, not bare `cargo`. Required tooling:
`cargo-make`, `cargo-tauri`, `wasm-bindgen-cli`, `wasm-opt` (binaryen),
`watchexec` (for `watch`), and a **nightly** toolchain for `cargo fmt` (`.rustfmt.toml` uses
unstable options).

```sh
cargo make all       # vendor assets + laplace front & app + all examples
cargo make laplace   # launcher front (wasm) + Tauri app
cargo make echo      # echo lapp: front (wasm) + back (component)
cargo make run       # build all, then run target/release/laplace
cargo make start     # run the already-built binary
cargo make watch     # rebuild the front on change
cargo make lint      # nightly fmt --check + clippy -D warnings
cargo make test
cargo make measure   # the cost of a lapp backend call, release build

cargo make android   # build + sign + install + launch the APK on a connected device
```

Add `-p debug` for debug profiles: `cargo make -p debug run`. Without it everything builds
release / `wasm-release` (the `wasm-release` profile is `release` + `panic=abort` + `opt-level=z`
+ `wasm-opt -Oz`).

`RUSTFLAGS` is set globally in `Makefile.toml` to `--cfg=web_sys_unstable_apis` — required by
`wingy-hypertext-web` (Web Animations bindings). Building a wasm crate with plain `cargo build`
without that cfg will fail to link.

The pipeline per app (`APP_NAME`) is: `build-front` → `wasm-bindgen` into `target/dist` →
`wasm-opt` → copy `webassets/**` and `target/dist/*` into `lapps/front/<APP_NAME>/`.
Backs go `cargo build --target wasm32-wasip2` (the `wasm32-wasip2` target must be installed) →
copy to `lapps/back/<APP_NAME>/back.wasm`; the front goes to `lapps/front/<APP_NAME>/dist/front{.js,_bg.wasm}`
(`wasm-bindgen --out-name front`, through `target/dist/<APP_NAME>/`). No file name has the lapp name
in it, so a lapp works under any name. Both `front` and `back` also run `deploy-manifest`, which
copies the lapp manifest `examples/<APP_NAME>/manifest.toml` to `lapps/back/<APP_NAME>/manifest.toml` —
every lapp has that directory, with a backend or not — and, next to it, `examples/<APP_NAME>/icon.png` if
the lapp has one: the icon the launcher shows (served to the launcher window only, at
`/.laplace/icons/<name>.png` of its own origin; `LappInfo::has_icon`).

CI (`.github/workflows/ci.yml`) runs only `cargo make lint` and `cargo make test`.

Host tests live in `crates/app/tests/` and run real lapp backends through
`laplace_lib::api::http::process_http` — the `handle_http` path without Tauri. They are
`#[tokio::test]`s: everything that reaches a backend is asynchronous. `tests/lapps.rs`
builds temporary lapp roots (`Fixture`) with the manifests and user settings a test needs and the
built echo component copied in as each lapp's backend (`Fixture::lapp_with_back` picks another one:
`examples/probe` loops on `/loop`, sleeps on `/sleep?ms=…`, runs an endless query on `/query` and runs
out of memory on `/alloc`), so `cargo make test` first
builds and deploys the components (`test-backs`); a new backend a test needs goes there too. Plain
`cargo test` fails on a missing component. The `measure_*` tests there are ignored: they print the
cost of a request and of computing backend code; `cargo make measure` runs them in a release build.

## Lapp backends at run time

`docs/architecture.md`, «Исполнение back-ов», is the reference; in short:

- Every lapp has an **actor** (`crates/app/src/lapps/actor.rs`, `truba`) that owns its compiled
  component and its instance; nothing else touches them, and there is no lock around them. What
  reaches a backend is a message in the queue of its actor, sent through the `BackHandle` of the
  lapp (`request`, `send_front`, `start`, `stop`, `terminate`, `close`), so `LappsManager` is
  asynchronous wherever it does (`handle_http`, `request_lapp`, `send_to_back`, `stop_lapp`,
  `terminate_lapp`, `update_lapp`, `install_lar`, `remove_lapp`), and the Tauri commands await it
  without `spawn_blocking`. A registry entry is `LappEntry`: the `Arc<Lapp>` and, apart from it, the
  `BackHandle`. `Lapp` is only what the registry and the actor share: the manifest (which names
  the lapp), the user decisions under an `RwLock` and the front subscriber. The actor holds the
  `Lapp`, never the entry or a handle — that would be a reference cycle, and the actor would not
  end when the entry is let go. `LappsManager::unregister` still ends it explicitly and at once. The actor is spawned
  when a lapp with a backend is registered (`LappsManager::register`); its instance starts lazily.
  What the backend is doing is one value the actor publishes, `BackStatus` in a `watch` channel of
  the handle — do not add per-lapp flags or locks next to it. The actor takes the instance out for
  a call and puts it back only after a success.
- The actors run on **the runtime of the lapps**, a multi-thread tokio runtime owned by
  `LappsManager` (`lapps.runtime_threads`; by default the number of cores, on Android a half of
  them and four at most), not on the Tauri one.
- wasmtime is used **asynchronously** (`add_to_linker_async`, `call_async`). Never call a backend
  with the synchronous API from asynchronous code: the synchronous WASI goes through
  `wasmtime_wasi::runtime::in_tokio`, which panics inside a runtime task. A call is interrupted by
  dropping its future; running code gives way to the actor only when the epoch of the engine
  advances, a SQLite statement is interrupted by its progress handler (`database::CallInterrupt`).
- A call has **no deadline** unless the user gives the lapp one (`application.call_timeout_ms` of
  its decisions). A request waits in the queue for `lapps.queue_timeout_ms` at most (`LappError::Busy`);
  the start of the backend does not count.
- There is **no epoch ticker**. The epoch is advanced by `BackHandle::terminate` (after its signal
  is sent, never before) and, at the deadline the actor publishes in `BackStatus::deadline`, by
  whoever waits for the answer (`BackHandle::keep_deadlines`). So backends that compute do not take turns
  on a runtime thread, and a deadline interrupts computing code only while somebody waits for its
  answer. Anything new that must interrupt running backend code has to advance the epoch itself.
- **`Stop`** is a message of the queue: the calls before it run to their end. **`Terminate`**
  goes past the queue and drops the call in progress. A command that needs a stopped backend waits
  for `manager::STOP_WAIT` and then reports the lapp as still stopping (`LappInfo::is_stopping`,
  `LappError::Stopping`) — the launcher asks the user to wait or to terminate; the host never
  escalates by itself. An update or a removal changes nothing on the disk before the backend stops.

**Agents: run builds quietly.** A full build prints hundreds of `Compiling …` lines that only waste
context, so suppress the progress output and keep only warnings, errors and test results:

```sh
CARGO_TERM_QUIET=true cargo make lint
CARGO_TERM_QUIET=true cargo make test
cargo check -q --message-format=short -p laplace   # direct cargo: also one line per diagnostic
```

`CARGO_TERM_QUIET` hides cargo's status lines; warnings, errors and test results still show, plus a
few `[cargo-make] INFO` lines per task. Do **not** add `--loglevel error` to `cargo make`: it
suppresses the output of the commands themselves, compiler errors included, and leaves only the exit
code. Only when a diagnostic needs its full context, rerun that one crate without
`--message-format=short`; pipe long outputs through `tail`/`grep` rather than reading them whole.

## Android

`cargo tauri android` additionally needs `ANDROID_HOME`, `NDK_HOME` (pointing at an **installed** NDK
version) and `JAVA_HOME`; `zipalign`/`apksigner` come from the SDK build-tools. The `android-*` tasks
in `Makefile.toml` wrap init / build / keystore / sign / install / start / logcat; `cargo make
android` chains them, and `-p debug` switches to a debuggable APK signed with the debug key (the
signing task then skips itself).

A mobile package has no filesystem to read lapps from, so everything the desktop app reads next to
the binary is shipped inside the APK as Android assets and unpacked at startup:

- the `android-assets` task stages `lapps/front/` and `lapps/back/` into
  `crates/app/gen/android/app/src/main/assets/data/` (gitignored) next to the committed
  `data/Laplace.toml` — the platform config of the package;
- `run_mobile` (`crates/app/src/lib.rs`) calls `android::prepare_data_dir`
  (`crates/app/src/android.rs`), which picks the data directory and fills it from the `data` assets
  through JNI;
- the data directory is `Documents/Laplace` on the shared storage — it outlives the package, is
  writable from outside and shows up over MTP (the unpacked files are handed to
  `MediaScannerConnection`, without which `MediaStore` does not index them). Reaching it by path
  needs the all-files access, so when the app has none it opens the settings screen that grants it
  and falls back for that run to `/sdcard/Android/data/org.laplace/files/data`, which needs no
  permission at all;
- from there on the mobile path is the desktop one: `Laplace.toml` is read from the data directory
  and its relative paths are joined with it, the lapps are registered by `LappsManager::load`
  and the frontends are served by `FsStoredAssets` through the lapp schemes.

Unpacking never destroys what is in the data directory, because the user owns it. It happens on the
first start after the package has been installed or updated and then never again
(`PackageInfo.lastUpdateTime`, remembered in `.unpacked`): a missing file is written, an existing one
is replaced only if `platform.mobile.overwrite_existing_assets` is set, and nothing is deleted. Every
other start unpacks nothing whatsoever and runs on what is in the directory, so a file the user has
deleted does not come back and their edits and their own lapps are left alone. `Laplace.toml` is the
exception on both counts: it is put back whenever it is missing, since nothing can start without it,
and it is never replaced. It also governs the unpacking, so `android::unpack_settings` restores and
reads it before the rest of the data is written.

A window is an activity. `tao` starts one per `WebviewWindowBuilder`, looking the class up by the
name passed to `WebviewWindowBuilder::activity_name` (Android only), so every activity a window can
be must exist as a Kotlin class in `org.laplace` *and* be declared in the manifest. There are two:
`MainActivity` — the launcher window, the `LAUNCHER` entry point — and `LappActivity`, which
`open_lapp` (`crates/app/src/api/laplace.rs`) names for every lapp it opens. Both are empty
subclasses of `LaplaceActivity`, which is where the shared window setup lives: the webview is laid
out edge to edge (Android 15+ gives no choice) and the content view is padded by the system-bar,
cutout and IME insets, so the page does not run under the status bar or the keyboard. It also
destroys the webview of a window that is closed for good (`isFinishing`, not a configuration
change): `wry` only drops its own handlers, and a dropped webview goes on running the page until it
is collected.

`LappActivity` is declared with `documentLaunchMode="always"`, which puts every instance of it in a
task of its own. That is what makes each open lapp a separate entry of the recents screen instead of
a stack on top of the launcher; the launcher window keeps running in the main task, and so do the
lapp windows, since all of them are webviews of one process and one event loop.
`autoRemoveFromRecents` drops the entry when its window is closed, and `maxRecents="50"` is the
system maximum — below it, opening one lapp too many drops the task of the least recently used one.
Nothing is per lapp: the user adds and removes them, so one activity class serves them all and the
manifest never has to know their number.

The release build is minified (`isMinifyEnabled` in `app/build.gradle.kts`), and R8 sees no caller
for what only native code calls by name — it drops such a method and the JNI call then fails with
`NoSuchMethodError` in the release build alone, while `-p debug` works. Every Kotlin member the Rust
side reaches over JNI therefore needs a keep rule in `app/proguard-rules.pro`; R8 reports what it has
dropped in `app/build/outputs/mapping/universalRelease/usage.txt`.

Opening a lapp that is already open raises its window instead of building a second one — the window
label is the lapp name, and `handle_http` routes by it, so a lapp has one window. Raising it is
platform work: `Window::set_focus` is a no-op in `tao` on Android, and a task is brought back by the
activity that sits in it, so `android::window::move_lapp_window_to_front` calls the static
`LappActivity.moveToFront` over JNI. The lapp windows register themselves there by the name `wry`
gives the webview — which `tauri-runtime-wry` sets to the window label — and the one that is asked
for moves its own task to the front through `ActivityManager.AppTask`.

The storage permissions live in `crates/app/gen/android/app/src/main/AndroidManifest.xml`:
`MANAGE_EXTERNAL_STORAGE` for Android 11+, `READ_EXTERNAL_STORAGE` / `WRITE_EXTERNAL_STORAGE` plus
`requestLegacyExternalStorage` for the API levels below it. The all-files access is a *special*
access: it is never granted by a request dialog, only by the user in settings, and it has to be
re-checked on every start. Granting it from a shell is
`adb shell appops set --uid org.laplace MANAGE_EXTERNAL_STORAGE allow`.

`android.rs` reaches the `AssetManager` through the activity `tao` registers
(`tao::platform::android::prelude::main_android_context`, re-exported by `tauri::tao`); the mobile
entry point runs on a thread spawned *before* that registration, hence the wait loop. `jni` is
pinned to the version `tao` links so that only one copy of it ends up in the binary.

Because of this, `lapps/front/` and `lapps/back/` must be built *before* the APK — the
`android-build` and `android-dev` tasks depend on `android-assets` for that. Logs go to logcat under
the `Laplace` tag (`android_logger`, initialized in `logging::init_mobile`); everything that happens
before the unpacked settings are read — the unpacking itself included — can only be seen under the
`RustStdoutStderr` tag, into which `tao` redirects stdout and stderr.

Only Android is wired up: `run_mobile` is `#[cfg(target_os = "android")]`, and an iOS package would
need its own way to unpack the bundle.

## Configuration

- `Laplace.toml` in the repo root (platform config, **gitignored** — it is a local file, not a template):
  `platform.lang`, `platform.frontend_assets_root` (defaults to `lapps/front`),
  `log.spec`, `lapps.back_root`, `lapps.config_root`, `lapps.data_root`, `lapps.allowed`,
  `lapps.memory_limit_mb` (256 MB per instance), `lapps.runtime_threads` (worker threads of the
  runtime of the lapps; if not set, the number of cores, on Android a half of them and four at most)
  `lapps.queue_timeout_ms` (how long a request waits for a busy backend, 10 s) and
  `lapps.max_body_mb` (the largest body of a request, of a response and of a `send_to_back`
  message, 64 MB: a larger one is `LappError::BodyTooLarge`, not a failed instance); none of the
  three may be zero. There is no platform-wide call deadline: it is a
  user decision per lapp (`application.call_timeout_ms` in `lapps.config_root/<name>.toml`).
  The stdout / stderr of a lapp backend are logged under the target `lapp::<name>` (`info` / `warn`),
  so `log.spec = "info, lapp::echo=debug"` tunes one lapp. Path is
  overridable with `-c/--config`. Env overrides use the `LAPLACE__` prefix, e.g. `LAPLACE__PLATFORM__LANG=ru`.
- A lapp lives in four roots (`docs/architecture.md`, «Раскладка на диске»): the author's
  `lapps.back_root/<name>/` (`manifest.toml` + optional `back.wasm`) and
  `platform.frontend_assets_root/<name>/`, replaced by builds, unpacking and installs; the user's
  `lapps.config_root/<name>.toml` (decisions: enabled, autoload, title / description / tags, granted
  permissions, data dir; and what the host keeps: `[install]`, `[state] last_run_version` for `init`) and
  `lapps.data_root/<name>/` (default data dir), which none of those touch. A lapp name is
  a DNS label — `[a-z0-9-]`, no `-` at either end, at most 63 characters
  (`laplace_settings::lapp::is_valid_name`), so that it can be a subdomain; `LappsManager::load`
  silently skips entries starting with `.` and logs an error for other invalid names.
- `examples/<name>/manifest.toml` — per-lapp manifest (`LappManifestSettings`): application metadata,
  and under `[required]` the permissions (`front` / `back`), the network access (`network.http.front` /
  `.back` hosts) and the lapp-to-lapp requests the lapp asks for; database. The host only
  ever reads it. The user decisions are `LappUserSettings` (`lapps.config_root/<name>.toml`); a
  missing file means the initial ones (`LappUserSettings::new`). They have the same shape under
  `[allowed]` (`LappSettings`): what the user grants of `[required]`. Changes go through `UpdateQuery`
  (`crates/settings/src/lapp/update.rs`) and `LappUserSettings::apply`, which returns the applied part
  and refuses as a whole, with the reason, what cannot be made — every check of a change is there and
  on the host, not only in the launcher form, and what is applied passes `LappSettings::validate`; a
  new field of the decisions needs its field of `UpdateQuery`, its control on the lapp page and tests
  of all three (applied, refused, unchanged). The version of the last run (`[state]`) is of the data: a
  change of the data directory resets it only if the user says so, and `Lapp::remember_version` writes
  nothing for an instance started in another directory than the one in the decisions;
  the effective permissions are `LappUserSettings::effective_permissions` (docs/domain.md).
  Reading and writing these files (`LappManifestSettings::load`, `LappUserSettings::{load, save, update}`)
  and `LaplaceSettings::new` sit behind the `io` feature of `laplace-settings`, which the host
  enables, so that the crate builds for `wasm32-unknown-unknown` without `config`.
  The host registry is `LappsManager` (`crates/app/src/lapps.rs`, docs/architecture.md «Реестр
  лаппов»): manifest + user settings for every lapp, backends started at startup for
  `enabled && autoload` and lazily otherwise, `enabled` / backend / `invoke_back` checked before every
  call. The launcher is not in it: it is part of the platform, the name `laplace` is only reserved.
- `crates/app/Tauri.toml` — Tauri config. It is **compiled into the binary** by
  `tauri::generate_context!()`, so changing it requires a rebuild of `laplace`. The assets it
  embeds from `frontend-dist` are never used: `start` replaces them with none (`assets::NoAssets`), so
  `tauri://` serves nothing. Every window, the launcher included, is on a URI scheme of its own,
  `lapp-<name>://localhost` (`assets::lapp_url`; the launcher URL in `Tauri.toml` is the same), which
  gives each lapp its own origin and web storage on every platform. `start` registers the scheme of
  every registered lapp and of the launcher; its handler (`FsStoredAssets::respond`) reads from
  `platform.frontend_assets_root` and answers only the window of that lapp, its frontend from the root of
  its origin (`/<path>` is `<root>/<name>/<path>`) and the shared `/vendor/**`, never outside of
  them. The launcher window alone also gets its `index.html` at `/` and at any path without an
  extension that is no file (its pages are client-routed), and the lapp icons at `/.laplace/icons/<name>.png`. There is no lapp name in paths: the API of a lapp is `/api/...` and a frontend uses paths from
  the root (`/dist/…`, `/api`), so a lapp works under any name (`tests/fronts.rs` checks the examples).
  A lapp registered after startup would have no scheme until a restart. A lapp window navigates only within
  its own frontend (`on_navigation`, `assets::is_navigation_allowed`) and opens no new windows
  (`on_new_window`). The names `laplace` and `vendor` are reserved (`lapp::is_reserved`).
- External links (`crates/app/src/links.rs`): a lapp opens an `http(s)` address in the browser of the
  system, never in a window. The request comes by the `open_link` command
  (`laplace_front_api::link::open`) or by a link the window is denied (`on_new_window`,
  `on_navigation` → `links::open_denied`); in a lapp write an external link as a plain
  `<a href>` without `target="_blank"` — that goes through `on_navigation`, which every platform
  has, while `on_new_window` is not supported on Android and iOS; the host checks the front permission `open_links`
  (`Lapp::check_open_links`, read on every link — no stop, no reload), parses the address and,
  unless the user has unset `application.confirm_links` of the lapp, asks with a native dialog.
  `tauri-plugin-dialog` and `tauri-plugin-opener` are called from Rust only — no window is given
  their commands. The texts the host itself shows are the launcher strings, through `rust-i18n` as in
  the front (`crates/app/src/i18n.rs`): English built in from `crates/front/locales/en.toml`, other
  languages loaded from the deployed launcher locales once, at startup (a `OnceLock`, as in the
  front: no lock to give a text, a new language needs a restart); pass the
  language to `t!` explicitly (`locale = &state.lang.get()`), add a host string to the launcher
  locale files. What both halves share is `laplace-i18n`; each only gets the files its own way.
- Devices (`crates/app/src/devices.rs`): whatever a window asks the webview for goes through one
  handler of all the windows (`Builder::on_permission_request` → `devices::respond`). Only the
  microphone and the camera are given, each by its own front permission (`microphone`, `camera`;
  `devices::permission_of`) and only to the window of an enabled lapp that has it (`devices::decide`,
  `Lapp::check_device`, read on every request — no stop, no reload); the screen, the place and the
  notifications are denied to everybody, the launcher gets nothing. A refusal is only a warning of
  the log: the user is not told of it. On Linux `open_lapp` enables `enable-media-stream` of
  WebKitGTK for every lapp window (`webkit2gtk` is a dependency for that alone); on Android the
  manifest declares `RECORD_AUDIO`, `MODIFY_AUDIO_SETTINGS` and `CAMERA`; on macOS
  `crates/app/Info.plist` has `NSMicrophoneUsageDescription` and `NSCameraUsageDescription`.
  A new device is a new front permission and a new arm of `devices::permission_of`.
- `lapps/config/laplace.windows.json` — the windows as the user has left them (size, position,
  maximized, fullscreen), by window label; desktop only. `tauri-plugin-window-state` restores and
  follows them, `crates/app/src/windows.rs` adds what it does not do: the file is next to the user
  decisions (an absolute path given to the plugin), it is written when any window is closed, the
  cleaning window is not remembered, and the window of a removed lapp is forgotten — at startup
  (`forget_absent`, before the plugin reads the file) and, for a lapp removed in this run, when a
  window of its name is opened (`State::forgotten_windows`, `reset`). A lapp window is built hidden
  and shown on the main thread after the plugin has restored it.
- `crates/app/gen/android/app/src/main/assets/data/Laplace.toml` — the same platform config for the
  Android package, with paths relative to the data directory. It is unpacked once and never
  overwritten afterwards, so on a device the file the app reads is
  `Documents/Laplace/Laplace.toml`, which the user may edit. Its `platform.mobile` section is read
  on mobile only: `overwrite_existing_assets` (default `true`) lets the unpacking after an
  installation or update replace the data directory files that are already there; turned off, it
  only writes the ones missing from it.

## Frontend conventions

`main.js` for each app: `init()` the wasm module, register the htmx `client-router` extension,
render the shell with `render_root()`, insert it into `#root`, `htmx.process`, then `wasm.init()`.

`define_client_router_ext(htmx, client_api, server_api, router, preproc)` intercepts
`htmx:configRequest`: requests matching `client_api` (or *not* matching `server_api`) are
handed to the Rust `router`/`route` function instead of hitting the network. The launcher passes
`(null, "/api")` — everything is client-routed; echo passes `("/api", null)` — only its API
prefix is.

UI is written with `hypertext`'s `rsx!` macro plus `wingy-hypertext` components and class
constants. Several dependencies (`hypertext`, `iconic`, `wingy-hypertext*`) are pinned to git
branches in the workspace `Cargo.toml`.

## Style

- Rust 2024 edition, `resolver = "3"`.
- Formatting: `max_width = 120`, `group_imports = "StdExternalCrate"`,
  `imports_granularity = "Module"`, trailing comma after match blocks. **Nightly rustfmt only.**
- TOML: `taplo` per `.taplo.toml` (4-space indent, 120 cols, indented tables, dependency keys
  sorted alphabetically — keep `[workspace.dependencies]` sorted when adding entries).
- All workspace crates use `x = { workspace = true }` dependency inheritance; add new shared
  deps to `[workspace.dependencies]` first.
- Comments and doc comments: only where they add something the code does not say, and as short as
  possible — usually one line. No restating the code, no history of the change, no essays on
  alternatives; design reasoning belongs in `docs/` or the issue file.

## Known rough edges

- `NOTES.md` (Russian, gitignored) tracks open design questions — mobile bootstrap flow, README
  structure.
- The lapp frontends are packed into the APK twice: `tauri::generate_context!` embeds
  `frontend-dist` (`lapps/front/`) into the binary even though it is never served,
  and `android-assets` ships the same files as package assets.
- `laplace` does not compile while `lapps/front/` is missing — `generate_context!` requires
  `frontend-dist` to exist; CI creates it empty.
- Commands are restricted by hand, not by the Tauri ACL: every platform management command lives in
  `crates/app/src/api/laplace.rs` and calls `require_launcher` first — the launcher window is the one
  labelled `laplace` in `Tauri.toml`. A new management command must do the same.

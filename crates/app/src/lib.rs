use std::sync::{Arc, Mutex};

use laplace_settings::LaplaceSettings;
use laplace_settings::lapp::{EffectiveHosts, MAIN_NAME};
use papaya::HashSet;
use tauri::Manager as _;

use crate::assets::{FsStoredAssets, NoAssets};
use crate::lang::Lang;
use crate::lapps::manager::LappsGuard;
pub use crate::lapps::{Lapp, LappError, LappResult, LappState, LappsManager};

#[cfg(target_os = "android")]
pub mod android;
pub mod api;
pub mod assets;
pub mod csp;
pub mod database;
pub mod front;
pub mod lang;
pub mod lapps;
pub mod logging;
pub mod outgoing;
pub mod wasi;

pub struct State {
    pub lang: Lang,
    pub lapps: LappsManager,
    /// The frontend assets the lapp schemes serve.
    pub assets: Arc<FsStoredAssets>,
    /// The archive the launcher has inspected last, kept until it is installed: so what is
    /// installed is what the user has seen.
    pub pending_lar: Mutex<Option<PendingLar>>,
    /// The names of the lapps whose schemes are registered in this run. A scheme cannot be taken
    /// back, nor registered twice: the one of a removed lapp stays and serves the next lapp of the
    /// name.
    pub schemes: HashSet<String>,
}

pub struct PendingLar {
    pub file_name: String,
    pub content: Vec<u8>,
}

impl State {
    pub fn new(lang: Lang, lapps: LappsManager, assets: Arc<FsStoredAssets>) -> Self {
        let schemes = lapps.guard().names().chain([MAIN_NAME]).map(str::to_owned).collect();
        Self {
            lang,
            lapps,
            assets,
            pending_lar: Default::default(),
            schemes,
        }
    }

    pub fn lapps(&self) -> LappsGuard<'_> {
        self.lapps.guard()
    }

    /// Whether the scheme of the lapp `lapp_name` is still to be registered: true once for a name.
    pub fn claim_scheme(&self, lapp_name: &str) -> bool {
        self.schemes.pin().insert(lapp_name.to_owned())
    }

    /// The `Content-Security-Policy` of the window of `lapp_name`: of a lapp of the registry, or of
    /// the launcher, which is not in it and needs nothing external. None for any other name — a
    /// removed lapp, whose scheme is still registered.
    pub fn window_csp(&self, lapp_name: &str) -> Option<String> {
        match self.lapps().lapp(lapp_name) {
            Some(lapp) => Some(lapp.csp(lapp_name)),
            None if lapp_name == MAIN_NAME => {
                Some(csp::policy(lapp_name, &Default::default(), &EffectiveHosts::default()))
            },
            None => None,
        }
    }
}

/// Answers a request of the scheme of the lapp `lapp_name` off the main thread.
fn respond_asset<R: tauri::Runtime>(
    lapp_name: &str,
    assets: &Arc<FsStoredAssets>,
    ctx: tauri::UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let (lapp_name, assets) = (lapp_name.to_owned(), assets.clone());
    let webview_label = ctx.webview_label().to_owned();
    let app = ctx.app_handle().clone();

    tauri::async_runtime::spawn_blocking(move || {
        let response = match app.state::<State>().window_csp(&lapp_name) {
            Some(csp) => assets.respond(&lapp_name, &webview_label, &request, &csp),
            None => {
                log::warn!("Lapp '{lapp_name}' is not registered: its scheme serves nothing");
                assets::status(tauri::http::StatusCode::FORBIDDEN)
            },
        };
        responder.respond(response)
    });
}

/// Registers the scheme of the lapp `lapp_name`, installed while the platform runs: a plugin is the
/// way to add a scheme after the application is built. The windows opened after it get the scheme.
pub fn register_lapp_scheme(app: &tauri::AppHandle, lapp_name: &str) -> tauri::Result<()> {
    let state = app.state::<State>();

    // The scheme of a lapp removed in this run is still there, and serves this one.
    if !state.claim_scheme(lapp_name) {
        return Ok(());
    }

    let assets = state.assets.clone();
    let scheme = assets::lapp_scheme(lapp_name);
    let lapp_name = lapp_name.to_owned();
    // A plugin name is static; the plugins of the lapps installed in a run are few.
    let plugin_name: &'static str = Box::leak(format!("scheme-{scheme}").into_boxed_str());

    app.plugin(
        tauri::plugin::Builder::<tauri::Wry>::new(plugin_name)
            .register_asynchronous_uri_scheme_protocol(scheme, move |ctx, request, responder| {
                respond_asset(&lapp_name, &assets, ctx, request, responder)
            })
            .build(),
    )
}

pub fn run_desktop(settings: LaplaceSettings) {
    log::info!("Run");
    // What a failed installation of a lapp has left is finished or undone first.
    lapps::install::recover(&[&settings.lapps.back_root, &settings.platform.frontend_assets_root]);

    let lang = Lang::new(settings.platform.lang, Some(settings.lapps.user_config_path(MAIN_NAME)));
    let lapps = LappsManager::load(settings.lapps);

    start(lang, lapps, FsStoredAssets::new(settings.platform.frontend_assets_root))
}

/// Mobile entry point called by the generated Android project.
///
/// A mobile package has no CLI and nothing readable as files next to the binary: `Laplace.toml`,
/// the lapp frontends and the lapp backends live in the data directory that
/// [`android::prepare_data_dir`] picks and fills from the package assets. Everything the settings
/// point at is therefore relative to that directory.
#[cfg(target_os = "android")]
#[tauri::mobile_entry_point]
pub fn run_mobile() {
    // Logging is set up from the settings in the data directory, so until then failures are only
    // reported by the panic itself, which `tao` forwards to logcat under the `RustStdoutStderr` tag.
    let data = android::prepare_data_dir().expect("Failed to prepare the data directory");

    let mut settings = LaplaceSettings::new(data.config_path()).expect("Settings should be configured");
    settings.platform.frontend_assets_root = data.path.join(&settings.platform.frontend_assets_root);
    settings.lapps.back_root = data.path.join(&settings.lapps.back_root);
    settings.lapps.config_root = data.path.join(&settings.lapps.config_root);
    settings.lapps.data_root = data.path.join(&settings.lapps.data_root);

    logging::init_mobile(&settings.log);
    log::info!(
        "Run mobile: {} data directory '{}', unpacked {} files ({} bytes)",
        if data.shared { "shared" } else { "sandbox" },
        data.path.display(),
        data.unpacked_files,
        data.unpacked_bytes,
    );
    for warning in &data.warnings {
        log::warn!("{warning}");
    }

    // What a failed installation of a lapp has left is finished or undone first.
    lapps::install::recover(&[&settings.lapps.back_root, &settings.platform.frontend_assets_root]);
    let lapps = LappsManager::load(&settings.lapps);

    start(
        Lang::new(settings.platform.lang, Some(settings.lapps.user_config_path(MAIN_NAME))),
        lapps,
        FsStoredAssets::new(settings.platform.frontend_assets_root),
    )
}

/// Builds and runs the Tauri application.
///
/// The windows get their frontends from `assets` through the scheme of their lapp
/// ([`assets::lapp_scheme`]); the assets embedded at compile time by [`tauri::generate_context`] are
/// replaced with none.
fn start(lang: Lang, lapps: LappsManager, assets: FsStoredAssets) {
    let mut context = tauri::generate_context!();
    context.set_assets(Box::new(NoAssets));

    let assets = Arc::new(assets);
    let mut builder = tauri::Builder::default();

    {
        let lapps_guard = lapps.guard();
        for lapp_name in lapps_guard.names().chain([MAIN_NAME]) {
            let lapp_name = lapp_name.to_owned();
            let assets = assets.clone();

            builder = builder.register_asynchronous_uri_scheme_protocol(
                assets::lapp_scheme(&lapp_name),
                move |ctx, request, responder| respond_asset(&lapp_name, &assets, ctx, request, responder),
            );
        }
    }

    builder
        .manage(State::new(lang, lapps, assets))
        .invoke_handler(tauri::generate_handler![
            api::laplace::get_lang,
            api::laplace::set_lang,
            api::laplace::get_lapps,
            api::laplace::update_lapp,
            api::laplace::open_lapp,
            api::laplace::stop_lapp,
            api::laplace::inspect_lar,
            api::laplace::install_lar,
            api::laplace::removal_info,
            api::laplace::remove_lapp,
            api::http::handle_http,
            api::http::request_lapp,
            api::channel::subscribe,
            api::channel::send_to_back,
        ])
        .run(context)
        .expect("error while running tauri application");
}

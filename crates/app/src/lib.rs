use std::sync::{Arc, Mutex};

use laplace_domain::lapp::name::ReservedLappName;
use laplace_settings::LaplaceSettings;
use laplace_settings::lapp::EffectiveHosts;
use papaya::HashSet;
use tauri::Manager as _;

use crate::assets::{FsStoredAssets, NoAssets};
use crate::lang::Lang;
use crate::lapps::webdata;
pub use crate::lapps::{Lapp, LappEntry, LappError, LappResult, LappState, LappsManager};

#[cfg(target_os = "android")]
pub mod android;
pub mod api;
pub mod assets;
pub mod csp;
pub mod database;
pub mod devices;
pub mod front;
pub mod i18n;
pub mod lang;
pub mod lapps;
pub mod links;
pub mod logging;
pub mod outgoing;
pub mod wasi;
#[cfg(not(target_os = "android"))]
pub mod windows;

// The strings of the host are those of the launcher: English built in, and the other languages
// loaded at run time (`i18n`).
rust_i18n::i18n!(
    "../front/locales",
    fallback = "en",
    backend = laplace_i18n::LoadedLocales
);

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
    /// The cleanings of the origins of the lapps that are gone, by their names: where the cleaning
    /// window of a name reports to.
    pub cleanings: Mutex<std::collections::HashMap<String, std::sync::mpsc::Sender<Vec<String>>>>,
    /// The links the lapps are opening in the browser.
    pub links: links::Links,
    /// The lapps removed in this run: what is remembered of the window of such a name is of the lapp
    /// that is gone (`windows`).
    #[cfg(not(target_os = "android"))]
    pub forgotten_windows: Mutex<std::collections::HashSet<String>>,
}

pub struct PendingLar {
    pub file_name: String,
    pub content: Vec<u8>,
}

impl State {
    pub fn new(lang: Lang, lapps: LappsManager, assets: Arc<FsStoredAssets>) -> Self {
        // The leftovers too: their origins are cleaned through their schemes.
        let schemes = lapps
            .registred_lapp_names()
            .into_iter()
            .map(Into::into)
            .chain([ReservedLappName::LAUNCHER.to_owned()])
            .chain(lapps.web_data_leftovers())
            .collect();

        Self {
            lang,
            lapps,
            assets,
            pending_lar: Default::default(),
            schemes,
            cleanings: Default::default(),
            links: Default::default(),
            #[cfg(not(target_os = "android"))]
            forgotten_windows: Default::default(),
        }
    }

    /// Whether the scheme of the lapp `lapp_name` is still to be registered: true once for a name.
    pub fn claim_scheme(&self, lapp_name: &str) -> bool {
        self.schemes.pin().insert(lapp_name.to_owned())
    }

    /// The `Content-Security-Policy` of the window of `lapp_name`: of a lapp of the registry, or of
    /// the launcher, which is not in it and needs nothing external. None for any other name — a
    /// removed lapp, whose scheme is still registered.
    pub fn window_csp(&self, lapp_name: &str) -> Option<String> {
        match self.lapps.get_entry(lapp_name) {
            Some(lapp) => Some(lapp.lapp().csp()),
            None if ReservedLappName::check_launcher(lapp_name) => {
                Some(csp::policy(lapp_name, &Default::default(), &EffectiveHosts::default()))
            },
            None => None,
        }
    }

    /// What the launcher shows of the lapp `entry`, with what is on the disk next to it: whether
    /// it has a frontend and an icon.
    pub fn lapp_info(&self, entry: &LappEntry) -> laplace_settings::lapp::LappInfo {
        self.with_files(self.lapps.info(entry))
    }

    /// `info` of a lapp with what is on the disk next to it.
    pub fn with_files(&self, mut info: laplace_settings::lapp::LappInfo) -> laplace_settings::lapp::LappInfo {
        info.has_frontend = self
            .assets
            .root()
            .join(info.name.as_str())
            .join(&assets::START_PAGE[1..])
            .is_file();
        info.has_icon = self.lapps.icon_path(&info.name).is_file();
        info
    }

    /// The registered lapps as the launcher shows them, by name.
    pub fn lapps_info(&self) -> Vec<laplace_settings::lapp::LappInfo> {
        self.lapps
            .lapps()
            .into_iter()
            .map(|info| self.with_files(info))
            .collect()
    }

    /// The response of the scheme of the lapp `lapp_name` to a request of the window
    /// `webview_label`: the frontend of a lapp of the registry or of the launcher to its own
    /// window; the cleaning page to the cleaning window of a name that is no lapp — a removed one,
    /// whose scheme is still registered; nothing to anything else.
    pub fn asset_response(
        &self,
        lapp_name: &str,
        webview_label: &str,
        request: &tauri::http::Request<Vec<u8>>,
    ) -> tauri::http::Response<Vec<u8>> {
        let path = request.uri().path();

        if let Some(csp) = self.window_csp(lapp_name) {
            if webview_label == lapp_name {
                // The icons of the lapps are at the origin of the launcher, for its window only.
                if ReservedLappName::check_launcher(lapp_name)
                    && let Some(name) = assets::icon_lapp_name(path)
                {
                    return match self.lapps.get_entry(name) {
                        Some(lapp) => assets::icon_response(&self.lapps.icon_path(lapp.name().as_str()), &csp),
                        None => assets::status(tauri::http::StatusCode::NOT_FOUND),
                    };
                }

                if path == webdata::SCRIPT_PATH {
                    return webdata::script(&csp);
                }

                // The window of a lapp whose decisions say so starts with the cleaning page, once:
                // a lapp put in place without decisions, or installed with that choice. The page
                // clears what a window has kept at the origin and goes on to the start page.
                if path == assets::START_PAGE
                    && self
                        .lapps
                        .get_entry(lapp_name)
                        .is_some_and(|lapp| lapp.lapp().take_clean_web_data())
                {
                    log::info!("The window of lapp '{lapp_name}' clears the data of its origin first");
                    return webdata::page(&csp, true);
                }
            }
            return self.assets.respond(lapp_name, webview_label, request, &csp);
        }

        if webdata::cleaned_name(webview_label) == Some(lapp_name) {
            let csp = csp::policy(lapp_name, &Default::default(), &EffectiveHosts::default());
            return match path {
                assets::START_PAGE => webdata::page(&csp, false),
                webdata::SCRIPT_PATH => webdata::script(&csp),
                _ => assets::status(tauri::http::StatusCode::NOT_FOUND),
            };
        }

        log::warn!("Lapp '{lapp_name}' is not registered: its scheme serves nothing to '{webview_label}'");
        assets::status(tauri::http::StatusCode::FORBIDDEN)
    }
}

/// Answers a request of the scheme of the lapp `lapp_name` off the main thread.
fn respond_asset<R: tauri::Runtime>(
    lapp_name: &str,
    ctx: tauri::UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let lapp_name = lapp_name.to_owned();
    let webview_label = ctx.webview_label().to_owned();
    let app = ctx.app_handle().clone();

    tauri::async_runtime::spawn_blocking(move || {
        responder.respond(
            app.state::<State>()
                .asset_response(&lapp_name, &webview_label, &request),
        )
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

    let scheme = assets::lapp_scheme(lapp_name);
    let lapp_name = lapp_name.to_owned();
    // A plugin name is static; the plugins of the lapps installed in a run are few.
    let plugin_name: &'static str = Box::leak(format!("scheme-{scheme}").into_boxed_str());

    app.plugin(
        tauri::plugin::Builder::<tauri::Wry>::new(plugin_name)
            .register_asynchronous_uri_scheme_protocol(scheme, move |ctx, request, responder| {
                respond_asset(&lapp_name, ctx, request, responder)
            })
            .build(),
    )
}

pub fn run_desktop(settings: LaplaceSettings) {
    log::info!("Run");
    // What a failed installation of a lapp has left is finished or undone first.
    lapps::install::recover(&[&settings.lapps.back_root, &settings.platform.frontend_assets_root]);

    let lang = Lang::new(
        settings.platform.lang,
        Some(settings.lapps.user_config_path(ReservedLappName::LAUNCHER)),
    );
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
    let lapps = LappsManager::load(settings.lapps.clone());

    start(
        Lang::new(
            settings.platform.lang,
            Some(settings.lapps.user_config_path(ReservedLappName::LAUNCHER)),
        ),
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

    i18n::load(assets.root());
    let assets = Arc::new(assets);
    let mut builder = tauri::Builder::default();

    // The windows are opened as they were closed, those of the lapps that are there.
    #[cfg(not(target_os = "android"))]
    {
        let path = windows::state_path(&lapps.settings().config_root);
        let known = lapps.registred_lapp_names();
        let is_known =
            |label: &str| label == ReservedLappName::LAUNCHER || known.iter().any(|name| name.as_ref() == label);
        match windows::forget_absent(&path, is_known) {
            Ok(0) => {},
            Ok(forgotten) => log::info!("Forgotten the windows of {forgotten} lapps that are gone"),
            Err(err) => log::warn!("The remembered windows '{}' are not checked: {err}", path.display()),
        }
        builder = builder.plugin(windows::plugin(&path)).on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                windows::save(window.app_handle());
            }
        });
    }

    let state = State::new(lang, lapps, assets);
    {
        // The lapps, the launcher and the names whose origins are still to be cleaned.
        for lapp_name in state.schemes.pin().iter() {
            let lapp_name = lapp_name.to_owned();

            builder = builder.register_asynchronous_uri_scheme_protocol(
                assets::lapp_scheme(&lapp_name),
                move |ctx, request, responder| respond_asset(&lapp_name, ctx, request, responder),
            );
        }
    }

    builder
        // The host alone asks the user and opens the browser: no window is given their commands,
        // and a link of a page is not opened by the plugin itself.
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .manage(state)
        // Every window: the launcher and the cleaning ones get nothing.
        .on_permission_request(|webview, kind| {
            devices::respond(&webview.app_handle().state::<State>(), webview.label(), kind)
        })
        .invoke_handler(tauri::generate_handler![
            api::laplace::get_lang,
            api::laplace::set_lang,
            api::laplace::get_lapps,
            api::laplace::update_lapp,
            api::laplace::data_dir_info,
            api::laplace::open_lapp,
            api::laplace::open_link,
            api::laplace::start_lapp,
            api::laplace::stop_lapp,
            api::laplace::terminate_lapp,
            api::laplace::inspect_lar,
            api::laplace::install_lar,
            api::laplace::removal_info,
            api::laplace::remove_lapp,
            api::laplace::web_data_leftovers,
            api::laplace::clean_web_data,
            api::laplace::web_data_cleaned,
            api::http::handle_http,
            api::http::request_lapp,
            api::channel::subscribe,
            api::channel::send_to_back,
        ])
        .run(context)
        .expect("error while running tauri application");
}

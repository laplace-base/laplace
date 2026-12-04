use std::sync::Arc;

use laplace_settings::LaplaceSettings;
use laplace_settings::lapp::{EffectiveHosts, MAIN_NAME};
use tauri::Manager as _;

use crate::assets::{FsStoredAssets, NoAssets};
use crate::lang::Lang;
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
}

pub fn run_desktop(settings: LaplaceSettings) {
    log::info!("Run");
    let lapps = LappsManager::load(&settings.lapps);

    start(
        Lang::new(settings.platform.lang, Some(settings.lapps.user_config_path(MAIN_NAME))),
        lapps,
        FsStoredAssets::new(settings.platform.frontend_assets_root),
    )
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

    for lapp_name in lapps.names().chain([MAIN_NAME]) {
        let lapp_name = lapp_name.to_owned();
        let assets = assets.clone();

        builder = builder.register_asynchronous_uri_scheme_protocol(
            assets::lapp_scheme(&lapp_name),
            move |ctx, request, responder| {
                let (lapp_name, assets) = (lapp_name.clone(), assets.clone());
                let webview_label = ctx.webview_label().to_owned();
                let app = ctx.app_handle().clone();

                tauri::async_runtime::spawn_blocking(move || {
                    // The launcher is not in the registry and needs nothing external.
                    let csp = app.state::<State>().lapps.lapp(&lapp_name).map_or_else(
                        || csp::policy(&lapp_name, &Default::default(), &EffectiveHosts::default()),
                        |lapp| lapp.csp(&lapp_name),
                    );
                    responder.respond(assets.respond(&lapp_name, &webview_label, &request, &csp))
                });
            },
        );
    }

    builder
        .manage(State { lang, lapps })
        .invoke_handler(tauri::generate_handler![
            api::laplace::get_lang,
            api::laplace::set_lang,
            api::laplace::get_lapps,
            api::laplace::update_lapp,
            api::laplace::open_lapp,
            api::laplace::stop_lapp,
            api::http::handle_http,
            api::http::request_lapp,
            api::channel::subscribe,
            api::channel::send_to_back,
        ])
        .run(context)
        .expect("error while running tauri application");
}

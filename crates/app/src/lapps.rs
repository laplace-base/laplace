use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError};
use std::time::Duration;

use anyhow::bail;
use laplace_settings::laplace::LappsSettings;
use laplace_settings::lapp::access::{BackPermission, FrontPermission};
use laplace_settings::lapp::{LappInfo, LappManifestSettings, LappUserSettings};
use wasmtime::component::{Component, ComponentExportIndex, Instance, Linker};
use wasmtime::error::Context;
use wasmtime::{Engine, Store, StoreLimitsBuilder};

use crate::api::http::{Back, BackPre, Request, Response};
use crate::database;
use crate::front::FrontSlot;
pub use crate::lapps::error::{LappError, LappResult};
use crate::lapps::manager::InstanceLimits;
pub use crate::lapps::manager::LappsManager;
use crate::outgoing::HttpAccess;
use crate::wasi::{InstanceContext, WasiStates};

pub mod error;
pub mod install;
pub mod manager;
pub mod webdata;

/// The export every backend has (`wit/handler.wit`). The version is part of the export name, and
/// there is no semver matching of exports: a backend built for another version is not linked.
const HANDLER_INTERFACE: &str = "laplace:lapp/handler@0.1.0";

/// The export of the optional `init` (`wit/lifecycle.wit`).
const LIFECYCLE_INTERFACE: &str = "laplace:lapp/lifecycle@0.1.0";

/// The export of the optional `on-message` (`wit/front.wit`).
const FRONT_HANDLER_INTERFACE: &str = "laplace:lapp/front-handler@0.1.0";

/// A lapp backend compiled and linked.
#[derive(Clone)]
struct Compiled {
    pre: BackPre<WasiStates>,
    /// The `init` of the backend, if it exports one.
    init: Option<ComponentExportIndex>,
    /// The `on-message` of the backend, if it exports one.
    on_message: Option<ComponentExportIndex>,
}

/// A registered lapp.
pub struct Lapp {
    manifest_settings: LappManifestSettings,
    user_settings: RwLock<LappUserSettings>,
    user_config_path: PathBuf,
    back_path: Option<PathBuf>,
    compiled: Mutex<Option<Compiled>>,
    instance: Mutex<Option<LappState>>,
    /// The window subscribed to the messages of the backend; it outlives the instances.
    front: FrontSlot,
}

impl Lapp {
    pub fn new(
        manifest_settings: LappManifestSettings,
        user_settings: LappUserSettings,
        user_config_path: PathBuf,
        back_path: Option<PathBuf>,
    ) -> Self {
        Self {
            manifest_settings,
            user_settings: RwLock::new(user_settings),
            user_config_path,
            back_path,
            compiled: Mutex::new(None),
            instance: Mutex::new(None),
            front: FrontSlot::default(),
        }
    }

    pub fn read(settings: &LappsSettings, name: &str, lapp_dir: &Path) -> LappResult<Self> {
        let path = settings.manifest_path(name);
        let manifest_settings =
            LappManifestSettings::load(name, &path).map_err(|error| LappError::Manifest { path, error })?;

        let path = settings.user_config_path(name);
        match LappUserSettings::load(&path, &manifest_settings) {
            Ok(user_settings) => {
                // The record is the truth about the lapp installed; the manifest can be edited.
                if let Some(install) = &user_settings.install
                    && install.id != manifest_settings.application.id
                {
                    log::warn!(
                        "Lapp '{name}' is installed as {:?}, but its manifest says {:?}",
                        install.id,
                        manifest_settings.application.id
                    );
                }

                let back_path = LappState::back_path(lapp_dir);
                Ok(Self::new(
                    manifest_settings,
                    user_settings,
                    path,
                    back_path.exists().then_some(back_path),
                ))
            },
            Err(error) => Err(LappError::UserSettings { path, error }),
        }
    }

    /// The title of the lapp window: the user's one, else the manifest one, else the lapp name.
    pub fn title(&self, name: &str) -> String {
        [self.user_settings_read().title(), self.manifest_settings.title()]
            .into_iter()
            .find(|title| !title.is_empty())
            .unwrap_or(name)
            .to_owned()
    }

    pub fn user_settings_read(&self) -> RwLockReadGuard<'_, LappUserSettings> {
        self.user_settings.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn user_settings_write(&self) -> RwLockWriteGuard<'_, LappUserSettings> {
        self.user_settings.write().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn has_backend(&self) -> bool {
        self.back_path.is_some()
    }

    /// Does not wait for a call in progress: a busy instance is running.
    pub fn is_running(&self) -> bool {
        match self.instance.try_lock() {
            Ok(instance) => instance.is_some(),
            Err(TryLockError::Poisoned(err)) => err.into_inner().is_some(),
            Err(TryLockError::WouldBlock) => true,
        }
    }

    pub fn info(&self, name: &str) -> LappInfo {
        let user_settings = self.user_settings_read().clone();
        LappInfo {
            name: name.into(),
            manifest_settings: self.manifest_settings.clone(),
            has_backend: self.back_path.is_some(),
            is_running: self.is_running(),
            publisher_fingerprint: user_settings
                .install
                .as_ref()
                .and_then(|install| laplace_lar::fingerprint_of_hex(install.publisher.as_deref()?)),
            user_settings,
        }
    }

    /// The `Content-Security-Policy` of the window of the lapp, by its current effective permissions.
    pub fn csp(&self, name: &str) -> String {
        let user_settings = self.user_settings_read();
        let permissions = user_settings.effective_permissions(&self.manifest_settings);
        let hosts = user_settings.effective_http_hosts(&self.manifest_settings);
        crate::csp::policy(name, &permissions, &hosts.front)
    }

    /// What a new instance of the backend is given, by the current user settings.
    fn instance_context(&self, name: &str, data_root: &Path) -> anyhow::Result<InstanceContext> {
        let user_settings = self.user_settings_read();
        let data_dir = user_settings.data_dir(data_root, name);
        let database_path = database::database_path(&data_dir, self.manifest_settings.database().path())?;

        let permissions = user_settings.effective_permissions(&self.manifest_settings).back;
        let back_http = &self.manifest_settings.required.network.http.back;
        let http = HttpAccess {
            lapp_name: name.into(),
            permitted: permissions.contains(&BackPermission::Http),
            hosts: user_settings.effective_http_hosts(&self.manifest_settings).back,
            timeout: Duration::from_millis(back_http.timeout_ms),
        };

        let invoke_back = user_settings
            .effective_permissions(&self.manifest_settings)
            .front
            .contains(&FrontPermission::InvokeBack);

        Ok(InstanceContext {
            permissions,
            data_dir,
            database_path,
            http,
            front: self.front.clone(),
            invoke_back,
        })
    }

    /// The version the lapp last ran with, if it is known and not the one of the manifest.
    fn previous_version(&self) -> Option<String> {
        let version = &self.user_settings_read().application.app.version;
        (!version.is_empty() && *version != self.manifest_settings.application.version).then(|| version.clone())
    }

    /// Remembers in the user settings that the lapp has run with the version of its manifest.
    fn remember_version(&self) {
        let version = &self.manifest_settings.application.version;
        if self.user_settings_read().application.app.version == *version {
            return;
        }

        let mut user_settings = self.user_settings_write();
        user_settings.application.app.version = version.clone();

        if let Err(err) = user_settings.save(&self.user_config_path) {
            log::warn!(
                "Failed to save the version of lapp '{}' to '{}': {err}",
                self.manifest_settings.lapp_name,
                self.user_config_path.display()
            );
        }
    }

    /// Whether the page the window of the lapp loads now is to clear what is kept at its origin:
    /// true once, the decision is unset and saved.
    pub fn take_clean_web_data(&self) -> bool {
        if !self.user_settings_read().application.clean_web_data {
            return false;
        }

        let mut user_settings = self.user_settings_write();
        user_settings.application.clean_web_data = false;
        if let Err(err) = user_settings.save(&self.user_config_path) {
            log::warn!(
                "Failed to save the decisions of lapp '{}' to '{}': {err}",
                self.manifest_settings.lapp_name,
                self.user_config_path.display()
            );
        }
        true
    }

    fn is_startup_active(&self) -> bool {
        self.manifest_settings
            .is_lapp_startup_active(&self.user_settings_read())
    }

    // Whether the frontend of the lapp may call its backend.
    fn check_invoke_back(&self, name: &str) -> LappResult<()> {
        let user_settings = self.user_settings_read();

        if !user_settings.enabled() {
            return Err(LappError::NotEnabled(name.into()));
        }

        if !self.has_backend() {
            return Err(LappError::NoBackend(name.into()));
        }

        if !user_settings
            .effective_permissions(&self.manifest_settings)
            .front
            .contains(&FrontPermission::InvokeBack)
        {
            return Err(LappError::PermissionDenied {
                name: name.into(),
                permission: FrontPermission::InvokeBack.into(),
            });
        }
        Ok(())
    }

    /// The compiled backend, compiled from `back_path` on the first call; a failure is not kept.
    fn compiled(
        &self,
        engine: &Engine,
        linker: &Linker<WasiStates>,
        back_path: &Path,
    ) -> anyhow::Result<MutexGuard<'_, Option<Compiled>>> {
        let mut compiled = self.compiled.lock().unwrap_or_else(PoisonError::into_inner);

        if compiled.is_none() {
            let component = Component::from_file(engine, back_path)
                .with_context(|| format!("Component file '{}' not found", back_path.display()))?;
            if component.get_export_index(None, HANDLER_INTERFACE).is_none() {
                bail!("The backend is built for another contract: it does not export '{HANDLER_INTERFACE}'");
            }

            let export = |interface, function| {
                component
                    .get_export_index(None, interface)
                    .and_then(|interface| component.get_export_index(Some(&interface), function))
            };

            let init = export(LIFECYCLE_INTERFACE, "init");
            let on_message = export(FRONT_HANDLER_INTERFACE, "on-message");
            let pre = BackPre::new(linker.instantiate_pre(&component)?).context("Failed to link the back world")?;

            *compiled = Some(Compiled { pre, init, on_message });
        }

        Ok(compiled)
    }

    // A poisoned lock only means that a call has panicked while holding it, which must not make
    // the lapp unreachable for good: its instance reports by itself whether it is still usable.
    fn lock_instance(&self) -> MutexGuard<'_, Option<LappState>> {
        self.instance.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[allow(dead_code)]
pub struct LappState {
    name: String,
    store: Store<WasiStates>,
    instance: Instance,
    back_instance: Back,
    /// The `on-message` export of the backend, if any.
    on_message: Option<ComponentExportIndex>,
}

impl LappState {
    pub fn back_path(root_path: impl AsRef<Path>) -> PathBuf {
        root_path.as_ref().join("back.wasm")
    }

    /// A new instance of the compiled backend `pre`; the lapp settings are not its concern.
    fn new(
        engine: &Engine,
        name: String,
        pre: &BackPre<WasiStates>,
        context: InstanceContext,
        limits: &InstanceLimits,
    ) -> anyhow::Result<Self> {
        let mut states = WasiStates::new(&name, context)?;
        states.limits = StoreLimitsBuilder::new().memory_size(limits.memory_limit_bytes).build();

        let mut store = Store::new(engine, states);
        store.limiter(|states| &mut states.limits);
        store.set_epoch_deadline(limits.deadline_ticks());
        store.data().deadline.set(limits.call_deadline());

        let instance = pre
            .instance_pre()
            .instantiate(&mut store)
            .context("Failed to instantiate the component")?;
        let back_instance = Back::new(&mut store, &instance).context("Failed to instantiate the back world")?;

        Ok(Self {
            name,
            store,
            instance,
            back_instance,
            on_message: None,
        })
    }

    /// Calls the `on-message` export `on_message` with a message of the frontend.
    fn on_message(
        &mut self,
        on_message: ComponentExportIndex,
        message: &[u8],
        limits: &InstanceLimits,
    ) -> wasmtime::Result<()> {
        self.start_call(limits);
        let on_message = self
            .instance
            .get_typed_func::<(&[u8],), ()>(&mut self.store, on_message)
            .context("Failed to get the on-message function")?;
        let result = on_message.call(&mut self.store, (message,));
        self.store.data().flush_output();
        result
    }

    /// Calls the `init` export `init`: a trap is the outer error, a refusal of the backend the inner one.
    fn init(
        &mut self,
        init: ComponentExportIndex,
        previous_version: Option<&str>,
        limits: &InstanceLimits,
    ) -> wasmtime::Result<Result<(), String>> {
        self.start_call(limits);
        let init = self
            .instance
            .get_typed_func::<(Option<&str>,), (Result<(), String>,)>(&mut self.store, init)
            .context("Failed to get the init function")?;
        let result = init.call(&mut self.store, (previous_version,));
        self.store.data().flush_output();
        Ok(result?.0)
    }

    /// The deadlines of a call: the epoch one of the backend code, and that of its database
    /// statements, which the epoch does not interrupt.
    fn start_call(&mut self, limits: &InstanceLimits) {
        self.store.set_epoch_deadline(limits.deadline_ticks());
        self.store.data().deadline.set(limits.call_deadline());
    }

    fn http_handle(&mut self, request: &Request, limits: &InstanceLimits) -> wasmtime::Result<Response> {
        self.start_call(limits);
        let response = self
            .back_instance
            .laplace_lapp_handler()
            .call_handle(&mut self.store, request)
            .context("Failed to call http::handle function");
        self.store.data().flush_output();
        response
    }
}

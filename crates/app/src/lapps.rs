use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

use anyhow::bail;
use laplace_domain::lapp::name::LappName;
use laplace_settings::laplace::LappsSettings;
use laplace_settings::lapp::access::{BackPermission, FrontPermission};
use laplace_settings::lapp::{BackState, LappInfo, LappManifestSettings, LappUserSettings};
use wasmtime::component::{Component, ComponentExportIndex, Instance, Linker};
use wasmtime::error::Context;
use wasmtime::{Engine, Store, StoreLimitsBuilder};

use crate::api::http::{Back, BackPre, Request, Response};
use crate::database::{self, CallInterrupt};
use crate::front::FrontSlot;
use crate::lapps::actor::{BackHandle, BackStatus};
pub use crate::lapps::error::{LappError, LappResult};
pub use crate::lapps::manager::LappsManager;
use crate::outgoing::HttpAccess;
use crate::wasi::{InstanceContext, WasiStates};

pub mod actor;
pub mod data_dir;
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
pub(crate) struct Compiled {
    pre: BackPre<WasiStates>,
    /// The `init` of the backend, if it exports one.
    init: Option<ComponentExportIndex>,
    /// The `on-message` of the backend, if it exports one.
    on_message: Option<ComponentExportIndex>,
}

/// A lapp of the registry: the lapp and the way to its backend, apart from each other. The actor
/// of the backend has the lapp but not the entry, so that the senders of the handle are held only
/// by those who hold the entry: with the last of them gone the queue closes and the actor ends.
pub struct LappEntry {
    lapp: Arc<Lapp>,
    /// The way to the backend, for a lapp that has one.
    back: Option<BackHandle>,
}

impl LappEntry {
    pub(crate) fn new(lapp: Arc<Lapp>, back: Option<BackHandle>) -> Self {
        Self { lapp, back }
    }

    pub fn lapp(&self) -> &Arc<Lapp> {
        &self.lapp
    }

    pub fn name(&self) -> LappName {
        self.lapp.name()
    }

    /// The way to the backend of the lapp.
    pub(crate) fn back(&self) -> LappResult<&BackHandle> {
        self.back.as_ref().ok_or_else(|| LappError::NoBackend(self.name()))
    }

    pub(crate) fn back_handle(&self) -> Option<&BackHandle> {
        self.back.as_ref()
    }

    /// What the backend is doing, as its actor tells; stopped without a backend.
    pub fn back_status(&self) -> BackStatus {
        self.back.as_ref().map(BackHandle::status).unwrap_or_default()
    }

    /// Whether the backend has an instance, or is getting one.
    pub fn is_running(&self) -> bool {
        self.back_status().state != BackState::Stopped
    }

    /// Whether a stop of the backend waits for the calls before it.
    pub fn is_stopping(&self) -> bool {
        self.back_status().stopping
    }

    /// What the launcher shows of the lapp, whose data is in `data_root` by default.
    pub fn info(&self, data_root: &Path) -> LappInfo {
        let user_settings = self.lapp.user_settings_read().clone();
        let status = self.back_status();
        LappInfo {
            name: self.lapp.name.into(),
            manifest_settings: self.lapp.manifest_settings.clone(),
            has_backend: self.lapp.has_backend(),
            is_running: status.state != BackState::Stopped,
            back_state: status.state,
            busy_ms: status.busy_since.map(|since| since.elapsed().as_millis() as u64),
            is_stopping: status.stopping,
            publisher_fingerprint: user_settings
                .install
                .as_ref()
                .and_then(|install| laplace_lar::fingerprint_of_hex(install.publisher.as_deref()?)),
            data_dir: user_settings.data_dir(data_root, self.lapp.name),
            user_settings,
            // What is on the disk next to the lapp is told by `State::lapp_info`.
            has_frontend: false,
            has_icon: false,
        }
    }
}

/// A registered lapp: what is shared of it by the registry and the actor of its backend.
pub struct Lapp {
    name: LappName,
    /// What the author asks for.
    manifest_settings: LappManifestSettings,
    user_settings: RwLock<LappUserSettings>,
    user_config_path: PathBuf,
    back_path: Option<PathBuf>,
    /// The window subscribed to the messages of the backend; it outlives the instances.
    front: FrontSlot,
}

impl Lapp {
    pub fn new(
        name: LappName,
        manifest_settings: LappManifestSettings,
        user_settings: LappUserSettings,
        user_config_path: PathBuf,
        back_path: Option<PathBuf>,
    ) -> Self {
        Self {
            name,
            manifest_settings,
            user_settings: RwLock::new(user_settings),
            user_config_path,
            back_path,
            front: FrontSlot::default(),
        }
    }

    pub fn read(settings: &LappsSettings, name: LappName, lapp_dir: &Path) -> LappResult<Self> {
        let path = settings.manifest_path(name.as_str());
        let manifest_settings =
            LappManifestSettings::load(&path).map_err(|error| LappError::Manifest { path, error })?;

        let path = settings.user_config_path(name.as_str());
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
                    name,
                    manifest_settings,
                    user_settings,
                    path,
                    back_path.exists().then_some(back_path),
                ))
            },
            Err(error) => Err(LappError::UserSettings { path, error }),
        }
    }

    pub fn name(&self) -> LappName {
        self.name
    }

    /// The title of the lapp window: the user's one, else the manifest one, else the lapp name.
    pub fn title(&self) -> Cow<'_, str> {
        let title = self.user_settings_read().title().to_owned();
        if !title.is_empty() {
            return Cow::Owned(title);
        }

        let title = self.manifest_settings.title();
        if !title.is_empty() {
            return Cow::Borrowed(title);
        }

        Cow::Borrowed(self.name.as_str())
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

    /// The `Content-Security-Policy` of the window of the lapp, by its current effective permissions.
    pub fn csp(&self) -> String {
        let user_settings = self.user_settings_read();
        let permissions = user_settings.effective_permissions(&self.manifest_settings);
        let hosts = user_settings.effective_http_hosts(&self.manifest_settings);
        crate::csp::policy(self.name().as_str(), &permissions, &hosts.front)
    }

    /// Whether the user is asked before a link of the lapp is opened in the browser; an error if
    /// the lapp opens no links: it is disabled or its frontend has not the `open_links` permission.
    /// Read on every link, so a change of the decisions needs neither a stop nor a reload.
    pub fn check_open_links(&self) -> LappResult<bool> {
        let user_settings = self.user_settings_read();
        self.check_front(&user_settings, FrontPermission::OpenLinks)?;
        Ok(user_settings.application.confirm_links)
    }

    /// An error if the window of the lapp is not given the device of `permission` — `microphone`,
    /// `camera`: the lapp is disabled or its frontend has not the permission. Read on every request
    /// of the window.
    pub fn check_device(&self, permission: FrontPermission) -> LappResult<()> {
        self.check_front(&self.user_settings_read(), permission)
    }

    /// An error unless the lapp is enabled and `permission` of its frontend is in effect.
    fn check_front(&self, user_settings: &LappUserSettings, permission: FrontPermission) -> LappResult<()> {
        if !user_settings.enabled() {
            return Err(LappError::NotEnabled(self.name()));
        }
        if !user_settings
            .effective_permissions(&self.manifest_settings)
            .front
            .contains(&permission)
        {
            return Err(LappError::PermissionDenied {
                name: self.name(),
                permission: permission.into(),
            });
        }
        Ok(())
    }

    /// The deadline of a call of the backend, if the user has set one.
    pub(crate) fn call_timeout(&self) -> Option<Duration> {
        self.user_settings_read()
            .application
            .call_timeout_ms
            .map(Duration::from_millis)
    }

    pub(crate) fn back_path(&self) -> Option<&Path> {
        self.back_path.as_deref()
    }

    /// What a new instance of the backend is given, by the current user settings.
    pub(crate) fn instance_context(
        &self,
        data_root: &Path,
        interrupt: Arc<CallInterrupt>,
    ) -> anyhow::Result<InstanceContext> {
        let name = self.name();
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
            interrupt,
        })
    }

    /// Remembers next to the user decisions that the lapp has run with the version of its manifest
    /// on the data of `started_in`, the data directory its instance was given. If the user has
    /// chosen another directory since, nothing is remembered: the version is of the data, and that
    /// of the new directory is what the change has left — reset or not.
    pub(crate) fn remember_version(&self, data_root: &Path, started_in: &Path) {
        let version = self.manifest_settings.version();
        if self.user_settings_read().state.last_run_version.as_deref() == version {
            return;
        }

        let mut user_settings = self.user_settings_write();
        if user_settings.data_dir(data_root, self.name) != started_in {
            log::debug!(
                "The version of lapp '{}' is not remembered: its data directory is not '{}' any more",
                self.name,
                started_in.display()
            );
            return;
        }
        if user_settings.state.last_run_version.as_deref() == version {
            return;
        }
        user_settings.state.last_run_version = version.map(Into::into);

        if let Err(err) = user_settings.save(&self.user_config_path) {
            log::warn!(
                "Failed to save the version of lapp '{}' to '{}': {err}",
                self.name,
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
                self.name,
                self.user_config_path.display()
            );
        }
        true
    }

    fn is_startup_active(&self) -> bool {
        let user_settings = self.user_settings_read();
        user_settings.autoload() && user_settings.enabled()
    }

    // Whether the frontend of the lapp may call its backend.
    fn check_invoke_back(&self) -> LappResult<()> {
        let name = self.name;
        let user_settings = self.user_settings_read();

        if !user_settings.enabled() {
            return Err(LappError::NotEnabled(name));
        }

        if !self.has_backend() {
            return Err(LappError::NoBackend(name));
        }

        if !user_settings
            .effective_permissions(&self.manifest_settings)
            .front
            .contains(&FrontPermission::InvokeBack)
        {
            return Err(LappError::PermissionDenied {
                name,
                permission: FrontPermission::InvokeBack.into(),
            });
        }
        Ok(())
    }
}

/// Compiles and links the backend `back_path`.
pub(crate) fn compile(engine: &Engine, linker: &Linker<WasiStates>, back_path: &Path) -> anyhow::Result<Compiled> {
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

    Ok(Compiled { pre, init, on_message })
}

#[allow(dead_code)]
pub struct LappState {
    name: LappName,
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
    pub(crate) async fn new(
        engine: &Engine,
        name: LappName,
        compiled: &Compiled,
        context: InstanceContext,
        memory_limit_bytes: usize,
    ) -> anyhow::Result<Self> {
        let mut states = WasiStates::new(name, context)?;
        states.limits = StoreLimitsBuilder::new().memory_size(memory_limit_bytes).build();

        let mut store = Store::new(engine, states);
        store.limiter(|states| &mut states.limits);
        // Running code gives way at every tick of the epoch, which is where its call is dropped.
        store.epoch_deadline_async_yield_and_update(1);

        let instance = compiled
            .pre
            .instance_pre()
            .instantiate_async(&mut store)
            .await
            .context("Failed to instantiate the component")?;
        let back_instance = Back::new(&mut store, &instance).context("Failed to instantiate the back world")?;

        Ok(Self {
            name,
            store,
            instance,
            back_instance,
            on_message: compiled.on_message,
        })
    }

    /// Calls the `on-message` export with a message of the frontend.
    pub(crate) async fn on_message(&mut self, message: &[u8], deadline: Option<Instant>) -> wasmtime::Result<()> {
        let Some(on_message) = self.on_message else {
            return Err(wasmtime::Error::msg("The backend exports no on-message function"));
        };
        self.start_call(deadline);
        let on_message = self
            .instance
            .get_typed_func::<(&[u8],), ()>(&mut self.store, on_message)
            .context("Failed to get the on-message function")?;
        let result = on_message.call_async(&mut self.store, (message,)).await;
        self.store.data().flush_output();
        result
    }

    /// Calls the `init` export `init`: a trap is the outer error, a refusal of the backend the inner one.
    pub(crate) async fn init(
        &mut self,
        init: ComponentExportIndex,
        last_run_version: Option<&str>,
        manifest_version: Option<&str>,
        deadline: Option<Instant>,
    ) -> wasmtime::Result<Result<(), String>> {
        self.start_call(deadline);
        let init = self
            .instance
            .get_typed_func::<(Option<&str>, Option<&str>), (Result<(), String>,)>(&mut self.store, init)
            .context("Failed to get the init function")?;
        let result = init
            .call_async(&mut self.store, (last_run_version, manifest_version))
            .await;
        self.store.data().flush_output();
        Ok(result?.0)
    }

    /// A call starts with a whole tick before it gives way, and with the deadline of its database
    /// statements, which dropping the call does not interrupt.
    fn start_call(&mut self, deadline: Option<Instant>) {
        self.store.set_epoch_deadline(1);
        self.store.data().interrupt.set_deadline(deadline);
    }

    pub(crate) async fn http_handle(
        &mut self,
        request: &Request,
        deadline: Option<Instant>,
    ) -> wasmtime::Result<Response> {
        self.start_call(deadline);
        let response = self
            .back_instance
            .laplace_lapp_handler()
            .call_handle(&mut self.store, request)
            .await
            .context("Failed to call http::handle function");
        self.store.data().flush_output();
        response
    }
}

#[cfg(test)]
mod tests {
    use laplace_domain::lapp::name::LappName;
    use laplace_settings::lapp::LappUserSettings;

    use crate::Lapp;

    #[test]
    fn startup_active() {
        let mut user_settings = LappUserSettings::default();
        user_settings.set_autoload(true);
        let lapp = Lapp::new(
            LappName::new("test").unwrap(),
            Default::default(),
            user_settings,
            Default::default(),
            Default::default(),
        );
        assert!(lapp.is_startup_active());

        lapp.user_settings.write().unwrap().set_autoload(false);
        assert!(!lapp.is_startup_active());
    }
}

use std::mem;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

use anyhow::bail;
use laplace_settings::laplace::LappsSettings;
use laplace_settings::lapp::access::{BackPermission, FrontPermission};
use laplace_settings::lapp::{BackState, LappInfo, LappManifestSettings, LappUserSettings};
use tokio::sync::watch;
use wasmtime::component::{Component, ComponentExportIndex, Instance, Linker};
use wasmtime::error::Context;
use wasmtime::{Engine, Store, StoreLimitsBuilder};

use crate::api::http::{Back, BackPre, Request, Response};
use crate::database;
use crate::front::FrontSlot;
use crate::lapps::actor::ActorHandle;
pub use crate::lapps::error::{LappError, LappResult};
pub use crate::lapps::manager::LappsManager;
use crate::outgoing::HttpAccess;
use crate::wasi::{InstanceContext, WasiStates};

pub mod actor;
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

/// The actor of a lapp: the owner of its backend.
#[derive(Clone)]
pub(crate) enum ActorSlot {
    /// Not started yet: the lapp has not been called.
    None,

    Running(ActorHandle),

    /// The lapp is out of the registry, its actor is not started again.
    Retired,
}

/// A registered lapp: what is shared of it. Its backend is owned by its actor.
pub struct Lapp {
    manifest_settings: LappManifestSettings,
    user_settings: RwLock<LappUserSettings>,
    user_config_path: PathBuf,
    back_path: Option<PathBuf>,
    /// The window subscribed to the messages of the backend; it outlives the instances.
    front: FrontSlot,
    actor: RwLock<ActorSlot>,
    /// What the backend is doing ([`BackState`]), as its actor tells.
    back_state: AtomicU8,
    /// When the call in progress has started, in milliseconds since `created`.
    busy_since_ms: AtomicU64,
    created: Instant,
    /// The stop of the backend that is in the queue of the actor, for those who wait for it.
    pending_stop: Mutex<Option<watch::Receiver<bool>>>,
    /// Set while the backend is being terminated: interrupts what dropping the call does not.
    terminating: Arc<AtomicBool>,
    /// Set while an update or a removal of the lapp waits for its backend: it takes no requests.
    closing: AtomicBool,
}

/// Unsets [`Lapp::closing`] when dropped.
pub(crate) struct Closing(pub Arc<Lapp>);

impl Drop for Closing {
    fn drop(&mut self) {
        self.0.closing.store(false, Ordering::Release);
    }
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
            front: FrontSlot::default(),
            actor: RwLock::new(ActorSlot::None),
            back_state: AtomicU8::new(0),
            busy_since_ms: AtomicU64::new(0),
            created: Instant::now(),
            pending_stop: Mutex::new(None),
            terminating: Default::default(),
            closing: AtomicBool::new(false),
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

    pub fn back_state(&self) -> BackState {
        BackState::from_repr(self.back_state.load(Ordering::Acquire)).expect("Unknown back state")
    }

    /// Told by the actor, before it answers the request that has changed the state.
    pub(crate) fn set_back_state(&self, state: BackState) {
        if state == BackState::Busy {
            let since = self.created.elapsed().as_millis() as u64;
            self.busy_since_ms.store(since, Ordering::Release);
        }
        self.back_state.store(state as u8, Ordering::Release);
    }

    /// Whether the backend has an instance, or is getting one.
    pub fn is_running(&self) -> bool {
        self.back_state() != BackState::Stopped
    }

    /// How long the call in progress has been running.
    pub fn busy_time(&self) -> Option<Duration> {
        (self.back_state() == BackState::Busy).then(|| {
            let since = Duration::from_millis(self.busy_since_ms.load(Ordering::Acquire));
            self.created.elapsed().saturating_sub(since)
        })
    }

    /// The stop of the backend that waits in the queue of the actor, if there is one.
    pub(crate) fn pending_stop(&self) -> Option<watch::Receiver<bool>> {
        let pending = self.pending_stop.lock().unwrap_or_else(PoisonError::into_inner);
        pending
            .as_ref()
            // Dropped without an answer, the stop is not coming: the backend is terminated.
            .filter(|stopped| !*stopped.borrow() && stopped.has_changed().is_ok())
            .cloned()
    }

    pub(crate) fn set_pending_stop(&self, stopped: watch::Receiver<bool>) {
        *self.pending_stop.lock().unwrap_or_else(PoisonError::into_inner) = Some(stopped);
    }

    /// Whether a stop of the backend waits for the calls before it.
    pub fn is_stopping(&self) -> bool {
        self.pending_stop().is_some()
    }

    pub(crate) fn terminating(&self) -> &Arc<AtomicBool> {
        &self.terminating
    }

    pub(crate) fn is_closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    /// Closes the lapp for requests until the returned guard is dropped.
    pub(crate) fn close(self: &Arc<Self>) -> Closing {
        self.closing.store(true, Ordering::Release);
        Closing(self.clone())
    }

    /// The actor of the lapp, started by `start` if it is not running; none for a lapp that is
    /// closing or out of the registry.
    pub(crate) fn actor(&self, start: impl FnOnce() -> ActorHandle) -> Option<ActorHandle> {
        if self.is_closing() {
            return None;
        }

        let slot = self.actor.read().unwrap_or_else(PoisonError::into_inner).clone();
        match slot {
            ActorSlot::Running(actor) => Some(actor),
            ActorSlot::Retired => None,
            ActorSlot::None => {
                let actor = start();
                *self.actor.write().unwrap_or_else(PoisonError::into_inner) = ActorSlot::Running(actor.clone());
                Some(actor)
            },
        }
    }

    /// The actor of the lapp, if it is running.
    pub(crate) fn running_actor(&self) -> Option<ActorHandle> {
        match self.actor.read().unwrap_or_else(PoisonError::into_inner).clone() {
            ActorSlot::Running(actor) => Some(actor),
            ActorSlot::None | ActorSlot::Retired => None,
        }
    }

    /// Lets no actor be started for the lapp any more; whether it has one.
    pub(crate) fn retire(&self) -> bool {
        let mut slot = self.actor.write().unwrap_or_else(PoisonError::into_inner);
        matches!(mem::replace(&mut *slot, ActorSlot::Retired), ActorSlot::Running(_))
    }

    pub fn info(&self, name: &str) -> LappInfo {
        let user_settings = self.user_settings_read().clone();
        LappInfo {
            name: name.into(),
            manifest_settings: self.manifest_settings.clone(),
            has_backend: self.back_path.is_some(),
            is_running: self.is_running(),
            back_state: self.back_state(),
            busy_ms: self.busy_time().map(|time| time.as_millis() as u64),
            is_stopping: self.is_stopping(),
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
    pub(crate) fn instance_context(&self, name: &str, data_root: &Path) -> anyhow::Result<InstanceContext> {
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
            terminating: self.terminating.clone(),
        })
    }

    /// The version the lapp last ran with, if it is known and not the one of the manifest.
    pub(crate) fn previous_version(&self) -> Option<String> {
        let version = &self.user_settings_read().application.app.version;
        (!version.is_empty() && *version != self.manifest_settings.application.version).then(|| version.clone())
    }

    /// Remembers in the user settings that the lapp has run with the version of its manifest.
    pub(crate) fn remember_version(&self) {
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
    pub(crate) async fn new(
        engine: &Engine,
        name: String,
        compiled: &Compiled,
        context: InstanceContext,
        memory_limit_bytes: usize,
    ) -> anyhow::Result<Self> {
        let mut states = WasiStates::new(&name, context)?;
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

    pub(crate) fn has_message_handler(&self) -> bool {
        self.on_message.is_some()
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
        previous_version: Option<&str>,
        deadline: Option<Instant>,
    ) -> wasmtime::Result<Result<(), String>> {
        self.start_call(deadline);
        let init = self
            .instance
            .get_typed_func::<(Option<&str>,), (Result<(), String>,)>(&mut self.store, init)
            .context("Failed to get the init function")?;
        let result = init.call_async(&mut self.store, (previous_version,)).await;
        self.store.data().flush_output();
        Ok(result?.0)
    }

    /// A call starts with a whole tick before it gives way, and with the deadline of its database
    /// statements, which dropping the call does not interrupt.
    fn start_call(&mut self, deadline: Option<Instant>) {
        self.store.set_epoch_deadline(1);
        self.store.data().deadline.set(deadline);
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

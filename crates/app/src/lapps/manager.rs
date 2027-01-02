use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::{fs, thread};

use laplace_domain::lapp::name::{GlobalLappNames, LappName, LappNameError};
use laplace_settings::laplace::{LappsSettings, default_runtime_threads};
use laplace_settings::lapp::access::{FrontPermission, Permission};
use laplace_settings::lapp::file::LappSettingsError;
use laplace_settings::lapp::update::{Choice, UpdateQuery};
use laplace_settings::lapp::{LappInfo, LappSide};
use papaya::HashMap;
use tokio::runtime::{Handle, Runtime};
use truba::Context;
use wasmtime::component::{HasSelf, Linker};
use wasmtime::{Config, Engine};

use crate::api::http::{self, Header, Request, Response, laplace};
use crate::front::Subscriber;
use crate::lapps::actor::{self, BackWasm, Closing};
use crate::lapps::{Lapp, LappEntry, LappError, LappResult};

/// The header of a request of another lapp that names that lapp; the host sets it.
pub const CALLER_HEADER: &str = "x-laplace-lapp";

/// How long a command waits for the backend of a lapp to stop before it tells that the lapp is
/// still stopping: the stop stays in the queue, and the user waits more or terminates the backend.
pub const STOP_WAIT: Duration = Duration::from_secs(3);

/// The registry of the lapps: what their manifests require and what the user has decided. The
/// backends are owned by the actors of the lapps, which run on the runtime of the lapps; an actor
/// is there from the registration of its lapp, its backend starts on demand.
pub struct LappsManager {
    wasm: Arc<BackWasm>,
    lapp_names: GlobalLappNames,
    /// The registry: lapps are added, replaced and removed while the platform runs.
    lapps: HashMap<LappName, Arc<LappEntry>>,
    settings: LappsSettings,
    /// The actors of the lapps, by the lapp names.
    ctx: Context<LappName>,
    /// The runtime of the lapps; there until the manager is dropped.
    runtime: Option<Runtime>,
    queue_timeout: Duration,
    /// The most bytes of a body: `lapps.max_body_mb`.
    max_body_len: usize,
    stop_wait: Duration,
}

impl Drop for LappsManager {
    fn drop(&mut self) {
        // Not waited for: a runtime cannot be, where the manager is dropped by asynchronous code.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl LappsManager {
    fn new(settings: LappsSettings) -> Self {
        let mut config = Config::new();
        config.epoch_interruption(true);

        let engine = Engine::new(&config).expect("the engine config is valid");

        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker).expect("the WASI imports link");
        // The host capabilities are always linked; every function checks its permission itself.
        laplace::lapp::front::add_to_linker::<_, HasSelf<_>>(&mut linker, |states| states)
            .expect("the front imports link");
        laplace::lapp::database::add_to_linker::<_, HasSelf<_>>(&mut linker, |states| states)
            .expect("the database imports link");
        wasmtime_wasi_http::p2::add_only_http_to_linker_async(&mut linker).expect("the wasi:http imports link");

        let threads = settings.runtime_threads.unwrap_or_else(|| {
            let cores = thread::available_parallelism().map_or(1, Into::into);
            default_runtime_threads(cores, cfg!(target_os = "android"))
        });
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(threads.max(1))
            .thread_name("lapps")
            .enable_all()
            .build()
            .expect("the runtime of the lapps starts");
        let queue_timeout = Duration::from_millis(settings.queue_timeout_ms.max(1));
        let max_body_len = usize::try_from(settings.max_body_mb.saturating_mul(1 << 20)).unwrap_or(usize::MAX);

        Self {
            wasm: Arc::new(BackWasm {
                engine,
                linker,
                data_root: settings.data_root.clone(),
                memory_limit_bytes: usize::try_from(settings.memory_limit_mb.saturating_mul(1 << 20))
                    .unwrap_or(usize::MAX),
                long_call: queue_timeout,
            }),
            lapp_names: GlobalLappNames::default(),
            lapps: HashMap::new(),
            settings,
            ctx: Context::new(),
            runtime: Some(runtime),
            queue_timeout,
            max_body_len,
            stop_wait: STOP_WAIT,
        }
    }

    /// With `stop_wait` instead of [`STOP_WAIT`].
    pub fn with_stop_wait(mut self, stop_wait: Duration) -> Self {
        self.stop_wait = stop_wait;
        self
    }

    /// Registers the founded lapps and tells the backends of those that are enabled and autoloaded
    /// to start, without waiting for them.
    ///
    /// A lapp whose manifest or user settings cannot be read is skipped with an error in the log.
    pub fn load(settings: LappsSettings) -> Self {
        let back_root = settings.back_root.clone();
        let manager = Self::new(settings);

        let Ok(read_dir) = fs::read_dir(&back_root)
            .inspect_err(|err| log::error!("Failed to read the lapps directory '{}': {err}", back_root.display()))
        else {
            return manager;
        };

        for entry in read_dir {
            let Ok(entry) = entry.inspect_err(|err| {
                log::error!(
                    "Failed to read an entry of the lapps directory '{}': {err}",
                    back_root.display()
                )
            }) else {
                continue;
            };

            let Ok(file_name) = entry.file_name().into_string() else {
                log::error!("Lapp name {:?} is not valid UTF-8", entry.file_name());
                continue;
            };

            // Hidden entries are the service directories of a lapp update.
            if file_name.starts_with('.') {
                continue;
            }

            let lapp_dir = entry.path();
            if !lapp_dir.is_dir() {
                log::debug!("Skip '{}': not a lapp directory", lapp_dir.display());
                continue;
            }

            let lapp_name = match manager.lapp_names.get_or_insert(&file_name) {
                Ok(lapp_name) => lapp_name,
                Err(LappNameError::ReservedName(_reserved)) => {
                    log::debug!("Skip '{}': the name is reserved by the platform", lapp_dir.display());
                    continue;
                },
                Err(err) => {
                    log::error!("Lapp name '{file_name}' is invalid: {err}");
                    continue;
                },
            };

            if let Some(allowed_lapps) = &manager.settings().allowed
                && !allowed_lapps.contains(&file_name)
            {
                continue;
            }

            let Ok(lapp) = manager
                .register(lapp_name)
                .inspect_err(|err| log::error!("Failed to register lapp '{lapp_name}': {err}"))
            else {
                continue;
            };

            if lapp.lapp().is_startup_active()
                && let Some(back) = lapp.back_handle()
                && let Err(err) = back.start_in_background()
            {
                log::error!("{err}");
            }
        }
        log::info!("Registered {} lapps", manager.lapps.pin().len());
        manager.remember_web_data();

        manager
    }

    pub fn settings(&self) -> &LappsSettings {
        &self.settings
    }

    /// The runtime the actors of the lapps run on.
    pub fn runtime(&self) -> &Handle {
        self.runtime
            .as_ref()
            .expect("the runtime is there until the drop")
            .handle()
    }

    /// The lapp `name` of the registry, with the way to its backend.
    pub fn get_entry(&self, name: &str) -> Option<Arc<LappEntry>> {
        self.lapps.pin().get(name).cloned()
    }

    fn existing(&self, name: impl AsRef<str> + Into<String>) -> LappResult<Arc<LappEntry>> {
        self.get_entry(name.as_ref())
            .ok_or_else(|| LappError::NotFound(name.into()))
    }

    /// The name of the lapp.
    pub fn name(&self, name: impl AsRef<str>) -> Option<LappName> {
        self.lapp_names.get(name.as_ref())
    }

    pub fn names(&self) -> &GlobalLappNames {
        &self.lapp_names
    }

    pub fn registred_lapp_names(&self) -> Vec<LappName> {
        self.lapps.pin().keys().cloned().collect()
    }

    /// Whether the backend of the lapp `name` has an instance, or is getting one.
    pub fn is_running(&self, name: &str) -> bool {
        self.get_entry(name).is_some_and(|lapp| lapp.is_running())
    }

    /// The registered lapps, sorted by name.
    pub fn lapps(&self) -> Vec<LappInfo> {
        let mut lapps: Vec<_> = self.lapps.pin().values().map(|lapp| self.info(lapp)).collect();
        lapps.sort_by(|a, b| a.name.cmp(&b.name));
        lapps
    }

    /// What the launcher shows of the lapp `entry`.
    pub fn info(&self, entry: &LappEntry) -> LappInfo {
        entry.info(&self.settings.data_root)
    }

    /// The lapp `name`, if a window may be opened for it.
    pub fn check_open(&self, name: &str) -> LappResult<Arc<Lapp>> {
        let lapp = self.existing(name)?.lapp().clone();

        if lapp.user_settings_read().enabled() {
            Ok(lapp)
        } else {
            Err(LappError::NotEnabled(lapp.name()))
        }
    }

    /// The icon of the lapp `name`: a file next to its manifest, if the lapp has one.
    pub fn icon_path(&self, name: &str) -> PathBuf {
        self.settings.back_root.join(name).join(laplace_lar::ICON_FILE)
    }

    /// Starts the backend of the lapp `name`, if it is not running: for a lapp without a window,
    /// whose backend no request of a frontend would start.
    pub async fn start_lapp(&self, name: &str) -> LappResult<Arc<LappEntry>> {
        let lapp = self.existing(name)?;
        if !lapp.lapp().user_settings_read().enabled() {
            return Err(LappError::NotEnabled(lapp.name()));
        }
        lapp.back()?.start().await?;
        Ok(lapp)
    }

    /// Stops the backend of the lapp `name` and starts it anew.
    pub async fn restart_lapp(&self, name: &str) -> LappResult<()> {
        let lapp = self.existing(name)?;
        if !self.stop(&lapp).await {
            return Err(LappError::Stopping(lapp.name()));
        }
        lapp.back()?.start().await
    }

    /// Hands a request of the frontend of the lapp `name` to its backend, starting it if needed.
    pub async fn handle_http(&self, name: &str, request: Request) -> LappResult<Response> {
        self.check_body_len(name, "request body", request.body.len())?;
        let lapp = self.existing(name)?;
        lapp.lapp().check_invoke_back()?;
        let response = lapp.back()?.request(request, self.queue_timeout).await?;
        self.check_body_len(name, "response body", response.body.len())?;
        Ok(response)
    }

    /// The most bytes a body may have: of a request to a backend, of its response, of a message of
    /// a window.
    pub fn max_body_len(&self) -> usize {
        self.max_body_len
    }

    /// An error if `len` bytes are more than a body of the lapp `name` may have. A body goes into
    /// the memory of the instance whole: one that is too large is told here instead of failing the
    /// instance.
    fn check_body_len(&self, name: &str, what: &'static str, len: usize) -> LappResult<()> {
        if len > self.max_body_len {
            return Err(LappError::BodyTooLarge {
                name: name.to_owned(),
                what,
                len,
                max: self.max_body_len,
            });
        }
        Ok(())
    }

    /// Hands a request of the frontend of the lapp `caller` to the backend of the lapp `target`. Both
    /// have to agree: the caller by its manifest and its user, the target by its user. The target
    /// learns the caller from the `x-laplace-lapp` header, which the host sets.
    ///
    /// The actor of the caller takes no part: the request waits in the queue of the target only.
    pub async fn request_lapp(&self, caller: &str, requested: &str, request: Request) -> LappResult<Response> {
        self.check_body_len(requested, "request body", request.body.len())?;
        let caller_lapp = self.existing(caller)?.lapp().clone();
        let caller = caller_lapp.name();

        let deny = |target: LappName, reason| LappError::LappRequestDenied { caller, target, reason };
        let method = http::convert::to_method_name(&request.method);
        let path = request.uri.path_and_query.split('?').next().unwrap_or_default();

        // The lapp the manifest asks for need not be on this device under that name: the user binds
        // the name to the lapp that is.
        let target = {
            let caller_user_settings = caller_lapp.user_settings_read();
            if !caller_user_settings.enabled() {
                return Err(LappError::NotEnabled(caller));
            }

            caller_user_settings
                .outgoing_target(&caller_lapp.manifest_settings, requested, method, path)
                .map(str::to_owned)
                .ok_or_else(|| match self.name(requested) {
                    Some(requested) => deny(
                        requested,
                        format!("{method} {path} is not an outgoing request it is allowed"),
                    ),
                    None => LappError::NotFound(requested.into()),
                })?
        };

        // The lapp the manifest asks for, if the user has bound it to another one.
        let bound = if target == requested {
            String::new()
        } else {
            format!(" (bound to '{requested}' of its manifest)")
        };

        let target_entry = self.get_entry(&target).ok_or_else(|| LappError::NotFound(target))?;
        let target_lapp = target_entry.lapp();
        let target = target_lapp.name();

        {
            let target_user_settings = target_lapp.user_settings_read();
            if !target_user_settings.enabled() {
                return Err(LappError::NotEnabled(target));
            }

            if !target_user_settings.allows_incoming(&target_lapp.manifest_settings, caller.as_str(), method, path) {
                return Err(deny(
                    target,
                    format!("lapp '{target}'{bound} does not take {method} {path} from it"),
                ));
            }
        }

        if !target_lapp.has_backend() {
            return Err(LappError::NoBackend(target));
        }

        let mut request = request;
        request
            .headers
            .retain(|header| !header.name.eq_ignore_ascii_case(CALLER_HEADER));
        request.headers.push(Header {
            name: CALLER_HEADER.into(),
            value: caller.to_string().into(),
        });
        let response = target_entry.back()?.request(request, self.queue_timeout).await?;
        self.check_body_len(requested, "response body", response.body.len())?;
        Ok(response)
    }

    /// Subscribes the window of the lapp `name` to the messages of its backend, instead of the
    /// subscriber before.
    pub fn subscribe(&self, name: &str, subscriber: Subscriber) -> LappResult<()> {
        let lapp = self.existing(name)?;
        lapp.lapp().check_invoke_back()?;
        lapp.lapp().front.set(subscriber);
        Ok(())
    }

    /// Hands a message of the frontend of the lapp `name` to `on-message` of its backend.
    pub async fn send_to_back(&self, name: &str, message: Vec<u8>) -> LappResult<()> {
        self.check_body_len(name, "message", message.len())?;
        let lapp = self.existing(name)?;
        lapp.lapp().check_invoke_back()?;
        lapp.back()?.send_front(message, self.queue_timeout).await
    }

    /// Stops the backend of the lapp after the calls that are in its queue; whether it has stopped
    /// within the wait of a command. If not, the stop stays in the queue.
    async fn stop(&self, lapp: &LappEntry) -> bool {
        match lapp.back_handle() {
            Some(back) => back.stop(self.stop_wait).await,
            None => true,
        }
    }

    /// Stops the backend of the lapp `name` after the calls that are in its queue; the next request
    /// starts it anew. The user decisions are not changed, and an open window stays open. A backend
    /// that is still busy when the wait is over goes on stopping ([`Lapp::is_stopping`]).
    pub async fn stop_lapp(&self, name: &str) -> LappResult<Arc<LappEntry>> {
        let lapp = self.existing(name)?;
        self.stop(&lapp).await;
        Ok(lapp)
    }

    /// Stops the backend of the lapp `name` at once: its call in progress is interrupted, and
    /// the requests in its queue are refused.
    pub async fn terminate_lapp(&self, name: &str) -> LappResult<Arc<LappEntry>> {
        let lapp = self.existing(name)?;
        if let Some(back) = lapp.back_handle() {
            back.terminate().await;
        }
        Ok(lapp)
    }

    /// Applies `query` to the user settings of its lapp, saves them and returns the applied part.
    ///
    /// A change that cannot be made is refused as a whole ([`LappError::Refused`]), and the
    /// decisions stay as they are; so they do if the data directory the change names cannot be made
    /// or written to.
    ///
    /// Disabling the lapp or changing its permissions, hosts, call deadline or data directory stops
    /// its running backend; the next one is started as usual, on the first request. The rules of the
    /// requests between lapps are read on every request, so they stop nothing.
    pub async fn update_lapp(&self, query: UpdateQuery) -> LappResult<(Arc<LappEntry>, UpdateQuery)> {
        let entry = self.existing(&query.lapp_name)?;
        let lapp = entry.lapp();

        if let Some(Choice::Set(data_dir)) = &query.data_dir
            && lapp.user_settings_read().application.data_dir.as_ref() != Some(data_dir)
        {
            self.prepare_data_dir(lapp.name(), data_dir)?;
        }

        let updated = {
            let mut user_settings = lapp.user_settings_write();

            // Changed in a copy, so that a failed save leaves the registry as the file is. The
            // directory and the version of its data go under this one lock and into one file.
            let mut changed = user_settings.clone();
            let updated = changed
                .update(query, &lapp.manifest_settings, &lapp.user_config_path)
                .map_err(|error| match error {
                    LappSettingsError::Refused(reason) => LappError::Refused {
                        name: lapp.name(),
                        reason,
                    },
                    error => LappError::SaveUserSettings {
                        path: lapp.user_config_path.clone(),
                        error,
                    },
                })?;
            *user_settings = changed;
            updated
        };

        // Opening links, the microphone and the camera are the business of the host and the window:
        // the backend knows nothing of them.
        let changes_back = |permission: &Option<Permission>| {
            permission.is_some_and(|permission| {
                !matches!(
                    permission,
                    Permission::Front(
                        FrontPermission::OpenLinks | FrontPermission::Microphone | FrontPermission::Camera
                    )
                )
            })
        };
        let stops = updated.enabled == Some(false)
            || changes_back(&updated.allow_permission)
            || changes_back(&updated.deny_permission)
            || updated.call_timeout_ms.is_some()
            || updated.data_dir.is_some()
            || updated.changes_hosts_of(LappSide::Back);

        if stops {
            self.stop(&entry).await;
        }

        Ok((entry, updated))
    }

    /// Closes the backend of the lapp for requests and stops it, for an update or a removal of the
    /// lapp: until the returned guard is dropped nothing starts the backend. A backend that is still
    /// busy when the wait is over goes on stopping, and takes requests again.
    pub(crate) async fn close(&self, lapp: &LappEntry) -> LappResult<Option<Closing>> {
        let Some(back) = lapp.back_handle() else {
            return Ok(None);
        };

        let closing = back.close();
        if back.stop(self.stop_wait).await {
            Ok(Some(closing))
        } else {
            Err(LappError::Stopping(lapp.name()))
        }
    }

    /// Reads the lapp `name` from the disk, puts it into the registry and starts the actor of its
    /// backend, if it has one. A lapp of the name that is there is to be taken out first
    /// ([`Self::unregister`]): the actor is known by the name.
    pub(crate) fn register(&self, name: LappName) -> LappResult<Arc<LappEntry>> {
        let lapp_dir = self.settings.back_root.join(name.as_str());
        let lapp = Arc::new(Lapp::read(&self.settings, name, &lapp_dir)?);

        let back = lapp.has_backend().then(|| {
            let (back, inputs) = actor::channels(&self.ctx, name, &self.wasm.engine);
            actor::spawn(
                &self.ctx,
                self.runtime(),
                lapp.clone(),
                &back,
                inputs,
                self.wasm.clone(),
            );
            back
        });

        let entry = Arc::new(LappEntry::new(lapp, back));
        self.lapps.pin().insert(name, entry.clone());
        Ok(entry)
    }

    /// Reads the lapp `name` from the disk anew, instead of the one in the registry.
    pub async fn register_anew(&self, name: LappName) -> LappResult<Arc<LappEntry>> {
        if let Some(lapp) = self.get_entry(name.as_str()) {
            let _closing = self.close(&lapp).await?;
            self.unregister(name).await;
        }
        self.register(name)
    }

    /// Takes the lapp `name` out of the registry and ends its actor with its backend and its
    /// compiled component: at once, not when the last holder of the entry lets it go, so that a lapp
    /// of the name can be registered next. A call in progress is waited for: a caller that must not
    /// wait stops the backend first ([`Self::close`]).
    pub async fn unregister(&self, name: LappName) {
        let Some(lapp) = self.lapps.pin().remove(&name).cloned() else {
            return;
        };
        if lapp.back_handle().is_some() {
            self.ctx.stop_actor(&name).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;
    use std::{env, process};

    use super::*;

    #[tokio::test]
    async fn actor_ends_when_the_entry_of_its_lapp_is_let_go() {
        let root = env::temp_dir().join(format!("laplace-manager-{}-entry", process::id()));
        fs::remove_dir_all(&root).ok();
        let settings = LappsSettings {
            back_root: root.join("back"),
            config_root: root.join("config"),
            data_root: root.join("data"),
            runtime_threads: Some(1),
            ..Default::default()
        };
        // The backend is never started: the file only tells that the lapp has one.
        let lapp_dir = settings.back_root.join("lapp");
        fs::create_dir_all(&lapp_dir).unwrap();
        fs::write(lapp_dir.join("manifest.toml"), "[application]\ntitle = \"Test\"\n").unwrap();
        fs::write(lapp_dir.join("back.wasm"), "").unwrap();

        let manager = LappsManager::load(settings);
        let name = LappName::new("lapp").unwrap();
        let entry = manager.get_entry(&name).unwrap();
        assert!(entry.back_handle().is_some());
        assert_eq!(manager.ctx.actor_tasks(&name).len(), 1);

        // Out of the registry past `unregister`: the actor is there while the entry is held.
        manager.lapps.pin().remove(&name);
        // The map lets go of what is removed from it later, by itself; here, now.
        papaya::Guard::flush(&manager.lapps.guard());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(manager.ctx.actor_tasks(&name).len(), 1);

        drop(entry);
        let started = Instant::now();
        while !manager.ctx.actor_tasks(&name).is_empty() {
            assert!(started.elapsed() < Duration::from_secs(5), "the actor has not ended");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        fs::remove_dir_all(&root).ok();
    }
}

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::{fs, thread};

use laplace_settings::laplace::LappsSettings;
use laplace_settings::lapp::update::UpdateQuery;
use laplace_settings::lapp::{self, LappInfo, LappSide};
use papaya::{HashMap, LocalGuard};
use tokio::runtime::{Handle, Runtime};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{oneshot, watch};
use truba::{AskReply, Context};
use wasmtime::component::{HasSelf, Linker};
use wasmtime::{Config, Engine};

use crate::api::http::{self, Header, Request, Response, laplace};
use crate::front::Subscriber;
use crate::lapps::actor::{self, ActorHandle, BackWasm, Claim, LappMessage, Terminate};
use crate::lapps::{Closing, Lapp, LappError, LappResult};

/// The header of a request of another lapp that names that lapp; the host sets it.
pub const CALLER_HEADER: &str = "x-laplace-lapp";

/// How long a command waits for the backend of a lapp to stop before it tells that the lapp is
/// still stopping: the stop stays in the queue, and the user waits more or terminates the backend.
pub const STOP_WAIT: Duration = Duration::from_secs(3);

/// Advances the epoch of `engine` every `interval` until the engine is dropped: running code of a
/// backend gives way at every tick.
fn start_epoch_ticker(engine: &Engine, interval: Duration) {
    let engine = engine.weak();
    thread::spawn(move || {
        while let Some(engine) = engine.upgrade() {
            engine.increment_epoch();
            drop(engine);
            thread::sleep(interval);
        }
    });
}

/// The registry of the lapps: what their manifests require and what the user has decided. The
/// backends are owned by the actors of the lapps, started on demand on the runtime of the lapps.
pub struct LappsManager {
    back: Arc<BackWasm>,
    /// The registry: lapps are added, replaced and removed while the platform runs.
    lapps: HashMap<String, Arc<Lapp>>,
    settings: LappsSettings,
    /// The actors of the lapps, by the lapp names.
    ctx: Context<String>,
    /// The runtime of the lapps; there until the manager is dropped.
    runtime: Option<Runtime>,
    queue_timeout: Duration,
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
        start_epoch_ticker(&engine, Duration::from_millis(settings.yield_interval_ms.max(1)));

        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker).expect("the WASI imports link");
        // The host capabilities are always linked; every function checks its permission itself.
        laplace::lapp::front::add_to_linker::<_, HasSelf<_>>(&mut linker, |states| states)
            .expect("the front imports link");
        laplace::lapp::database::add_to_linker::<_, HasSelf<_>>(&mut linker, |states| states)
            .expect("the database imports link");
        wasmtime_wasi_http::p2::add_only_http_to_linker_async(&mut linker).expect("the wasi:http imports link");

        let threads = settings
            .runtime_threads
            .or_else(|| thread::available_parallelism().ok().map(Into::into))
            .unwrap_or(1)
            .max(1);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(threads)
            .thread_name("lapps")
            .enable_all()
            .build()
            .expect("the runtime of the lapps starts");
        let queue_timeout = Duration::from_millis(settings.queue_timeout_ms.max(1));

        Self {
            back: Arc::new(BackWasm {
                engine,
                linker,
                data_root: settings.data_root.clone(),
                memory_limit_bytes: usize::try_from(settings.memory_limit_mb.saturating_mul(1 << 20))
                    .unwrap_or(usize::MAX),
                long_call: queue_timeout,
            }),
            lapps: HashMap::new(),
            settings,
            ctx: Context::new(),
            runtime: Some(runtime),
            queue_timeout,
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

            let Ok(lapp_name) = entry.file_name().into_string() else {
                log::error!("Lapp name {:?} is not valid UTF-8", entry.file_name());
                continue;
            };

            // Hidden entries are the service directories of a lapp update.
            if lapp_name.starts_with('.') {
                continue;
            }

            let lapp_dir = entry.path();
            if !lapp_dir.is_dir() {
                log::debug!("Skip '{}': not a lapp directory", lapp_dir.display());
                continue;
            }

            if lapp::is_reserved(&lapp_name) {
                log::debug!("Skip '{}': the name is reserved by the platform", lapp_dir.display());
                continue;
            }

            if !lapp::is_valid_name(&lapp_name) {
                log::error!(
                    "Lapp name '{lapp_name}' is invalid: only a-z, 0-9 and '-', not at either end, at most {} \
                     characters",
                    lapp::MAX_NAME_LEN
                );
                continue;
            }

            if let Some(allowed_lapps) = &manager.settings().allowed
                && !allowed_lapps.contains(&lapp_name)
            {
                continue;
            }

            let Ok(lapp) = Lapp::read(manager.settings(), &lapp_name, &lapp_dir)
                .inspect_err(|err| log::error!("Failed to register lapp '{lapp_name}': {err}"))
            else {
                continue;
            };

            manager.lapps.pin().insert(lapp_name, Arc::new(lapp));
        }

        {
            let lapps = manager.lapps.pin();
            for (name, lapp) in &lapps {
                if lapp.is_startup_active()
                    && let Err(err) = manager
                        .actor(name, lapp)
                        .and_then(|actor| manager.send(name, &actor, LappMessage::Start { reply: None }))
                {
                    log::error!("{err}");
                }
            }
            log::info!("Registered {} lapps", lapps.len());
        }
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

    pub fn lapp(&self, name: &str) -> Option<Arc<Lapp>> {
        self.lapps.pin().get(name).cloned()
    }

    fn existing(&self, name: &str) -> LappResult<Arc<Lapp>> {
        self.lapp(name).ok_or_else(|| LappError::NotFound(name.into()))
    }

    /// Whether the backend of the lapp `name` has an instance, or is getting one.
    pub fn is_running(&self, name: &str) -> bool {
        self.lapps.pin().get(name).is_some_and(|lapp| lapp.is_running())
    }

    /// The registered lapps, sorted by name.
    pub fn lapps(&self) -> Vec<LappInfo> {
        let mut lapps: Vec<_> = self.lapps.pin().iter().map(|(name, lapp)| lapp.info(name)).collect();
        lapps.sort_by(|a, b| a.name.cmp(&b.name));
        lapps
    }

    /// The actor of the lapp, started if it is not running: the only place that starts one.
    fn actor(&self, name: &str, lapp: &Arc<Lapp>) -> LappResult<ActorHandle> {
        lapp.actor(|| actor::spawn(&self.ctx, self.runtime(), name, lapp.clone(), self.back.clone()))
            .ok_or_else(|| LappError::Stopping(name.into()))
    }

    /// Puts `message` into the queue of the actor, if there is room.
    fn send(&self, name: &str, actor: &ActorHandle, message: LappMessage) -> LappResult<()> {
        actor.messages.try_send(message).map_err(|err| match err {
            TrySendError::Full(_) => LappError::Busy(name.into()),
            TrySendError::Closed(_) => LappError::Stopping(name.into()),
        })
    }

    /// Asks the backend of the lapp and waits for the answer. A request the backend has not got to
    /// in `queue_timeout_ms` is taken back; one it has started is waited for to its end.
    async fn ask<R>(
        &self,
        name: &str,
        lapp: &Arc<Lapp>,
        make: impl FnOnce(Claim, oneshot::Sender<LappResult<R>>) -> LappMessage,
    ) -> LappResult<R> {
        let actor = self.actor(name, lapp)?;
        let claim = Claim::default();
        let (reply, answer) = oneshot::channel();
        self.send(name, &actor, make(claim.clone(), reply))?;

        let mut answer = AskReply::from(answer);
        let answer = match tokio::time::timeout(self.queue_timeout, &mut answer).await {
            Ok(answer) => answer,
            Err(_) if claim.take() => return Err(LappError::Busy(name.into())),
            Err(_) => answer.await,
        };
        answer.unwrap_or_else(|_| Err(LappError::Stopping(name.into())))
    }

    /// Stops the backend of the lapp `name` and starts it anew.
    pub async fn restart_lapp(&self, name: &str) -> LappResult<()> {
        let lapp = self.existing(name)?;
        if !self.stop(&lapp).await {
            return Err(LappError::Stopping(name.into()));
        }

        let actor = self.actor(name, &lapp)?;
        let (reply, answer) = oneshot::channel();
        self.send(name, &actor, LappMessage::Start { reply: Some(reply) })?;
        AskReply::from(answer)
            .await
            .unwrap_or_else(|_| Err(LappError::Stopping(name.into())))
    }

    /// Hands a request of the frontend of the lapp `name` to its backend, starting it if needed.
    pub async fn handle_http(&self, name: &str, request: Request) -> LappResult<Response> {
        let lapp = self.existing(name)?;
        lapp.check_invoke_back(name)?;
        self.call_handle(name, &lapp, request).await
    }

    /// Hands a request of the frontend of the lapp `caller` to the backend of the lapp `target`. Both
    /// have to agree: the caller by its manifest and its user, the target by its user. The target
    /// learns the caller from the `x-laplace-lapp` header, which the host sets.
    ///
    /// The actor of the caller takes no part: the request waits in the queue of the target only.
    pub async fn request_lapp(&self, caller: &str, requested: &str, request: Request) -> LappResult<Response> {
        let deny = |target: &str, reason| LappError::LappRequestDenied {
            caller: caller.into(),
            target: target.into(),
            reason,
        };
        let method = http::convert::to_method_name(&request.method);
        let path = request.uri.path_and_query.split('?').next().unwrap_or_default();

        let caller_lapp = self.existing(caller)?;
        let target = {
            let user_settings = caller_lapp.user_settings_read();
            if !user_settings.enabled() {
                return Err(LappError::NotEnabled(caller.into()));
            }

            user_settings
                .outgoing_target(&caller_lapp.manifest_settings, requested, method, path)
                .map(str::to_owned)
                .ok_or_else(|| {
                    deny(
                        requested,
                        format!("{method} {path} is not an outgoing request it is allowed"),
                    )
                })?
        };
        // The lapp the manifest asks for, if the user has bound it to another one.
        let bound = if target == requested {
            String::new()
        } else {
            format!(" (bound to '{requested}' of its manifest)")
        };

        let Some(target_lapp) = self.lapp(&target) else {
            return Err(LappError::NotFound(target));
        };

        {
            let user_settings = target_lapp.user_settings_read();
            if !user_settings.enabled() {
                return Err(LappError::NotEnabled(target));
            }

            if !user_settings.allows_incoming(&target_lapp.manifest_settings, caller, method, path) {
                return Err(deny(
                    &target,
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
            value: caller.into(),
        });
        self.call_handle(&target, &target_lapp, request).await
    }

    /// Calls `handle` of the backend of the lapp `name`, starting it if needed.
    async fn call_handle(&self, name: &str, lapp: &Arc<Lapp>, request: Request) -> LappResult<Response> {
        self.ask(name, lapp, |claim, reply| LappMessage::Http { request, claim, reply })
            .await
    }

    /// Subscribes the window of the lapp `name` to the messages of its backend, instead of the
    /// subscriber before.
    pub fn subscribe(&self, name: &str, subscriber: Subscriber) -> LappResult<()> {
        let lapp = self.existing(name)?;
        lapp.check_invoke_back(name)?;
        lapp.front.set(subscriber);
        Ok(())
    }

    /// Hands a message of the frontend of the lapp `name` to `on-message` of its backend.
    pub async fn send_to_back(&self, name: &str, message: Vec<u8>) -> LappResult<()> {
        let lapp = self.existing(name)?;
        lapp.check_invoke_back(name)?;
        self.ask(name, &lapp, |claim, reply| LappMessage::Front { message, claim, reply })
            .await
    }

    /// The stop of the backend of the lapp in the queue of its actor: the one that waits there
    /// already, or a new one. None without an actor, which has nothing to stop.
    fn request_stop(&self, lapp: &Lapp) -> Option<watch::Receiver<bool>> {
        if let Some(pending) = lapp.pending_stop() {
            return Some(pending);
        }

        let actor = lapp.running_actor()?;
        let (stopped, pending) = watch::channel(false);
        lapp.set_pending_stop(pending.clone());
        // A stop is not refused by a full queue: it waits for room.
        self.runtime().spawn(async move {
            actor.messages.send(LappMessage::Stop { stopped }).await.ok();
        });
        Some(pending)
    }

    /// Stops the backend of the lapp after the calls that are in its queue; whether it has stopped
    /// within the wait of a command. If not, the stop stays in the queue.
    async fn stop(&self, lapp: &Lapp) -> bool {
        let Some(mut stopped) = self.request_stop(lapp) else {
            return true;
        };
        // An actor that is gone has dropped the stop: nothing runs.
        tokio::time::timeout(self.stop_wait, stopped.wait_for(|stopped| *stopped))
            .await
            .is_ok()
    }

    /// Stops the backend of the lapp `name` after the calls that are in its queue; the next request
    /// starts it anew. The user decisions are not changed, and an open window stays open. A backend
    /// that is still busy when the wait is over goes on stopping ([`Lapp::is_stopping`]).
    pub async fn stop_lapp(&self, name: &str) -> LappResult<Arc<Lapp>> {
        let lapp = self.existing(name)?;
        self.stop(&lapp).await;
        Ok(lapp)
    }

    /// Stops the backend of the lapp `name` at once: its call in progress is interrupted, and
    /// the requests in its queue are refused.
    pub async fn terminate_lapp(&self, name: &str) -> LappResult<Arc<Lapp>> {
        let lapp = self.existing(name)?;

        if let Some(actor) = lapp.running_actor() {
            let terminating = lapp.terminating().clone();
            // A task of its own: the flag and the signal go together even if the caller is gone.
            let terminated = self.runtime().spawn(async move {
                // Interrupts what dropping the call does not: a database statement.
                terminating.store(true, Ordering::Release);
                let (reply, terminated) = oneshot::channel();
                if actor.terminate.send(Terminate { reply }).await.is_err() || terminated.await.is_err() {
                    terminating.store(false, Ordering::Release);
                }
            });
            terminated.await.ok();
        }
        Ok(lapp)
    }

    /// Applies `query` to the user settings of its lapp, saves them and returns the applied part.
    ///
    /// Disabling the lapp or changing its permissions, hosts or call deadline stops its running
    /// backend; the next one is started as usual, on the first request.
    pub async fn update_lapp(&self, query: UpdateQuery) -> LappResult<(Arc<Lapp>, UpdateQuery)> {
        let lapp = self.existing(&query.lapp_name)?;

        let updated = {
            let mut user_settings = lapp.user_settings_write();

            // Changed in a copy, so that a failed save leaves the registry as the file is.
            let mut changed = user_settings.clone();
            let updated = changed
                .update(query, &lapp.manifest_settings, &lapp.user_config_path)
                .map_err(|error| LappError::SaveUserSettings {
                    path: lapp.user_config_path.clone(),
                    error,
                })?;
            *user_settings = changed;
            updated
        };

        let stops = updated.enabled == Some(false)
            || updated.allow_permission.is_some()
            || updated.deny_permission.is_some()
            || updated.call_timeout_ms.is_some()
            || updated.changes_hosts_of(LappSide::Back);

        if stops {
            self.stop(&lapp).await;
        }

        Ok((lapp, updated))
    }

    /// Closes the lapp for requests and stops its backend, for an update or a removal of the lapp:
    /// until the returned guard is dropped nothing starts the backend. A backend that is still busy
    /// when the wait is over goes on stopping, and the lapp is open again.
    pub(crate) async fn close(&self, name: &str, lapp: &Arc<Lapp>) -> LappResult<Closing> {
        let closing = lapp.close();
        if self.stop(lapp).await {
            Ok(closing)
        } else {
            Err(LappError::Stopping(name.into()))
        }
    }

    /// Reads the lapp `name` from the disk and puts it into the registry; its actor starts on its
    /// first request.
    pub(crate) fn register(&self, name: &str) -> LappResult<Arc<Lapp>> {
        let lapp_dir = self.settings.back_root.join(name);
        let lapp = Arc::new(Lapp::read(&self.settings, name, &lapp_dir)?);
        self.lapps.pin().insert(name.into(), lapp.clone());
        Ok(lapp)
    }

    /// Reads the lapp `name` from the disk anew, instead of the one in the registry.
    pub async fn register_anew(&self, name: &String) -> LappResult<Arc<Lapp>> {
        if let Some(lapp) = self.lapp(name) {
            let _closing = self.close(name, &lapp).await?;
            self.unregister(name).await;
        }
        self.register(name)
    }

    /// Takes the lapp `name` out of the registry and ends its actor with its backend and its
    /// compiled component. A call in progress is waited for: a caller that must not wait stops the
    /// backend first ([`Self::close`]).
    pub async fn unregister(&self, name: &String) {
        let Some(lapp) = self.lapps.pin().remove(name).cloned() else {
            return;
        };
        if lapp.retire() {
            self.ctx.stop_actor(name).await;
        }
    }

    pub fn guard(&self) -> LappsGuard<'_> {
        LappsGuard {
            guard: self.lapps.guard(),
            lapps: &self.lapps,
        }
    }
}

/// The registry for reading; not held across an await.
pub struct LappsGuard<'a> {
    guard: LocalGuard<'a>,
    lapps: &'a HashMap<String, Arc<Lapp>>,
}

impl LappsGuard<'_> {
    pub fn lapp(&self, name: &str) -> Option<&Arc<Lapp>> {
        self.lapps.get(name, &self.guard)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.lapps.keys(&self.guard).map(String::as_str)
    }

    /// Whether a window may be opened for the lapp `name`.
    pub fn check_open(&self, name: &str) -> LappResult<&Arc<Lapp>> {
        let lapp = self.lapp(name).ok_or_else(|| LappError::NotFound(name.into()))?;

        if lapp.user_settings_read().enabled() {
            Ok(lapp)
        } else {
            Err(LappError::NotEnabled(name.into()))
        }
    }
}

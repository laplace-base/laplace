use std::path::PathBuf;
use std::sync::MutexGuard;
use std::time::{Duration, Instant};
use std::{fs, thread};

use anyhow::anyhow;
use laplace_settings::laplace::LappsSettings;
use laplace_settings::lapp::update::UpdateQuery;
use laplace_settings::lapp::{self, LappInfo, LappSide};
use papaya::{HashMap, LocalGuard};
use wasmtime::component::{HasSelf, Linker};
use wasmtime::{Config, Engine};

use crate::api::http::{self, Header, Request, Response, laplace};
use crate::front::Subscriber;
use crate::lapps::{Lapp, LappError, LappResult, LappState};
use crate::wasi::WasiStates;

/// How often the epoch of the engine advances: the granularity of the call deadline.
pub const EPOCH_TICK: Duration = Duration::from_millis(10);

/// The header of a request of another lapp that names that lapp; the host sets it.
pub const CALLER_HEADER: &str = "x-laplace-lapp";

/// Advances the epoch of `engine` until the engine is dropped.
fn start_epoch_ticker(engine: &Engine) {
    let engine = engine.weak();
    thread::spawn(move || {
        while let Some(engine) = engine.upgrade() {
            engine.increment_epoch();
            drop(engine);
            thread::sleep(EPOCH_TICK);
        }
    });
}

/// The limits of every instance of a lapp backend.
pub struct InstanceLimits {
    pub call_timeout_ms: u64,
    pub memory_limit_bytes: usize,
}

impl InstanceLimits {
    /// The deadline of a call that starts now.
    pub fn call_deadline(&self) -> Instant {
        Instant::now() + Duration::from_millis(self.call_timeout_ms)
    }

    /// The deadline of a call in epoch ticks, rounded up.
    pub fn deadline_ticks(&self) -> u64 {
        self.call_timeout_ms.div_ceil(EPOCH_TICK.as_millis() as u64).max(1)
    }
}

/// The registry of the lapps: what their manifests require and what the user has decided, apart
/// from the instances of their backends, which are started on demand.
pub struct LappsManager {
    engine: Engine,
    /// The root of the default data directories of the lapps.
    data_root: PathBuf,
    limits: InstanceLimits,
    linker: Linker<WasiStates>,
    /// The registry: lapps are added, replaced and removed while the platform runs.
    lapps: HashMap<String, Lapp>,
    settings: LappsSettings,
}

impl LappsManager {
    fn new(settings: LappsSettings) -> Self {
        let mut config = Config::new();
        config.epoch_interruption(true);

        let engine = Engine::new(&config).expect("the engine config is valid");
        start_epoch_ticker(&engine);

        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).expect("the WASI imports link");
        // The host capabilities are always linked; every function checks its permission itself.
        laplace::lapp::front::add_to_linker::<_, HasSelf<WasiStates>>(&mut linker, |states| states)
            .expect("the front imports link");
        laplace::lapp::database::add_to_linker::<_, HasSelf<WasiStates>>(&mut linker, |states| states)
            .expect("the database imports link");
        wasmtime_wasi_http::p2::add_only_http_to_linker_sync(&mut linker).expect("the wasi:http imports link");

        Self {
            engine,
            data_root: settings.data_root.clone(),
            limits: InstanceLimits {
                call_timeout_ms: settings.call_timeout_ms,
                memory_limit_bytes: usize::try_from(settings.memory_limit_mb.saturating_mul(1 << 20))
                    .unwrap_or(usize::MAX),
            },
            linker,
            lapps: HashMap::new(), // RwLock::new(HashMap::new()),
            settings,
        }
    }

    /// Registers the founded lapps and starts the backends of those that are enabled and autoloaded.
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

            manager.lapps.pin().insert(lapp_name, lapp);
        }

        {
            let lapps = manager.lapps.pin();
            for (name, lapp) in &lapps {
                if lapp.is_startup_active()
                    && let Err(err) = manager.instance(name, lapp)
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

    /// Whether the backend of the lapp `name` has an instance.
    pub fn is_running(&self, name: &str) -> bool {
        self.lapps.pin().get(name).is_some_and(|lapp| lapp.is_running())
    }

    /// The registered lapps, sorted by name.
    pub fn lapps(&self) -> Vec<LappInfo> {
        let mut lapps: Vec<_> = self./*registry()*/lapps.pin().iter().map(|(name, lapp)| lapp.info(name)).collect();
        lapps.sort_by(|a, b| a.name.cmp(&b.name));
        lapps
    }

    pub fn restart_lapp(&self, name: &str) -> LappResult<()> {
        let lapps = self.guard();
        let lapp = lapps.stop_lapp(name)?;
        self.instance(name, lapp).map(drop)?;

        Ok(())
    }

    /// Hands a request of the frontend of the lapp `name` to its backend, starting it if needed.
    pub fn handle_http(&self, name: &str, request: &Request) -> LappResult<Response> {
        let lapps = self.guard();
        let lapp = lapps.lapp(name).ok_or_else(|| LappError::NotFound(name.into()))?;
        lapp.check_invoke_back(name)?;
        self.call_handle(name, lapp, request)
    }

    /// Hands a request of the frontend of the lapp `caller` to the backend of the lapp `target`. Both
    /// have to agree: the caller by its manifest and its user, the target by its user. The target
    /// learns the caller from the `x-laplace-lapp` header, which the host sets.
    pub fn request_lapp(&self, caller: &str, requested: &str, request: Request) -> LappResult<Response> {
        let deny = |target: &str, reason| LappError::LappRequestDenied {
            caller: caller.into(),
            target: target.into(),
            reason,
        };
        let method = http::convert::to_method_name(&request.method);
        let path = request.uri.path_and_query.split('?').next().unwrap_or_default();

        let lapps = self.guard();
        let caller_lapp = lapps.lapp(caller).ok_or_else(|| LappError::NotFound(caller.into()))?;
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

        let Some(target_lapp) = lapps.lapp(&target) else {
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
        self.call_handle(&target, target_lapp, &request)
    }

    /// Calls `handle` of the backend of the lapp `name`, starting it if needed.
    fn call_handle(&self, name: &str, lapp: &Lapp, request: &Request) -> LappResult<Response> {
        let mut instance = self.instance(name, lapp)?;
        let state = instance.as_mut().expect("the instance was started");

        state.http_handle(request, &self.limits).map_err(|err| {
            // A component is not entered again after a trap: the next request starts a new instance.
            *instance = None;
            log::debug!("Stop lapp '{name}' after a failed call");
            LappError::wasm_call(name, self.limits.call_timeout_ms, err)
        })
    }

    /// Subscribes the window of the lapp `name` to the messages of its backend, instead of the
    /// subscriber before.
    pub fn subscribe(&self, name: &str, subscriber: Subscriber) -> LappResult<()> {
        let lapps = self.guard();
        let lapp = lapps.lapp(name).ok_or_else(|| LappError::NotFound(name.into()))?;
        lapp.check_invoke_back(name)?;
        lapp.front.set(subscriber);
        Ok(())
    }

    /// Hands a message of the frontend of the lapp `name` to `on-message` of its backend.
    pub fn send_to_back(&self, name: &str, message: &[u8]) -> LappResult<()> {
        let lapps = self.guard();
        let lapp = lapps.lapp(name).ok_or_else(|| LappError::NotFound(name.into()))?;
        lapp.check_invoke_back(name)?;

        let mut instance = self.instance(name, lapp)?;
        let state = instance.as_mut().expect("the instance was started");
        let on_message = state
            .on_message
            .ok_or_else(|| LappError::NoMessageHandler(name.into()))?;

        state.on_message(on_message, message, &self.limits).map_err(|err| {
            *instance = None;
            log::debug!("Stop lapp '{name}' after a failed call");
            LappError::wasm_call(name, self.limits.call_timeout_ms, err)
        })
    }

    // The instance of the lapp backend, started if it is not running yet.
    fn instance<'a>(&self, name: &str, lapp: &'a Lapp) -> LappResult<MutexGuard<'a, Option<LappState>>> {
        // Only this lapp waits while its component compiles.
        let mut instance = lapp.lock_instance();
        if instance.is_none() {
            log::debug!("Start lapp '{name}'");

            let back_path = lapp
                .back_path
                .as_deref()
                .ok_or_else(|| LappError::NoBackend(name.into()))?;

            let compiled = lapp
                .compiled(&self.engine, &self.linker, back_path)
                .and_then(|compiled| compiled.clone().ok_or_else(|| anyhow!("Compiled lapp is none")))
                .map_err(|error| LappError::Start {
                    name: name.into(),
                    error,
                })?;
            let context = lapp
                .instance_context(name, &self.data_root)
                .map_err(|error| LappError::Start {
                    name: name.into(),
                    error,
                })?;
            let mut state =
                LappState::new(&self.engine, name.into(), &compiled.pre, context, &self.limits).map_err(|error| {
                    LappError::Start {
                        name: name.into(),
                        error,
                    }
                })?;
            state.on_message = compiled.on_message;

            if let Some(init) = compiled.init {
                let previous_version = lapp.previous_version();
                state
                    .init(init, previous_version.as_deref(), &self.limits)
                    .map_err(|err| LappError::wasm_call(name, self.limits.call_timeout_ms, err))?
                    .map_err(|message| LappError::Init {
                        name: name.into(),
                        message,
                    })?;
            }
            lapp.remember_version();
            *instance = Some(state);
        }
        Ok(instance)
    }

    pub fn guard(&self) -> LappsGuard<'_> {
        LappsGuard {
            guard: self.lapps.guard(),
            lapps: &self.lapps,
            settings: &self.settings,
        }
    }
}

pub struct LappsGuard<'a> {
    guard: LocalGuard<'a>,
    lapps: &'a HashMap<String, Lapp>,
    settings: &'a LappsSettings,
}

impl LappsGuard<'_> {
    pub fn lapp(&self, name: &str) -> Option<&Lapp> {
        self.lapps.get(name, &self.guard)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.lapps.keys(&self.guard).map(String::as_str)
    }

    /// Reads the lapp `name` from the disk and puts it into the registry, instead of the one that is
    /// there: its backend is stopped, waiting for a call in progress, and its compiled component is
    /// dropped with it, so the next request starts the new backend.
    pub fn register(&self, name: &str) -> LappResult<&Lapp> {
        let lapp_dir = self.settings.back_root.join(name);
        let lapp = Lapp::read(self.settings, name, &lapp_dir)?;
        if let Some(old) = self.lapps.insert(name.into(), lapp, &self.guard) {
            old.lock_instance().take();
        }
        self.lapp(name).ok_or_else(|| LappError::NotFound(name.into()))
    }

    /// Takes the lapp `name` out of the registry, stopping its backend.
    pub fn unregister(&self, name: &str) -> Option<&Lapp> {
        let lapp = self.lapps.remove(name, &self.guard)?;
        lapp.lock_instance().take();
        Some(lapp)
    }

    /// Applies `query` to the user settings of its lapp, saves them and returns the applied part.
    ///
    /// Disabling the lapp or changing its permissions stops its running backend; the next one is
    /// started as usual, on the first request.
    pub fn update_lapp(&self, query: UpdateQuery) -> LappResult<(&Lapp, UpdateQuery)> {
        let name = &query.lapp_name;
        let lapp = self.lapp(name).ok_or_else(|| LappError::NotFound(name.clone()))?;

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
            || updated.changes_hosts_of(LappSide::Back);

        if stops && lapp.lock_instance().take().is_some() {
            log::debug!("Stop lapp '{}'", lapp.manifest_settings.lapp_name);
        }

        Ok((lapp, updated))
    }

    /// Stops the backend of the lapp `name`, waiting for a call in progress; the next request starts
    /// it anew. The user decisions are not changed, and an open window stays open.
    pub fn stop_lapp(&self, name: &str) -> LappResult<&Lapp> {
        let lapp = self.lapp(name).ok_or_else(|| LappError::NotFound(name.into()))?;

        if lapp.lock_instance().take().is_some() {
            log::debug!("Stop lapp '{name}'");
        }

        Ok(lapp)
    }

    /// Whether a window may be opened for the lapp `name`.
    pub fn check_open(&self, name: &str) -> LappResult<&Lapp> {
        let lapp = self.lapp(name).ok_or_else(|| LappError::NotFound(name.into()))?;

        if lapp.user_settings_read().enabled() {
            Ok(lapp)
        } else {
            Err(LappError::NotEnabled(name.into()))
        }
    }
}

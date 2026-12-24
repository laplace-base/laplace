//! The actor of a lapp: the owner of its backend. Everything that calls the backend is a message in
//! its queue, so the calls of a lapp go one by one and the backend needs no lock. The others reach
//! the actor through its [`BackHandle`], and learn what the backend is doing from the status the
//! actor publishes.
//!
//! A call of the backend is a future the actor waits for together with the termination signal and
//! the deadline of the call, if the lapp has one: dropping the future is what interrupts the call.
//!
//! Code of a backend that computes gives way to the actor only when the epoch of the engine
//! advances, and nothing advances it by the clock: a termination does, and those who wait for an
//! answer do at the deadline of the work. So backends that compute do not take turns on a thread.

use std::any::Any;
use std::future::{self, Future};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use futures::FutureExt;
use laplace_domain::lapp::name::LappName;
use laplace_settings::lapp::BackState;
use tokio::runtime::Handle;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot, watch};
use truba::{Context, Message, MpscChannel, Reply, SpawnOptions};
use wasmtime::Engine;
use wasmtime::component::Linker;

use crate::api::http::{Request, Response};
use crate::database::CallInterrupt;
use crate::lapps::{Compiled, Lapp, LappError, LappResult, LappState, compile};
use crate::wasi::WasiStates;

/// What the backends of all the lapps are run with.
pub struct BackWasm {
    pub engine: Engine,
    pub linker: Linker<WasiStates>,
    /// The root of the default data directories of the lapps.
    pub data_root: PathBuf,
    pub memory_limit_bytes: usize,
    /// How long a call runs before it is noted in the log, once: a call has no deadline of its own.
    pub long_call: Duration,
}

/// What the backend of a lapp is doing and what is asked of it: told by its actor, but for the
/// two requests, which those who ask set through the [`BackHandle`].
#[derive(Debug, Default, Clone, Copy)]
pub struct BackStatus {
    pub state: BackState,

    /// When the call in progress has started.
    pub busy_since: Option<Instant>,

    /// The deadline of the work in progress, if the lapp has one: for those who wait for the work,
    /// to make the backend notice it.
    pub deadline: Option<Instant>,

    /// A stop is in the queue of the actor, behind the calls before it.
    pub stopping: bool,

    /// An update or a removal of the lapp waits for the backend: it takes no requests.
    pub closed: bool,
}

/// Whether a request is still waited for in the queue: taken by the actor when it gets to the
/// request, or by its sender when the request has waited too long — by one of them only.
#[derive(Clone, Default)]
struct Claim(Arc<AtomicBool>);

impl Claim {
    /// True for the first to take it.
    fn take(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }
}

/// What is asked of the backend of a lapp, in the order of the asking.
enum LappMessage {
    /// A request for `handler.handle`.
    Http {
        request: Request,
        claim: Claim,
        reply_sender: oneshot::Sender<LappResult<Response>>,
    },

    /// A message of the frontend for `front-handler.on-message`.
    Front {
        message: Vec<u8>,
        claim: Claim,
        reply_sender: oneshot::Sender<LappResult<()>>,
    },

    /// Starts the backend, if it is not running.
    Start {
        reply_sender: Option<oneshot::Sender<LappResult<()>>>,
    },

    /// Stops the backend after everything that is in the queue before.
    Stop,
}

/// How many messages wait in the queue of a lapp: one more is refused, the lapp is busy.
pub const QUEUE_CAPACITY: usize = 128;

impl Message for LappMessage {
    type Channel = MpscChannel<Self>;

    const CAPACITY: usize = QUEUE_CAPACITY;
}

impl LappMessage {
    /// Answers the message that is not handled with `error`.
    fn refuse(self, error: impl FnOnce() -> LappError) {
        match self {
            Self::Http {
                claim, reply_sender, ..
            } => {
                if claim.take() {
                    reply_sender.reply(Err(error()));
                }
            },
            Self::Front {
                claim, reply_sender, ..
            } => {
                if claim.take() {
                    reply_sender.reply(Err(error()));
                }
            },
            Self::Start { reply_sender } => {
                if let Some(reply_sender) = reply_sender {
                    reply_sender.reply(Err(error()));
                }
            },
            Self::Stop => {},
        }
    }
}

/// Stops the backend at once, past the queue: the call in progress is dropped and the queue is
/// refused.
struct Terminate {
    reply_sender: oneshot::Sender<()>,
}

impl Message for Terminate {
    type Channel = MpscChannel<Self>;

    const CAPACITY: usize = 4;
}

/// Opens the backend for requests again when dropped ([`BackHandle::close`]).
pub struct Closing(watch::Sender<BackStatus>);

impl Drop for Closing {
    fn drop(&mut self) {
        self.0.send_modify(|status| status.closed = false);
    }
}

/// The way to the backend of a lapp: the senders of its actor and the status the actor publishes.
#[derive(Clone)]
pub struct BackHandle {
    name: LappName,
    messages: mpsc::Sender<LappMessage>,
    terminate: mpsc::Sender<Terminate>,
    status: watch::Sender<BackStatus>,
    interrupt: Arc<CallInterrupt>,
    /// Its epoch is what makes running code of a backend give way to the actor.
    engine: Engine,
}

impl BackHandle {
    pub fn status(&self) -> BackStatus {
        *self.status.borrow()
    }

    fn stopping_error(&self) -> LappError {
        LappError::Stopping(self.name)
    }

    /// Puts `message` into the queue of the actor, if there is room and the backend takes requests.
    fn send(&self, message: LappMessage) -> LappResult<()> {
        if self.status().closed {
            return Err(self.stopping_error());
        }
        self.messages.try_send(message).map_err(|err| match err {
            TrySendError::Full(_) => LappError::Busy(self.name),
            TrySendError::Closed(_) => self.stopping_error(),
        })
    }

    /// Asks the backend and waits for the answer. A request the backend has not got to in
    /// `queue_timeout` is taken back, unless the backend is starting; one it has started is waited
    /// for to its end.
    async fn ask<R>(
        &self,
        queue_timeout: Duration,
        make: impl FnOnce(Claim, oneshot::Sender<LappResult<R>>) -> LappMessage,
    ) -> LappResult<R> {
        let claim = Claim::default();
        let (reply_sender, answer) = oneshot::channel();
        self.send(make(claim.clone(), reply_sender))?;
        self.answer(answer, Some((&claim, queue_timeout))).await
    }

    /// Waits for the answer of the actor to a request that may wait in its queue for `queued` at
    /// most. Whoever waits for an answer also keeps the deadlines of the backend, see
    /// [`Self::keep_deadlines`].
    async fn answer<R>(
        &self,
        answer: oneshot::Receiver<LappResult<R>>,
        queued: Option<(&Claim, Duration)>,
    ) -> LappResult<R> {
        tokio::select! {
            answer = answer => answer.unwrap_or_else(|_| Err(self.stopping_error())),
            busy = self.taken_back(queued) => Err(busy),
            () = self.keep_deadlines() => unreachable!("the deadlines are kept without an end"),
        }
    }

    /// Ends when the request has waited in the queue for its `queued` time and is taken back from
    /// the actor, with the error to answer it with. Never ends for a request that does not wait in
    /// the queue, or that the actor has got to: that one is waited for to its end.
    async fn taken_back(&self, queued: Option<(&Claim, Duration)>) -> LappError {
        let Some((claim, timeout)) = queued else {
            return future::pending().await;
        };

        loop {
            tokio::time::sleep(timeout).await;
            // The start of the backend — its compilation, on a slow device — is not the queue: the
            // requests that have come meanwhile wait for it, and then for their turn.
            if self.status().state != BackState::Starting {
                break;
            }
        }

        if claim.take() {
            LappError::Busy(self.name)
        } else {
            future::pending().await
        }
    }

    /// Makes the backend notice the deadlines of its work, for as long as this is waited for; never
    /// ends. Code that computes gives way to the actor only when the epoch advances, and nothing
    /// advances it by the clock: at a deadline the actor publishes, this does, once — the actor
    /// then looks at the clock itself.
    async fn keep_deadlines(&self) {
        let mut status = self.status.subscribe();
        loop {
            // The handle holds a sender of the status: the waiting does not fail.
            let Ok(Some(deadline)) = status
                .wait_for(|status| status.deadline.is_some())
                .await
                .map(|status| status.deadline)
            else {
                return future::pending().await;
            };

            let mut work_is_over = pin!(status.wait_for(|status| status.deadline != Some(deadline)));
            if tokio::time::timeout_at(deadline.into(), &mut work_is_over)
                .await
                .is_err()
            {
                self.engine.increment_epoch();
                work_is_over.await.ok();
            }
        }
    }

    /// Calls `handle` of the backend, starting it if needed.
    pub async fn request(&self, request: Request, queue_timeout: Duration) -> LappResult<Response> {
        self.ask(queue_timeout, |claim, reply_sender| LappMessage::Http {
            request,
            claim,
            reply_sender,
        })
        .await
    }

    /// Calls `on-message` of the backend, starting it if needed.
    pub async fn send_front(&self, message: Vec<u8>, queue_timeout: Duration) -> LappResult<()> {
        self.ask(queue_timeout, |claim, reply| LappMessage::Front {
            message,
            claim,
            reply_sender: reply,
        })
        .await
    }

    /// Starts the backend, if it is not running, and waits for it.
    pub async fn start(&self) -> LappResult<()> {
        let (reply_sender, answer) = oneshot::channel();
        self.send(LappMessage::Start {
            reply_sender: Some(reply_sender),
        })?;
        self.answer(answer, None).await
    }

    /// Tells the backend to start, without waiting for it: a failure goes to the log.
    pub fn start_in_background(&self) -> LappResult<()> {
        self.send(LappMessage::Start { reply_sender: None })
    }

    /// Stops the backend after the calls that are in its queue; whether it has stopped in `wait`.
    /// If not, the stop stays in the queue, and the next asking waits for the same one.
    pub async fn stop(&self, wait: Duration) -> bool {
        let asked = self
            .status
            .send_if_modified(|status| !std::mem::replace(&mut status.stopping, true));
        if asked {
            let (messages, status) = (self.messages.clone(), self.status.clone());
            // A stop is not refused by a full queue: it waits for room, whoever has asked for it.
            tokio::spawn(async move {
                if messages.send(LappMessage::Stop).await.is_err() {
                    status.send_modify(|status| status.stopping = false);
                }
            });
        }

        let mut status = self.status.subscribe();
        tokio::time::timeout(wait, status.wait_for(|status| !status.stopping))
            .await
            .is_ok()
    }

    /// Stops the backend at once: its call in progress is interrupted, and the requests in its
    /// queue are refused.
    pub async fn terminate(&self) {
        let (terminate, interrupt, engine) = (self.terminate.clone(), self.interrupt.clone(), self.engine.clone());
        // A task of its own: the flag and the signal go together even if the caller is gone.
        let terminated = tokio::spawn(async move {
            // Interrupts what dropping the call does not: a database statement.
            interrupt.set_terminating(true);
            let (reply_sender, answer) = oneshot::channel();
            let sent = terminate.send(Terminate { reply_sender }).await.is_ok();
            // Code that computes gives way to the actor at the next epoch. After the signal, not
            // before: the actor that finds no signal lets the code go on, for good.
            engine.increment_epoch();
            if !sent || answer.await.is_err() {
                interrupt.set_terminating(false);
            }
        });
        terminated.await.ok();
    }

    /// Closes the backend for requests until the returned guard is dropped: for an update or a
    /// removal of the lapp, so that nothing starts the backend anew behind its stop.
    pub fn close(&self) -> Closing {
        self.status.send_modify(|status| status.closed = true);
        Closing(self.status.clone())
    }
}

/// What the actor of a lapp receives from: made with its [`BackHandle`].
pub struct BackInputs {
    messages: mpsc::Receiver<LappMessage>,
    terminate: mpsc::Receiver<Terminate>,
}

/// The handle of the backend of the lapp `name` and the inputs of its actor, which is yet to be
/// started ([`spawn`]).
pub fn channels(ctx: &Context<LappName>, name: LappName, engine: &Engine) -> (BackHandle, BackInputs) {
    let actor_id = name.to_owned();
    let handle = BackHandle {
        name,
        messages: ctx.actor_sender::<LappMessage>(actor_id),
        terminate: ctx.actor_sender::<Terminate>(actor_id),
        status: watch::Sender::new(BackStatus::default()),
        interrupt: Default::default(),
        engine: engine.clone(),
    };
    let inputs = BackInputs {
        messages: ctx.actor_receiver::<LappMessage>(actor_id),
        terminate: ctx.actor_receiver::<Terminate>(actor_id),
    };
    // The context keeps a sender of every channel it has made. Taken out of it, the queue is held
    // by the handle alone, and closes when the last handle is gone.
    ctx.extract_actor_channel::<LappMessage>(&actor_id);
    ctx.extract_actor_channel::<Terminate>(&actor_id);
    (handle, inputs)
}

/// Why a piece of work of the backend has not come to its end.
enum Interrupt {
    Terminated(Terminate),
    TimedOut,
    Panicked(String),
}

/// The deadline of a piece of work: the timeout of the lapp and when it is over.
type Deadline = Option<(Duration, Instant)>;

/// What the actor works with besides the backend itself. Apart from the backend, since a call
/// borrows this while the instance is out of the actor.
struct BackEnv {
    name: LappName,
    lapp: Arc<Lapp>,
    wasm: Arc<BackWasm>,
    status: watch::Sender<BackStatus>,
    interrupt: Arc<CallInterrupt>,
}

struct BackActor {
    env: BackEnv,
    compiled: Option<Compiled>,
    /// Taken for the time of a call and put back only if the call is a success: a component is
    /// not entered again after a trap, and an interrupted call leaves nothing to enter.
    instance: Option<LappState>,
}

/// Starts the actor of the backend of `lapp` on `runtime`, with the inputs of `handle`. The actor
/// has no handle of its own: it ends when it is stopped by its name, or when the last handle of
/// its backend is gone.
pub fn spawn(
    ctx: &Context<LappName>,
    runtime: &Handle,
    lapp: Arc<Lapp>,
    handle: &BackHandle,
    inputs: BackInputs,
    wasm: Arc<BackWasm>,
) {
    let actor_id = lapp.name;
    let mut actor = BackActor {
        env: BackEnv {
            name: actor_id,
            status: handle.status.clone(),
            interrupt: handle.interrupt.clone(),
            lapp,
            wasm,
        },
        compiled: None,
        instance: None,
    };
    let BackInputs {
        messages: mut messages_in,
        terminate: mut terminate_in,
    } = inputs;
    let options = SpawnOptions::new().name(format!("lapp {actor_id}")).on(runtime.clone());
    let ctx = ctx.clone();

    truba::spawn_actor_event_loop!(ctx, actor_id, with options, {
        Some(terminate) = terminate_in.recv() => actor.terminate(terminate, &mut messages_in),
        message = messages_in.recv() => {
            // Nobody holds the handle of the backend any more.
            let Some(message) = message else {
                log::debug!("The actor of lapp '{}' is left without its handle", actor.env.name);
                break;
            };
            if let Some(terminate) = actor.handle(message, &mut terminate_in).await {
                actor.terminate(terminate, &mut messages_in);
            }
        },
    });
}

impl BackActor {
    fn stop(&mut self) {
        if self.instance.take().is_some() {
            log::debug!("Stop lapp '{}'", self.env.name);
        }
        self.env.status.send_modify(|status| {
            status.state = BackState::Stopped;
            status.busy_since = None;
            status.stopping = false;
        });
    }

    /// Drops the backend and refuses everything that is in the queue.
    fn terminate(&mut self, terminate: Terminate, messages_in: &mut mpsc::Receiver<LappMessage>) {
        log::warn!("Terminate lapp '{}'", self.env.name);
        while let Ok(message) = messages_in.try_recv() {
            message.refuse(|| LappError::Terminated(self.env.name));
        }
        self.stop();
        self.env.interrupt.set_terminating(false);
        terminate.reply_sender.reply(());
    }

    /// Handles a message of the queue; a termination that has come meanwhile is handed back.
    async fn handle(
        &mut self,
        message: LappMessage,
        terminate_in: &mut mpsc::Receiver<Terminate>,
    ) -> Option<Terminate> {
        // An update or a removal of the lapp waits for the backend to stop: nothing starts it.
        if self.env.status.borrow().closed && !matches!(message, LappMessage::Stop) {
            message.refuse(|| LappError::Stopping(self.env.name));
            return None;
        }

        match message {
            LappMessage::Stop => {
                self.stop();
                None
            },
            LappMessage::Start { reply_sender: reply } => {
                let started = self.started(terminate_in).await.map(|started| {
                    started.map(|state| {
                        self.instance = Some(state);
                        self.env.set_state(BackState::Running);
                    })
                });
                let (result, terminate) = self.split(started);
                match (reply, result) {
                    (Some(reply), result) => drop(reply.reply(result)),
                    (None, Err(err)) => log::error!("{err}"),
                    (None, Ok(())) => {},
                }
                terminate
            },
            LappMessage::Http {
                request,
                claim,
                reply_sender: reply,
            } => {
                // The sender has given up on the request, or is gone.
                if !claim.take() || reply.is_closed() {
                    return None;
                }
                let called = self
                    .call(terminate_in, async |state, deadline| {
                        state.http_handle(&request, deadline).await
                    })
                    .await;
                let (result, terminate) = self.split(called);
                reply.reply(result);
                terminate
            },
            LappMessage::Front {
                message,
                claim,
                reply_sender: reply,
            } => {
                if !claim.take() || reply.is_closed() {
                    return None;
                }
                // Known by the compiled backend: no instance is started to learn it.
                let has_handler = self.compile().await.map(|compiled| compiled.on_message.is_some());
                let called = match has_handler {
                    Ok(true) => {
                        self.call(terminate_in, async |state, deadline| {
                            state.on_message(&message, deadline).await
                        })
                        .await
                    },
                    Ok(false) => Ok(Err(LappError::NoMessageHandler(self.env.name))),
                    Err(err) => Ok(Err(err)),
                };
                let (result, terminate) = self.split(called);
                reply.reply(result);
                terminate
            },
        }
    }

    fn split<T>(&self, result: Result<LappResult<T>, Terminate>) -> (LappResult<T>, Option<Terminate>) {
        match result {
            Ok(result) => (result, None),
            Err(terminate) => (Err(LappError::Terminated(self.env.name)), Some(terminate)),
        }
    }

    /// Calls the backend, starting it first if it is not running. The start and the call are each
    /// waited for with the termination and their own deadline; the state of the backend is told
    /// before the result is.
    async fn call<T>(
        &mut self,
        terminate_in: &mut mpsc::Receiver<Terminate>,
        call: impl AsyncFnOnce(&mut LappState, Option<Instant>) -> wasmtime::Result<T>,
    ) -> Result<LappResult<T>, Terminate> {
        let mut state = match self.started(terminate_in).await? {
            Ok(state) => state,
            Err(err) => return Ok(Err(err)),
        };

        let env = &self.env;
        env.set_state(BackState::Busy);
        let deadline = env.deadline();
        let call = async {
            call(&mut state, deadline.map(|(_, at)| at))
                .await
                .map_err(|err| env.handle_error(err))
        };
        let called = env.interruptible(terminate_in, deadline, call).await;
        if called.is_err() {
            log::debug!("Stop lapp '{}' after a failed call", self.env.name);
        }

        self.instance = called.as_ref().is_ok_and(|result| result.is_ok()).then_some(state);
        if self.instance.is_some() {
            self.env.set_state(BackState::Running);
        }
        called
    }

    /// The instance of the backend, taken out of the actor: the one that is running, or a new one.
    async fn started(
        &mut self,
        terminate_in: &mut mpsc::Receiver<Terminate>,
    ) -> Result<LappResult<LappState>, Terminate> {
        if let Some(state) = self.instance.take() {
            return Ok(Ok(state));
        }

        self.env.set_state(BackState::Starting);
        let compiled = match self.compile().await {
            Ok(compiled) => compiled.clone(),
            Err(err) => {
                self.env.set_state(BackState::Stopped);
                return Ok(Err(err));
            },
        };
        let env = &self.env;
        let deadline = env.deadline();
        let start = env.start(&compiled, deadline.map(|(_, at)| at));
        env.interruptible(terminate_in, deadline, start).await
    }

    /// The compiled backend: compiled on the first start, a failure is not kept.
    async fn compile(&mut self) -> LappResult<&Compiled> {
        if self.compiled.is_none() {
            log::debug!("Compile lapp '{}'", self.env.name);

            let start_error = |error| LappError::Start {
                name: self.env.name,
                error,
            };
            let back_path = self
                .env
                .lapp
                .back_path()
                .ok_or_else(|| LappError::NoBackend(self.env.name))?
                .to_owned();
            let wasm = self.env.wasm.clone();
            let compiled = tokio::task::spawn_blocking(move || compile(&wasm.engine, &wasm.linker, &back_path))
                .await
                .map_err(|err| start_error(anyhow!("The compilation has failed: {err}")))?
                .map_err(start_error)?;
            self.compiled = Some(compiled);
        }
        Ok(self.compiled.as_ref().expect("the backend is compiled"))
    }
}

impl BackEnv {
    /// Tells the state of the backend: before the request that has changed it is answered.
    fn set_state(&self, state: BackState) {
        self.status.send_modify(|status| {
            status.state = state;
            status.busy_since = (state == BackState::Busy).then(Instant::now);
        });
    }

    fn deadline(&self) -> Deadline {
        self.lapp
            .call_timeout()
            .map(|timeout| (timeout, Instant::now() + timeout))
    }

    fn handle_error(&self, error: wasmtime::Error) -> LappError {
        LappError::Handle { name: self.name, error }
    }

    /// A new instance of the compiled backend, with its `init` done.
    async fn start(&self, compiled: &Compiled, deadline: Option<Instant>) -> LappResult<LappState> {
        let name = self.name;
        log::debug!("Start lapp '{name}'");

        let start_error = |error| LappError::Start { name, error };
        let context = self
            .lapp
            .instance_context(&self.wasm.data_root, self.interrupt.clone())
            .map_err(start_error)?;
        let data_dir = context.data_dir.clone();
        let mut state = LappState::new(&self.wasm.engine, name, compiled, context, self.wasm.memory_limit_bytes)
            .await
            .map_err(start_error)?;

        if let Some(init) = compiled.init {
            let last_run_version = self.lapp.user_settings_read().state.last_run_version.clone();
            state
                .init(
                    init,
                    last_run_version.as_deref(),
                    self.lapp.manifest_settings.version(),
                    deadline,
                )
                .await
                .map_err(|err| self.handle_error(err))?
                .map_err(|message| LappError::Init { name, message })?;
        }
        self.lapp.remember_version(&self.wasm.data_root, &data_dir);
        Ok(state)
    }

    /// Tells the deadline of the work in progress to those who wait for it. Only a change is told:
    /// work without a deadline, the usual one, wakes nobody up.
    fn publish_deadline(&self, deadline: Option<Instant>) {
        self.status
            .send_if_modified(|status| std::mem::replace(&mut status.deadline, deadline) != deadline);
    }

    /// Waits for `work` together with the termination and the deadline. Work that has not come to
    /// its end — interrupted, or failed — leaves the backend stopped: what it worked on is dropped.
    async fn interruptible<T>(
        &self,
        terminate_in: &mut mpsc::Receiver<Terminate>,
        deadline: Deadline,
        work: impl Future<Output = LappResult<T>>,
    ) -> Result<LappResult<T>, Terminate> {
        let at = deadline.map(|(_, at)| at);
        self.publish_deadline(at);

        let long = self.wasm.long_call;
        let long_call = tokio::time::sleep(long);
        let timer = sleep_until(at.map(Into::into));
        let work = AssertUnwindSafe(work).catch_unwind();
        tokio::pin!(long_call, timer, work);
        // By the clock, not by the timer alone: the timers of a runtime whose threads compute may
        // be late, and code that has given way once does not do it again by itself.
        let mut timed_out = future::poll_fn(|cx| {
            if at.is_some_and(|at| Instant::now() >= at) {
                Poll::Ready(())
            } else {
                timer.as_mut().poll(cx)
            }
        });

        let mut done = loop {
            tokio::select! {
                biased;
                Some(terminate) = terminate_in.recv() => break Err(Interrupt::Terminated(terminate)),
                () = &mut timed_out => break Err(Interrupt::TimedOut),
                result = &mut work => break result.map_err(|panic| Interrupt::Panicked(panic_message(&*panic).into())),
                () = &mut long_call, if !long_call.is_elapsed() => {
                    log::warn!("A call of lapp '{}' runs for more than {long:?}", self.name);
                },
            }
        };

        // The termination has interrupted a database statement and the work has gone on to its
        // end: it is terminated all the same, the signal is on its way.
        if !matches!(done, Err(Interrupt::Terminated(_)))
            && self.interrupt.is_terminating()
            && let Some(terminate) = terminate_in.recv().await
        {
            done = Err(Interrupt::Terminated(terminate));
        }

        self.publish_deadline(None);
        let result = match done {
            Ok(result) => result,
            Err(Interrupt::Terminated(terminate)) => return Err(terminate),
            Err(Interrupt::TimedOut) => Err(LappError::Timeout {
                name: self.name,
                timeout_ms: deadline.map_or(0, |(timeout, _)| timeout.as_millis() as u64),
            }),
            Err(Interrupt::Panicked(message)) => {
                Err(self.handle_error(wasmtime::Error::msg(format!("the host has panicked: {message}"))))
            },
        };
        if result.is_err() {
            self.set_state(BackState::Stopped);
        }
        Ok(result)
    }
}

/// Waits until `at`; for ever without it.
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => future::pending().await,
    }
}

fn panic_message(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic")
}

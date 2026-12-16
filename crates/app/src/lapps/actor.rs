//! The actor of a lapp: the owner of its backend. Everything that calls the backend is a message in
//! its queue, so the calls of a lapp go one by one and the backend needs no lock.
//!
//! A call of the backend is a future the actor waits for together with the termination signal and
//! the deadline of the call, if the lapp has one: dropping the future is what interrupts the call.

use std::any::Any;
use std::future;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::anyhow;
use futures::FutureExt;
use laplace_settings::lapp::BackState;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, watch};
use truba::{Context, Message, MpscChannel, Reply, SpawnOptions};
use wasmtime::Engine;
use wasmtime::component::Linker;

use crate::api::http::{Request, Response};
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

/// Whether a request is still waited for in the queue: taken by the actor when it gets to the
/// request, or by its sender when the request has waited too long — by one of them only.
#[derive(Clone, Default)]
pub struct Claim(Arc<AtomicBool>);

impl Claim {
    /// True for the first to take it.
    pub fn take(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }
}

/// What is asked of the backend of a lapp, in the order of the asking.
pub enum LappMessage {
    /// A request for `handler.handle`.
    Http {
        request: Request,
        claim: Claim,
        reply: oneshot::Sender<LappResult<Response>>,
    },

    /// A message of the frontend for `front-handler.on-message`.
    Front {
        message: Vec<u8>,
        claim: Claim,
        reply: oneshot::Sender<LappResult<()>>,
    },

    /// Starts the backend, if it is not running.
    Start {
        reply: Option<oneshot::Sender<LappResult<()>>>,
    },

    /// Stops the backend after everything that is in the queue before.
    Stop { stopped: watch::Sender<bool> },
}

/// How many messages wait in the queue of a lapp: one more is refused, the lapp is busy.
pub const QUEUE_CAPACITY: usize = 64;

impl Message for LappMessage {
    type Channel = MpscChannel<Self>;

    const CAPACITY: usize = QUEUE_CAPACITY;
}

impl LappMessage {
    /// Answers the message that is not handled with `error`; a stop is done either way.
    fn refuse(self, error: impl FnOnce() -> LappError) {
        match self {
            Self::Http { claim, reply, .. } => {
                if claim.take() {
                    reply.reply(Err(error()));
                }
            },
            Self::Front { claim, reply, .. } => {
                if claim.take() {
                    reply.reply(Err(error()));
                }
            },
            Self::Start { reply } => {
                if let Some(reply) = reply {
                    reply.reply(Err(error()));
                }
            },
            Self::Stop { stopped } => drop(stopped.send(true)),
        }
    }
}

/// Stops the backend at once, past the queue: the call in progress is dropped and the queue is
/// refused.
pub struct Terminate {
    pub reply: oneshot::Sender<()>,
}

impl Message for Terminate {
    type Channel = MpscChannel<Self>;

    const CAPACITY: usize = 4;
}

/// The senders of the actor of a lapp.
#[derive(Clone)]
pub struct ActorHandle {
    pub messages: mpsc::Sender<LappMessage>,
    pub terminate: mpsc::Sender<Terminate>,
}

enum Work {
    Start,
    Http(Request),
    Front(Vec<u8>),
}

enum Done {
    Started,
    Response(Response),
    Sent,
}

struct LappActor {
    name: String,
    lapp: Arc<Lapp>,
    back: Arc<BackWasm>,
    compiled: Option<Compiled>,
    instance: Option<LappState>,
}

/// Starts the actor of the lapp `name` on `runtime`.
pub fn spawn(ctx: &Context<String>, runtime: &Handle, name: &str, lapp: Arc<Lapp>, back: Arc<BackWasm>) -> ActorHandle {
    let actor_id = name.to_owned();
    let handle = ActorHandle {
        messages: ctx.actor_sender::<LappMessage>(actor_id.clone()),
        terminate: ctx.actor_sender::<Terminate>(actor_id.clone()),
    };
    let mut messages_in = ctx.actor_receiver::<LappMessage>(actor_id.clone());
    let mut terminate_in = ctx.actor_receiver::<Terminate>(actor_id.clone());
    let mut actor = LappActor {
        name: actor_id.clone(),
        lapp,
        back,
        compiled: None,
        instance: None,
    };
    let options = SpawnOptions::new().name(format!("lapp {name}")).on(runtime.clone());
    let ctx = ctx.clone();

    truba::spawn_actor_event_loop!(ctx, actor_id, with options, {
        Some(terminate) = terminate_in.recv() => actor.terminate(terminate, &mut messages_in),
        Some(message) = messages_in.recv() => {
            if let Some(terminate) = actor.handle(message, &mut terminate_in).await {
                actor.terminate(terminate, &mut messages_in);
            }
        },
    });
    handle
}

impl LappActor {
    fn stop(&mut self) {
        if self.instance.take().is_some() {
            log::debug!("Stop lapp '{}'", self.name);
        }
        self.lapp.set_back_state(BackState::Stopped);
    }

    /// Drops the backend and refuses everything that is in the queue.
    fn terminate(&mut self, terminate: Terminate, messages_in: &mut mpsc::Receiver<LappMessage>) {
        log::warn!("Terminate lapp '{}'", self.name);
        self.stop();
        while let Ok(message) = messages_in.try_recv() {
            message.refuse(|| LappError::Terminated(self.name.clone()));
        }
        self.lapp.terminating().store(false, Ordering::Release);
        terminate.reply.reply(());
    }

    /// Handles a message of the queue; a termination that has come meanwhile is handed back.
    async fn handle(
        &mut self,
        message: LappMessage,
        terminate_in: &mut mpsc::Receiver<Terminate>,
    ) -> Option<Terminate> {
        // An update or a removal of the lapp waits for the backend to stop: nothing starts it.
        if self.lapp.is_closing() && !matches!(message, LappMessage::Stop { .. }) {
            message.refuse(|| LappError::Stopping(self.name.clone()));
            return None;
        }

        match message {
            LappMessage::Stop { stopped } => {
                self.stop();
                stopped.send(true).ok();
                None
            },
            LappMessage::Start { reply } => {
                let result = self.run(Work::Start, terminate_in).await;
                let (result, terminate) = self.split(result);
                match (reply, result.map(drop)) {
                    (Some(reply), result) => drop(reply.reply(result)),
                    (None, Err(err)) => log::error!("{err}"),
                    (None, Ok(())) => {},
                }
                terminate
            },
            LappMessage::Http { request, claim, reply } => {
                // The sender has given up on the request, or is gone.
                if !claim.take() || reply.is_closed() {
                    return None;
                }
                let result = self.run(Work::Http(request), terminate_in).await;
                let (result, terminate) = self.split(result);
                reply.reply(result.map(|done| match done {
                    Done::Response(response) => response,
                    Done::Started | Done::Sent => unreachable!("a request is answered with a response"),
                }));
                terminate
            },
            LappMessage::Front { message, claim, reply } => {
                if !claim.take() || reply.is_closed() {
                    return None;
                }
                let result = self.run(Work::Front(message), terminate_in).await;
                let (result, terminate) = self.split(result);
                reply.reply(result.map(drop));
                terminate
            },
        }
    }

    fn split<T>(&self, result: Result<LappResult<T>, Terminate>) -> (LappResult<T>, Option<Terminate>) {
        match result {
            Ok(result) => (result, None),
            Err(terminate) => (Err(LappError::Terminated(self.name.clone())), Some(terminate)),
        }
    }

    /// Does `work`, starting the backend first if it is not running. The start and the call are
    /// each waited for with the termination and their own deadline; the state of the backend is
    /// told before the result is.
    async fn run(
        &mut self,
        work: Work,
        terminate_in: &mut mpsc::Receiver<Terminate>,
    ) -> Result<LappResult<Done>, Terminate> {
        let mut result = Ok(Done::Started);

        if self.instance.is_none() {
            self.lapp.set_back_state(BackState::Starting);
            result = match self.compile().await {
                Ok(()) => self.interruptible(Work::Start, terminate_in).await?,
                Err(err) => Err(err),
            };
        }
        if result.is_ok() && !matches!(work, Work::Start) {
            self.lapp.set_back_state(BackState::Busy);
            result = self.interruptible(work, terminate_in).await?;
        }

        self.lapp.set_back_state(if self.instance.is_some() {
            BackState::Running
        } else {
            BackState::Stopped
        });
        Ok(result)
    }

    /// Compiles the backend on the first start; a failure is not kept.
    async fn compile(&mut self) -> LappResult<()> {
        if self.compiled.is_some() {
            return Ok(());
        }
        log::debug!("Compile lapp '{}'", self.name);

        let start_error = |error| LappError::Start {
            name: self.name.clone(),
            error,
        };
        let back_path = self
            .lapp
            .back_path()
            .ok_or_else(|| LappError::NoBackend(self.name.clone()))?
            .to_owned();
        let back = self.back.clone();
        let compiled = tokio::task::spawn_blocking(move || compile(&back.engine, &back.linker, &back_path))
            .await
            .map_err(|err| start_error(anyhow!("The compilation has failed: {err}")))?
            .map_err(start_error)?;

        self.compiled = Some(compiled);
        Ok(())
    }

    /// Waits for `work` together with the termination and the deadline of the lapp, if it has one.
    /// Interrupted work is dropped where it is, and the backend with it.
    async fn interruptible(
        &mut self,
        work: Work,
        terminate_in: &mut mpsc::Receiver<Terminate>,
    ) -> Result<LappResult<Done>, Terminate> {
        let timeout = self.lapp.call_timeout();
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        let long_call = tokio::time::sleep(self.back.long_call);
        tokio::pin!(long_call);
        let name = self.name.clone();
        let long = self.back.long_call;

        let outcome = {
            let work = AssertUnwindSafe(self.work(work, deadline)).catch_unwind();
            tokio::pin!(work);
            let timed_out = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
                    None => future::pending().await,
                }
            };
            tokio::pin!(timed_out);

            loop {
                tokio::select! {
                    biased;
                    Some(terminate) = terminate_in.recv() => break Outcome::Terminated(terminate),
                    () = &mut timed_out => break Outcome::TimedOut,
                    result = &mut work => break Outcome::Done(result),
                    () = &mut long_call, if !long_call.is_elapsed() => {
                        log::warn!("A call of lapp '{name}' runs for more than {long:?}");
                    },
                }
            }
        };

        // The termination has interrupted a database statement and the call has gone on to its
        // end: it is terminated all the same, the signal is on its way.
        let outcome = match outcome {
            Outcome::Done(_) if self.lapp.terminating().load(Ordering::Acquire) => match terminate_in.recv().await {
                Some(terminate) => Outcome::Terminated(terminate),
                None => outcome,
            },
            outcome => outcome,
        };

        match outcome {
            Outcome::Done(Ok(result)) => Ok(result),
            Outcome::Done(Err(panic)) => {
                self.instance = None;
                Ok(Err(LappError::Handle {
                    name: self.name.clone(),
                    error: wasmtime::Error::msg(format!("the host has panicked: {}", panic_message(&*panic))),
                }))
            },
            Outcome::TimedOut => {
                self.instance = None;
                log::debug!("Stop lapp '{}' at the deadline of its call", self.name);
                Ok(Err(LappError::Timeout {
                    name: self.name.clone(),
                    timeout_ms: timeout.unwrap_or_default().as_millis() as u64,
                }))
            },
            Outcome::Terminated(terminate) => Err(terminate),
        }
    }

    /// The work itself: a failed call leaves no instance, since a component is not entered again
    /// after a trap, and the next request starts a new one.
    async fn work(&mut self, work: Work, deadline: Option<Instant>) -> LappResult<Done> {
        let name = &self.name;
        let handle_error = |error| LappError::Handle {
            name: name.clone(),
            error,
        };

        let Some(state) = &mut self.instance else {
            log::debug!("Start lapp '{name}'");
            let start_error = |error| LappError::Start {
                name: name.clone(),
                error,
            };
            let compiled = self
                .compiled
                .as_ref()
                .ok_or_else(|| start_error(anyhow!("The backend is not compiled")))?;
            let context = self
                .lapp
                .instance_context(name, &self.back.data_root)
                .map_err(start_error)?;
            let mut state = LappState::new(
                &self.back.engine,
                name.clone(),
                compiled,
                context,
                self.back.memory_limit_bytes,
            )
            .await
            .map_err(start_error)?;

            if let Some(init) = compiled.init {
                let previous_version = self.lapp.previous_version();
                state
                    .init(init, previous_version.as_deref(), deadline)
                    .await
                    .map_err(handle_error)?
                    .map_err(|message| LappError::Init {
                        name: name.clone(),
                        message,
                    })?;
            }
            self.lapp.remember_version();
            self.instance = Some(state);
            return Ok(Done::Started);
        };

        let result = match work {
            Work::Start => return Ok(Done::Started),
            Work::Http(request) => state.http_handle(&request, deadline).await.map(Done::Response),
            Work::Front(message) => {
                if !state.has_message_handler() {
                    return Err(LappError::NoMessageHandler(name.clone()));
                }
                state.on_message(&message, deadline).await.map(|()| Done::Sent)
            },
        };
        result.map_err(|err| {
            self.instance = None;
            log::debug!("Stop lapp '{name}' after a failed call");
            handle_error(err)
        })
    }
}

enum Outcome {
    Done(Result<LappResult<Done>, Box<dyn Any + Send>>),
    TimedOut,
    Terminated(Terminate),
}

fn panic_message(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic")
}

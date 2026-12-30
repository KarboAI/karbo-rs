//! Direct Engine.IO v4 WebSocket transport for Karbo's JSON events.
//!
//! Register callbacks before starting the connection. Callbacks run in order by
//! default on a bounded worker, separately from the heartbeat. A full inbox fails the
//! connection explicitly instead of dropping a command or allocating forever.
//! Only the default namespace is used by Karbo. Media arrive as URL fields.
mod packet;
#[doc(hidden)]
pub mod transport;
pub use packet::{parse_packet, WsEvent};

use crate::{ButtonPress, DmRequest, Message};
use serde_json::Value;
use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::Duration,
};
use thiserror::Error;
use tokio::sync::{oneshot, watch};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum WsError {
    #[error("invalid WebSocket settings or URL (use TLS outside loopback)")]
    InvalidConfig,
    #[error("WebSocket already running")]
    AlreadyRunning,
    #[error("WebSocket is not running")]
    NotRunning,
    #[error("Karbo rejected WebSocket authentication")]
    Authentication,
    #[error("WebSocket handshake timed out")]
    ConnectTimeout,
    #[error("WebSocket transport closed or unavailable")]
    Transport,
    #[error("missing Engine.IO heartbeat")]
    HeartbeatTimeout,
    #[error("invalid Socket.IO or Engine.IO packet")]
    InvalidPacket,
    #[error("unsupported WebSocket binary or namespaced event")]
    Unsupported,
    #[error("incoming WebSocket frame too large")]
    TooLarge,
    #[error("event queue full, reconnect after handlers catch up")]
    Overloaded,
    #[error("WebSocket task terminated unexpectedly")]
    TaskFailed,
    #[error("callback did not finish during shutdown")]
    DrainTimeout,
}

/// The first connection reports failures directly to the caller. Subsequent
/// transport failures retry until cancelled, unless reconnect is false.
#[derive(Clone, Debug)]
pub struct WsOptions {
    pub connect_timeout: Duration,
    pub reconnect: bool,
    pub reconnect_delay: Duration,
    pub reconnect_delay_max: Duration,
    pub max_message_bytes: usize,
    pub queue_capacity: usize,
    /// Grace period for queued callbacks before a shutdown cancels the worker.
    pub drain_timeout: Duration,
}
impl Default for WsOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(12),
            reconnect: true,
            reconnect_delay: Duration::from_secs(1),
            reconnect_delay_max: Duration::from_secs(30),
            max_message_bytes: 1024 * 1024,
            queue_capacity: 1024,
            drain_timeout: Duration::from_secs(5),
        }
    }
}

#[derive(Default)]
struct Counters {
    connected: AtomicBool,
    reconnects: AtomicU64,
    events: AtomicU64,
    malformed: AtomicU64,
    overflows: AtomicU64,
}

/// Aggregate counters across sessions. No event data are retained.
#[derive(Clone, Copy, Debug)]
pub struct WsStats {
    pub connected: bool,
    pub reconnects: u64,
    pub events: u64,
    pub malformed: u64,
    pub overflows: u64,
}

type Result<T> = std::result::Result<T, WsError>;
type Callback<T> = Arc<dyn Fn(T) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

fn handler<T, F, Fut>(f: F) -> Callback<T>
where
    F: Fn(T) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    Arc::new(move |v| Box::pin(f(v)))
}

#[derive(Default, Clone)]
struct Handlers {
    messages: Vec<Callback<Message>>,
    buttons: Vec<Callback<ButtonPress>>,
    dm_requests: Vec<Callback<DmRequest>>,
    raw: HashMap<String, Vec<Callback<Value>>>,
    connect: Vec<Callback<()>>,
    disconnect: Vec<Callback<()>>,
    errors: Vec<Callback<WsError>>,
}

// Avoid cloning large payloads in the usual single-subscriber case.
async fn deliver<T: Clone>(handlers: &[Callback<T>], value: T) {
    if let Some((last, others)) = handlers.split_last() {
        for h in others {
            h(value.clone()).await;
        }
        last(value).await;
    }
}

#[derive(Clone)]
struct Running {
    stop: CancellationToken,
    done: watch::Receiver<Option<Result<()>>>,
}
impl Running {
    async fn wait(mut self) -> Result<()> {
        loop {
            if let Some(result) = *self.done.borrow() {
                return result;
            }
            self.done.changed().await.map_err(|_| WsError::TaskFailed)?;
        }
    }
}

/// A connection snapshots registered callbacks. Use an Arc to share lifecycle
/// methods between tasks. Keep strong references to the client out of callbacks.
pub struct KarboBotWS {
    token: Arc<str>,
    base_url: String,
    options: WsOptions,
    handlers: Arc<Handlers>,
    chat_concurrency: usize,
    running: Mutex<Option<Running>>,
    stats: Arc<Counters>,
    memory: Option<transport::MemoryLinks>,
}
macro_rules! event_hook {
    ($name:ident, $list:ident, $ty:ty) => {
        pub fn $name<F, Fut>(&mut self, f: F) -> &mut Self
        where
            F: Fn($ty) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = ()> + Send + 'static,
        {
            Arc::make_mut(&mut self.handlers).$list.push(handler(f));
            self
        }
    };
}

impl KarboBotWS {
    pub fn new(token: impl Into<String>) -> Self {
        Self::with_url(token, "wss://api.karboai.com")
    }

    /// Base URL, e.g. ws://127.0.0.1:8000 for an isolated test server.
    pub fn with_url(token: impl Into<String>, url: impl Into<String>) -> Self {
        KarboBotWS {
            token: Arc::from(token.into()),
            base_url: url.into(),
            options: WsOptions::default(),
            handlers: Arc::default(),
            chat_concurrency: 1,
            running: Mutex::default(),
            stats: Arc::default(),
            memory: None,
        }
    }

    /// Test hook: connect over prepared in-memory streams instead of the network.
    #[doc(hidden)]
    pub fn with_memory_links(mut self, links: transport::MemoryLinks) -> Self {
        self.memory = Some(links);
        self
    }

    pub fn with_options(mut self, options: WsOptions) -> Self {
        self.options = options;
        self
    }

    /// Permit concurrent async callbacks across 1 to 64 distinct chats.
    /// The default (1) keeps global ordering. Messages and buttons from the
    /// same chat remain ordered even when this option is enabled. Raw-only
    /// events, missing chat IDs and connection changes wait for earlier work.
    /// Parallel mode uses up to one additional queue_capacity of lookahead.
    /// Offline dispatch is unaffected. Invalid values fail on connect.
    pub fn with_chat_concurrency(mut self, n: usize) -> Self {
        self.chat_concurrency = n;
        self
    }

    event_hook!(on_message, messages, Message);
    event_hook!(on_button_pressed, buttons, ButtonPress);
    event_hook!(on_dm_request, dm_requests, DmRequest);
    event_hook!(on_error, errors, WsError);

    /// For events by name. A typed callback runs first for
    /// new_message, button_pressed and dm_request. A single argument is passed as-is,
    /// multiple arguments as an array, and zero arguments as null.
    pub fn on<F, Fut>(&mut self, event: impl Into<String>, f: F) -> &mut Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Arc::make_mut(&mut self.handlers)
            .raw
            .entry(event.into())
            .or_default()
            .push(handler(f));
        self
    }
    pub fn on_connect<F, Fut>(&mut self, f: F) -> &mut Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Arc::make_mut(&mut self.handlers)
            .connect
            .push(handler(move |()| f()));
        self
    }
    pub fn on_disconnect<F, Fut>(&mut self, f: F) -> &mut Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Arc::make_mut(&mut self.handlers)
            .disconnect
            .push(handler(move |()| f()));
        self
    }
    /// Decode and deliver one local event, without opening a connection,
    /// sending an acknowledgement or changing the live-session statistics.
    pub async fn dispatch_packet(&self, packet: &str) -> Result<()> {
        transport::process(packet, &self.handlers).await.map(|_| ())
    }

    pub fn stats(&self) -> WsStats {
        WsStats {
            connected: self.stats.connected.load(Relaxed),
            reconnects: self.stats.reconnects.load(Relaxed),
            events: self.stats.events.load(Relaxed),
            malformed: self.stats.malformed.load(Relaxed),
            overflows: self.stats.overflows.load(Relaxed),
        }
    }
    fn session(&self) -> Option<Running> {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Wait for both Engine.IO opening and Socket.IO authentication.
    pub async fn connect(&self) -> Result<()> {
        if !(1..=64).contains(&self.chat_concurrency) {
            return Err(WsError::InvalidConfig);
        }
        let endpoint = transport::endpoint(&self.base_url, &self.token, &self.options)?;
        let (ready, rx) = oneshot::channel();
        let (done, completion) = watch::channel(None);
        let session = Running {
            stop: CancellationToken::new(),
            done: completion,
        };
        {
            let mut active = self.running.lock().unwrap_or_else(|e| e.into_inner());
            if active
                .as_ref()
                .is_some_and(|s| s.done.borrow().is_none() && s.done.has_changed().is_ok())
            {
                return Err(WsError::AlreadyRunning);
            }
            *active = Some(session.clone());
        }
        let guard = session.stop.clone().drop_guard();
        let driver = transport::Driver {
            endpoint,
            token: self.token.clone(),
            options: self.options.clone(),
            handlers: self.handlers.clone(),
            chat_concurrency: self.chat_concurrency,
            stats: self.stats.clone(),
            stop: session.stop.clone(),
            memory: self.memory.clone(),
        };
        tokio::spawn(async move {
            let result = driver.run(ready).await;
            done.send_replace(Some(result));
        });
        if rx.await.is_err() {
            session.wait().await?;
            return Err(WsError::NotRunning);
        }
        guard.disarm();
        Ok(())
    }

    /// Request shutdown without waiting. Suitable inside a callback.
    pub fn request_disconnect(&self) {
        if let Some(s) = self.session() {
            s.stop.cancel();
        }
    }

    /// Stop the connection, cancel retry timers and drain callbacks.
    pub async fn disconnect(&self) -> Result<()> {
        if let Some(s) = self.session() {
            s.stop.cancel();
            return s.wait().await;
        }
        Ok(())
    }
    pub async fn wait(&self) -> Result<()> {
        self.session().ok_or(WsError::NotRunning)?.wait().await
    }
    pub async fn run_forever(&self) -> Result<()> {
        self.connect().await?;
        self.wait().await
    }
}

impl Drop for KarboBotWS {
    fn drop(&mut self) {
        self.request_disconnect()
    }
}

use super::*;
use futures_util::{stream::FuturesUnordered, SinkExt, StreamExt};
use serde::Deserialize;
use std::collections::{HashSet, VecDeque};
use tokio::{
    io::{AsyncRead, AsyncWrite, DuplexStream},
    net::TcpStream,
    sync::mpsc,
    time::{self, timeout, Instant},
};
use tokio_tungstenite::{
    client_async_with_config, connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message as Frame, Utf8Bytes},
    MaybeTlsStream, WebSocketStream,
};
use url::{Host, Url};

/// Items that may wait beyond the callback queue, as a multiple of its capacity.
const SPILL_FACTOR: usize = 8;

/// In-memory connections for tests: each reconnect takes the next prepared stream.
#[doc(hidden)]
pub type MemoryLinks = Arc<Mutex<std::collections::VecDeque<DuplexStream>>>;
trait Io: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Io for T {}

pub(super) fn endpoint(base: &str, token: &str, options: &WsOptions) -> Result<String> {
    let mut url = Url::parse(base).map_err(|_| WsError::InvalidConfig)?;
    let local = match url.host() {
        Some(Host::Domain("localhost")) => true,
        Some(Host::Ipv4(v)) => v.is_loopback(),
        Some(Host::Ipv6(v)) => v.is_loopback(),
        _ => false,
    };
    let scheme = match url.scheme() {
        "https" | "wss" => "wss",
        "http" | "ws" if local => "ws",
        _ => return Err(WsError::InvalidConfig),
    };
    if token.trim().is_empty()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(1..=65536).contains(&options.queue_capacity)
        || !(1..=64 * 1024 * 1024).contains(&options.max_message_bytes)
        || options.connect_timeout.is_zero()
        || options.drain_timeout.is_zero()
        || (options.reconnect
            && (options.reconnect_delay.is_zero()
                || options.reconnect_delay > options.reconnect_delay_max))
    {
        return Err(WsError::InvalidConfig);
    }
    url.set_scheme(scheme).map_err(|_| WsError::InvalidConfig)?;
    url.set_path("/bot/ws/");
    url.set_query(Some("transport=websocket&EIO=4"));
    Ok(url.into())
}

pub(super) struct Driver {
    pub endpoint: String,
    pub token: Arc<str>,
    pub options: WsOptions,
    pub handlers: Arc<Handlers>,
    pub chat_concurrency: usize,
    pub stats: Arc<Counters>,
    pub stop: CancellationToken,
    pub memory: Option<MemoryLinks>,
}

enum Link {
    Network(WebSocketStream<MaybeTlsStream<TcpStream>>, Duration),
    Memory(WebSocketStream<DuplexStream>, Duration),
}

enum Work {
    Connect,
    Disconnect,
    Error(WsError),
    Event(Utf8Bytes, mpsc::Sender<u64>),
}

pub(super) async fn process(text: &str, h: &Handlers) -> Result<Option<u64>> {
    let (ack, payload) = packet::split(text)?;
    let name = match packet::decode(payload)? {
        WsEvent::Message(msg) => {
            deliver(&h.messages, *msg).await;
            "new_message"
        }
        WsEvent::ButtonPressed(press) => {
            deliver(&h.buttons, press).await;
            "button_pressed"
        }
        WsEvent::DmRequest(answer) => {
            deliver(&h.dm_requests, *answer).await;
            "dm_request"
        }
        WsEvent::Raw { name, data } => {
            if let Some(list) = h.raw.get(&name) {
                deliver(list, data).await;
            }
            return Ok(ack);
        }
    };
    // Only decode the raw copy if requested; preserve unknown server fields.
    if let Some(list) = h.raw.get(name) {
        let (_, v): (serde::de::IgnoredAny, Value) =
            serde_json::from_str(payload).map_err(|_| WsError::InvalidPacket)?;
        deliver(list, v).await;
    }
    Ok(ack)
}

async fn dispatch_one(work: Work, h: &Handlers, stats: &Counters) {
    match work {
        Work::Connect => deliver(&h.connect, ()).await,
        Work::Disconnect => deliver(&h.disconnect, ()).await,
        Work::Error(err) => deliver(&h.errors, err).await,
        Work::Event(text, acks) => match process(&text, h).await {
            Ok(id) => {
                stats.events.fetch_add(1, Relaxed);
                // Each session owns its own ACK channel. Never replay a
                // previous session's response after reconnecting.
                if let Some(id) = id {
                    let _ = acks.send(id).await;
                }
            }
            Err(err) => {
                stats.malformed.fetch_add(1, Relaxed);
                deliver(&h.errors, err).await;
            }
        },
    }
}

// Route by a small subset of the JSON envelope. Do not retain a decoded
// object tree in lookahead. Anything outside the typed contract is a barrier.
fn chat_key(work: &Work) -> Option<String> {
    #[derive(Deserialize)]
    struct Route {
        chat_id: String,
    }
    let Work::Event(text, _) = work else {
        return None;
    };
    let (_, payload) = packet::split(text).ok()?;
    let (name, route): (&str, Route) = serde_json::from_str(payload).ok()?;
    if route.chat_id.is_empty() || !matches!(name, "new_message" | "button_pressed") {
        return None;
    }
    Some(route.chat_id)
}

async fn dispatch(
    mut queue: mpsc::Receiver<Work>,
    h: Arc<Handlers>,
    stats: Arc<Counters>,
    limit: usize,
) {
    if limit == 1 {
        while let Some(work) = queue.recv().await {
            dispatch_one(work, &h, &stats).await;
        }
        return;
    }
    let (h, stats) = (&*h, &*stats);
    let capacity = queue.max_capacity();
    let mut pending = VecDeque::<(String, Work)>::new();
    let mut busy = HashSet::new();
    let mut jobs = FuturesUnordered::new();
    let mut barrier = None;
    let mut ended = false;
    loop {
        while busy.len() < limit {
            let Some(pos) = pending.iter().position(|(id, _)| !busy.contains(id)) else {
                break;
            };
            let (id, work) = pending.remove(pos).expect("pending index from position");
            busy.insert(id.clone());
            jobs.push(async move {
                dispatch_one(work, h, stats).await;
                id
            });
        }
        if busy.is_empty() {
            if let Some(work) = barrier.take() {
                dispatch_one(work, h, stats).await;
                continue;
            }
            if ended {
                break;
            }
        }
        tokio::select! {
            Some(id) = jobs.next(), if !busy.is_empty() => {busy.remove(&id);}
            item = queue.recv(), if !ended && barrier.is_none() && pending.len() < capacity => {
                match item {
                    None => ended = true,
                    Some(work) => match chat_key(&work) {
                        Some(id) => pending.push_back((id, work)),
                        None => barrier = Some(work),
                    }
                }
            }
        }
    }
}

fn wire_error(e: tokio_tungstenite::tungstenite::Error) -> WsError {
    use tokio_tungstenite::tungstenite::Error;
    match e {
        Error::Capacity(_) => WsError::TooLarge,
        Error::Http(r) if matches!(r.status().as_u16(), 401 | 403) => WsError::Authentication,
        _ => WsError::Transport,
    }
}
async fn send<S: Io>(socket: &mut WebSocketStream<S>, text: String) -> Result<()> {
    timeout(
        Duration::from_secs(5),
        socket.send(Frame::Text(text.into())),
    )
    .await
    .map_err(|_| WsError::Transport)?
    .map_err(wire_error)
}

async fn read<S: Io>(socket: &mut WebSocketStream<S>) -> Result<Utf8Bytes> {
    loop {
        match socket
            .next()
            .await
            .ok_or(WsError::Transport)?
            .map_err(wire_error)?
        {
            Frame::Text(s) => return Ok(s),
            Frame::Close(_) => return Err(WsError::Transport),
            Frame::Ping(_) => socket.flush().await.map_err(wire_error)?,
            Frame::Pong(_) => {}
            _ => return Err(WsError::Unsupported),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Open {
    sid: String,
    ping_interval: u64,
    ping_timeout: u64,
}

impl Driver {
    fn config(&self) -> WebSocketConfig {
        let limit = self.options.max_message_bytes;
        WebSocketConfig::default()
            .max_message_size(Some(limit))
            .max_frame_size(Some(limit))
    }

    /// Engine.IO open packet, then Socket.IO authentication. Returns the heartbeat window.
    async fn login<S: Io>(&self, socket: &mut WebSocketStream<S>) -> Result<Duration> {
        let frame = read(socket).await?;
        let open: Open =
            serde_json::from_str(frame.strip_prefix('0').ok_or(WsError::InvalidPacket)?)
                .map_err(|_| WsError::InvalidPacket)?;
        let ttl = open.ping_interval.saturating_add(open.ping_timeout);
        if open.sid.is_empty() || !(1..=86_400_000).contains(&ttl) {
            return Err(WsError::InvalidPacket);
        }
        send(
            socket,
            format!("40{}", serde_json::json!({"bot_token":&*self.token})),
        )
        .await?;
        loop {
            let frame = read(socket).await?;
            match &*frame {
                "40" => break,
                s if s.starts_with("40{") => {
                    let auth: Value =
                        serde_json::from_str(&s[2..]).map_err(|_| WsError::InvalidPacket)?;
                    if auth["sid"].as_str().is_none() {
                        return Err(WsError::InvalidPacket);
                    }
                    break;
                }
                s if s.starts_with("44") => return Err(WsError::Authentication),
                s if s.starts_with('2') => send(socket, format!("3{}", &s[1..])).await?,
                _ => return Err(WsError::InvalidPacket),
            }
        }
        Ok(Duration::from_millis(ttl))
    }

    async fn connect_network(&self) -> Result<Link> {
        let (mut socket, _) = connect_async_with_config(&self.endpoint, Some(self.config()), true)
            .await
            .map_err(wire_error)?;
        let ttl = self.login(&mut socket).await?;
        Ok(Link::Network(socket, ttl))
    }

    async fn connect_memory(&self, links: &MemoryLinks) -> Result<Link> {
        let io = links
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .ok_or(WsError::Transport)?;
        let (mut socket, _) = client_async_with_config(&self.endpoint, io, Some(self.config()))
            .await
            .map_err(wire_error)?;
        let ttl = self.login(&mut socket).await?;
        Ok(Link::Memory(socket, ttl))
    }

    async fn connect_one(&self) -> Result<Link> {
        match &self.memory {
            Some(links) => self.connect_memory(links).await,
            None => self.connect_network().await,
        }
    }

    /// Hand one item to the callback worker. When the worker is busy the item waits in `spill`
    /// (bounded, order preserved) so the socket keeps being read and the heartbeat keeps being
    /// answered. Only an exhausted spill buffer ends the session, and that session reconnects.
    fn push(&self, q: &mpsc::Sender<Work>, spill: &mut VecDeque<Work>, work: Work) -> Result<()> {
        if !spill.is_empty() {
            return self.spill(spill, work);
        }
        match q.try_send(work) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(work)) => self.spill(spill, work),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(WsError::TaskFailed),
        }
    }

    fn spill(&self, spill: &mut VecDeque<Work>, work: Work) -> Result<()> {
        if spill.len()
            >= self
                .options
                .queue_capacity
                .saturating_mul(SPILL_FACTOR)
                .saturating_add(8)
        {
            self.stats.overflows.fetch_add(1, Relaxed);
            return Err(WsError::Overloaded);
        }
        spill.push_back(work);
        Ok(())
    }

    async fn listen<S: Io>(
        &self,
        socket: WebSocketStream<S>,
        ttl: Duration,
        queue: &mpsc::Sender<Work>,
    ) -> Result<()> {
        let mut spill = VecDeque::new();
        let outcome = self.listen_inner(socket, ttl, queue, &mut spill).await;
        // Events that were already received still belong to the callbacks.
        if !self.stop.is_cancelled() {
            for work in spill.drain(..) {
                if timeout(self.options.drain_timeout, queue.send(work))
                    .await
                    .map_or(true, |r| r.is_err())
                {
                    break;
                }
            }
        }
        outcome
    }

    async fn listen_inner<S: Io>(
        &self,
        mut socket: WebSocketStream<S>,
        ttl: Duration,
        queue: &mpsc::Sender<Work>,
        spill: &mut VecDeque<Work>,
    ) -> Result<()> {
        let (acks, mut inbox) = mpsc::channel::<u64>(self.options.queue_capacity);
        let mut deadline = Instant::now() + ttl;
        loop {
            tokio::select! {
                _=self.stop.cancelled()=>{
                    let _=timeout(Duration::from_millis(300), async {
                        let _=send(&mut socket,"41".into()).await;
                        let _=socket.close(None).await;
                    }).await;
                    return Ok(())
                },
                _=queue.closed()=>return Err(WsError::TaskFailed),
                _=time::sleep_until(deadline)=>return Err(WsError::HeartbeatTimeout),
                permit=queue.reserve(), if !spill.is_empty()=>{
                    let permit=permit.map_err(|_|WsError::TaskFailed)?;
                    if let Some(work)=spill.pop_front(){permit.send(work);}
                },
                Some(id)=inbox.recv()=>send(&mut socket,format!("43{id}[]")).await?,
                // A full spill buffer pauses reading: TCP back-pressure instead of dropping events.
                // The heartbeat deadline still applies, so a callback stuck for a whole ping window reconnects.
                frame=read(&mut socket), if spill.len() < self.options.queue_capacity.saturating_mul(SPILL_FACTOR)=>{
                    let text=frame?;
                    match &*text{
                        "1"=>return Err(WsError::Transport),
                        // The server ended the Socket.IO session (for example while restarting).
                        // The bot has to come back, not stop silently.
                        "41"=>return Err(WsError::Transport),
                        s if s.starts_with('2')=>{
                            send(&mut socket,format!("3{}",&s[1..])).await?;
                            deadline=Instant::now()+ttl;
                        }
                        s if s.starts_with("42")=>self.push(queue,spill,Work::Event(text,acks.clone()))?,
                        s if s.starts_with("44")=>return Err(WsError::Authentication),
                        s if s.starts_with("45")||s.starts_with("46")=>return Err(WsError::Unsupported),
                        s if s.starts_with("43")||s=="6"||s=="3"=>{},
                        _=>self.push(queue,spill,Work::Error(WsError::InvalidPacket))?,
                    }
                }
            }
        }
    }

    async fn sessions(&self, q: &mpsc::Sender<Work>, ready: oneshot::Sender<()>) -> Result<()> {
        let mut ready = Some(ready);
        let mut delay = self.options.reconnect_delay;
        loop {
            let login = tokio::select! {
                _=self.stop.cancelled()=>return Ok(()),
                _=q.closed()=>return Err(WsError::TaskFailed),
                r=timeout(self.options.connect_timeout,self.connect_one())=>r.unwrap_or(Err(WsError::ConnectTimeout)),
            };
            let error = match login {
                Ok(link) => {
                    if self.stop.is_cancelled() {
                        return Ok(());
                    }
                    // Wait for room instead of failing: the previous session may still be draining.
                    timeout(self.options.drain_timeout, q.send(Work::Connect))
                        .await
                        .map_err(|_| WsError::DrainTimeout)?
                        .map_err(|_| WsError::TaskFailed)?;
                    self.stats.connected.store(true, Relaxed);
                    if let Some(tx) = ready.take() {
                        let _ = tx.send(());
                    } else {
                        self.stats.reconnects.fetch_add(1, Relaxed);
                    }
                    let start = Instant::now();
                    let (outcome, ttl) = match link {
                        Link::Network(socket, ttl) => (self.listen(socket, ttl, q).await, ttl),
                        Link::Memory(socket, ttl) => (self.listen(socket, ttl, q).await, ttl),
                    };
                    self.stats.connected.store(false, Relaxed);
                    timeout(self.options.drain_timeout, q.send(Work::Disconnect))
                        .await
                        .map_err(|_| WsError::DrainTimeout)?
                        .map_err(|_| WsError::TaskFailed)?;
                    if outcome.is_ok() || self.stop.is_cancelled() {
                        return Ok(());
                    }
                    if start.elapsed() >= ttl {
                        delay = self.options.reconnect_delay;
                    }
                    outcome.unwrap_err()
                }
                Err(err) => err,
            };
            if error == WsError::TaskFailed {
                return Err(error);
            }
            // Best effort: a busy callback worker must not turn a recoverable error into a fatal one.
            let _ = q.try_send(Work::Error(error));
            if ready.is_some()
                || !self.options.reconnect
                || !matches!(
                    error,
                    WsError::Transport
                        | WsError::HeartbeatTimeout
                        | WsError::ConnectTimeout
                        | WsError::Overloaded
                )
            {
                return Err(error);
            }
            tokio::select! {
                _=self.stop.cancelled()=>return Ok(()),
                _=q.closed()=>return Err(WsError::TaskFailed),
                _=time::sleep(delay)=>{},
            };
            delay = delay
                .saturating_mul(2)
                .min(self.options.reconnect_delay_max);
        }
    }

    pub(super) async fn run(self, ready: oneshot::Sender<()>) -> Result<()> {
        let (q, rx) = mpsc::channel(self.options.queue_capacity);
        let mut worker = tokio::spawn(dispatch(
            rx,
            self.handlers.clone(),
            self.stats.clone(),
            self.chat_concurrency,
        ));
        let outcome = self.sessions(&q, ready).await;
        drop(q);
        match timeout(self.options.drain_timeout, &mut worker).await {
            Ok(Ok(())) => outcome,
            Ok(Err(_)) => Err(WsError::TaskFailed),
            Err(_) => {
                worker.abort();
                Err(WsError::DrainTimeout)
            }
        }
    }
}

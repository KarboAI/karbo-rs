use crate::profiles::{DisplayProfile, Profiles};
use crate::{
    AskChatResult, BotInfo, ButtonRows, Chat, KarboError as Error, Member, Message, Result,
    SentMessage, User,
};
use bytes::{Bytes, BytesMut};
use reqwest::{
    header::{HeaderValue, RETRY_AFTER},
    multipart::{Form, Part},
    Client, RequestBuilder, Url,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::{
    io::AsyncReadExt,
    sync::Semaphore,
    time::{sleep, timeout},
};

pub const DEFAULT_BASE_URL: &str = "https://api.karboai.com";
pub const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize)]
pub struct OutgoingMessage {
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_message_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    #[serde(skip_serializing_if = "ButtonRows::is_empty")]
    pub inline_buttons: ButtonRows,
}
impl From<&str> for OutgoingMessage {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}
impl From<String> for OutgoingMessage {
    fn from(s: String) -> Self {
        Self::new(s)
    }
}
impl OutgoingMessage {
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            ..Default::default()
        }
    }
    #[must_use]
    pub fn reply_to(mut self, id: impl Into<String>) -> Self {
        self.reply_message_id = Some(id.into());
        self
    }
    #[must_use]
    pub fn image(mut self, url: impl Into<String>) -> Self {
        self.images.push(url.into());
        self
    }
    #[must_use]
    pub fn buttons(mut self, rows: impl Into<ButtonRows>) -> Self {
        self.inline_buttons = rows.into();
        self
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct MembersQuery {
    pub limit: u32,
    pub offset: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub community_id: Option<i64>,
}
impl Default for MembersQuery {
    fn default() -> Self {
        Self {
            limit: 100,
            offset: 0,
            community_id: None,
        }
    }
}
#[derive(Default)]
struct Counters {
    attempts: AtomicU64,
    retries: AtomicU64,
    limited: AtomicU64,
    cache_hits: AtomicU64,
    request_us: AtomicU64,
    queue_us: AtomicU64,
    completed: AtomicU64,
    failures: AtomicU64,
}
/// Aggregate counters contain no chat, player, credential, or payload data.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct HttpStats {
    pub attempts: u64,
    pub read_retries: u64,
    pub rate_limits: u64,
    pub profile_reuses: u64,
    pub total_time_us: u64,
    pub queue_time_us: u64,
    pub completed: u64,
    pub failures: u64,
    pub in_flight: usize,
}

pub struct BotBuilder {
    token: String,
    base: String,
    deadline: Duration,
    parallel: usize,
    logical_limit: usize,
    retries: u8,
    ttl: Duration,
    cache: usize,
    transport: reqwest::ClientBuilder,
}
impl BotBuilder {
    pub fn base_url(mut self, v: impl Into<String>) -> Self {
        self.base = v.into();
        self
    }
    /// Time for one call, including any retries. Defaults to 20 seconds.
    pub fn timeout(mut self, d: Duration) -> Self {
        self.deadline = d;
        self
    }
    /// How many requests may run at once. Defaults to 16.
    pub fn max_concurrency(mut self, n: usize) -> Self {
        self.parallel = n;
        self
    }
    /// Largest accepted answer in bytes. Defaults to 8 MiB.
    pub fn response_limit(mut self, bytes: usize) -> Self {
        self.logical_limit = bytes;
        self
    }
    /// Bounded retries for GET only. Defaults to zero.
    pub fn read_retries(mut self, n: u8) -> Self {
        self.retries = n;
        self
    }
    /// Only affects `display_profile`. Off by default. Regular user and permission reads always go to Karbo.
    pub fn profile_cache(mut self, capacity: usize, ttl: Duration) -> Self {
        self.cache = capacity;
        self.ttl = ttl;
        self
    }
    pub fn http_builder(mut self, b: reqwest::ClientBuilder) -> Self {
        self.transport = b;
        self
    }
    pub fn build(self) -> Result<KarboBot> {
        if self.token.trim().is_empty() {
            return Err(Error::Config("missing token"));
        }
        let mut token =
            HeaderValue::from_str(&self.token).map_err(|_| Error::Config("malformed token"))?;
        token.set_sensitive(true);
        let base = Url::parse(&self.base).map_err(|_| Error::Config("invalid base URL"))?;
        let local = match base.host() {
            Some(url::Host::Ipv4(a)) => a.is_loopback(),
            Some(url::Host::Ipv6(a)) => a.is_loopback(),
            Some(url::Host::Domain("localhost")) => true,
            _ => false,
        };
        if !(base.scheme() == "https" || (local && base.scheme() == "http"))
            || base.password().is_some()
            || !base.username().is_empty()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(Error::Config(
                "HTTPS required outside loopback, without credentials, query or fragment",
            ));
        }
        if self.parallel == 0
            || self.parallel > Semaphore::MAX_PERMITS
            || self.deadline.is_zero()
            || self.logical_limit == 0
            || self.retries > 5
        {
            return Err(Error::Config("invalid limits or more than 5 read retries"));
        }
        let http = self
            .transport
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(self.deadline.min(Duration::from_secs(8)))
            .timeout(self.deadline)
            .tcp_nodelay(true)
            .pool_max_idle_per_host(self.parallel)
            // Keep warm connections: a new TLS handshake costs several round trips. HTTP/2 is
            // negotiated by ALPN and falls back to HTTP/1.1 when the server does not offer it.
            .pool_idle_timeout(Duration::from_secs(300))
            .tcp_keepalive(Duration::from_secs(30))
            .http2_keep_alive_interval(Duration::from_secs(20))
            .http2_keep_alive_timeout(Duration::from_secs(10))
            .http2_keep_alive_while_idle(true)
            .http2_adaptive_window(true)
            .build()?;
        Ok(KarboBot(Arc::new(Inner {
            base,
            token,
            http: std::sync::Mutex::new(Some(http)),
            deadline: self.deadline,
            limit: self.logical_limit,
            parallel: self.parallel,
            permits: Semaphore::new(self.parallel),
            retries: self.retries,
            stats: Default::default(),
            profiles: Profiles::new(self.cache, self.ttl),
        })))
    }
}
struct Inner {
    base: Url,
    token: HeaderValue,
    http: std::sync::Mutex<Option<Client>>,
    deadline: Duration,
    limit: usize,
    parallel: usize,
    permits: Semaphore,
    retries: u8,
    stats: Counters,
    profiles: Profiles,
}
/// Clones share pool, concurrency, close state, per-bot cache and counters.
#[derive(Clone)]
pub struct KarboBot(Arc<Inner>);

fn retry_delay(s: &str) -> Option<Duration> {
    let s = s.trim();
    if let Ok(seconds) = s.parse::<f64>() {
        return Duration::try_from_secs_f64(seconds).ok();
    }
    httpdate::parse_http_date(s)
        .ok()
        .map(|t| t.duration_since(SystemTime::now()).unwrap_or_default())
}
fn image_part(name: &str) -> Result<(&str, &'static str)> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or("");
    if name.is_empty() || name.chars().any(|c| c.is_control() || c == '"') {
        return Err(Error::ValidationError("invalid filename".into()));
    }
    let kind = match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "application/octet-stream",
    };
    Ok((name, kind))
}
impl KarboBot {
    /// Set limits, timeouts and caching before building a client.
    pub fn builder(token: impl Into<String>) -> BotBuilder {
        BotBuilder {
            token: token.into(),
            base: DEFAULT_BASE_URL.into(),
            deadline: Duration::from_secs(20),
            parallel: 16,
            logical_limit: 8 * 1024 * 1024,
            retries: 0,
            cache: 0,
            ttl: Duration::ZERO,
            transport: Client::builder(),
        }
    }
    /// A client with the default settings.
    pub fn new(token: impl Into<String>) -> Result<Self> {
        Self::builder(token).build()
    }
    /// A client for another server, for example a local one in tests.
    pub fn with_url(token: impl Into<String>, base: impl Into<String>) -> Result<Self> {
        Self::builder(token).base_url(base).build()
    }
    pub(crate) fn ensure_open(&self) -> Result<()> {
        if self.0.permits.is_closed() {
            Err(Error::Closed)
        } else {
            Ok(())
        }
    }
    fn http(&self) -> Result<Client> {
        self.0.http.lock().unwrap().clone().ok_or(Error::Closed)
    }
    /// Close all clones to new requests. Pending requests release their client
    /// handle as they finish; queued requests are woken with Closed.
    pub async fn close(&self) {
        self.0.permits.close();
        self.0.http.lock().unwrap().take();
        self.0.profiles.clear()
    }
    /// Totals since the client was built.
    pub fn stats(&self) -> HttpStats {
        let s = &self.0.stats;
        HttpStats {
            attempts: s.attempts.load(Relaxed),
            read_retries: s.retries.load(Relaxed),
            rate_limits: s.limited.load(Relaxed),
            profile_reuses: s.cache_hits.load(Relaxed),
            total_time_us: s.request_us.load(Relaxed),
            queue_time_us: s.queue_us.load(Relaxed),
            completed: s.completed.load(Relaxed),
            failures: s.failures.load(Relaxed),
            in_flight: self.0.parallel - self.0.permits.available_permits(),
        }
    }
    pub(crate) fn profile_hit(&self) {
        self.0.stats.cache_hits.fetch_add(1, Relaxed);
    }
    /// Name and avatar for showing, from the cache when `profile_cache` is on.
    pub async fn display_profile(
        &self,
        id: &str,
        community: Option<i64>,
    ) -> Result<Arc<DisplayProfile>> {
        self.0.profiles.load(self, id, community).await
    }
    pub fn invalidate_profile(&self, id: &str, community: Option<i64>) {
        self.0.profiles.invalidate(id, community)
    }
    pub fn clear_profiles(&self) {
        self.0.profiles.clear()
    }
    fn url(&self, parts: &[&str]) -> Result<Url> {
        self.ensure_open()?;
        if parts.iter().any(|s| matches!(*s, "" | "." | "..")) {
            return Err(Error::ValidationError("invalid path segment".into()));
        }
        let mut u = self.0.base.clone();
        u.path_segments_mut()
            .map_err(|_| Error::Config("invalid base path"))?
            .pop_if_empty()
            .push("bot")
            .extend(parts);
        Ok(u)
    }
    async fn attempt(&self, http: &Client, request: reqwest::Request) -> Result<Bytes> {
        let before = Instant::now();
        let _slot = self.0.permits.acquire().await.map_err(|_| Error::Closed)?;
        let s = &self.0.stats;
        s.queue_us
            .fetch_add(before.elapsed().as_micros() as u64, Relaxed);
        s.attempts.fetch_add(1, Relaxed);
        let mut resp = http.execute(request).await?;
        let status = resp.status().as_u16();
        let after = resp
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(retry_delay);
        let ok = (200..300).contains(&status);
        let cap = if ok {
            self.0.limit
        } else {
            self.0.limit.min(16 * 1024)
        };
        if ok && resp.content_length().is_some_and(|s| s > cap as u64) {
            return Err(Error::ResponseTooLarge);
        }
        let mut buf = BytesMut::with_capacity(
            resp.content_length()
                .unwrap_or(0)
                .min(65536)
                .min(cap as u64) as usize,
        );
        while let Some(chunk) = resp.chunk().await? {
            if chunk.len() > cap - buf.len() {
                if ok {
                    return Err(Error::ResponseTooLarge);
                }
                buf.extend_from_slice(&chunk[..cap - buf.len()]);
                break;
            }
            buf.extend_from_slice(&chunk)
        }
        if ok {
            return Ok(buf.freeze());
        }
        let body = String::from_utf8_lossy(&buf).into_owned();
        Err(match status {
            400 => Error::ValidationError(body),
            401 => Error::AuthenticationError(body),
            403 => Error::ForbiddenError(body),
            404 => Error::NotFoundError(body),
            413 => Error::ValidationError("File too large (max 20 MB)".into()),
            429 => {
                s.limited.fetch_add(1, Relaxed);
                #[derive(Deserialize)]
                struct Reason {
                    error: String,
                }
                let code = serde_json::from_str::<Reason>(&body).ok().map(|r| r.error);
                Error::RateLimitError {
                    retry_after: after,
                    code: code.filter(|c| !c.is_empty()),
                }
            }
            _ => Error::APIError { status, body },
        })
    }
    async fn execute(&self, req: RequestBuilder) -> Result<Bytes> {
        let (http, request) = req.header("Bot-Token", self.0.token.clone()).build_split();
        let mut request = request?;
        let retries = if request.method() == reqwest::Method::GET {
            self.0.retries
        } else {
            0
        };
        let started = Instant::now();
        let s = &self.0.stats;
        let result = timeout(self.0.deadline, async {
            for n in 0..=retries {
                let next = if n < retries {
                    request.try_clone()
                } else {
                    None
                };
                let error = match self.attempt(&http, request).await {
                    Ok(buf) => return Ok(buf),
                    Err(e) => e,
                };
                let Some(next) = next else { return Err(error) };
                let delay = Duration::from_millis(120u64 << n);
                let wait = match &error {
                    Error::RateLimitError {
                        retry_after: Some(d),
                        ..
                    } => *d,
                    Error::RateLimitError { .. } => delay.max(Duration::from_secs(1)),
                    Error::APIError {
                        status: 502..=504, ..
                    } => delay,
                    Error::Transport(e) if e.is_connect() || e.is_body() => delay,
                    _ => return Err(error),
                };
                if wait >= self.0.deadline.saturating_sub(started.elapsed()) {
                    return Err(error);
                }
                sleep(wait).await;
                s.retries.fetch_add(1, Relaxed);
                request = next;
            }
            unreachable!()
        })
        .await
        .unwrap_or(Err(Error::Timeout));
        s.completed.fetch_add(1, Relaxed);
        if result.is_err() {
            s.failures.fetch_add(1, Relaxed);
        }
        s.request_us
            .fetch_add(started.elapsed().as_micros() as u64, Relaxed);
        result
    }
    async fn json<T: DeserializeOwned>(&self, r: RequestBuilder) -> Result<T> {
        Ok(serde_json::from_slice(&self.execute(r).await?)?)
    }
    async fn get<T: DeserializeOwned>(&self, parts: &[&str]) -> Result<T> {
        self.json(self.http()?.get(self.url(parts)?)).await
    }
    /// Open the first connection (DNS, TCP, TLS) before the first real request, so the first
    /// command after start-up does not pay for it. Call once after building the client.
    pub async fn warm_up(&self) -> Result<()> {
        self.get_me().await.map(|_| ())
    }
    /// The bot this token belongs to.
    pub async fn get_me(&self) -> Result<BotInfo> {
        self.get(&["me"]).await
    }
    /// Send text, pictures or buttons. Text is limited to 5000 characters. Never retried.
    pub async fn send_message(
        &self,
        chat_id: &str,
        message: impl Into<OutgoingMessage>,
    ) -> Result<SentMessage> {
        #[derive(Serialize)]
        struct Send<'a> {
            chat_id: &'a str,
            #[serde(flatten)]
            message: OutgoingMessage,
        }
        let message = message.into();
        if message.content.chars().count() > 5000 {
            return Err(Error::ValidationError(
                "message exceeds 5000 characters".into(),
            ));
        }
        let req = self
            .http()?
            .post(self.url(&["send-message"])?)
            .json(&Send { chat_id, message });
        self.json(req).await
    }
    /// Send a message to the same chat as an answer to `incoming`.
    pub async fn reply(
        &self,
        incoming: &Message,
        message: impl Into<OutgoingMessage>,
    ) -> Result<SentMessage> {
        self.send_message(
            &incoming.chat_id,
            message.into().reply_to(&incoming.message_id),
        )
        .await
    }
    async fn upload(&self, name: &str, part: Part) -> Result<String> {
        #[derive(Deserialize)]
        struct Uploaded {
            url: String,
        }
        let (file, kind) = image_part(name)?;
        let form = Form::new().part("file", part.file_name(file.to_owned()).mime_str(kind)?);
        let r = self
            .http()?
            .post(self.url(&["upload", "image"])?)
            .multipart(form);
        Ok(self.json::<Uploaded>(r).await?.url)
    }
    /// Stream directly from disk. No whole-file allocation and no write retries.
    pub async fn upload_image(&self, path: impl AsRef<Path>) -> Result<String> {
        self.ensure_open()?;
        let p = path.as_ref();
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| Error::ValidationError("missing filename".into()))?;
        let file = tokio::fs::File::open(p).await?;
        let meta = file.metadata().await?;
        if !meta.is_file() || meta.len() > MAX_IMAGE_BYTES {
            return Err(Error::ValidationError("not a file or exceeds 20 MB".into()));
        }
        let body =
            reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(file.take(meta.len())));
        self.upload(name, Part::stream_with_length(body, meta.len()))
            .await
    }
    /// Accept already rendered cards without writing them to a temporary file.
    pub async fn upload_image_bytes(&self, name: &str, image: impl Into<Bytes>) -> Result<String> {
        let data = image.into();
        if data.len() as u64 > MAX_IMAGE_BYTES {
            return Err(Error::ValidationError("File too large (max 20 MB)".into()));
        }
        self.upload(name, Part::stream(data)).await
    }
    /// Read one message from a chat.
    pub async fn get_message(&self, chat_id: &str, message_id: &str) -> Result<Message> {
        Ok(Message::from_rest(
            self.get(&["chat", chat_id, "message", message_id]).await?,
        )?)
    }
    /// Delete one of the bot's own messages. Returns the placeholder that takes its place
    /// (type 5). Another user's message gives `ForbiddenError`. Never retried.
    pub async fn delete_message(&self, chat_id: &str, message_id: &str) -> Result<Message> {
        let r = self
            .http()?
            .delete(self.url(&["chat", chat_id, "message", message_id])?);
        Ok(Message::from_rest(self.json(r).await?)?)
    }
    /// Ask a member of a group chat for permission to open a DM: a card only they can see.
    /// The answer arrives as `on_dm_request`, unless a DM already exists (`already_accepted`).
    /// Limits: 100 per bot per hour, and 24 hours for a user who declined. Never retried.
    pub async fn ask_chat(&self, chat_id: &str, user_id: &str) -> Result<AskChatResult> {
        let r = self
            .http()?
            .post(self.url(&["chat", chat_id, "user", user_id, "ask-chat"])?);
        self.json(r).await
    }
    /// Details of a chat the bot is in. Fields without a name here are kept in `Chat::raw`.
    pub async fn get_chat(&self, chat_id: &str) -> Result<Chat> {
        let mut chat: Chat = self.get(&["chat", chat_id]).await?;
        if chat.raw.get("chat_id").is_none() {
            chat.chat_id = chat_id.to_owned();
        }
        Ok(chat)
    }
    /// One page of members. With `community_id`, profiles come from that community.
    pub async fn get_chat_members(&self, chat_id: &str, opts: MembersQuery) -> Result<Vec<Member>> {
        #[derive(Deserialize)]
        struct Members {
            items: Vec<Member>,
        }
        if opts.limit == 0 {
            return Err(Error::ValidationError("page size must be positive".into()));
        }
        let r = self
            .http()?
            .get(self.url(&["chat", chat_id, "members"])?)
            .query(&opts);
        Ok(self.json::<Members>(r).await?.items)
    }
    /// Stop on a short page. Never return a silently truncated roster.
    pub async fn members_paginated(
        &self,
        chat_id: &str,
        mut opts: MembersQuery,
        max_pages: usize,
    ) -> Result<Vec<Member>> {
        let mut out = Vec::new();
        for _ in 0..max_pages {
            let page = self.get_chat_members(chat_id, opts).await?;
            let n = page.len();
            out.extend(page);
            if n < opts.limit as usize {
                return Ok(out);
            }
            opts.offset = opts
                .offset
                .checked_add(u32::try_from(n).map_err(|_| Error::PageLimit)?)
                .ok_or(Error::PageLimit)?;
        }
        Err(Error::PageLimit)
    }
    /// A user's global profile.
    pub async fn get_user(&self, id: &str) -> Result<User> {
        self.get(&["user", id]).await
    }
    /// A user's profile inside one community.
    pub async fn get_user_in_community(&self, id: &str, community_id: i64) -> Result<User> {
        self.get(&["user", id, "community", &community_id.to_string()])
            .await
    }
    /// Leave a chat.
    pub async fn leave_chat(&self, chat_id: &str) -> Result<()> {
        self.execute(self.http()?.post(self.url(&["leave-chat", chat_id])?))
            .await?;
        Ok(())
    }
    /// Remove a user from a chat. The bot has to be a helper there.
    pub async fn kick_user(&self, chat_id: &str, user_id: &str) -> Result<()> {
        self.execute(
            self.http()?
                .post(self.url(&["chat", chat_id, "kick"])?)
                .json(&serde_json::json!({"user_id":user_id})),
        )
        .await?;
        Ok(())
    }
}

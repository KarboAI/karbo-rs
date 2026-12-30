//! Mock of Karbo's Engine.IO v4 WebSocket endpoint over in-memory pipes. No network, token or player data.
use futures_util::{SinkExt, StreamExt};
use karbo::{ws::transport::MemoryLinks, KarboBotWS, WsOptions};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::io::{duplex, DuplexStream};
use tokio_tungstenite::{accept_async, tungstenite::Message as Frame, WebSocketStream};

type Server = WebSocketStream<DuplexStream>;

/// `n` prepared connections: the client halves go to the library, the server halves to the test.
fn links(n: usize) -> (MemoryLinks, Vec<DuplexStream>) {
    let mut client = VecDeque::new();
    let mut server = vec![];
    for _ in 0..n {
        let (c, s) = duplex(4 * 1024 * 1024);
        client.push_back(c);
        server.push(s);
    }
    (Arc::new(Mutex::new(client)), server)
}

async fn handshake(io: DuplexStream, interval: u64, timeout: u64) -> Server {
    let mut s = accept_async(io).await.unwrap();
    s.send(Frame::Text(
        format!(r#"0{{"sid":"s","upgrades":[],"pingInterval":{interval},"pingTimeout":{timeout},"maxPayload":1000000}}"#).into(),
    ))
    .await
    .unwrap();
    let auth = s.next().await.unwrap().unwrap().into_text().unwrap();
    assert!(auth.starts_with("40{"), "client auth packet: {auth}");
    s.send(Frame::Text(r#"40{"sid":"t"}"#.into()))
        .await
        .unwrap();
    s
}

fn event(i: usize) -> Frame {
    Frame::Text(
        format!(r#"42["new_message",{{"message_id":"m{i}","chat_id":"c{}","user_id":"u","content":"x","created_time":1,"type":0}}]"#, i % 4)
            .into(),
    )
}

fn fast() -> WsOptions {
    WsOptions {
        reconnect_delay: Duration::from_millis(30),
        ..Default::default()
    }
}

fn counter(ws: &mut KarboBotWS, sleep: Duration) -> Arc<AtomicUsize> {
    let seen = Arc::new(AtomicUsize::new(0));
    let c = seen.clone();
    ws.on_message(move |_| {
        let c = c.clone();
        async move {
            if !sleep.is_zero() {
                tokio::time::sleep(sleep).await;
            }
            c.fetch_add(1, SeqCst);
        }
    });
    seen
}

async fn until(seen: &AtomicUsize, n: usize, limit: Duration) {
    let t = Instant::now();
    while seen.load(SeqCst) < n && t.elapsed() < limit {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A burst larger than the callback queue while a callback is slow. Nothing may be lost and the bot must stay connected.
#[tokio::test]
async fn burst_with_slow_handler_is_not_fatal() {
    let (l, mut srv) = links(1);
    let io = srv.remove(0);
    let server = tokio::spawn(async move {
        let mut s = handshake(io, 25_000, 20_000).await;
        for i in 0..3000 {
            s.send(event(i)).await.unwrap();
        }
        tokio::time::sleep(Duration::from_secs(20)).await;
    });
    let mut ws = KarboBotWS::with_url("tok", "ws://127.0.0.1:1")
        .with_memory_links(l)
        .with_options(WsOptions {
            queue_capacity: 128,
            ..fast()
        });
    let seen = counter(&mut ws, Duration::from_millis(1));
    ws.connect().await.unwrap();
    until(&seen, 3000, Duration::from_secs(15)).await;
    let st = ws.stats();
    println!(
        "burst: seen={} overflows={} reconnects={} connected={}",
        seen.load(SeqCst),
        st.overflows,
        st.reconnects,
        st.connected
    );
    assert_eq!(seen.load(SeqCst), 3000, "events were lost: {st:?}");
    assert!(st.connected);
    server.abort();
}

/// Connection drops: the client reconnects and keeps receiving events.
#[tokio::test]
async fn reconnects_after_connection_drop() {
    let (l, mut srv) = links(2);
    let (a, b) = (srv.remove(0), srv.remove(0));
    let server = tokio::spawn(async move {
        let s = handshake(a, 25_000, 20_000).await;
        drop(s);
        let mut s = handshake(b, 25_000, 20_000).await;
        s.send(event(1)).await.unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
    });
    let mut ws = KarboBotWS::with_url("tok", "ws://127.0.0.1:1")
        .with_memory_links(l)
        .with_options(fast());
    let seen = counter(&mut ws, Duration::ZERO);
    ws.connect().await.unwrap();
    until(&seen, 1, Duration::from_secs(5)).await;
    assert_eq!(seen.load(SeqCst), 1, "{:?}", ws.stats());
    assert!(ws.stats().reconnects >= 1);
    server.abort();
}

/// Server sends the Socket.IO disconnect packet (41), for example during its own restart.
#[tokio::test]
async fn server_disconnect_packet_is_followed_by_reconnect() {
    let (l, mut srv) = links(2);
    let (a, b) = (srv.remove(0), srv.remove(0));
    let server = tokio::spawn(async move {
        let mut s = handshake(a, 25_000, 20_000).await;
        s.send(Frame::Text("41".into())).await.unwrap();
        let _ = s.close(None).await;
        let mut s = handshake(b, 25_000, 20_000).await;
        s.send(event(2)).await.unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
    });
    let mut ws = KarboBotWS::with_url("tok", "ws://127.0.0.1:1")
        .with_memory_links(l)
        .with_options(fast());
    let seen = counter(&mut ws, Duration::ZERO);
    ws.connect().await.unwrap();
    until(&seen, 1, Duration::from_secs(5)).await;
    assert_eq!(
        seen.load(SeqCst),
        1,
        "bot stopped after server disconnect: {:?}",
        ws.stats()
    );
    server.abort();
}

/// User-requested shutdown still ends the session for good.
#[tokio::test]
async fn explicit_disconnect_stays_disconnected() {
    let (l, mut srv) = links(2);
    let (a, _b) = (srv.remove(0), srv.remove(0));
    let server = tokio::spawn(async move {
        let _s = handshake(a, 25_000, 20_000).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let ws = KarboBotWS::with_url("tok", "ws://127.0.0.1:1")
        .with_memory_links(l)
        .with_options(fast());
    ws.connect().await.unwrap();
    ws.disconnect().await.unwrap();
    assert_eq!(ws.stats().reconnects, 0);
    assert!(!ws.stats().connected);
    server.abort();
}

/// Receive-path speed with a trivial callback (decode + callback; the in-memory pipe has no network latency).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn throughput() {
    let (l, mut srv) = links(1);
    let io = srv.remove(0);
    let n = 50_000usize;
    let server = tokio::spawn(async move {
        let mut s = handshake(io, 25_000, 20_000).await;
        for i in 0..n {
            s.send(event(i)).await.unwrap();
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let mut ws = KarboBotWS::with_url("tok", "ws://127.0.0.1:1")
        .with_memory_links(l)
        .with_options(fast());
    let seen = counter(&mut ws, Duration::ZERO);
    ws.connect().await.unwrap();
    let t = Instant::now();
    until(&seen, n, Duration::from_secs(25)).await;
    let el = t.elapsed();
    println!(
        "throughput: {} events in {:.0} ms = {:.0}/s",
        seen.load(SeqCst),
        el.as_secs_f64() * 1000.,
        seen.load(SeqCst) as f64 / el.as_secs_f64()
    );
    assert_eq!(seen.load(SeqCst), n);
    server.abort();
}

/// The server pings every 100 ms with a tight window; the client must answer and stay connected.
#[tokio::test]
async fn heartbeat_answers_pings() {
    let (l, mut srv) = links(1);
    let io = srv.remove(0);
    let pongs = Arc::new(AtomicUsize::new(0));
    let p = pongs.clone();
    let server = tokio::spawn(async move {
        let mut s = handshake(io, 100, 300).await;
        for _ in 0..15 {
            s.send(Frame::Text("2".into())).await.unwrap();
            match tokio::time::timeout(Duration::from_millis(400), s.next()).await {
                Ok(Some(Ok(Frame::Text(t)))) if t.as_str() == "3" => {
                    p.fetch_add(1, SeqCst);
                }
                other => panic!("no pong: {other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    let ws = KarboBotWS::with_url("tok", "ws://127.0.0.1:1").with_memory_links(l);
    ws.connect().await.unwrap();
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert!(ws.stats().connected, "dropped while the server was pinging");
    server.await.unwrap();
    assert_eq!(pongs.load(SeqCst), 15);
}

/// The answer to a DM card reaches its own callback, and the callback by name after it.
#[tokio::test]
async fn dm_request_reaches_its_callback() {
    let (l, mut srv) = links(1);
    let io = srv.remove(0);
    let server = tokio::spawn(async move {
        let mut s = handshake(io, 25_000, 20_000).await;
        s.send(Frame::Text(r#"42["dm_request",{"status":"accepted","user_id":"u","source_chat_id":"c","chat_id":"dm"}]"#.into())).await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let mut ws = KarboBotWS::with_url("tok", "ws://127.0.0.1:1")
        .with_memory_links(l)
        .with_options(fast());
    let seen = Arc::new(AtomicUsize::new(0));
    let (a, b) = (seen.clone(), seen.clone());
    ws.on_dm_request(move |r| {
        let a = a.clone();
        async move {
            assert!(r.accepted() && r.chat_id.as_deref() == Some("dm"));
            a.fetch_add(1, SeqCst);
        }
    });
    ws.on("dm_request", move |v| {
        let b = b.clone();
        async move {
            assert_eq!(v["user_id"], "u");
            b.fetch_add(10, SeqCst);
        }
    });
    ws.connect().await.unwrap();
    until(&seen, 11, Duration::from_secs(5)).await;
    assert_eq!(seen.load(SeqCst), 11);
    server.abort();
}

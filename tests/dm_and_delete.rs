//! Private chat requests and message deletion, against a local stand-in for the API.
use axum::{
    extract::Path,
    http::StatusCode,
    routing::{delete, post},
    Json, Router,
};
use karbo::{KarboBot, KarboError};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering::SeqCst},
    Arc,
};

async fn bot() -> (KarboBot, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let n = calls.clone();
    let app = Router::new()
        .route("/bot/chat/{c}/message/{m}", delete(|Path((c, m)): Path<(String, String)>| async move {
            match m.as_str() {
                "mine" => (StatusCode::OK, Json(json!({"message_id": "p1", "chat_id": c, "user_id": "bot", "content": "", "created_time": 5, "type": 5}))),
                "other" => (StatusCode::FORBIDDEN, Json(json!({"error": "not_author"}))),
                _ => (StatusCode::NOT_FOUND, Json(json!({}))),
            }
        }))
        .route("/bot/chat/{c}/user/{u}/ask-chat", post(move |Path((c, u)): Path<(String, String)>| {
            let n = n.clone();
            async move {
                n.fetch_add(1, SeqCst);
                match u.as_str() {
                    "new" => (StatusCode::OK, Json(json!({"status": "pending", "request_id": "r", "message_id": "m", "source_chat_id": c, "community_id": 42}))),
                    "friend" => (StatusCode::OK, Json(json!({"status": "already_accepted", "chat_id": "dm", "chat": {"chat_id": "dm", "type": 2}}))),
                    _ => (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": "ask_chat_cooldown"}))),
                }
            }
        }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (
        KarboBot::builder("tok").base_url(base).build().unwrap(),
        calls,
    )
}

#[tokio::test]
async fn deletes_only_its_own_messages() {
    let (bot, _) = bot().await;
    let left = bot.delete_message("c1", "mine").await.unwrap();
    assert_eq!((left.r#type, left.chat_id.as_str()), (5, "c1"));
    assert!(matches!(
        bot.delete_message("c1", "other").await,
        Err(KarboError::ForbiddenError(_))
    ));
    assert!(matches!(
        bot.delete_message("c1", "gone").await,
        Err(KarboError::NotFoundError(_))
    ));
}

#[tokio::test]
async fn asks_once_and_tells_why_not() {
    let (bot, calls) = bot().await;
    let a = bot.ask_chat("c1", "new").await.unwrap();
    assert_eq!(
        (a.status.as_str(), a.community_id, a.chat.is_none()),
        ("pending", 42, true)
    );
    assert!(a.pending() && !a.already_accepted());
    let a = bot.ask_chat("c1", "friend").await.unwrap();
    assert!(a.already_accepted() && !a.pending());
    assert_eq!(a.chat.unwrap().chat_id, "dm");
    match bot.ask_chat("c1", "declined").await {
        Err(KarboError::RateLimitError { code, .. }) => {
            assert_eq!(code.as_deref(), Some("ask_chat_cooldown"))
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        calls.load(SeqCst),
        3,
        "a request that writes must never be repeated"
    );
}

#[test]
fn dm_answers_are_read() {
    let v: Value = json!({"status": "accepted", "user_id": "u", "source_chat_id": "c", "community_id": "42", "chat_id": "dm", "chat": {"chat_id": "dm"}});
    let r: karbo::DmRequest = serde_json::from_value(v).unwrap();
    assert!(r.accepted() && !r.declined() && r.community_id == 42);
    let r: karbo::DmRequest =
        serde_json::from_value(json!({"status": "declined", "user_id": "u", "chat": null}))
            .unwrap();
    assert!(r.declined() && r.chat.is_none());
}

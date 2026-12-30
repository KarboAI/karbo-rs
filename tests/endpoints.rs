//! Every documented endpoint, checked for method, path, token and body against a local server.
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, Method, Uri},
    Json, Router,
};
use karbo::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

type Log = Arc<Mutex<Vec<(String, String)>>>;

async fn answer(
    State(log): State<Log>,
    method: Method,
    uri: Uri,
    head: HeaderMap,
    body: Bytes,
) -> Json<Value> {
    assert_eq!(head["bot-token"], "tok");
    let call = format!("{method} {uri}");
    log.lock()
        .unwrap()
        .push((call.clone(), String::from_utf8_lossy(&body).into_owned()));
    let user = json!({"user_id": "u1", "nickname": "Nour", "avatar_url": "a.png", "level": "7"});
    let message = json!({"message_id": "m1", "chat_id": "c1", "user_id": "u1", "content": "hi", "created_time": 5, "type": 0});
    Json(match call.as_str() {
        "GET /bot/me" => json!({"bot_id": "b1", "name": "Bot", "status": "active"}),
        "POST /bot/send-message" => json!({"message_id": "m2", "created_time": 9}),
        "POST /bot/upload/image" => json!({"url": "https://img/1.png"}),
        "GET /bot/chat/c1" => {
            json!({"chat_id": "c1", "type": 3, "title": "Room", "later_field": 1})
        }
        "GET /bot/chat/c1/members?limit=2&offset=0" => json!({"items": [user, user]}),
        c if c.starts_with("GET /bot/chat/c1/members") => json!({"items": [user]}),
        c if c.starts_with("GET /bot/user/") => user,
        c if c.contains("/message/") => message,
        c if c.contains("/ask-chat") => json!({"status": "pending", "community_id": 1}),
        _ => json!({}),
    })
}

async fn bot() -> (KarboBot, Log) {
    let log = Log::default();
    let app = Router::new().fallback(answer).with_state(log.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (
        KarboBot::builder("tok").base_url(base).build().unwrap(),
        log,
    )
}

#[tokio::test]
async fn all_twelve_endpoints() {
    let (bot, log) = bot().await;
    assert_eq!(bot.get_me().await.unwrap().name, "Bot");
    let message = OutgoingMessage::new("hi")
        .reply_to("m1")
        .image("i.png")
        .buttons(Button::new("a", "A"));
    assert_eq!(
        bot.send_message("c1", message).await.unwrap().message_id,
        "m2"
    );
    assert_eq!(
        bot.upload_image_bytes("x.png", vec![1, 2, 3])
            .await
            .unwrap(),
        "https://img/1.png"
    );
    let chat = bot.get_chat("c1").await.unwrap();
    assert_eq!(
        (chat.r#type, chat.title.as_str(), &chat.raw["later_field"]),
        (CHAT_TYPE_PRIVATE, "Room", &json!(1))
    );
    assert_eq!(bot.get_message("c1", "m1").await.unwrap().content, "hi");
    bot.delete_message("c1", "m1").await.unwrap();
    let query = MembersQuery {
        community_id: Some(4),
        ..Default::default()
    };
    assert_eq!(
        bot.get_chat_members("c1", query).await.unwrap()[0].avatar,
        "a.png"
    );
    assert_eq!(bot.get_user("u1").await.unwrap().level, 7);
    assert_eq!(
        bot.get_user_in_community("u1", 4).await.unwrap().nickname,
        "Nour"
    );
    bot.leave_chat("c1").await.unwrap();
    bot.kick_user("c1", "u1").await.unwrap();
    assert!(bot.ask_chat("c1", "u1").await.unwrap().pending());

    let log = log.lock().unwrap();
    let calls: Vec<_> = log.iter().map(|(call, _)| call.as_str()).collect();
    assert_eq!(
        calls,
        [
            "GET /bot/me",
            "POST /bot/send-message",
            "POST /bot/upload/image",
            "GET /bot/chat/c1",
            "GET /bot/chat/c1/message/m1",
            "DELETE /bot/chat/c1/message/m1",
            "GET /bot/chat/c1/members?limit=100&offset=0&community_id=4",
            "GET /bot/user/u1",
            "GET /bot/user/u1/community/4",
            "POST /bot/leave-chat/c1",
            "POST /bot/chat/c1/kick",
            "POST /bot/chat/c1/user/u1/ask-chat",
        ]
    );
    let sent: Value = serde_json::from_str(&log[1].1).unwrap();
    assert_eq!(
        (
            &sent["chat_id"],
            &sent["content"],
            &sent["reply_message_id"]
        ),
        (&json!("c1"), &json!("hi"), &json!("m1"))
    );
    assert_eq!(
        (&sent["images"], &sent["inline_buttons"][0][0]["id"]),
        (&json!(["i.png"]), &json!("a"))
    );
    assert!(log[2].1.contains("filename=\"x.png\""));
    assert_eq!(log[10].1, r#"{"user_id":"u1"}"#);
}

#[tokio::test]
async fn members_are_collected_page_by_page() {
    let (bot, log) = bot().await;
    let query = MembersQuery {
        limit: 2,
        ..Default::default()
    };
    assert_eq!(
        bot.members_paginated("c1", query, 5).await.unwrap().len(),
        3
    );
    assert_eq!(log.lock().unwrap().len(), 2);
    assert!(matches!(
        bot.members_paginated("c1", query, 1).await,
        Err(KarboError::PageLimit)
    ));
}

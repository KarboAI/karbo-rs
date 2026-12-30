# karbo-rs

An async Rust client for the [KarboAI Bot API](https://docs.karboai.com): REST, real-time events and inline buttons.

It covers everything in the official Python SDK 0.10.0. This is a community library, not an official KarboAI product.

## Install

```toml
[dependencies]
karbo-rs = { git = "https://github.com/KarboAI/karbo-rs" }
tokio = { version = "1", features = ["full"] }
```

The crate is imported as `karbo`.

## A small bot

```rust,no_run
use karbo::{KarboBot, KarboBotWS};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let token = std::env::var("KARBO_TOKEN")?;
    let bot = KarboBot::new(&token)?;
    let mut ws = KarboBotWS::new(&token);

    ws.on_message(move |message| {
        let bot = bot.clone();
        async move {
            if let Some(("ping", _)) = message.command("!") {
                let _ = bot.reply(&message, "pong").await;
            }
        }
    });

    ws.run_forever().await?;
    Ok(())
}
```

More in [`examples/`](examples): `hello` (commands and buttons), `ask_dm` (asking to open a private chat) and `upload` (pictures).

Keep the token in an environment variable, never in the code.

## API

| Bot API | Method |
|---|---|
| `GET /bot/me` | `get_me` |
| `POST /bot/send-message` | `send_message`, `reply` |
| `POST /bot/upload/image` | `upload_image`, `upload_image_bytes` |
| `GET /bot/chat/{chat_id}` | `get_chat` |
| `GET /bot/chat/{chat_id}/message/{message_id}` | `get_message` |
| `DELETE /bot/chat/{chat_id}/message/{message_id}` | `delete_message` |
| `GET /bot/chat/{chat_id}/members` | `get_chat_members`, `members_paginated` |
| `GET /bot/user/{user_id}` | `get_user` |
| `GET /bot/user/{user_id}/community/{community_id}` | `get_user_in_community` |
| `POST /bot/leave-chat/{chat_id}` | `leave_chat` |
| `POST /bot/chat/{chat_id}/kick` | `kick_user` |
| `POST /bot/chat/{chat_id}/user/{user_id}/ask-chat` | `ask_chat` |

| Event | Handler |
|---|---|
| `new_message` | `on_message` |
| `button_pressed` | `on_button_pressed` |
| `dm_request` | `on_dm_request` |
| any event by name | `on` |
| connection | `on_connect`, `on_disconnect`, `on_error` |

## Buttons

```rust
use karbo::{Button, ButtonStyle, Gradient, OutgoingMessage, Particles, Pulse, SwipeInteraction};

let message = OutgoingMessage::new("Confirm payment?").buttons([[
    Button::new("pay", "Pay")
        .style(
            ButtonStyle::default()
                .shape("capsule")
                .gradient(Gradient::new("#22C55E", "#15803D").direction("diagonal")),
        )
        .interaction(SwipeInteraction::new("Slide to pay"))
        .animation(Pulse::new(900))
        .particles(Particles::spark()),
    Button::new("cancel", "Cancel"),
]]);
assert_eq!(message.inline_buttons.len(), 1);
```

Fields that Karbo adds later can be sent as raw JSON with `ButtonRows::try_from(value)`.

## Extras

These are additions on top of the official SDK. They only use the documented API.

| Extra | Default |
|---|---|
| At most N requests at once: `builder().max_concurrency(n)` | 16 |
| Repeat failed reads, honouring `Retry-After`: `builder().read_retries(n)`, up to 5. Writes are never repeated | off |
| Remember names and avatars: `builder().profile_cache(size, ttl)` with `display_profile` | off |
| Whole member list with a page limit: `members_paginated` | |
| Upload from memory: `upload_image_bytes` | |
| Open the connection early with one `get_me`: `warm_up` | |
| Handle several chats at once, each in order: `with_chat_concurrency(n)` | 1 |
| Reconnect delays, timeouts, queue size: `with_options(WsOptions)` | reconnects after 1 to 30 s |
| Counters without message content: `stats` | |
| Limit on response size: `builder().response_limit(bytes)` | 8 MiB |

Plain HTTP is refused, except to the local machine for tests.

## Errors

`KarboError` has the same kinds as the Python SDK: `AuthenticationError`, `ForbiddenError`, `NotFoundError`, `ValidationError`, `RateLimitError` and `APIError`, plus local ones such as `Timeout`. Printing an error never shows the token, the URL or the server's answer.

## Tests

`cargo test` runs against a local server. No token is needed.

## License

[MIT](LICENSE)

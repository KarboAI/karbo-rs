//! `!dm` asks the sender for permission to open a private chat.
//!
//! KARBO_TOKEN=... cargo run --example ask_dm
use karbo::{KarboBot, KarboBotWS, KarboError};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let token = std::env::var("KARBO_TOKEN")?;
    let bot = KarboBot::new(&token)?;
    let mut ws = KarboBotWS::new(&token);

    let api = bot.clone();
    ws.on_message(move |message| {
        let api = api.clone();
        async move {
            if !matches!(message.command("!"), Some(("dm", _))) {
                return;
            }
            match api.ask_chat(&message.chat_id, &message.user_id).await {
                Ok(asked) if asked.already_accepted() => {
                    if let Some(chat) = asked.chat_id {
                        let _ = api.send_message(&chat, "We already have a chat.").await;
                    }
                }
                Ok(_) => println!("asked, waiting for the answer"),
                Err(KarboError::RateLimitError { code, .. }) => println!("not now: {code:?}"),
                Err(error) => eprintln!("could not ask: {error}"),
            }
        }
    });

    ws.on_dm_request(move |answer| {
        let api = bot.clone();
        async move {
            if let (true, Some(chat)) = (answer.accepted(), &answer.chat_id) {
                let _ = api.send_message(chat, "Thanks for accepting!").await;
            }
        }
    });

    ws.run_forever().await?;
    Ok(())
}

//! Answers `!ping` and shows two buttons for `!menu`.
//!
//! KARBO_TOKEN=... cargo run --example hello
use karbo::{Button, ButtonStyle, KarboBot, KarboBotWS, OutgoingMessage, Pulse, SwipeInteraction};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let token = std::env::var("KARBO_TOKEN")?;
    let bot = KarboBot::new(&token)?;
    println!("signed in as {}", bot.get_me().await?.name);

    let mut ws = KarboBotWS::new(&token);

    let api = bot.clone();
    ws.on_message(move |message| {
        let api = api.clone();
        async move {
            // Never answer other bots, or two bots can talk to each other forever.
            if message.author.as_ref().is_some_and(|a| a.is_api_bot) {
                return;
            }
            let answer = match message.command("!") {
                Some(("ping", _)) => OutgoingMessage::new("pong"),
                Some(("menu", _)) => OutgoingMessage::new("Pick one").buttons([[
                    Button::new("hello", "Say hello")
                        .style(ButtonStyle::default().color("#22C55E").shape("capsule"))
                        .animation(Pulse::default()),
                    Button::new("sure", "Confirm")
                        .interaction(SwipeInteraction::new("Slide to confirm")),
                ]]),
                _ => return,
            };
            if let Err(error) = api.reply(&message, answer).await {
                eprintln!("could not answer: {error}");
            }
        }
    });

    ws.on_button_pressed(move |press| {
        let api = bot.clone();
        async move {
            let text = format!("Button `{}` was pressed", press.button_id);
            if let Err(error) = api.send_message(&press.chat_id, text).await {
                eprintln!("could not answer: {error}");
            }
        }
    });

    ws.run_forever().await?;
    Ok(())
}

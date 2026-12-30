//! Sends a picture to a chat.
//!
//! KARBO_TOKEN=... cargo run --example upload -- CHAT_ID picture.png
use karbo::{KarboBot, OutgoingMessage};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bot = KarboBot::new(std::env::var("KARBO_TOKEN")?)?;
    let mut args = std::env::args().skip(1);
    let (Some(chat), Some(path)) = (args.next(), args.next()) else {
        return Err("usage: upload CHAT_ID FILE".into());
    };
    let url = bot.upload_image(path).await?;
    let sent = bot
        .send_message(&chat, OutgoingMessage::new("").image(url))
        .await?;
    println!("sent {}", sent.message_id);
    Ok(())
}

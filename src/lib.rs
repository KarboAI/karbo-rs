//! An async client for the [KarboAI Bot API](https://docs.karboai.com).
//!
//! [`KarboBot`] sends requests, [`KarboBotWS`] receives events, and [`Button`] builds inline buttons.
//! The README has a small bot to start from.
#![forbid(unsafe_code)]
pub mod models;
pub use models::*;
pub mod buttons;
pub use buttons::*;
pub mod ws;
pub use ws::*;
mod profiles;
pub use profiles::DisplayProfile;
pub mod error;
pub use error::KarboError::{
    APIError, AuthenticationError, ForbiddenError, NotFoundError, RateLimitError, ValidationError,
};
pub use error::{KarboError, Result};
pub mod client;
pub use client::*;

/// The official SDK version this crate matches.
pub const KARBO_SDK_TARGET: &str = "0.10.0";

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

impl Message {
    /// Borrow the command and its remaining arguments without allocating.
    /// Does not normalize, translate, or authorize commands on the caller's behalf.
    pub fn command<'a>(&'a self, prefix: &str) -> Option<(&'a str, &'a str)> {
        if prefix.is_empty() || self.r#type != NORMAL_MESSAGE {
            return None;
        }
        let body = self.content.trim().strip_prefix(prefix)?.trim_start();
        if body.is_empty() {
            return None;
        }
        let (name, rest) = body.split_once(char::is_whitespace).unwrap_or((body, ""));
        Some((name, rest.trim_start()))
    }
}

#[test]
fn arabic_commands_borrow_the_payload() {
    let mut m: Message = serde_json::from_str(r#"{"content":"  !حيواني   ٢٧   "}"#).unwrap();
    assert_eq!(m.command("!"), Some(("حيواني", "٢٧")));
    assert_eq!(m.command(""), None);
    assert_eq!(m.command("/"), None);
    m.r#type = JOIN_CHAT_MESSAGE;
    assert_eq!(m.command("!"), None);
}

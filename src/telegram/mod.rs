//! Telegram Bot API transport.

pub mod client;
pub mod error;
pub mod markup;

pub use client::TelegramClient;
pub use error::TelegramError;

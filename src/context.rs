//! Shared service handles used by background jobs and the Telegram router.

use std::sync::Arc;

use crate::lolz::LolzClient;
use crate::storage::Database;
use crate::telegram::TelegramClient;

/// Cloned handle to shared application services.
#[derive(Clone)]
pub struct AppContext {
    /// SQLite database.
    pub db: Database,
    /// Lolzteam API client.
    pub lolz: Arc<LolzClient>,
    /// Telegram Bot API client.
    pub tg: Arc<TelegramClient>,
    /// Owner Telegram user id (also the private chat id).
    pub admin_id: i64,
}

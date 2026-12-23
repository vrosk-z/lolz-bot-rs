//! Shared service handles used by background jobs and the Telegram router.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::lolz::LolzClient;
use crate::storage::Database;
use crate::telegram::TelegramClient;

/// Per-thread locks serializing bump decisions and POST requests.
#[derive(Default)]
pub struct ThreadLocks {
    locks: Mutex<HashMap<i64, Weak<Mutex<()>>>>,
}

impl ThreadLocks {
    /// Acquire the lock for one thread, pruning stale weak entries.
    pub async fn lock(&self, thread_id: i64) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut map = self.locks.lock().await;
            map.retain(|_, weak| weak.strong_count() > 0);
            if let Some(existing) = map.get(&thread_id).and_then(Weak::upgrade) {
                existing
            } else {
                let created = Arc::new(Mutex::new(()));
                map.insert(thread_id, Arc::downgrade(&created));
                created
            }
        };
        mutex.lock_owned().await
    }
}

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
    /// Per-thread bump locks shared by the auto-bumper and manual bumps.
    pub bump_locks: Arc<ThreadLocks>,
}

//! Internal job state stored in `job_state`.

use super::{Database, StorageResult};

/// Telegram update offset for long polling.
pub const STATE_TG_OFFSET: &str = "tg_update_offset";
/// Last successful tracker cycle timestamp.
pub const STATE_LAST_TRACK_AT: &str = "last_track_at";
/// Last stale-data pruning timestamp.
pub const STATE_LAST_PRUNE_AT: &str = "last_prune_at";
/// Last tracker cycle error.
pub const STATE_LAST_TRACK_ERROR: &str = "last_track_error";
/// Last successful subscription poll timestamp.
pub const STATE_LAST_POLL_AT: &str = "last_poll_at";
/// Last subscription poll error.
pub const STATE_LAST_POLL_ERROR: &str = "last_poll_error";
/// Last bumper error.
pub const STATE_LAST_BUMP_ERROR: &str = "last_bump_error";
/// Pending interactive dialogue awaiting text input.
pub const STATE_DIALOGUE: &str = "dialogue";
/// Timestamp until which Telegram delivery is globally backed off.
pub const STATE_NOTIFIER_BACKOFF_UNTIL: &str = "notifier_backoff_until";
/// Last Telegram delivery error.
pub const STATE_LAST_NOTIFY_ERROR: &str = "last_notify_error";

impl Database {
    /// Read a raw job state value.
    pub async fn get_state(&self, name: &str) -> StorageResult<Option<String>> {
        let row: Option<(String,)> = sqlx::query_as("SELECT value FROM job_state WHERE name = ?")
            .bind(name)
            .fetch_optional(self.pool())
            .await?;
        Ok(row.map(|(value,)| value))
    }

    /// Read an integer job state value.
    pub async fn get_state_i64(&self, name: &str) -> StorageResult<Option<i64>> {
        let raw = self.get_state(name).await?;
        match raw {
            None => Ok(None),
            Some(value) => value
                .trim()
                .parse::<i64>()
                .map(Some)
                .map_err(|_| super::StorageError::InvalidData("job state is not an integer")),
        }
    }

    /// Write a raw job state value.
    pub async fn set_state(&self, name: &str, value: &str, now: i64) -> StorageResult<()> {
        sqlx::query(
            "INSERT INTO job_state (name, value, updated_at) VALUES (?, ?, ?) \
             ON CONFLICT(name) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(name)
        .bind(value)
        .bind(now)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Write a raw job state value inside a transaction.
    pub async fn set_state_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        name: &str,
        value: &str,
        now: i64,
    ) -> StorageResult<()> {
        sqlx::query(
            "INSERT INTO job_state (name, value, updated_at) VALUES (?, ?, ?) \
             ON CONFLICT(name) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(name)
        .bind(value)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Write an integer job state value.
    pub async fn set_state_i64(&self, name: &str, value: i64, now: i64) -> StorageResult<()> {
        self.set_state(name, &value.to_string(), now).await
    }

    /// Remove an optional state value.
    pub async fn clear_state(&self, name: &str) -> StorageResult<()> {
        sqlx::query("DELETE FROM job_state WHERE name = ?")
            .bind(name)
            .execute(self.pool())
            .await?;
        Ok(())
    }
}

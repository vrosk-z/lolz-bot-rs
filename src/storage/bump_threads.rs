//! Auto-bump thread repository.

use sqlx::FromRow;

use super::{Database, StorageResult};

/// Auto-bump thread row.
#[derive(Clone, Debug, FromRow)]
pub struct BumpThread {
    /// Thread identifier.
    pub thread_id: i64,
    /// Whether auto-bump is enabled.
    pub enabled: i64,
    /// When the thread was added.
    pub added_at: i64,
    /// Last known bump timestamp.
    pub last_bump_at: Option<i64>,
    /// Cached next bump availability timestamp.
    pub next_available_at: Option<i64>,
    /// Last bump-state check timestamp.
    pub last_checked_at: Option<i64>,
    /// Last bump error message.
    pub last_error: Option<String>,
    /// Consecutive check/bump error count for exponential backoff.
    pub error_attempts: i64,
}

impl Database {
    /// List all auto-bump threads.
    pub async fn list_bump_threads(&self) -> StorageResult<Vec<BumpThread>> {
        Ok(sqlx::query_as(
            "SELECT thread_id, enabled, added_at, last_bump_at, next_available_at, last_checked_at, last_error, error_attempts FROM bump_threads ORDER BY added_at ASC, thread_id ASC",
        )
        .fetch_all(self.pool())
        .await?)
    }

    /// Fetch one auto-bump thread.
    pub async fn get_bump_thread(&self, thread_id: i64) -> StorageResult<Option<BumpThread>> {
        Ok(sqlx::query_as(
            "SELECT thread_id, enabled, added_at, last_bump_at, next_available_at, last_checked_at, last_error, error_attempts FROM bump_threads WHERE thread_id = ?",
        )
        .bind(thread_id)
        .fetch_optional(self.pool())
        .await?)
    }

    /// Add a thread to auto-bump. Returns whether it was newly added.
    pub async fn add_bump_thread(&self, thread_id: i64, now: i64) -> StorageResult<bool> {
        let result = sqlx::query(
            "INSERT OR IGNORE INTO bump_threads (thread_id, enabled, added_at) VALUES (?, 1, ?)",
        )
        .bind(thread_id)
        .bind(now)
        .execute(self.pool())
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Remove a thread from auto-bump.
    pub async fn remove_bump_thread(&self, thread_id: i64) -> StorageResult<bool> {
        let result = sqlx::query("DELETE FROM bump_threads WHERE thread_id = ?")
            .bind(thread_id)
            .execute(self.pool())
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Enable or disable an auto-bump thread.
    pub async fn set_bump_enabled(&self, thread_id: i64, enabled: bool) -> StorageResult<bool> {
        let result = sqlx::query("UPDATE bump_threads SET enabled = ? WHERE thread_id = ?")
            .bind(i64::from(enabled))
            .bind(thread_id)
            .execute(self.pool())
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Store the result of a bump-state check and update the consecutive error count.
    pub async fn update_bump_check(
        &self,
        thread_id: i64,
        next_available_at: Option<i64>,
        checked_at: i64,
        error: Option<&str>,
    ) -> StorageResult<()> {
        sqlx::query(
            "UPDATE bump_threads SET \
               next_available_at = ?, \
               last_checked_at = ?, \
               last_error = ?, \
               error_attempts = CASE WHEN ? IS NULL THEN 0 ELSE error_attempts + 1 END \
             WHERE thread_id = ?",
        )
        .bind(next_available_at)
        .bind(checked_at)
        .bind(error)
        .bind(error)
        .bind(thread_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Record a successful bump inside a transaction.
    pub async fn record_bump_success_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        thread_id: i64,
        bump_ts: i64,
        next_available_at: Option<i64>,
        now: i64,
    ) -> StorageResult<()> {
        sqlx::query(
            "UPDATE bump_threads SET last_bump_at = ?, next_available_at = ?, last_checked_at = ?, last_error = NULL, error_attempts = 0 WHERE thread_id = ?",
        )
        .bind(bump_ts)
        .bind(next_available_at)
        .bind(now)
        .bind(thread_id)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Record a successful bump.
    pub async fn record_bump_success(
        &self,
        thread_id: i64,
        bump_ts: i64,
        next_available_at: Option<i64>,
        now: i64,
    ) -> StorageResult<()> {
        let mut tx = self.begin_immediate().await?;
        Self::record_bump_success_tx(&mut tx, thread_id, bump_ts, next_available_at, now).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Record an externally detected bump on an owned thread inside a transaction.
    ///
    /// Returns `true` when the bump is new enough to notify about.
    pub async fn mark_external_bump_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        thread_id: i64,
        bump_ts: i64,
        now: i64,
    ) -> StorageResult<bool> {
        let result = sqlx::query(
            "UPDATE bump_threads SET last_bump_at = ?, next_available_at = NULL, last_checked_at = ? \
             WHERE thread_id = ? AND ? > COALESCE(last_bump_at, 0) + 15",
        )
        .bind(bump_ts)
        .bind(now)
        .bind(thread_id)
        .bind(bump_ts)
        .execute(&mut **tx)
        .await?;
        Ok(result.rows_affected() > 0)
    }
}

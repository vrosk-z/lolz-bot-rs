//! Transactional notification outbox.

use sqlx::{FromRow, Sqlite, Transaction};

use crate::domain::event::EventPayload;

use super::{Database, StorageResult};

/// Pending or delivered outbox row.
#[derive(Clone, Debug, FromRow)]
pub struct OutboxEvent {
    /// Row identifier.
    pub id: i64,
    /// Deterministic deduplication key.
    pub dedup_key: String,
    /// Event kind.
    pub kind: String,
    /// Serialized [`EventPayload`].
    pub payload: String,
    /// Creation timestamp.
    pub created_at: i64,
    /// Earliest delivery timestamp (quiet hours deferral).
    pub due_at: i64,
    /// Delivery attempts so far.
    pub attempts: i64,
    /// Earliest next retry timestamp.
    pub next_attempt_at: i64,
    /// Delivery timestamp.
    pub delivered_at: Option<i64>,
    /// Permanent failure timestamp.
    pub failed_at: Option<i64>,
    /// Last delivery error.
    pub last_error: Option<String>,
}

impl Database {
    /// Insert an event inside a transaction, ignoring duplicate dedup keys.
    pub async fn enqueue_event_tx(
        tx: &mut Transaction<'_, Sqlite>,
        payload: &EventPayload,
        now: i64,
    ) -> StorageResult<bool> {
        let serialized = serde_json::to_string(payload)
            .map_err(|_| super::StorageError::InvalidData("event payload serialization"))?;
        let result = sqlx::query(
            "INSERT OR IGNORE INTO outbox (dedup_key, kind, payload, created_at, due_at, next_attempt_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(payload.dedup_key())
        .bind(payload.kind())
        .bind(serialized)
        .bind(now)
        .bind(now)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Insert an event in its own transaction.
    pub async fn enqueue_event(&self, payload: &EventPayload, now: i64) -> StorageResult<bool> {
        let mut tx = self.begin_immediate().await?;
        let inserted = Self::enqueue_event_tx(&mut tx, payload, now).await?;
        tx.commit().await?;
        Ok(inserted)
    }

    /// Pending events due for delivery.
    pub async fn due_outbox(&self, now: i64, limit: i64) -> StorageResult<Vec<OutboxEvent>> {
        Ok(sqlx::query_as(
            "SELECT id, dedup_key, kind, payload, created_at, due_at, attempts, next_attempt_at, delivered_at, failed_at, last_error \
             FROM outbox \
             WHERE delivered_at IS NULL AND failed_at IS NULL AND due_at <= ? AND next_attempt_at <= ? \
             ORDER BY id ASC LIMIT ?",
        )
        .bind(now)
        .bind(now)
        .bind(limit)
        .fetch_all(self.pool())
        .await?)
    }

    /// Mark an event delivered.
    pub async fn mark_outbox_delivered(&self, id: i64, now: i64) -> StorageResult<()> {
        sqlx::query("UPDATE outbox SET delivered_at = ? WHERE id = ?")
            .bind(now)
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Defer an event (quiet hours).
    pub async fn defer_outbox(&self, id: i64, due_at: i64) -> StorageResult<()> {
        sqlx::query("UPDATE outbox SET due_at = ? WHERE id = ? AND delivered_at IS NULL AND failed_at IS NULL")
            .bind(due_at)
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Record a delivery failure and schedule a retry or permanent failure.
    pub async fn record_outbox_failure(
        &self,
        id: i64,
        now: i64,
        next_attempt_at: i64,
        error: &str,
        max_attempts: i64,
    ) -> StorageResult<()> {
        sqlx::query(
            "UPDATE outbox SET \
               attempts = attempts + 1, \
               next_attempt_at = ?, \
               last_error = ?, \
               failed_at = CASE WHEN attempts + 1 >= ? THEN ? ELSE failed_at END \
             WHERE id = ?",
        )
        .bind(next_attempt_at)
        .bind(error)
        .bind(max_attempts)
        .bind(now)
        .bind(id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Push the next attempt without consuming an attempt (e.g. token outage).
    pub async fn retry_outbox_later(&self, id: i64, next_attempt_at: i64) -> StorageResult<()> {
        sqlx::query(
            "UPDATE outbox SET next_attempt_at = ? WHERE id = ? AND delivered_at IS NULL AND failed_at IS NULL",
        )
        .bind(next_attempt_at)
        .bind(id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Count pending events.
    pub async fn pending_outbox_count(&self) -> StorageResult<i64> {
        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM outbox WHERE delivered_at IS NULL AND failed_at IS NULL",
        )
        .fetch_one(self.pool())
        .await?;
        Ok(count)
    }

    /// Count permanently failed outbox events that have not been pruned yet.
    pub async fn failed_outbox_count(&self) -> StorageResult<i64> {
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM outbox WHERE failed_at IS NOT NULL")
                .fetch_one(self.pool())
                .await?;
        Ok(count)
    }
}

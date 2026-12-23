//! Thread subscription repository.

use sqlx::FromRow;

use crate::domain::subscription::WatchEvents;

use super::{Database, StorageResult};

/// Subscription row.
#[derive(Clone, Debug, FromRow)]
pub struct Subscription {
    /// Thread identifier.
    pub thread_id: i64,
    /// Watch replies flag.
    pub watch_replies: i64,
    /// Watch bumps flag.
    pub watch_bumps: i64,
    /// Last processed post id.
    pub cursor_post_id: i64,
    /// Last processed bump timestamp.
    pub cursor_bump_ts: i64,
    /// Creation timestamp.
    pub created_at: i64,
    /// Last successful or attempted poll timestamp.
    pub last_polled_at: Option<i64>,
}

impl Subscription {
    /// Decode watched events.
    #[must_use]
    pub const fn events(&self) -> WatchEvents {
        WatchEvents {
            replies: self.watch_replies != 0,
            bumps: self.watch_bumps != 0,
        }
    }
}

impl Database {
    /// Create or update a subscription with fresh cursors.
    pub async fn upsert_subscription(
        &self,
        thread_id: i64,
        events: WatchEvents,
        cursor_post_id: i64,
        cursor_bump_ts: i64,
        now: i64,
    ) -> StorageResult<()> {
        sqlx::query(
            "INSERT INTO subscriptions (thread_id, watch_replies, watch_bumps, cursor_post_id, cursor_bump_ts, created_at, last_polled_at) \
             VALUES (?, ?, ?, ?, ?, ?, NULL) \
             ON CONFLICT(thread_id) DO UPDATE SET \
               watch_replies = excluded.watch_replies, \
               watch_bumps = excluded.watch_bumps, \
               cursor_post_id = excluded.cursor_post_id, \
               cursor_bump_ts = excluded.cursor_bump_ts, \
               last_polled_at = NULL",
        )
        .bind(thread_id)
        .bind(i64::from(events.replies))
        .bind(i64::from(events.bumps))
        .bind(cursor_post_id)
        .bind(cursor_bump_ts)
        .bind(now)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Remove a subscription.
    pub async fn remove_subscription(&self, thread_id: i64) -> StorageResult<bool> {
        let result = sqlx::query("DELETE FROM subscriptions WHERE thread_id = ?")
            .bind(thread_id)
            .execute(self.pool())
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// List all subscriptions.
    pub async fn list_subscriptions(&self) -> StorageResult<Vec<Subscription>> {
        Ok(sqlx::query_as(
            "SELECT thread_id, watch_replies, watch_bumps, cursor_post_id, cursor_bump_ts, created_at, last_polled_at FROM subscriptions ORDER BY created_at ASC, thread_id ASC",
        )
        .fetch_all(self.pool())
        .await?)
    }

    /// Fetch one subscription inside a transaction.
    pub async fn get_subscription_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        thread_id: i64,
    ) -> StorageResult<Option<Subscription>> {
        Ok(sqlx::query_as(
            "SELECT thread_id, watch_replies, watch_bumps, cursor_post_id, cursor_bump_ts, created_at, last_polled_at FROM subscriptions WHERE thread_id = ?",
        )
        .bind(thread_id)
        .fetch_optional(&mut **tx)
        .await?)
    }

    /// Fetch one subscription.
    pub async fn get_subscription(&self, thread_id: i64) -> StorageResult<Option<Subscription>> {
        Ok(sqlx::query_as(
            "SELECT thread_id, watch_replies, watch_bumps, cursor_post_id, cursor_bump_ts, created_at, last_polled_at FROM subscriptions WHERE thread_id = ?",
        )
        .bind(thread_id)
        .fetch_optional(self.pool())
        .await?)
    }

    /// Update watched events for an existing subscription.
    pub async fn set_subscription_events(
        &self,
        thread_id: i64,
        events: WatchEvents,
    ) -> StorageResult<bool> {
        let result = sqlx::query(
            "UPDATE subscriptions SET watch_replies = ?, watch_bumps = ? WHERE thread_id = ?",
        )
        .bind(i64::from(events.replies))
        .bind(i64::from(events.bumps))
        .bind(thread_id)
        .execute(self.pool())
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Subscriptions whose polling interval has elapsed, least recently polled first.
    pub async fn due_subscriptions(
        &self,
        now: i64,
        interval_sec: i64,
    ) -> StorageResult<Vec<Subscription>> {
        Ok(sqlx::query_as(
            "SELECT thread_id, watch_replies, watch_bumps, cursor_post_id, cursor_bump_ts, created_at, last_polled_at FROM subscriptions WHERE last_polled_at IS NULL OR last_polled_at <= ? ORDER BY COALESCE(last_polled_at, 0) ASC, thread_id ASC",
        )
        .bind(now.saturating_sub(interval_sec))
        .fetch_all(self.pool())
        .await?)
    }

    /// Update cursors and last poll timestamp inside a transaction.
    pub async fn update_subscription_cursors_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        thread_id: i64,
        cursor_post_id: i64,
        cursor_bump_ts: i64,
        polled_at: i64,
    ) -> StorageResult<()> {
        sqlx::query(
            "UPDATE subscriptions SET cursor_post_id = ?, cursor_bump_ts = ?, last_polled_at = ? WHERE thread_id = ?",
        )
        .bind(cursor_post_id)
        .bind(cursor_bump_ts)
        .bind(polled_at)
        .bind(thread_id)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Advance cursors only if the subscription still matches the polled snapshot.
    pub async fn update_subscription_cursors_guarded_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        expected: &Subscription,
        cursor_post_id: i64,
        cursor_bump_ts: i64,
        polled_at: i64,
    ) -> StorageResult<bool> {
        let result = sqlx::query(
            "UPDATE subscriptions SET cursor_post_id = ?, cursor_bump_ts = ?, last_polled_at = ? \
             WHERE thread_id = ? AND watch_replies = ? AND watch_bumps = ? \
               AND cursor_post_id = ? AND cursor_bump_ts = ? AND created_at = ?",
        )
        .bind(cursor_post_id)
        .bind(cursor_bump_ts)
        .bind(polled_at)
        .bind(expected.thread_id)
        .bind(expected.watch_replies)
        .bind(expected.watch_bumps)
        .bind(expected.cursor_post_id)
        .bind(expected.cursor_bump_ts)
        .bind(expected.created_at)
        .execute(&mut **tx)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Update cursors and last poll timestamp after a successful poll.
    pub async fn update_subscription_cursors(
        &self,
        thread_id: i64,
        cursor_post_id: i64,
        cursor_bump_ts: i64,
        polled_at: i64,
    ) -> StorageResult<()> {
        let mut tx = self.begin_immediate().await?;
        Self::update_subscription_cursors_tx(
            &mut tx,
            thread_id,
            cursor_post_id,
            cursor_bump_ts,
            polled_at,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Record a poll attempt without changing cursors (used on errors).
    pub async fn mark_subscription_polled(
        &self,
        thread_id: i64,
        polled_at: i64,
    ) -> StorageResult<()> {
        sqlx::query("UPDATE subscriptions SET last_polled_at = ? WHERE thread_id = ?")
            .bind(polled_at)
            .bind(thread_id)
            .execute(self.pool())
            .await?;
        Ok(())
    }
}

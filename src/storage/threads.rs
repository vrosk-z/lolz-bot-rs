//! Thread cache, bump events, and position state.

use std::collections::HashMap;

use sqlx::{FromRow, Sqlite, Transaction};

use crate::domain::thread::ThreadInfo;

use super::{Database, StorageResult};

/// Cached thread row.
#[derive(Clone, Debug, FromRow)]
pub struct ThreadRecord {
    /// Thread identifier.
    pub thread_id: i64,
    /// Containing forum identifier.
    pub forum_id: i64,
    /// Author user identifier.
    pub author_id: i64,
    /// Author username.
    pub author_name: String,
    /// Thread title.
    pub title: String,
    /// Thread URL.
    pub view_url: String,
    /// Whether the thread is pinned.
    pub sticky: i64,
    /// Last bump timestamp.
    pub last_bump_date: i64,
    /// Last post identifier.
    pub last_post_id: i64,
    /// Last post timestamp.
    pub last_post_date: i64,
    /// Reply count.
    pub reply_count: i64,
    /// View count.
    pub view_count: i64,
    /// Listing position including pinned threads.
    pub pos: Option<i64>,
    /// Listing position among non-pinned threads.
    pub live_pos: Option<i64>,
    /// First seen timestamp.
    pub first_seen_at: i64,
    /// Last update timestamp.
    pub updated_at: i64,
}

/// Detected bump event to persist.
#[derive(Clone, Debug)]
pub struct BumpEventInput {
    /// Forum identifier.
    pub forum_id: i64,
    /// Thread identifier.
    pub thread_id: i64,
    /// Thread author user identifier.
    pub user_id: i64,
    /// Thread author username.
    pub username: String,
    /// Bump timestamp.
    pub bump_ts: i64,
    /// Detection timestamp.
    pub detected_at: i64,
    /// Interval since previous bump.
    pub interval_sec: Option<i64>,
    /// Position before the bump.
    pub pos_before: Option<i64>,
    /// Position after the bump.
    pub pos_after: i64,
    /// Live position after the bump.
    pub live_pos_after: i64,
    /// Whether the thread is pinned.
    pub sticky: bool,
}

impl Database {
    /// Fetch a cached thread.
    pub async fn get_thread(&self, thread_id: i64) -> StorageResult<Option<ThreadRecord>> {
        Ok(sqlx::query_as(
            "SELECT thread_id, forum_id, author_id, author_name, title, view_url, sticky, last_bump_date, last_post_id, last_post_date, reply_count, view_count, pos, live_pos, first_seen_at, updated_at FROM threads WHERE thread_id = ?",
        )
        .bind(thread_id)
        .fetch_optional(self.pool())
        .await?)
    }

    /// Upsert thread metadata without touching listing positions.
    pub async fn upsert_thread_meta(&self, info: &ThreadInfo, now: i64) -> StorageResult<()> {
        let mut tx = self.begin_immediate().await?;
        Self::upsert_thread_meta_tx(&mut tx, info, now).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Upsert thread metadata inside a transaction.
    pub async fn upsert_thread_meta_tx(
        tx: &mut Transaction<'_, Sqlite>,
        info: &ThreadInfo,
        now: i64,
    ) -> StorageResult<()> {
        sqlx::query(
            "INSERT INTO threads (thread_id, forum_id, author_id, author_name, title, view_url, sticky, \
               last_bump_date, last_post_id, last_post_date, reply_count, view_count, first_seen_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(thread_id) DO UPDATE SET \
               forum_id = excluded.forum_id, \
               author_id = excluded.author_id, \
               author_name = excluded.author_name, \
               title = excluded.title, \
               view_url = excluded.view_url, \
               sticky = excluded.sticky, \
               last_bump_date = MAX(threads.last_bump_date, excluded.last_bump_date), \
               last_post_id = MAX(threads.last_post_id, excluded.last_post_id), \
               last_post_date = MAX(threads.last_post_date, excluded.last_post_date), \
               reply_count = excluded.reply_count, \
               view_count = excluded.view_count, \
               updated_at = excluded.updated_at",
        )
        .bind(info.thread_id)
        .bind(info.forum_id)
        .bind(info.author_id)
        .bind(&info.author_name)
        .bind(&info.title)
        .bind(&info.view_url)
        .bind(i64::from(info.sticky))
        .bind(info.last_bump_date)
        .bind(info.last_post_id)
        .bind(info.last_post_date)
        .bind(info.reply_count)
        .bind(info.view_count)
        .bind(now)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Upsert thread metadata and listing position inside a transaction.
    pub async fn upsert_thread_position_tx(
        tx: &mut Transaction<'_, Sqlite>,
        info: &ThreadInfo,
        pos: i64,
        live_pos: i64,
        now: i64,
    ) -> StorageResult<()> {
        sqlx::query(
            "INSERT INTO threads (thread_id, forum_id, author_id, author_name, title, view_url, sticky, \
               last_bump_date, last_post_id, last_post_date, reply_count, view_count, pos, live_pos, first_seen_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(thread_id) DO UPDATE SET \
               forum_id = excluded.forum_id, \
               author_id = excluded.author_id, \
               author_name = excluded.author_name, \
               title = excluded.title, \
               view_url = excluded.view_url, \
               sticky = excluded.sticky, \
               last_bump_date = MAX(threads.last_bump_date, excluded.last_bump_date), \
               last_post_id = MAX(threads.last_post_id, excluded.last_post_id), \
               last_post_date = MAX(threads.last_post_date, excluded.last_post_date), \
               reply_count = excluded.reply_count, \
               view_count = excluded.view_count, \
               pos = excluded.pos, \
               live_pos = excluded.live_pos, \
               updated_at = excluded.updated_at",
        )
        .bind(info.thread_id)
        .bind(info.forum_id)
        .bind(info.author_id)
        .bind(&info.author_name)
        .bind(&info.title)
        .bind(&info.view_url)
        .bind(i64::from(info.sticky))
        .bind(info.last_bump_date)
        .bind(info.last_post_id)
        .bind(info.last_post_date)
        .bind(info.reply_count)
        .bind(info.view_count)
        .bind(pos)
        .bind(live_pos)
        .bind(now)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// Clear cached listing positions for a thread that left the tracked pages.
    pub async fn clear_thread_position_tx(
        tx: &mut Transaction<'_, Sqlite>,
        thread_id: i64,
    ) -> StorageResult<()> {
        sqlx::query("UPDATE threads SET pos = NULL, live_pos = NULL WHERE thread_id = ?")
            .bind(thread_id)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    /// Load cached threads for a forum inside a transaction.
    pub async fn load_forum_threads_tx(
        tx: &mut Transaction<'_, Sqlite>,
        forum_id: i64,
    ) -> StorageResult<HashMap<i64, ThreadRecord>> {
        let rows: Vec<ThreadRecord> = sqlx::query_as(
            "SELECT thread_id, forum_id, author_id, author_name, title, view_url, sticky, last_bump_date, last_post_id, last_post_date, reply_count, view_count, pos, live_pos, first_seen_at, updated_at FROM threads WHERE forum_id = ?",
        )
        .bind(forum_id)
        .fetch_all(&mut **tx)
        .await?;
        Ok(rows.into_iter().map(|row| (row.thread_id, row)).collect())
    }

    /// Insert a bump event, ignoring duplicates. Returns whether the row was new.
    pub async fn insert_bump_event_tx(
        tx: &mut Transaction<'_, Sqlite>,
        event: &BumpEventInput,
    ) -> StorageResult<bool> {
        let result = sqlx::query(
            "INSERT OR IGNORE INTO bump_events (forum_id, thread_id, user_id, username, bump_ts, detected_at, interval_sec, pos_before, pos_after, live_pos_after, sticky) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(event.forum_id)
        .bind(event.thread_id)
        .bind(event.user_id)
        .bind(&event.username)
        .bind(event.bump_ts)
        .bind(event.detected_at)
        .bind(event.interval_sec)
        .bind(event.pos_before)
        .bind(event.pos_after)
        .bind(event.live_pos_after)
        .bind(i64::from(event.sticky))
        .execute(&mut **tx)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Best (lowest) position among owned auto-bump threads in a forum.
    pub async fn best_owned_position_tx(
        tx: &mut Transaction<'_, Sqlite>,
        forum_id: i64,
    ) -> StorageResult<Option<(i64, i64)>> {
        let row: Option<(i64, i64)> = sqlx::query_as(
            "SELECT pos, live_pos FROM threads \
             WHERE forum_id = ? AND pos IS NOT NULL AND live_pos IS NOT NULL \
               AND thread_id IN (SELECT thread_id FROM bump_threads WHERE enabled = 1) \
             ORDER BY pos ASC LIMIT 1",
        )
        .bind(forum_id)
        .fetch_optional(&mut **tx)
        .await?;
        Ok(row)
    }

    /// Prune expired outbox rows, old bump history, and unreferenced cached threads.
    pub async fn prune_stale_data(&self, now: i64) -> StorageResult<()> {
        let outbox_cutoff = now.saturating_sub(30 * 86_400);
        let events_cutoff = now.saturating_sub(90 * 86_400);
        let threads_cutoff = now.saturating_sub(30 * 86_400);
        let mut tx = self.begin_immediate().await?;
        sqlx::query(
            "DELETE FROM outbox \
             WHERE (delivered_at IS NOT NULL AND delivered_at < ?) \
                OR (failed_at IS NOT NULL AND failed_at < ?)",
        )
        .bind(outbox_cutoff)
        .bind(outbox_cutoff)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM bump_events WHERE bump_ts < ?")
            .bind(events_cutoff)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "DELETE FROM threads \
             WHERE updated_at < ? \
               AND thread_id NOT IN (SELECT thread_id FROM subscriptions) \
               AND thread_id NOT IN (SELECT thread_id FROM bump_threads)",
        )
        .bind(threads_cutoff)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

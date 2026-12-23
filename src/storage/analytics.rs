//! Read-side analytics queries over recorded bump events.

use sqlx::FromRow;

use super::{Database, StorageResult};

/// Aggregated bumper row.
#[derive(Clone, Debug, FromRow)]
pub struct TopBumper {
    /// User identifier.
    pub user_id: i64,
    /// Latest username.
    pub username: String,
    /// Number of detected bumps in the window.
    pub bump_count: i64,
    /// Minimum observed bump interval above one minute.
    pub min_interval_sec: Option<i64>,
    /// Average observed bump interval above one minute.
    pub avg_interval_sec: Option<f64>,
    /// Last bump timestamp.
    pub last_bump_ts: i64,
    /// Best known current position of the user's threads.
    pub best_pos: Option<i64>,
}

/// Recent bump event row.
#[derive(Clone, Debug, FromRow)]
pub struct RecentBump {
    /// Thread identifier.
    pub thread_id: i64,
    /// Thread author user identifier.
    pub user_id: i64,
    /// Thread author username.
    pub username: String,
    /// Bump timestamp.
    pub bump_ts: i64,
    /// Observed interval.
    pub interval_sec: Option<i64>,
    /// Position before the bump.
    pub pos_before: Option<i64>,
    /// Position after the bump.
    pub pos_after: i64,
    /// Live position after the bump.
    pub live_pos_after: i64,
    /// Whether the thread is pinned.
    pub sticky: i64,
    /// Cached thread title.
    pub title: String,
}

impl Database {
    /// Top bumpers in a forum since `since_ts`.
    pub async fn top_bumpers(
        &self,
        forum_id: i64,
        since_ts: i64,
        limit: i64,
    ) -> StorageResult<Vec<TopBumper>> {
        Ok(sqlx::query_as(
            "SELECT \
                b.user_id, \
                (SELECT b2.username FROM bump_events b2 \
                 WHERE b2.forum_id = ? AND b2.user_id = b.user_id AND b2.bump_ts >= ? \
                 ORDER BY b2.bump_ts DESC, b2.id DESC LIMIT 1) AS username, \
                COUNT(*) AS bump_count, \
                MIN(CASE WHEN b.interval_sec > 60 THEN b.interval_sec END) AS min_interval_sec, \
                AVG(CASE WHEN b.interval_sec > 60 THEN b.interval_sec END) AS avg_interval_sec, \
                MAX(b.bump_ts) AS last_bump_ts, \
                MIN(t.pos) AS best_pos \
             FROM bump_events b \
             LEFT JOIN threads t ON t.thread_id = b.thread_id \
             WHERE b.forum_id = ? AND b.bump_ts >= ? \
             GROUP BY b.user_id \
             ORDER BY bump_count DESC, last_bump_ts DESC \
             LIMIT ?",
        )
        .bind(forum_id)
        .bind(since_ts)
        .bind(forum_id)
        .bind(since_ts)
        .bind(limit)
        .fetch_all(self.pool())
        .await?)
    }

    /// Most recent bump events in a forum.
    pub async fn recent_bumps(&self, forum_id: i64, limit: i64) -> StorageResult<Vec<RecentBump>> {
        Ok(sqlx::query_as(
            "SELECT \
                b.thread_id, b.user_id, b.username, b.bump_ts, b.interval_sec, \
                b.pos_before, b.pos_after, b.live_pos_after, b.sticky, \
                COALESCE(t.title, '') AS title \
             FROM bump_events b \
             LEFT JOIN threads t ON t.thread_id = b.thread_id \
             WHERE b.forum_id = ? \
             ORDER BY b.bump_ts DESC, b.id DESC \
             LIMIT ?",
        )
        .bind(forum_id)
        .bind(limit)
        .fetch_all(self.pool())
        .await?)
    }
}

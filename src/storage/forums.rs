//! Tracked forum repository.

use sqlx::FromRow;

use crate::domain::settings::AlertMode;

use super::{Database, StorageError, StorageResult};

/// Tracked forum row.
#[derive(Clone, Debug, FromRow)]
pub struct TrackedForum {
    /// Forum identifier.
    pub forum_id: i64,
    /// Cached forum title.
    pub title: String,
    /// Competitor bump alert mode (`off`, `above`, `all`).
    pub alert_mode: String,
    /// When the forum was added.
    pub added_at: i64,
}

impl TrackedForum {
    /// Decode the alert mode.
    pub fn mode(&self) -> Result<AlertMode, StorageError> {
        AlertMode::parse(&self.alert_mode).map_err(|_| StorageError::InvalidData("alert mode"))
    }
}

impl Database {
    /// List tracked forums ordered by id.
    pub async fn list_forums(&self) -> StorageResult<Vec<TrackedForum>> {
        Ok(sqlx::query_as(
            "SELECT forum_id, title, alert_mode, added_at FROM tracked_forums ORDER BY forum_id",
        )
        .fetch_all(self.pool())
        .await?)
    }

    /// Fetch one tracked forum.
    pub async fn get_forum(&self, forum_id: i64) -> StorageResult<Option<TrackedForum>> {
        Ok(sqlx::query_as(
            "SELECT forum_id, title, alert_mode, added_at FROM tracked_forums WHERE forum_id = ?",
        )
        .bind(forum_id)
        .fetch_optional(self.pool())
        .await?)
    }

    /// Add or refresh a tracked forum title. Returns whether the row was new.
    pub async fn add_forum(&self, forum_id: i64, title: &str, now: i64) -> StorageResult<bool> {
        let existed = self.get_forum(forum_id).await?.is_some();
        sqlx::query(
            "INSERT INTO tracked_forums (forum_id, title, alert_mode, added_at) VALUES (?, ?, 'off', ?) \
             ON CONFLICT(forum_id) DO UPDATE SET title = excluded.title",
        )
        .bind(forum_id)
        .bind(title)
        .bind(now)
        .execute(self.pool())
        .await?;
        Ok(!existed)
    }

    /// Remove a tracked forum.
    pub async fn remove_forum(&self, forum_id: i64) -> StorageResult<bool> {
        let result = sqlx::query("DELETE FROM tracked_forums WHERE forum_id = ?")
            .bind(forum_id)
            .execute(self.pool())
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Update a forum alert mode.
    pub async fn set_forum_alert_mode(
        &self,
        forum_id: i64,
        mode: AlertMode,
    ) -> StorageResult<bool> {
        let result = sqlx::query("UPDATE tracked_forums SET alert_mode = ? WHERE forum_id = ?")
            .bind(mode.as_str())
            .bind(forum_id)
            .execute(self.pool())
            .await?;
        Ok(result.rows_affected() > 0)
    }
}

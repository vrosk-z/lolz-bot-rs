//! Forum private conversation cursor repository.

use sqlx::{FromRow, Sqlite, Transaction};

use super::{Database, StorageResult};

/// Cached conversation cursor row.
#[derive(Clone, Debug, FromRow)]
pub struct PmConversation {
    /// Conversation identifier.
    pub conversation_id: i64,
    /// Cached conversation title.
    pub title: String,
    /// Whether the conversation is a group chat.
    pub is_group: i64,
    /// Highest message id already processed.
    pub last_message_id: i64,
    /// Last observed conversation update timestamp.
    pub last_update_date: i64,
    /// Last write timestamp.
    pub updated_at: i64,
}

/// Cursor update written by the PM poller.
#[derive(Clone, Debug)]
pub struct PmConversationUpdate {
    /// Conversation identifier.
    pub conversation_id: i64,
    /// Conversation title.
    pub title: String,
    /// Whether the conversation is a group chat.
    pub is_group: bool,
    /// Highest message id processed so far.
    pub last_message_id: i64,
    /// Last observed conversation update timestamp.
    pub last_update_date: i64,
}

impl Database {
    /// Fetch a conversation cursor.
    pub async fn get_pm_conversation(
        &self,
        conversation_id: i64,
    ) -> StorageResult<Option<PmConversation>> {
        Ok(sqlx::query_as(
            "SELECT conversation_id, title, is_group, last_message_id, last_update_date, updated_at FROM pm_conversations WHERE conversation_id = ?",
        )
        .bind(conversation_id)
        .fetch_optional(self.pool())
        .await?)
    }

    /// Insert or update a conversation cursor inside a transaction.
    pub async fn upsert_pm_conversation_tx(
        tx: &mut Transaction<'_, Sqlite>,
        update: &PmConversationUpdate,
        now: i64,
    ) -> StorageResult<()> {
        sqlx::query(
            "INSERT INTO pm_conversations (conversation_id, title, is_group, last_message_id, last_update_date, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT(conversation_id) DO UPDATE SET \
               title = excluded.title, \
               is_group = excluded.is_group, \
               last_message_id = MAX(pm_conversations.last_message_id, excluded.last_message_id), \
               last_update_date = MAX(pm_conversations.last_update_date, excluded.last_update_date), \
               updated_at = excluded.updated_at",
        )
        .bind(update.conversation_id)
        .bind(&update.title)
        .bind(i64::from(update.is_group))
        .bind(update.last_message_id)
        .bind(update.last_update_date)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

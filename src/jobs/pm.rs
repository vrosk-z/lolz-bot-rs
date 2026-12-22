//! Private message poller: discovers new conversations and unread forum PMs.

use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::context::AppContext;
use crate::domain::event::{EventPayload, PrivateMessagePreview};
use crate::domain::text::clean_multiline;
use crate::lolz::models::ConversationMessageDto;
use crate::lolz::LolzError;
use crate::storage::pm::PmConversationUpdate;
use crate::storage::state::{STATE_LAST_PM_AT, STATE_LAST_PM_ERROR, STATE_PM_BASELINED};
use crate::storage::{now_epoch, Database, StorageError};

const CONVERSATION_PAGE_LIMIT: u32 = 50;
const MESSAGE_PAGE_LIMIT: u32 = 20;
const MAX_MESSAGE_PAGES: u32 = 5;
const MAX_NOTIFIED_MESSAGES: usize = 10;
const MESSAGE_TEXT_LIMIT: usize = 1500;
const REQUEST_SPACING: Duration = Duration::from_millis(250);
const MAX_RATE_LIMIT_WAIT_SEC: u64 = 3600;

/// Next-poll hint returned by one PM polling cycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PmPollReport {
    /// Server-requested minimum wait, when rate limited.
    pub retry_after_sec: Option<u64>,
}

/// Run the PM polling loop until cancelled.
pub async fn run_pm(ctx: Arc<AppContext>, cancel: CancellationToken) {
    loop {
        let retry_after = match poll_pm_once(&ctx).await {
            Ok(report) => report.retry_after_sec,
            Err(error) => {
                tracing::warn!(%error, "pm poll cycle failed");
                None
            }
        };
        let interval = ctx
            .db
            .runtime_settings()
            .await
            .map(|settings| settings.pm_poll_interval_sec)
            .unwrap_or(crate::domain::settings::DEFAULT_PM_POLL_INTERVAL);
        let mut wait = u64::try_from(interval).unwrap_or(60).clamp(30, 3600);
        if let Some(retry) = retry_after {
            wait = wait.max(retry.min(MAX_RATE_LIMIT_WAIT_SEC));
        }
        if !super::cancellable_sleep(&cancel, wait).await {
            return;
        }
    }
}

fn rate_limit_wait(error: &LolzError) -> Option<u64> {
    match error {
        LolzError::RateLimited { retry_after_sec } => {
            let seconds = retry_after_sec
                .unwrap_or(1)
                .clamp(1, i64::try_from(MAX_RATE_LIMIT_WAIT_SEC).unwrap_or(3600));
            u64::try_from(seconds).ok()
        }
        _ => None,
    }
}

fn author_name(username: &str, user_id: i64) -> String {
    let trimmed = username.trim();
    if trimmed.is_empty() {
        format!("uid:{user_id}")
    } else {
        trimmed.to_owned()
    }
}

async fn fetch_messages(
    ctx: &AppContext,
    conversation_id: i64,
    cursor: i64,
) -> Result<Vec<ConversationMessageDto>, LolzError> {
    let mut collected: Vec<ConversationMessageDto> = Vec::new();
    let page_size = usize::try_from(MESSAGE_PAGE_LIMIT).unwrap_or(20);
    for page in 1..=MAX_MESSAGE_PAGES {
        let batch = ctx
            .lolz
            .get_conversation_messages(conversation_id, page, MESSAGE_PAGE_LIMIT, "natural_reverse")
            .await?;
        if batch.is_empty() {
            break;
        }
        let full_page = batch.len() >= page_size;
        let reached_cursor = batch.iter().any(|message| message.message_id <= cursor);
        collected.extend(batch);
        if reached_cursor || !full_page {
            break;
        }
        tokio::time::sleep(REQUEST_SPACING).await;
    }
    collected.sort_by_key(|message| message.message_id);
    collected.dedup_by_key(|message| message.message_id);
    Ok(collected)
}

/// Poll conversations once and queue notifications for new unread messages.
///
/// The first successful cycle stores cursors for existing conversations without
/// notifying about old messages. Later cycles notify about unread messages whose
/// ids are above the stored cursor.
pub async fn poll_pm_once(ctx: &AppContext) -> Result<PmPollReport, StorageError> {
    let now = now_epoch();
    let settings = ctx.db.runtime_settings().await?;
    if !settings.pm_alerts {
        return Ok(PmPollReport::default());
    }
    let conversations = match ctx
        .lolz
        .list_conversations(1, CONVERSATION_PAGE_LIMIT)
        .await
    {
        Ok(conversations) => conversations,
        Err(error) => {
            let message = format!("conversations: {error}");
            tracing::warn!(%message, "pm conversation list failed");
            ctx.db.set_state(STATE_LAST_PM_ERROR, &message, now).await?;
            return Ok(PmPollReport {
                retry_after_sec: rate_limit_wait(&error),
            });
        }
    };

    let baselined = ctx.db.get_state(STATE_PM_BASELINED).await?.as_deref() == Some("1");
    let mut updates: Vec<PmConversationUpdate> = Vec::new();
    let mut payloads: Vec<EventPayload> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut retry_after_sec: Option<u64> = None;
    let mut fetched_any = false;

    for conversation in &conversations {
        if conversation.conversation_id <= 0 || conversation.conversation_is_deleted {
            continue;
        }
        let existing = ctx
            .db
            .get_pm_conversation(conversation.conversation_id)
            .await?;
        let needs_fetch = match &existing {
            None => true,
            Some(row) => conversation.conversation_update_date > row.last_update_date,
        };
        if !needs_fetch {
            continue;
        }
        if fetched_any {
            tokio::time::sleep(REQUEST_SPACING).await;
        }
        fetched_any = true;
        let cursor = existing.as_ref().map_or(0, |row| row.last_message_id);
        let fetched = match fetch_messages(ctx, conversation.conversation_id, cursor).await {
            Ok(fetched) => fetched,
            Err(error) => {
                let message = format!("conversation {}: {error}", conversation.conversation_id);
                tracing::warn!(%message, "pm messages fetch failed");
                errors.push(message);
                if let Some(wait) = rate_limit_wait(&error) {
                    retry_after_sec = Some(wait);
                    break;
                }
                continue;
            }
        };
        let max_message_id = fetched
            .iter()
            .map(|message| message.message_id)
            .max()
            .unwrap_or(cursor)
            .max(cursor);
        let last_update_date = conversation
            .conversation_update_date
            .max(existing.as_ref().map_or(0, |row| row.last_update_date));
        let title = conversation.display_title();
        if baselined {
            let mut fresh: Vec<&ConversationMessageDto> = fetched
                .iter()
                .filter(|message| message.message_id > cursor)
                .filter(|message| message.message_is_unread != 0 && !message.message_is_system)
                .collect();
            if fresh.len() > MAX_NOTIFIED_MESSAGES {
                fresh = fresh.split_off(fresh.len() - MAX_NOTIFIED_MESSAGES);
            }
            if !fresh.is_empty() {
                let messages = fresh
                    .into_iter()
                    .map(|message| PrivateMessagePreview {
                        message_id: message.message_id,
                        user_id: message.creator_user_id,
                        username: author_name(&message.creator_username, message.creator_user_id),
                        created_at: message.message_create_date,
                        text: clean_multiline(message.plain_text(), MESSAGE_TEXT_LIMIT),
                    })
                    .collect();
                payloads.push(EventPayload::NewPrivateMessages {
                    conversation_id: conversation.conversation_id,
                    title: title.clone(),
                    view_url: conversation.public_url(),
                    is_group: conversation.is_group_chat(),
                    messages,
                });
            }
        }
        updates.push(PmConversationUpdate {
            conversation_id: conversation.conversation_id,
            title,
            is_group: conversation.is_group_chat(),
            last_message_id: max_message_id,
            last_update_date,
        });
    }

    let last_error = if errors.is_empty() {
        None
    } else {
        Some(errors.join("; "))
    };
    let complete_baseline = baselined || last_error.is_none();
    let mut tx = ctx.db.begin_immediate().await?;
    for update in &updates {
        Database::upsert_pm_conversation_tx(&mut tx, update, now).await?;
    }
    for payload in &payloads {
        Database::enqueue_event_tx(&mut tx, payload, now).await?;
    }
    if !baselined && complete_baseline {
        Database::set_state_tx(&mut tx, STATE_PM_BASELINED, "1", now).await?;
    }
    tx.commit().await.map_err(StorageError::from)?;

    ctx.db.set_state_i64(STATE_LAST_PM_AT, now, now).await?;
    match last_error {
        Some(error) => {
            ctx.db.set_state(STATE_LAST_PM_ERROR, &error, now).await?;
        }
        None => {
            ctx.db.clear_state(STATE_LAST_PM_ERROR, now).await?;
        }
    }
    Ok(PmPollReport { retry_after_sec })
}

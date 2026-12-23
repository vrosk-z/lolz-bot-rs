//! Subscription poller: watched thread replies and bumps.

use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::context::AppContext;
use crate::domain::event::{EventPayload, ReplyPreview};
use crate::domain::text::clean_multiline;
use crate::domain::thread::ThreadInfo;
use crate::lolz::LolzError;
use crate::storage::state::{STATE_LAST_POLL_AT, STATE_LAST_POLL_ERROR};
use crate::storage::subscriptions::Subscription;
use crate::storage::{now_epoch, Database, StorageError};

const POSTS_LIMIT: u32 = 20;
const MAX_POST_PAGES: u32 = 10;
const MAX_DIGEST_POSTS: usize = 10;
const REQUEST_SPACING: Duration = Duration::from_millis(250);
const MAX_RATE_LIMIT_WAIT_SEC: i64 = 3600;

/// Failure of one subscription poll.
#[derive(Debug, thiserror::Error)]
enum PollError {
    #[error("thread fetch failed: {0}")]
    ThreadFetch(LolzError),
    #[error("posts fetch failed: {0}")]
    PostsFetch(LolzError),
    #[error("reply backlog exceeds the per-poll fetch limit")]
    ReplyBacklog,
    #[error(transparent)]
    Storage(#[from] StorageError),
}

impl PollError {
    fn rate_limit_wait(&self) -> Option<i64> {
        match self {
            Self::ThreadFetch(LolzError::RateLimited { retry_after_sec })
            | Self::PostsFetch(LolzError::RateLimited { retry_after_sec }) => Some(
                retry_after_sec
                    .unwrap_or(1)
                    .clamp(1, MAX_RATE_LIMIT_WAIT_SEC),
            ),
            _ => None,
        }
    }
}

/// Run the subscription poller until cancelled.
pub async fn run_poller(ctx: Arc<AppContext>, cancel: CancellationToken) {
    loop {
        if let Err(error) = poll_once(&ctx).await {
            tracing::warn!(%error, "poller cycle failed");
        }
        if !super::cancellable_sleep(&cancel, 15).await {
            return;
        }
    }
}

/// Poll all subscriptions whose interval elapsed.
pub async fn poll_once(ctx: &AppContext) -> Result<(), StorageError> {
    let now = now_epoch();
    let settings = ctx.db.runtime_settings().await?;
    let due = ctx
        .db
        .due_subscriptions(now, settings.sub_poll_interval_sec)
        .await?;
    if due.is_empty() {
        return Ok(());
    }

    let total = due.len();
    let mut succeeded = 0usize;
    let mut last_error: Option<String> = None;
    for (index, subscription) in due.iter().enumerate() {
        match poll_subscription(ctx, subscription, now).await {
            Ok(()) => {
                succeeded = succeeded.saturating_add(1);
            }
            Err(error) => {
                let message = format!("thread {}: {error}", subscription.thread_id);
                tracing::warn!(%message, "subscription poll failed");
                last_error = Some(message);
                if let Some(wait) = error.rate_limit_wait() {
                    let resume_at = now.saturating_add(wait);
                    for pending in due.iter().skip(index) {
                        ctx.db
                            .mark_subscription_polled(pending.thread_id, resume_at)
                            .await?;
                    }
                    break;
                }
            }
        }
        if index.saturating_add(1) < total {
            tokio::time::sleep(REQUEST_SPACING).await;
        }
    }

    if succeeded > 0 {
        ctx.db.set_state_i64(STATE_LAST_POLL_AT, now, now).await?;
    }
    match last_error {
        Some(error) => {
            ctx.db.set_state(STATE_LAST_POLL_ERROR, &error, now).await?;
        }
        None => {
            ctx.db.clear_state(STATE_LAST_POLL_ERROR).await?;
        }
    }
    Ok(())
}

async fn poll_subscription(
    ctx: &AppContext,
    subscription: &Subscription,
    now: i64,
) -> Result<(), PollError> {
    let dto = match ctx.lolz.get_thread(subscription.thread_id).await {
        Ok(thread) => thread,
        Err(error) => {
            ctx.db
                .mark_subscription_polled(subscription.thread_id, now)
                .await?;
            return Err(PollError::ThreadFetch(error));
        }
    };
    let info = ThreadInfo::from(&dto);

    let events = subscription.events();
    let mut cursor_post_id = subscription.cursor_post_id;
    let mut cursor_bump_ts = subscription.cursor_bump_ts;
    let mut pending: Vec<EventPayload> = Vec::new();

    if events.bumps && info.last_bump_date > subscription.cursor_bump_ts {
        pending.push(EventPayload::ThreadBumped {
            thread_id: info.thread_id,
            title: info.title.clone(),
            view_url: info.view_url.clone(),
            forum_id: info.forum_id,
            user_id: info.author_id,
            username: info.author_name.clone(),
            bump_ts: info.last_bump_date,
        });
        cursor_bump_ts = info.last_bump_date;
    }

    if events.replies && (info.last_post_id > subscription.cursor_post_id || info.last_post_id == 0)
    {
        let mut posts = Vec::new();
        let mut reached_boundary = false;
        for page in 1..=MAX_POST_PAGES {
            let batch = match if page == 1 {
                ctx.lolz
                    .get_posts(subscription.thread_id, POSTS_LIMIT)
                    .await
            } else {
                ctx.lolz
                    .get_posts_page(subscription.thread_id, page, POSTS_LIMIT)
                    .await
            } {
                Ok(posts) => posts,
                Err(error) => {
                    ctx.db
                        .mark_subscription_polled(subscription.thread_id, now)
                        .await?;
                    return Err(PollError::PostsFetch(error));
                }
            };
            let count = batch.len();
            let oldest = batch.iter().map(|post| post.post_id).min().unwrap_or(0);
            posts.extend(batch);
            if count < POSTS_LIMIT as usize || oldest <= subscription.cursor_post_id {
                reached_boundary = true;
                break;
            }
        }
        if !reached_boundary {
            ctx.db
                .mark_subscription_polled(subscription.thread_id, now)
                .await?;
            return Err(PollError::ReplyBacklog);
        }
        let mut fresh: Vec<ReplyPreview> = posts
            .iter()
            .filter(|post| post.post_id > subscription.cursor_post_id && !post.is_first_post)
            .map(|post| ReplyPreview {
                post_id: post.post_id,
                user_id: post.user_id,
                username: post.username.clone(),
                post_date: post.post_date,
                text: clean_multiline(post.plain_text(), 1500),
            })
            .collect();
        fresh.sort_by_key(|post| post.post_id);
        fresh.dedup_by_key(|post| post.post_id);
        for chunk in fresh.chunks(MAX_DIGEST_POSTS) {
            pending.push(EventPayload::NewReplies {
                thread_id: info.thread_id,
                title: info.title.clone(),
                view_url: info.view_url.clone(),
                posts: chunk.to_vec(),
            });
        }
        let max_fetched = posts
            .iter()
            .map(|post| post.post_id)
            .filter(|post_id| *post_id > cursor_post_id)
            .max()
            .unwrap_or(cursor_post_id);
        cursor_post_id = max_fetched;
    }

    let mut tx = ctx.db.begin_immediate().await?;
    if Database::get_subscription_tx(&mut tx, subscription.thread_id)
        .await?
        .is_none()
    {
        tx.rollback().await.map_err(StorageError::from)?;
        return Ok(());
    }
    let updated = Database::update_subscription_cursors_guarded_tx(
        &mut tx,
        subscription,
        cursor_post_id,
        cursor_bump_ts,
        now,
    )
    .await?;
    if !updated {
        tx.rollback().await.map_err(StorageError::from)?;
        return Ok(());
    }
    Database::upsert_thread_meta_tx(&mut tx, &info, now).await?;
    for payload in &pending {
        Database::enqueue_event_tx(&mut tx, payload, now).await?;
    }
    tx.commit().await.map_err(StorageError::from)?;
    Ok(())
}

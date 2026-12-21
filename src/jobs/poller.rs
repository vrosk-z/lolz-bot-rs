//! Subscription poller: watched thread replies and bumps.

use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::context::AppContext;
use crate::domain::event::{EventPayload, ReplyPreview};
use crate::domain::text::snippet;
use crate::domain::thread::ThreadInfo;
use crate::storage::state::{STATE_LAST_POLL_AT, STATE_LAST_POLL_ERROR};
use crate::storage::subscriptions::Subscription;
use crate::storage::{now_epoch, StorageError};

const POSTS_LIMIT: u32 = 20;
const MAX_DIGEST_POSTS: usize = 10;
const REQUEST_SPACING: Duration = Duration::from_millis(250);

/// Failure of one subscription poll.
#[derive(Debug, thiserror::Error)]
enum PollError {
    #[error("thread fetch failed: {0}")]
    ThreadFetch(crate::lolz::LolzError),
    #[error("posts fetch failed: {0}")]
    PostsFetch(crate::lolz::LolzError),
    #[error(transparent)]
    Storage(#[from] StorageError),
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
    let mut last_error: Option<String> = None;
    for (index, subscription) in due.iter().enumerate() {
        match poll_subscription(ctx, subscription, now).await {
            Ok(()) => {}
            Err(error) => {
                let message = format!("thread {}: {error}", subscription.thread_id);
                tracing::warn!(%message, "subscription poll failed");
                last_error = Some(message);
            }
        }
        if index.saturating_add(1) < total {
            tokio::time::sleep(REQUEST_SPACING).await;
        }
    }

    ctx.db.set_state_i64(STATE_LAST_POLL_AT, now, now).await?;
    match last_error {
        Some(error) => {
            ctx.db.set_state(STATE_LAST_POLL_ERROR, &error, now).await?;
        }
        None => {
            ctx.db.clear_state(STATE_LAST_POLL_ERROR, now).await?;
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
    ctx.db.upsert_thread_meta(&info, now).await?;

    let events = subscription.events();
    let mut cursor_post_id = subscription.cursor_post_id;
    let mut cursor_bump_ts = subscription.cursor_bump_ts;

    if events.bumps && info.last_bump_date > subscription.cursor_bump_ts {
        let payload = EventPayload::ThreadBumped {
            thread_id: info.thread_id,
            title: info.title.clone(),
            view_url: info.view_url.clone(),
            forum_id: info.forum_id,
            user_id: info.author_id,
            username: info.author_name.clone(),
            bump_ts: info.last_bump_date,
        };
        ctx.db.enqueue_event(&payload, now).await?;
        cursor_bump_ts = info.last_bump_date;
    }

    if events.replies && (info.last_post_id > subscription.cursor_post_id || info.last_post_id == 0)
    {
        let posts = match ctx
            .lolz
            .get_posts(subscription.thread_id, POSTS_LIMIT)
            .await
        {
            Ok(posts) => posts,
            Err(error) => {
                ctx.db
                    .mark_subscription_polled(subscription.thread_id, now)
                    .await?;
                return Err(PollError::PostsFetch(error));
            }
        };
        let baseline = subscription.cursor_post_id == 0;
        let mut fresh: Vec<ReplyPreview> = posts
            .iter()
            .filter(|post| post.post_id > subscription.cursor_post_id && !post.is_first_post)
            .map(|post| ReplyPreview {
                post_id: post.post_id,
                user_id: post.user_id,
                username: post.username.clone(),
                post_date: post.post_date,
                text: snippet(post.plain_text(), 600),
            })
            .collect();
        fresh.sort_by_key(|post| post.post_id);
        let max_fetched = fresh
            .iter()
            .map(|post| post.post_id)
            .chain(std::iter::once(info.last_post_id))
            .max()
            .unwrap_or(0);
        if baseline {
            cursor_post_id = max_fetched;
        } else {
            if fresh.len() > MAX_DIGEST_POSTS {
                fresh = fresh.split_off(fresh.len() - MAX_DIGEST_POSTS);
            }
            if !fresh.is_empty() {
                let payload = EventPayload::NewReplies {
                    thread_id: info.thread_id,
                    title: info.title.clone(),
                    view_url: info.view_url.clone(),
                    posts: fresh,
                };
                ctx.db.enqueue_event(&payload, now).await?;
            }
            cursor_post_id = max_fetched;
        }
    }

    ctx.db
        .update_subscription_cursors(subscription.thread_id, cursor_post_id, cursor_bump_ts, now)
        .await?;
    Ok(())
}

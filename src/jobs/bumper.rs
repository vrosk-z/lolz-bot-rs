//! Auto-bumper and manual bump execution.

use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::context::AppContext;
use crate::domain::bump::{bump_error_backoff, is_bump_due};
use crate::domain::event::EventPayload;
use crate::domain::thread::ThreadInfo;
use crate::lolz::LolzError;
use crate::storage::bump_threads::BumpThread;
use crate::storage::state::STATE_LAST_BUMP_ERROR;
use crate::storage::{now_epoch, Database, StorageError};

const REQUEST_SPACING: Duration = Duration::from_millis(250);
const PAGE_LIMIT: u32 = 20;
const MAX_LISTING_PAGES: u32 = 5;
const UNKNOWN_STATE_BACKOFF_SEC: i64 = 300;

#[derive(Clone, Copy)]
struct ListingPosition {
    pos: i64,
    live_pos: i64,
    bump_ts: i64,
}

/// Locate a thread in its forum listing to learn its position after a bump.
async fn listing_position(
    ctx: &AppContext,
    forum_id: i64,
    thread_id: i64,
) -> Option<ListingPosition> {
    let mut offset: i64 = 0;
    let mut live_counter: i64 = 0;
    for page in 1..=MAX_LISTING_PAGES {
        if page > 1 {
            tokio::time::sleep(REQUEST_SPACING).await;
        }
        let threads = match ctx.lolz.list_threads(forum_id, page, PAGE_LIMIT).await {
            Ok(threads) => threads,
            Err(error) => {
                tracing::warn!(
                    thread_id,
                    forum_id,
                    page,
                    %error,
                    "post-bump listing fetch failed; position unknown"
                );
                return None;
            }
        };
        if threads.is_empty() {
            break;
        }
        for thread in &threads {
            offset = offset.saturating_add(1);
            let live_pos = if thread.sticky {
                0
            } else {
                live_counter = live_counter.saturating_add(1);
                live_counter
            };
            if thread.thread_id == thread_id {
                return Some(ListingPosition {
                    pos: offset,
                    live_pos,
                    bump_ts: thread.last_bump_date,
                });
            }
        }
    }
    tracing::warn!(
        thread_id,
        forum_id,
        "bumped thread not found in forum listing; position unknown"
    );
    None
}

enum BumpCheck {
    Continue,
    RateLimited(u64),
}

/// Manual bump failure.
#[derive(Debug, thiserror::Error)]
pub enum ManualBumpError {
    /// Lolzteam API failure.
    #[error(transparent)]
    Lolz(#[from] LolzError),
    /// Storage failure.
    #[error(transparent)]
    Storage(#[from] StorageError),
}

/// Manual bump outcome.
#[derive(Debug)]
pub enum ManualBumpOutcome {
    /// The thread was bumped; the payload is ready for rendering.
    Bumped {
        /// Notification payload describing the bump.
        payload: EventPayload,
    },
    /// The thread cannot be bumped yet.
    NotDue {
        /// Thread state explaining the cooldown.
        info: ThreadInfo,
    },
}

/// Run the auto-bumper loop until cancelled.
pub async fn run_bumper(ctx: Arc<AppContext>, cancel: CancellationToken) {
    loop {
        let wait = bump_once(&ctx).await;
        if !super::cancellable_sleep(&cancel, wait).await {
            return;
        }
    }
}

/// Check all auto-bump threads once and return the next loop delay in seconds.
pub async fn bump_once(ctx: &AppContext) -> u64 {
    let now = now_epoch();
    let settings = match ctx.db.runtime_settings().await {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(%error, "bumper failed to load settings");
            return 60;
        }
    };
    let threads = match ctx.db.list_bump_threads().await {
        Ok(threads) => threads,
        Err(error) => {
            tracing::warn!(%error, "bumper failed to load threads");
            return 60;
        }
    };
    let mut rate_limit_wait: Option<u64> = None;
    for thread in threads.into_iter().filter(|row| row.enabled != 0) {
        if thread
            .next_available_at
            .is_some_and(|available_at| available_at > now)
        {
            continue;
        }
        let step = {
            let _guard = ctx.bump_locks.lock(thread.thread_id).await;
            match check_and_bump(ctx, &thread, now).await {
                Ok(step) => step,
                Err(error) => {
                    tracing::warn!(thread_id = thread.thread_id, %error, "bump check failed");
                    BumpCheck::Continue
                }
            }
        };
        if let BumpCheck::RateLimited(wait_secs) = step {
            rate_limit_wait = Some(wait_secs);
            break;
        }
        tokio::time::sleep(REQUEST_SPACING).await;
    }
    sync_bump_error_state(ctx, now).await;
    let configured = u64::try_from(settings.bump_poll_interval_sec)
        .unwrap_or(60)
        .clamp(30, 3600);
    rate_limit_wait.map_or(configured, |wait| wait.max(configured).clamp(1, 3600))
}

async fn sync_bump_error_state(ctx: &AppContext, now: i64) {
    let rows = match ctx.db.list_bump_threads().await {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "failed to reload bump threads for status");
            return;
        }
    };
    let active_error = rows.iter().filter(|row| row.enabled != 0).find_map(|row| {
        row.last_error
            .as_deref()
            .map(str::trim)
            .filter(|error| !error.is_empty())
    });
    let result = match active_error {
        Some(error) => ctx.db.set_state(STATE_LAST_BUMP_ERROR, error, now).await,
        None => ctx.db.clear_state(STATE_LAST_BUMP_ERROR).await,
    };
    if let Err(error) = result {
        tracing::warn!(%error, "failed to update bumper error state");
    }
}

async fn check_and_bump(
    ctx: &AppContext,
    thread: &BumpThread,
    now: i64,
) -> Result<BumpCheck, StorageError> {
    let dto = match ctx.lolz.get_thread(thread.thread_id).await {
        Ok(dto) => dto,
        Err(error) => {
            let message = error.to_string();
            let retry_after = match error {
                LolzError::RateLimited { retry_after_sec } => retry_after_sec,
                _ => None,
            };
            let attempts = u32::try_from(thread.error_attempts.max(0)).unwrap_or(0);
            let backoff = bump_error_backoff(now, attempts, retry_after);
            ctx.db
                .update_bump_check(thread.thread_id, Some(backoff), now, Some(&message))
                .await?;
            ctx.db
                .set_state(STATE_LAST_BUMP_ERROR, &message, now)
                .await?;
            if matches!(error, LolzError::RateLimited { .. }) {
                let wait_secs = u64::try_from(backoff.saturating_sub(now)).unwrap_or(60);
                return Ok(BumpCheck::RateLimited(wait_secs));
            }
            return Ok(BumpCheck::Continue);
        }
    };
    let info = ThreadInfo::from(&dto);
    ctx.db.upsert_thread_meta(&info, now).await?;

    if !is_bump_due(info.bump_can, info.bump_next_available, now) {
        // A future cooldown is a normal state; only an unexplained refusal is an error.
        let error = if info.bump_can || info.bump_next_available.is_some() {
            None
        } else {
            info.bump_error.as_deref()
        };
        let next_check = info.bump_next_available.unwrap_or_else(|| {
            let attempts = u32::try_from(thread.error_attempts.max(0)).unwrap_or(0);
            bump_error_backoff(now, attempts, None)
                .max(now.saturating_add(UNKNOWN_STATE_BACKOFF_SEC))
        });
        ctx.db
            .update_bump_check(thread.thread_id, Some(next_check), now, error)
            .await?;
        return Ok(BumpCheck::Continue);
    }

    let still_enabled = ctx
        .db
        .get_bump_thread(thread.thread_id)
        .await?
        .is_some_and(|row| row.enabled != 0);
    if !still_enabled {
        return Ok(BumpCheck::Continue);
    }

    match ctx.lolz.bump_thread(thread.thread_id).await {
        Ok(_) => {
            execute_bump_success(ctx, thread.thread_id, info, now, true).await?;
            ctx.db.clear_state(STATE_LAST_BUMP_ERROR).await?;
            tracing::info!(thread_id = thread.thread_id, "auto-bumped thread");
            Ok(BumpCheck::Continue)
        }
        Err(error) => {
            let message = error.to_string();
            tracing::warn!(thread_id = thread.thread_id, %error, "auto-bump failed");
            ctx.db
                .set_state(STATE_LAST_BUMP_ERROR, &message, now)
                .await?;
            let retry_after = match &error {
                LolzError::RateLimited { retry_after_sec } => *retry_after_sec,
                _ => None,
            };
            let attempts = u32::try_from(thread.error_attempts.max(0)).unwrap_or(0);
            let backoff = bump_error_backoff(now, attempts, retry_after);
            let rate_limited = matches!(error, LolzError::RateLimited { .. });
            if matches!(
                error,
                LolzError::BadRequest { .. } | LolzError::Forbidden { .. }
            ) {
                if let Ok(fresh) = ctx.lolz.get_thread(thread.thread_id).await {
                    let fresh_info = ThreadInfo::from(&fresh);
                    let _ = ctx.db.upsert_thread_meta(&fresh_info, now).await;
                    let next = fresh_info
                        .bump_next_available
                        .filter(|available_at| *available_at > now)
                        .unwrap_or(backoff);
                    ctx.db
                        .update_bump_check(thread.thread_id, Some(next), now, Some(&message))
                        .await?;
                    return Ok(BumpCheck::Continue);
                }
            }
            ctx.db
                .update_bump_check(thread.thread_id, Some(backoff), now, Some(&message))
                .await?;
            if rate_limited {
                let wait_secs = u64::try_from(backoff.saturating_sub(now)).unwrap_or(60);
                Ok(BumpCheck::RateLimited(wait_secs))
            } else {
                Ok(BumpCheck::Continue)
            }
        }
    }
}

async fn execute_bump_success(
    ctx: &AppContext,
    thread_id: i64,
    previous: ThreadInfo,
    now: i64,
    enqueue: bool,
) -> Result<EventPayload, StorageError> {
    let fresh = match ctx.lolz.get_thread(thread_id).await {
        Ok(dto) => Some(ThreadInfo::from(&dto)),
        Err(error) => {
            tracing::warn!(thread_id, %error, "post-bump refresh failed; using local state");
            None
        }
    };
    let listing_forum = fresh
        .as_ref()
        .map_or(previous.forum_id, |info| info.forum_id);
    let position = if listing_forum > 0 {
        listing_position(ctx, listing_forum, thread_id).await
    } else {
        None
    };
    let (bump_ts, next_available_at, info) = match &fresh {
        Some(info) => (
            info.last_bump_date.max(now),
            info.bump_next_available,
            info.clone(),
        ),
        None => {
            let listing_ts = position
                .map(|found| found.bump_ts)
                .filter(|value| *value > 0)
                .unwrap_or(now);
            (listing_ts, None, previous)
        }
    };
    let cached = ctx.db.get_thread(thread_id).await?;
    let pos_before = cached.and_then(|row| row.pos);
    let payload = EventPayload::OwnBump {
        thread_id,
        title: info.title.clone(),
        view_url: info.view_url.clone(),
        forum_id: info.forum_id,
        bump_ts,
        pos: position.map(|found| found.pos),
        pos_before,
        next_available_at,
    };
    let mut tx = ctx.db.begin_immediate().await?;
    match (&fresh, position) {
        (Some(fresh), Some(found)) => {
            Database::upsert_thread_position_tx(&mut tx, fresh, found.pos, found.live_pos, now)
                .await?;
        }
        (Some(fresh), None) => {
            Database::upsert_thread_meta_tx(&mut tx, fresh, now).await?;
            Database::clear_thread_position_tx(&mut tx, thread_id).await?;
        }
        (None, Some(found)) => {
            Database::upsert_thread_position_tx(&mut tx, &info, found.pos, found.live_pos, now)
                .await?;
        }
        (None, None) => {
            Database::clear_thread_position_tx(&mut tx, thread_id).await?;
        }
    }
    Database::record_bump_success_tx(&mut tx, thread_id, bump_ts, next_available_at, now).await?;
    if enqueue {
        Database::enqueue_event_tx(&mut tx, &payload, now).await?;
    }
    tx.commit().await?;
    Ok(payload)
}

/// Execute a user-confirmed manual bump.
///
/// The outbox event uses the same dedup key as a tracker-detected bump, so the
/// owner receives exactly one notification for the bump.
pub async fn manual_bump(
    ctx: &AppContext,
    thread_id: i64,
) -> Result<ManualBumpOutcome, ManualBumpError> {
    let _guard = ctx.bump_locks.lock(thread_id).await;
    let now = now_epoch();
    let dto = ctx.lolz.get_thread(thread_id).await?;
    let info = ThreadInfo::from(&dto);
    ctx.db.upsert_thread_meta(&info, now).await?;

    if !is_bump_due(info.bump_can, info.bump_next_available, now) {
        return Ok(ManualBumpOutcome::NotDue { info });
    }

    match ctx.lolz.bump_thread(thread_id).await {
        Ok(_) => {
            let payload = execute_bump_success(ctx, thread_id, info, now, false).await?;
            ctx.db.clear_state(STATE_LAST_BUMP_ERROR).await?;
            Ok(ManualBumpOutcome::Bumped { payload })
        }
        Err(error) => {
            let message = error.to_string();
            let existing = ctx.db.get_bump_thread(thread_id).await?;
            let next_available = match &error {
                LolzError::RateLimited { retry_after_sec } => {
                    let attempts = existing
                        .as_ref()
                        .and_then(|row| u32::try_from(row.error_attempts.max(0)).ok())
                        .unwrap_or(0);
                    Some(bump_error_backoff(now, attempts, *retry_after_sec))
                }
                _ => existing
                    .and_then(|row| row.next_available_at)
                    .or(info.bump_next_available),
            };
            ctx.db
                .update_bump_check(thread_id, next_available, now, Some(&message))
                .await?;
            ctx.db
                .set_state(STATE_LAST_BUMP_ERROR, &message, now)
                .await?;
            Err(ManualBumpError::Lolz(error))
        }
    }
}

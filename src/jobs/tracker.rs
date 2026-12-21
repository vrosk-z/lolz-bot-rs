//! Forum listing tracker: detects competitor bumps and records positions.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::context::AppContext;
use crate::domain::event::EventPayload;
use crate::domain::settings::AlertMode;
use crate::domain::thread::ThreadInfo;
use crate::storage::forums::TrackedForum;
use crate::storage::state::{STATE_LAST_TRACK_AT, STATE_LAST_TRACK_ERROR};
use crate::storage::subscriptions::Subscription;
use crate::storage::threads::BumpEventInput;
use crate::storage::{now_epoch, Database, StorageError};

const PAGE_LIMIT: u32 = 20;
const REQUEST_SPACING: Duration = Duration::from_millis(250);

/// Run the tracker loop until cancelled.
pub async fn run_tracker(ctx: Arc<AppContext>, cancel: CancellationToken) {
    loop {
        if let Err(error) = track_once(&ctx).await {
            tracing::warn!(%error, "tracker cycle failed");
        }
        let interval = ctx
            .db
            .runtime_settings()
            .await
            .map(|settings| settings.track_interval_sec)
            .unwrap_or(crate::domain::settings::DEFAULT_TRACK_INTERVAL);
        let interval = u64::try_from(interval).unwrap_or(300).max(60);
        if !super::cancellable_sleep(&cancel, interval).await {
            return;
        }
    }
}

/// Run one tracker cycle over all tracked forums.
pub async fn track_once(ctx: &AppContext) -> Result<(), StorageError> {
    let now = now_epoch();
    let settings = ctx.db.runtime_settings().await?;
    let forums = ctx.db.list_forums().await?;
    let pages = u32::try_from(settings.track_pages).unwrap_or(1).clamp(1, 5);
    let mut last_error: Option<String> = None;

    for forum in &forums {
        let mut items: Vec<ThreadInfo> = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();
        let mut failed: Option<String> = None;
        for page in 1..=pages {
            match ctx
                .lolz
                .list_threads(forum.forum_id, page, PAGE_LIMIT)
                .await
            {
                Ok(threads) => {
                    if threads.is_empty() {
                        break;
                    }
                    for thread in &threads {
                        let info = ThreadInfo::from(thread);
                        if info.thread_id > 0 && seen.insert(info.thread_id) {
                            items.push(info);
                        }
                    }
                }
                Err(error) => {
                    failed = Some(format!("forum {}: {error}", forum.forum_id));
                    break;
                }
            }
            if page < pages {
                tokio::time::sleep(REQUEST_SPACING).await;
            }
        }
        if let Some(error) = failed {
            tracing::warn!(%error, "forum listing fetch failed");
            ctx.db
                .set_state(STATE_LAST_TRACK_ERROR, &error, now)
                .await?;
            last_error = Some(error);
            continue;
        }
        if items.is_empty() {
            continue;
        }
        match ingest_forum(ctx, forum, &items, now).await {
            Ok(recorded) => {
                tracing::debug!(
                    forum_id = forum.forum_id,
                    threads = items.len(),
                    bumps = recorded,
                    "tracked forum listing"
                );
            }
            Err(error) => {
                let message = format!("forum {} ingest: {error}", forum.forum_id);
                tracing::warn!(%message, "listing ingest failed");
                ctx.db
                    .set_state(STATE_LAST_TRACK_ERROR, &message, now)
                    .await?;
                last_error = Some(message);
            }
        }
        if !forums.is_empty() {
            tokio::time::sleep(REQUEST_SPACING).await;
        }
    }

    ctx.db.set_state_i64(STATE_LAST_TRACK_AT, now, now).await?;
    if last_error.is_none() {
        ctx.db.clear_state(STATE_LAST_TRACK_ERROR, now).await?;
    }
    Ok(())
}

async fn ingest_forum(
    ctx: &AppContext,
    forum: &TrackedForum,
    items: &[ThreadInfo],
    now: i64,
) -> Result<usize, StorageError> {
    let mode = forum.mode()?;
    let subscriptions: HashMap<i64, Subscription> = ctx
        .db
        .list_subscriptions()
        .await?
        .into_iter()
        .map(|subscription| (subscription.thread_id, subscription))
        .collect();
    let bump_thread_ids: HashSet<i64> = ctx
        .db
        .list_bump_threads()
        .await?
        .into_iter()
        .map(|row| row.thread_id)
        .collect();

    let mut tx = ctx.db.begin_immediate().await?;
    let previous = Database::load_forum_threads_tx(&mut tx, forum.forum_id).await?;
    let my_position = Database::best_owned_position_tx(&mut tx, forum.forum_id).await?;
    let mut live_counter: i64 = 0;
    let mut recorded = 0usize;

    for (index, info) in items.iter().enumerate() {
        let pos = i64::try_from(index.saturating_add(1)).unwrap_or(i64::MAX);
        let live_pos = if info.sticky {
            0
        } else {
            live_counter = live_counter.saturating_add(1);
            live_counter
        };
        let existing = previous.get(&info.thread_id);

        let detected = existing.and_then(|previous_row| {
            let api_bump = info.last_bump_date;
            if api_bump > 0
                && previous_row.last_bump_date > 0
                && api_bump > previous_row.last_bump_date
            {
                let interval = api_bump.saturating_sub(previous_row.last_bump_date);
                Some((api_bump, Some(interval)))
            } else if api_bump == 0 && !info.sticky {
                previous_row
                    .pos
                    .filter(|previous_pos| pos < *previous_pos)
                    .map(|_| (now, None))
            } else {
                None
            }
        });

        if let Some((bump_ts, interval_sec)) = detected {
            let input = BumpEventInput {
                forum_id: forum.forum_id,
                thread_id: info.thread_id,
                user_id: info.author_id,
                username: info.author_name.clone(),
                bump_ts,
                detected_at: now,
                interval_sec,
                pos_before: existing.and_then(|row| row.pos),
                pos_after: pos,
                live_pos_after: live_pos,
                sticky: info.sticky,
            };
            let inserted = Database::insert_bump_event_tx(&mut tx, &input).await?;
            if inserted {
                recorded = recorded.saturating_add(1);
                let own = bump_thread_ids.contains(&info.thread_id);
                if own {
                    let fresh =
                        Database::mark_external_bump_tx(&mut tx, info.thread_id, bump_ts, now)
                            .await?;
                    if fresh {
                        let payload = EventPayload::DetectedBump {
                            thread_id: info.thread_id,
                            title: info.title.clone(),
                            view_url: info.view_url.clone(),
                            forum_id: info.forum_id,
                            user_id: info.author_id,
                            username: info.author_name.clone(),
                            bump_ts,
                            interval_sec,
                            pos_before: input.pos_before,
                            pos_after: pos,
                            live_pos_after: live_pos,
                            sticky: info.sticky,
                            my_pos: my_position.map(|(my_pos, _)| my_pos),
                            my_live_pos: my_position.map(|(_, my_live)| my_live),
                            own: true,
                        };
                        Database::enqueue_event_tx(&mut tx, &payload, now).await?;
                    }
                } else {
                    let subscribed = subscriptions
                        .get(&info.thread_id)
                        .is_some_and(|subscription| subscription.events().bumps);
                    let alert = match mode {
                        AlertMode::Off => false,
                        AlertMode::All => true,
                        AlertMode::Above => my_position.map_or_else(
                            || {
                                if info.sticky {
                                    pos <= 10
                                } else {
                                    live_pos <= 10
                                }
                            },
                            |(my_pos, _)| pos <= my_pos,
                        ),
                    };
                    if subscribed || alert {
                        let payload = EventPayload::DetectedBump {
                            thread_id: info.thread_id,
                            title: info.title.clone(),
                            view_url: info.view_url.clone(),
                            forum_id: info.forum_id,
                            user_id: info.author_id,
                            username: info.author_name.clone(),
                            bump_ts,
                            interval_sec,
                            pos_before: input.pos_before,
                            pos_after: pos,
                            live_pos_after: live_pos,
                            sticky: info.sticky,
                            my_pos: my_position.map(|(my_pos, _)| my_pos),
                            my_live_pos: my_position.map(|(_, my_live)| my_live),
                            own: false,
                        };
                        Database::enqueue_event_tx(&mut tx, &payload, now).await?;
                    }
                }
            }
        }
        Database::upsert_thread_position_tx(&mut tx, info, pos, live_pos, now).await?;
    }

    tx.commit().await?;
    Ok(recorded)
}

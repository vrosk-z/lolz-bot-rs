//! Forum listing tracker: detects competitor bumps and records positions.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::context::AppContext;
use crate::domain::event::EventPayload;
use crate::domain::settings::AlertMode;
use crate::domain::text::clean_multiline;
use crate::domain::thread::ThreadInfo;
use crate::lolz::LolzError;
use crate::storage::forums::TrackedForum;
use crate::storage::state::{STATE_LAST_PRUNE_AT, STATE_LAST_TRACK_AT, STATE_LAST_TRACK_ERROR};
use crate::storage::subscriptions::Subscription;
use crate::storage::threads::BumpEventInput;
use crate::storage::{now_epoch, Database, StorageError};

const PAGE_LIMIT: u32 = 20;
const REQUEST_SPACING: Duration = Duration::from_millis(250);
const NEW_THREAD_MAX_AGE_SEC: i64 = 24 * 3600;
const NEW_THREAD_TEXT_LIMIT: usize = 3000;
const PRUNE_INTERVAL_SEC: i64 = 86_400;

fn forum_pages_key(forum_id: i64) -> String {
    format!("forum_pages:{forum_id}")
}

fn forum_baseline_key(forum_id: i64) -> String {
    format!("forum_baseline:{forum_id}")
}

struct ListingItem {
    info: ThreadInfo,
    first_post_text: String,
    page: u32,
}

struct IngestMeta {
    previous_pages: Option<u32>,
    pages: u32,
    baseline_known: bool,
}

/// Run the tracker loop until cancelled.
pub async fn run_tracker(ctx: Arc<AppContext>, cancel: CancellationToken) {
    loop {
        if let Err(error) = track_once(&ctx).await {
            tracing::warn!(%error, "tracker cycle failed");
        }
        maybe_prune(&ctx, now_epoch()).await;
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

async fn maybe_prune(ctx: &AppContext, now: i64) {
    let last_prune = match ctx.db.get_state_i64(STATE_LAST_PRUNE_AT).await {
        Ok(value) => value.unwrap_or(0),
        Err(error) => {
            tracing::warn!(%error, "failed to read last prune timestamp");
            return;
        }
    };
    if now.saturating_sub(last_prune) < PRUNE_INTERVAL_SEC {
        return;
    }
    if let Err(error) = ctx.db.prune_stale_data(now).await {
        tracing::warn!(%error, "stale data pruning failed");
        return;
    }
    if let Err(error) = ctx.db.set_state_i64(STATE_LAST_PRUNE_AT, now, now).await {
        tracing::warn!(%error, "failed to persist last prune timestamp");
    }
}

/// Run one tracker cycle over all tracked forums.
pub async fn track_once(ctx: &AppContext) -> Result<(), StorageError> {
    let now = now_epoch();
    let settings = ctx.db.runtime_settings().await?;
    let forums = ctx.db.list_forums().await?;
    let pages = u32::try_from(settings.track_pages).unwrap_or(1).clamp(1, 5);
    let mut last_error: Option<String> = None;
    let mut succeeded = 0usize;

    for (index, forum) in forums.iter().enumerate() {
        let previous_pages = ctx
            .db
            .get_state(&forum_pages_key(forum.forum_id))
            .await?
            .and_then(|value| value.trim().parse::<u32>().ok());
        let baseline_key = forum_baseline_key(forum.forum_id);
        let baseline_known = ctx.db.get_state(&baseline_key).await?.is_some();
        let mut items: Vec<ListingItem> = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();
        let mut failed: Option<(String, bool)> = None;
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
                            let first_post_text = thread
                                .first_post
                                .as_ref()
                                .map(|post| {
                                    clean_multiline(post.plain_text(), NEW_THREAD_TEXT_LIMIT)
                                })
                                .unwrap_or_default();
                            items.push(ListingItem {
                                info,
                                first_post_text,
                                page,
                            });
                        }
                    }
                }
                Err(error) => {
                    let rate_limited = matches!(error, LolzError::RateLimited { .. });
                    failed = Some((format!("forum {}: {error}", forum.forum_id), rate_limited));
                    break;
                }
            }
            if page < pages {
                tokio::time::sleep(REQUEST_SPACING).await;
            }
        }
        if let Some((error, rate_limited)) = failed {
            tracing::warn!(%error, "forum listing fetch failed");
            ctx.db
                .set_state(STATE_LAST_TRACK_ERROR, &error, now)
                .await?;
            last_error = Some(error);
            if rate_limited {
                break;
            }
            continue;
        }
        let meta = IngestMeta {
            previous_pages,
            pages,
            baseline_known,
        };
        match ingest_forum(ctx, forum, &items, now, &meta).await {
            Ok(recorded) => {
                succeeded = succeeded.saturating_add(1);
                ctx.db
                    .set_state(&forum_pages_key(forum.forum_id), &pages.to_string(), now)
                    .await?;
                ctx.db.set_state(&baseline_key, "1", now).await?;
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
        if index.saturating_add(1) < forums.len() {
            tokio::time::sleep(REQUEST_SPACING).await;
        }
    }

    if last_error.is_none() {
        ctx.db.clear_state(STATE_LAST_TRACK_ERROR).await?;
    }
    if forums.is_empty() || succeeded > 0 {
        ctx.db.set_state_i64(STATE_LAST_TRACK_AT, now, now).await?;
    }
    Ok(())
}

async fn ingest_forum(
    ctx: &AppContext,
    forum: &TrackedForum,
    items: &[ListingItem],
    now: i64,
    meta: &IngestMeta,
) -> Result<usize, StorageError> {
    let mode = forum.mode()?;
    let watch_new = forum.watches_new();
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
    if Database::get_forum_tx(&mut tx, forum.forum_id)
        .await?
        .is_none()
    {
        tx.rollback().await.map_err(StorageError::from)?;
        return Ok(0);
    }
    let previous = Database::load_forum_threads_tx(&mut tx, forum.forum_id).await?;
    let has_baseline = meta.baseline_known || !previous.is_empty();
    let my_position = Database::best_owned_position_tx(&mut tx, forum.forum_id).await?;
    let mut live_counter: i64 = 0;
    let mut recorded = 0usize;
    let mut present: HashSet<i64> = HashSet::with_capacity(items.len());

    for (index, item) in items.iter().enumerate() {
        let info = &item.info;
        let pos = i64::try_from(index.saturating_add(1)).unwrap_or(i64::MAX);
        let live_pos = if info.sticky {
            pos
        } else {
            live_counter = live_counter.saturating_add(1);
            live_counter
        };
        present.insert(info.thread_id);
        let existing = previous.get(&info.thread_id);

        let widened_page = meta
            .previous_pages
            .is_some_and(|prev| meta.pages > prev && item.page > prev);
        let is_fresh_thread = existing.is_none()
            && has_baseline
            && !widened_page
            && watch_new
            && info.is_open
            && (info.post_date == 0
                || info.post_date >= now.saturating_sub(NEW_THREAD_MAX_AGE_SEC));
        if is_fresh_thread {
            let forum_title = forum.title.trim().to_owned();
            let payload = EventPayload::NewThread {
                thread_id: info.thread_id,
                title: info.title.clone(),
                view_url: info.view_url.clone(),
                forum_id: forum.forum_id,
                forum_title,
                user_id: info.author_id,
                username: info.author_name.clone(),
                created_at: if info.post_date > 0 {
                    info.post_date
                } else {
                    now
                },
                text: item.first_post_text.clone(),
            };
            Database::enqueue_event_tx(&mut tx, &payload, now).await?;
        }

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
                            my_pos: my_position.map(|(my_pos, _)| my_pos),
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
                        AlertMode::Above => {
                            let top_ten = if info.sticky {
                                pos <= 10
                            } else {
                                live_pos <= 10
                            };
                            let above_mine = my_position.is_some_and(|(my_pos, _)| pos <= my_pos);
                            top_ten || above_mine
                        }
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
                            my_pos: my_position.map(|(my_pos, _)| my_pos),
                            own: false,
                        };
                        Database::enqueue_event_tx(&mut tx, &payload, now).await?;
                    }
                }
            }
        }
        Database::upsert_thread_position_tx(&mut tx, info, pos, live_pos, now).await?;
    }
    for thread_id in previous.keys() {
        if !present.contains(thread_id) {
            Database::clear_thread_position_tx(&mut tx, *thread_id).await?;
        }
    }

    tx.commit().await?;
    Ok(recorded)
}
